use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use shiyong_capture_abi::{
    CaptureBackend, CaptureDiagnosticStage, CaptureError, CaptureFailureReason, CaptureMethod,
    CaptureTrigger, CaptureUnavailableDiagnostics,
};

const LOG_FILE_BYTES: u64 = 1024 * 1024;
const LOG_BACKUP_COUNT: usize = 3;
const LOG_QUEUE_CAPACITY: usize = 256;
const POINTER_FAILURE_DEDUP_WINDOW: Duration = Duration::from_secs(30);
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SHUTDOWN_ACK_TIMEOUT: Duration = Duration::from_millis(750);
const ERROR_DETAIL_CHAR_LIMIT: usize = 240;

#[derive(Clone, Default)]
pub(crate) struct DiagnosticLogger {
    inner: Option<Arc<LoggerInner>>,
}

struct LoggerInner {
    sender: SyncSender<QueuedEvent>,
    stopping: Arc<AtomicBool>,
    dropped: AtomicU64,
    shutdown_ack: Mutex<Option<Receiver<()>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl DiagnosticLogger {
    pub(crate) fn start(path: PathBuf) -> io::Result<Self> {
        let writer = RollingWriter::open(path, LOG_FILE_BYTES, LOG_BACKUP_COUNT)?;
        let (sender, receiver) = mpsc::sync_channel(LOG_QUEUE_CAPACITY);
        let (ack_sender, ack_receiver) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);
        let worker = thread::Builder::new()
            .name("shiyong-diagnostics".to_owned())
            .spawn(move || {
                run_worker(writer, receiver, worker_stopping);
                let _ = ack_sender.send(());
            })?;

        Ok(Self {
            inner: Some(Arc::new(LoggerInner {
                sender,
                stopping,
                dropped: AtomicU64::new(0),
                shutdown_ack: Mutex::new(Some(ack_receiver)),
                worker: Mutex::new(Some(worker)),
            })),
        })
    }

    pub(crate) fn disabled() -> Self {
        Self::default()
    }

    /// Enqueues a content-free event without blocking the calling thread.
    pub(crate) fn log(&self, event: DiagnosticEvent) {
        let Some(inner) = &self.inner else {
            return;
        };
        if inner.stopping.load(Ordering::Acquire) {
            return;
        }

        let dropped = inner.dropped.swap(0, Ordering::AcqRel);
        if dropped > 0
            && inner
                .sender
                .try_send(QueuedEvent::new(DiagnosticEvent::events_dropped(dropped)))
                .is_err()
        {
            inner.dropped.fetch_add(dropped, Ordering::Relaxed);
        }

        match inner.sender.try_send(QueuedEvent::new(event)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                inner.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Requests a final bounded flush. A stalled filesystem never blocks exit indefinitely.
    pub(crate) fn shutdown(&self) {
        let Some(inner) = &self.inner else {
            return;
        };
        if inner.stopping.swap(true, Ordering::AcqRel) {
            return;
        }

        let acknowledged = inner
            .shutdown_ack
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take())
            .is_some_and(|receiver| receiver.recv_timeout(SHUTDOWN_ACK_TIMEOUT).is_ok());

        if let Some(worker) = inner
            .worker
            .lock()
            .ok()
            .and_then(|mut worker| worker.take())
        {
            if acknowledged {
                let _ = worker.join();
            } else {
                drop(worker);
            }
        }
    }
}

pub(crate) struct DiagnosticEvent {
    kind: EventKind,
}

enum EventKind {
    CaptureServiceStartSucceeded,
    CaptureServiceStartFailed(CaptureErrorDetail),
    CaptureServiceShutdownSucceeded,
    CaptureServiceShutdownFailed(CaptureErrorDetail),
    CaptureServiceStateUnavailable,
    PointerActivityObserved,
    CaptureSelection {
        trigger: DiagnosticTrigger,
        method: DiagnosticCaptureMethod,
    },
    CaptureUnavailable {
        trigger: DiagnosticTrigger,
        reason: DiagnosticReason,
        diagnostics: DiagnosticCaptureDetails,
    },
    CaptureCleared {
        trigger: DiagnosticTrigger,
    },
    MainThreadDispatchFailed,
    ShortcutPluginFailed,
    SearchShortcutRegistration {
        status: DiagnosticStatus,
    },
    CaptureShortcutRegistration {
        status: DiagnosticStatus,
    },
    CaptureRequest {
        status: DiagnosticStatus,
    },
    DiagnosticEventsDropped {
        count: u64,
    },
    PointerFailuresSuppressed {
        key: PointerFailureKey,
        count: u64,
    },
    AiEnrichment {
        status: DiagnosticStatus,
        stage: Option<AiDiagnosticStage>,
        error_code: Option<String>,
        detail_code: Option<String>,
        http_status: Option<u16>,
        provider_code: Option<String>,
        provider_type: Option<String>,
        count: Option<u64>,
    },
}

impl DiagnosticEvent {
    pub(crate) fn capture_service_start_succeeded() -> Self {
        Self {
            kind: EventKind::CaptureServiceStartSucceeded,
        }
    }

