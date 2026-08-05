//! Isolated IAccessible2 text-selection fallback for providers that expose
//! IA2 but no UI Automation TextPattern.
//!
//! The desktop process never invokes IA2 directly. It starts the adjacent
//! one-shot helper, exchanges a bounded binary message over inherited pipes,
//! and terminates the helper if a third-party COM provider stops responding.

use std::{
    collections::VecDeque,
    ffi::{OsString, c_void},
    io::{self, Read, Write},
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    ptr, thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, GetLastError, HWND, POINT, SetLastError, WIN32_ERROR},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IServiceProvider,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            Variant::{VARIANT, VT_I4, VariantClear},
        },
        UI::{
            Accessibility::{
                AccessibleObjectFromPoint, CUIAutomation, IAccessible, IUIAutomation,
                IUIAutomation2, IUIAutomationElement, IUIAutomationLegacyIAccessiblePattern,
                IUIAutomationTreeWalker, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
                UIA_LegacyIAccessiblePatternId, UIA_TextControlTypeId, WindowFromAccessibleObject,
            },
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::{
                ES_PASSWORD, GA_ROOT, GWL_STYLE, GetAncestor, GetClassNameW, GetForegroundWindow,
                GetWindowLongPtrW, GetWindowThreadProcessId, WindowFromPoint,
            },
        },
    },
    core::{Interface, PWSTR},
};
use windows_core::{BSTR, HRESULT, IUnknown_Vtbl};

use crate::{
    controlled_copy::{ControlledCopyFailure, capture_selection as capture_controlled_copy},
    ocr::{OcrFailure, recognize_drag_region},
};

const HELPER_EXE_NAME: &str = "shiyong-ia2-helper.exe";
/// When a portable build contains only the desktop executable, the same
/// executable can be launched in a one-shot helper mode. This keeps the IA2
/// provider isolated without making the optional companion binary a runtime
/// requirement.
const HELPER_MODE_ARG: &str = "--shiyong-ia2-helper";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const IA2_HELPER_TIMEOUT: Duration = Duration::from_millis(750);
const OCR_HELPER_TIMEOUT: Duration = Duration::from_millis(2_000);
const CONTROLLED_COPY_HELPER_TIMEOUT: Duration = Duration::from_millis(1_100);
const HELPER_POLL_INTERVAL: Duration = Duration::from_millis(5);
const IA2_UIA_TIMEOUT_MS: u32 = 300;
const REQUEST_MAGIC: [u8; 4] = *b"SYI2";
const RESPONSE_MAGIC: [u8; 4] = *b"SYR2";
const PROTOCOL_VERSION: u8 = 3;
const REQUEST_SIZE: usize = 32;
const RESPONSE_HEADER_SIZE: usize = 12;
const MAX_CAPTURE_TEXT_CHARS: usize = 100_000;
const MAX_RESPONSE_TEXT_BYTES: usize = MAX_CAPTURE_TEXT_CHARS * 4;
const MAX_RESPONSE_BYTES: usize = RESPONSE_HEADER_SIZE + MAX_RESPONSE_TEXT_BYTES;
const MAX_UIA_ANCESTORS: usize = 16;
const MAX_DESCENDANT_DEPTH: usize = 4;
const MAX_DESCENDANT_NODES: usize = 32;
const MAX_IA2_CANDIDATES: usize = 24;
const STATE_SYSTEM_PROTECTED: u32 = 0x2000_0000;
const CHILDID_SELF: i32 = 0;
const REQUEST_FLAG_PREFER_FOCUSED: u8 = 0x01;
const REQUEST_FLAG_HAS_DRAG_START: u8 = 0x02;
const REQUEST_FLAG_OCR_ONLY: u8 = 0x04;
const REQUEST_FLAG_CONTROLLED_COPY: u8 = 0x08;
const REQUEST_FLAGS_ALLOWED: u8 = REQUEST_FLAG_PREFER_FOCUSED
    | REQUEST_FLAG_HAS_DRAG_START
    | REQUEST_FLAG_OCR_ONLY
    | REQUEST_FLAG_CONTROLLED_COPY;

#[derive(Clone, Copy)]
pub(crate) struct Ia2CaptureRequest {
    pub point: POINT,
    pub drag_start: Option<POINT>,
    pub target_root: HWND,
    pub prefer_focused: bool,
    pub ocr_only: bool,
    pub controlled_copy: bool,
}

