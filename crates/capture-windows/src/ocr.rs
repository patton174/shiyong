//! Local screen-region OCR for applications that expose no programmatic text
//! selection. The caller runs this only inside the bounded helper process.

use std::{ffi::c_void, mem::size_of, ptr};

use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::Buffer,
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, ClientToScreen,
            CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDC, GetDIBits, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
        },
        System::WinRT::{IBufferByteAccess, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                GetClientRect, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
                SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
            },
        },
    },
    core::{HSTRING, Interface},
};

const SINGLE_LINE_Y_TOLERANCE: i32 = 16;
const SINGLE_LINE_HALF_HEIGHT: i32 = 20;
const HORIZONTAL_PADDING: i32 = 8;
const MULTILINE_VERTICAL_PADDING: i32 = 10;
const MAX_REGION_WIDTH: i32 = 4096;
const MAX_REGION_HEIGHT: i32 = 2160;
const MAX_REGION_PIXELS: i64 = 8_000_000;
const OCR_SCALE: i32 = 2;
const MAX_UPSCALE_SOURCE_WIDTH: i32 = 1_200;
const MAX_UPSCALE_SOURCE_HEIGHT: i32 = 96;
const OCR_WHITE_PADDING: i32 = 8;
const ADAPTIVE_WINDOW_RADIUS: usize = 14;
const ADAPTIVE_MIN_CONTRAST: i32 = 7;
const MAX_OCR_ENGINES: usize = 1;
const HIGHLIGHT_MIN_CHROMA: u8 = 28;
const HIGHLIGHT_BACKGROUND_DISTANCE: i32 = 52;
const HIGHLIGHT_TEXT_DISTANCE: i32 = 30;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OcrFailure {
    Unavailable,
    InvalidRegion,
    CaptureFailed,
    RecognitionFailed,
    NoText,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct OcrRegion {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

#[derive(Debug)]
struct OcrCandidate {
    text: String,
    line_count: usize,
    word_count: usize,
    pass: OcrPass,
}

impl OcrCandidate {
    fn legitimacy_score(&self) -> i32 {
        let mut score = ocr_legitimacy_score(&self.text);
        if self.line_count == 0 || self.word_count == 0 {
            score -= 20;
        }
        score
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OcrPass {
    Raw,
    Adaptive,
    HighlightIsolation,
}

#[derive(Debug)]
struct OcrSelection {
    candidates: Vec<OcrCandidate>,
    selected_index: usize,
}

impl OcrSelection {
    fn into_text(mut self) -> String {
        self.candidates.swap_remove(self.selected_index).text
    }
}

pub(crate) fn recognize_drag_region(
    target_window: HWND,
    start: POINT,
    end: POINT,
) -> Result<String, OcrFailure> {
    let dpi = unsafe { GetDpiForWindow(target_window) };
    let region = drag_region_with_bounds(start, end, dpi, client_horizontal_bounds(target_window))
        .ok_or(OcrFailure::InvalidRegion)?;
    let pixels = capture_bgra(region)?;
    recognize_pixels(pixels, region.width, region.height)
}

fn recognize_pixels(
    pixels: Vec<u8>,
    source_width: i32,
    source_height: i32,
) -> Result<String, OcrFailure> {
    recognize_pixels_detailed(pixels, source_width, source_height).map(OcrSelection::into_text)
}

fn recognize_pixels_detailed(
    pixels: Vec<u8>,
    source_width: i32,
    source_height: i32,
) -> Result<OcrSelection, OcrFailure> {
    validate_bgra(&pixels, source_width, source_height)?;
    let _runtime = WindowsRuntimeApartment::initialize()?;
    let engines = create_ocr_engines()?;

    let (normalized_pixels, highlighted) =
        normalize_for_ocr_with_mode(pixels.clone(), source_width, source_height)?;
    let (primary_pixels, primary_pass, alternate_pixels, alternate_pass) = if highlighted {
        (
            normalized_pixels,
            OcrPass::HighlightIsolation,
            pixels,
            OcrPass::Raw,
        )
    } else {
        (pixels, OcrPass::Raw, normalized_pixels, OcrPass::Adaptive)
    };

    // A colored selection is isolated first so a multiline window-width crop
    // cannot leak unrelated UI text. Otherwise preserve the raw anti-aliased
    // image before falling back to global binarization.
    let (raw_pixels, raw_width, raw_height) = add_white_padding(
        primary_pixels,
        source_width,
        source_height,
        OCR_WHITE_PADDING,
    )?;
    let (raw_pixels, raw_width, raw_height) = upscale_for_ocr(raw_pixels, raw_width, raw_height)?;
    let mut results = Vec::with_capacity(3);
    results.push(recognize_bgra_with_engine(
        &engines[0],
        &raw_pixels,
        raw_width,
        raw_height,
        primary_pass,
    ));

    // A selected range often has a colored background. The alternate pass
    // removes that background and retries only when the raw result is empty or
    // visibly suspicious, keeping the common path fast.
    let (normalized, width, height) = add_white_padding(
        alternate_pixels,
        source_width,
        source_height,
        OCR_WHITE_PADDING,
    )?;
    let (normalized, width, height) = upscale_for_ocr(normalized, width, height)?;
    results.push(recognize_bgra_with_engine(
        &engines[0],
        &normalized,
        width,
        height,
        alternate_pass,
    ));
    if let Some(engine) = engines.get(1) {
        // When a selection highlight is present, two independent language
        // engines validate the isolated selection so unrelated raw-window text
        // cannot win by majority. Otherwise the second engine sees the locally
        // normalized canvas to improve formulas and mixed Latin/CJK text.
        let (secondary_pixels, secondary_width, secondary_height, secondary_pass) = if highlighted {
            (&raw_pixels, raw_width, raw_height, primary_pass)
        } else {
            (&normalized, width, height, alternate_pass)
        };
        results.push(recognize_bgra_with_engine(
            engine,
            secondary_pixels,
            secondary_width,
            secondary_height,
            secondary_pass,
        ));
    }

    choose_ocr_candidates(results)
}

fn choose_ocr_candidates(
    results: Vec<Result<OcrCandidate, OcrFailure>>,
) -> Result<OcrSelection, OcrFailure> {
    let mut failures = Vec::new();
    let candidates = results
        .into_iter()
        .filter_map(|result| match result {
            Ok(candidate) => Some(candidate),
            Err(failure) => {
                failures.push(failure);
                None
            }
        })
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Err(strongest_ocr_failure(&failures));
    }

    let mut best_index = 0_usize;
    let trustworthy_highlight = candidates.iter().any(|candidate| {
        candidate.pass == OcrPass::HighlightIsolation && candidate.legitimacy_score() >= 45
    });
    let mut best_rank = None;
    for (index, candidate) in candidates.iter().enumerate() {
        let agreement = candidates
            .iter()
            .enumerate()
            .filter(|(other_index, _)| *other_index != index)
            .map(|(_, other)| candidate_similarity_milli(&candidate.text, &other.text))
            .sum::<i64>();
        let comparisons = candidates.len().saturating_sub(1).max(1) as i64;
        let agreement = agreement / comparisons;
        let semantic_priority =
            i32::from(trustworthy_highlight && candidate.pass == OcrPass::HighlightIsolation);
        let rank = (semantic_priority, agreement, candidate.legitimacy_score());
        if best_rank.is_none_or(|best| rank > best) {
            best_rank = Some(rank);
            best_index = index;
        }
    }
    Ok(OcrSelection {
        candidates,
        selected_index: best_index,
    })
}

fn strongest_ocr_failure(failures: &[OcrFailure]) -> OcrFailure {
    [
        OcrFailure::Unavailable,
        OcrFailure::RecognitionFailed,
        OcrFailure::CaptureFailed,
        OcrFailure::InvalidRegion,
        OcrFailure::NoText,
    ]
    .into_iter()
    .find(|failure| failures.contains(failure))
    .unwrap_or(OcrFailure::NoText)
}

fn ocr_legitimacy_score(text: &str) -> i32 {
    let mut meaningful = 0_i32;
    let mut accepted = 0_i32;
    let mut suspicious = 0_i32;
    let mut previous = None;
    let mut repeated = 0_i32;
    let mut repetition_penalty = 0_i32;
    for character in text.chars() {
        if character.is_alphanumeric() {
            meaningful += 1;
            accepted += 1;
        } else if character.is_whitespace() || (!character.is_control() && character != '\u{fffd}')
        {
            accepted += 1;
        } else {
            suspicious += 1;
        }
        if previous == Some(character) && !character.is_whitespace() {
            repeated += 1;
            if repeated > 5 {
                repetition_penalty += 2;
            }
        } else {
            repeated = 0;
        }
        previous = Some(character);
    }
    if meaningful == 0 {
        return -100;
    }
    let total = accepted + suspicious;
    let meaningful_ratio = meaningful * 60 / total.max(1);
    let accepted_ratio = accepted * 40 / total.max(1);
    meaningful_ratio + accepted_ratio - suspicious * 90 / total.max(1) - repetition_penalty
}

fn candidate_similarity_milli(left: &str, right: &str) -> i64 {
    let left = comparison_characters(left);
    let right = comparison_characters(right);
    let maximum = left.len().max(right.len());
    if maximum == 0 {
        return 0;
    }
    let distance = levenshtein_distance(&left, &right);
    i64::try_from(maximum.saturating_sub(distance)).unwrap_or(0) * 1_000
        / i64::try_from(maximum).unwrap_or(1)
}

fn comparison_characters(value: &str) -> Vec<char> {
    value
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn levenshtein_distance(left: &[char], right: &[char]) -> usize {
    if left.is_empty() {
        return right.len();
    }
    if right.is_empty() {
        return left.len();
    }
    let mut previous = (0..=right.len()).collect::<Vec<_>>();
    let mut current = vec![0_usize; right.len() + 1];
    for (left_index, left_character) in left.iter().enumerate() {
        current[0] = left_index + 1;
        for (right_index, right_character) in right.iter().enumerate() {
            let substitution =
                previous[right_index] + usize::from(left_character != right_character);
            current[right_index + 1] = (current[right_index] + 1)
                .min(previous[right_index + 1] + 1)
                .min(substitution);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn create_ocr_engines() -> Result<Vec<OcrEngine>, OcrFailure> {
    let languages =
        OcrEngine::AvailableRecognizerLanguages().map_err(|_| OcrFailure::Unavailable)?;
    let size = languages.Size().map_err(|_| OcrFailure::Unavailable)?;
    let mut preferred = None;
    let mut english = None;
    for index in 0..size {
        let language = languages
            .GetAt(index)
            .map_err(|_| OcrFailure::Unavailable)?;
        let tag = language
            .LanguageTag()
            .map_err(|_| OcrFailure::Unavailable)?
            .to_string_lossy()
            .to_ascii_lowercase();
        if tag.starts_with("zh-hans") || tag.starts_with("zh-cn") {
            preferred = Some(language);
        } else if tag.starts_with("en-") && english.is_none() {
            english = Some(language);
        }
    }
    let mut engines = Vec::with_capacity(MAX_OCR_ENGINES);
    let mut language_tags = Vec::with_capacity(MAX_OCR_ENGINES);
    if let Some(language) = preferred
        && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language)
    {
        push_distinct_engine(&mut engines, &mut language_tags, engine);
    }

    // Creating the language explicitly also covers systems where the OCR pack
    // is installed but not ordered first in the user's profile languages.
    let simplified_chinese = Language::CreateLanguage(&HSTRING::from("zh-Hans-CN"))
        .map_err(|_| OcrFailure::Unavailable)?;
    if OcrEngine::IsLanguageSupported(&simplified_chinese).unwrap_or(false)
        && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&simplified_chinese)
    {
        push_distinct_engine(&mut engines, &mut language_tags, engine);
    }
    if engines.len() < MAX_OCR_ENGINES
        && let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages()
    {
        push_distinct_engine(&mut engines, &mut language_tags, engine);
    }
    if engines.len() < MAX_OCR_ENGINES
        && let Some(language) = english
        && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language)
    {
        push_distinct_engine(&mut engines, &mut language_tags, engine);
    }
    if engines.is_empty() {
        Err(OcrFailure::Unavailable)
    } else {
        Ok(engines)
    }
}

fn push_distinct_engine(
    engines: &mut Vec<OcrEngine>,
    language_tags: &mut Vec<String>,
    engine: OcrEngine,
) {
    if engines.len() >= MAX_OCR_ENGINES {
        return;
    }
    let tag = engine
        .RecognizerLanguage()
        .ok()
        .and_then(|language| language.LanguageTag().ok())
        .map(|tag| tag.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !tag.is_empty() && language_tags.contains(&tag) {
        return;
    }
    language_tags.push(tag);
    engines.push(engine);
}

#[cfg(test)]
fn normalize_for_ocr(pixels: Vec<u8>, width: i32, height: i32) -> Result<Vec<u8>, OcrFailure> {
    normalize_for_ocr_with_mode(pixels, width, height).map(|(pixels, _)| pixels)
}

fn normalize_for_ocr_with_mode(
    pixels: Vec<u8>,
    width: i32,
    height: i32,
) -> Result<(Vec<u8>, bool), OcrFailure> {
    validate_bgra(&pixels, width, height)?;
    if let Some(normalized) = normalize_highlighted_selection(&pixels, width, height) {
        Ok((normalized, true))
    } else {
        let adaptive = adaptive_binarize(&pixels, width, height);
        let normalized =
            if binary_ink_ratio(&adaptive).is_some_and(|ratio| (0.002..=0.58).contains(&ratio)) {
                adaptive
            } else {
                otsu_binarize(&pixels)
            };
        Ok((normalized, false))
    }
}

fn normalize_highlighted_selection(pixels: &[u8], width: i32, height: i32) -> Option<Vec<u8>> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    let highlight = dominant_highlight_color(pixels, width, height)?;
    let minimum_row_pixels = 3_usize.max(width / 80);
    let minimum_rows = 3_usize.max(height / 12);
    let background_limit = HIGHLIGHT_BACKGROUND_DISTANCE * HIGHLIGHT_BACKGROUND_DISTANCE;
    let text_limit = HIGHLIGHT_TEXT_DISTANCE * HIGHLIGHT_TEXT_DISTANCE;
    let mut spans = vec![None; height];
    let mut selected_rows = 0_usize;

    for (y, span) in spans.iter_mut().enumerate() {
        let mut first = None;
        let mut last = 0_usize;
        let mut count = 0_usize;
        for x in 0..width {
            let index = (y * width + x) * 4;
            if color_distance_squared(&pixels[index..index + 4], highlight) <= background_limit {
                first.get_or_insert(x);
                last = x;
                count += 1;
            }
        }
        if count >= minimum_row_pixels {
            *span = first.map(|first| (first, last));
            selected_rows += 1;
        }
    }
    if selected_rows < minimum_rows {
        return None;
    }

    // Everything outside the highlighted row spans is discarded. Within a
    // span, the highlight background becomes white and contrasting glyph
    // pixels become black, including anti-aliased Chinese text edges.
    let mut output = vec![255_u8; pixels.len()];
    for (y, span) in spans.into_iter().enumerate() {
        let Some((first, last)) = span else {
            continue;
        };
        for x in first..=last {
            let index = (y * width + x) * 4;
            let is_text = color_distance_squared(&pixels[index..index + 4], highlight) > text_limit;
            let value = if is_text { 0 } else { 255 };
            output[index..index + 3].fill(value);
            output[index + 3] = 255;
        }
    }
    Some(output)
}

fn dominant_highlight_color(pixels: &[u8], width: usize, height: usize) -> Option<[u8; 3]> {
    dominant_chromatic_highlight_color(pixels)
        .or_else(|| dominant_neutral_highlight_color(pixels, width, height))
}

fn dominant_chromatic_highlight_color(pixels: &[u8]) -> Option<[u8; 3]> {
    const BIN_COUNT: usize = 16 * 16 * 16;
    let mut counts = [0_u32; BIN_COUNT];
    let mut blue_sums = [0_u64; BIN_COUNT];
    let mut green_sums = [0_u64; BIN_COUNT];
    let mut red_sums = [0_u64; BIN_COUNT];
    for pixel in pixels.chunks_exact(4) {
        let blue = pixel[0];
        let green = pixel[1];
        let red = pixel[2];
        let maximum = blue.max(green).max(red);
        let minimum = blue.min(green).min(red);
        if maximum.saturating_sub(minimum) < HIGHLIGHT_MIN_CHROMA {
            continue;
        }
        let index =
            (usize::from(red >> 4) << 8) | (usize::from(green >> 4) << 4) | usize::from(blue >> 4);
        counts[index] = counts[index].saturating_add(1);
        blue_sums[index] = blue_sums[index].saturating_add(u64::from(blue));
        green_sums[index] = green_sums[index].saturating_add(u64::from(green));
        red_sums[index] = red_sums[index].saturating_add(u64::from(red));
    }
    let (index, &count) = counts.iter().enumerate().max_by_key(|(_, count)| *count)?;
    let minimum_count = 12_u32.max(u32::try_from(pixels.len() / 4_000).ok()?);
    if count < minimum_count {
        return None;
    }
    Some([
        u8::try_from(blue_sums[index] / u64::from(count)).ok()?,
        u8::try_from(green_sums[index] / u64::from(count)).ok()?,
        u8::try_from(red_sums[index] / u64::from(count)).ok()?,
    ])
}

fn dominant_neutral_highlight_color(pixels: &[u8], width: usize, height: usize) -> Option<[u8; 3]> {
    if width == 0 || height == 0 || pixels.len() != width.checked_mul(height)?.checked_mul(4)? {
        return None;
    }
    const BIN_COUNT: usize = 32;
    let mut counts = [0_u32; BIN_COUNT];
    let mut blue_sums = [0_u64; BIN_COUNT];
    let mut green_sums = [0_u64; BIN_COUNT];
    let mut red_sums = [0_u64; BIN_COUNT];
    let mut border_luminance_sum = 0_u64;
    let mut border_count = 0_u64;

    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) * 4;
            let blue = pixels[index];
            let green = pixels[index + 1];
            let red = pixels[index + 2];
            let maximum = blue.max(green).max(red);
            let minimum = blue.min(green).min(red);
            let luminance =
                (29 * u32::from(blue) + 150 * u32::from(green) + 77 * u32::from(red)) >> 8;
            if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
                border_luminance_sum = border_luminance_sum.saturating_add(u64::from(luminance));
                border_count += 1;
            }
            if maximum.saturating_sub(minimum) >= HIGHLIGHT_MIN_CHROMA {
                continue;
            }
            let bin = usize::try_from(luminance >> 3).ok()?.min(BIN_COUNT - 1);
            counts[bin] = counts[bin].saturating_add(1);
            blue_sums[bin] = blue_sums[bin].saturating_add(u64::from(blue));
            green_sums[bin] = green_sums[bin].saturating_add(u64::from(green));
            red_sums[bin] = red_sums[bin].saturating_add(u64::from(red));
        }
    }

    let border_luminance = border_luminance_sum / border_count.max(1);
    let minimum_count = u32::try_from(width.checked_mul(height)? / 20).ok()?.max(24);
    let (bin, &count) = counts
        .iter()
        .enumerate()
        .filter(|(_, count)| **count >= minimum_count)
        .filter(|(bin, _)| {
            let center_luminance = u64::try_from(bin * 8 + 4).unwrap_or(0);
            center_luminance.abs_diff(border_luminance) >= 24
        })
        .max_by_key(|(_, count)| *count)?;
    Some([
        u8::try_from(blue_sums[bin] / u64::from(count)).ok()?,
        u8::try_from(green_sums[bin] / u64::from(count)).ok()?,
        u8::try_from(red_sums[bin] / u64::from(count)).ok()?,
    ])
}

