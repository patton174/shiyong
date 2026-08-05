#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    std::process::exit(shiyong_capture_windows::run_ia2_helper_stdio());
}