#[derive(Eq, PartialEq)]
pub(crate) enum Ia2ClientResult {
    Captured {
        text: String,
        method: Ia2CaptureMethod,
    },
    Empty,
    SelectionNotReady,
    Failed(Ia2Failure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ia2CaptureMethod {
    Ia2,
    Ocr,
    ControlledCopy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ia2Failure {
    HelperUnavailable,
    TimedOut,
    InterfaceUnavailable,
    CrossNodeUnsupported,
    Protected,
    SelectionTooLarge,
    ProviderUnavailable,
    TargetUnavailable,
    ProtocolError,
    SecurityStateUnavailable,
    OcrUnavailable,
    OcrInvalidRegion,
    OcrCaptureFailed,
    OcrRecognitionFailed,
    OcrNoText,
    CopyBusy,
    CopySnapshotUnsupported,
    CopyInputFailed,
    CopyTimedOut,
    CopyNoText,
    CopyRestoreBusy,
    CopyRestoreSuperseded,
    CopyRestoreWriteFailed,
    CopySecurityUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum ResponseCode {
    Captured = 0,
    Empty = 1,
    SelectionNotReady = 2,
    InterfaceUnavailable = 3,
    CrossNodeUnsupported = 4,
    Protected = 5,
    SelectionTooLarge = 6,
    ProviderUnavailable = 7,
    TargetUnavailable = 8,
    ProtocolError = 9,
    SecurityStateUnavailable = 10,
    OcrUnavailable = 11,
    OcrInvalidRegion = 12,
    OcrCaptureFailed = 13,
    OcrRecognitionFailed = 14,
    OcrNoText = 15,
    OcrCaptured = 16,
    CopyCaptured = 17,
    CopyBusy = 18,
    CopySnapshotUnsupported = 19,
    CopyInputFailed = 20,
    CopyTimedOut = 21,
    CopyNoText = 22,
    CopyRestoreBusy = 23,
    CopySecurityUnavailable = 24,
    CopyRestoreSuperseded = 25,
    CopyRestoreWriteFailed = 26,
}

impl ResponseCode {
    fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Captured,
            1 => Self::Empty,
            2 => Self::SelectionNotReady,
            3 => Self::InterfaceUnavailable,
            4 => Self::CrossNodeUnsupported,
            5 => Self::Protected,
            6 => Self::SelectionTooLarge,
            7 => Self::ProviderUnavailable,
            8 => Self::TargetUnavailable,
            9 => Self::ProtocolError,
            10 => Self::SecurityStateUnavailable,
            11 => Self::OcrUnavailable,
            12 => Self::OcrInvalidRegion,
            13 => Self::OcrCaptureFailed,
            14 => Self::OcrRecognitionFailed,
            15 => Self::OcrNoText,
            16 => Self::OcrCaptured,
            17 => Self::CopyCaptured,
            18 => Self::CopyBusy,
            19 => Self::CopySnapshotUnsupported,
            20 => Self::CopyInputFailed,
            21 => Self::CopyTimedOut,
            22 => Self::CopyNoText,
            23 => Self::CopyRestoreBusy,
            24 => Self::CopySecurityUnavailable,
            25 => Self::CopyRestoreSuperseded,
            26 => Self::CopyRestoreWriteFailed,
            _ => return None,
        })
    }
}

struct HelperRequest {
    point: POINT,
    drag_start: Option<POINT>,
    target_root: HWND,
    prefer_focused: bool,
    ocr_only: bool,
    controlled_copy: bool,
}

enum HelperCapture {
    Captured(String),
    OcrCaptured(String),
    CopyCaptured(String),
    Empty,
    SelectionNotReady,
    Failed(ResponseCode),
}

pub(crate) fn capture_via_helper(request: Ia2CaptureRequest) -> Ia2ClientResult {
    let Some((helper_path, embedded_helper)) = helper_command() else {
        return Ia2ClientResult::Failed(Ia2Failure::HelperUnavailable);
    };

    let mut command = Command::new(helper_path);
    command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if embedded_helper {
        command.arg(HELPER_MODE_ARG);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return Ia2ClientResult::Failed(Ia2Failure::HelperUnavailable),
    };

    let Some(mut stdin) = child.stdin.take() else {
        terminate_child(&mut child);
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    };
    let Some(stdout) = child.stdout.take() else {
        terminate_child(&mut child);
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    };
    let reader = thread::spawn(move || read_bounded_response(stdout));

    let encoded = encode_request(request);
    if stdin.write_all(&encoded).is_err() || stdin.flush().is_err() {
        drop(stdin);
        terminate_child(&mut child);
        let _ = reader.join();
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    }
    drop(stdin);

    let helper_timeout = if request.controlled_copy {
        CONTROLLED_COPY_HELPER_TIMEOUT
    } else if request.drag_start.is_some() {
        OCR_HELPER_TIMEOUT
    } else {
        IA2_HELPER_TIMEOUT
    };
    let started = Instant::now();
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < helper_timeout => {
                thread::sleep(HELPER_POLL_INTERVAL);
            }
            Ok(None) => {
                terminate_child(&mut child);
                let _ = reader.join();
                return Ia2ClientResult::Failed(Ia2Failure::TimedOut);
            }
            Err(_) => {
                terminate_child(&mut child);
                let _ = reader.join();
                return Ia2ClientResult::Failed(Ia2Failure::ProviderUnavailable);
            }
        }
    };

    let response = match reader.join() {
        Ok(Ok(response)) => response,
        Ok(Err(_)) | Err(_) => return Ia2ClientResult::Failed(Ia2Failure::ProtocolError),
    };
    if !exit_status.is_some_and(|status| status.success()) {
        return Ia2ClientResult::Failed(Ia2Failure::ProviderUnavailable);
    }
    decode_response(&response)
}

pub(crate) fn run_helper_stdio() -> i32 {
    // Low-level mouse-hook points and GDI screen captures use physical pixels.
    // The one-shot helper must opt into the same coordinate contract on mixed-
    // DPI desktops instead of inheriting a virtualized default context.
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut request = [0_u8; REQUEST_SIZE];
    let capture = if io::stdin().read_exact(&mut request).is_err() {
        HelperCapture::Failed(ResponseCode::ProtocolError)
    } else {
        match decode_request(&request) {
            Some(request) => std::panic::catch_unwind(|| capture_in_helper(request))
                .unwrap_or(HelperCapture::Failed(ResponseCode::ProviderUnavailable)),
            None => HelperCapture::Failed(ResponseCode::ProtocolError),
        }
    };
    let response = encode_response(capture);
    let mut stdout = io::stdout().lock();
    if stdout.write_all(&response).is_err() || stdout.flush().is_err() {
        return 2;
    }
    0
}

fn helper_command() -> Option<(PathBuf, bool)> {
    let current = std::env::current_exe().ok()?;
    let packaged = current
        .parent()
        .map(|directory| directory.join("bin").join(HELPER_EXE_NAME));
    if let Some(packaged) = packaged
        && packaged.is_file()
    {
        return Some((packaged, false));
    }
    let adjacent = current.with_file_name(HELPER_EXE_NAME);
    if adjacent.is_file() {
        Some((adjacent, false))
    } else {
        None
    }
}

fn terminate_child(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn read_bounded_response(mut stdout: std::process::ChildStdout) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stdout
        .by_ref()
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IA2 helper response exceeded its fixed limit",
        ));
    }
    Ok(bytes)
}

fn encode_request(request: Ia2CaptureRequest) -> [u8; REQUEST_SIZE] {
    let mut bytes = [0_u8; REQUEST_SIZE];
    bytes[0..4].copy_from_slice(&REQUEST_MAGIC);
    bytes[4] = PROTOCOL_VERSION;
    bytes[5] = (u8::from(request.prefer_focused) * REQUEST_FLAG_PREFER_FOCUSED)
        | (u8::from(request.drag_start.is_some()) * REQUEST_FLAG_HAS_DRAG_START)
        | (u8::from(request.ocr_only) * REQUEST_FLAG_OCR_ONLY)
        | (u8::from(request.controlled_copy) * REQUEST_FLAG_CONTROLLED_COPY);
    bytes[8..12].copy_from_slice(&request.point.x.to_le_bytes());
    bytes[12..16].copy_from_slice(&request.point.y.to_le_bytes());
    if let Some(start) = request.drag_start {
        bytes[16..20].copy_from_slice(&start.x.to_le_bytes());
        bytes[20..24].copy_from_slice(&start.y.to_le_bytes());
    }
    let handle = request.target_root.0 as usize as u64;
    bytes[24..32].copy_from_slice(&handle.to_le_bytes());
    bytes
}

fn decode_request(bytes: &[u8; REQUEST_SIZE]) -> Option<HelperRequest> {
    if bytes[0..4] != REQUEST_MAGIC
        || bytes[4] != PROTOCOL_VERSION
        || bytes[5] & !REQUEST_FLAGS_ALLOWED != 0
    {
        return None;
    }
    if bytes[6..8] != [0, 0] {
        return None;
    }
    let x = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let y = i32::from_le_bytes(bytes[12..16].try_into().ok()?);
    let flags = bytes[5];
    if flags & REQUEST_FLAG_OCR_ONLY != 0 && flags & REQUEST_FLAG_HAS_DRAG_START == 0 {
        return None;
    }
    if flags & REQUEST_FLAG_OCR_ONLY != 0 && flags & REQUEST_FLAG_CONTROLLED_COPY != 0 {
        return None;
    }
    let drag_start = if flags & REQUEST_FLAG_HAS_DRAG_START != 0 {
        Some(POINT {
            x: i32::from_le_bytes(bytes[16..20].try_into().ok()?),
            y: i32::from_le_bytes(bytes[20..24].try_into().ok()?),
        })
    } else {
        if bytes[16..24] != [0; 8] {
            return None;
        }
        None
    };
    let handle = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
    let handle = usize::try_from(handle).ok()?;
    if handle == 0 {
        return None;
    }
    Some(HelperRequest {
        point: POINT { x, y },
        drag_start,
        target_root: HWND(handle as *mut c_void),
        prefer_focused: flags & REQUEST_FLAG_PREFER_FOCUSED != 0,
        ocr_only: flags & REQUEST_FLAG_OCR_ONLY != 0,
        controlled_copy: flags & REQUEST_FLAG_CONTROLLED_COPY != 0,
    })
}