    pub(crate) fn capture_service_start_failed(error: &CaptureError) -> Self {
        Self {
            kind: EventKind::CaptureServiceStartFailed(CaptureErrorDetail::from_error(error)),
        }
    }

    pub(crate) fn capture_service_shutdown_succeeded() -> Self {
        Self {
            kind: EventKind::CaptureServiceShutdownSucceeded,
        }
    }

    pub(crate) fn capture_service_shutdown_failed(error: &CaptureError) -> Self {
        Self {
            kind: EventKind::CaptureServiceShutdownFailed(CaptureErrorDetail::from_error(error)),
        }
    }

    pub(crate) fn capture_service_state_unavailable() -> Self {
        Self {
            kind: EventKind::CaptureServiceStateUnavailable,
        }
    }

    pub(crate) fn pointer_activity_observed() -> Self {
        Self {
            kind: EventKind::PointerActivityObserved,
        }
    }

    pub(crate) fn capture_selection(trigger: CaptureTrigger, method: CaptureMethod) -> Self {
        Self {
            kind: EventKind::CaptureSelection {
                trigger: trigger.into(),
                method: method.into(),
            },
        }
    }

    pub(crate) fn capture_unavailable(
        trigger: CaptureTrigger,
        reason: CaptureFailureReason,
        diagnostics: CaptureUnavailableDiagnostics,
    ) -> Self {
        Self {
            kind: EventKind::CaptureUnavailable {
                trigger: trigger.into(),
                reason: reason.into(),
                diagnostics: diagnostics.into(),
            },
        }
    }

    pub(crate) fn capture_cleared(trigger: CaptureTrigger) -> Self {
        Self {
            kind: EventKind::CaptureCleared {
                trigger: trigger.into(),
            },
        }
    }

    pub(crate) fn main_thread_dispatch_failed() -> Self {
        Self {
            kind: EventKind::MainThreadDispatchFailed,
        }
    }

    pub(crate) fn shortcut_plugin_failed() -> Self {
        Self {
            kind: EventKind::ShortcutPluginFailed,
        }
    }

    pub(crate) fn search_shortcut_registration_succeeded() -> Self {
        Self::search_shortcut_registration(DiagnosticStatus::Succeeded)
    }

    pub(crate) fn search_shortcut_registration_failed() -> Self {
        Self::search_shortcut_registration(DiagnosticStatus::Failed)
    }

    fn search_shortcut_registration(status: DiagnosticStatus) -> Self {
        Self {
            kind: EventKind::SearchShortcutRegistration { status },
        }
    }

    pub(crate) fn capture_shortcut_registration_succeeded() -> Self {
        Self::capture_shortcut_registration(DiagnosticStatus::Succeeded)
    }

    pub(crate) fn capture_shortcut_registration_failed() -> Self {
        Self::capture_shortcut_registration(DiagnosticStatus::Failed)
    }

    fn capture_shortcut_registration(status: DiagnosticStatus) -> Self {
        Self {
            kind: EventKind::CaptureShortcutRegistration { status },
        }
    }

    pub(crate) fn capture_request_accepted() -> Self {
        Self::capture_request(DiagnosticStatus::Accepted)
    }

    pub(crate) fn capture_request_rejected() -> Self {
        Self::capture_request(DiagnosticStatus::Rejected)
    }

    fn capture_request(status: DiagnosticStatus) -> Self {
        Self {
            kind: EventKind::CaptureRequest { status },
        }
    }

    fn events_dropped(count: u64) -> Self {
        Self {
            kind: EventKind::DiagnosticEventsDropped { count },
        }
    }

    fn pointer_failures_suppressed(key: PointerFailureKey, count: u64) -> Self {
        Self {
            kind: EventKind::PointerFailuresSuppressed { key, count },
        }
    }

    pub(crate) fn ai_enrichment_queued() -> Self {
        Self::ai_enrichment(DiagnosticStatus::Queued)
    }

    pub(crate) fn ai_enrichment_processing() -> Self {
        Self::ai_enrichment(DiagnosticStatus::Processing)
    }

    pub(crate) fn ai_enrichment_succeeded() -> Self {
        Self::ai_enrichment(DiagnosticStatus::Succeeded)
    }

    pub(crate) fn ai_enrichment_skipped_disabled() -> Self {
        Self {
            kind: EventKind::AiEnrichment {
                status: DiagnosticStatus::Rejected,
                stage: Some(AiDiagnosticStage::Configuration),
                error_code: Some("ai_disabled".to_owned()),
                detail_code: None,
                http_status: None,
                provider_code: None,
                provider_type: None,
                count: None,
            },
        }
    }

    fn ai_enrichment(status: DiagnosticStatus) -> Self {
        Self {
            kind: EventKind::AiEnrichment {
                status,
                stage: None,
                error_code: None,
                detail_code: None,
                http_status: None,
                provider_code: None,
                provider_type: None,
                count: None,
            },
        }
    }

