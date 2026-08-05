//! Dynamically loaded AI feature module.
//!
//! The ABI owns every allocation it returns. The host exchanges bounded UTF-8
//! JSON only; Rust values and allocators never cross the DLL boundary.

use std::{panic::AssertUnwindSafe, slice, sync::OnceLock};

use shiyong_ai_abi::{
    AI_CAPABILITY_BATCH_REPLAN, AI_CAPABILITY_CONTENT_EDIT, AI_CAPABILITY_CONTRACT_SELF_TEST,
    AI_CAPABILITY_EMBEDDING, AI_CAPABILITY_PLANNING, AI_CAPABILITY_REDACTION,
    AI_PLUGIN_ABI_VERSION, AiBuffer, AiPluginEnvelope, AiPluginFailure, AiPluginRequest,
    AiPluginResult, MAX_AI_REQUEST_BYTES, MAX_AI_RESPONSE_BYTES, version_hash,
};
use shiyong_ai_core::{AiClientError, OpenAiClient, redact_sensitive_text, run_contract_harness};
use shiyong_domain::DomainError;
use tokio::runtime::Runtime;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn shiyong_ai_abi_version() -> u32 {
    AI_PLUGIN_ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "system" fn shiyong_ai_version_hash() -> u64 {
    version_hash(env!("CARGO_PKG_VERSION").as_bytes())
}

#[unsafe(no_mangle)]
pub extern "system" fn shiyong_ai_capabilities() -> u64 {
    AI_CAPABILITY_REDACTION
        | AI_CAPABILITY_EMBEDDING
        | AI_CAPABILITY_PLANNING
        | AI_CAPABILITY_CONTENT_EDIT
        | AI_CAPABILITY_BATCH_REPLAN
        | AI_CAPABILITY_CONTRACT_SELF_TEST
}

#[unsafe(no_mangle)]
/// Executes one bounded JSON request and returns a module-owned JSON buffer.
///
/// # Safety
///
/// `request_pointer` must reference `request_length` readable bytes for the
/// duration of this call. `output` must reference writable `AiBuffer` storage.
/// A successful output must be released with `shiyong_ai_free_buffer` exactly
/// once and must not be freed by the host allocator.
pub unsafe extern "system" fn shiyong_ai_invoke(
    request_pointer: *const u8,
    request_length: usize,
    output: *mut AiBuffer,
) -> i32 {
    if output.is_null()
        || request_pointer.is_null()
        || request_length == 0
        || request_length > MAX_AI_REQUEST_BYTES
    {
        return 1;
    }
    unsafe {
        *output = empty_buffer();
    }

    std::panic::catch_unwind(AssertUnwindSafe(|| {
        let request_bytes = unsafe { slice::from_raw_parts(request_pointer, request_length) };
        let envelope = match serde_json::from_slice::<AiPluginRequest>(request_bytes) {
            Ok(request) => execute(request),
            Err(_) => AiPluginEnvelope::Error {
                error: AiPluginFailure::local("module_request_invalid")
                    .with_detail("request_json_invalid"),
            },
        };
        write_envelope(envelope, output)
    }))
    .unwrap_or(2)
}

#[unsafe(no_mangle)]
/// Releases a buffer previously allocated by `shiyong_ai_invoke`.
///
/// # Safety
///
/// `buffer` must be null or point to writable `AiBuffer` storage. Any non-null
/// allocation inside it must have been returned by this exact loaded module and
/// must not have been released previously.
pub unsafe extern "system" fn shiyong_ai_free_buffer(buffer: *mut AiBuffer) {
    if buffer.is_null() {
        return;
    }
    let buffer = unsafe { &mut *buffer };
    if !buffer.pointer.is_null() && buffer.capacity >= buffer.length {
        let mut bytes =
            unsafe { Vec::from_raw_parts(buffer.pointer, buffer.length, buffer.capacity) };
        bytes.fill(0);
    }
    *buffer = empty_buffer();
}

#[unsafe(no_mangle)]
pub extern "system" fn shiyong_ai_self_test() -> i32 {
    std::panic::catch_unwind(|| {
        let envelope = AiPluginEnvelope::Error {
            error: AiPluginFailure::local("self_test"),
        };
        let encoded = serde_json::to_vec(&envelope).map_err(|_| ())?;
        let _: AiPluginEnvelope = serde_json::from_slice(&encoded).map_err(|_| ())?;
        if !run_contract_harness().is_success() {
            return Err(());
        }
        if shiyong_ai_capabilities() & (AI_CAPABILITY_REDACTION | AI_CAPABILITY_CONTRACT_SELF_TEST)
            == 0
        {
            return Err(());
        }
        Ok::<(), ()>(())
    })
    .ok()
    .and_then(Result::ok)
    .map_or(1, |()| 0)
}

fn execute(mut request: AiPluginRequest) -> AiPluginEnvelope {
    let runtime = match runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            return AiPluginEnvelope::Error { error };
        }
    };
    let result = runtime.block_on(dispatch(&request));
    request.zeroize_secrets();
    match result {
        Ok(value) => AiPluginEnvelope::Ok { value },
        Err(error) => AiPluginEnvelope::Error {
            error: client_failure(error),
        },
    }
}

