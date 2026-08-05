//! Stable JSON contract and C ABI shared by the desktop runtime, AI module,
//! and the contract harness.

use serde::{Deserialize, Serialize};
use shiyong_domain::{
    AiContentEditResult, AiPlanningResult, AiSettings, KnowledgePlan, KnowledgeReplanResult, Note,
};
use uuid::Uuid;
use zeroize::Zeroize;

pub const AI_PLUGIN_ABI_VERSION: u32 = 1;
pub const MAX_AI_REQUEST_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_AI_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

pub const AI_CAPABILITY_REDACTION: u64 = 1 << 0;
pub const AI_CAPABILITY_EMBEDDING: u64 = 1 << 1;
pub const AI_CAPABILITY_PLANNING: u64 = 1 << 2;
pub const AI_CAPABILITY_CONTENT_EDIT: u64 = 1 << 3;
pub const AI_CAPABILITY_BATCH_REPLAN: u64 = 1 << 4;
pub const AI_CAPABILITY_CONTRACT_SELF_TEST: u64 = 1 << 5;
pub const REQUIRED_AI_CAPABILITIES: u64 = AI_CAPABILITY_REDACTION
    | AI_CAPABILITY_EMBEDDING
    | AI_CAPABILITY_PLANNING
    | AI_CAPABILITY_CONTENT_EDIT
    | AI_CAPABILITY_BATCH_REPLAN
    | AI_CAPABILITY_CONTRACT_SELF_TEST;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AiBuffer {
    pub pointer: *mut u8,
    pub length: usize,
    pub capacity: usize,
}

pub type AiPluginAbiVersion = unsafe extern "system" fn() -> u32;
pub type AiPluginVersionHash = unsafe extern "system" fn() -> u64;
pub type AiPluginCapabilities = unsafe extern "system" fn() -> u64;
pub type AiPluginInvoke = unsafe extern "system" fn(*const u8, usize, *mut AiBuffer) -> i32;
pub type AiPluginFreeBuffer = unsafe extern "system" fn(*mut AiBuffer);
pub type AiPluginSelfTest = unsafe extern "system" fn() -> i32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetrievedFragment {
    pub note_id: Uuid,
    #[serde(default)]
    pub node_id: Option<Uuid>,
    #[serde(default)]
    pub path_titles: Vec<String>,
    #[serde(default)]
    pub summary: Option<String>,
    pub text: String,
    #[serde(default)]
    pub cosine_distance: Option<f32>,
}

// Deliberately omit Debug: requests can contain credentials and note content.
#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum AiPluginRequest {
    RunContractHarness,
    Redact {
        text: String,
    },
    TestChat {
        settings: AiSettings,
        api_key: Option<String>,
    },
    CreateEmbedding {
        settings: AiSettings,
        text: String,
        api_key: Option<String>,
    },
    PlanNote {
        settings: AiSettings,
        note: Box<Note>,
        retrieved: Vec<RetrievedFragment>,
        current_plan: Box<KnowledgePlan>,
        api_key: Option<String>,
    },
    EditNoteContent {
        settings: AiSettings,
        note: Box<Note>,
        instruction: String,
        retrieved: Vec<RetrievedFragment>,
        api_key: Option<String>,
    },
    ReplanNotes {
        settings: AiSettings,
        notes: Vec<Note>,
        current_plan: Box<KnowledgePlan>,
        existing_record_ids: Vec<Uuid>,
        related: Vec<RetrievedFragment>,
        api_key: Option<String>,
    },
}

impl AiPluginRequest {
    pub fn zeroize_secrets(&mut self) {
        let api_key = match self {
            Self::TestChat { api_key, .. }
            | Self::CreateEmbedding { api_key, .. }
            | Self::PlanNote { api_key, .. }
            | Self::EditNoteContent { api_key, .. }
            | Self::ReplanNotes { api_key, .. } => Some(api_key),
            Self::RunContractHarness | Self::Redact { .. } => None,
        };
        if let Some(Some(api_key)) = api_key {
            api_key.zeroize();
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum AiPluginResult {
    Empty,
    ContractHarness { report: AiContractHarnessReport },
    Redacted { text: String },
    Embedding { values: Vec<f32> },
    Planning { value: Box<AiPlanningResult> },
    ContentEdit { value: Box<AiContentEditResult> },
    KnowledgeReplan { value: Box<KnowledgeReplanResult> },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AiContractHarnessReport {
    pub schema_version: u32,
    pub total: u32,
    pub passed: u32,
    pub failures: Vec<AiContractHarnessFailure>,
}

impl AiContractHarnessReport {
    pub fn is_success(&self) -> bool {
        self.total > 0 && self.total == self.passed && self.failures.is_empty()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AiContractHarnessFailure {
    pub case_id: String,
    pub error_code: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AiPluginFailure {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_type: Option<String>,
}

impl AiPluginFailure {
    pub fn local(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail_code: None,
            http_status: None,
            provider_code: None,
            provider_type: None,
        }
    }

    pub fn with_detail(mut self, detail_code: impl Into<String>) -> Self {
        self.detail_code = Some(detail_code.into());
        self
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AiPluginEnvelope {
    Ok { value: AiPluginResult },
    Error { error: AiPluginFailure },
}

pub const fn version_hash(version: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut index = 0;
    while index < version.len() {
        hash ^= version[index] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        index += 1;
    }
    hash
}

const _: Option<AiPluginInvoke> = None;
const _: Option<AiPluginFreeBuffer> = None;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_envelope_never_requires_content_fields() {
        let encoded = serde_json::to_vec(&AiPluginEnvelope::Error {
            error: AiPluginFailure::local("json_schema").with_detail("missing_field"),
        })
        .unwrap();
        let decoded: AiPluginEnvelope = serde_json::from_slice(&encoded).unwrap();
        assert!(matches!(
            decoded,
            AiPluginEnvelope::Error { error }
                if error.code == "json_schema"
                    && error.detail_code.as_deref() == Some("missing_field")
        ));
    }
}