    pub(crate) fn ai_enrichment_failed(
        stage: AiDiagnosticStage,
        error_code: &str,
        detail_code: Option<&str>,
        http_status: Option<u16>,
        provider_code: Option<&str>,
        provider_type: Option<&str>,
    ) -> Self {
        Self {
            kind: EventKind::AiEnrichment {
                status: DiagnosticStatus::Failed,
                stage: Some(stage),
                error_code: sanitize_ai_classifier(error_code),
                detail_code: detail_code.and_then(sanitize_ai_classifier),
                http_status,
                provider_code: provider_code.and_then(sanitize_ai_classifier),
                provider_type: provider_type.and_then(sanitize_ai_classifier),
                count: None,
            },
        }
    }

    pub(crate) fn ai_jobs_recovered(count: usize) -> Self {
        Self {
            kind: EventKind::AiEnrichment {
                status: DiagnosticStatus::Recovered,
                stage: Some(AiDiagnosticStage::Runtime),
                error_code: Some("interrupted".to_owned()),
                detail_code: None,
                http_status: None,
                provider_code: None,
                provider_type: None,
                count: Some(count.min(u64::MAX as usize) as u64),
            },
        }
    }

    fn fields(&self) -> EventFields<'_> {
        match &self.kind {
            EventKind::CaptureServiceStartSucceeded => {
                EventFields::new(EventCode::CaptureServiceStart, DiagnosticStatus::Succeeded)
            }
            EventKind::CaptureServiceStartFailed(detail) => {
                EventFields::new(EventCode::CaptureServiceStart, DiagnosticStatus::Failed)
                    .with_detail(detail)
            }
            EventKind::CaptureServiceShutdownSucceeded => EventFields::new(
                EventCode::CaptureServiceShutdown,
                DiagnosticStatus::Succeeded,
            ),
            EventKind::CaptureServiceShutdownFailed(detail) => {
                EventFields::new(EventCode::CaptureServiceShutdown, DiagnosticStatus::Failed)
                    .with_detail(detail)
            }
            EventKind::CaptureServiceStateUnavailable => {
                EventFields::new(EventCode::CaptureServiceState, DiagnosticStatus::Failed)
            }
            EventKind::PointerActivityObserved => {
                EventFields::new(EventCode::PointerActivity, DiagnosticStatus::Observed)
                    .with_trigger(DiagnosticTrigger::Pointer)
            }
            EventKind::CaptureSelection { trigger, method } => {
                EventFields::new(EventCode::CaptureSelection, DiagnosticStatus::Succeeded)
                    .with_trigger(*trigger)
                    .with_method(*method)
            }
            EventKind::CaptureUnavailable {
                trigger,
                reason,
                diagnostics,
            } => EventFields::new(EventCode::CaptureUnavailable, DiagnosticStatus::Unavailable)
                .with_trigger(*trigger)
                .with_reason(*reason)
                .with_capture(*diagnostics),
            EventKind::CaptureCleared { trigger } => {
                EventFields::new(EventCode::CaptureCleared, DiagnosticStatus::Empty)
                    .with_trigger(*trigger)
            }
            EventKind::MainThreadDispatchFailed => {
                EventFields::new(EventCode::MainThreadDispatch, DiagnosticStatus::Failed)
            }
            EventKind::ShortcutPluginFailed => {
                EventFields::new(EventCode::ShortcutPlugin, DiagnosticStatus::Failed)
            }
            EventKind::SearchShortcutRegistration { status } => {
                EventFields::new(EventCode::SearchShortcutRegistration, *status)
            }
            EventKind::CaptureShortcutRegistration { status } => {
                EventFields::new(EventCode::CaptureShortcutRegistration, *status)
            }
            EventKind::CaptureRequest { status } => {
                EventFields::new(EventCode::CaptureRequest, *status)
                    .with_trigger(DiagnosticTrigger::Shortcut)
            }
            EventKind::DiagnosticEventsDropped { count } => EventFields::new(
                EventCode::DiagnosticEventsDropped,
                DiagnosticStatus::Dropped,
            )
            .with_count(*count),
            EventKind::PointerFailuresSuppressed { key, count } => EventFields::new(
                EventCode::PointerFailuresSuppressed,
                DiagnosticStatus::Suppressed,
            )
            .with_trigger(DiagnosticTrigger::Pointer)
            .with_reason(key.reason)
            .with_capture(DiagnosticCaptureDetails::summary(key.backend, key.stage))
            .with_count(*count),
            EventKind::AiEnrichment {
                status,
                stage,
                error_code,
                detail_code,
                http_status,
                provider_code,
                provider_type,
                count,
            } => EventFields::new(EventCode::AiEnrichment, *status)
                .with_ai(
                    *stage,
                    error_code.as_deref(),
                    detail_code.as_deref(),
                    *http_status,
                    provider_code.as_deref(),
                    provider_type.as_deref(),
                )
                .with_optional_count(*count),
        }
    }

    fn pointer_failure_key(&self) -> Option<PointerFailureKey> {
        match &self.kind {
            EventKind::CaptureUnavailable {
                trigger: DiagnosticTrigger::Pointer,
                reason,
                diagnostics,
            } => Some(PointerFailureKey {
                reason: *reason,
                backend: diagnostics.backend,
                stage: diagnostics.stage,
            }),
            _ => None,
        }
    }