async fn dispatch(request: &AiPluginRequest) -> Result<AiPluginResult, AiClientError> {
    match request {
        AiPluginRequest::RunContractHarness => Ok(AiPluginResult::ContractHarness {
            report: run_contract_harness(),
        }),
        AiPluginRequest::Redact { text } => Ok(AiPluginResult::Redacted {
            text: redact_sensitive_text(text),
        }),
        AiPluginRequest::TestChat { settings, api_key } => {
            let client = OpenAiClient::new(settings.clone())?;
            client.test_chat_connection(api_key.as_deref()).await?;
            client.test_structured_output(api_key.as_deref()).await?;
            Ok(AiPluginResult::Empty)
        }
        AiPluginRequest::CreateEmbedding {
            settings,
            text,
            api_key,
        } => {
            let values = OpenAiClient::new(settings.clone())?
                .create_embedding(text, api_key.as_deref())
                .await?;
            Ok(AiPluginResult::Embedding { values })
        }
        AiPluginRequest::PlanNote {
            settings,
            note,
            retrieved,
            current_plan,
            api_key,
        } => {
            let value = OpenAiClient::new(settings.clone())?
                .plan_note(note, retrieved, current_plan, api_key.as_deref())
                .await?;
            Ok(AiPluginResult::Planning {
                value: Box::new(value),
            })
        }
        AiPluginRequest::EditNoteContent {
            settings,
            note,
            instruction,
            retrieved,
            api_key,
        } => {
            let value = OpenAiClient::new(settings.clone())?
                .edit_note_content(note, instruction, retrieved, api_key.as_deref())
                .await?;
            Ok(AiPluginResult::ContentEdit {
                value: Box::new(value),
            })
        }
        AiPluginRequest::ReplanNotes {
            settings,
            notes,
            current_plan,
            existing_record_ids,
            related,
            api_key,
        } => {
            let value = OpenAiClient::new(settings.clone())?
                .replan_notes(
                    notes,
                    current_plan,
                    existing_record_ids,
                    related,
                    api_key.as_deref(),
                )
                .await?;
            Ok(AiPluginResult::KnowledgeReplan {
                value: Box::new(value),
            })
        }
    }
}

fn runtime() -> Result<&'static Runtime, AiPluginFailure> {
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("shiyong-ai")
        .enable_all()
        .build()
        .map_err(|_| AiPluginFailure::local("module_runtime_unavailable"))?;
    let _ = RUNTIME.set(runtime);
    RUNTIME
        .get()
        .ok_or_else(|| AiPluginFailure::local("module_runtime_unavailable"))
}

fn client_failure(error: AiClientError) -> AiPluginFailure {
    match error {
        AiClientError::HttpStatus(metadata) => AiPluginFailure {
            code: metadata
                .code
                .clone()
                .unwrap_or_else(|| format!("provider_http_{}", metadata.status.as_u16())),
            detail_code: None,
            http_status: Some(metadata.status.as_u16()),
            provider_code: metadata.code,
            provider_type: metadata.error_type,
        },
        AiClientError::Disabled => AiPluginFailure::local("ai_disabled"),
        AiClientError::UnsupportedProvider | AiClientError::InvalidBaseUrl => {
            AiPluginFailure::local("configuration_invalid")
        }
        AiClientError::EmptyInput => AiPluginFailure::local("input_empty"),
        AiClientError::BatchInputTooLarge => AiPluginFailure::local("batch_input_too_large"),
        AiClientError::ContentEditInputTooLarge => {
            AiPluginFailure::local("content_edit_input_too_large")
        }
        AiClientError::EmbeddingNotConfigured => AiPluginFailure::local("embedding_not_configured"),
        AiClientError::Transport(error) => {
            let code = if error.is_timeout() {
                "provider_timeout"
            } else if error.is_connect() {
                "provider_connect"
            } else if error.is_request() {
                "provider_request"
            } else {
                "provider_transport"
            };
            AiPluginFailure::local(code)
        }
        AiClientError::InvalidResponse(detail) => {
            AiPluginFailure::local("invalid_response").with_detail(invalid_response_code(detail))
        }
        AiClientError::ResponseTooLarge => AiPluginFailure::local("response_too_large"),
        AiClientError::OutputTruncated => AiPluginFailure::local("response_truncated"),
        AiClientError::Contract(detail) => {
            AiPluginFailure::local("invalid_planning_json").with_detail(detail.code())
        }
        AiClientError::EmbeddingDimensions { .. } => AiPluginFailure::local("embedding_dimensions"),
        AiClientError::UnknownKnowledgeNode => AiPluginFailure::local("knowledge_node_unavailable"),
        AiClientError::EmptyProposedPath => AiPluginFailure::local("empty_knowledge_path"),
        AiClientError::ContextEncoding(_) => AiPluginFailure::local("context_encoding"),
        AiClientError::Domain(error) => domain_failure(error),
    }
}

