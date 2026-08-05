use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError,
            WIN32_ERROR, WPARAM,
        },
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, SAFEARRAY,
            },
            LibraryLoader::GetModuleHandleW,
            Ole::{
                SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetLBound,
                SafeArrayGetUBound, SafeArrayUnaccessData,
            },
            Threading::{
                GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
            Variant::{VARIANT, VT_BOOL, VariantClear},
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomation2, IUIAutomationElement,
                IUIAutomationTextPattern, IUIAutomationTextPattern2, IUIAutomationTextRange,
                IUIAutomationTreeWalker, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
                UIA_IsPasswordPropertyId, UIA_TextControlTypeId, UIA_TextPattern2Id,
                UIA_TextPatternId,
            },
            Controls::EM_GETSEL,
            WindowsAndMessaging::{
                CallNextHookEx, DispatchMessageW, ES_PASSWORD, GA_ROOT, GWL_STYLE, GetAncestor,
                GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW,
                GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HC_ACTION, HHOOK,
                MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
                SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, SetWindowsHookExW,
                TranslateMessage, UnhookWindowsHookEx, WH_MOUSE_LL, WM_GETTEXT, WM_GETTEXTLENGTH,
                WM_LBUTTONDOWN, WM_LBUTTONUP, WM_QUIT, WindowFromPoint,
            },
        },
    },
    core::{Interface, PWSTR},
};

use crate::{
    CaptureBackend, CaptureDiagnosticStage, CaptureError, CaptureEvent, CaptureFailureReason,
    CaptureMethod, CaptureTrigger, CaptureUnavailableDiagnostics, CapturedSelection, EventCallback,
    ScreenRect,
    ia2::{Ia2CaptureMethod, Ia2CaptureRequest, Ia2ClientResult, Ia2Failure, capture_via_helper},
};

const UIA_SETTLE_DELAY: Duration = Duration::from_millis(35);
const SELECTION_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_millis(55), Duration::from_millis(80)];
const SELECTION_RETRY_BUDGET: Duration = Duration::from_millis(250);
const EXTENDED_SELECTION_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(55),
    Duration::from_millis(110),
    Duration::from_millis(180),
];
const EXTENDED_SELECTION_RETRY_BUDGET: Duration = Duration::from_millis(550);
const UIA_REQUEST_TIMEOUT_MS: u32 = 2_000;
const NATIVE_MESSAGE_TIMEOUT_MS: u32 = 250;
const DUPLICATE_WINDOW: Duration = Duration::from_millis(750);
const THREAD_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(2_500);
const THREAD_JOIN_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_UIA_ANCESTORS: usize = 16;
const MAX_UIA_DESCENDANT_DEPTH: usize = 4;
const MAX_UIA_DESCENDANT_NODES: usize = 48;
const MAX_UIA_DESCENDANT_PROVIDERS: usize = 6;
const UIA_DESCENDANT_SEARCH_BUDGET: Duration = Duration::from_millis(75);
const DRAG_DISTANCE_THRESHOLD: i32 = 4;
const FOCUSED_BOUNDS_TOLERANCE: i32 = 6;
// Keep this aligned with domain::MAX_ORIGINAL_TEXT_CHARS. One extra character
// is requested from UIA so oversized selections are rejected, never truncated.
const MAX_CAPTURE_TEXT_CHARS: usize = 100_000;

enum WorkerMessage {
    MouseUp {
        point: POINT,
        drag_start: Option<POINT>,
        extended: bool,
    },
    CaptureNow,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CaptureRequest {
    point: POINT,
    drag_start: Option<POINT>,
    trigger: CaptureTrigger,
    extended: bool,
}

struct HookContext {
    sender: SyncSender<WorkerMessage>,
    pointer_down: Option<POINT>,
}

thread_local! {
    static HOOK_CONTEXT: RefCell<Option<HookContext>> = const { RefCell::new(None) };
}

pub(crate) struct PlatformService {
    running: Arc<AtomicBool>,
    hook_thread_id: u32,
    worker_sender: Option<SyncSender<WorkerMessage>>,
    hook_thread: Option<JoinHandle<()>>,
    worker_thread: Option<JoinHandle<()>>,
}

impl PlatformService {
    pub(crate) fn start(callback: EventCallback) -> Result<Self, CaptureError> {
        let running = Arc::new(AtomicBool::new(true));
        let (worker_sender, worker_receiver) = mpsc::sync_channel(32);
        let (worker_ready_sender, worker_ready_receiver) = mpsc::sync_channel(1);
        let worker_running = Arc::clone(&running);
        let worker_thread = thread::Builder::new()
            .name("shiyong-uia-capture".into())
            .spawn(move || {
                run_uia_worker(
                    worker_receiver,
                    callback,
                    worker_running,
                    worker_ready_sender,
                );
            })
            .map_err(|error| CaptureError::Startup(error.to_string()))?;

        if let Err(message) = receive_ready(worker_ready_receiver, "UI Automation worker") {
            running.store(false, Ordering::Release);
            let _ = join_thread_until(
                worker_thread,
                Instant::now() + THREAD_SHUTDOWN_TIMEOUT,
                "UI Automation worker",
            );
            return Err(CaptureError::Startup(message));
        }

        let (hook_ready_sender, hook_ready_receiver) = mpsc::sync_channel(1);
        let hook_sender = worker_sender.clone();
        let hook_thread = match thread::Builder::new()
            .name("shiyong-mouse-hook".into())
            .spawn(move || run_mouse_hook(hook_sender, hook_ready_sender))
        {
            Ok(thread) => thread,
            Err(error) => {
                running.store(false, Ordering::Release);
                let _ = worker_sender.try_send(WorkerMessage::Shutdown);
                let _ = join_thread_until(
                    worker_thread,
                    Instant::now() + THREAD_SHUTDOWN_TIMEOUT,
                    "UI Automation worker",
                );
                return Err(CaptureError::Startup(error.to_string()));
            }
        };

        let hook_thread_id = match hook_ready_receiver.recv() {
            Ok(Ok(thread_id)) => thread_id,
            Ok(Err(message)) => {
                running.store(false, Ordering::Release);
                let _ = worker_sender.try_send(WorkerMessage::Shutdown);
                let deadline = Instant::now() + THREAD_SHUTDOWN_TIMEOUT;
                let _ = join_thread_until(hook_thread, deadline, "mouse hook");
                let _ = join_thread_until(worker_thread, deadline, "UI Automation worker");
                return Err(CaptureError::Startup(message));
            }
            Err(error) => {
                running.store(false, Ordering::Release);
                let _ = worker_sender.try_send(WorkerMessage::Shutdown);
                let deadline = Instant::now() + THREAD_SHUTDOWN_TIMEOUT;
                let _ = join_thread_until(hook_thread, deadline, "mouse hook");
                let _ = join_thread_until(worker_thread, deadline, "UI Automation worker");
                return Err(CaptureError::Startup(error.to_string()));
            }
        };

        Ok(Self {
            running,
            hook_thread_id,
            worker_sender: Some(worker_sender),
            hook_thread: Some(hook_thread),
            worker_thread: Some(worker_thread),
        })
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), CaptureError> {
        if !self.running.swap(false, Ordering::AcqRel) {
            return Ok(());
        }

        // The hook queue is initialized before startup completes, so WM_QUIT
        // reliably wakes the otherwise blocking GetMessageW call.
        unsafe {
            let _ = PostThreadMessageW(self.hook_thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(sender) = self.worker_sender.take() {
            let _ = sender.try_send(WorkerMessage::Shutdown);
        }

        let deadline = Instant::now() + THREAD_SHUTDOWN_TIMEOUT;
        let mut failures = Vec::new();
        if let Some(thread) = self.hook_thread.take()
            && let Err(error) = join_thread_until(thread, deadline, "mouse hook")
        {
            failures.push(error);
        }
        if let Some(thread) = self.worker_thread.take()
            && let Err(error) = join_thread_until(thread, deadline, "UI Automation worker")
        {
            failures.push(error);
        }
        if !failures.is_empty() {
            return Err(CaptureError::Shutdown(failures.join("; ")));
        }

        Ok(())
    }

    pub(crate) fn capture_now(&self) -> Result<(), CaptureError> {
        let Some(sender) = self.worker_sender.as_ref() else {
            return Err(CaptureError::Unavailable(
                "capture service has stopped".into(),
            ));
        };
        match sender.try_send(WorkerMessage::CaptureNow) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(CaptureError::Unavailable(
                "capture request queue is full".into(),
            )),
            Err(TrySendError::Disconnected(_)) => Err(CaptureError::Unavailable(
                "capture worker has stopped".into(),
            )),
        }
    }
}

fn receive_ready(receiver: Receiver<Result<(), String>>, component: &str) -> Result<(), String> {
    match receiver.recv() {
        Ok(result) => result,
        Err(error) => Err(format!("{component} exited during startup: {error}")),
    }
}

fn join_thread_until(
    thread: JoinHandle<()>,
    deadline: Instant,
    component: &str,
) -> Result<(), String> {
    while !thread.is_finished() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "{component} did not stop before the shutdown deadline"
            ));
        }
        thread::sleep(remaining.min(THREAD_JOIN_POLL_INTERVAL));
    }

    thread
        .join()
        .map_err(|_| format!("{component} panicked while stopping"))
}

fn run_uia_worker(
    receiver: Receiver<WorkerMessage>,
    callback: EventCallback,
    running: Arc<AtomicBool>,
    ready_sender: SyncSender<Result<(), String>>,
) {
    let _com = match ComApartment::initialize() {
        Ok(com) => com,
        Err(error) => {
            let _ = ready_sender.send(Err(error));
            return;
        }
    };
    let automation = match unsafe {
        CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
    } {
        Ok(automation) => automation,
        Err(error) => {
            let _ = ready_sender.send(Err(error.to_string()));
            return;
        }
    };
    configure_uia_timeouts(&automation);
    let _ = ready_sender.send(Ok(()));

    let mut last_selection: Option<SelectionSignature> = None;
    let mut pending_request: Option<CaptureRequest> = None;
    let own_process_id = std::process::id();
    while running.load(Ordering::Acquire) {
        let request = match pending_request.take() {
            Some(request) => request,
            None => match receive_request(&receiver, own_process_id) {
                Ok(request) => request,
                Err(()) => break,
            },
        };

        thread::sleep(UIA_SETTLE_DELAY);
        if !running.load(Ordering::Acquire) {
            break;
        }

        let mut latest_request = request;
        match drain_queued_request(&receiver, own_process_id) {
            Ok(Some(request)) => {
                if request_supersedes(latest_request.trigger, request.trigger) {
                    latest_request = request;
                } else {
                    pending_request = Some(request);
                }
            }
            Ok(None) => {}
            Err(()) => return,
        }

        let prefer_focused = latest_request.trigger == CaptureTrigger::Shortcut;
        let (attempt, diagnostics, mut queued_request) = match capture_selection_with_retry(
            &automation,
            latest_request,
            prefer_focused,
            &receiver,
            own_process_id,
        ) {
            CaptureRetryResult::Complete {
                attempt,
                diagnostics,
                deferred_request,
            } => (attempt, diagnostics, deferred_request),
            CaptureRetryResult::Superseded(request) => {
                pending_request = Some(request);
                continue;
            }
            CaptureRetryResult::Shutdown => return,
        };
        match drain_queued_request(&receiver, own_process_id) {
            Ok(Some(request)) => {
                queued_request = coalesce_requests(queued_request, request);
            }
            Ok(None) => {}
            Err(()) => return,
        }
        if let Some(request) = queued_request {
            pending_request = Some(request);
            if request_supersedes(latest_request.trigger, request.trigger) {
                continue;
            }
        }

        match attempt {
            CaptureAttempt::Captured(selection) => {
                if latest_request.trigger == CaptureTrigger::Pointer
                    && is_duplicate(&last_selection, &selection, Instant::now())
                {
                    continue;
                }
                last_selection = Some(SelectionSignature::new(&selection));
                invoke_callback(
                    &callback,
                    CaptureEvent::Selection {
                        selection,
                        trigger: latest_request.trigger,
                    },
                );
            }
            CaptureAttempt::Empty => {
                last_selection = None;
                invoke_callback(
                    &callback,
                    CaptureEvent::Cleared {
                        trigger: latest_request.trigger,
                    },
                );
            }
            CaptureAttempt::Retryable(reason) | CaptureAttempt::Failed(reason) => {
                last_selection = None;
                invoke_callback(
                    &callback,
                    CaptureEvent::Unavailable {
                        reason,
                        trigger: latest_request.trigger,
                        diagnostics,
                    },
                );
            }
        }
    }
}

