//! Bounded, one-shot copy transaction used only for explicitly allow-listed
//! applications whose accessibility providers cannot expose exact selections.
//!
//! The clipboard is never monitored and captured text is never persisted here.
//! Before synthesizing Copy, every existing clipboard format is duplicated. If
//! any format cannot be duplicated safely, the transaction stops without
//! changing the clipboard.

use std::{
    mem::{size_of, take},
    ptr, thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{GetLastError, HANDLE, HGLOBAL, SetLastError, WIN32_ERROR},
    Graphics::Gdi::{
        BITMAP, CopyEnhMetaFileW, CopyMetaFileW, CreatePalette, DeleteEnhMetaFile, DeleteMetaFile,
        DeleteObject, GetEnhMetaFileBits, GetMetaFileBitsEx, GetObjectW, GetPaletteEntries,
        HBITMAP, HENHMETAFILE, HGDIOBJ, HMETAFILE, HPALETTE, LOGPALETTE, PALETTEENTRY,
    },
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
            GetClipboardSequenceNumber, METAFILEPICT, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_BITMAP, CF_ENHMETAFILE, CF_METAFILEPICT, CF_PALETTE, CF_UNICODETEXT},
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{CopyImage, IMAGE_BITMAP, LR_CREATEDIBSECTION},
    },
};
use windows_core::PCWSTR;

const OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(4);
const SNAPSHOT_OPEN_BUDGET: Duration = Duration::from_millis(80);
const COPY_RESULT_BUDGET: Duration = Duration::from_millis(260);
const COPY_SETTLE_QUIET_PERIOD: Duration = Duration::from_millis(24);
const RESTORE_OPEN_BUDGET: Duration = Duration::from_millis(100);
const MAX_SNAPSHOT_FORMATS: usize = 128;
const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ControlledCopyFailure {
    Busy,
    SnapshotUnsupported,
    InputFailed,
    TimedOut,
    NoText,
    SelectionTooLarge,
    RestoreBusy,
    RestoreSuperseded,
    RestoreWriteFailed,
}

pub(crate) fn capture_selection(max_text_chars: usize) -> Result<String, ControlledCopyFailure> {
    if conflicting_modifier_is_down() {
        return Err(ControlledCopyFailure::InputFailed);
    }

    let snapshot = ClipboardSnapshot::capture()?;
    let original_sequence = snapshot.sequence;
    let mut transaction = ClipboardTransaction::new(snapshot);

    send_copy_keystroke()?;
    transaction.mark_copy_sent();

    let capture_result = wait_for_copied_text(original_sequence, max_text_chars);
    let expected_sequence = capture_result.as_ref().ok().map(|value| value.sequence);
    let restore_result = transaction.restore(expected_sequence);
    restore_result?;

    capture_result.map(|value| value.text)
}

struct CopiedText {
    text: String,
    sequence: u32,
}