fn encode_response(capture: HelperCapture) -> Vec<u8> {
    let (code, payload) = match capture {
        HelperCapture::Captured(text) => (ResponseCode::Captured, text.into_bytes()),
        HelperCapture::OcrCaptured(text) => (ResponseCode::OcrCaptured, text.into_bytes()),
        HelperCapture::CopyCaptured(text) => (ResponseCode::CopyCaptured, text.into_bytes()),
        HelperCapture::Empty => (ResponseCode::Empty, Vec::new()),
        HelperCapture::SelectionNotReady => (ResponseCode::SelectionNotReady, Vec::new()),
        HelperCapture::Failed(code) => (code, Vec::new()),
    };
    if payload.len() > MAX_RESPONSE_TEXT_BYTES {
        return encode_response(HelperCapture::Failed(ResponseCode::SelectionTooLarge));
    }
    let mut response = Vec::with_capacity(RESPONSE_HEADER_SIZE + payload.len());
    response.extend_from_slice(&RESPONSE_MAGIC);
    response.push(PROTOCOL_VERSION);
    response.push(code as u8);
    response.extend_from_slice(&[0, 0]);
    response.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    response.extend_from_slice(&payload);
    response
}

fn decode_response(bytes: &[u8]) -> Ia2ClientResult {
    if bytes.len() < RESPONSE_HEADER_SIZE
        || bytes[0..4] != RESPONSE_MAGIC
        || bytes[4] != PROTOCOL_VERSION
        || bytes[6..8] != [0, 0]
    {
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    }
    let Some(code) = ResponseCode::from_byte(bytes[5]) else {
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    };
    let Some(length_bytes) = bytes.get(8..12) else {
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    };
    let Ok(length_bytes) = <[u8; 4]>::try_from(length_bytes) else {
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    };
    let length = u32::from_le_bytes(length_bytes) as usize;
    if length > MAX_RESPONSE_TEXT_BYTES || bytes.len() != RESPONSE_HEADER_SIZE + length {
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    }
    if !matches!(
        code,
        ResponseCode::Captured | ResponseCode::OcrCaptured | ResponseCode::CopyCaptured
    ) && length != 0
    {
        return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
    }

    match code {
        ResponseCode::Captured | ResponseCode::OcrCaptured | ResponseCode::CopyCaptured => {
            let Ok(text) = String::from_utf8(bytes[RESPONSE_HEADER_SIZE..].to_vec()) else {
                return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
            };
            if classify_text(&text) != TextState::Ready || text.contains('\u{fffc}') {
                return Ia2ClientResult::Failed(Ia2Failure::ProtocolError);
            }
            Ia2ClientResult::Captured {
                text,
                method: match code {
                    ResponseCode::OcrCaptured => Ia2CaptureMethod::Ocr,
                    ResponseCode::CopyCaptured => Ia2CaptureMethod::ControlledCopy,
                    _ => Ia2CaptureMethod::Ia2,
                },
            }
        }
        ResponseCode::Empty => Ia2ClientResult::Empty,
        ResponseCode::SelectionNotReady => Ia2ClientResult::SelectionNotReady,
        ResponseCode::InterfaceUnavailable => {
            Ia2ClientResult::Failed(Ia2Failure::InterfaceUnavailable)
        }
        ResponseCode::CrossNodeUnsupported => {
            Ia2ClientResult::Failed(Ia2Failure::CrossNodeUnsupported)
        }
        ResponseCode::Protected => Ia2ClientResult::Failed(Ia2Failure::Protected),
        ResponseCode::SelectionTooLarge => Ia2ClientResult::Failed(Ia2Failure::SelectionTooLarge),
        ResponseCode::ProviderUnavailable => {
            Ia2ClientResult::Failed(Ia2Failure::ProviderUnavailable)
        }
        ResponseCode::TargetUnavailable => Ia2ClientResult::Failed(Ia2Failure::TargetUnavailable),
        ResponseCode::ProtocolError => Ia2ClientResult::Failed(Ia2Failure::ProtocolError),
        ResponseCode::SecurityStateUnavailable => {
            Ia2ClientResult::Failed(Ia2Failure::SecurityStateUnavailable)
        }
        ResponseCode::OcrUnavailable => Ia2ClientResult::Failed(Ia2Failure::OcrUnavailable),
        ResponseCode::OcrInvalidRegion => Ia2ClientResult::Failed(Ia2Failure::OcrInvalidRegion),
        ResponseCode::OcrCaptureFailed => Ia2ClientResult::Failed(Ia2Failure::OcrCaptureFailed),
        ResponseCode::OcrRecognitionFailed => {
            Ia2ClientResult::Failed(Ia2Failure::OcrRecognitionFailed)
        }
        ResponseCode::OcrNoText => Ia2ClientResult::Failed(Ia2Failure::OcrNoText),
        ResponseCode::CopyBusy => Ia2ClientResult::Failed(Ia2Failure::CopyBusy),
        ResponseCode::CopySnapshotUnsupported => {
            Ia2ClientResult::Failed(Ia2Failure::CopySnapshotUnsupported)
        }
        ResponseCode::CopyInputFailed => Ia2ClientResult::Failed(Ia2Failure::CopyInputFailed),
        ResponseCode::CopyTimedOut => Ia2ClientResult::Failed(Ia2Failure::CopyTimedOut),
        ResponseCode::CopyNoText => Ia2ClientResult::Failed(Ia2Failure::CopyNoText),
        ResponseCode::CopyRestoreBusy => Ia2ClientResult::Failed(Ia2Failure::CopyRestoreBusy),
        ResponseCode::CopySecurityUnavailable => {
            Ia2ClientResult::Failed(Ia2Failure::CopySecurityUnavailable)
        }
        ResponseCode::CopyRestoreSuperseded => {
            Ia2ClientResult::Failed(Ia2Failure::CopyRestoreSuperseded)
        }
        ResponseCode::CopyRestoreWriteFailed => {
            Ia2ClientResult::Failed(Ia2Failure::CopyRestoreWriteFailed)
        }
    }
}