fn request_supersedes(current: CaptureTrigger, queued: CaptureTrigger) -> bool {
    current == CaptureTrigger::Pointer || queued == CaptureTrigger::Shortcut
}

fn coalesce_requests(
    current: Option<CaptureRequest>,
    queued: CaptureRequest,
) -> Option<CaptureRequest> {
    match current {
        Some(current)
            if current.trigger == CaptureTrigger::Shortcut
                && queued.trigger == CaptureTrigger::Pointer =>
        {
            Some(current)
        }
        _ => Some(queued),
    }
}

fn receive_request(
    receiver: &Receiver<WorkerMessage>,
    own_process_id: u32,
) -> Result<CaptureRequest, ()> {
    loop {
        match receiver.recv() {
            Ok(WorkerMessage::MouseUp {
                point,
                drag_start,
                extended,
            }) => {
                if !point_belongs_to_process(point, own_process_id) {
                    return Ok(CaptureRequest {
                        point,
                        drag_start,
                        trigger: CaptureTrigger::Pointer,
                        extended,
                    });
                }
            }
            Ok(WorkerMessage::CaptureNow) => {
                return Ok(CaptureRequest {
                    point: cursor_position(),
                    drag_start: None,
                    trigger: CaptureTrigger::Shortcut,
                    extended: true,
                });
            }
            Ok(WorkerMessage::Shutdown) | Err(_) => return Err(()),
        }
    }
}

fn drain_queued_request(
    receiver: &Receiver<WorkerMessage>,
    own_process_id: u32,
) -> Result<Option<CaptureRequest>, ()> {
    let mut latest = None;
    loop {
        match receiver.try_recv() {
            Ok(WorkerMessage::MouseUp {
                point,
                drag_start,
                extended,
            }) => {
                if point_belongs_to_process(point, own_process_id) {
                    continue;
                }
                latest = coalesce_requests(
                    latest,
                    CaptureRequest {
                        point,
                        drag_start,
                        trigger: CaptureTrigger::Pointer,
                        extended,
                    },
                );
            }
            Ok(WorkerMessage::CaptureNow) => {
                latest = Some(CaptureRequest {
                    point: cursor_position(),
                    drag_start: None,
                    trigger: CaptureTrigger::Shortcut,
                    extended: true,
                });
            }
            Ok(WorkerMessage::Shutdown) | Err(TryRecvError::Disconnected) => return Err(()),
            Err(TryRecvError::Empty) => return Ok(latest),
        }
    }
}

fn configure_uia_timeouts(automation: &IUIAutomation) {
    let Ok(automation2) = automation.cast::<IUIAutomation2>() else {
        return;
    };
    unsafe {
        let _ = automation2.SetConnectionTimeout(UIA_REQUEST_TIMEOUT_MS);
        let _ = automation2.SetTransactionTimeout(UIA_REQUEST_TIMEOUT_MS);
    }
}

fn invoke_callback(callback: &EventCallback, event: CaptureEvent) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(event)));
}

fn cursor_position() -> POINT {
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    point
}

enum CaptureAttempt<T> {
    Captured(T),
    Empty,
    Retryable(CaptureFailureReason),
    Failed(CaptureFailureReason),
}

enum CaptureRetryResult {
    Complete {
        attempt: CaptureAttempt<CapturedSelection>,
        diagnostics: CaptureUnavailableDiagnostics,
        deferred_request: Option<CaptureRequest>,
    },
    Superseded(CaptureRequest),
    Shutdown,
}

enum RetryDelayOutcome {
    Elapsed,
    Superseded(CaptureRequest),
    Shutdown,
}

#[derive(Clone, Copy, Default)]
struct AttemptTrace {
    candidates_seen: u8,
    candidates_allowed: u8,
    candidates_skipped: u8,
    patterns_found: u8,
    native_candidates: u8,
    provider_failures: u8,
    not_ready_observations: u8,
    descendant_search_attempted: bool,
    ia2_attempted: bool,
    controlled_copy_attempted: bool,
    ia2_stage: Option<CaptureDiagnosticStage>,
}

impl AttemptTrace {
    fn increment(value: &mut u8) {
        *value = value.saturating_add(1);
    }

    fn observe_candidate(&mut self, decision: ElementAccessDecision) {
        Self::increment(&mut self.candidates_seen);
        match decision {
            ElementAccessDecision::Allow => Self::increment(&mut self.candidates_allowed),
            ElementAccessDecision::Skip => Self::increment(&mut self.candidates_skipped),
            ElementAccessDecision::Reject => {}
        }
    }

    fn observe_pattern(&mut self) {
        Self::increment(&mut self.patterns_found);
    }

    fn observe_native_candidate(&mut self) {
        Self::increment(&mut self.native_candidates);
    }

    fn observe_attempt<T>(&mut self, attempt: &CaptureAttempt<T>) {
        match attempt {
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady) => {
                Self::increment(&mut self.not_ready_observations);
            }
            CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable) => {
                Self::increment(&mut self.provider_failures);
            }
            _ => {}
        }
    }

    fn into_diagnostics(
        self,
        reason: CaptureFailureReason,
        attempts: u8,
    ) -> CaptureUnavailableDiagnostics {
        let backend = match (
            self.controlled_copy_attempted,
            self.ia2_attempted,
            self.native_candidates > 0,
            self.candidates_seen > 0,
        ) {
            // A WeCom request now tries accessibility/OCR first and only then
            // uses controlled copy. Keep that mixed path visible in logs.
            (true, true, _, _) | (true, false, true, _) | (true, false, false, true) => {
                CaptureBackend::Mixed
            }
            (true, false, false, false) => CaptureBackend::ControlledCopy,
            (false, true, false, false) => CaptureBackend::Ia2,
            (false, true, _, _) => CaptureBackend::Mixed,
            (false, false, true, true) => CaptureBackend::Mixed,
            (false, false, true, false) => CaptureBackend::NativeEdit,
            (false, false, false, true) => CaptureBackend::Uia,
            (false, false, false, false) => CaptureBackend::Targeting,
        };
        let stage = match reason {
            CaptureFailureReason::TargetUnavailable => CaptureDiagnosticStage::TargetUnavailable,
            CaptureFailureReason::ProtectedText => CaptureDiagnosticStage::ProtectedText,
            CaptureFailureReason::SelectionTooLarge => CaptureDiagnosticStage::SelectionTooLarge,
            _ if self.ia2_stage.is_some() => self.ia2_stage.unwrap_or_default(),
            CaptureFailureReason::UnsupportedControl if self.descendant_search_attempted => {
                CaptureDiagnosticStage::DescendantSearchExhausted
            }
            CaptureFailureReason::UnsupportedControl
                if self.candidates_seen > 0
                    && self.candidates_allowed == 0
                    && self.candidates_skipped > 0 =>
            {
                CaptureDiagnosticStage::AllCandidatesPolicySkipped
            }
            CaptureFailureReason::UnsupportedControl
                if self.candidates_allowed > 0
                    && self.patterns_found == 0
                    && self.native_candidates == 0 =>
            {
                CaptureDiagnosticStage::AllowedCandidatesWithoutTextPattern
            }
            CaptureFailureReason::ProviderUnavailable
                if self.patterns_found > 0 && self.native_candidates == 0 =>
            {
                CaptureDiagnosticStage::TextPatternProviderFailed
            }
            CaptureFailureReason::SelectionNotReady
                if self.patterns_found > 0 && self.native_candidates == 0 =>
            {
                CaptureDiagnosticStage::TextPatternSelectionNotReady
            }
            CaptureFailureReason::ProviderUnavailable
                if self.native_candidates > 0 && self.patterns_found == 0 =>
            {
                CaptureDiagnosticStage::NativeProviderFailed
            }
            CaptureFailureReason::SelectionNotReady
                if self.native_candidates > 0 && self.patterns_found == 0 =>
            {
                CaptureDiagnosticStage::NativeSelectionNotReady
            }
            _ => CaptureDiagnosticStage::Other,
        };

        CaptureUnavailableDiagnostics {
            backend,
            stage,
            attempts,
            candidates_seen: self.candidates_seen,
            candidates_allowed: self.candidates_allowed,
            candidates_skipped: self.candidates_skipped,
            patterns_found: self.patterns_found,
            native_candidates: self.native_candidates,
            provider_failures: self.provider_failures,
            not_ready_observations: self.not_ready_observations,
        }
    }
}