    fn is_pointer_cleared(&self) -> bool {
        matches!(
            &self.kind,
            EventKind::CaptureCleared {
                trigger: DiagnosticTrigger::Pointer
            }
        )
    }
}

struct CaptureErrorDetail(String);

impl CaptureErrorDetail {
    fn from_error(error: &CaptureError) -> Self {
        Self(sanitize_error_detail(&error.to_string()))
    }
}

fn sanitize_error_detail(value: &str) -> String {
    let mut sanitized = String::with_capacity(value.len().min(ERROR_DETAIL_CHAR_LIMIT));
    let mut char_count = 0;
    let mut truncated = false;

    for character in value.chars() {
        let character = if character.is_control() || character.is_whitespace() {
            ' '
        } else {
            character
        };
        if character == ' ' && (sanitized.is_empty() || sanitized.ends_with(' ')) {
            continue;
        }
        if char_count == ERROR_DETAIL_CHAR_LIMIT {
            truncated = true;
            break;
        }
        sanitized.push(character);
        char_count += 1;
    }

    let trimmed_len = sanitized.trim_end().len();
    sanitized.truncate(trimmed_len);
    if truncated {
        while sanitized.chars().count() > ERROR_DETAIL_CHAR_LIMIT.saturating_sub(3) {
            sanitized.pop();
        }
        sanitized.push_str("...");
    }
    sanitized
}

fn sanitize_ai_classifier(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':' | b'+')
        }))
    .then(|| value.to_owned())
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AiDiagnosticStage {
    Configuration,
    Credentials,
    Embedding,
    Retrieval,
    Planning,
    Persistence,
    Runtime,
}