fn color_distance_squared(pixel: &[u8], color: [u8; 3]) -> i32 {
    pixel[..3]
        .iter()
        .zip(color)
        .map(|(&value, expected)| {
            let difference = i32::from(value) - i32::from(expected);
            difference * difference
        })
        .sum()
}

fn otsu_binarize(pixels: &[u8]) -> Vec<u8> {
    let grayscale = grayscale_pixels(pixels);
    let mut histogram = [0_u32; 256];
    for &value in &grayscale {
        histogram[usize::from(value)] = histogram[usize::from(value)].saturating_add(1);
    }
    let total = grayscale.len() as f64;
    let total_sum = histogram
        .iter()
        .enumerate()
        .map(|(value, &count)| value as f64 * f64::from(count))
        .sum::<f64>();
    let mut background_weight = 0_f64;
    let mut background_sum = 0_f64;
    let mut best_variance = -1_f64;
    let mut threshold = 127_u8;
    for (value, &count) in histogram.iter().enumerate() {
        background_weight += f64::from(count);
        if background_weight == 0.0 {
            continue;
        }
        let foreground_weight = total - background_weight;
        if foreground_weight == 0.0 {
            break;
        }
        background_sum += value as f64 * f64::from(count);
        let background_mean = background_sum / background_weight;
        let foreground_mean = (total_sum - background_sum) / foreground_weight;
        let variance =
            background_weight * foreground_weight * (background_mean - foreground_mean).powi(2);
        if variance > best_variance {
            best_variance = variance;
            threshold = value as u8;
        }
    }
    let light_is_background =
        grayscale.iter().filter(|&&value| value > threshold).count() >= grayscale.len() / 2;
    let mut output = Vec::with_capacity(pixels.len());
    for value in grayscale {
        let is_light = value > threshold;
        let background = is_light == light_is_background;
        let channel = if background { 255 } else { 0 };
        output.extend_from_slice(&[channel, channel, channel, 255]);
    }
    output
}