fn capture_selection_with_retry(
    automation: &IUIAutomation,
    request: CaptureRequest,
    prefer_focused: bool,
    receiver: &Receiver<WorkerMessage>,
    own_process_id: u32,
) -> CaptureRetryResult {
    let started = Instant::now();
    let foreground_window = foreground_root_window();
    let source_window = if prefer_focused {
        foreground_window
    } else {
        canonical_source_root(root_window_at_point(request.point), foreground_window)
    };
    let prefer_controlled_copy = source_window.is_some_and(window_prefers_controlled_copy)
        && (request.drag_start.is_some() || request.trigger == CaptureTrigger::Shortcut);
    let mut attempts = 1_u8;
    let mut trace = AttemptTrace::default();
    let mut attempt = capture_selection(
        automation,
        request,
        prefer_focused,
        source_window,
        false,
        prefer_controlled_copy,
        &mut trace,
    );
    let (retry_delays, retry_budget): (&[Duration], Duration) = if request.extended {
        (
            &EXTENDED_SELECTION_RETRY_DELAYS,
            EXTENDED_SELECTION_RETRY_BUDGET,
        )
    } else {
        (&SELECTION_RETRY_DELAYS, SELECTION_RETRY_BUDGET)
    };
    let mut deferred_request = None;
    for &delay in retry_delays {
        if !matches!(attempt, CaptureAttempt::Retryable(_)) {
            break;
        }
        if !retry_fits_budget(started.elapsed(), delay, retry_budget) {
            break;
        }
        match wait_for_retry_delay(
            receiver,
            own_process_id,
            request.trigger,
            delay,
            &mut deferred_request,
        ) {
            RetryDelayOutcome::Elapsed => {}
            RetryDelayOutcome::Superseded(request) => {
                return CaptureRetryResult::Superseded(request);
            }
            RetryDelayOutcome::Shutdown => return CaptureRetryResult::Shutdown,
        }
        attempts = attempts.saturating_add(1);
        trace = AttemptTrace::default();
        attempt = capture_selection(
            automation,
            request,
            prefer_focused,
            source_window,
            false,
            prefer_controlled_copy,
            &mut trace,
        );
    }
    if request.extended
        && request.drag_start.is_some()
        && matches!(
            attempt,
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady)
        )
    {
        // Prefer exact provider text during the bounded retry window. If a
        // Chromium provider keeps advertising TextPattern without ever making
        // its selection ready, make one final OCR-authorized pass.
        attempts = attempts.saturating_add(1);
        trace = AttemptTrace::default();
        attempt = capture_selection(
            automation,
            request,
            prefer_focused,
            source_window,
            true,
            prefer_controlled_copy,
            &mut trace,
        );
    }
    let diagnostics = match &attempt {
        CaptureAttempt::Retryable(reason) | CaptureAttempt::Failed(reason) => {
            trace.into_diagnostics(*reason, attempts)
        }
        CaptureAttempt::Captured(_) | CaptureAttempt::Empty => CaptureUnavailableDiagnostics {
            attempts,
            ..CaptureUnavailableDiagnostics::default()
        },
    };
    CaptureRetryResult::Complete {
        attempt,
        diagnostics,
        deferred_request,
    }
}

fn wait_for_retry_delay(
    receiver: &Receiver<WorkerMessage>,
    own_process_id: u32,
    current_trigger: CaptureTrigger,
    delay: Duration,
    deferred_request: &mut Option<CaptureRequest>,
) -> RetryDelayOutcome {
    let deadline = Instant::now() + delay;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return RetryDelayOutcome::Elapsed;
        }
        match receiver.recv_timeout(remaining) {
            Ok(WorkerMessage::MouseUp {
                point,
                drag_start,
                extended,
            }) => {
                if point_belongs_to_process(point, own_process_id) {
                    continue;
                }
                let request = CaptureRequest {
                    point,
                    drag_start,
                    trigger: CaptureTrigger::Pointer,
                    extended,
                };
                if request_supersedes(current_trigger, request.trigger) {
                    return RetryDelayOutcome::Superseded(request);
                }
                *deferred_request = coalesce_requests(*deferred_request, request);
            }
            Ok(WorkerMessage::CaptureNow) => {
                return RetryDelayOutcome::Superseded(CaptureRequest {
                    point: cursor_position(),
                    drag_start: None,
                    trigger: CaptureTrigger::Shortcut,
                    extended: true,
                });
            }
            Ok(WorkerMessage::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                return RetryDelayOutcome::Shutdown;
            }
            Err(RecvTimeoutError::Timeout) => return RetryDelayOutcome::Elapsed,
        }
    }
}

fn retry_fits_budget(elapsed: Duration, delay: Duration, budget: Duration) -> bool {
    elapsed.saturating_add(delay) <= budget
}

fn capture_selection(
    automation: &IUIAutomation,
    request: CaptureRequest,
    prefer_focused: bool,
    source_window: Option<HWND>,
    allow_not_ready_fallback: bool,
    prefer_controlled_copy: bool,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<CapturedSelection> {
    // Keep accessibility and local OCR ahead of the clipboard transaction.
    // Enterprise WeChat has historically needed controlled copy, but doing it
    // first made every capture depend on clipboard ownership and restoration.
    let uia_attempt = find_selection(
        automation,
        request.point,
        prefer_focused,
        source_window,
        request.extended,
        trace,
    );
    let should_use_helper =
        should_use_selection_helper(request.extended, allow_not_ready_fallback, &uia_attempt);
    let mut selection_attempt = if should_use_helper {
        let ia2_attempt = selection_from_ia2_helper(
            request.point,
            request.drag_start,
            prefer_focused,
            source_window,
            false,
            false,
            trace,
        );
        merge_attempts(uia_attempt, ia2_attempt)
    } else {
        uia_attempt
    };

    // Clipboard capture remains a narrow, last-resort compatibility path for
    // WeCom only. It is attempted only after UIA/IA2/OCR did not produce text
    // and never overrides a successful or protected accessibility result.
    if prefer_controlled_copy
        && !stops_traversal(&selection_attempt)
        && !matches!(selection_attempt, CaptureAttempt::Empty)
    {
        let controlled_copy_attempt = selection_from_ia2_helper(
            request.point,
            request.drag_start,
            prefer_focused,
            source_window,
            false,
            true,
            trace,
        );
        selection_attempt = merge_attempts(selection_attempt, controlled_copy_attempt);
    }
    let selection = match selection_attempt {
        CaptureAttempt::Captured(selection) => selection,
        attempt => return attempt.map_captured(|_| unreachable!()),
    };
    let source = source_window.map_or_else(ForegroundMetadata::default, window_metadata);
    let work_area = monitor_work_area(request.point);

    CaptureAttempt::Captured(CapturedSelection {
        text: selection.text,
        method: selection.method,
        source_app: source.process_name,
        source_executable_path: source.executable_path,
        source_title: source.title,
        mouse_x: request.point.x,
        mouse_y: request.point.y,
        anchor_x: request.point.x,
        anchor_y: request.point.y,
        selection_rects: selection.rects,
        work_area,
    })
}

fn should_use_selection_helper<T>(
    extended: bool,
    allow_not_ready_fallback: bool,
    uia_attempt: &CaptureAttempt<T>,
) -> bool {
    extended
        && (matches!(
            uia_attempt,
            CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl)
        ) || (allow_not_ready_fallback
            && matches!(
                uia_attempt,
                CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady)
            )))
}

fn selection_from_ia2_helper(
    point: POINT,
    drag_start: Option<POINT>,
    prefer_focused: bool,
    target_root: Option<HWND>,
    ocr_only: bool,
    controlled_copy: bool,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    let Some(target_root) = target_root else {
        return CaptureAttempt::Failed(CaptureFailureReason::TargetUnavailable);
    };
    trace.ia2_attempted = true;
    trace.controlled_copy_attempted = controlled_copy;
    // OCR may use a drag rectangle only after the main UIA pass explicitly
    // allowed a candidate. Controlled Copy performs its own fail-closed
    // security preflight in the isolated helper, so it must retain the drag
    // marker used to tolerate Enterprise WeChat's transient selection window.
    let authorized_drag_start =
        helper_drag_start(drag_start, trace.candidates_allowed, controlled_copy);
    map_ia2_client_result(
        capture_via_helper(Ia2CaptureRequest {
            point,
            drag_start: authorized_drag_start,
            target_root,
            prefer_focused,
            ocr_only: ocr_only && authorized_drag_start.is_some(),
            controlled_copy,
        }),
        trace,
    )
}

fn helper_drag_start(
    drag_start: Option<POINT>,
    candidates_allowed: u8,
    controlled_copy: bool,
) -> Option<POINT> {
    if controlled_copy {
        drag_start
    } else {
        drag_start.filter(|_| candidates_allowed > 0)
    }
}

fn map_ia2_client_result(
    result: Ia2ClientResult,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    match result {
        Ia2ClientResult::Captured { text, method } => CaptureAttempt::Captured(SelectionData {
            text,
            method: match method {
                Ia2CaptureMethod::Ia2 => CaptureMethod::Ia2,
                Ia2CaptureMethod::Ocr => CaptureMethod::Ocr,
                Ia2CaptureMethod::ControlledCopy => CaptureMethod::ControlledCopy,
            },
            rects: Vec::new(),
        }),
        Ia2ClientResult::Empty => CaptureAttempt::Empty,
        Ia2ClientResult::SelectionNotReady => {
            trace.ia2_stage = Some(CaptureDiagnosticStage::Ia2SelectionNotReady);
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady)
        }
        Ia2ClientResult::Failed(failure) => {
            let (reason, stage) = match failure {
                Ia2Failure::HelperUnavailable => (
                    CaptureFailureReason::UnsupportedControl,
                    CaptureDiagnosticStage::Ia2HelperUnavailable,
                ),
                Ia2Failure::TimedOut => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::Ia2TimedOut,
                ),
                Ia2Failure::InterfaceUnavailable => (
                    CaptureFailureReason::UnsupportedControl,
                    CaptureDiagnosticStage::Ia2InterfaceUnavailable,
                ),
                Ia2Failure::CrossNodeUnsupported => (
                    CaptureFailureReason::UnsupportedControl,
                    CaptureDiagnosticStage::Ia2CrossNodeUnsupported,
                ),
                Ia2Failure::Protected => (
                    CaptureFailureReason::ProtectedText,
                    CaptureDiagnosticStage::ProtectedText,
                ),
                Ia2Failure::SelectionTooLarge => (
                    CaptureFailureReason::SelectionTooLarge,
                    CaptureDiagnosticStage::SelectionTooLarge,
                ),
                Ia2Failure::ProviderUnavailable => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::Ia2ProviderFailed,
                ),
                Ia2Failure::TargetUnavailable => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::Ia2TargetChanged,
                ),
                Ia2Failure::ProtocolError => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::Ia2ProtocolError,
                ),
                Ia2Failure::SecurityStateUnavailable => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::Ia2SecurityStateUnavailable,
                ),
                Ia2Failure::OcrUnavailable => (
                    CaptureFailureReason::UnsupportedControl,
                    CaptureDiagnosticStage::OcrUnavailable,
                ),
                Ia2Failure::OcrInvalidRegion => (
                    CaptureFailureReason::UnsupportedControl,
                    CaptureDiagnosticStage::OcrInvalidRegion,
                ),
                Ia2Failure::OcrCaptureFailed => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::OcrCaptureFailed,
                ),
                Ia2Failure::OcrRecognitionFailed => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::OcrRecognitionFailed,
                ),
                Ia2Failure::OcrNoText => (
                    CaptureFailureReason::UnsupportedControl,
                    CaptureDiagnosticStage::OcrNoText,
                ),
                Ia2Failure::CopyBusy => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopyBusy,
                ),
                Ia2Failure::CopySnapshotUnsupported => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopySnapshotUnsupported,
                ),
                Ia2Failure::CopyInputFailed => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopyInputFailed,
                ),
                Ia2Failure::CopyTimedOut => (
                    CaptureFailureReason::SelectionNotReady,
                    CaptureDiagnosticStage::CopyTimedOut,
                ),
                Ia2Failure::CopyNoText => (
                    CaptureFailureReason::SelectionNotReady,
                    CaptureDiagnosticStage::CopyNoText,
                ),
                Ia2Failure::CopyRestoreBusy => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopyRestoreBusy,
                ),
                Ia2Failure::CopyRestoreSuperseded => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopyRestoreSuperseded,
                ),
                Ia2Failure::CopyRestoreWriteFailed => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopyRestoreWriteFailed,
                ),
                Ia2Failure::CopySecurityUnavailable => (
                    CaptureFailureReason::ProviderUnavailable,
                    CaptureDiagnosticStage::CopySecurityUnavailable,
                ),
            };
            trace.ia2_stage = Some(stage);
            CaptureAttempt::Failed(reason)
        }
    }
}