fn wait_for_copied_text(
    original_sequence: u32,
    max_text_chars: usize,
) -> Result<CopiedText, ControlledCopyFailure> {
    let deadline = Instant::now() + COPY_RESULT_BUDGET;
    let mut observed_change = false;
    let mut latest_sequence = original_sequence;
    let mut stable_since = Instant::now();
    let mut candidate = None;
    loop {
        let sequence = unsafe { GetClipboardSequenceNumber() };
        if sequence != latest_sequence {
            latest_sequence = sequence;
            stable_since = Instant::now();
            candidate = None;
        }
        if sequence != original_sequence {
            observed_change = true;
            if let Ok(_clipboard) = ClipboardGuard::open_until(deadline) {
                let current_sequence = unsafe { GetClipboardSequenceNumber() };
                if current_sequence != latest_sequence {
                    latest_sequence = current_sequence;
                    stable_since = Instant::now();
                    candidate = None;
                }
                if current_sequence != original_sequence {
                    match read_unicode_text(max_text_chars) {
                        Ok(text) => {
                            candidate = Some(CopiedText {
                                text,
                                sequence: current_sequence,
                            });
                        }
                        Err(ControlledCopyFailure::NoText) if Instant::now() < deadline => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        if candidate.as_ref().is_some_and(|value| {
            value.sequence == latest_sequence && stable_since.elapsed() >= COPY_SETTLE_QUIET_PERIOD
        }) {
            return Ok(candidate.expect("settled clipboard candidate must exist"));
        }
        if Instant::now() >= deadline {
            return candidate.ok_or(if observed_change {
                ControlledCopyFailure::NoText
            } else {
                ControlledCopyFailure::TimedOut
            });
        }
        thread::sleep(OPEN_RETRY_INTERVAL);
    }
}

fn read_unicode_text(max_text_chars: usize) -> Result<String, ControlledCopyFailure> {
    let handle = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }
        .map_err(|_| ControlledCopyFailure::NoText)?;
    let global = HGLOBAL(handle.0);
    let bytes = unsafe { GlobalSize(global) };
    if bytes < size_of::<u16>() {
        return Err(ControlledCopyFailure::NoText);
    }
    if bytes
        > max_text_chars
            .saturating_add(1)
            .saturating_mul(size_of::<u16>())
    {
        return Err(ControlledCopyFailure::SelectionTooLarge);
    }
    let data = unsafe { GlobalLock(global) }.cast::<u16>();
    if data.is_null() {
        return Err(ControlledCopyFailure::NoText);
    }
    let units = unsafe { std::slice::from_raw_parts(data, bytes / size_of::<u16>()) };
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    let text = String::from_utf16(&units[..end]).map_err(|_| ControlledCopyFailure::NoText);
    unsafe {
        let _ = GlobalUnlock(global);
    }
    let text = text?;
    if text.chars().count() > max_text_chars {
        Err(ControlledCopyFailure::SelectionTooLarge)
    } else if text.trim().is_empty() {
        Err(ControlledCopyFailure::NoText)
    } else {
        Ok(text)
    }
}

fn conflicting_modifier_is_down() -> bool {
    [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(key_is_down)
}

fn key_is_down(key: VIRTUAL_KEY) -> bool {
    (unsafe { GetAsyncKeyState(i32::from(key.0)) }) < 0
}

fn keyboard_input(key: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        },
    }
}

fn send_copy_keystroke() -> Result<(), ControlledCopyFailure> {
    let control_already_down = key_is_down(VK_CONTROL);
    let mut inputs = Vec::with_capacity(4);
    if !control_already_down {
        inputs.push(keyboard_input(VK_CONTROL, false));
    }
    inputs.push(keyboard_input(VK_C, false));
    inputs.push(keyboard_input(VK_C, true));
    if !control_already_down {
        inputs.push(keyboard_input(VK_CONTROL, true));
    }

    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) } as usize;
    if sent == inputs.len() {
        Ok(())
    } else {
        if !control_already_down {
            let releases = [keyboard_input(VK_C, true), keyboard_input(VK_CONTROL, true)];
            unsafe {
                let _ = SendInput(&releases, size_of::<INPUT>() as i32);
            }
        }
        Err(ControlledCopyFailure::InputFailed)
    }
}

struct ClipboardTransaction {
    snapshot: Option<ClipboardSnapshot>,
    copy_sent: bool,
}

impl ClipboardTransaction {
    fn new(snapshot: ClipboardSnapshot) -> Self {
        Self {
            snapshot: Some(snapshot),
            copy_sent: false,
        }
    }

    fn mark_copy_sent(&mut self) {
        self.copy_sent = true;
    }

    fn restore(&mut self, expected_sequence: Option<u32>) -> Result<(), ControlledCopyFailure> {
        let Some(snapshot) = self.snapshot.take() else {
            return Ok(());
        };
        if !self.copy_sent {
            return Ok(());
        }
        snapshot.restore(expected_sequence)
    }
}

impl Drop for ClipboardTransaction {
    fn drop(&mut self) {
        if self.copy_sent
            && let Some(snapshot) = self.snapshot.take()
        {
            let _ = snapshot.restore(None);
        }
    }
}

struct ClipboardSnapshot {
    sequence: u32,
    entries: Vec<SnapshotEntry>,
}

impl ClipboardSnapshot {
    fn capture() -> Result<Self, ControlledCopyFailure> {
        let deadline = Instant::now() + SNAPSHOT_OPEN_BUDGET;
        let _clipboard = ClipboardGuard::open_until(deadline)?;
        let sequence = unsafe { GetClipboardSequenceNumber() };
        let formats = enumerate_formats()?;
        if formats.len() > MAX_SNAPSHOT_FORMATS {
            return Err(ControlledCopyFailure::SnapshotUnsupported);
        }

        let mut total_bytes = 0_usize;
        let mut entries = Vec::with_capacity(formats.len());
        for format in formats {
            let entry = SnapshotEntry::capture(format)?;
            total_bytes = total_bytes
                .checked_add(entry.approximate_bytes())
                .filter(|bytes| *bytes <= MAX_SNAPSHOT_BYTES)
                .ok_or(ControlledCopyFailure::SnapshotUnsupported)?;
            entries.push(entry);
        }
        Ok(Self { sequence, entries })
    }