fn adaptive_binarize(pixels: &[u8], width: i32, height: i32) -> Vec<u8> {
    let Ok(width) = usize::try_from(width) else {
        return otsu_binarize(pixels);
    };
    let Ok(height) = usize::try_from(height) else {
        return otsu_binarize(pixels);
    };
    if width == 0 || height == 0 || pixels.len() != width.saturating_mul(height).saturating_mul(4) {
        return otsu_binarize(pixels);
    }
    let grayscale = grayscale_pixels(pixels);
    let stride = width + 1;
    let Some(integral_len) = stride.checked_mul(height + 1) else {
        return otsu_binarize(pixels);
    };
    let mut integral = vec![0_u32; integral_len];
    for y in 0..height {
        let mut row_sum = 0_u32;
        for x in 0..width {
            row_sum = row_sum.saturating_add(u32::from(grayscale[y * width + x]));
            integral[(y + 1) * stride + x + 1] =
                integral[y * stride + x + 1].saturating_add(row_sum);
        }
    }

    let global_sum = grayscale.iter().map(|value| u64::from(*value)).sum::<u64>();
    let global_mean = global_sum / u64::try_from(grayscale.len()).unwrap_or(1);
    let mut border_sum = 0_u64;
    let mut border_count = 0_u64;
    for y in 0..height {
        for x in 0..width {
            if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
                border_sum += u64::from(grayscale[y * width + x]);
                border_count += 1;
            }
        }
    }
    let border_mean = border_sum / border_count.max(1);
    let light_background = border_mean >= 128 || border_mean >= global_mean;
    let mut output = Vec::with_capacity(pixels.len());
    for y in 0..height {
        let top = y.saturating_sub(ADAPTIVE_WINDOW_RADIUS);
        let bottom = (y + ADAPTIVE_WINDOW_RADIUS + 1).min(height);
        for x in 0..width {
            let left = x.saturating_sub(ADAPTIVE_WINDOW_RADIUS);
            let right = (x + ADAPTIVE_WINDOW_RADIUS + 1).min(width);
            let area = (right - left).saturating_mul(bottom - top).max(1);
            let sum = i64::from(integral[bottom * stride + right])
                + i64::from(integral[top * stride + left])
                - i64::from(integral[top * stride + right])
                - i64::from(integral[bottom * stride + left]);
            let mean =
                i32::try_from(u64::try_from(sum).unwrap_or(0) / u64::try_from(area).unwrap_or(1))
                    .unwrap_or(128);
            let value = i32::from(grayscale[y * width + x]);
            let contrast = if light_background {
                (mean * 9 / 100).max(ADAPTIVE_MIN_CONTRAST)
            } else {
                ((255 - mean) * 9 / 100).max(ADAPTIVE_MIN_CONTRAST)
            };
            let foreground = if light_background {
                value <= mean - contrast
            } else {
                value >= mean + contrast
            };
            let channel = if foreground { 0 } else { 255 };
            output.extend_from_slice(&[channel, channel, channel, 255]);
        }
    }
    output
}