impl<T> CaptureAttempt<T> {
    fn map_captured<U>(self, map: impl FnOnce(T) -> U) -> CaptureAttempt<U> {
        match self {
            Self::Captured(value) => CaptureAttempt::Captured(map(value)),
            Self::Empty => CaptureAttempt::Empty,
            Self::Retryable(reason) => CaptureAttempt::Retryable(reason),
            Self::Failed(reason) => CaptureAttempt::Failed(reason),
        }
    }
}

fn merge_attempts<T>(first: CaptureAttempt<T>, second: CaptureAttempt<T>) -> CaptureAttempt<T> {
    if attempt_rank(&second) > attempt_rank(&first) {
        second
    } else {
        first
    }
}

fn attempt_rank<T>(attempt: &CaptureAttempt<T>) -> u8 {
    match attempt {
        CaptureAttempt::Captured(_) => 100,
        CaptureAttempt::Failed(CaptureFailureReason::ProtectedText) => 95,
        CaptureAttempt::Failed(CaptureFailureReason::SelectionTooLarge) => 90,
        CaptureAttempt::Retryable(_) => 70,
        CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable) => 65,
        CaptureAttempt::Empty => 60,
        CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl) => 30,
        CaptureAttempt::Failed(CaptureFailureReason::TargetUnavailable) => 20,
        CaptureAttempt::Failed(CaptureFailureReason::SelectionNotReady) => 15,
    }
}

fn stops_traversal<T>(attempt: &CaptureAttempt<T>) -> bool {
    matches!(
        attempt,
        CaptureAttempt::Captured(_)
            | CaptureAttempt::Failed(CaptureFailureReason::ProtectedText)
            | CaptureAttempt::Failed(CaptureFailureReason::SelectionTooLarge)
    )
}

fn find_selection(
    automation: &IUIAutomation,
    point: POINT,
    prefer_focused: bool,
    target_root: Option<HWND>,
    allow_descendant_search: bool,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    let focused = unsafe { automation.GetFocusedElement() }.ok();
    let mut descendant_budget = allow_descendant_search.then(DescendantSearchBudget::new);
    if prefer_focused {
        if native_edit_at_point(point).is_some() {
            return selection_from_point(
                automation,
                point,
                target_root,
                &mut descendant_budget,
                trace,
            );
        }
        return focused.as_ref().map_or(
            CaptureAttempt::Failed(CaptureFailureReason::TargetUnavailable),
            |element| {
                selection_from_element_and_ancestors(
                    automation,
                    element,
                    target_root,
                    &mut descendant_budget,
                    trace,
                )
            },
        );
    }

    let point_attempt = selection_from_point(
        automation,
        point,
        target_root,
        &mut descendant_budget,
        trace,
    );
    if stops_traversal(&point_attempt) {
        return point_attempt;
    }

    let Some(focused) = focused else {
        return point_attempt;
    };
    if !focused_element_matches_point(automation, &focused, point) {
        return point_attempt;
    }

    merge_attempts(
        point_attempt,
        selection_from_element_and_ancestors(
            automation,
            &focused,
            target_root,
            &mut descendant_budget,
            trace,
        ),
    )
}

fn focused_element_matches_point(
    automation: &IUIAutomation,
    focused: &IUIAutomationElement,
    point: POINT,
) -> bool {
    let Some(target_root) = root_window_at_point(point) else {
        return false;
    };
    if element_or_ancestor_has_root(automation, focused, target_root) {
        return true;
    }

    if foreground_root_window() != Some(target_root) {
        return false;
    }
    if unsafe { focused.CurrentHasKeyboardFocus() }
        .ok()
        .is_some_and(|has_focus| !has_focus.as_bool())
    {
        return false;
    }
    element_or_ancestor_bounds_contain(automation, focused, point)
}

fn element_or_ancestor_has_root(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
    target_root: HWND,
) -> bool {
    let control_match = unsafe { automation.ControlViewWalker() }
        .ok()
        .is_some_and(|walker| element_chain_has_root(element, &walker, target_root));
    control_match
        || unsafe { automation.RawViewWalker() }
            .ok()
            .is_some_and(|walker| element_chain_has_root(element, &walker, target_root))
}

fn element_chain_has_root(
    element: &IUIAutomationElement,
    walker: &IUIAutomationTreeWalker,
    target_root: HWND,
) -> bool {
    let mut element = element.clone();
    for _ in 0..=MAX_UIA_ANCESTORS {
        if unsafe { element.CurrentNativeWindowHandle() }
            .ok()
            .and_then(root_window)
            == Some(target_root)
        {
            return true;
        }
        let Ok(parent) = (unsafe { walker.GetParentElement(&element) }) else {
            break;
        };
        element = parent;
    }
    false
}

fn element_or_ancestor_bounds_contain(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
    point: POINT,
) -> bool {
    let raw_result = unsafe { automation.RawViewWalker() }
        .ok()
        .and_then(|walker| element_chain_bounds_contain(element, &walker, point));
    raw_result
        .or_else(|| {
            unsafe { automation.ControlViewWalker() }
                .ok()
                .and_then(|walker| element_chain_bounds_contain(element, &walker, point))
        })
        .unwrap_or(false)
}

fn element_chain_bounds_contain(
    element: &IUIAutomationElement,
    walker: &IUIAutomationTreeWalker,
    point: POINT,
) -> Option<bool> {
    let mut element = element.clone();
    for _ in 0..=MAX_UIA_ANCESTORS {
        if matches!(
            current_control_kind(&element),
            UiaControlKind::TextContent | UiaControlKind::Edit
        ) && let Ok(rect) = unsafe { element.CurrentBoundingRectangle() }
            && rect.right > rect.left
            && rect.bottom > rect.top
        {
            return Some(rect_contains_point(rect, point, FOCUSED_BOUNDS_TOLERANCE));
        }
        let Ok(parent) = (unsafe { walker.GetParentElement(&element) }) else {
            break;
        };
        element = parent;
    }
    None
}

fn rect_contains_point(rect: RECT, point: POINT, tolerance: i32) -> bool {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return false;
    }
    let tolerance = i64::from(tolerance.max(0));
    let x = i64::from(point.x);
    let y = i64::from(point.y);
    x >= i64::from(rect.left) - tolerance
        && x < i64::from(rect.right) + tolerance
        && y >= i64::from(rect.top) - tolerance
        && y < i64::from(rect.bottom) + tolerance
}

fn root_window_at_point(point: POINT) -> Option<HWND> {
    root_window(unsafe { WindowFromPoint(point) })
}

fn foreground_root_window() -> Option<HWND> {
    root_window(unsafe { GetForegroundWindow() })
}

fn root_window(window: HWND) -> Option<HWND> {
    if window.0.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    Some(if root.0.is_null() { window } else { root })
}

fn selection_from_point(
    automation: &IUIAutomation,
    point: POINT,
    target_root: Option<HWND>,
    descendant_budget: &mut Option<DescendantSearchBudget>,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    let native_edit = native_edit_at_point(point);
    if native_edit.as_ref().is_some_and(|edit| edit.is_password) {
        return CaptureAttempt::Failed(CaptureFailureReason::ProtectedText);
    }
    let point_element = unsafe { automation.ElementFromPoint(point) }.ok();
    if let Some(edit) = native_edit {
        if point_element
            .as_ref()
            .is_some_and(|element| element_or_ancestor_has_hard_protection(automation, element))
        {
            return CaptureAttempt::Failed(CaptureFailureReason::ProtectedText);
        }
        trace.observe_native_candidate();
        let attempt = native_edit_selection(edit.window);
        trace.observe_attempt(&attempt);
        return attempt;
    }

    let point_attempt = match point_element {
        Some(element) => selection_from_element_and_ancestors(
            automation,
            &element,
            target_root,
            descendant_budget,
            trace,
        ),
        None => CaptureAttempt::Failed(CaptureFailureReason::TargetUnavailable),
    };
    if stops_traversal(&point_attempt) {
        return point_attempt;
    }

    point_attempt
}

fn selection_from_element_and_ancestors(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
    target_root: Option<HWND>,
    descendant_budget: &mut Option<DescendantSearchBudget>,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    let candidates = collect_element_candidates(automation, element);

    // Password policy is a preflight over every reachable ancestor. Text must
    // never be requested from a child before a protected Edit parent is seen.
    let access_decisions: Vec<_> = candidates
        .iter()
        .map(|candidate| {
            let decision = element_access_decision(candidate);
            trace.observe_candidate(decision);
            decision
        })
        .collect();
    if access_chain_is_protected(&access_decisions) {
        return CaptureAttempt::Failed(CaptureFailureReason::ProtectedText);
    }

    let mut result = CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
    for (candidate, decision) in candidates.iter().zip(access_decisions) {
        if decision == ElementAccessDecision::Skip {
            continue;
        }
        let attempt = selection_from_allowed_element(candidate, trace);
        if stops_traversal(&attempt) {
            return attempt;
        }
        result = merge_attempts(result, attempt);
    }
    if should_search_descendants(descendant_budget.is_some(), &result)
        && let Some(budget) = descendant_budget.as_mut()
    {
        let descendant_attempt =
            selection_from_safe_descendants(automation, element, target_root, trace, budget);
        if stops_traversal(&descendant_attempt) {
            return descendant_attempt;
        }
        result = merge_attempts(result, descendant_attempt);
    }
    result
}

fn should_search_descendants<T>(
    allow_descendant_search: bool,
    attempt: &CaptureAttempt<T>,
) -> bool {
    allow_descendant_search
        && matches!(
            attempt,
            CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl)
        )
}

struct DescendantSearchBudget {
    deadline: Instant,
    nodes_remaining: usize,
    providers_remaining: usize,
}

impl DescendantSearchBudget {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + UIA_DESCENDANT_SEARCH_BUDGET,
            nodes_remaining: MAX_UIA_DESCENDANT_NODES,
            providers_remaining: MAX_UIA_DESCENDANT_PROVIDERS,
        }
    }

    fn can_traverse(&self) -> bool {
        descendant_budget_available(self.nodes_remaining, self.providers_remaining)
            && self.within_deadline()
    }

    fn within_deadline(&self) -> bool {
        Instant::now() < self.deadline
    }
}

