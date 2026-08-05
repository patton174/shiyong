use std::path::Path;

const STARTUP_ARGUMENT: &str = "--startup-hidden";

pub(crate) fn command(executable: &Path, start_minimized: bool) -> String {
    let executable = executable.to_string_lossy().replace('"', "");
    if start_minimized {
        format!("\"{executable}\" {STARTUP_ARGUMENT}")
    } else {
        format!("\"{executable}\"")
    }
}

pub(crate) fn is_startup_launch() -> bool {
    std::env::args_os().any(|argument| argument == STARTUP_ARGUMENT)
}

#[cfg(windows)]
pub(crate) fn set_start_on_login(
    enabled: bool,
    executable: &Path,
    start_minimized: bool,
) -> Result<(), String> {
    use std::{mem::size_of, slice};
    use windows::{
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
            System::Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
                RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
            },
        },
        core::{PCWSTR, w},
    };

    const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const VALUE_NAME: PCWSTR = w!("Shiyong");

    let mut key = HKEY::default();
    let open_result = if enabled {
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        }
    } else {
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE, &mut key) }
    };

    if !enabled && open_result == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if open_result != ERROR_SUCCESS {
        return Err(format!(
            "无法访问 Windows 启动项（错误代码 {}）。",
            open_result.0
        ));
    }

    let result = if enabled {
        let value = command(executable, start_minimized)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let bytes = unsafe {
            slice::from_raw_parts(value.as_ptr().cast::<u8>(), value.len() * size_of::<u16>())
        };
        unsafe { RegSetValueExW(key, VALUE_NAME, None, REG_SZ, Some(bytes)) }
    } else {
        unsafe { RegDeleteValueW(key, VALUE_NAME) }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }

    if result == ERROR_SUCCESS || (!enabled && result == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(format!(
            "无法更新 Windows 启动项（错误代码 {}）。",
            result.0
        ))
    }
}

#[cfg(not(windows))]
pub(crate) fn set_start_on_login(
    _enabled: bool,
    _executable: &Path,
    _start_minimized: bool,
) -> Result<(), String> {
    Err("当前系统暂不支持开机启动。".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_executable_and_adds_hidden_start_argument() {
        let executable = Path::new(r"D:\Program Files\拾用\Shiyong.exe");
        assert_eq!(
            command(executable, true),
            r#""D:\Program Files\拾用\Shiyong.exe" --startup-hidden"#
        );
        assert_eq!(
            command(executable, false),
            r#""D:\Program Files\拾用\Shiyong.exe""#
        );
    }
}