fn capture_in_helper(request: HelperRequest) -> HelperCapture {
    if !request_target_is_active(&request) {
        return HelperCapture::Failed(ResponseCode::TargetUnavailable);
    }
    if request.controlled_copy && !target_is_wecom(request.target_root) {
        return HelperCapture::Failed(ResponseCode::TargetUnavailable);
    }
    if native_edit_at_point_is_password(request.point) {
        return HelperCapture::Failed(ResponseCode::Protected);
    }
    if request.ocr_only {
        return capture_ocr_or_failure(&request, ResponseCode::OcrNoText);
    }

    let Ok(_com) = ComApartment::initialize() else {
        return HelperCapture::Failed(ResponseCode::ProviderUnavailable);
    };
    let Ok(automation) = (unsafe {
        CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
    }) else {
        return HelperCapture::Failed(ResponseCode::ProviderUnavailable);
    };
    configure_uia_timeouts(&automation);

    let primary = if request.prefer_focused || request.controlled_copy {
        unsafe { automation.GetFocusedElement() }.ok()
    } else {
        unsafe { automation.ElementFromPoint(request.point) }.ok()
    };
    let Some(primary) = primary else {
        return if request.controlled_copy {
            HelperCapture::Failed(ResponseCode::CopySecurityUnavailable)
        } else {
            capture_ocr_or_failure(&request, ResponseCode::TargetUnavailable)
        };
    };

    if request.controlled_copy {
        return match controlled_copy_security_preflight(&automation, &primary, request.target_root)
        {
            Ok(()) => capture_controlled_copy(MAX_CAPTURE_TEXT_CHARS)
                .map(HelperCapture::CopyCaptured)
                .unwrap_or_else(map_controlled_copy_failure),
            Err(code) => HelperCapture::Failed(code),
        };
    }

    let mut candidates = Vec::new();
    match collect_safe_candidates(&automation, &primary, request.target_root, &mut candidates) {
        SeedResult::Protected => return HelperCapture::Failed(ResponseCode::Protected),
        SeedResult::Unavailable => {
            return capture_ocr_or_failure(&request, ResponseCode::TargetUnavailable);
        }
        SeedResult::Ready => {}
    }

    if !request.prefer_focused
        && candidates.len() < MAX_IA2_CANDIDATES
        && let Ok(focused) = unsafe { automation.GetFocusedElement() }
        && element_chain_has_root(&automation, &focused, request.target_root)
    {
        let _ =
            collect_safe_candidates(&automation, &focused, request.target_root, &mut candidates);
    }

    let mut attempt = HelperCapture::Failed(ResponseCode::InterfaceUnavailable);
    for candidate in candidates {
        let candidate_attempt = ia2_from_uia_element(&candidate);
        if is_terminal_helper_capture(&candidate_attempt) {
            return candidate_attempt;
        }
        attempt = merge_helper_captures(attempt, candidate_attempt);
    }

    if !request.prefer_focused {
        let direct = ia2_from_accessible_point(request.point, request.target_root);
        if is_terminal_helper_capture(&direct) {
            return direct;
        }
        attempt = merge_helper_captures(attempt, direct);
    }
    if matches!(
        attempt,
        HelperCapture::Failed(
            ResponseCode::InterfaceUnavailable
                | ResponseCode::CrossNodeUnsupported
                | ResponseCode::TargetUnavailable
        )
    ) && request.drag_start.is_some()
    {
        return capture_ocr_or_failure(&request, ResponseCode::TargetUnavailable);
    }
    attempt
}

fn controlled_copy_security_preflight(
    automation: &IUIAutomation,
    primary: &IUIAutomationElement,
    target_root: HWND,
) -> Result<(), ResponseCode> {
    if !element_chain_has_root(automation, primary, target_root) {
        return Err(ResponseCode::TargetUnavailable);
    }
    let decisions = collect_element_chain(automation, primary)
        .iter()
        .map(element_access_decision)
        .collect::<Vec<_>>();
    if decisions.contains(&AccessDecision::Reject) {
        return Err(ResponseCode::Protected);
    }
    decisions
        .contains(&AccessDecision::Allow)
        .then_some(())
        .ok_or(ResponseCode::CopySecurityUnavailable)
}

fn map_controlled_copy_failure(failure: ControlledCopyFailure) -> HelperCapture {
    let code = match failure {
        ControlledCopyFailure::Busy => ResponseCode::CopyBusy,
        ControlledCopyFailure::SnapshotUnsupported => ResponseCode::CopySnapshotUnsupported,
        ControlledCopyFailure::InputFailed => ResponseCode::CopyInputFailed,
        ControlledCopyFailure::TimedOut => ResponseCode::CopyTimedOut,
        ControlledCopyFailure::NoText => ResponseCode::CopyNoText,
        ControlledCopyFailure::SelectionTooLarge => ResponseCode::SelectionTooLarge,
        ControlledCopyFailure::RestoreBusy => ResponseCode::CopyRestoreBusy,
        ControlledCopyFailure::RestoreSuperseded => ResponseCode::CopyRestoreSuperseded,
        ControlledCopyFailure::RestoreWriteFailed => ResponseCode::CopyRestoreWriteFailed,
    };
    HelperCapture::Failed(code)
}

fn capture_ocr_or_failure(request: &HelperRequest, fallback: ResponseCode) -> HelperCapture {
    let Some(drag_start) = request.drag_start else {
        return HelperCapture::Failed(fallback);
    };
    if !request_target_is_active(request) {
        return HelperCapture::Failed(ResponseCode::TargetUnavailable);
    }
    match recognize_drag_region(request.target_root, drag_start, request.point) {
        Ok(text) if text.chars().count() > MAX_CAPTURE_TEXT_CHARS => {
            HelperCapture::Failed(ResponseCode::SelectionTooLarge)
        }
        Ok(text) if classify_text(&text) == TextState::Ready => HelperCapture::OcrCaptured(text),
        Ok(_) => HelperCapture::Failed(ResponseCode::OcrNoText),
        Err(OcrFailure::Unavailable) => HelperCapture::Failed(ResponseCode::OcrUnavailable),
        Err(OcrFailure::InvalidRegion) => HelperCapture::Failed(ResponseCode::OcrInvalidRegion),
        Err(OcrFailure::CaptureFailed) => HelperCapture::Failed(ResponseCode::OcrCaptureFailed),
        Err(OcrFailure::RecognitionFailed) => {
            HelperCapture::Failed(ResponseCode::OcrRecognitionFailed)
        }
        Err(OcrFailure::NoText) => HelperCapture::Failed(ResponseCode::OcrNoText),
    }
}

fn request_target_is_active(request: &HelperRequest) -> bool {
    target_roots_are_consistent(
        current_target_root(request),
        root_window(unsafe { GetForegroundWindow() }),
        request.target_root,
        request.drag_start.is_some(),
    )
}

fn target_is_wecom(window: HWND) -> bool {
    let mut process_id = 0_u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
    process_name(process_id).as_deref().is_some_and(|name| {
        name.eq_ignore_ascii_case("wxwork.exe") || name.eq_ignore_ascii_case("wxworkweb.exe")
    })
}