fn selection_from_safe_descendants(
    automation: &IUIAutomation,
    seed: &IUIAutomationElement,
    target_root: Option<HWND>,
    trace: &mut AttemptTrace,
    budget: &mut DescendantSearchBudget,
) -> CaptureAttempt<SelectionData> {
    let Some(target_root) = target_root else {
        return CaptureAttempt::Failed(CaptureFailureReason::TargetUnavailable);
    };
    if !budget.can_traverse() {
        return CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
    }
    if !element_or_ancestor_has_root(automation, seed, target_root) {
        return CaptureAttempt::Failed(CaptureFailureReason::TargetUnavailable);
    }
    if !budget.can_traverse() {
        return CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
    }
    trace.descendant_search_attempted = true;

    let control_attempt = unsafe { automation.ControlViewWalker() }.ok().map_or(
        CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl),
        |walker| selection_from_descendant_tree(seed, &walker, trace, target_root, budget),
    );
    if !matches!(
        control_attempt,
        CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl)
    ) || !budget.can_traverse()
    {
        return control_attempt;
    }

    let raw_attempt = unsafe { automation.RawViewWalker() }.ok().map_or(
        CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl),
        |walker| selection_from_descendant_tree(seed, &walker, trace, target_root, budget),
    );
    merge_attempts(control_attempt, raw_attempt)
}

fn selection_from_descendant_tree(
    seed: &IUIAutomationElement,
    walker: &IUIAutomationTreeWalker,
    trace: &mut AttemptTrace,
    target_root: HWND,
    budget: &mut DescendantSearchBudget,
) -> CaptureAttempt<SelectionData> {
    let mut queue = VecDeque::from([(seed.clone(), 0_usize)]);
    let mut candidates = Vec::with_capacity(MAX_UIA_DESCENDANT_PROVIDERS);

    'search: while let Some((parent, depth)) = queue.pop_front() {
        if depth >= MAX_UIA_DESCENDANT_DEPTH || !budget.can_traverse() {
            continue;
        }
        let Ok(mut child) = (unsafe { walker.GetFirstChildElement(&parent) }) else {
            continue;
        };
        loop {
            if !budget.can_traverse() {
                break 'search;
            }
            budget.nodes_remaining -= 1;
            if !descendant_matches_target_root(&child, target_root) {
                trace.observe_candidate(ElementAccessDecision::Skip);
                let Ok(sibling) = (unsafe { walker.GetNextSiblingElement(&child) }) else {
                    break;
                };
                child = sibling;
                continue;
            }
            let decision = element_access_decision(&child);
            trace.observe_candidate(decision);
            if decision == ElementAccessDecision::Allow {
                candidates.push(child.clone());
                budget.providers_remaining -= 1;
            }
            if descendant_should_enqueue(decision, depth + 1) {
                queue.push_back((child.clone(), depth + 1));
            }
            if !budget.can_traverse() {
                break 'search;
            }

            let Ok(sibling) = (unsafe { walker.GetNextSiblingElement(&child) }) else {
                break;
            };
            child = sibling;
        }
    }

    let mut result = CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
    for candidate in candidates {
        if !budget.within_deadline() {
            break;
        }
        let attempt = selection_from_text_patterns(&candidate, trace);
        if stops_traversal(&attempt) {
            return attempt;
        }
        result = merge_attempts(result, attempt);
    }
    result
}

fn descendant_budget_available(node_budget: usize, provider_budget: usize) -> bool {
    node_budget > 0 && provider_budget > 0
}

fn descendant_should_enqueue(decision: ElementAccessDecision, next_depth: usize) -> bool {
    decision != ElementAccessDecision::Reject && next_depth < MAX_UIA_DESCENDANT_DEPTH
}

fn descendant_matches_target_root(element: &IUIAutomationElement, target_root: HWND) -> bool {
    match unsafe { element.CurrentNativeWindowHandle() } {
        Ok(window) if !window.0.is_null() => root_window(window) == Some(target_root),
        Ok(_) | Err(_) => true,
    }
}

fn collect_element_candidates(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
) -> Vec<IUIAutomationElement> {
    let mut candidates = vec![element.clone()];
    if let Ok(walker) = unsafe { automation.RawViewWalker() } {
        collect_element_ancestors(element, &walker, &mut candidates);
    } else if let Ok(walker) = unsafe { automation.ControlViewWalker() } {
        collect_element_ancestors(element, &walker, &mut candidates);
    }
    candidates
}

fn element_or_ancestor_has_hard_protection(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
) -> bool {
    collect_element_candidates(automation, element)
        .iter()
        .any(element_has_hard_protection)
}

fn element_has_hard_protection(element: &IUIAutomationElement) -> bool {
    let native_password_state =
        native_edit_info(element).map_or(NativePasswordState::Unknown, |edit| {
            if edit.is_password {
                NativePasswordState::Password
            } else {
                NativePasswordState::Safe
            }
        });
    hard_protection_policy(explicit_uia_password_state(element), native_password_state)
}

fn collect_element_ancestors(
    element: &IUIAutomationElement,
    walker: &IUIAutomationTreeWalker,
    candidates: &mut Vec<IUIAutomationElement>,
) {
    let mut element = element.clone();
    for _ in 0..MAX_UIA_ANCESTORS {
        let Ok(parent) = (unsafe { walker.GetParentElement(&element) }) else {
            break;
        };
        candidates.push(parent.clone());
        element = parent;
    }
}

fn selection_from_allowed_element(
    element: &IUIAutomationElement,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    let native_edit = native_edit_info(element);
    if native_edit.is_some() {
        trace.observe_native_candidate();
    }

    let pattern_attempt = selection_from_text_patterns(element, trace);
    if stops_traversal(&pattern_attempt) {
        return pattern_attempt;
    }

    let native_attempt = native_edit.map_or(
        CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl),
        |edit| native_edit_selection(edit.window),
    );
    if !matches!(
        &native_attempt,
        CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl)
    ) {
        trace.observe_attempt(&native_attempt);
    }
    merge_attempts(pattern_attempt, native_attempt)
}

fn selection_from_text_patterns(
    element: &IUIAutomationElement,
    trace: &mut AttemptTrace,
) -> CaptureAttempt<SelectionData> {
    let mut attempt = CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
    if let Ok(pattern) =
        unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }
    {
        trace.observe_pattern();
        let pattern_attempt = selection_from_text_pattern(&pattern);
        trace.observe_attempt(&pattern_attempt);
        attempt = merge_attempts(attempt, pattern_attempt);
    }
    if stops_traversal(&attempt) {
        return attempt;
    }
    if let Ok(pattern) =
        unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) }
    {
        trace.observe_pattern();
        let pattern_attempt = selection_from_text_pattern(&pattern);
        trace.observe_attempt(&pattern_attempt);
        attempt = merge_attempts(attempt, pattern_attempt);
    }
    attempt
}

fn explicit_uia_password_state(element: &IUIAutomationElement) -> Option<bool> {
    let variant =
        unsafe { element.GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, true) }.ok()?;
    let variant = VariantOwner(variant);
    let value = unsafe { &*variant.0.Anonymous.Anonymous };
    if value.vt != VT_BOOL {
        return None;
    }
    Some(unsafe { value.Anonymous.boolVal }.0 != 0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiaControlKind {
    Edit,
    TextContent,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ElementAccessDecision {
    Allow,
    Skip,
    Reject,
}

fn current_control_kind(element: &IUIAutomationElement) -> UiaControlKind {
    match unsafe { element.CurrentControlType() } {
        Ok(control_type) if control_type == UIA_EditControlTypeId => UiaControlKind::Edit,
        Ok(control_type)
            if control_type == UIA_DocumentControlTypeId
                || control_type == UIA_TextControlTypeId =>
        {
            UiaControlKind::TextContent
        }
        Ok(_) => UiaControlKind::Other,
        Err(_) => UiaControlKind::Unknown,
    }
}

fn selection_from_text_pattern(
    pattern: &IUIAutomationTextPattern,
) -> CaptureAttempt<SelectionData> {
    let ranges = match unsafe { pattern.GetSelection() } {
        Ok(ranges) => ranges,
        Err(_) => return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable),
    };
    let length = match unsafe { ranges.Length() } {
        Ok(length) if length > 0 => length,
        Ok(_) => {
            return CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady);
        }
        Err(_) => return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable),
    };

    let mut attempt = CaptureAttempt::Empty;
    for index in 0..length {
        let range = match unsafe { ranges.GetElement(index) } {
            Ok(range) => range,
            Err(_) => {
                attempt = merge_attempts(
                    attempt,
                    CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable),
                );
                continue;
            }
        };
        let text = match unsafe { range.GetText((MAX_CAPTURE_TEXT_CHARS + 1) as i32) } {
            Ok(text) => text.to_string(),
            Err(_) => {
                attempt = merge_attempts(
                    attempt,
                    CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable),
                );
                continue;
            }
        };
        match classify_captured_text(&text) {
            CapturedTextState::Ready => {
                return CaptureAttempt::Captured(SelectionData {
                    text,
                    method: CaptureMethod::Uia,
                    rects: selection_rectangles(&range),
                });
            }
            CapturedTextState::NotReady => {
                attempt = merge_attempts(
                    attempt,
                    CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady),
                );
            }
            CapturedTextState::Empty => {}
            CapturedTextState::TooLarge => {
                return CaptureAttempt::Failed(CaptureFailureReason::SelectionTooLarge);
            }
        }
    }
    attempt
}

fn element_access_policy(
    uia_password_state: Option<bool>,
    native_password_state: NativePasswordState,
    control_kind: UiaControlKind,
) -> ElementAccessDecision {
    if native_password_state == NativePasswordState::Password {
        return ElementAccessDecision::Reject;
    }
    match uia_password_state {
        Some(true) => ElementAccessDecision::Reject,
        Some(false) => ElementAccessDecision::Allow,
        None => match native_password_state {
            NativePasswordState::Safe => ElementAccessDecision::Allow,
            NativePasswordState::Password => ElementAccessDecision::Reject,
            NativePasswordState::Unknown => match control_kind {
                UiaControlKind::TextContent => ElementAccessDecision::Allow,
                UiaControlKind::Edit => ElementAccessDecision::Reject,
                UiaControlKind::Other | UiaControlKind::Unknown => ElementAccessDecision::Skip,
            },
        },
    }
}

fn hard_protection_policy(
    uia_password_state: Option<bool>,
    native_password_state: NativePasswordState,
) -> bool {
    uia_password_state == Some(true) || native_password_state == NativePasswordState::Password
}

fn element_access_decision(element: &IUIAutomationElement) -> ElementAccessDecision {
    let native_password_state =
        native_edit_info(element).map_or(NativePasswordState::Unknown, |edit| {
            if edit.is_password {
                NativePasswordState::Password
            } else {
                NativePasswordState::Safe
            }
        });
    element_access_policy(
        explicit_uia_password_state(element),
        native_password_state,
        current_control_kind(element),
    )
}