fn grayscale_pixels(pixels: &[u8]) -> Vec<u8> {
    pixels
        .chunks_exact(4)
        .map(|pixel| {
            let blue = u32::from(pixel[0]);
            let green = u32::from(pixel[1]);
            let red = u32::from(pixel[2]);
            ((29 * blue + 150 * green + 77 * red) >> 8) as u8
        })
        .collect()
}

fn binary_ink_ratio(pixels: &[u8]) -> Option<f64> {
    let total = pixels.len() / 4;
    if total == 0 {
        return None;
    }
    let ink = pixels
        .chunks_exact(4)
        .filter(|pixel| pixel[0] < 128)
        .count();
    Some(ink as f64 / total as f64)
}

fn add_white_padding(
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    padding: i32,
) -> Result<(Vec<u8>, i32, i32), OcrFailure> {
    validate_bgra(&pixels, width, height)?;
    let output_width = width
        .checked_add(padding.checked_mul(2).ok_or(OcrFailure::InvalidRegion)?)
        .ok_or(OcrFailure::InvalidRegion)?;
    let output_height = height
        .checked_add(padding.checked_mul(2).ok_or(OcrFailure::InvalidRegion)?)
        .ok_or(OcrFailure::InvalidRegion)?;
    let output_len = bgra_len(output_width, output_height)?;
    let width = usize::try_from(width).map_err(|_| OcrFailure::InvalidRegion)?;
    let height = usize::try_from(height).map_err(|_| OcrFailure::InvalidRegion)?;
    let output_width_usize =
        usize::try_from(output_width).map_err(|_| OcrFailure::InvalidRegion)?;
    let padding = usize::try_from(padding).map_err(|_| OcrFailure::InvalidRegion)?;
    let mut output = vec![255_u8; output_len];
    for y in 0..height {
        let source_start = y * width * 4;
        let destination_start = ((y + padding) * output_width_usize + padding) * 4;
        output[destination_start..destination_start + width * 4]
            .copy_from_slice(&pixels[source_start..source_start + width * 4]);
    }
    Ok((output, output_width, output_height))
}

fn validate_bgra(pixels: &[u8], width: i32, height: i32) -> Result<(), OcrFailure> {
    if width <= 0 || height <= 0 || pixels.len() != bgra_len(width, height)? {
        Err(OcrFailure::InvalidRegion)
    } else {
        Ok(())
    }
}

fn bgra_len(width: i32, height: i32) -> Result<usize, OcrFailure> {
    i64::from(width)
        .checked_mul(i64::from(height))
        .and_then(|count| count.checked_mul(4))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(OcrFailure::InvalidRegion)
}

fn upscale_for_ocr(
    pixels: Vec<u8>,
    width: i32,
    height: i32,
) -> Result<(Vec<u8>, i32, i32), OcrFailure> {
    validate_bgra(&pixels, width, height)?;
    if width > MAX_UPSCALE_SOURCE_WIDTH || height > MAX_UPSCALE_SOURCE_HEIGHT {
        return Ok((pixels, width, height));
    }
    let output_width = width
        .checked_mul(OCR_SCALE)
        .ok_or(OcrFailure::InvalidRegion)?;
    let output_height = height
        .checked_mul(OCR_SCALE)
        .ok_or(OcrFailure::InvalidRegion)?;
    let output_len = i64::from(output_width)
        .checked_mul(i64::from(output_height))
        .and_then(|count| count.checked_mul(4))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(OcrFailure::InvalidRegion)?;
    let source_width = usize::try_from(width).map_err(|_| OcrFailure::InvalidRegion)?;
    let source_height = usize::try_from(height).map_err(|_| OcrFailure::InvalidRegion)?;
    let output_width_usize =
        usize::try_from(output_width).map_err(|_| OcrFailure::InvalidRegion)?;
    let scale = usize::try_from(OCR_SCALE).map_err(|_| OcrFailure::InvalidRegion)?;
    let scale_u32 = u32::try_from(scale).map_err(|_| OcrFailure::InvalidRegion)?;
    let mut output = vec![0_u8; output_len];
    for output_y in 0..usize::try_from(output_height).map_err(|_| OcrFailure::InvalidRegion)? {
        let source_y = output_y / scale;
        let next_y = (source_y + 1).min(source_height - 1);
        let y_fraction = output_y % scale;
        for output_x in 0..output_width_usize {
            let source_x = output_x / scale;
            let next_x = (source_x + 1).min(source_width - 1);
            let x_fraction = output_x % scale;
            let output_index = (output_y * output_width_usize + output_x) * 4;
            for channel in 0..4 {
                let top_left =
                    u32::from(pixels[(source_y * source_width + source_x) * 4 + channel]);
                let top_right = u32::from(pixels[(source_y * source_width + next_x) * 4 + channel]);
                let bottom_left =
                    u32::from(pixels[(next_y * source_width + source_x) * 4 + channel]);
                let bottom_right =
                    u32::from(pixels[(next_y * source_width + next_x) * 4 + channel]);
                let x = u32::try_from(x_fraction).map_err(|_| OcrFailure::InvalidRegion)?;
                let y = u32::try_from(y_fraction).map_err(|_| OcrFailure::InvalidRegion)?;
                let top = top_left * (scale_u32 - x) + top_right * x;
                let bottom = bottom_left * (scale_u32 - x) + bottom_right * x;
                let value = (top * (scale_u32 - y) + bottom * y) / (scale_u32 * scale_u32);
                output[output_index + channel] = u8::try_from(value).unwrap_or(255);
            }
        }
    }
    Ok((output, output_width, output_height))
}

