//! Native Windows application icon extraction and small persistent cache.
//!
//! The cache is deliberately separate from notes: executable paths stay local
//! to this file and are never sent to the AI or returned to the webview.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};

const CACHE_FILE_NAME: &str = "source-icons.json";
const MAX_ICON_BYTES: usize = 256 * 1024;
const CACHE_TOUCH_INTERVAL_NS: u128 = 24 * 60 * 60 * 1_000_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IconCacheEntry {
    key: String,
    display_name: String,
    file_size: u64,
    modified_ns: u128,
    icon_data_url: String,
    last_used_ns: u128,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IconCacheFile {
    entries: Vec<IconCacheEntry>,
}

fn cache_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn cache_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(CACHE_FILE_NAME)
}

fn normalized_path(path: &Path) -> Option<(PathBuf, String)> {
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let canonical = fs::canonicalize(path)
        .ok()
        .unwrap_or_else(|| path.to_path_buf());
    let text = canonical
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .to_ascii_lowercase();
    (text.ends_with(".exe")).then_some((canonical, text))
}

fn modified_ns(path: &Path) -> u128 {
    path.metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos())
}

fn read_cache(path: &Path) -> IconCacheFile {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_cache(path: &Path, cache: &IconCacheFile) {
    let Ok(bytes) = serde_json::to_vec(cache) else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let temporary = path.with_extension("json.tmp");
    if fs::write(&temporary, bytes).is_ok() {
        let _ = fs::remove_file(path);
        let _ = fs::rename(temporary, path);
    }
}

fn display_name(value: Option<&str>) -> String {
    let raw = value
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("未知应用")
        .trim()
        .to_owned();
    let normalized = raw
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .replace([' ', '_', '-'], "");
    if normalized.contains("wxwork") || normalized.contains("wecom") || raw.contains("企业微信")
    {
        return "企业微信".to_owned();
    }
    if normalized.contains("chrome") || normalized.contains("msedge") || normalized.contains("edge")
    {
        return "浏览器".to_owned();
    }
    if normalized.contains("excel") {
        return "Excel".to_owned();
    }
    if normalized.contains("winword") || normalized == "word" {
        return "Word".to_owned();
    }
    let suffix_start = raw.len().saturating_sub(4);
    if raw
        .get(suffix_start..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
    {
        raw[..suffix_start].to_owned()
    } else {
        raw
    }
}

pub(crate) fn resolve(
    cache_dir: &Path,
    executable_path: Option<&str>,
    source_app: Option<&str>,
) -> Option<String> {
    let path = Path::new(executable_path?);
    let (canonical, key) = normalized_path(path)?;
    let metadata = canonical.metadata().ok()?;
    let file_size = metadata.len();
    let modified_ns = modified_ns(&canonical);
    let display_name = display_name(source_app);
    let _guard = cache_lock().lock().ok()?;
    let cache_file = cache_path(cache_dir);
    let mut cache = read_cache(&cache_file);
    if let Some(entry) = cache.entries.iter_mut().find(|entry| {
        entry.key == key
            && entry.file_size == file_size
            && entry.modified_ns == modified_ns
            && entry.icon_data_url.starts_with("data:image/png;base64,")
    }) {
        // Older builds stored unknown applications as `Process.exe`, while
        // notes store the presentation name without the executable suffix.
        // Repair the cache entry on use so existing portable profiles keep
        // working without persisting executable paths in note metadata.
        let now = now_ns();
        let should_persist = entry.display_name != display_name
            || now.saturating_sub(entry.last_used_ns) >= CACHE_TOUCH_INTERVAL_NS;
        entry.display_name.clone_from(&display_name);
        if should_persist {
            entry.last_used_ns = now;
        }
        let result = entry.icon_data_url.clone();
        if should_persist {
            write_cache(&cache_file, &cache);
        }
        return Some(result);
    }

    let icon_data_url = extract_icon_data_url(&canonical)?;
    let entry = IconCacheEntry {
        key,
        display_name,
        file_size,
        modified_ns,
        icon_data_url: icon_data_url.clone(),
        last_used_ns: now_ns(),
    };
    cache.entries.retain(|item| item.key != entry.key);
    cache.entries.push(entry);
    cache
        .entries
        .sort_by_key(|item| std::cmp::Reverse(item.last_used_ns));
    cache.entries.truncate(64);
    write_cache(&cache_file, &cache);
    Some(icon_data_url)
}

pub(crate) fn lookup_by_display_names(
    cache_dir: &Path,
    source_apps: &[String],
) -> HashMap<String, String> {
    let wanted = source_apps
        .iter()
        .map(|value| display_name(Some(value)).to_ascii_lowercase())
        .collect::<Vec<_>>();
    let _guard = match cache_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return HashMap::new(),
    };
    let cache_file = cache_path(cache_dir);
    let mut cache = read_cache(&cache_file);
    let mut result = HashMap::new();
    let mut should_persist = false;
    let now = now_ns();
    for entry in &mut cache.entries {
        let cached_display_name = display_name(Some(&entry.display_name)).to_ascii_lowercase();
        if let Some(index) = wanted
            .iter()
            .position(|value| value == &cached_display_name)
        {
            let next_display_name = display_name(Some(&source_apps[index]));
            let should_touch = entry.display_name != next_display_name
                || now.saturating_sub(entry.last_used_ns) >= CACHE_TOUCH_INTERVAL_NS;
            entry.display_name = next_display_name;
            if should_touch {
                entry.last_used_ns = now;
                should_persist = true;
            }
            result.insert(source_apps[index].clone(), entry.icon_data_url.clone());
        }
    }
    if should_persist {
        write_cache(&cache_file, &cache);
    }
    result
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos())
}

