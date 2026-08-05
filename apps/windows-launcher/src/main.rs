#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    // Keep Tauri's bundle marker in this small binary so MSI/updater metadata
    // can be patched without linking the full desktop runtime into the EXE.
    std::hint::black_box(tauri::utils::platform::bundle_type());
    if let Err(error) = load_runtime() {
        show_startup_error(&error);
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Shiyong launcher is available only on Windows.");
}

#[cfg(windows)]
fn load_runtime() -> Result<(), String> {
    use std::{mem, os::windows::ffi::OsStrExt};
    use windows::{
        Win32::Foundation::FreeLibrary,
        Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        core::{PCWSTR, s},
    };

    let executable = std::env::current_exe()
        .map_err(|error| format!("Cannot locate the Shiyong executable: {error}"))?;
    let executable_dir = executable
        .parent()
        .ok_or_else(|| "The Shiyong executable has no parent directory.".to_owned())?;
    let runtime_path = [
        executable_dir.join("lib").join("shiyong-runtime.dll"),
        executable_dir.join("runtime").join("shiyong-runtime.dll"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
    .unwrap_or_else(|| executable_dir.join("lib").join("shiyong-runtime.dll"));
    let runtime_wide = runtime_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let module = unsafe {
        LoadLibraryExW(
            PCWSTR(runtime_wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .map_err(|error| {
        format!(
            "Cannot load lib\\shiyong-runtime.dll. Reinstall Shiyong or extract the complete ZIP package.\n\n{error}"
        )
    })?;

    let abi_procedure = unsafe { GetProcAddress(module, s!("shiyong_runtime_abi_version")) };
    let Some(abi_procedure) = abi_procedure else {
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err("The Shiyong runtime has no compatible ABI marker.".to_owned());
    };
    type RuntimeAbiVersion = unsafe extern "system" fn() -> u32;
    let runtime_abi_version = unsafe {
        mem::transmute::<unsafe extern "system" fn() -> isize, RuntimeAbiVersion>(abi_procedure)
    };
    if unsafe { runtime_abi_version() } != 1 {
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err("The Shiyong runtime ABI does not match this launcher.".to_owned());
    }

    let version_procedure = unsafe { GetProcAddress(module, s!("shiyong_runtime_version_hash")) };
    let Some(version_procedure) = version_procedure else {
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err("The Shiyong runtime has no product version marker.".to_owned());
    };
    type RuntimeVersionHash = unsafe extern "system" fn() -> u64;
    let runtime_version_hash = unsafe {
        mem::transmute::<unsafe extern "system" fn() -> isize, RuntimeVersionHash>(
            version_procedure,
        )
    };
    if unsafe { runtime_version_hash() } != version_hash(env!("CARGO_PKG_VERSION").as_bytes()) {
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err("The Shiyong runtime version does not match this launcher.".to_owned());
    }

    let procedure = unsafe { GetProcAddress(module, s!("shiyong_runtime_entry")) };
    let Some(procedure) = procedure else {
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err(
            "The Shiyong runtime is incompatible with this launcher. Reinstall the same version."
                .to_owned(),
        );
    };
    type RuntimeEntry = unsafe extern "system" fn();
    let entry =
        unsafe { mem::transmute::<unsafe extern "system" fn() -> isize, RuntimeEntry>(procedure) };
    unsafe {
        entry();
        let _ = FreeLibrary(module);
    }
    Ok(())
}

#[cfg(windows)]
const fn version_hash(version: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut index = 0;
    while index < version.len() {
        hash ^= version[index] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        index += 1;
    }
    hash
}

#[cfg(windows)]
fn show_startup_error(message: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        core::{PCWSTR, w},
    };

    let message = std::ffi::OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            w!("Shiyong startup error"),
            MB_OK | MB_ICONERROR,
        );
    }
}