fn invalid_response_code(detail: &'static str) -> &'static str {
    match detail {
        "content edit response removed a privacy placeholder" => "privacy_placeholder_lost",
        "planning response must contain between two and five tags" => "tag_count",
        "proposed knowledge path is too deep"
        | "complete knowledge path depth must be between two and four" => "path_depth",
        "embedding response must contain exactly one item" => "embedding_item_count",
        "embedding contains a non-finite value" => "embedding_non_finite",
        _ => "response_contract",
    }
}

fn domain_failure(error: DomainError) -> AiPluginFailure {
    let detail = match error {
        DomainError::Required(_) => "required",
        DomainError::TooLong { .. } => "too_long",
        DomainError::UnknownAiStatus(_) => "unknown_ai_status",
        DomainError::InvalidValue { .. } => "invalid_value",
        DomainError::UnsupportedModelVersion { .. } => "unsupported_model_version",
        DomainError::DuplicateKnowledgeNode(_) => "duplicate_knowledge_node",
        DomainError::DuplicateSiblingTitle(_) => "duplicate_sibling_title",
        DomainError::DuplicateRecordReference(_) => "duplicate_record_reference",
    };
    AiPluginFailure::local("domain_validation").with_detail(detail)
}

fn write_envelope(envelope: AiPluginEnvelope, output: *mut AiBuffer) -> i32 {
    let Ok(mut bytes) = serde_json::to_vec(&envelope) else {
        return 3;
    };
    if bytes.is_empty() || bytes.len() > MAX_AI_RESPONSE_BYTES {
        bytes.fill(0);
        return 4;
    }
    let buffer = AiBuffer {
        pointer: bytes.as_mut_ptr(),
        length: bytes.len(),
        capacity: bytes.capacity(),
    };
    std::mem::forget(bytes);
    unsafe {
        *output = buffer;
    }
    0
}

const fn empty_buffer() -> AiBuffer {
    AiBuffer {
        pointer: std::ptr::null_mut(),
        length: 0,
        capacity: 0,
    }
}

const _: shiyong_ai_abi::AiPluginAbiVersion = shiyong_ai_abi_version;
const _: shiyong_ai_abi::AiPluginVersionHash = shiyong_ai_version_hash;
const _: shiyong_ai_abi::AiPluginCapabilities = shiyong_ai_capabilities;
const _: shiyong_ai_abi::AiPluginInvoke = shiyong_ai_invoke;
const _: shiyong_ai_abi::AiPluginFreeBuffer = shiyong_ai_free_buffer;
const _: shiyong_ai_abi::AiPluginSelfTest = shiyong_ai_self_test;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_test_covers_contract_serialization() {
        assert_eq!(shiyong_ai_self_test(), 0);
    }

    #[test]
    fn malformed_request_returns_safe_error_envelope() {
        let request = b"not-json";
        let mut output = empty_buffer();
        let status = unsafe { shiyong_ai_invoke(request.as_ptr(), request.len(), &mut output) };
        assert_eq!(status, 0);
        let bytes = unsafe { slice::from_raw_parts(output.pointer, output.length) };
        let envelope: AiPluginEnvelope = serde_json::from_slice(bytes).unwrap();
        assert!(matches!(
            envelope,
            AiPluginEnvelope::Error { error }
                if error.code == "module_request_invalid"
                    && error.detail_code.as_deref() == Some("request_json_invalid")
        ));
        unsafe { shiyong_ai_free_buffer(&mut output) };
        assert!(output.pointer.is_null());
    }

    #[test]
    fn production_harness_operation_runs_all_contract_fixtures() {
        let request = serde_json::to_vec(&AiPluginRequest::RunContractHarness).unwrap();
        let mut output = empty_buffer();
        let status = unsafe { shiyong_ai_invoke(request.as_ptr(), request.len(), &mut output) };
        assert_eq!(status, 0);
        let bytes = unsafe { slice::from_raw_parts(output.pointer, output.length) };
        let envelope: AiPluginEnvelope = serde_json::from_slice(bytes).unwrap();
        assert!(matches!(
            envelope,
            AiPluginEnvelope::Ok {
                value: AiPluginResult::ContractHarness { report }
            } if report.is_success() && report.total >= 8
        ));
        unsafe { shiyong_ai_free_buffer(&mut output) };
    }
}