#[cfg(test)]
fn drag_region(start: POINT, end: POINT, dpi: u32) -> Option<OcrRegion> {
    drag_region_with_bounds(start, end, dpi, None)
}

fn drag_region_with_bounds(
    start: POINT,
    end: POINT,
    dpi: u32,
    multiline_horizontal_bounds: Option<(i32, i32)>,
) -> Option<OcrRegion> {
    let virtual_left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let virtual_top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let virtual_width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let virtual_height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if virtual_width <= 0 || virtual_height <= 0 {
        return None;
    }
    let virtual_right = virtual_left.checked_add(virtual_width)?;
    let virtual_bottom = virtual_top.checked_add(virtual_height)?;

    let min_x = start.x.min(end.x);
    let max_x = start.x.max(end.x);
    let min_y = start.y.min(end.y);
    let max_y = start.y.max(end.y);
    let y_span = max_y.saturating_sub(min_y);

    let horizontal_padding = dpi_scaled(HORIZONTAL_PADDING, dpi);
    let single_line_half_height = dpi_scaled(SINGLE_LINE_HALF_HEIGHT, dpi);
    let multiline_vertical_padding = dpi_scaled(MULTILINE_VERTICAL_PADDING, dpi);
    let single_line_y_tolerance = dpi_scaled(SINGLE_LINE_Y_TOLERANCE, dpi);
    let single_line = y_span <= single_line_y_tolerance;
    let mut left = min_x.saturating_sub(horizontal_padding);
    let mut right = max_x.saturating_add(horizontal_padding.saturating_add(1));
    if !single_line
        && let Some((client_left, client_right)) = multiline_horizontal_bounds
        && client_right > client_left
    {
        left = client_left.saturating_add(horizontal_padding);
        right = client_right.saturating_sub(horizontal_padding);
    }
    let (mut top, mut bottom) = if single_line {
        let center = i64::from(start.y) + (i64::from(end.y) - i64::from(start.y)) / 2;
        let center = i32::try_from(center).ok()?;
        (
            center.saturating_sub(single_line_half_height),
            center.saturating_add(single_line_half_height),
        )
    } else {
        (
            min_y.saturating_sub(multiline_vertical_padding),
            max_y.saturating_add(multiline_vertical_padding.saturating_add(1)),
        )
    };

    left = left.max(virtual_left);
    right = right.min(virtual_right);
    top = top.max(virtual_top);
    bottom = bottom.min(virtual_bottom);
    let width = right.checked_sub(left)?;
    let height = bottom.checked_sub(top)?;
    let pixels = i64::from(width).checked_mul(i64::from(height))?;
    if width <= 0
        || height <= 0
        || width > MAX_REGION_WIDTH
        || height > MAX_REGION_HEIGHT
        || pixels > MAX_REGION_PIXELS
    {
        return None;
    }
    Some(OcrRegion {
        left,
        top,
        width,
        height,
    })
}

fn client_horizontal_bounds(window: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetClientRect(window, &mut rect) }.ok()?;
    let mut left = POINT {
        x: rect.left,
        y: rect.top,
    };
    let mut right = POINT {
        x: rect.right,
        y: rect.bottom,
    };
    if !unsafe { ClientToScreen(window, &mut left) }.as_bool()
        || !unsafe { ClientToScreen(window, &mut right) }.as_bool()
    {
        return None;
    }
    (right.x > left.x).then_some((left.x, right.x))
}

fn dpi_scaled(value: i32, dpi: u32) -> i32 {
    let dpi = i64::from(dpi.clamp(96, 480));
    i32::try_from((i64::from(value) * dpi + 48) / 96).unwrap_or(value)
}

fn capture_bgra(region: OcrRegion) -> Result<Vec<u8>, OcrFailure> {
    let byte_len = i64::from(region.width)
        .checked_mul(i64::from(region.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or(OcrFailure::InvalidRegion)?;

    let screen_dc = unsafe { GetDC(None) };
    if screen_dc.0.is_null() {
        return Err(OcrFailure::CaptureFailed);
    }
    let memory_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
    if memory_dc.0.is_null() {
        unsafe {
            ReleaseDC(None, screen_dc);
        }
        return Err(OcrFailure::CaptureFailed);
    }
    let bitmap = unsafe { CreateCompatibleBitmap(screen_dc, region.width, region.height) };
    if bitmap.0.is_null() {
        unsafe {
            let _ = DeleteDC(memory_dc);
            ReleaseDC(None, screen_dc);
        }
        return Err(OcrFailure::CaptureFailed);
    }
    let previous = unsafe { SelectObject(memory_dc, HGDIOBJ(bitmap.0)) };
    let mut bitmap_selected = !previous.0.is_null();
    let result = (|| {
        if previous.0.is_null() {
            return Err(OcrFailure::CaptureFailed);
        }
        unsafe {
            BitBlt(
                memory_dc,
                0,
                0,
                region.width,
                region.height,
                Some(screen_dc),
                region.left,
                region.top,
                SRCCOPY | CAPTUREBLT,
            )
        }
        .map_err(|_| OcrFailure::CaptureFailed)?;

        // GetDIBits requires the bitmap not to be selected into a device
        // context. Restore the previous object before reading its pixels.
        let restored = unsafe { SelectObject(memory_dc, previous) };
        if restored.0.is_null() {
            return Err(OcrFailure::CaptureFailed);
        }
        bitmap_selected = false;

        let mut pixels = vec![0_u8; byte_len];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: region.width,
                // A negative height asks GDI for a top-down bitmap.
                biHeight: -region.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: u32::try_from(byte_len).map_err(|_| OcrFailure::InvalidRegion)?,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let scanlines = unsafe {
            GetDIBits(
                memory_dc,
                bitmap,
                0,
                region.height as u32,
                Some(pixels.as_mut_ptr().cast::<c_void>()),
                &mut info,
                DIB_RGB_COLORS,
            )
        };
        if scanlines != region.height {
            return Err(OcrFailure::CaptureFailed);
        }
        Ok(pixels)
    })();

    unsafe {
        if bitmap_selected {
            SelectObject(memory_dc, previous);
        }
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory_dc);
        ReleaseDC(None, screen_dc);
    }
    result
}

#[cfg(test)]
fn recognize_bgra(pixels: &[u8], width: i32, height: i32) -> Result<String, OcrFailure> {
    let _runtime = WindowsRuntimeApartment::initialize()?;
    let engines = create_ocr_engines()?;
    recognize_bgra_with_engine(&engines[0], pixels, width, height, OcrPass::Raw)
        .map(|candidate| candidate.text)
}

fn recognize_bgra_with_engine(
    engine: &OcrEngine,
    pixels: &[u8],
    width: i32,
    height: i32,
    pass: OcrPass,
) -> Result<OcrCandidate, OcrFailure> {
    let capacity = u32::try_from(pixels.len()).map_err(|_| OcrFailure::InvalidRegion)?;
    let buffer = Buffer::Create(capacity).map_err(|_| OcrFailure::Unavailable)?;
    let access = buffer
        .cast::<IBufferByteAccess>()
        .map_err(|_| OcrFailure::Unavailable)?;
    let destination = unsafe { access.Buffer() }.map_err(|_| OcrFailure::Unavailable)?;
    if destination.is_null() {
        return Err(OcrFailure::Unavailable);
    }
    unsafe {
        ptr::copy_nonoverlapping(pixels.as_ptr(), destination, pixels.len());
    }
    buffer
        .SetLength(capacity)
        .map_err(|_| OcrFailure::Unavailable)?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        width,
        height,
        BitmapAlphaMode::Ignore,
    )
    .map_err(|_| OcrFailure::Unavailable)?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .and_then(|operation| operation.get())
        .map_err(|_| OcrFailure::RecognitionFailed)?;
    let lines = result.Lines().map_err(|_| OcrFailure::RecognitionFailed)?;
    let line_count = usize::try_from(lines.Size().map_err(|_| OcrFailure::RecognitionFailed)?)
        .map_err(|_| OcrFailure::RecognitionFailed)?;
    let mut word_count = 0_usize;
    let mut recognized_lines = Vec::with_capacity(line_count);
    for index in 0..line_count {
        let line = lines
            .GetAt(u32::try_from(index).map_err(|_| OcrFailure::RecognitionFailed)?)
            .map_err(|_| OcrFailure::RecognitionFailed)?;
        recognized_lines.push(
            line.Text()
                .map_err(|_| OcrFailure::RecognitionFailed)?
                .to_string_lossy(),
        );
        let words = line.Words().map_err(|_| OcrFailure::RecognitionFailed)?;
        word_count = word_count.saturating_add(
            usize::try_from(words.Size().map_err(|_| OcrFailure::RecognitionFailed)?)
                .map_err(|_| OcrFailure::RecognitionFailed)?,
        );
    }
    let text = normalize_ocr_text(&recognized_lines.join("\n"));
    if text.is_empty() {
        return Err(OcrFailure::NoText);
    }
    Ok(OcrCandidate {
        text,
        line_count,
        word_count,
        pass,
    })
}