fn process_name(process_id: u32) -> Option<String> {
    if process_id == 0 {
        return None;
    }
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let _process = ProcessHandle(process);
    let mut buffer = vec![0_u16; 32_768];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..length as usize]));
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

struct ProcessHandle(windows::Win32::Foundation::HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn target_roots_are_consistent(
    point_root: Option<HWND>,
    foreground_root: Option<HWND>,
    expected: HWND,
    transient_overlay_authorized: bool,
) -> bool {
    point_root == Some(expected)
        // Chromium-based applications can place a transient selection overlay
        // at the release point. Tolerate it only for an authorized drag while
        // the original root is still the foreground window.
        || (transient_overlay_authorized && foreground_root == Some(expected))
}

fn current_target_root(request: &HelperRequest) -> Option<HWND> {
    let window = if request.prefer_focused {
        unsafe { GetForegroundWindow() }
    } else {
        unsafe { WindowFromPoint(request.point) }
    };
    root_window(window)
}

fn collect_safe_candidates(
    automation: &IUIAutomation,
    seed: &IUIAutomationElement,
    target_root: HWND,
    candidates: &mut Vec<IUIAutomationElement>,
) -> SeedResult {
    if !element_chain_has_root(automation, seed, target_root) {
        return SeedResult::Unavailable;
    }
    let chain = collect_element_chain(automation, seed);
    let decisions = chain
        .iter()
        .map(element_access_decision)
        .collect::<Vec<_>>();
    if decisions.contains(&AccessDecision::Reject) {
        return SeedResult::Protected;
    }
    for (element, decision) in chain.into_iter().zip(decisions) {
        if decision == AccessDecision::Allow && candidates.len() < MAX_IA2_CANDIDATES {
            candidates.push(element);
        }
    }

    let Ok(walker) = (unsafe { automation.RawViewWalker() }) else {
        return SeedResult::Ready;
    };
    let mut queue = VecDeque::from([(seed.clone(), 0_usize)]);
    let mut nodes_seen = 0_usize;
    'search: while let Some((parent, depth)) = queue.pop_front() {
        if depth >= MAX_DESCENDANT_DEPTH
            || nodes_seen >= MAX_DESCENDANT_NODES
            || candidates.len() >= MAX_IA2_CANDIDATES
        {
            continue;
        }
        let Ok(mut child) = (unsafe { walker.GetFirstChildElement(&parent) }) else {
            continue;
        };
        loop {
            if nodes_seen >= MAX_DESCENDANT_NODES || candidates.len() >= MAX_IA2_CANDIDATES {
                break 'search;
            }
            nodes_seen += 1;
            if descendant_matches_target_root(&child, target_root) {
                let decision = element_access_decision(&child);
                if decision == AccessDecision::Allow {
                    candidates.push(child.clone());
                }
                if decision != AccessDecision::Reject && depth + 1 < MAX_DESCENDANT_DEPTH {
                    queue.push_back((child.clone(), depth + 1));
                }
            }
            let Ok(sibling) = (unsafe { walker.GetNextSiblingElement(&child) }) else {
                break;
            };
            child = sibling;
        }
    }
    SeedResult::Ready
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SeedResult {
    Ready,
    Protected,
    Unavailable,
}

fn collect_element_chain(
    automation: &IUIAutomation,
    seed: &IUIAutomationElement,
) -> Vec<IUIAutomationElement> {
    let mut candidates = vec![seed.clone()];
    let Ok(walker) = (unsafe { automation.RawViewWalker() }) else {
        return candidates;
    };
    let mut current = seed.clone();
    for _ in 0..MAX_UIA_ANCESTORS {
        let Ok(parent) = (unsafe { walker.GetParentElement(&current) }) else {
            break;
        };
        candidates.push(parent.clone());
        current = parent;
    }
    candidates
}

fn element_chain_has_root(
    automation: &IUIAutomation,
    seed: &IUIAutomationElement,
    target_root: HWND,
) -> bool {
    let Ok(walker) = (unsafe { automation.RawViewWalker() }) else {
        return false;
    };
    element_chain_with_walker_has_root(seed, &walker, target_root)
}

fn element_chain_with_walker_has_root(
    seed: &IUIAutomationElement,
    walker: &IUIAutomationTreeWalker,
    target_root: HWND,
) -> bool {
    let mut current = seed.clone();
    for _ in 0..=MAX_UIA_ANCESTORS {
        if unsafe { current.CurrentNativeWindowHandle() }
            .ok()
            .and_then(root_window)
            == Some(target_root)
        {
            return true;
        }
        let Ok(parent) = (unsafe { walker.GetParentElement(&current) }) else {
            break;
        };
        current = parent;
    }
    false
}

fn descendant_matches_target_root(element: &IUIAutomationElement, target_root: HWND) -> bool {
    match unsafe { element.CurrentNativeWindowHandle() } {
        Ok(window) if !window.0.is_null() => root_window(window) == Some(target_root),
        Ok(_) | Err(_) => true,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AccessDecision {
    Allow,
    Skip,
    Reject,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ControlKind {
    Edit,
    Text,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum NativePasswordState {
    Safe,
    Password,
    Unknown,
}

fn element_access_decision(element: &IUIAutomationElement) -> AccessDecision {
    let uia_password = unsafe { element.CurrentIsPassword() }
        .ok()
        .map(|value| value.as_bool());
    let native_password = native_password_state(element);
    access_policy(uia_password, native_password, current_control_kind(element))
}

fn access_policy(
    uia_password: Option<bool>,
    native_password: NativePasswordState,
    kind: ControlKind,
) -> AccessDecision {
    if uia_password == Some(true) || native_password == NativePasswordState::Password {
        return AccessDecision::Reject;
    }
    if uia_password == Some(false) || native_password == NativePasswordState::Safe {
        return AccessDecision::Allow;
    }
    match kind {
        ControlKind::Text => AccessDecision::Allow,
        ControlKind::Edit => AccessDecision::Reject,
        ControlKind::Other | ControlKind::Unknown => AccessDecision::Skip,
    }
}

fn current_control_kind(element: &IUIAutomationElement) -> ControlKind {
    match unsafe { element.CurrentControlType() } {
        Ok(kind) if kind == UIA_EditControlTypeId => ControlKind::Edit,
        Ok(kind) if kind == UIA_DocumentControlTypeId || kind == UIA_TextControlTypeId => {
            ControlKind::Text
        }
        Ok(_) => ControlKind::Other,
        Err(_) => ControlKind::Unknown,
    }
}

fn native_password_state(element: &IUIAutomationElement) -> NativePasswordState {
    let Ok(window) = (unsafe { element.CurrentNativeWindowHandle() }) else {
        return NativePasswordState::Unknown;
    };
    native_password_state_from_window(window)
}

fn native_edit_at_point_is_password(point: POINT) -> bool {
    let window = unsafe { WindowFromPoint(point) };
    native_password_state_from_window(window) == NativePasswordState::Password
}

fn native_password_state_from_window(window: HWND) -> NativePasswordState {
    if window.0.is_null() {
        return NativePasswordState::Unknown;
    }
    let Some(class_name) = window_class_name(window) else {
        return NativePasswordState::Unknown;
    };
    if !is_standard_edit_class(&class_name) {
        return NativePasswordState::Unknown;
    }
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    if style == 0 && unsafe { GetLastError() }.0 != 0 {
        return NativePasswordState::Unknown;
    }
    if style & ES_PASSWORD as isize != 0 {
        NativePasswordState::Password
    } else {
        NativePasswordState::Safe
    }
}

fn window_class_name(window: HWND) -> Option<String> {
    let mut buffer = [0_u16; 256];
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    (length > 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]))
}

fn is_standard_edit_class(class_name: &str) -> bool {
    let normalized = class_name.to_ascii_lowercase();
    normalized == "edit" || normalized.starts_with("richedit")
}

fn ia2_from_uia_element(element: &IUIAutomationElement) -> HelperCapture {
    let Ok(legacy) = (unsafe {
        element.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )
    }) else {
        return HelperCapture::Failed(ResponseCode::InterfaceUnavailable);
    };
    let Ok(accessible) = (unsafe { legacy.GetIAccessible() }) else {
        return HelperCapture::Failed(ResponseCode::InterfaceUnavailable);
    };
    match accessible_self_state_is_protected(&accessible) {
        Some(true) => return HelperCapture::Failed(ResponseCode::Protected),
        Some(false) => {}
        None => return HelperCapture::Failed(ResponseCode::SecurityStateUnavailable),
    }
    ia2_from_accessible(&accessible)
}

fn ia2_from_accessible(accessible: &IAccessible) -> HelperCapture {
    let Some(text) = query_ia2_text(accessible) else {
        return HelperCapture::Failed(ResponseCode::InterfaceUnavailable);
    };
    selection_from_ia2_text(&text)
}

fn query_ia2_text(accessible: &IAccessible) -> Option<IAccessibleText> {
    if let Ok(text) = accessible.cast::<IAccessibleText>() {
        return Some(text);
    }
    let provider = accessible.cast::<IServiceProvider>().ok()?;
    unsafe {
        provider
            .QueryService::<IAccessibleText>(&IAccessibleText::IID)
            .or_else(|_| provider.QueryService::<IAccessibleText>(&IAccessible::IID))
            .ok()
    }
}

fn ia2_from_accessible_point(point: POINT, target_root: HWND) -> HelperCapture {
    let mut accessible = None;
    let mut child = VARIANT::default();
    if unsafe { AccessibleObjectFromPoint(point, &mut accessible, &mut child) }.is_err() {
        return HelperCapture::Failed(ResponseCode::InterfaceUnavailable);
    }
    let child = VariantOwner(child);
    let Some(accessible) = accessible else {
        return HelperCapture::Failed(ResponseCode::InterfaceUnavailable);
    };
    if accessible_root(&accessible) != Some(target_root) {
        return HelperCapture::Failed(ResponseCode::TargetUnavailable);
    }
    match accessible_state_is_protected(&accessible, &child.0) {
        Some(true) => return HelperCapture::Failed(ResponseCode::Protected),
        Some(false) => {}
        None => return HelperCapture::Failed(ResponseCode::SecurityStateUnavailable),
    }

    let mut attempt = ia2_from_accessible(&accessible);
    if variant_i32(&child.0).is_some_and(|id| id != CHILDID_SELF)
        && let Ok(dispatch) = unsafe { accessible.get_accChild(&child.0) }
        && let Ok(resolved) = dispatch.cast::<IAccessible>()
    {
        if accessible_root(&resolved).is_some_and(|root| root != target_root) {
            return HelperCapture::Failed(ResponseCode::TargetUnavailable);
        }
        let resolved_attempt = ia2_from_accessible(&resolved);
        if is_terminal_helper_capture(&resolved_attempt) {
            return resolved_attempt;
        }
        attempt = merge_helper_captures(attempt, resolved_attempt);
    }
    attempt
}

fn accessible_root(accessible: &IAccessible) -> Option<HWND> {
    let mut window = HWND::default();
    unsafe { WindowFromAccessibleObject(accessible, Some(&mut window)) }.ok()?;
    root_window(window)
}

fn accessible_state_is_protected(accessible: &IAccessible, child: &VARIANT) -> Option<bool> {
    let state = unsafe { accessible.get_accState(child) }.ok()?;
    let state = VariantOwner(state);
    variant_i32(&state.0).map(|state| state as u32 & STATE_SYSTEM_PROTECTED != 0)
}

fn accessible_self_state_is_protected(accessible: &IAccessible) -> Option<bool> {
    let mut child = VARIANT::default();
    let value = unsafe { &mut *child.Anonymous.Anonymous };
    value.vt = VT_I4;
    value.Anonymous.lVal = CHILDID_SELF;
    accessible_state_is_protected(accessible, &child)
}

fn variant_i32(variant: &VARIANT) -> Option<i32> {
    let value = unsafe { &*variant.Anonymous.Anonymous };
    (value.vt == VT_I4).then_some(unsafe { value.Anonymous.lVal })
}

fn selection_from_ia2_text(text: &IAccessibleText) -> HelperCapture {
    let Ok(selection_count) = (unsafe { text.n_selections() }) else {
        return HelperCapture::Failed(ResponseCode::ProviderUnavailable);
    };
    if selection_count == 0 {
        return HelperCapture::SelectionNotReady;
    }
    if selection_count != 1 {
        return HelperCapture::Failed(ResponseCode::CrossNodeUnsupported);
    }
    let Ok((start, end)) = (unsafe { text.selection(0) }) else {
        return HelperCapture::Failed(ResponseCode::ProviderUnavailable);
    };
    let Ok(character_count) = (unsafe { text.n_characters() }) else {
        return HelperCapture::Failed(ResponseCode::ProviderUnavailable);
    };
    if start < 0 || end <= start || character_count < end {
        return HelperCapture::SelectionNotReady;
    }
    if usize::try_from(end - start).ok() > Some(MAX_CAPTURE_TEXT_CHARS) {
        return HelperCapture::Failed(ResponseCode::SelectionTooLarge);
    }
    let Ok(value) = (unsafe { text.text(start, end) }) else {
        return HelperCapture::Failed(ResponseCode::ProviderUnavailable);
    };
    let value = value.to_string();
    if value.contains('\u{fffc}') {
        return HelperCapture::Failed(ResponseCode::CrossNodeUnsupported);
    }
    match classify_text(&value) {
        TextState::Ready => HelperCapture::Captured(value),
        TextState::Empty => HelperCapture::Empty,
        TextState::NotReady => HelperCapture::SelectionNotReady,
        TextState::TooLarge => HelperCapture::Failed(ResponseCode::SelectionTooLarge),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TextState {
    Ready,
    Empty,
    NotReady,
    TooLarge,
}

fn classify_text(text: &str) -> TextState {
    if text.is_empty() {
        TextState::NotReady
    } else if text.trim().is_empty() {
        TextState::Empty
    } else if text.chars().count() > MAX_CAPTURE_TEXT_CHARS {
        TextState::TooLarge
    } else {
        TextState::Ready
    }
}

fn merge_helper_captures(first: HelperCapture, second: HelperCapture) -> HelperCapture {
    if helper_capture_rank(&second) > helper_capture_rank(&first) {
        second
    } else {
        first
    }
}

fn helper_capture_rank(capture: &HelperCapture) -> u8 {
    match capture {
        HelperCapture::Captured(_)
        | HelperCapture::OcrCaptured(_)
        | HelperCapture::CopyCaptured(_) => 100,
        HelperCapture::Failed(ResponseCode::Protected) => 95,
        HelperCapture::Failed(ResponseCode::SelectionTooLarge) => 90,
        HelperCapture::SelectionNotReady => 70,
        HelperCapture::Failed(ResponseCode::ProviderUnavailable) => 65,
        HelperCapture::Empty => 60,
        HelperCapture::Failed(ResponseCode::CrossNodeUnsupported) => 50,
        HelperCapture::Failed(ResponseCode::TargetUnavailable) => 40,
        HelperCapture::Failed(ResponseCode::ProtocolError) => 35,
        HelperCapture::Failed(ResponseCode::SecurityStateUnavailable) => 45,
        HelperCapture::Failed(ResponseCode::InterfaceUnavailable) => 30,
        HelperCapture::Failed(ResponseCode::OcrCaptureFailed)
        | HelperCapture::Failed(ResponseCode::OcrRecognitionFailed) => 25,
        HelperCapture::Failed(ResponseCode::OcrUnavailable)
        | HelperCapture::Failed(ResponseCode::OcrInvalidRegion)
        | HelperCapture::Failed(ResponseCode::OcrNoText) => 20,
        HelperCapture::Failed(ResponseCode::CopyBusy)
        | HelperCapture::Failed(ResponseCode::CopySnapshotUnsupported)
        | HelperCapture::Failed(ResponseCode::CopyInputFailed)
        | HelperCapture::Failed(ResponseCode::CopyTimedOut)
        | HelperCapture::Failed(ResponseCode::CopyNoText)
        | HelperCapture::Failed(ResponseCode::CopyRestoreBusy)
        | HelperCapture::Failed(ResponseCode::CopyRestoreSuperseded)
        | HelperCapture::Failed(ResponseCode::CopyRestoreWriteFailed)
        | HelperCapture::Failed(ResponseCode::CopySecurityUnavailable) => 20,
        HelperCapture::Failed(ResponseCode::Captured)
        | HelperCapture::Failed(ResponseCode::OcrCaptured)
        | HelperCapture::Failed(ResponseCode::CopyCaptured)
        | HelperCapture::Failed(ResponseCode::Empty)
        | HelperCapture::Failed(ResponseCode::SelectionNotReady) => 0,
    }
}

fn is_terminal_helper_capture(capture: &HelperCapture) -> bool {
    matches!(
        capture,
        HelperCapture::Captured(_)
            | HelperCapture::OcrCaptured(_)
            | HelperCapture::CopyCaptured(_)
            | HelperCapture::Failed(ResponseCode::Protected)
            | HelperCapture::Failed(ResponseCode::SelectionTooLarge)
    )
}

fn configure_uia_timeouts(automation: &IUIAutomation) {
    let Ok(automation2) = automation.cast::<IUIAutomation2>() else {
        return;
    };
    unsafe {
        let _ = automation2.SetConnectionTimeout(IA2_UIA_TIMEOUT_MS);
        let _ = automation2.SetTransactionTimeout(IA2_UIA_TIMEOUT_MS);
    }
}

fn root_window(window: HWND) -> Option<HWND> {
    if window.0.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    Some(if root.0.is_null() { window } else { root })
}

struct ComApartment;

impl ComApartment {
    fn initialize() -> windows_core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct VariantOwner(VARIANT);

impl Drop for VariantOwner {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

// Generated-layout compatible binding for IAccessibleText from the official
// LinuxA11y IAccessible2 AccessibleText.idl. The complete vtable is declared
// so the three read-only methods used below keep their ABI-correct slots.
windows_core::imp::define_interface!(
    IAccessibleText,
    IAccessibleText_Vtbl,
    0x24fd2ffb_3aad_4a08_8335_a3ad89c0fb4b
);
windows_core::imp::interface_hierarchy!(IAccessibleText, windows_core::IUnknown);

impl IAccessibleText {
    unsafe fn n_selections(&self) -> windows_core::Result<i32> {
        let mut value = 0;
        unsafe {
            (windows_core::Interface::vtable(self).n_selections)(
                windows_core::Interface::as_raw(self),
                &mut value,
            )
            .ok()?;
        }
        Ok(value)
    }

    unsafe fn selection(&self, index: i32) -> windows_core::Result<(i32, i32)> {
        let mut start = 0;
        let mut end = 0;
        unsafe {
            (windows_core::Interface::vtable(self).selection)(
                windows_core::Interface::as_raw(self),
                index,
                &mut start,
                &mut end,
            )
            .ok()?;
        }
        Ok((start, end))
    }

    unsafe fn text(&self, start: i32, end: i32) -> windows_core::Result<BSTR> {
        let mut value = ptr::null_mut::<c_void>();
        unsafe {
            (windows_core::Interface::vtable(self).text)(
                windows_core::Interface::as_raw(self),
                start,
                end,
                &mut value,
            )
            .ok()?;
            Ok(BSTR::from_raw(value.cast::<u16>()))
        }
    }

    unsafe fn n_characters(&self) -> windows_core::Result<i32> {
        let mut value = 0;
        unsafe {
            (windows_core::Interface::vtable(self).n_characters)(
                windows_core::Interface::as_raw(self),
                &mut value,
            )
            .ok()?;
        }
        Ok(value)
    }
}

#[repr(C)]
struct Ia2TextSegment {
    text: *mut c_void,
    start: i32,
    end: i32,
}

#[repr(C)]
#[doc(hidden)]
pub struct IAccessibleText_Vtbl {
    base__: IUnknown_Vtbl,
    add_selection: unsafe extern "system" fn(*mut c_void, i32, i32) -> HRESULT,
    attributes: unsafe extern "system" fn(
        *mut c_void,
        i32,
        *mut i32,
        *mut i32,
        *mut *mut c_void,
    ) -> HRESULT,
    caret_offset: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    character_extents: unsafe extern "system" fn(
        *mut c_void,
        i32,
        i32,
        *mut i32,
        *mut i32,
        *mut i32,
        *mut i32,
    ) -> HRESULT,
    n_selections: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    offset_at_point: unsafe extern "system" fn(*mut c_void, i32, i32, i32, *mut i32) -> HRESULT,
    selection: unsafe extern "system" fn(*mut c_void, i32, *mut i32, *mut i32) -> HRESULT,
    text: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HRESULT,
    text_before_offset: unsafe extern "system" fn(
        *mut c_void,
        i32,
        i32,
        *mut i32,
        *mut i32,
        *mut *mut c_void,
    ) -> HRESULT,
    text_after_offset: unsafe extern "system" fn(
        *mut c_void,
        i32,
        i32,
        *mut i32,
        *mut i32,
        *mut *mut c_void,
    ) -> HRESULT,
    text_at_offset: unsafe extern "system" fn(
        *mut c_void,
        i32,
        i32,
        *mut i32,
        *mut i32,
        *mut *mut c_void,
    ) -> HRESULT,
    remove_selection: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
    set_caret_offset: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
    set_selection: unsafe extern "system" fn(*mut c_void, i32, i32, i32) -> HRESULT,
    n_characters: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    scroll_substring_to: unsafe extern "system" fn(*mut c_void, i32, i32, i32) -> HRESULT,
    scroll_substring_to_point:
        unsafe extern "system" fn(*mut c_void, i32, i32, i32, i32, i32) -> HRESULT,
    new_text: unsafe extern "system" fn(*mut c_void, *mut Ia2TextSegment) -> HRESULT,
    old_text: unsafe extern "system" fn(*mut c_void, *mut Ia2TextSegment) -> HRESULT,
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_core::GUID;

    fn request() -> Ia2CaptureRequest {
        Ia2CaptureRequest {
            point: POINT { x: -42, y: 91 },
            drag_start: Some(POINT { x: -100, y: 88 }),
            target_root: HWND(0x1234usize as *mut c_void),
            prefer_focused: true,
            ocr_only: true,
            controlled_copy: false,
        }
    }

    #[test]
    fn request_protocol_round_trips_without_text_or_metadata() {
        let encoded = encode_request(request());
        let decoded = decode_request(&encoded).unwrap();
        assert_eq!(decoded.point, POINT { x: -42, y: 91 });
        assert_eq!(decoded.drag_start, Some(POINT { x: -100, y: 88 }));
        assert_eq!(decoded.target_root, HWND(0x1234usize as *mut c_void));
        assert!(decoded.prefer_focused);
        assert!(decoded.ocr_only);
        assert!(!decoded.controlled_copy);
        assert_eq!(encoded.len(), REQUEST_SIZE);
    }

    #[test]
    fn controlled_copy_protocol_is_explicit_and_mutually_exclusive_with_ocr() {
        let mut copy = request();
        copy.drag_start = None;
        copy.ocr_only = false;
        copy.controlled_copy = true;
        let decoded = decode_request(&encode_request(copy)).unwrap();
        assert!(decoded.controlled_copy);
        assert!(!decoded.ocr_only);
        assert_eq!(decoded.drag_start, None);

        copy.ocr_only = true;
        assert!(decode_request(&encode_request(copy)).is_none());
    }

    #[test]
    fn ia2_interface_binding_has_the_official_iid_and_full_vtable() {
        assert_eq!(
            <IAccessibleText as windows_core::Interface>::IID,
            GUID::from_u128(0x24fd2ffb_3aad_4a08_8335_a3ad89c0fb4b)
        );
        assert_eq!(
            std::mem::size_of::<IAccessibleText_Vtbl>(),
            22 * std::mem::size_of::<usize>()
        );
    }

    #[test]
    fn response_protocol_preserves_exact_unicode_text() {
        let response = encode_response(HelperCapture::Captured(" 公式：Σ=42\n".into()));
        assert!(matches!(
            decode_response(&response),
            Ia2ClientResult::Captured {
                text,
                method: Ia2CaptureMethod::Ia2
            } if text == " 公式：Σ=42\n"
        ));
    }

    #[test]
    fn response_protocol_marks_local_ocr_captures() {
        let response = encode_response(HelperCapture::OcrCaptured("ocr text".into()));
        assert!(matches!(
            decode_response(&response),
            Ia2ClientResult::Captured {
                text,
                method: Ia2CaptureMethod::Ocr
            } if text == "ocr text"
        ));
    }

    #[test]
    fn response_protocol_marks_controlled_copy_without_rewriting_text() {
        let response = encode_response(HelperCapture::CopyCaptured(" 企微原文\r\n42 ".into()));
        assert!(matches!(
            decode_response(&response),
            Ia2ClientResult::Captured {
                text,
                method: Ia2CaptureMethod::ControlledCopy
            } if text == " 企微原文\r\n42 "
        ));
    }

    #[test]
    fn response_protocol_rejects_embedded_object_placeholders() {
        let response = encode_response(HelperCapture::Captured("前\u{fffc}后".into()));
        assert!(matches!(
            decode_response(&response),
            Ia2ClientResult::Failed(Ia2Failure::ProtocolError)
        ));
    }

    #[test]
    fn response_protocol_rejects_trailing_or_oversized_payloads() {
        let mut trailing = encode_response(HelperCapture::Empty);
        trailing.push(0);
        assert!(matches!(
            decode_response(&trailing),
            Ia2ClientResult::Failed(Ia2Failure::ProtocolError)
        ));

        let mut oversized = vec![0_u8; RESPONSE_HEADER_SIZE];
        oversized[0..4].copy_from_slice(&RESPONSE_MAGIC);
        oversized[4] = PROTOCOL_VERSION;
        oversized[5] = ResponseCode::Captured as u8;
        oversized[8..12].copy_from_slice(&((MAX_RESPONSE_TEXT_BYTES as u32) + 1).to_le_bytes());
        assert!(matches!(
            decode_response(&oversized),
            Ia2ClientResult::Failed(Ia2Failure::ProtocolError)
        ));
    }

    #[test]
    fn access_policy_rejects_unknown_edits_and_protected_states() {
        assert_eq!(
            access_policy(None, NativePasswordState::Unknown, ControlKind::Edit),
            AccessDecision::Reject
        );
        assert_eq!(
            access_policy(
                Some(false),
                NativePasswordState::Unknown,
                ControlKind::Other
            ),
            AccessDecision::Allow
        );
        assert_eq!(
            access_policy(
                Some(false),
                NativePasswordState::Password,
                ControlKind::Text
            ),
            AccessDecision::Reject
        );
    }

    #[test]
    fn authorized_ocr_tolerates_only_a_transient_point_overlay() {
        let expected = HWND(0x1000usize as *mut c_void);
        let overlay = HWND(0x2000usize as *mut c_void);
        assert!(target_roots_are_consistent(
            Some(overlay),
            Some(expected),
            expected,
            true,
        ));
        assert!(!target_roots_are_consistent(
            Some(overlay),
            Some(expected),
            expected,
            false,
        ));
        assert!(!target_roots_are_consistent(
            Some(overlay),
            Some(overlay),
            expected,
            true,
        ));
    }
}