impl AiDiagnosticStage {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Configuration => "configuration",
            Self::Credentials => "credentials",
            Self::Embedding => "embedding",
            Self::Retrieval => "retrieval",
            Self::Planning => "planning",
            Self::Persistence => "persistence",
            Self::Runtime => "runtime",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticTrigger {
    Pointer,
    Shortcut,
}

impl From<CaptureTrigger> for DiagnosticTrigger {
    fn from(value: CaptureTrigger) -> Self {
        match value {
            CaptureTrigger::Pointer => Self::Pointer,
            CaptureTrigger::Shortcut => Self::Shortcut,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticCaptureMethod {
    Uia,
    NativeEdit,
    Ia2,
    Ocr,
    ControlledCopy,
}

impl From<CaptureMethod> for DiagnosticCaptureMethod {
    fn from(value: CaptureMethod) -> Self {
        match value {
            CaptureMethod::Uia => Self::Uia,
            CaptureMethod::NativeEdit => Self::NativeEdit,
            CaptureMethod::Ia2 => Self::Ia2,
            CaptureMethod::Ocr => Self::Ocr,
            CaptureMethod::ControlledCopy => Self::ControlledCopy,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticReason {
    ProtectedText,
    UnsupportedControl,
    SelectionNotReady,
    SelectionTooLarge,
    TargetUnavailable,
    ProviderUnavailable,
}

impl From<CaptureFailureReason> for DiagnosticReason {
    fn from(value: CaptureFailureReason) -> Self {
        match value {
            CaptureFailureReason::ProtectedText => Self::ProtectedText,
            CaptureFailureReason::UnsupportedControl => Self::UnsupportedControl,
            CaptureFailureReason::SelectionNotReady => Self::SelectionNotReady,
            CaptureFailureReason::SelectionTooLarge => Self::SelectionTooLarge,
            CaptureFailureReason::TargetUnavailable => Self::TargetUnavailable,
            CaptureFailureReason::ProviderUnavailable => Self::ProviderUnavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticBackend {
    Targeting,
    Uia,
    NativeEdit,
    Ia2,
    ControlledCopy,
    Mixed,
}

impl From<CaptureBackend> for DiagnosticBackend {
    fn from(value: CaptureBackend) -> Self {
        match value {
            CaptureBackend::Targeting => Self::Targeting,
            CaptureBackend::Uia => Self::Uia,
            CaptureBackend::NativeEdit => Self::NativeEdit,
            CaptureBackend::Ia2 => Self::Ia2,
            CaptureBackend::ControlledCopy => Self::ControlledCopy,
            CaptureBackend::Mixed => Self::Mixed,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticStage {
    TargetUnavailable,
    AllCandidatesPolicySkipped,
    AllowedCandidatesWithoutTextPattern,
    TextPatternProviderFailed,
    TextPatternSelectionNotReady,
    NativeProviderFailed,
    NativeSelectionNotReady,
    DescendantSearchExhausted,
    Ia2HelperUnavailable,
    Ia2TimedOut,
    Ia2InterfaceUnavailable,
    Ia2CrossNodeUnsupported,
    Ia2SelectionNotReady,
    Ia2ProviderFailed,
    Ia2ProtocolError,
    Ia2SecurityStateUnavailable,
    Ia2TargetChanged,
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
    ProtectedText,
    SelectionTooLarge,
    Other,
}

impl From<CaptureDiagnosticStage> for DiagnosticStage {
    fn from(value: CaptureDiagnosticStage) -> Self {
        match value {
            CaptureDiagnosticStage::TargetUnavailable => Self::TargetUnavailable,
            CaptureDiagnosticStage::AllCandidatesPolicySkipped => Self::AllCandidatesPolicySkipped,
            CaptureDiagnosticStage::AllowedCandidatesWithoutTextPattern => {
                Self::AllowedCandidatesWithoutTextPattern
            }
            CaptureDiagnosticStage::TextPatternProviderFailed => Self::TextPatternProviderFailed,
            CaptureDiagnosticStage::TextPatternSelectionNotReady => {
                Self::TextPatternSelectionNotReady
            }
            CaptureDiagnosticStage::NativeProviderFailed => Self::NativeProviderFailed,
            CaptureDiagnosticStage::NativeSelectionNotReady => Self::NativeSelectionNotReady,
            CaptureDiagnosticStage::DescendantSearchExhausted => Self::DescendantSearchExhausted,
            CaptureDiagnosticStage::Ia2HelperUnavailable => Self::Ia2HelperUnavailable,
            CaptureDiagnosticStage::Ia2TimedOut => Self::Ia2TimedOut,
            CaptureDiagnosticStage::Ia2InterfaceUnavailable => Self::Ia2InterfaceUnavailable,
            CaptureDiagnosticStage::Ia2CrossNodeUnsupported => Self::Ia2CrossNodeUnsupported,
            CaptureDiagnosticStage::Ia2SelectionNotReady => Self::Ia2SelectionNotReady,
            CaptureDiagnosticStage::Ia2ProviderFailed => Self::Ia2ProviderFailed,
            CaptureDiagnosticStage::Ia2ProtocolError => Self::Ia2ProtocolError,
            CaptureDiagnosticStage::Ia2SecurityStateUnavailable => {
                Self::Ia2SecurityStateUnavailable
            }
            CaptureDiagnosticStage::Ia2TargetChanged => Self::Ia2TargetChanged,
            CaptureDiagnosticStage::OcrUnavailable => Self::OcrUnavailable,
            CaptureDiagnosticStage::OcrInvalidRegion => Self::OcrInvalidRegion,
            CaptureDiagnosticStage::OcrCaptureFailed => Self::OcrCaptureFailed,
            CaptureDiagnosticStage::OcrRecognitionFailed => Self::OcrRecognitionFailed,
            CaptureDiagnosticStage::OcrNoText => Self::OcrNoText,
            CaptureDiagnosticStage::CopyBusy => Self::CopyBusy,
            CaptureDiagnosticStage::CopySnapshotUnsupported => Self::CopySnapshotUnsupported,
            CaptureDiagnosticStage::CopyInputFailed => Self::CopyInputFailed,
            CaptureDiagnosticStage::CopyTimedOut => Self::CopyTimedOut,
            CaptureDiagnosticStage::CopyNoText => Self::CopyNoText,
            CaptureDiagnosticStage::CopyRestoreBusy => Self::CopyRestoreBusy,
            CaptureDiagnosticStage::CopyRestoreSuperseded => Self::CopyRestoreSuperseded,
            CaptureDiagnosticStage::CopyRestoreWriteFailed => Self::CopyRestoreWriteFailed,
            CaptureDiagnosticStage::CopySecurityUnavailable => Self::CopySecurityUnavailable,
            CaptureDiagnosticStage::ProtectedText => Self::ProtectedText,
            CaptureDiagnosticStage::SelectionTooLarge => Self::SelectionTooLarge,
            CaptureDiagnosticStage::Other => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
struct DiagnosticCaptureDetails {
    backend: DiagnosticBackend,
    stage: DiagnosticStage,
    attempts: u8,
    candidates_seen: u8,
    candidates_allowed: u8,
    candidates_skipped: u8,
    patterns_found: u8,
    native_candidates: u8,
    provider_failures: u8,
    not_ready_observations: u8,
}

impl DiagnosticCaptureDetails {
    fn summary(backend: DiagnosticBackend, stage: DiagnosticStage) -> Self {
        Self {
            backend,
            stage,
            attempts: 0,
            candidates_seen: 0,
            candidates_allowed: 0,
            candidates_skipped: 0,
            patterns_found: 0,
            native_candidates: 0,
            provider_failures: 0,
            not_ready_observations: 0,
        }
    }
}

impl From<CaptureUnavailableDiagnostics> for DiagnosticCaptureDetails {
    fn from(value: CaptureUnavailableDiagnostics) -> Self {
        Self {
            backend: value.backend.into(),
            stage: value.stage.into(),
            attempts: value.attempts,
            candidates_seen: value.candidates_seen,
            candidates_allowed: value.candidates_allowed,
            candidates_skipped: value.candidates_skipped,
            patterns_found: value.patterns_found,
            native_candidates: value.native_candidates,
            provider_failures: value.provider_failures,
            not_ready_observations: value.not_ready_observations,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PointerFailureKey {
    reason: DiagnosticReason,
    backend: DiagnosticBackend,
    stage: DiagnosticStage,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticStatus {
    Succeeded,
    Failed,
    Queued,
    Processing,
    Recovered,
    Observed,
    Unavailable,
    Empty,
    Accepted,
    Rejected,
    Dropped,
    Suppressed,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum EventCode {
    CaptureServiceStart,
    CaptureServiceShutdown,
    CaptureServiceState,
    PointerActivity,
    CaptureSelection,
    CaptureUnavailable,
    CaptureCleared,
    MainThreadDispatch,
    ShortcutPlugin,
    SearchShortcutRegistration,
    CaptureShortcutRegistration,
    CaptureRequest,
    DiagnosticEventsDropped,
    PointerFailuresSuppressed,
    AiEnrichment,
}

struct EventFields<'a> {
    code: EventCode,
    trigger: Option<DiagnosticTrigger>,
    method: Option<DiagnosticCaptureMethod>,
    reason: Option<DiagnosticReason>,
    status: DiagnosticStatus,
    capture: Option<DiagnosticCaptureDetails>,
    detail: Option<&'a str>,
    count: Option<u64>,
    ai_stage: Option<AiDiagnosticStage>,
    error_code: Option<&'a str>,
    detail_code: Option<&'a str>,
    http_status: Option<u16>,
    provider_code: Option<&'a str>,
    provider_type: Option<&'a str>,
}

impl<'a> EventFields<'a> {
    fn new(code: EventCode, status: DiagnosticStatus) -> Self {
        Self {
            code,
            trigger: None,
            method: None,
            reason: None,
            status,
            capture: None,
            detail: None,
            count: None,
            ai_stage: None,
            error_code: None,
            detail_code: None,
            http_status: None,
            provider_code: None,
            provider_type: None,
        }
    }

    fn with_trigger(mut self, trigger: DiagnosticTrigger) -> Self {
        self.trigger = Some(trigger);
        self
    }

    fn with_method(mut self, method: DiagnosticCaptureMethod) -> Self {
        self.method = Some(method);
        self
    }

    fn with_reason(mut self, reason: DiagnosticReason) -> Self {
        self.reason = Some(reason);
        self
    }

    fn with_detail(mut self, detail: &'a CaptureErrorDetail) -> Self {
        self.detail = Some(&detail.0);
        self
    }

    fn with_count(mut self, count: u64) -> Self {
        self.count = Some(count);
        self
    }

    fn with_optional_count(mut self, count: Option<u64>) -> Self {
        self.count = count;
        self
    }

    fn with_ai(
        mut self,
        ai_stage: Option<AiDiagnosticStage>,
        error_code: Option<&'a str>,
        detail_code: Option<&'a str>,
        http_status: Option<u16>,
        provider_code: Option<&'a str>,
        provider_type: Option<&'a str>,
    ) -> Self {
        self.ai_stage = ai_stage;
        self.error_code = error_code;
        self.detail_code = detail_code;
        self.http_status = http_status;
        self.provider_code = provider_code;
        self.provider_type = provider_type;
        self
    }

    fn with_capture(mut self, capture: DiagnosticCaptureDetails) -> Self {
        self.capture = Some(capture);
        self
    }
}

struct QueuedEvent {
    time: DateTime<Utc>,
    event: DiagnosticEvent,
}

impl QueuedEvent {
    fn new(event: DiagnosticEvent) -> Self {
        Self {
            time: Utc::now(),
            event,
        }
    }

    fn to_json_line(&self) -> io::Result<Vec<u8>> {
        let fields = self.event.fields();
        let record = DiagnosticRecord {
            time: self.time.to_rfc3339_opts(SecondsFormat::Millis, true),
            code: fields.code,
            trigger: fields.trigger,
            method: fields.method,
            reason: fields.reason,
            status: fields.status,
            capture: fields.capture,
            detail: fields.detail,
            count: fields.count,
            ai_stage: fields.ai_stage,
            error_code: fields.error_code,
            detail_code: fields.detail_code,
            http_status: fields.http_status,
            provider_code: fields.provider_code,
            provider_type: fields.provider_type,
        };
        let mut line = serde_json::to_vec(&record)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        line.push(b'\n');
        Ok(line)
    }
}

#[derive(Serialize)]
struct DiagnosticRecord<'a> {
    time: String,
    code: EventCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    trigger: Option<DiagnosticTrigger>,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<DiagnosticCaptureMethod>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<DiagnosticReason>,
    status: DiagnosticStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture: Option<DiagnosticCaptureDetails>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_stage: Option<AiDiagnosticStage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_type: Option<&'a str>,
}

struct PointerFailureWindow {
    last_written: Instant,
    suppressed: u64,
}

fn run_worker(
    mut writer: RollingWriter,
    receiver: Receiver<QueuedEvent>,
    stopping: Arc<AtomicBool>,
) {
    let mut pointer_failures = HashMap::<PointerFailureKey, PointerFailureWindow>::new();

    loop {
        if stopping.load(Ordering::Acquire) {
            while let Ok(event) = receiver.try_recv() {
                write_event(&mut writer, event, &mut pointer_failures);
            }
            flush_pointer_failures(&mut writer, &mut pointer_failures);
            break;
        }

        match receiver.recv_timeout(WORKER_POLL_INTERVAL) {
            Ok(event) => write_event(&mut writer, event, &mut pointer_failures),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = writer.flush();
}

fn write_event(
    writer: &mut RollingWriter,
    event: QueuedEvent,
    pointer_failures: &mut HashMap<PointerFailureKey, PointerFailureWindow>,
) {
    if event.event.is_pointer_cleared() {
        return;
    }
    if let Some(key) = event.event.pointer_failure_key() {
        let now = Instant::now();
        if let Some(window) = pointer_failures.get_mut(&key) {
            if now.duration_since(window.last_written) < POINTER_FAILURE_DEDUP_WINDOW {
                window.suppressed = window.suppressed.saturating_add(1);
                return;
            }
            write_suppressed_summary(writer, key, window.suppressed);
            window.last_written = now;
            window.suppressed = 0;
        } else {
            pointer_failures.insert(
                key,
                PointerFailureWindow {
                    last_written: now,
                    suppressed: 0,
                },
            );
        }
    }

    if let Ok(line) = event.to_json_line() {
        let _ = writer.write_line(&line);
    }
}

fn flush_pointer_failures(
    writer: &mut RollingWriter,
    pointer_failures: &mut HashMap<PointerFailureKey, PointerFailureWindow>,
) {
    for (key, window) in pointer_failures.drain() {
        write_suppressed_summary(writer, key, window.suppressed);
    }
}

fn write_suppressed_summary(writer: &mut RollingWriter, key: PointerFailureKey, suppressed: u64) {
    if suppressed == 0 {
        return;
    }
    let event = QueuedEvent::new(DiagnosticEvent::pointer_failures_suppressed(
        key, suppressed,
    ));
    if let Ok(line) = event.to_json_line() {
        let _ = writer.write_line(&line);
    }
}

struct RollingWriter {
    path: PathBuf,
    max_bytes: u64,
    backup_count: usize,
    file: Option<File>,
    current_bytes: u64,
}

impl RollingWriter {
    fn open(path: PathBuf, max_bytes: u64, backup_count: usize) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut writer = Self {
            path,
            max_bytes,
            backup_count,
            file: None,
            current_bytes: 0,
        };
        writer.reopen()?;
        Ok(writer)
    }

    fn write_line(&mut self, line: &[u8]) -> io::Result<()> {
        if self.current_bytes > 0
            && self.current_bytes.saturating_add(line.len() as u64) > self.max_bytes
        {
            let _ = self.rotate();
        }

        let Some(file) = self.file.as_mut() else {
            return Err(io::Error::other("diagnostic log file is unavailable"));
        };
        file.write_all(line)?;
        file.flush()?;
        self.current_bytes = self.current_bytes.saturating_add(line.len() as u64);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.file.as_mut() {
            Some(file) => file.flush(),
            None => Ok(()),
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        let mut first_error = None;
        if let Some(mut file) = self.file.take()
            && let Err(error) = file.flush()
        {
            first_error = Some(error);
        }

        if let Err(error) = self.rotate_files()
            && first_error.is_none()
        {
            first_error = Some(error);
        }
        if let Err(error) = self.reopen()
            && first_error.is_none()
        {
            first_error = Some(error);
        }

        first_error.map_or(Ok(()), Err)
    }

    fn rotate_files(&self) -> io::Result<()> {
        if self.backup_count == 0 {
            remove_if_exists(&self.path)?;
            return Ok(());
        }

        remove_if_exists(&self.backup_path(self.backup_count))?;
        for index in (1..self.backup_count).rev() {
            let source = self.backup_path(index);
            if source.exists() {
                fs::rename(source, self.backup_path(index + 1))?;
            }
        }
        if self.path.exists() {
            fs::rename(&self.path, self.backup_path(1))?;
        }
        Ok(())
    }

    fn reopen(&mut self) -> io::Result<()> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.current_bytes = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }

    fn backup_path(&self, index: usize) -> PathBuf {
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("shiyong.log");
        self.path.with_file_name(format!("{file_name}.{index}"))
    }
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        process,
        time::{SystemTime, UNIX_EPOCH},
    };

    use chrono::TimeZone;
    use serde_json::Value;

    use super::*;

    #[test]
    fn error_detail_is_single_line_control_free_and_bounded() {
        let source = format!("first\r\nsecond\0{}", "x".repeat(400));
        let detail = CaptureErrorDetail::from_error(&CaptureError::Startup(source));

        assert!(!detail.0.chars().any(char::is_control));
        assert!(!detail.0.contains("  "));
        assert!(detail.0.chars().count() <= ERROR_DETAIL_CHAR_LIMIT);
        assert!(detail.0.ends_with("..."));
    }

    #[test]
    fn json_record_contains_only_the_explicit_whitelist() {
        let event = QueuedEvent {
            time: Utc.timestamp_opt(1_721_728_000, 0).unwrap(),
            event: DiagnosticEvent::capture_unavailable(
                CaptureTrigger::Pointer,
                CaptureFailureReason::UnsupportedControl,
                CaptureUnavailableDiagnostics {
                    backend: CaptureBackend::Uia,
                    stage: CaptureDiagnosticStage::AllCandidatesPolicySkipped,
                    attempts: 1,
                    candidates_seen: 4,
                    candidates_allowed: 0,
                    candidates_skipped: 4,
                    patterns_found: 0,
                    native_candidates: 0,
                    provider_failures: 0,
                    not_ready_observations: 0,
                },
            ),
        };
        let line = event.to_json_line().unwrap();
        assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);

        let value: Value = serde_json::from_slice(&line).unwrap();
        let keys = value
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        assert_eq!(
            keys,
            BTreeSet::from([
                "code".to_owned(),
                "capture".to_owned(),
                "reason".to_owned(),
                "status".to_owned(),
                "time".to_owned(),
                "trigger".to_owned(),
            ])
        );
        let capture_keys = value["capture"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        assert_eq!(
            capture_keys,
            BTreeSet::from([
                "attempts".to_owned(),
                "backend".to_owned(),
                "candidates_allowed".to_owned(),
                "candidates_seen".to_owned(),
                "candidates_skipped".to_owned(),
                "native_candidates".to_owned(),
                "not_ready_observations".to_owned(),
                "patterns_found".to_owned(),
                "provider_failures".to_owned(),
                "stage".to_owned(),
            ])
        );
        let text = String::from_utf8(line).unwrap();
        for forbidden in [
            "application",
            "class",
            "selection",
            "source_app",
            "source_title",
            "text",
            "title",
            "clipboard",
            "coordinate",
            "note",
            "credential",
            "length",
            "name",
            "offset",
            "path",
            "process",
            "url",
        ] {
            assert!(!text.contains(forbidden));
        }
    }

    #[test]
    fn rolling_writer_keeps_only_the_configured_backups() {
        let directory = std::env::temp_dir().join(format!(
            "shiyong-diagnostics-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = directory.join("shiyong.log");
        let mut writer = RollingWriter::open(path.clone(), 180, 3).unwrap();

        for second in 0..20 {
            let event = QueuedEvent {
                time: Utc.timestamp_opt(1_721_728_000 + second, 0).unwrap(),
                event: DiagnosticEvent::capture_selection(
                    CaptureTrigger::Shortcut,
                    CaptureMethod::Uia,
                ),
            };
            writer.write_line(&event.to_json_line().unwrap()).unwrap();
        }
        writer.flush().unwrap();
        drop(writer);

        assert!(path.exists());
        for index in 1..=3 {
            assert!(directory.join(format!("shiyong.log.{index}")).exists());
        }
        assert!(!directory.join("shiyong.log.4").exists());

        for entry in fs::read_dir(&directory).unwrap() {
            let content = fs::read_to_string(entry.unwrap().path()).unwrap();
            for line in content.lines() {
                serde_json::from_str::<Value>(line).unwrap();
            }
        }

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pointer_cleared_is_never_written() {
        let directory = std::env::temp_dir().join(format!(
            "shiyong-diagnostics-cleared-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = directory.join("shiyong.log");
        let mut writer = RollingWriter::open(path.clone(), 1024, 1).unwrap();
        let mut pointer_failures = HashMap::new();

        write_event(
            &mut writer,
            QueuedEvent::new(DiagnosticEvent::capture_cleared(CaptureTrigger::Pointer)),
            &mut pointer_failures,
        );
        writer.flush().unwrap();
        drop(writer);

        assert_eq!(fs::read_to_string(path).unwrap(), "");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pointer_failure_dedupe_uses_reason_backend_and_stage() {
        let directory = std::env::temp_dir().join(format!(
            "shiyong-diagnostics-dedupe-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = directory.join("shiyong.log");
        let mut writer = RollingWriter::open(path.clone(), 4096, 1).unwrap();
        let mut pointer_failures = HashMap::new();
        let details = |stage| CaptureUnavailableDiagnostics {
            backend: CaptureBackend::Uia,
            stage,
            attempts: 1,
            candidates_seen: 3,
            candidates_allowed: 0,
            candidates_skipped: 3,
            patterns_found: 0,
            native_candidates: 0,
            provider_failures: 0,
            not_ready_observations: 0,
        };

        for stage in [
            CaptureDiagnosticStage::AllCandidatesPolicySkipped,
            CaptureDiagnosticStage::AllCandidatesPolicySkipped,
            CaptureDiagnosticStage::AllowedCandidatesWithoutTextPattern,
        ] {
            write_event(
                &mut writer,
                QueuedEvent::new(DiagnosticEvent::capture_unavailable(
                    CaptureTrigger::Pointer,
                    CaptureFailureReason::UnsupportedControl,
                    details(stage),
                )),
                &mut pointer_failures,
            );
        }
        flush_pointer_failures(&mut writer, &mut pointer_failures);
        writer.flush().unwrap();
        drop(writer);

        let records = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            records
                .iter()
                .filter(|record| record["code"] == "capture_unavailable")
                .count(),
            2
        );
        let suppressed = records
            .iter()
            .find(|record| record["code"] == "pointer_failures_suppressed")
            .unwrap();
        assert_eq!(suppressed["count"], 1);
        assert_eq!(
            suppressed["capture"]["stage"],
            "all_candidates_policy_skipped"
        );

        fs::remove_dir_all(directory).unwrap();
    }
}