fn access_chain_is_protected(decisions: &[ElementAccessDecision]) -> bool {
    decisions.contains(&ElementAccessDecision::Reject)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativePasswordState {
    Safe,
    Password,
    Unknown,
}

struct NativeEditInfo {
    window: HWND,
    is_password: bool,
}

fn native_edit_info(element: &IUIAutomationElement) -> Option<NativeEditInfo> {
    let window = unsafe { element.CurrentNativeWindowHandle() }.ok()?;
    native_edit_info_from_window(window)
}

fn native_edit_at_point(point: POINT) -> Option<NativeEditInfo> {
    let window = unsafe { WindowFromPoint(point) };
    native_edit_info_from_window(window)
}

fn native_edit_info_from_window(window: HWND) -> Option<NativeEditInfo> {
    if window.0.is_null() {
        return None;
    }
    let class_name = window_class_name(window)?;
    if !is_standard_edit_class(&class_name) {
        return None;
    }

    unsafe { SetLastError(WIN32_ERROR(0)) };
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    if style == 0 && unsafe { GetLastError() }.0 != 0 {
        return None;
    }

    Some(NativeEditInfo {
        window,
        is_password: style_has_password(style),
    })
}

fn style_has_password(style: isize) -> bool {
    style & ES_PASSWORD as isize != 0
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

fn native_edit_selection(window: HWND) -> CaptureAttempt<SelectionData> {
    let mut start = 0_u32;
    let mut end = 0_u32;
    if send_message_timeout(
        window,
        EM_GETSEL,
        WPARAM((&mut start as *mut u32) as usize),
        LPARAM((&mut end as *mut u32) as isize),
    )
    .is_none()
    {
        return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable);
    }
    if start >= end {
        return CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady);
    }

    let Some(text_length) = send_message_timeout(window, WM_GETTEXTLENGTH, WPARAM(0), LPARAM(0))
    else {
        return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable);
    };
    if text_length > MAX_CAPTURE_TEXT_CHARS || end as usize > text_length {
        return CaptureAttempt::Failed(CaptureFailureReason::SelectionTooLarge);
    }

    let mut buffer = vec![0_u16; text_length.saturating_add(1)];
    let Some(copied) = send_message_timeout(
        window,
        WM_GETTEXT,
        WPARAM(buffer.len()),
        LPARAM(buffer.as_mut_ptr() as isize),
    ) else {
        return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable);
    };
    let start = start as usize;
    let end = end as usize;
    if copied < end || end > buffer.len() {
        return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable);
    }
    let Ok(text) = String::from_utf16(&buffer[start..end]) else {
        return CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable);
    };
    match classify_captured_text(&text) {
        CapturedTextState::Ready => CaptureAttempt::Captured(SelectionData {
            text,
            method: CaptureMethod::NativeEdit,
            rects: Vec::new(),
        }),
        CapturedTextState::Empty | CapturedTextState::NotReady => CaptureAttempt::Empty,
        CapturedTextState::TooLarge => {
            CaptureAttempt::Failed(CaptureFailureReason::SelectionTooLarge)
        }
    }
}

fn send_message_timeout(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<usize> {
    let mut result = 0_usize;
    let delivered = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            NATIVE_MESSAGE_TIMEOUT_MS,
            Some(&mut result),
        )
    };
    (delivered.0 != 0).then_some(result)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CapturedTextState {
    Ready,
    Empty,
    NotReady,
    TooLarge,
}

fn classify_captured_text(text: &str) -> CapturedTextState {
    if text.is_empty() {
        CapturedTextState::NotReady
    } else if text.trim().is_empty() {
        CapturedTextState::Empty
    } else if text.chars().count() > MAX_CAPTURE_TEXT_CHARS {
        CapturedTextState::TooLarge
    } else {
        CapturedTextState::Ready
    }
}

#[cfg(test)]
fn is_capturable_text(text: &str) -> bool {
    classify_captured_text(text) == CapturedTextState::Ready
}

fn selection_rectangles(range: &IUIAutomationTextRange) -> Vec<ScreenRect> {
    let Ok(array) = (unsafe { range.GetBoundingRectangles() }) else {
        return Vec::new();
    };
    rectangles_from_safearray(array).unwrap_or_default()
}

fn rectangles_from_safearray(array: *mut SAFEARRAY) -> Option<Vec<ScreenRect>> {
    if array.is_null() {
        return None;
    }
    let _owner = SafeArrayOwner(array);
    if unsafe { SafeArrayGetDim(array) } != 1 {
        return None;
    }
    let lower = unsafe { SafeArrayGetLBound(array, 1) }.ok()?;
    let upper = unsafe { SafeArrayGetUBound(array, 1) }.ok()?;
    if upper < lower {
        return Some(Vec::new());
    }
    let length = usize::try_from(upper - lower + 1).ok()?;
    let mut data = ptr::null_mut::<c_void>();
    unsafe { SafeArrayAccessData(array, &mut data) }.ok()?;
    let _access = SafeArrayAccess(array);
    if data.is_null() {
        return None;
    }
    let values = unsafe { std::slice::from_raw_parts(data.cast::<f64>(), length) };
    Some(rectangles_from_values(values))
}

fn rectangles_from_values(values: &[f64]) -> Vec<ScreenRect> {
    values
        .chunks_exact(4)
        .filter_map(|chunk| {
            let rect = ScreenRect {
                x: chunk[0],
                y: chunk[1],
                width: chunk[2],
                height: chunk[3],
            };
            (rect.x.is_finite()
                && rect.y.is_finite()
                && rect.width.is_finite()
                && rect.height.is_finite()
                && rect.width > 0.0
                && rect.height > 0.0)
                .then_some(rect)
        })
        .collect()
}

fn monitor_work_area(point: POINT) -> Option<ScreenRect> {
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    Some(ScreenRect {
        x: f64::from(info.rcWork.left),
        y: f64::from(info.rcWork.top),
        width: f64::from(info.rcWork.right - info.rcWork.left),
        height: f64::from(info.rcWork.bottom - info.rcWork.top),
    })
}

#[derive(Default)]
struct ForegroundMetadata {
    title: Option<String>,
    process_name: Option<String>,
    executable_path: Option<String>,
}

fn window_metadata(window: HWND) -> ForegroundMetadata {
    if window.0.is_null() {
        return ForegroundMetadata::default();
    }
    let mut process_id = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };

    let executable_path = process_path(process_id);
    ForegroundMetadata {
        title: window_title(window),
        process_name: executable_path
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
            .map(|name| name.to_string_lossy().into_owned()),
        executable_path,
    }
}

fn window_prefers_controlled_copy(window: HWND) -> bool {
    let mut process_id = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
    process_name(process_id)
        .as_deref()
        .is_some_and(is_wecom_process_name)
}

fn canonical_source_root(point_root: Option<HWND>, foreground_root: Option<HWND>) -> Option<HWND> {
    canonical_source_root_by_profile(
        point_root,
        foreground_root,
        point_root.is_some_and(window_prefers_controlled_copy),
        foreground_root.is_some_and(window_prefers_controlled_copy),
    )
}

fn canonical_source_root_by_profile(
    point_root: Option<HWND>,
    foreground_root: Option<HWND>,
    point_uses_controlled_copy: bool,
    foreground_uses_controlled_copy: bool,
) -> Option<HWND> {
    if point_uses_controlled_copy && foreground_uses_controlled_copy {
        foreground_root.or(point_root)
    } else {
        point_root
    }
}

fn is_wecom_process_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("wxwork.exe") || name.eq_ignore_ascii_case("wxworkweb.exe")
}

fn window_title(window: HWND) -> Option<String> {
    let length = unsafe { GetWindowTextLengthW(window) };
    if length <= 0 {
        return None;
    }
    let mut buffer = vec![0_u16; usize::try_from(length).ok()?.saturating_add(1)];
    let copied = unsafe { GetWindowTextW(window, &mut buffer) };
    (copied > 0).then(|| String::from_utf16_lossy(&buffer[..copied as usize]))
}

fn process_name(process_id: u32) -> Option<String> {
    process_path(process_id).and_then(|path| {
        Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    })
}

fn process_path(process_id: u32) -> Option<String> {
    if process_id == 0 {
        return None;
    }
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let _handle = ProcessHandle(process);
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
    Some(
        PathBuf::from(OsString::from_wide(&buffer[..length as usize]))
            .to_string_lossy()
            .into_owned(),
    )
}

