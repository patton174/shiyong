use std::{fmt, sync::Arc};

use shiyong_ai_abi::{
    AI_PLUGIN_ABI_VERSION, AiContractHarnessReport, AiPluginEnvelope, AiPluginFailure,
    AiPluginRequest, AiPluginResult, MAX_AI_RESPONSE_BYTES, REQUIRED_AI_CAPABILITIES,
    RetrievedFragment, version_hash,
};
use shiyong_domain::{
    AiContentEditResult, AiPlanningResult, AiSettings, KnowledgePlan, KnowledgeReplanResult, Note,
};
use uuid::Uuid;

#[cfg(windows)]
use {
    libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
    },
    shiyong_ai_abi::{
        AiBuffer, AiPluginAbiVersion, AiPluginCapabilities, AiPluginFreeBuffer, AiPluginInvoke,
        AiPluginSelfTest, AiPluginVersionHash,
    },
    std::{path::PathBuf, slice, sync::OnceLock},
};

#[derive(Clone)]
pub(crate) struct AiPluginClient {
    settings: AiSettings,
}

impl AiPluginClient {
    pub(crate) fn new(settings: AiSettings) -> Result<Self, AiClientError> {
        settings
            .validate()
            .map_err(|_| AiClientError::local("configuration_invalid", "domain_settings"))?;
        Ok(Self { settings })
    }

    pub(crate) fn settings(&self) -> &AiSettings {
        &self.settings
    }