#[cfg(windows)]
fn extract_icon_data_url(path: &Path) -> Option<String> {
    use std::{mem::size_of, os::windows::ffi::OsStrExt};
    use windows::{
        Win32::{
            Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
            UI::Shell::{ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW},
            UI::WindowsAndMessaging::{DestroyIcon, HICON},
        },
        core::PCWSTR,
    };

    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut file_info = SHFILEINFOW::default();
    let flags = SHGFI_ICON | SHGFI_LARGEICON;
    let result = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut file_info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    let icon = if result != 0 && !file_info.hIcon.0.is_null() {
        file_info.hIcon
    } else {
        let mut large_icon = HICON::default();
        let extracted =
            unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large_icon), None, 1) };
        if extracted == 0 || large_icon.0.is_null() {
            return None;
        }
        large_icon
    };
    let encoded = unsafe { icon_to_png(icon) };
    unsafe {
        let _ = DestroyIcon(icon);
    }
    let bytes = encoded?;
    (bytes.len() <= MAX_ICON_BYTES)
        .then(|| format!("data:image/png;base64,{}", BASE64.encode(bytes)))
}

#[cfg(windows)]
unsafe fn icon_to_png(icon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Vec<u8>> {
    use std::{io::Cursor, mem::size_of};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HGDIOBJ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};
    let mut icon_info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut icon_info) }.ok()?;
    let color_bitmap = icon_info.hbmColor;
    let mask_bitmap = icon_info.hbmMask;
    let result = (|| unsafe {
        let mut bitmap = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(color_bitmap.0),
            size_of::<BITMAP>() as i32,
            Some((&mut bitmap as *mut BITMAP).cast()),
        ) == 0
        {
            return None;
        }
        let width = bitmap.bmWidth.clamp(1, 128);
        let height = bitmap.bmHeight.clamp(1, 128);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0_u8; width as usize * height as usize * 4];
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let copied = GetDIBits(
            dc,
            color_bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        if copied == 0 {
            return None;
        }
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let mut output = Cursor::new(Vec::new());
        let mut encoder = png::Encoder::new(&mut output, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .ok()?
            .write_image_data(&pixels)
            .ok()?;
        Some(output.into_inner())
    })();
    unsafe {
        let _ = DeleteObject(HGDIOBJ(color_bitmap.0));
        let _ = DeleteObject(HGDIOBJ(mask_bitmap.0));
    }
    result
}

#[cfg(not(windows))]
fn extract_icon_data_url(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_collapse_known_process_aliases() {
        assert_eq!(display_name(Some("WXWork.exe")), "企业微信");
        assert_eq!(display_name(Some("WXWorkWeb.exe")), "企业微信");
        assert_eq!(display_name(Some("chrome.exe")), "浏览器");
        assert_eq!(display_name(Some("ChatGPT.exe")), "ChatGPT");
        assert_eq!(display_name(Some("ChatGPT.EXE")), "ChatGPT");
        assert_eq!(display_name(Some("ChatGPT.ExE")), "ChatGPT");
        assert_eq!(display_name(Some("ChatGPT")), "ChatGPT");
    }

    #[test]
    fn lookup_repairs_legacy_executable_display_name() {
        let root = std::env::temp_dir().join(format!(
            "shiyong-source-icons-{}-{}",
            std::process::id(),
            now_ns()
        ));
        fs::create_dir_all(&root).unwrap();
        let cache_file = cache_path(&root);
        write_cache(
            &cache_file,
            &IconCacheFile {
                entries: vec![IconCacheEntry {
                    key: r"c:\apps\chatgpt.exe".to_owned(),
                    display_name: "ChatGPT.exe".to_owned(),
                    file_size: 1,
                    modified_ns: 1,
                    icon_data_url: "data:image/png;base64,aWNvbg==".to_owned(),
                    last_used_ns: 1,
                }],
            },
        );

        let icons = lookup_by_display_names(&root, &["ChatGPT".to_owned()]);

        assert_eq!(
            icons.get("ChatGPT").map(String::as_str),
            Some("data:image/png;base64,aWNvbg==")
        );
        let repaired = read_cache(&cache_file);
        assert_eq!(repaired.entries[0].display_name, "ChatGPT");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recent_lookup_does_not_touch_cache_entry() {
        let root = std::env::temp_dir().join(format!(
            "shiyong-source-icons-recent-{}-{}",
            std::process::id(),
            now_ns()
        ));
        fs::create_dir_all(&root).unwrap();
        let cache_file = cache_path(&root);
        let last_used_ns = now_ns();
        write_cache(
            &cache_file,
            &IconCacheFile {
                entries: vec![IconCacheEntry {
                    key: r"c:\apps\chatgpt.exe".to_owned(),
                    display_name: "ChatGPT".to_owned(),
                    file_size: 1,
                    modified_ns: 1,
                    icon_data_url: "data:image/png;base64,aWNvbg==".to_owned(),
                    last_used_ns,
                }],
            },
        );

        let icons = lookup_by_display_names(&root, &["ChatGPT".to_owned()]);

        assert!(icons.contains_key("ChatGPT"));
        let unchanged = read_cache(&cache_file);
        assert_eq!(unchanged.entries[0].last_used_ns, last_used_ns);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn extracts_enterprise_wechat_icon_when_installed() {
        let path = PathBuf::from(r"C:\Program Files (x86)\WXWork\WXWork.exe");
        if !path.is_file() {
            return;
        }
        let icon = extract_icon_data_url(&path).expect("Enterprise WeChat should expose an icon");
        assert!(icon.starts_with("data:image/png;base64,iVBOR"));
    }
}