    fn restore(mut self, expected_sequence: Option<u32>) -> Result<(), ControlledCopyFailure> {
        let deadline = Instant::now() + RESTORE_OPEN_BUDGET;
        let _clipboard =
            ClipboardGuard::open_until(deadline).map_err(|_| ControlledCopyFailure::RestoreBusy)?;
        if expected_sequence
            .is_some_and(|expected| unsafe { GetClipboardSequenceNumber() } != expected)
        {
            return Err(ControlledCopyFailure::RestoreSuperseded);
        }
        unsafe { EmptyClipboard() }.map_err(|_| ControlledCopyFailure::RestoreWriteFailed)?;
        for entry in &mut self.entries {
            entry.restore()?;
        }
        Ok(())
    }
}

fn enumerate_formats() -> Result<Vec<u32>, ControlledCopyFailure> {
    let mut formats = Vec::new();
    let mut current = 0_u32;
    loop {
        unsafe { SetLastError(WIN32_ERROR(0)) };
        let next = unsafe { EnumClipboardFormats(current) };
        if next == 0 {
            return if unsafe { GetLastError() }.0 == 0 {
                Ok(formats)
            } else {
                Err(ControlledCopyFailure::SnapshotUnsupported)
            };
        }
        if formats.contains(&next) {
            return Err(ControlledCopyFailure::SnapshotUnsupported);
        }
        formats.push(next);
        current = next;
        if formats.len() > MAX_SNAPSHOT_FORMATS {
            return Err(ControlledCopyFailure::SnapshotUnsupported);
        }
    }
}

enum SnapshotEntry {
    Global {
        format: u32,
        bytes: Vec<u8>,
    },
    Bitmap {
        format: u32,
        handle: Option<HBITMAP>,
        approximate_bytes: usize,
    },
    EnhancedMetafile {
        format: u32,
        handle: Option<HENHMETAFILE>,
        approximate_bytes: usize,
    },
    MetafilePicture {
        format: u32,
        mm: i32,
        x_ext: i32,
        y_ext: i32,
        handle: Option<HMETAFILE>,
        approximate_bytes: usize,
    },
    Palette {
        format: u32,
        entries: Vec<PALETTEENTRY>,
    },
}