    pub(crate) async fn run_contract_harness() -> Result<AiContractHarnessReport, AiClientError> {
        match invoke(AiPluginRequest::RunContractHarness).await? {
            AiPluginResult::ContractHarness { report } if report.is_success() => Ok(report),
            AiPluginResult::ContractHarness { .. } => Err(AiClientError::local(
                "ai_module_self_test_failed",
                "contract_fixture",
            )),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }

    pub(crate) async fn redact_sensitive_text(text: &str) -> Result<String, AiClientError> {
        match invoke(AiPluginRequest::Redact {
            text: text.to_owned(),
        })
        .await?
        {
            AiPluginResult::Redacted { text } => Ok(text),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }

    pub(crate) async fn create_embedding(
        &self,
        text: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<f32>, AiClientError> {
        match invoke(AiPluginRequest::CreateEmbedding {
            settings: self.settings.clone(),
            text: text.to_owned(),
            api_key: api_key.map(str::to_owned),
        })
        .await?
        {
            AiPluginResult::Embedding { values } => Ok(values),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }

    pub(crate) async fn test_chat_connection(
        &self,
        api_key: Option<&str>,
    ) -> Result<(), AiClientError> {
        match invoke(AiPluginRequest::TestChat {
            settings: self.settings.clone(),
            api_key: api_key.map(str::to_owned),
        })
        .await?
        {
            AiPluginResult::Empty => Ok(()),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }

    pub(crate) async fn plan_note(
        &self,
        note: &Note,
        retrieved: &[RetrievedFragment],
        current_plan: &KnowledgePlan,
        api_key: Option<&str>,
    ) -> Result<AiPlanningResult, AiClientError> {
        match invoke(AiPluginRequest::PlanNote {
            settings: self.settings.clone(),
            note: Box::new(note.clone()),
            retrieved: retrieved.to_vec(),
            current_plan: Box::new(current_plan.clone()),
            api_key: api_key.map(str::to_owned),
        })
        .await?
        {
            AiPluginResult::Planning { value } => Ok(*value),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }

    pub(crate) async fn edit_note_content(
        &self,
        note: &Note,
        instruction: &str,
        retrieved: &[RetrievedFragment],
        api_key: Option<&str>,
    ) -> Result<AiContentEditResult, AiClientError> {
        match invoke(AiPluginRequest::EditNoteContent {
            settings: self.settings.clone(),
            note: Box::new(note.clone()),
            instruction: instruction.to_owned(),
            retrieved: retrieved.to_vec(),
            api_key: api_key.map(str::to_owned),
        })
        .await?
        {
            AiPluginResult::ContentEdit { value } => Ok(*value),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }

    pub(crate) async fn replan_notes(
        &self,
        notes: &[Note],
        current_plan: &KnowledgePlan,
        existing_record_ids: &[Uuid],
        related: &[RetrievedFragment],
        api_key: Option<&str>,
    ) -> Result<KnowledgeReplanResult, AiClientError> {
        match invoke(AiPluginRequest::ReplanNotes {
            settings: self.settings.clone(),
            notes: notes.to_vec(),
            current_plan: Box::new(current_plan.clone()),
            existing_record_ids: existing_record_ids.to_vec(),
            related: related.to_vec(),
            api_key: api_key.map(str::to_owned),
        })
        .await?
        {
            AiPluginResult::KnowledgeReplan { value } => Ok(*value),
            _ => Err(AiClientError::local(
                "module_response_invalid",
                "unexpected_result",
            )),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AiClientError {
    pub(crate) code: String,
    pub(crate) detail_code: Option<String>,
    pub(crate) http_status: Option<u16>,
    pub(crate) provider_code: Option<String>,
    pub(crate) provider_type: Option<String>,
}

impl AiClientError {
    fn local(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail_code: Some(detail.into()),
            http_status: None,
            provider_code: None,
            provider_type: None,
        }
    }
}

impl From<AiPluginFailure> for AiClientError {
    fn from(failure: AiPluginFailure) -> Self {
        Self {
            code: failure.code,
            detail_code: failure.detail_code,
            http_status: failure.http_status,
            provider_code: failure.provider_code,
            provider_type: failure.provider_type,
        }
    }
}

impl fmt::Display for AiClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.code)
    }
}

impl std::error::Error for AiClientError {}

async fn invoke(mut request: AiPluginRequest) -> Result<AiPluginResult, AiClientError> {
    let plugin = load_ai_plugin()?;
    let encoded = serde_json::to_vec(&request)
        .map_err(|_| AiClientError::local("module_request_invalid", "request_encoding"))?;
    request.zeroize_secrets();
    let (result, mut request) = tauri::async_runtime::spawn_blocking(move || {
        let result = plugin.invoke(&encoded);
        (result, encoded)
    })
    .await
    .map_err(|_| AiClientError::local("module_call_failed", "worker_join"))?;
    request.fill(0);
    result
}

#[cfg(windows)]
static AI_PLUGIN: OnceLock<Arc<LoadedAiPlugin>> = OnceLock::new();

#[cfg(windows)]
fn load_ai_plugin() -> Result<Arc<LoadedAiPlugin>, AiClientError> {
    if let Some(plugin) = AI_PLUGIN.get() {
        return Ok(plugin.clone());
    }
    let loaded = Arc::new(LoadedAiPlugin::load()?);
    let _ = AI_PLUGIN.set(loaded.clone());
    Ok(AI_PLUGIN.get().cloned().unwrap_or(loaded))
}

#[cfg(not(windows))]
fn load_ai_plugin() -> Result<Arc<LoadedAiPlugin>, AiClientError> {
    Err(AiClientError::local(
        "ai_module_missing",
        "unsupported_platform",
    ))
}

#[cfg(windows)]
struct LoadedAiPlugin {
    invoke: AiPluginInvoke,
    free_buffer: AiPluginFreeBuffer,
    _library: Library,
}

#[cfg(not(windows))]
struct LoadedAiPlugin;

#[cfg(windows)]
impl LoadedAiPlugin {
    fn load() -> Result<Self, AiClientError> {
        let path = ai_plugin_path()?;
        let library = unsafe {
            Library::load_with_flags(
                &path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|_| AiClientError::local("ai_module_missing", "load_library"))?;
        let abi_version: AiPluginAbiVersion = unsafe {
            *library
                .get(b"shiyong_ai_abi_version\0")
                .map_err(|_| AiClientError::local("ai_module_incompatible", "abi_export"))?
        };
        if unsafe { abi_version() } != AI_PLUGIN_ABI_VERSION {
            return Err(AiClientError::local(
                "ai_module_incompatible",
                "abi_version",
            ));
        }
        let version: AiPluginVersionHash = unsafe {
            *library
                .get(b"shiyong_ai_version_hash\0")
                .map_err(|_| AiClientError::local("ai_module_incompatible", "version_export"))?
        };
        if unsafe { version() } != version_hash(env!("CARGO_PKG_VERSION").as_bytes()) {
            return Err(AiClientError::local(
                "ai_module_incompatible",
                "product_version",
            ));
        }
        let capabilities: AiPluginCapabilities = unsafe {
            *library.get(b"shiyong_ai_capabilities\0").map_err(|_| {
                AiClientError::local("ai_module_incompatible", "capabilities_export")
            })?
        };
        if unsafe { capabilities() } & REQUIRED_AI_CAPABILITIES != REQUIRED_AI_CAPABILITIES {
            return Err(AiClientError::local(
                "ai_module_incompatible",
                "capabilities",
            ));
        }
        let self_test: AiPluginSelfTest = unsafe {
            *library
                .get(b"shiyong_ai_self_test\0")
                .map_err(|_| AiClientError::local("ai_module_incompatible", "self_test_export"))?
        };
        if unsafe { self_test() } != 0 {
            return Err(AiClientError::local("ai_module_incompatible", "self_test"));
        }
        let invoke: AiPluginInvoke = unsafe {
            *library
                .get(b"shiyong_ai_invoke\0")
                .map_err(|_| AiClientError::local("ai_module_incompatible", "invoke_export"))?
        };
        let free_buffer: AiPluginFreeBuffer = unsafe {
            *library
                .get(b"shiyong_ai_free_buffer\0")
                .map_err(|_| AiClientError::local("ai_module_incompatible", "free_export"))?
        };
        Ok(Self {
            invoke,
            free_buffer,
            _library: library,
        })
    }

    fn invoke(&self, request: &[u8]) -> Result<AiPluginResult, AiClientError> {
        let mut buffer = AiBuffer {
            pointer: std::ptr::null_mut(),
            length: 0,
            capacity: 0,
        };
        let status = unsafe { (self.invoke)(request.as_ptr(), request.len(), &mut buffer) };
        let guard = PluginBufferGuard {
            buffer: &mut buffer,
            free: self.free_buffer,
        };
        if status != 0 {
            return Err(AiClientError::local(
                "module_call_failed",
                format!("status_{status}"),
            ));
        }
        if guard.buffer.pointer.is_null()
            || guard.buffer.length == 0
            || guard.buffer.length > MAX_AI_RESPONSE_BYTES
            || guard.buffer.capacity < guard.buffer.length
        {
            return Err(AiClientError::local(
                "module_response_invalid",
                "buffer_bounds",
            ));
        }
        let encoded = unsafe { slice::from_raw_parts(guard.buffer.pointer, guard.buffer.length) };
        let envelope = serde_json::from_slice::<AiPluginEnvelope>(encoded).map_err(|_| {
            AiClientError::local("module_response_invalid", "response_json_invalid")
        })?;
        match envelope {
            AiPluginEnvelope::Ok { value } => Ok(value),
            AiPluginEnvelope::Error { error } => Err(error.into()),
        }
    }
}

#[cfg(not(windows))]
impl LoadedAiPlugin {
    fn invoke(&self, _request: &[u8]) -> Result<AiPluginResult, AiClientError> {
        Err(AiClientError::local(
            "ai_module_missing",
            "unsupported_platform",
        ))
    }
}

#[cfg(windows)]
struct PluginBufferGuard<'a> {
    buffer: &'a mut AiBuffer,
    free: AiPluginFreeBuffer,
}

#[cfg(windows)]
impl Drop for PluginBufferGuard<'_> {
    fn drop(&mut self) {
        unsafe { (self.free)(self.buffer) };
    }
}

#[cfg(windows)]
fn ai_plugin_path() -> Result<PathBuf, AiClientError> {
    if let Some(path) = std::env::var_os("SHIYONG_AI_PLUGIN") {
        let path = PathBuf::from(path);
        return path
            .is_file()
            .then_some(path)
            .ok_or_else(|| AiClientError::local("ai_module_missing", "environment_path"));
    }
    let executable = std::env::current_exe()
        .map_err(|_| AiClientError::local("ai_module_missing", "executable_path"))?;
    let directory = executable
        .parent()
        .ok_or_else(|| AiClientError::local("ai_module_missing", "executable_directory"))?;
    [
        directory.join("lib").join("shiyong-ai.dll"),
        directory.join("shiyong-ai.dll"),
        directory.join("shiyong_ai.dll"),
    ]
    .into_iter()
    .find(|path| path.is_file())
    .ok_or_else(|| AiClientError::local("ai_module_missing", "module_file"))
}