fn normalize_ocr_text(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let characters = normalized.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(normalized.len());
    for (index, &character) in characters.iter().enumerate() {
        if character.is_whitespace() && character != '\n' {
            let previous = characters[..index]
                .iter()
                .rev()
                .copied()
                .find(|value| !value.is_whitespace());
            let next = characters[index + 1..]
                .iter()
                .copied()
                .find(|value| !value.is_whitespace());
            if previous.is_some_and(is_cjk_character) && next.is_some_and(is_cjk_character) {
                continue;
            }
        }
        output.push(character);
    }
    output.trim().to_owned()
}

fn is_cjk_character(character: char) -> bool {
    ('\u{3400}'..='\u{4dbf}').contains(&character) || ('\u{4e00}'..='\u{9fff}').contains(&character)
}

struct WindowsRuntimeApartment;

impl WindowsRuntimeApartment {
    fn initialize() -> Result<Self, OcrFailure> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map(|()| Self)
            .map_err(|_| OcrFailure::Unavailable)
    }
}

impl Drop for WindowsRuntimeApartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::{
        Win32::{
            Foundation::COLORREF,
            Graphics::Gdi::{
                CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateDIBSection, CreateFontW,
                DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, OUT_DEFAULT_PRECIS,
                SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
            },
        },
        core::w,
    };

    struct SyntheticFixture {
        id: &'static str,
        lines: &'static [&'static str],
        canvas: [u8; 4],
        text: [u8; 4],
        highlight: Option<[u8; 4]>,
        sentinel: Option<&'static str>,
    }

    fn synthetic_fixtures() -> [SyntheticFixture; 8] {
        [
            SyntheticFixture {
                id: "light-cjk",
                lines: &["月度销售额汇总公式"],
                canvas: [250, 250, 250, 255],
                text: [22, 22, 22, 255],
                highlight: None,
                sentinel: None,
            },
            SyntheticFixture {
                id: "light-formula",
                lines: &["SUMIFS 金额 A2 已完成"],
                canvas: [255, 255, 255, 255],
                text: [18, 18, 18, 255],
                highlight: None,
                sentinel: None,
            },
            SyntheticFixture {
                id: "dark-path",
                lines: &[r"D:\Work\月报\2026-08.xlsx"],
                canvas: [30, 30, 30, 255],
                text: [242, 242, 242, 255],
                highlight: None,
                sentinel: None,
            },
            SyntheticFixture {
                id: "blue-highlight",
                lines: &["客户编号 A-2026-08"],
                canvas: [250, 250, 250, 255],
                text: [255, 255, 255, 255],
                highlight: Some([210, 110, 20, 255]),
                sentinel: None,
            },
            SyntheticFixture {
                id: "green-highlight",
                lines: &["SUMIFS(销售额, 月份, A2)"],
                canvas: [252, 252, 252, 255],
                text: [255, 255, 255, 255],
                highlight: Some([80, 155, 50, 255]),
                sentinel: None,
            },
            SyntheticFixture {
                id: "gray-highlight",
                lines: &[r"存档 C:\Data\report.pdf"],
                canvas: [252, 252, 252, 255],
                text: [20, 20, 20, 255],
                highlight: Some([190, 190, 190, 255]),
                sentinel: None,
            },
            SyntheticFixture {
                id: "multiline",
                lines: &["客户编号 A-2026-08", "状态：待审核"],
                canvas: [255, 255, 255, 255],
                text: [18, 18, 18, 255],
                highlight: None,
                sentinel: None,
            },
            SyntheticFixture {
                id: "highlight-sentinel",
                lines: &["选中销售额 1200"],
                canvas: [250, 250, 250, 255],
                text: [255, 255, 255, 255],
                highlight: Some([205, 105, 24, 255]),
                sentinel: Some("EXTERNAL SENTINEL 998877"),
            },
        ]
    }

    fn render_fixture(fixture: &SyntheticFixture) -> Result<(Vec<u8>, i32, i32), OcrFailure> {
        let width = 840_i32;
        let height = if fixture.lines.len() > 1 { 150 } else { 112 };
        let byte_len = usize::try_from(width)
            .ok()
            .and_then(|value| value.checked_mul(usize::try_from(height).ok()?))
            .and_then(|value| value.checked_mul(4))
            .ok_or(OcrFailure::InvalidRegion)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: byte_len as u32,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let memory_dc = unsafe { CreateCompatibleDC(None) };
        if memory_dc.is_invalid() {
            return Err(OcrFailure::CaptureFailed);
        }
        let mut bits = ptr::null_mut::<c_void>();
        let bitmap = match unsafe {
            CreateDIBSection(Some(memory_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        } {
            Ok(bitmap) => bitmap,
            Err(_) => {
                unsafe {
                    let _ = DeleteDC(memory_dc);
                }
                return Err(OcrFailure::CaptureFailed);
            }
        };
        if bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(memory_dc);
            }
            return Err(OcrFailure::CaptureFailed);
        }
        let previous_bitmap = unsafe { SelectObject(memory_dc, bitmap.into()) };
        let font = unsafe {
            CreateFontW(
                -28,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                u32::from(DEFAULT_PITCH.0) | u32::from(FF_DONTCARE.0),
                w!("Microsoft YaHei UI"),
            )
        };
        if font.is_invalid() {
            unsafe {
                let _ = SelectObject(memory_dc, previous_bitmap);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(memory_dc);
            }
            return Err(OcrFailure::CaptureFailed);
        }
        let previous_font = unsafe { SelectObject(memory_dc, font.into()) };
        let mut pixels = vec![0_u8; byte_len];
        fill_bgra(&mut pixels, width as usize, fixture.canvas);
        if let Some(highlight) = fixture.highlight {
            let bottom = 18 + i32::try_from(fixture.lines.len()).unwrap_or(1) * 40;
            fill_test_rect(
                &mut pixels,
                width as usize,
                20,
                12,
                800,
                usize::try_from(bottom).unwrap_or(0),
                highlight,
            );
        }
        unsafe {
            ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), byte_len);
            SetBkMode(memory_dc, TRANSPARENT);
            SetTextColor(memory_dc, colorref(fixture.text));
        }
        let mut rendering_failed = false;
        for (line_index, line) in fixture.lines.iter().enumerate() {
            let wide = line.encode_utf16().collect::<Vec<_>>();
            let y = 22 + i32::try_from(line_index).unwrap_or(0) * 40;
            if !unsafe { TextOutW(memory_dc, 34, y, &wide) }.as_bool() {
                rendering_failed = true;
            }
        }
        if let Some(sentinel) = fixture.sentinel {
            unsafe {
                SetTextColor(memory_dc, colorref([20, 20, 20, 255]));
            }
            let wide = sentinel.encode_utf16().collect::<Vec<_>>();
            if !unsafe { TextOutW(memory_dc, 470, 78, &wide) }.as_bool() {
                rendering_failed = true;
            }
        }
        unsafe {
            ptr::copy_nonoverlapping(bits.cast::<u8>(), pixels.as_mut_ptr(), byte_len);
            let _ = SelectObject(memory_dc, previous_font);
            let _ = SelectObject(memory_dc, previous_bitmap);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory_dc);
        }
        if rendering_failed {
            Err(OcrFailure::CaptureFailed)
        } else {
            Ok((pixels, width, height))
        }
    }

    fn fill_bgra(pixels: &mut [u8], width: usize, value: [u8; 4]) {
        let height = pixels.len() / (width * 4);
        fill_test_rect(pixels, width, 0, 0, width, height, value);
    }

    fn fill_test_rect(
        pixels: &mut [u8],
        width: usize,
        left: usize,
        top: usize,
        right: usize,
        bottom: usize,
        value: [u8; 4],
    ) {
        for y in top..bottom {
            for x in left..right {
                set_test_pixel(pixels, width, x, y, value);
            }
        }
    }

    fn colorref(bgra: [u8; 4]) -> COLORREF {
        COLORREF(u32::from(bgra[2]) | (u32::from(bgra[1]) << 8) | (u32::from(bgra[0]) << 16))
    }

    fn metric_characters(value: &str, preserve_lines: bool) -> Vec<char> {
        normalize_ocr_text(value)
            .chars()
            .filter(|character| {
                if preserve_lines {
                    true
                } else {
                    !character.is_whitespace()
                }
            })
            .flat_map(char::to_lowercase)
            .collect()
    }

    fn character_error_rate(actual: &str, expected: &str, preserve_lines: bool) -> f64 {
        let actual = metric_characters(actual, preserve_lines);
        let expected = metric_characters(expected, preserve_lines);
        levenshtein_distance(&actual, &expected) as f64 / expected.len().max(1) as f64
    }

    fn pass_id(pass: OcrPass) -> &'static str {
        match pass {
            OcrPass::Raw => "raw",
            OcrPass::Adaptive => "adaptive",
            OcrPass::HighlightIsolation => "highlight",
        }
    }

    fn desktop_metrics() -> (i32, i32, i32, i32) {
        unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    }

    #[test]
    fn single_line_drag_gets_a_narrow_padded_region() {
        let (x, y, width, height) = desktop_metrics();
        if width < 400 || height < 200 {
            return;
        }
        let start = POINT {
            x: x + 100,
            y: y + 100,
        };
        let end = POINT {
            x: x + 300,
            y: y + 102,
        };
        let region = drag_region(start, end, 96).unwrap();
        assert_eq!(region.left, x + 92);
        assert_eq!(region.width, 217);
        assert_eq!(region.height, SINGLE_LINE_HALF_HEIGHT * 2);
    }

    #[test]
    fn reversed_drag_produces_the_same_region() {
        let (x, y, width, height) = desktop_metrics();
        if width < 400 || height < 200 {
            return;
        }
        let a = POINT {
            x: x + 100,
            y: y + 100,
        };
        let b = POINT {
            x: x + 300,
            y: y + 102,
        };
        assert_eq!(drag_region(a, b, 96), drag_region(b, a, 96));
    }

    #[test]
    fn crop_padding_scales_with_window_dpi() {
        let (x, y, width, height) = desktop_metrics();
        if width < 500 || height < 300 {
            return;
        }
        let start = POINT {
            x: x + 100,
            y: y + 150,
        };
        let end = POINT {
            x: x + 300,
            y: y + 152,
        };
        let standard = drag_region(start, end, 96).unwrap();
        let high_dpi = drag_region(start, end, 192).unwrap();
        assert_eq!(standard.height, SINGLE_LINE_HALF_HEIGHT * 2);
        assert_eq!(high_dpi.height, SINGLE_LINE_HALF_HEIGHT * 4);
        assert!(high_dpi.width > standard.width);
    }

    #[test]
    fn multiline_crop_uses_the_supplied_client_width() {
        let (x, y, width, height) = desktop_metrics();
        if width < 800 || height < 500 {
            return;
        }
        let start = POINT {
            x: x + 320,
            y: y + 120,
        };
        let end = POINT {
            x: x + 360,
            y: y + 260,
        };
        let bounds = (x + 80, x + 720);
        let region = drag_region_with_bounds(start, end, 96, Some(bounds)).unwrap();
        assert_eq!(region.left, bounds.0 + HORIZONTAL_PADDING);
        assert_eq!(region.width, 640 - HORIZONTAL_PADDING * 2);
    }

    #[test]
    fn normalization_preserves_internal_lines() {
        assert_eq!(
            normalize_ocr_text("  first\r\nsecond  \r\n"),
            "first\nsecond"
        );
    }

    #[test]
    fn normalization_removes_only_engine_inserted_cjk_spacing() {
        assert_eq!(
            normalize_ocr_text("月 度 销 售 额 SUMIFS A2"),
            "月度销售额 SUMIFS A2"
        );
        assert_eq!(normalize_ocr_text("客户 编号"), "客户编号");
        assert_eq!(
            normalize_ocr_text("English words stay apart"),
            "English words stay apart"
        );
    }

    #[test]
    fn small_bgra_regions_use_bilinear_interpolation() {
        let first = [1_u8, 2, 3, 255];
        let second = [5_u8, 6, 7, 255];
        let (output, width, height) = upscale_for_ocr([first, second].concat(), 2, 1).unwrap();
        assert_eq!((width, height), (4, 2));
        let blended = [3_u8, 4, 5, 255];
        let expected_row = [first, blended, second, second].concat();
        assert_eq!(output, [expected_row.clone(), expected_row].concat());
    }

    #[test]
    fn highlighted_rows_are_isolated_as_black_text_on_white() {
        let width = 10_usize;
        let height = 6_usize;
        let highlight = [210_u8, 120, 10, 255];
        let white = [255_u8, 255, 255, 255];
        let mut pixels = vec![255_u8; width * height * 4];
        for y in 1..5 {
            for x in 1..9 {
                set_test_pixel(&mut pixels, width, x, y, highlight);
            }
            set_test_pixel(&mut pixels, width, 4, y, white);
        }

        let normalized = normalize_highlighted_selection(&pixels, width as i32, height as i32)
            .expect("highlight should be detected");
        assert_eq!(test_pixel(&normalized, width, 0, 2), white);
        assert_eq!(test_pixel(&normalized, width, 2, 2), white);
        assert_eq!(test_pixel(&normalized, width, 4, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn neutral_highlight_is_detected_by_border_contrast_and_area() {
        let width = 80_usize;
        let height = 24_usize;
        let highlight = [190_u8, 190, 190, 255];
        let white = [252_u8, 252, 252, 255];
        let black = [20_u8, 20, 20, 255];
        let mut pixels = vec![0_u8; width * height * 4];
        fill_bgra(&mut pixels, width, white);
        fill_test_rect(&mut pixels, width, 5, 5, 75, 19, highlight);
        fill_test_rect(&mut pixels, width, 20, 9, 23, 15, black);

        let normalized = normalize_highlighted_selection(&pixels, width as i32, height as i32)
            .expect("neutral selection should be isolated");
        assert_eq!(test_pixel(&normalized, width, 0, 10), [255, 255, 255, 255]);
        assert_eq!(test_pixel(&normalized, width, 10, 10), [255, 255, 255, 255]);
        assert_eq!(test_pixel(&normalized, width, 21, 10), [0, 0, 0, 255]);
    }

    #[test]
    fn grayscale_fallback_keeps_dark_glyphs_on_white() {
        let pixels = [
            [255_u8, 255, 255, 255],
            [0, 0, 0, 255],
            [255, 255, 255, 255],
        ]
        .concat();
        let normalized = normalize_for_ocr(pixels, 3, 1).unwrap();
        assert_eq!(test_pixel(&normalized, 3, 0, 0), [255, 255, 255, 255]);
        assert_eq!(test_pixel(&normalized, 3, 1, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn quality_score_prefers_readable_cjk_and_latin_text() {
        assert!(ocr_legitimacy_score("销售额 SUMIFS 1200") > ocr_legitimacy_score("??? ¤¤"));
        assert!(ocr_legitimacy_score("销售额") > ocr_legitimacy_score("销???"));
        assert!(ocr_legitimacy_score("Σ ≥ Δτ 計算") > ocr_legitimacy_score("\u{fffd}\u{fffd}\0"));
    }

    #[test]
    fn result_selection_uses_cross_pass_consensus() {
        let candidate = |text: &str| OcrCandidate {
            text: text.to_owned(),
            line_count: 1,
            word_count: 1,
            pass: OcrPass::Raw,
        };
        let selected = choose_ocr_candidates(vec![
            Ok(candidate("销售额")),
            Ok(candidate("销售额")),
            Ok(candidate("销售额 120000000")),
        ])
        .unwrap();
        assert_eq!(selected.into_text(), "销售额");
    }

    fn set_test_pixel(pixels: &mut [u8], width: usize, x: usize, y: usize, value: [u8; 4]) {
        let index = (y * width + x) * 4;
        pixels[index..index + 4].copy_from_slice(&value);
    }

    fn test_pixel(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let index = (y * width + x) * 4;
        pixels[index..index + 4].try_into().unwrap()
    }

    #[test]
    #[ignore = "local Windows OCR capability probe"]
    fn installed_ocr_engine_can_be_created() {
        let _runtime = WindowsRuntimeApartment::initialize().unwrap();
        let languages = OcrEngine::AvailableRecognizerLanguages().unwrap();
        assert!(languages.Size().unwrap() > 0);
        let engines = create_ocr_engines().unwrap();
        let engine = &engines[0];
        eprintln!(
            "ocr_language={}",
            engine
                .RecognizerLanguage()
                .unwrap()
                .LanguageTag()
                .unwrap()
                .to_string_lossy()
        );
    }

    #[test]
    #[ignore = "local Windows OCR pipeline probe"]
    fn blank_bgra_bitmap_runs_through_the_helper_apartment_sequence() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        let mut pixels = vec![255_u8; 320 * 80 * 4];
        for alpha in pixels.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
        let result = recognize_bgra(&pixels, 320, 80);
        unsafe { CoUninitialize() };
        assert_eq!(result, Err(OcrFailure::NoText));
    }

    #[test]
    #[ignore = "local synthetic Windows OCR accuracy harness"]
    fn synthetic_ocr_accuracy_harness() {
        let started = Instant::now();
        let fixtures = synthetic_fixtures();
        let mut newline_cer_total = 0.0_f64;
        let mut compact_cer_total = 0.0_f64;
        let mut exact_total = 0_usize;
        let mut maximum_regret = 0.0_f64;
        let mut failed_total = 0_usize;
        let mut sentinel_leaks = 0_usize;

        for fixture in &fixtures {
            let fixture_started = Instant::now();
            let expected = fixture.lines.join("\n");
            let result = render_fixture(fixture).and_then(|(pixels, width, height)| {
                recognize_pixels_detailed(pixels, width, height)
            });
            let (newline_cer, compact_cer, exact, regret, selected_pass, best_pass, candidates) =
                match result {
                    Ok(selection) => {
                        let selected = &selection.candidates[selection.selected_index].text;
                        if fixture
                            .sentinel
                            .is_some_and(|sentinel| selected.contains(sentinel))
                        {
                            sentinel_leaks += 1;
                        }
                        let newline_cer = character_error_rate(selected, &expected, true);
                        let compact_cer = character_error_rate(selected, &expected, false);
                        let (best_index, best_cer) = selection
                            .candidates
                            .iter()
                            .enumerate()
                            .map(|(index, candidate)| {
                                (
                                    index,
                                    character_error_rate(&candidate.text, &expected, true),
                                )
                            })
                            .min_by(|left, right| left.1.total_cmp(&right.1))
                            .unwrap_or((selection.selected_index, newline_cer));
                        (
                            newline_cer,
                            compact_cer,
                            normalize_ocr_text(selected) == normalize_ocr_text(&expected),
                            (newline_cer - best_cer).max(0.0),
                            pass_id(selection.candidates[selection.selected_index].pass),
                            pass_id(selection.candidates[best_index].pass),
                            selection.candidates.len(),
                        )
                    }
                    Err(_) => {
                        failed_total += 1;
                        (1.0, 1.0, false, 1.0, "none", "none", 0)
                    }
                };
            newline_cer_total += newline_cer;
            compact_cer_total += compact_cer;
            exact_total += usize::from(exact);
            maximum_regret = maximum_regret.max(regret);
            eprintln!(
                "ocr_fixture id={} newline_cer={:.4} compact_cer={:.4} exact={} elapsed_ms={} regret={:.4} selected_pass={} best_pass={} candidates={}",
                fixture.id,
                newline_cer,
                compact_cer,
                exact,
                fixture_started.elapsed().as_millis(),
                regret,
                selected_pass,
                best_pass,
                candidates
            );
        }

        let count = fixtures.len() as f64;
        eprintln!(
            "ocr_summary fixtures={} failed={} mean_newline_cer={:.4} mean_compact_cer={:.4} exact={} total_ms={} max_regret={:.4} sentinel_leaks={}",
            fixtures.len(),
            failed_total,
            newline_cer_total / count,
            compact_cer_total / count,
            exact_total,
            started.elapsed().as_millis(),
            maximum_regret,
            sentinel_leaks
        );
        assert_eq!(
            failed_total, 0,
            "all synthetic OCR fixtures must return text"
        );
        assert_eq!(
            sentinel_leaks, 0,
            "selected OCR text leaked fixture sentinel content"
        );
        assert!(
            compact_cer_total / count <= 0.15,
            "mean compact CER exceeded the guarded baseline"
        );
        assert!(
            maximum_regret <= 0.06,
            "candidate selection regret regressed"
        );
        assert!(exact_total >= 3, "exact-match fixture count regressed");
    }
}
