#[cfg(windows)]
mod platform {
    use std::{
        cell::RefCell,
        panic::{AssertUnwindSafe, catch_unwind},
        sync::{Mutex, mpsc},
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    use windows::{
        Win32::{
            Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
            Graphics::Gdi::{
                BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW,
                CreateRoundRectRgn, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
                DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FF_DONTCARE,
                FW_SEMIBOLD, FillRect, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject,
                SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
            },
            System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
            UI::{
                HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
                WindowsAndMessaging::{
                    AW_BLEND, AW_HIDE, AnimateWindow, CreateWindowExW, DefWindowProcW,
                    DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, HWND_TOPMOST,
                    IDC_HAND, LoadCursorW, MSG, PostThreadMessageW, RegisterClassW, SW_HIDE,
                    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
                    TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP,
                    WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                    WS_POPUP,
                },
            },
        },
        core::w,
    };

    const CHIP_SIZE: i32 = 44;
    const CHIP_SHOW: u32 = WM_APP + 0x241;
    const CHIP_HIDE: u32 = WM_APP + 0x242;
    const CHIP_SHUTDOWN: u32 = WM_APP + 0x243;
    const STARTUP_TIMEOUT: Duration = Duration::from_secs(2);
    const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(750);

    type ClickHandler = Box<dyn Fn() + Send + 'static>;

    thread_local! {
        static CLICK_HANDLER: RefCell<Option<ClickHandler>> = const { RefCell::new(None) };
    }

    pub(crate) struct NativeSelectionChip {
        thread_id: Option<u32>,
        thread: Mutex<Option<JoinHandle<()>>>,
    }

    impl NativeSelectionChip {
        pub(crate) fn start<F>(on_click: F) -> Result<Self, String>
        where
            F: Fn() + Send + 'static,
        {
            let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
            let thread = thread::Builder::new()
                .name("shiyong-native-chip".into())
                .spawn(move || run_chip_window(Box::new(on_click), ready_sender))
                .map_err(|error| error.to_string())?;
            let thread_id = match ready_receiver.recv_timeout(STARTUP_TIMEOUT) {
                Ok(Ok(thread_id)) => thread_id,
                Ok(Err(error)) => {
                    let _ = thread.join();
                    return Err(error);
                }
                Err(error) => return Err(error.to_string()),
            };
            Ok(Self {
                thread_id: Some(thread_id),
                thread: Mutex::new(Some(thread)),
            })
        }

        pub(crate) fn disabled() -> Self {
            Self {
                thread_id: None,
                thread: Mutex::new(None),
            }
        }

        pub(crate) fn show(&self, x: i32, y: i32) -> bool {
            let Some(thread_id) = self.thread_id else {
                return false;
            };
            unsafe {
                PostThreadMessageW(
                    thread_id,
                    CHIP_SHOW,
                    WPARAM(x as u32 as usize),
                    LPARAM(y as isize),
                )
            }
            .is_ok()
        }

        pub(crate) fn hide(&self) {
            if let Some(thread_id) = self.thread_id {
                let _ = unsafe { PostThreadMessageW(thread_id, CHIP_HIDE, WPARAM(0), LPARAM(0)) };
            }
        }

        pub(crate) fn shutdown(&self) {
            if let Some(thread_id) = self.thread_id {
                let _ =
                    unsafe { PostThreadMessageW(thread_id, CHIP_SHUTDOWN, WPARAM(0), LPARAM(0)) };
            }
            let Ok(mut slot) = self.thread.lock() else {
                return;
            };
            let Some(thread) = slot.take() else {
                return;
            };
            let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }

    impl Drop for NativeSelectionChip {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn run_chip_window(
        on_click: ClickHandler,
        ready_sender: mpsc::SyncSender<Result<u32, String>>,
    ) {
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        CLICK_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_click));
        let thread_id = unsafe { GetCurrentThreadId() };
        let module = match unsafe { GetModuleHandleW(None) } {
            Ok(module) => module,
            Err(error) => {
                let _ = ready_sender.send(Err(error.to_string()));
                CLICK_HANDLER.with(|handler| *handler.borrow_mut() = None);
                return;
            }
        };
        let class_name = w!("ShiyongNativeSelectionChip");
        let cursor = unsafe { LoadCursorW(None, IDC_HAND) }.unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(chip_window_proc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: class_name,
            hCursor: cursor,
            ..WNDCLASSW::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            let _ = ready_sender.send(Err("failed to register native chip window".into()));
            CLICK_HANDLER.with(|handler| *handler.borrow_mut() = None);
            return;
        }
        let window = match unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("记入拾用"),
                WS_POPUP,
                0,
                0,
                CHIP_SIZE,
                CHIP_SIZE,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
        } {
            Ok(window) => window,
            Err(error) => {
                let _ = ready_sender.send(Err(error.to_string()));
                CLICK_HANDLER.with(|handler| *handler.borrow_mut() = None);
                return;
            }
        };
        let region = unsafe { CreateRoundRectRgn(3, 3, CHIP_SIZE - 3, CHIP_SIZE - 3, 14, 14) };
        if !region.0.is_null() && unsafe { SetWindowRgn(window, Some(region), false) } == 0 {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(region.0));
            }
        }
        let _ = ready_sender.send(Ok(thread_id));

        let mut message = MSG::default();
        loop {
            let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if result.0 == -1 || !result.as_bool() {
                break;
            }
            match message.message {
                CHIP_SHOW => {
                    let x = message.wParam.0 as u32 as i32;
                    let y = message.lParam.0 as i32;
                    unsafe {
                        let _ = SetWindowPos(
                            window,
                            Some(HWND_TOPMOST),
                            x,
                            y,
                            CHIP_SIZE,
                            CHIP_SIZE,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                        let _ = AnimateWindow(window, 120, AW_BLEND);
                    }
                }
                CHIP_HIDE => unsafe {
                    if AnimateWindow(window, 90, AW_HIDE | AW_BLEND).is_err() {
                        let _ = ShowWindow(window, SW_HIDE);
                    }
                },
                CHIP_SHUTDOWN => {
                    let _ = unsafe { DestroyWindow(window) };
                    break;
                }
                _ => unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                },
            }
        }
        CLICK_HANDLER.with(|handler| *handler.borrow_mut() = None);
    }

    unsafe extern "system" fn chip_window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint_chip(window);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                unsafe {
                    if AnimateWindow(window, 90, AW_HIDE | AW_BLEND).is_err() {
                        let _ = ShowWindow(window, SW_HIDE);
                    }
                }
                CLICK_HANDLER.with(|handler| {
                    if let Some(handler) = handler.borrow().as_ref() {
                        let _ = catch_unwind(AssertUnwindSafe(handler));
                    }
                });
                LRESULT(0)
            }
            WM_CLOSE => {
                unsafe {
                    let _ = ShowWindow(window, SW_HIDE);
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
    }

    fn paint_chip(window: HWND) {
        let mut paint = PAINTSTRUCT::default();
        let device = unsafe { BeginPaint(window, &mut paint) };
        if device.0.is_null() {
            return;
        }
        let mut rect = RECT::default();
        let _ = unsafe { GetClientRect(window, &mut rect) };
        let brush = unsafe { CreateSolidBrush(rgb(18, 129, 96)) };
        if !brush.0.is_null() {
            unsafe {
                FillRect(device, &rect, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
        }
        let font = unsafe {
            CreateFontW(
                -19,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
                w!("Microsoft YaHei UI"),
            )
        };
        let previous = if font.0.is_null() {
            HGDIOBJ::default()
        } else {
            unsafe { SelectObject(device, HGDIOBJ(font.0)) }
        };
        unsafe {
            SetBkMode(device, TRANSPARENT);
            SetTextColor(device, rgb(246, 255, 251));
        }
        let mut text = "拾".encode_utf16().collect::<Vec<_>>();
        unsafe {
            DrawTextW(
                device,
                &mut text,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        if !previous.0.is_null() {
            unsafe {
                SelectObject(device, previous);
            }
        }
        if !font.0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
        unsafe {
            let _ = EndPaint(window, &paint);
        }
    }

    const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
        COLORREF(red as u32 | ((green as u32) << 8) | ((blue as u32) << 16))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        #[ignore = "local hidden Win32 window lifecycle probe"]
        fn native_chip_starts_and_stops_without_showing() {
            let chip = NativeSelectionChip::start(|| {}).unwrap();
            chip.hide();
            chip.shutdown();
        }
    }
}

#[cfg(not(windows))]
mod platform {
    pub(crate) struct NativeSelectionChip;

    impl NativeSelectionChip {
        pub(crate) fn start<F>(_on_click: F) -> Result<Self, String>
        where
            F: Fn() + Send + 'static,
        {
            Err("native selection chip is only available on Windows".into())
        }

        pub(crate) fn disabled() -> Self {
            Self
        }

        pub(crate) fn show(&self, _x: i32, _y: i32) -> bool {
            false
        }

        pub(crate) fn hide(&self) {}
        pub(crate) fn shutdown(&self) {}
    }
}

pub(crate) use platform::NativeSelectionChip;