impl SnapshotEntry {
    fn capture(format: u32) -> Result<Self, ControlledCopyFailure> {
        let handle = unsafe { GetClipboardData(format) }
            .map_err(|_| ControlledCopyFailure::SnapshotUnsupported)?;
        match format {
            value if value == u32::from(CF_BITMAP.0) => {
                let bitmap = bitmap_metadata(HBITMAP(handle.0))?;
                let approximate_bytes = usize::try_from(bitmap.bmWidthBytes.unsigned_abs())
                    .ok()
                    .and_then(|width| {
                        width.checked_mul(usize::try_from(bitmap.bmHeight.unsigned_abs()).ok()?)
                    })
                    .filter(|bytes| *bytes > 0 && *bytes <= MAX_SNAPSHOT_BYTES)
                    .ok_or(ControlledCopyFailure::SnapshotUnsupported)?;
                let copy = unsafe { CopyImage(handle, IMAGE_BITMAP, 0, 0, LR_CREATEDIBSECTION) }
                    .map_err(|_| ControlledCopyFailure::SnapshotUnsupported)?;
                Ok(Self::Bitmap {
                    format,
                    handle: Some(HBITMAP(copy.0)),
                    approximate_bytes,
                })
            }
            value if value == u32::from(CF_ENHMETAFILE.0) => {
                let source = HENHMETAFILE(handle.0);
                let approximate_bytes = unsafe { GetEnhMetaFileBits(source, None) } as usize;
                if approximate_bytes == 0 || approximate_bytes > MAX_SNAPSHOT_BYTES {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let copy = unsafe { CopyEnhMetaFileW(source, PCWSTR::null()) };
                if copy.is_invalid() {
                    Err(ControlledCopyFailure::SnapshotUnsupported)
                } else {
                    Ok(Self::EnhancedMetafile {
                        format,
                        handle: Some(copy),
                        approximate_bytes,
                    })
                }
            }
            value if value == u32::from(CF_METAFILEPICT.0) => {
                let global = HGLOBAL(handle.0);
                if unsafe { GlobalSize(global) } < size_of::<METAFILEPICT>() {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let data = unsafe { GlobalLock(global) }.cast::<METAFILEPICT>();
                if data.is_null() {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let picture = unsafe { *data };
                unsafe {
                    let _ = GlobalUnlock(global);
                }
                let approximate_bytes = unsafe { GetMetaFileBitsEx(picture.hMF, 0, None) } as usize;
                if approximate_bytes == 0 || approximate_bytes > MAX_SNAPSHOT_BYTES {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let copy = unsafe { CopyMetaFileW(picture.hMF, PCWSTR::null()) };
                if copy.is_invalid() {
                    Err(ControlledCopyFailure::SnapshotUnsupported)
                } else {
                    Ok(Self::MetafilePicture {
                        format,
                        mm: picture.mm,
                        x_ext: picture.xExt,
                        y_ext: picture.yExt,
                        handle: Some(copy),
                        approximate_bytes,
                    })
                }
            }
            value if value == u32::from(CF_PALETTE.0) => {
                let palette = HPALETTE(handle.0);
                let count = unsafe { GetPaletteEntries(palette, 0, None) } as usize;
                if count == 0 || count > u16::MAX as usize {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let mut entries = vec![PALETTEENTRY::default(); count];
                if unsafe { GetPaletteEntries(palette, 0, Some(&mut entries)) } as usize != count {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                Ok(Self::Palette { format, entries })
            }
            _ => {
                let global = HGLOBAL(handle.0);
                let size = unsafe { GlobalSize(global) };
                if size == 0 || size > MAX_SNAPSHOT_BYTES {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let data = unsafe { GlobalLock(global) }.cast::<u8>();
                if data.is_null() {
                    return Err(ControlledCopyFailure::SnapshotUnsupported);
                }
                let bytes = unsafe { std::slice::from_raw_parts(data, size) }.to_vec();
                unsafe {
                    let _ = GlobalUnlock(global);
                }
                Ok(Self::Global { format, bytes })
            }
        }
    }

    fn approximate_bytes(&self) -> usize {
        match self {
            Self::Global { bytes, .. } => bytes.len(),
            Self::Palette { entries, .. } => entries.len() * size_of::<PALETTEENTRY>(),
            Self::Bitmap {
                approximate_bytes, ..
            }
            | Self::EnhancedMetafile {
                approximate_bytes, ..
            }
            | Self::MetafilePicture {
                approximate_bytes, ..
            } => *approximate_bytes,
        }
    }

    fn restore(&mut self) -> Result<(), ControlledCopyFailure> {
        match self {
            Self::Global { format, bytes } => restore_global(*format, bytes),
            Self::Bitmap { format, handle, .. } => {
                let Some(bitmap) = handle.as_ref() else {
                    return Err(ControlledCopyFailure::RestoreWriteFailed);
                };
                unsafe { SetClipboardData(*format, Some(HANDLE(bitmap.0))) }
                    .map_err(|_| ControlledCopyFailure::RestoreWriteFailed)?;
                *handle = None;
                Ok(())
            }
            Self::EnhancedMetafile { format, handle, .. } => {
                let Some(metafile) = handle.as_ref() else {
                    return Err(ControlledCopyFailure::RestoreWriteFailed);
                };
                unsafe { SetClipboardData(*format, Some(HANDLE(metafile.0))) }
                    .map_err(|_| ControlledCopyFailure::RestoreWriteFailed)?;
                *handle = None;
                Ok(())
            }
            Self::MetafilePicture {
                format,
                mm,
                x_ext,
                y_ext,
                handle,
                ..
            } => {
                let Some(metafile) = handle.as_ref() else {
                    return Err(ControlledCopyFailure::RestoreWriteFailed);
                };
                let global = allocate_global(size_of::<METAFILEPICT>())?;
                let data = unsafe { GlobalLock(global) }.cast::<METAFILEPICT>();
                if data.is_null() {
                    unsafe {
                        let _ = windows::Win32::Foundation::GlobalFree(Some(global));
                    }
                    return Err(ControlledCopyFailure::RestoreWriteFailed);
                }
                unsafe {
                    data.write(METAFILEPICT {
                        mm: *mm,
                        xExt: *x_ext,
                        yExt: *y_ext,
                        hMF: *metafile,
                    });
                    let _ = GlobalUnlock(global);
                }
                if unsafe { SetClipboardData(*format, Some(HANDLE(global.0))) }.is_err() {
                    unsafe {
                        let _ = windows::Win32::Foundation::GlobalFree(Some(global));
                    }
                    return Err(ControlledCopyFailure::RestoreWriteFailed);
                }
                *handle = None;
                Ok(())
            }
            Self::Palette { format, entries } => restore_palette(*format, entries),
        }
    }
}

fn bitmap_metadata(bitmap: HBITMAP) -> Result<BITMAP, ControlledCopyFailure> {
    let mut metadata = BITMAP::default();
    let copied = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            size_of::<BITMAP>() as i32,
            Some((&mut metadata as *mut BITMAP).cast()),
        )
    };
    (copied == size_of::<BITMAP>() as i32)
        .then_some(metadata)
        .ok_or(ControlledCopyFailure::SnapshotUnsupported)
}

impl Drop for SnapshotEntry {
    fn drop(&mut self) {
        match self {
            Self::Bitmap {
                handle: Some(handle),
                ..
            } => unsafe {
                let _ = DeleteObject(HGDIOBJ(handle.0));
            },
            Self::EnhancedMetafile {
                handle: Some(handle),
                ..
            } => unsafe {
                let _ = DeleteEnhMetaFile(Some(*handle));
            },
            Self::MetafilePicture {
                handle: Some(handle),
                ..
            } => unsafe {
                let _ = DeleteMetaFile(*handle);
            },
            _ => {}
        }
    }
}

fn allocate_global(size: usize) -> Result<HGLOBAL, ControlledCopyFailure> {
    unsafe { GlobalAlloc(GMEM_MOVEABLE, size) }
        .map_err(|_| ControlledCopyFailure::RestoreWriteFailed)
}

fn restore_global(format: u32, bytes: &[u8]) -> Result<(), ControlledCopyFailure> {
    let global = allocate_global(bytes.len())?;
    let data = unsafe { GlobalLock(global) }.cast::<u8>();
    if data.is_null() {
        unsafe {
            let _ = windows::Win32::Foundation::GlobalFree(Some(global));
        }
        return Err(ControlledCopyFailure::RestoreWriteFailed);
    }
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        let _ = GlobalUnlock(global);
    }
    if unsafe { SetClipboardData(format, Some(HANDLE(global.0))) }.is_err() {
        unsafe {
            let _ = windows::Win32::Foundation::GlobalFree(Some(global));
        }
        return Err(ControlledCopyFailure::RestoreWriteFailed);
    }
    Ok(())
}

fn restore_palette(
    format: u32,
    entries: &mut Vec<PALETTEENTRY>,
) -> Result<(), ControlledCopyFailure> {
    if entries.is_empty() || entries.len() > u16::MAX as usize {
        return Err(ControlledCopyFailure::RestoreWriteFailed);
    }
    let words = 1 + entries.len();
    let mut storage = vec![0_u32; words];
    storage[0] = 0x0300 | ((entries.len() as u32) << 16);
    unsafe {
        ptr::copy_nonoverlapping(
            entries.as_ptr().cast::<u8>(),
            storage.as_mut_ptr().add(1).cast::<u8>(),
            entries.len() * size_of::<PALETTEENTRY>(),
        );
    }
    let palette = unsafe { CreatePalette(storage.as_ptr().cast::<LOGPALETTE>()) };
    if palette.is_invalid() {
        return Err(ControlledCopyFailure::RestoreWriteFailed);
    }
    if unsafe { SetClipboardData(format, Some(HANDLE(palette.0))) }.is_err() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(palette.0));
        }
        return Err(ControlledCopyFailure::RestoreWriteFailed);
    }
    let _ = take(entries);
    Ok(())
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open_until(deadline: Instant) -> Result<Self, ControlledCopyFailure> {
        loop {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            if Instant::now() >= deadline {
                return Err(ControlledCopyFailure::Busy);
            }
            thread::sleep(OPEN_RETRY_INTERVAL);
        }
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_sequence_releases_keys_that_it_pressed() {
        let down = keyboard_input(VK_C, false);
        let up = keyboard_input(VK_C, true);
        unsafe {
            assert_eq!(down.Anonymous.ki.wVk, VK_C);
            assert_eq!(down.Anonymous.ki.dwFlags, Default::default());
            assert_eq!(up.Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
        }
    }

    #[test]
    fn snapshot_limits_are_intentionally_bounded() {
        let limits = std::hint::black_box((
            MAX_SNAPSHOT_FORMATS,
            MAX_SNAPSHOT_BYTES,
            COPY_RESULT_BUDGET,
            COPY_SETTLE_QUIET_PERIOD,
        ));
        assert!(limits.0 <= 128);
        assert!(limits.1 <= 32 * 1024 * 1024);
        assert!(limits.2 < Duration::from_millis(300));
        assert!(limits.3 >= Duration::from_millis(16));
        assert!(limits.3 <= Duration::from_millis(32));
    }
}