fn run_mouse_hook(
    sender: SyncSender<WorkerMessage>,
    ready_sender: SyncSender<Result<u32, String>>,
) {
    let thread_id = unsafe { GetCurrentThreadId() };
    let mut message = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    HOOK_CONTEXT.with(|context| {
        *context.borrow_mut() = Some(HookContext {
            sender,
            pointer_down: None,
        });
    });

    let hook = match install_mouse_hook() {
        Ok(hook) => hook,
        Err(error) => {
            HOOK_CONTEXT.with(|context| *context.borrow_mut() = None);
            let _ = ready_sender.send(Err(error));
            return;
        }
    };
    let _hook = HookHandle(hook);
    let _ = ready_sender.send(Ok(thread_id));

    loop {
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 == -1 || !result.as_bool() {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    HOOK_CONTEXT.with(|context| *context.borrow_mut() = None);
}

fn install_mouse_hook() -> Result<HHOOK, String> {
    let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    unsafe {
        SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(mouse_hook_proc),
            Some(HINSTANCE(module.0)),
            0,
        )
    }
    .map_err(|error| error.to_string())
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && matches!(wparam.0 as u32, WM_LBUTTONDOWN | WM_LBUTTONUP) {
        let mouse = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        HOOK_CONTEXT.with(|context| {
            let mut context_slot = context.borrow_mut();
            let Some(context) = context_slot.as_mut() else {
                return;
            };
            if wparam.0 as u32 == WM_LBUTTONDOWN {
                context.pointer_down = Some(mouse.pt);
            } else {
                let pointer_down = context.pointer_down.take();
                let drag_start = pointer_down.filter(|start| pointer_dragged(*start, mouse.pt));
                let extended = drag_start.is_some();
                let _ = context.sender.try_send(WorkerMessage::MouseUp {
                    point: mouse.pt,
                    drag_start,
                    extended,
                });
            }
        });
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn pointer_dragged(start: POINT, end: POINT) -> bool {
    let dx = i64::from(end.x) - i64::from(start.x);
    let dy = i64::from(end.y) - i64::from(start.y);
    dx.saturating_mul(dx) + dy.saturating_mul(dy)
        >= i64::from(DRAG_DISTANCE_THRESHOLD).saturating_mul(i64::from(DRAG_DISTANCE_THRESHOLD))
}

fn point_belongs_to_process(point: POINT, process_id: u32) -> bool {
    process_id_at_point(point) == Some(process_id)
}

fn process_id_at_point(point: POINT) -> Option<u32> {
    let window = unsafe { WindowFromPoint(point) };
    if window.0.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let candidate = if root.0.is_null() { window } else { root };
    let mut owner_process_id = 0;
    unsafe { GetWindowThreadProcessId(candidate, Some(&mut owner_process_id)) };
    (owner_process_id != 0).then_some(owner_process_id)
}

struct SelectionData {
    text: String,
    method: CaptureMethod,
    rects: Vec<ScreenRect>,
}

struct SelectionSignature {
    text: String,
    anchor_x: i32,
    anchor_y: i32,
    emitted_at: Instant,
}

impl SelectionSignature {
    fn new(selection: &CapturedSelection) -> Self {
        Self {
            text: selection.text.clone(),
            anchor_x: selection.anchor_x,
            anchor_y: selection.anchor_y,
            emitted_at: Instant::now(),
        }
    }
}

fn is_duplicate(
    previous: &Option<SelectionSignature>,
    selection: &CapturedSelection,
    now: Instant,
) -> bool {
    previous.as_ref().is_some_and(|previous| {
        previous.text == selection.text
            && previous.anchor_x == selection.anchor_x
            && previous.anchor_y == selection.anchor_y
            && now.duration_since(previous.emitted_at) < DUPLICATE_WINDOW
    })
}

struct ComApartment;

impl ComApartment {
    fn initialize() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|error| error.to_string())?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct HookHandle(HHOOK);

impl Drop for HookHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

struct ProcessHandle(windows::Win32::Foundation::HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct SafeArrayOwner(*mut SAFEARRAY);

impl Drop for SafeArrayOwner {
    fn drop(&mut self) {
        unsafe {
            let _ = SafeArrayDestroy(self.0);
        }
    }
}

struct SafeArrayAccess(*mut SAFEARRAY);

impl Drop for SafeArrayAccess {
    fn drop(&mut self) {
        unsafe {
            let _ = SafeArrayUnaccessData(self.0);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::RecvTimeoutError;
    use windows::{
        Win32::UI::{
            Controls::EM_SETSEL,
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, ES_MULTILINE, SendMessageW, WINDOW_EX_STYLE,
                WINDOW_STYLE, WS_POPUP,
            },
        },
        core::{PCWSTR, w},
    };

    #[test]
    fn meaningful_check_does_not_modify_original_text() {
        let text = "  line one\r\nline two  ";
        assert!(is_capturable_text(text));
        assert_eq!(text, "  line one\r\nline two  ");
        assert!(!is_capturable_text(" \r\n\t"));
        assert!(!is_capturable_text(&"x".repeat(MAX_CAPTURE_TEXT_CHARS + 1)));
    }

    #[test]
    fn password_access_matrix_is_conservative_without_blocking_text_providers() {
        use ElementAccessDecision::{Allow, Reject, Skip};

        let cases = [
            (
                Some(true),
                NativePasswordState::Safe,
                UiaControlKind::TextContent,
                Reject,
            ),
            (
                Some(false),
                NativePasswordState::Password,
                UiaControlKind::TextContent,
                Reject,
            ),
            (
                Some(false),
                NativePasswordState::Unknown,
                UiaControlKind::Other,
                Allow,
            ),
            (None, NativePasswordState::Safe, UiaControlKind::Edit, Allow),
            (
                None,
                NativePasswordState::Password,
                UiaControlKind::TextContent,
                Reject,
            ),
            (
                None,
                NativePasswordState::Unknown,
                UiaControlKind::TextContent,
                Allow,
            ),
            (
                None,
                NativePasswordState::Unknown,
                UiaControlKind::Edit,
                Reject,
            ),
            (
                None,
                NativePasswordState::Unknown,
                UiaControlKind::Other,
                Skip,
            ),
            (
                None,
                NativePasswordState::Unknown,
                UiaControlKind::Unknown,
                Skip,
            ),
        ];

        for (uia, native, control, expected) in cases {
            assert_eq!(element_access_policy(uia, native, control), expected);
        }
    }

    #[test]
    fn protected_ancestor_blocks_text_child_before_capture() {
        assert!(access_chain_is_protected(&[
            ElementAccessDecision::Allow,
            ElementAccessDecision::Reject,
            ElementAccessDecision::Skip,
        ]));
        assert!(!access_chain_is_protected(&[
            ElementAccessDecision::Allow,
            ElementAccessDecision::Skip,
        ]));
    }

    #[test]
    fn native_edit_class_allowlist_is_exact() {
        assert!(is_standard_edit_class("Edit"));
        assert!(is_standard_edit_class("RichEdit20W"));
        assert!(is_standard_edit_class("RICHEDIT50W"));
        assert!(is_standard_edit_class("RichEditD2DPT"));
        assert!(!is_standard_edit_class("EditableWidget"));
        assert!(!is_standard_edit_class("PasswordBox"));
    }

    #[test]
    fn native_password_style_policy_detects_password_bit() {
        assert!(!style_has_password(0));
        assert!(!style_has_password(ES_MULTILINE as isize));
        assert!(style_has_password(ES_PASSWORD as isize));
        assert!(style_has_password((ES_MULTILINE | ES_PASSWORD) as isize));
    }

    #[test]
    fn native_edit_fallback_preserves_utf16_selection_exactly() {
        let prefix = "head\r\n";
        let expected = "  中文 😀 line\r\n";
        let content = format!("{prefix}{expected}tail  ");
        let wide: Vec<u16> = content.encode_utf16().chain(Some(0)).collect();
        let module = unsafe { GetModuleHandleW(None) }.unwrap();
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                PCWSTR(wide.as_ptr()),
                WINDOW_STYLE(WS_POPUP.0 | ES_MULTILINE as u32),
                0,
                0,
                320,
                200,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
        }
        .unwrap();
        let _window = TestWindow(window);
        let start = prefix.encode_utf16().count();
        let end = start + expected.encode_utf16().count();
        unsafe {
            SendMessageW(
                window,
                EM_SETSEL,
                Some(WPARAM(start)),
                Some(LPARAM(end as isize)),
            );
        }

        let CaptureAttempt::Captured(selection) = native_edit_selection(window) else {
            panic!("native edit selection should be captured");
        };
        assert_eq!(selection.text, expected);
    }

    #[test]
    fn native_password_evidence_is_always_terminal() {
        for uia in [Some(true), Some(false), None] {
            assert_eq!(
                element_access_policy(
                    uia,
                    NativePasswordState::Password,
                    UiaControlKind::TextContent,
                ),
                ElementAccessDecision::Reject
            );
        }
    }

    #[test]
    fn explicit_uia_password_blocks_even_a_native_safe_edit() {
        assert!(hard_protection_policy(
            Some(true),
            NativePasswordState::Safe
        ));
        assert!(!hard_protection_policy(
            Some(false),
            NativePasswordState::Safe
        ));
    }

    #[test]
    fn focused_bounds_support_negative_monitor_coordinates() {
        let rect = RECT {
            left: -1400,
            top: -800,
            right: -400,
            bottom: 200,
        };
        assert!(rect_contains_point(
            rect,
            POINT { x: -900, y: -200 },
            FOCUSED_BOUNDS_TOLERANCE
        ));
        assert!(!rect_contains_point(
            rect,
            POINT { x: 0, y: 0 },
            FOCUSED_BOUNDS_TOLERANCE
        ));
    }

    #[test]
    fn only_selection_not_ready_is_retryable() {
        let retryable: CaptureAttempt<()> =
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady);
        let unsupported: CaptureAttempt<()> =
            CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
        let protected: CaptureAttempt<()> =
            CaptureAttempt::Failed(CaptureFailureReason::ProtectedText);

        assert!(matches!(retryable, CaptureAttempt::Retryable(_)));
        assert!(!matches!(unsupported, CaptureAttempt::Retryable(_)));
        assert!(!matches!(protected, CaptureAttempt::Retryable(_)));
    }

    #[test]
    fn descendant_search_is_gated_to_extended_unsupported_attempts() {
        let unsupported: CaptureAttempt<()> =
            CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl);
        let not_ready: CaptureAttempt<()> =
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady);
        let protected: CaptureAttempt<()> =
            CaptureAttempt::Failed(CaptureFailureReason::ProtectedText);

        assert!(!should_search_descendants(false, &unsupported));
        assert!(should_search_descendants(true, &unsupported));
        assert!(!should_search_descendants(true, &not_ready));
        assert!(!should_search_descendants(true, &protected));
    }

    #[test]
    fn exhausted_not_ready_selection_uses_helper_only_on_the_final_pass() {
        let not_ready: CaptureAttempt<()> =
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady);
        assert!(!should_use_selection_helper(true, false, &not_ready));
        assert!(should_use_selection_helper(true, true, &not_ready));
        assert!(!should_use_selection_helper(false, true, &not_ready));
    }

    #[test]
    fn wecom_processes_use_the_controlled_copy_profile() {
        assert!(is_wecom_process_name("WXWork.exe"));
        assert!(is_wecom_process_name("wxworkweb.EXE"));
        assert!(!is_wecom_process_name("notepad.exe"));
    }

    #[test]
    fn controlled_copy_retains_drag_marker_without_main_uia_candidates() {
        let drag = Some(POINT { x: 12, y: 34 });
        assert_eq!(helper_drag_start(drag, 0, true), drag);
        assert_eq!(helper_drag_start(drag, 0, false), None);
        assert_eq!(helper_drag_start(drag, 1, false), drag);
    }

    #[test]
    fn controlled_copy_canonicalizes_transient_wecom_root_to_foreground() {
        let overlay = Some(HWND(0x1200usize as *mut c_void));
        let foreground = Some(HWND(0x3400usize as *mut c_void));
        assert_eq!(
            canonical_source_root_by_profile(overlay, foreground, true, true),
            foreground
        );
        assert_eq!(
            canonical_source_root_by_profile(overlay, foreground, true, false),
            overlay
        );
    }

    #[test]
    fn descendant_limits_prune_rejected_and_over_depth_subtrees() {
        assert!(descendant_budget_available(1, 1));
        assert!(!descendant_budget_available(0, 1));
        assert!(!descendant_budget_available(1, 0));
        assert!(descendant_should_enqueue(ElementAccessDecision::Skip, 1));
        assert!(descendant_should_enqueue(ElementAccessDecision::Allow, 1));
        assert!(!descendant_should_enqueue(ElementAccessDecision::Reject, 1));
        assert!(!descendant_should_enqueue(
            ElementAccessDecision::Allow,
            MAX_UIA_DESCENDANT_DEPTH,
        ));
    }

    #[test]
    fn unavailable_diagnostics_distinguish_policy_skips_from_missing_patterns() {
        let skipped = AttemptTrace {
            candidates_seen: 4,
            candidates_skipped: 4,
            ..AttemptTrace::default()
        }
        .into_diagnostics(CaptureFailureReason::UnsupportedControl, 1);
        assert_eq!(skipped.backend, CaptureBackend::Uia);
        assert_eq!(
            skipped.stage,
            CaptureDiagnosticStage::AllCandidatesPolicySkipped
        );

        let no_pattern = AttemptTrace {
            candidates_seen: 3,
            candidates_allowed: 2,
            candidates_skipped: 1,
            ..AttemptTrace::default()
        }
        .into_diagnostics(CaptureFailureReason::UnsupportedControl, 1);
        assert_eq!(no_pattern.backend, CaptureBackend::Uia);
        assert_eq!(
            no_pattern.stage,
            CaptureDiagnosticStage::AllowedCandidatesWithoutTextPattern
        );

        let descendant_exhausted = AttemptTrace {
            candidates_seen: 8,
            candidates_allowed: 3,
            descendant_search_attempted: true,
            ..AttemptTrace::default()
        }
        .into_diagnostics(CaptureFailureReason::UnsupportedControl, 1);
        assert_eq!(
            descendant_exhausted.stage,
            CaptureDiagnosticStage::DescendantSearchExhausted
        );
    }

    #[test]
    fn unavailable_diagnostics_identify_pattern_and_native_failures() {
        let pattern = AttemptTrace {
            candidates_seen: 2,
            candidates_allowed: 1,
            patterns_found: 1,
            provider_failures: 1,
            ..AttemptTrace::default()
        }
        .into_diagnostics(CaptureFailureReason::ProviderUnavailable, 2);
        assert_eq!(pattern.backend, CaptureBackend::Uia);
        assert_eq!(
            pattern.stage,
            CaptureDiagnosticStage::TextPatternProviderFailed
        );
        assert_eq!(pattern.attempts, 2);

        let native = AttemptTrace {
            native_candidates: 1,
            not_ready_observations: 1,
            ..AttemptTrace::default()
        }
        .into_diagnostics(CaptureFailureReason::SelectionNotReady, 3);
        assert_eq!(native.backend, CaptureBackend::NativeEdit);
        assert_eq!(
            native.stage,
            CaptureDiagnosticStage::NativeSelectionNotReady
        );
        assert_eq!(native.attempts, 3);
    }

    #[test]
    fn controlled_copy_after_accessibility_is_reported_as_mixed_backend() {
        let trace = AttemptTrace {
            controlled_copy_attempted: true,
            ia2_attempted: true,
            candidates_seen: 4,
            ..AttemptTrace::default()
        };
        assert_eq!(
            trace
                .into_diagnostics(CaptureFailureReason::ProviderUnavailable, 1)
                .backend,
            CaptureBackend::Mixed
        );
    }

    #[test]
    fn ia2_results_preserve_text_and_report_content_free_stages() {
        let mut captured_trace = AttemptTrace {
            ia2_attempted: true,
            ..AttemptTrace::default()
        };
        let captured = map_ia2_client_result(
            Ia2ClientResult::Captured {
                text: "  精确原文\n".into(),
                method: Ia2CaptureMethod::Ia2,
            },
            &mut captured_trace,
        );
        assert!(matches!(
            captured,
            CaptureAttempt::Captured(SelectionData { text, .. }) if text == "  精确原文\n"
        ));

        let mut unavailable_trace = AttemptTrace {
            candidates_seen: 4,
            candidates_allowed: 4,
            ia2_attempted: true,
            ..AttemptTrace::default()
        };
        let unavailable = map_ia2_client_result(
            Ia2ClientResult::Failed(Ia2Failure::InterfaceUnavailable),
            &mut unavailable_trace,
        );
        assert!(matches!(
            unavailable,
            CaptureAttempt::Failed(CaptureFailureReason::UnsupportedControl)
        ));
        let diagnostics =
            unavailable_trace.into_diagnostics(CaptureFailureReason::UnsupportedControl, 1);
        assert_eq!(diagnostics.backend, CaptureBackend::Mixed);
        assert_eq!(
            diagnostics.stage,
            CaptureDiagnosticStage::Ia2InterfaceUnavailable
        );
    }

    #[test]
    fn ia2_not_ready_remains_the_only_retryable_helper_result() {
        let mut trace = AttemptTrace {
            ia2_attempted: true,
            ..AttemptTrace::default()
        };
        let attempt = map_ia2_client_result(Ia2ClientResult::SelectionNotReady, &mut trace);
        assert!(matches!(
            attempt,
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady)
        ));
        assert_eq!(
            trace.ia2_stage,
            Some(CaptureDiagnosticStage::Ia2SelectionNotReady)
        );
    }

    #[test]
    fn unavailable_diagnostic_counters_saturate() {
        let mut trace = AttemptTrace {
            patterns_found: u8::MAX,
            native_candidates: u8::MAX,
            provider_failures: u8::MAX,
            not_ready_observations: u8::MAX,
            ..AttemptTrace::default()
        };
        trace.observe_pattern();
        trace.observe_native_candidate();
        trace.observe_attempt::<()>(&CaptureAttempt::Failed(
            CaptureFailureReason::ProviderUnavailable,
        ));
        trace.observe_attempt::<()>(&CaptureAttempt::Retryable(
            CaptureFailureReason::SelectionNotReady,
        ));

        assert_eq!(trace.patterns_found, u8::MAX);
        assert_eq!(trace.native_candidates, u8::MAX);
        assert_eq!(trace.provider_failures, u8::MAX);
        assert_eq!(trace.not_ready_observations, u8::MAX);
    }

    #[test]
    fn retryable_pattern_result_outweighs_a_provider_error() {
        let merged: CaptureAttempt<()> = merge_attempts(
            CaptureAttempt::Failed(CaptureFailureReason::ProviderUnavailable),
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady),
        );
        assert!(matches!(
            merged,
            CaptureAttempt::Retryable(CaptureFailureReason::SelectionNotReady)
        ));
    }

    #[test]
    fn retry_budget_prevents_late_extra_attempts() {
        assert!(retry_fits_budget(
            Duration::from_millis(35),
            Duration::from_millis(55),
            SELECTION_RETRY_BUDGET,
        ));
        assert!(!retry_fits_budget(
            Duration::from_millis(220),
            Duration::from_millis(55),
            SELECTION_RETRY_BUDGET,
        ));
    }

    #[test]
    fn retry_delay_is_cancelled_by_new_pointer_work() {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .send(WorkerMessage::MouseUp {
                point: POINT { x: 1, y: 2 },
                drag_start: Some(POINT { x: -1, y: 2 }),
                extended: true,
            })
            .unwrap();
        let mut deferred = None;

        let outcome = wait_for_retry_delay(
            &receiver,
            u32::MAX,
            CaptureTrigger::Pointer,
            Duration::from_millis(100),
            &mut deferred,
        );
        assert!(matches!(outcome, RetryDelayOutcome::Superseded(_)));
        assert!(deferred.is_none());
    }

    #[test]
    fn retry_delay_honors_shutdown() {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(WorkerMessage::Shutdown).unwrap();
        let mut deferred = None;

        let outcome = wait_for_retry_delay(
            &receiver,
            u32::MAX,
            CaptureTrigger::Pointer,
            Duration::from_millis(100),
            &mut deferred,
        );
        assert!(matches!(outcome, RetryDelayOutcome::Shutdown));
    }

    #[test]
    fn drag_gate_is_direction_independent_and_ignores_click_jitter() {
        let start = POINT { x: 100, y: 100 };
        assert!(!pointer_dragged(start, POINT { x: 102, y: 102 }));
        assert!(pointer_dragged(start, POINT { x: 96, y: 100 }));
        assert!(pointer_dragged(start, POINT { x: 100, y: 104 }));
    }

    #[test]
    fn queued_shortcut_keeps_its_origin_when_replacing_pointer_work() {
        let (sender, receiver) = mpsc::sync_channel(2);
        sender
            .send(WorkerMessage::MouseUp {
                point: POINT { x: 1, y: 2 },
                drag_start: Some(POINT { x: -1, y: 2 }),
                extended: true,
            })
            .unwrap();
        sender.send(WorkerMessage::CaptureNow).unwrap();

        let request = drain_queued_request(&receiver, u32::MAX).unwrap().unwrap();
        assert_eq!(request.trigger, CaptureTrigger::Shortcut);
        assert!(request.extended);
    }

    #[test]
    fn shutdown_queued_after_shortcut_cancels_the_request() {
        let (sender, receiver) = mpsc::sync_channel(2);
        sender.send(WorkerMessage::CaptureNow).unwrap();
        sender.send(WorkerMessage::Shutdown).unwrap();

        assert!(drain_queued_request(&receiver, u32::MAX).is_err());
    }

    #[test]
    fn pointer_request_remains_pointer_when_coalesced() {
        let (sender, receiver) = mpsc::sync_channel(2);
        sender
            .send(WorkerMessage::MouseUp {
                point: POINT { x: 1, y: 2 },
                drag_start: None,
                extended: false,
            })
            .unwrap();
        sender
            .send(WorkerMessage::MouseUp {
                point: POINT { x: 3, y: 4 },
                drag_start: Some(POINT { x: 1, y: 4 }),
                extended: true,
            })
            .unwrap();

        let request = drain_queued_request(&receiver, u32::MAX).unwrap().unwrap();
        assert_eq!(request.trigger, CaptureTrigger::Pointer);
        assert_eq!(request.point, POINT { x: 3, y: 4 });
        assert_eq!(request.drag_start, Some(POINT { x: 1, y: 4 }));
        assert!(request.extended);
    }

    #[test]
    fn pointer_never_supersedes_an_explicit_shortcut_request() {
        assert!(!request_supersedes(
            CaptureTrigger::Shortcut,
            CaptureTrigger::Pointer
        ));
        assert!(request_supersedes(
            CaptureTrigger::Pointer,
            CaptureTrigger::Shortcut
        ));
    }

    #[test]
    fn coalescing_keeps_shortcuts_ahead_of_pointer_work() {
        let shortcut = CaptureRequest {
            point: POINT { x: 1, y: 2 },
            drag_start: None,
            trigger: CaptureTrigger::Shortcut,
            extended: true,
        };
        let pointer = CaptureRequest {
            point: POINT { x: 3, y: 4 },
            drag_start: Some(POINT { x: 1, y: 4 }),
            trigger: CaptureTrigger::Pointer,
            extended: true,
        };

        assert_eq!(coalesce_requests(Some(shortcut), pointer), Some(shortcut));
        assert_eq!(coalesce_requests(Some(pointer), shortcut), Some(shortcut));
    }

    #[test]
    fn rectangle_values_filter_invalid_entries() {
        let values = [
            10.0,
            20.0,
            30.0,
            40.0,
            f64::NAN,
            2.0,
            3.0,
            4.0,
            1.0,
            2.0,
            0.0,
            4.0,
        ];
        assert_eq!(
            rectangles_from_values(&values),
            vec![ScreenRect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0,
            }]
        );
    }

    #[test]
    fn identical_selection_is_suppressed_only_inside_window() {
        let selection = CapturedSelection {
            text: "same".into(),
            method: CaptureMethod::Uia,
            source_app: None,
            source_executable_path: None,
            source_title: None,
            mouse_x: 4,
            mouse_y: 8,
            anchor_x: 4,
            anchor_y: 8,
            selection_rects: Vec::new(),
            work_area: None,
        };
        let previous = SelectionSignature::new(&selection);
        let emitted_at = previous.emitted_at;
        assert!(is_duplicate(
            &Some(previous),
            &selection,
            emitted_at + Duration::from_millis(100)
        ));
    }

    #[test]
    fn bounded_join_collects_a_finished_thread() {
        let thread = thread::spawn(|| {});
        assert!(
            join_thread_until(
                thread,
                Instant::now() + Duration::from_secs(1),
                "test worker"
            )
            .is_ok()
        );
    }

    #[test]
    fn bounded_join_returns_when_thread_misses_deadline() {
        let thread = thread::spawn(|| thread::sleep(Duration::from_millis(50)));
        let started = Instant::now();
        let error = join_thread_until(thread, started + Duration::from_millis(1), "test worker")
            .unwrap_err();

        assert!(error.contains("shutdown deadline"));
        assert!(started.elapsed() < Duration::from_millis(40));
    }

    #[test]
    fn service_starts_and_shutdown_is_idempotent() {
        let (sender, receiver) = mpsc::channel();
        let mut service = PlatformService::start(Arc::new(move |event| {
            let _ = sender.send(event);
        }))
        .expect("capture service should start on an interactive Windows desktop");

        service.shutdown().unwrap();
        service.shutdown().unwrap();
        assert!(matches!(
            receiver.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

    struct TestWindow(HWND);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}
