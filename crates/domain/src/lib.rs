use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::{Host, Url};
use uuid::Uuid;

const MAX_ORIGINAL_TEXT_CHARS: usize = 100_000;
const MAX_CONTENT_DOCUMENT_BYTES: usize = 1_500_000;
const MAX_CONTENT_BLOCKS: usize = 10_000;
const MAX_INLINE_RUNS_PER_BLOCK: usize = 10_000;
const MAX_PURPOSE_CHARS: usize = 2_000;
pub const MAX_AI_EDIT_INSTRUCTION_CHARS: usize = 4_000;
const MAX_AI_SUMMARY_CHARS: usize = 20_000;
const MAX_AI_TAGS: usize = 50;
const MAX_AI_TAG_CHARS: usize = 100;
const MAX_AI_FAILURE_IDENTIFIER_CHARS: usize = 64;
const MAX_KNOWLEDGE_DEPTH: usize = 16;
const MAX_KNOWLEDGE_NODES: usize = 10_000;
const MAX_NODE_TITLE_CHARS: usize = 200;
const MAX_NODE_DESCRIPTION_CHARS: usize = 2_000;
const MAX_PLACEMENT_REASON_CHARS: usize = 1_000;
pub const MAX_BATCH_REPLAN_NOTES: usize = 40;
pub const MAX_STRUCTURED_RECORDS: usize = 160;
pub const MAX_STRUCTURED_RECORDS_PER_NOTE: usize = 12;
const MAX_STRUCTURED_TITLE_CHARS: usize = 200;
const MAX_STRUCTURED_CONTENT_CHARS: usize = 20_000;
const MAX_STRUCTURED_TYPE_CHARS: usize = 64;
const MAX_STRUCTURED_TAGS: usize = 20;
const MAX_STRUCTURED_FIELDS_DEPTH: usize = 8;
const MAX_STRUCTURED_FIELDS_NODES: usize = 512;
const MAX_STRUCTURED_FIELD_KEY_CHARS: usize = 100;
const MAX_STRUCTURED_FIELD_STRING_CHARS: usize = 5_000;

pub const AI_SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const GENERAL_SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const KNOWLEDGE_PLAN_SCHEMA_VERSION: u32 = 1;
pub const CONTENT_DOCUMENT_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_AI_EDIT_INSTRUCTION: &str =
    "只优化结构与排版，不删减、不补充、不改变事实；保留原顺序、数字、公式、代码和占位符。";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDocument {
    #[serde(default = "content_document_schema_version")]
    pub schema_version: u32,
    #[serde(default = "content_document_engine")]
    pub engine: String,
    pub document: serde_json::Value,
}

impl ContentDocument {
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema_version != CONTENT_DOCUMENT_SCHEMA_VERSION {
            return Err(DomainError::UnsupportedModelVersion {
                model: "content_document",
                found: self.schema_version,
                supported: CONTENT_DOCUMENT_SCHEMA_VERSION,
            });
        }
        if self.engine != "shiyong_blocks" {
            return Err(DomainError::InvalidValue {
                field: "content_document.engine",
                reason: "must be shiyong_blocks",
            });
        }
        let root = self.document.as_object().ok_or(DomainError::InvalidValue {
            field: "content_document.document",
            reason: "must be a JSON object",
        })?;
        if root.len() != 1 || !root.get("blocks").is_some_and(serde_json::Value::is_array) {
            return Err(DomainError::InvalidValue {
                field: "content_document.document",
                reason: "must contain only a blocks array",
            });
        }
        let encoded =
            serde_json::to_vec(&self.document).map_err(|_| DomainError::InvalidValue {
                field: "content_document.document",
                reason: "must be valid JSON",
            })?;
        if encoded.len() > MAX_CONTENT_DOCUMENT_BYTES {
            return Err(DomainError::InvalidValue {
                field: "content_document.document",
                reason: "exceeds the encoded size limit",
            });
        }
        validate_content_blocks(
            root.get("blocks")
                .and_then(serde_json::Value::as_array)
                .ok_or(DomainError::InvalidValue {
                    field: "content_document.document",
                    reason: "must contain only a blocks array",
                })?,
        )?;
        Ok(())
    }

    /// Produces the canonical plain-text projection used by search and AI.
    /// Validation is performed first so unsupported model output cannot be
    /// smuggled into storage through fields the editor does not understand.
    pub fn plain_text_projection(&self) -> Result<String, DomainError> {
        self.validate()?;
        let blocks = self
            .document
            .get("blocks")
            .and_then(serde_json::Value::as_array)
            .ok_or(DomainError::InvalidValue {
                field: "content_document.document",
                reason: "must contain only a blocks array",
            })?;
        Ok(blocks
            .iter()
            .filter_map(content_block_plain_text)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiContentEditResult {
    pub content_text: String,
    pub content_document: ContentDocument,
}

impl AiContentEditResult {
    pub fn validate(&self) -> Result<(), DomainError> {
        validate_required(
            "content_text",
            self.content_text.trim(),
            MAX_ORIGINAL_TEXT_CHARS,
        )?;
        validate_length("content_text", &self.content_text, MAX_ORIGINAL_TEXT_CHARS)?;
        let projection = self.content_document.plain_text_projection()?;
        if projection != self.content_text {
            return Err(DomainError::InvalidValue {
                field: "content_text",
                reason: "must exactly match the content_document plain-text projection",
            });
        }
        Ok(())
    }
}

pub fn effective_ai_edit_instruction(instruction: &str) -> Result<&str, DomainError> {
    let instruction = instruction.trim();
    let instruction = if instruction.is_empty() {
        DEFAULT_AI_EDIT_INSTRUCTION
    } else {
        instruction
    };
    validate_length(
        "ai_edit_instruction",
        instruction,
        MAX_AI_EDIT_INSTRUCTION_CHARS,
    )?;
    if instruction.chars().any(|character| character == '\0') {
        return Err(DomainError::InvalidValue {
            field: "ai_edit_instruction",
            reason: "must not contain a null character",
        });
    }
    Ok(instruction)
}

pub fn validate_ai_edit_instruction(instruction: &str) -> Result<(), DomainError> {
    effective_ai_edit_instruction(instruction).map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiStatus {
    NotConfigured,
    Queued,
    Processing,
    Completed,
    Failed,
}

impl AiStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NotConfigured => "not_configured",
            Self::Queued => "queued",
            Self::Processing => "processing",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

impl TryFrom<&str> for AiStatus {
    type Error = DomainError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "not_configured" => Ok(Self::NotConfigured),
            "queued" => Ok(Self::Queued),
            "processing" => Ok(Self::Processing),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            other => Err(DomainError::UnknownAiStatus(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteSource {
    pub app: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Image,
    Document,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub id: Uuid,
    pub sha256: String,
    pub original_name: String,
    pub mime_type: String,
    pub kind: AssetKind,
    pub byte_length: u64,
    /// Relative path inside the managed data directory. Never a user path.
    pub object_path: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: Uuid,
    /// Exact text captured from the source application. Rich-text edits never
    /// overwrite this provenance field.
    pub original_text: String,
    /// Plain-text projection of `content_document`, used by search, AI and
    /// clipboard workflows. Falls back to `original_text` for legacy notes.
    #[serde(default)]
    pub content_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_document: Option<ContentDocument>,
    pub purpose: String,
    pub ai_summary: Option<String>,
    pub ai_tags: Vec<String>,
    pub ai_status: AiStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_error_stage: Option<String>,
    pub placement: Option<NotePlacement>,
    pub source: NoteSource,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteSummary {
    pub id: Uuid,
    pub original_preview: String,
    pub purpose: String,
    pub ai_status: AiStatus,
    pub source_app: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateNoteInput {
    pub original_text: String,
    #[serde(default)]
    pub content_text: Option<String>,
    #[serde(default)]
    pub content_document: Option<ContentDocument>,
    pub purpose: String,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub source_title: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateAssetNoteInput {
    pub asset_ids: Vec<Uuid>,
    pub purpose: String,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub source_title: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNoteInput {
    pub content_text: String,
    #[serde(default)]
    pub content_document: Option<ContentDocument>,
    pub purpose: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNoteWithAssetsInput {
    pub content_text: String,
    #[serde(default)]
    pub content_document: Option<ContentDocument>,
    pub purpose: String,
    pub asset_ids: Vec<Uuid>,
}

/// A locally persisted working-copy checkpoint. It deliberately excludes the
/// immutable captured source and does not imply that AI enrichment should run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointNoteInput {
    pub content_text: String,
    #[serde(default)]
    pub content_document: Option<ContentDocument>,
    pub purpose: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverlayEffect {
    #[default]
    Frosted,
    Reduced,
    Solid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    #[default]
    Background,
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralSettings {
    #[serde(default = "general_settings_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub overlay_effect: OverlayEffect,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub start_on_login: bool,
    #[serde(default = "default_true")]
    pub start_minimized: bool,
    #[serde(default = "default_true")]
    pub selection_popup_enabled: bool,
    #[serde(default)]
    pub close_behavior: CloseBehavior,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            schema_version: GENERAL_SETTINGS_SCHEMA_VERSION,
            theme: ThemePreference::System,
            overlay_effect: OverlayEffect::Frosted,
            reduce_motion: false,
            start_on_login: false,
            start_minimized: true,
            selection_popup_enabled: true,
            close_behavior: CloseBehavior::Background,
        }
    }
}

impl GeneralSettings {
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema_version != GENERAL_SETTINGS_SCHEMA_VERSION {
            return Err(DomainError::UnsupportedModelVersion {
                model: "general_settings",
                found: self.schema_version,
                supported: GENERAL_SETTINGS_SCHEMA_VERSION,
            });
        }
        Ok(())
    }
}

/// Non-secret AI configuration. API keys and other credentials deliberately do
/// not belong in this JSON-serializable model and are persisted separately.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiSettings {
    #[serde(default = "ai_settings_schema_version")]
    pub schema_version: u32,
    pub enabled: bool,
    /// When enabled, outbound note text is deterministically redacted in
    /// memory before it is serialized into an AI request.
    #[serde(default)]
    pub privacy_mode: bool,
    pub provider: AiProviderSettings,
    /// Optional and independent from the text-generation provider. Older v1
    /// JSON may still carry embedding fields inside `provider`; callers should
    /// use `effective_embedding` to read either representation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding: Option<EmbeddingProviderSettings>,
    #[serde(default)]
    pub request: AiRequestSettings,
    #[serde(default)]
    pub retrieval: RetrievalSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiProviderSettings {
    /// A stable adapter name such as `openai_compatible` or `ollama`.
    pub kind: String,
    pub base_url: String,
    pub chat_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_dimensions: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingProviderSettings {
    pub kind: String,
    pub base_url: String,
    pub model: String,
    pub dimensions: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiRequestSettings {
    pub timeout_seconds: u64,
    pub temperature: f32,
    /// Optional application-specific HTTP(S) proxy. When omitted, the client
    /// follows the operating system proxy configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
}

impl Default for AiRequestSettings {
    fn default() -> Self {
        Self {
            timeout_seconds: 60,
            temperature: 0.2,
            proxy_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalSettings {
    pub max_fragments: usize,
    /// sqlite-vec cosine distance; 0 is identical and 2 is opposite.
    pub max_cosine_distance: f32,
}

impl Default for RetrievalSettings {
    fn default() -> Self {
        Self {
            max_fragments: 8,
            max_cosine_distance: 0.35,
        }
    }
}

impl AiSettings {
    pub fn effective_embedding(&self) -> Option<EmbeddingProviderSettings> {
        self.embedding.clone().or_else(|| {
            Some(EmbeddingProviderSettings {
                kind: self.provider.kind.clone(),
                base_url: self.provider.base_url.clone(),
                model: self.provider.embedding_model.clone()?,
                dimensions: self.provider.embedding_dimensions?,
            })
        })
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema_version != AI_SETTINGS_SCHEMA_VERSION {
            return Err(DomainError::UnsupportedModelVersion {
                model: "ai_settings",
                found: self.schema_version,
                supported: AI_SETTINGS_SCHEMA_VERSION,
            });
        }

        validate_required("provider.kind", self.provider.kind.trim(), 64)?;
        if self.provider.kind.trim() != "openai_compatible" {
            return Err(DomainError::InvalidValue {
                field: "provider.kind",
                reason: "must be openai_compatible",
            });
        }
        validate_required("provider.base_url", self.provider.base_url.trim(), 2_048)?;
        if !is_safe_provider_url(self.provider.base_url.trim()) {
            return Err(DomainError::InvalidValue {
                field: "provider.base_url",
                reason: "must be HTTPS, or HTTP on localhost, without credentials, query or fragment",
            });
        }
        validate_required("provider.chat_model", self.provider.chat_model.trim(), 200)?;
        if self.embedding.is_some()
            && (self.provider.embedding_model.is_some()
                || self.provider.embedding_dimensions.is_some())
        {
            return Err(DomainError::InvalidValue {
                field: "embedding",
                reason: "must not be combined with legacy provider embedding fields",
            });
        }
        if self.provider.embedding_model.is_some() != self.provider.embedding_dimensions.is_some() {
            return Err(DomainError::InvalidValue {
                field: "provider.embedding_model",
                reason: "and provider.embedding_dimensions must either both be set or both be omitted",
            });
        }
        if let Some(embedding) = self.effective_embedding() {
            validate_required("embedding.kind", embedding.kind.trim(), 64)?;
            if embedding.kind.trim() != "openai_compatible" {
                return Err(DomainError::InvalidValue {
                    field: "embedding.kind",
                    reason: "must be openai_compatible",
                });
            }
            validate_required("embedding.base_url", embedding.base_url.trim(), 2_048)?;
            if !is_safe_provider_url(embedding.base_url.trim()) {
                return Err(DomainError::InvalidValue {
                    field: "embedding.base_url",
                    reason: "must be HTTPS, or HTTP on localhost, without credentials, query or fragment",
                });
            }
            validate_required("embedding.model", embedding.model.trim(), 200)?;
            if !(1..=65_536).contains(&embedding.dimensions) {
                return Err(DomainError::InvalidValue {
                    field: "embedding.dimensions",
                    reason: "must be between 1 and 65536",
                });
            }
        }
        if !(1..=600).contains(&self.request.timeout_seconds) {
            return Err(DomainError::InvalidValue {
                field: "request.timeout_seconds",
                reason: "must be between 1 and 600",
            });
        }
        if !self.request.temperature.is_finite() || !(0.0..=2.0).contains(&self.request.temperature)
        {
            return Err(DomainError::InvalidValue {
                field: "request.temperature",
                reason: "must be finite and between 0 and 2",
            });
        }
        if let Some(proxy_url) = self.request.proxy_url.as_deref()
            && !proxy_url.trim().is_empty()
            && !is_safe_proxy_url(proxy_url.trim())
        {
            return Err(DomainError::InvalidValue {
                field: "request.proxy_url",
                reason: "must be HTTP(S), without credentials, query or fragment",
            });
        }
        if !(1..=16).contains(&self.retrieval.max_fragments) {
            return Err(DomainError::InvalidValue {
                field: "retrieval.max_fragments",
                reason: "must be between 1 and 16",
            });
        }
        if !self.retrieval.max_cosine_distance.is_finite()
            || !(0.0..=2.0).contains(&self.retrieval.max_cosine_distance)
        {
            return Err(DomainError::InvalidValue {
                field: "retrieval.max_cosine_distance",
                reason: "must be finite and between 0 and 2",
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgePlan {
    #[serde(default = "knowledge_plan_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub roots: Vec<KnowledgeNode>,
}

impl Default for KnowledgePlan {
    fn default() -> Self {
        Self {
            schema_version: KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeNode {
    pub id: Uuid,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Multiple notes may be grouped beneath the same title.
    #[serde(default)]
    pub record_ids: Vec<Uuid>,
    #[serde(default)]
    pub children: Vec<KnowledgeNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePlacement {
    /// Root-to-leaf node IDs. The final ID must equal `node_id`.
    pub path: Vec<Uuid>,
    pub node_id: Uuid,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPlanningResult {
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_document: Option<ContentDocument>,
    pub placement: NotePlacement,
    pub plan: KnowledgePlan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuredKnowledgeRecord {
    pub id: Uuid,
    pub source_note_id: Uuid,
    pub title: String,
    pub content: String,
    pub record_type: String,
    #[serde(default)]
    pub fields: serde_json::Value,
    #[serde(default)]
    pub tags: Vec<String>,
    pub placement: NotePlacement,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeReplanResult {
    pub plan: KnowledgePlan,
    pub records: Vec<StructuredKnowledgeRecord>,
}

impl KnowledgePlan {
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema_version != KNOWLEDGE_PLAN_SCHEMA_VERSION {
            return Err(DomainError::UnsupportedModelVersion {
                model: "knowledge_plan",
                found: self.schema_version,
                supported: KNOWLEDGE_PLAN_SCHEMA_VERSION,
            });
        }

        let mut state = PlanValidationState::default();
        validate_nodes(&self.roots, 1, &mut state)
    }

    pub fn validate_placement(
        &self,
        note_id: Uuid,
        placement: &NotePlacement,
    ) -> Result<(), DomainError> {
        placement.validate()?;
        let mut level = self.roots.as_slice();
        let mut selected = None;

        for node_id in &placement.path {
            let node =
                level
                    .iter()
                    .find(|node| node.id == *node_id)
                    .ok_or(DomainError::InvalidValue {
                        field: "placement.path",
                        reason: "does not identify a node chain in the knowledge plan",
                    })?;
            selected = Some(node);
            level = node.children.as_slice();
        }

        let selected = selected.ok_or(DomainError::InvalidValue {
            field: "placement.path",
            reason: "must not be empty",
        })?;
        if !selected.record_ids.contains(&note_id) {
            return Err(DomainError::InvalidValue {
                field: "placement.node_id",
                reason: "target node must reference the note",
            });
        }
        Ok(())
    }

    pub fn remove_record(&mut self, note_id: Uuid) {
        remove_record_from_nodes(&mut self.roots, note_id);
    }

    /// Detaches a batch before replanning and removes branches that no longer
    /// contain records. Existing branches with unselected records are kept.
    pub fn remove_records_and_prune(&mut self, note_ids: &HashSet<Uuid>) {
        remove_records_and_prune_nodes(&mut self.roots, note_ids);
    }
}

impl NotePlacement {
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.path.is_empty() || self.path.last() != Some(&self.node_id) {
            return Err(DomainError::InvalidValue {
                field: "placement.path",
                reason: "must be non-empty and end with placement.node_id",
            });
        }
        if self.path.len() > MAX_KNOWLEDGE_DEPTH {
            return Err(DomainError::InvalidValue {
                field: "placement.path",
                reason: "exceeds the maximum knowledge depth",
            });
        }
        let mut unique_ids = HashSet::new();
        if self.path.iter().any(|id| !unique_ids.insert(*id)) {
            return Err(DomainError::InvalidValue {
                field: "placement.path",
                reason: "must not contain a cycle",
            });
        }
        if let Some(reason) = &self.reason {
            validate_length("placement.reason", reason, MAX_PLACEMENT_REASON_CHARS)?;
        }
        Ok(())
    }
}

impl AiPlanningResult {
    pub fn validate_for(&self, note_id: Uuid) -> Result<(), DomainError> {
        validate_required("summary", self.summary.trim(), MAX_AI_SUMMARY_CHARS)?;
        if self.tags.len() > MAX_AI_TAGS {
            return Err(DomainError::InvalidValue {
                field: "tags",
                reason: "contains too many tags",
            });
        }
        let mut normalized_tags = HashSet::new();
        for tag in &self.tags {
            validate_required("tags[]", tag.trim(), MAX_AI_TAG_CHARS)?;
            if !normalized_tags.insert(tag.trim().to_lowercase()) {
                return Err(DomainError::InvalidValue {
                    field: "tags",
                    reason: "contains duplicate tags",
                });
            }
        }
        if self.content_text.is_some() != self.content_document.is_some() {
            return Err(DomainError::InvalidValue {
                field: "content_document",
                reason: "must be provided together with content_text",
            });
        }
        if let Some(content_text) = &self.content_text {
            validate_required("content_text", content_text.trim(), MAX_ORIGINAL_TEXT_CHARS)?;
            validate_length("content_text", content_text, MAX_ORIGINAL_TEXT_CHARS)?;
        }
        if let (Some(content_text), Some(document)) = (&self.content_text, &self.content_document)
            && document.plain_text_projection()? != *content_text
        {
            return Err(DomainError::InvalidValue {
                field: "content_text",
                reason: "must exactly match the content_document plain-text projection",
            });
        }
        self.plan.validate()?;
        self.plan.validate_placement(note_id, &self.placement)
    }
}

impl KnowledgeReplanResult {
    pub fn validate_for(&self, note_ids: &[Uuid]) -> Result<(), DomainError> {
        if note_ids.is_empty() || note_ids.len() > MAX_BATCH_REPLAN_NOTES {
            return Err(DomainError::InvalidValue {
                field: "knowledge_replan.note_ids",
                reason: "must contain between 1 and 40 records",
            });
        }

        let expected = note_ids.iter().copied().collect::<HashSet<_>>();
        if expected.len() != note_ids.len() {
            return Err(DomainError::InvalidValue {
                field: "knowledge_replan.note_ids",
                reason: "must not contain duplicates",
            });
        }
        if self.records.is_empty() || self.records.len() > MAX_STRUCTURED_RECORDS {
            return Err(DomainError::InvalidValue {
                field: "knowledge_replan.records",
                reason: "must contain between 1 and 160 structured records",
            });
        }

        self.plan.validate()?;
        let mut covered_notes = HashSet::new();
        let mut record_ids = HashSet::new();
        let mut records_per_note = std::collections::HashMap::<Uuid, usize>::new();
        for record in &self.records {
            if !expected.contains(&record.source_note_id) || !record_ids.insert(record.id) {
                return Err(DomainError::InvalidValue {
                    field: "knowledge_replan.records",
                    reason: "contains an unknown source note or duplicate record id",
                });
            }
            let count = records_per_note.entry(record.source_note_id).or_default();
            *count += 1;
            if *count > MAX_STRUCTURED_RECORDS_PER_NOTE {
                return Err(DomainError::InvalidValue {
                    field: "knowledge_replan.records",
                    reason: "contains more than 12 records for one source note",
                });
            }
            covered_notes.insert(record.source_note_id);
            record.validate()?;
            self.plan.validate_placement(record.id, &record.placement)?;
        }
        if covered_notes != expected {
            return Err(DomainError::InvalidValue {
                field: "knowledge_replan.records",
                reason: "does not produce at least one record for every source note",
            });
        }
        Ok(())
    }
}

impl StructuredKnowledgeRecord {
    pub fn validate(&self) -> Result<(), DomainError> {
        validate_required(
            "structured_record.title",
            self.title.trim(),
            MAX_STRUCTURED_TITLE_CHARS,
        )?;
        validate_required(
            "structured_record.content",
            self.content.trim(),
            MAX_STRUCTURED_CONTENT_CHARS,
        )?;
        validate_machine_identifier(
            "structured_record.record_type",
            self.record_type.trim(),
            MAX_STRUCTURED_TYPE_CHARS,
        )?;
        if self.tags.len() > MAX_STRUCTURED_TAGS {
            return Err(DomainError::InvalidValue {
                field: "structured_record.tags",
                reason: "contains too many tags",
            });
        }
        let mut tags = HashSet::new();
        for tag in &self.tags {
            validate_required("structured_record.tags[]", tag.trim(), MAX_AI_TAG_CHARS)?;
            if !tags.insert(tag.trim().to_lowercase()) {
                return Err(DomainError::InvalidValue {
                    field: "structured_record.tags",
                    reason: "contains duplicate tags",
                });
            }
        }
        validate_structured_fields(&self.fields)?;
        self.placement.validate()
    }
}

#[derive(Default)]
struct PlanValidationState {
    node_ids: HashSet<Uuid>,
    record_ids: HashSet<Uuid>,
    node_count: usize,
}

fn validate_nodes(
    nodes: &[KnowledgeNode],
    depth: usize,
    state: &mut PlanValidationState,
) -> Result<(), DomainError> {
    if depth > MAX_KNOWLEDGE_DEPTH {
        return Err(DomainError::InvalidValue {
            field: "knowledge_plan.roots",
            reason: "exceeds the maximum nesting depth",
        });
    }

    let mut sibling_titles = HashSet::new();
    for node in nodes {
        state.node_count += 1;
        if state.node_count > MAX_KNOWLEDGE_NODES {
            return Err(DomainError::InvalidValue {
                field: "knowledge_plan.roots",
                reason: "contains too many nodes",
            });
        }
        if !state.node_ids.insert(node.id) {
            return Err(DomainError::DuplicateKnowledgeNode(node.id));
        }
        validate_required(
            "knowledge_node.title",
            node.title.trim(),
            MAX_NODE_TITLE_CHARS,
        )?;
        if !sibling_titles.insert(node.title.trim().to_lowercase()) {
            return Err(DomainError::DuplicateSiblingTitle(node.title.clone()));
        }
        if let Some(description) = &node.description {
            validate_length(
                "knowledge_node.description",
                description,
                MAX_NODE_DESCRIPTION_CHARS,
            )?;
        }
        for record_id in &node.record_ids {
            if !state.record_ids.insert(*record_id) {
                return Err(DomainError::DuplicateRecordReference(*record_id));
            }
        }
        if !node.children.is_empty() {
            validate_nodes(&node.children, depth + 1, state)?;
        }
    }
    Ok(())
}

fn remove_record_from_nodes(nodes: &mut [KnowledgeNode], note_id: Uuid) {
    for node in nodes {
        node.record_ids.retain(|candidate| *candidate != note_id);
        remove_record_from_nodes(&mut node.children, note_id);
    }
}

fn remove_records_and_prune_nodes(nodes: &mut Vec<KnowledgeNode>, note_ids: &HashSet<Uuid>) {
    for node in nodes.iter_mut() {
        node.record_ids
            .retain(|record_id| !note_ids.contains(record_id));
        remove_records_and_prune_nodes(&mut node.children, note_ids);
    }
    nodes.retain(|node| !node.record_ids.is_empty() || !node.children.is_empty());
}

const fn ai_settings_schema_version() -> u32 {
    AI_SETTINGS_SCHEMA_VERSION
}

const fn general_settings_schema_version() -> u32 {
    GENERAL_SETTINGS_SCHEMA_VERSION
}

const fn default_true() -> bool {
    true
}

const fn knowledge_plan_schema_version() -> u32 {
    KNOWLEDGE_PLAN_SCHEMA_VERSION
}

const fn content_document_schema_version() -> u32 {
    CONTENT_DOCUMENT_SCHEMA_VERSION
}

fn content_document_engine() -> String {
    "shiyong_blocks".to_owned()
}

fn is_safe_provider_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

fn is_safe_proxy_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.scheme(), "http" | "https")
}

impl CreateNoteInput {
    pub fn into_note(self) -> Result<Note, DomainError> {
        let (original_text, purpose) = validate_content(self.original_text, self.purpose)?;
        let content_text = self.content_text.unwrap_or_else(|| original_text.clone());
        validate_required("content_text", content_text.trim(), MAX_ORIGINAL_TEXT_CHARS)?;
        validate_length("content_text", &content_text, MAX_ORIGINAL_TEXT_CHARS)?;
        if let Some(document) = &self.content_document
            && document.plain_text_projection()? != content_text
        {
            return Err(DomainError::InvalidValue {
                field: "content_text",
                reason: "must exactly match the content_document plain-text projection",
            });
        }

        let now = Utc::now();
        Ok(Note {
            id: Uuid::new_v4(),
            original_text,
            content_text,
            content_document: self.content_document,
            purpose,
            ai_summary: None,
            ai_tags: Vec::new(),
            ai_status: AiStatus::NotConfigured,
            ai_error_code: None,
            ai_error_stage: None,
            placement: None,
            source: NoteSource {
                app: normalize_optional(self.source_app),
                title: normalize_optional(self.source_title),
                url: normalize_optional(self.source_url),
            },
            created_at: now,
            updated_at: now,
        })
    }
}

impl CreateAssetNoteInput {
    pub fn into_note(self) -> Result<Note, DomainError> {
        if self.asset_ids.is_empty() {
            return Err(DomainError::Required("asset_ids"));
        }
        if self.asset_ids.len() > 20 {
            return Err(DomainError::InvalidValue {
                field: "asset_ids",
                reason: "must contain at most 20 assets",
            });
        }
        let purpose = self.purpose.trim().to_owned();
        validate_required("purpose", &purpose, MAX_PURPOSE_CHARS)?;
        let now = Utc::now();
        Ok(Note {
            id: Uuid::new_v4(),
            original_text: String::new(),
            content_text: String::new(),
            content_document: None,
            purpose,
            ai_summary: None,
            ai_tags: Vec::new(),
            ai_status: AiStatus::NotConfigured,
            ai_error_code: None,
            ai_error_stage: None,
            placement: None,
            source: NoteSource {
                app: normalize_optional(self.source_app),
                title: normalize_optional(self.source_title),
                url: normalize_optional(self.source_url),
            },
            created_at: now,
            updated_at: now,
        })
    }
}

/// Validates the only AI failure metadata that may be persisted with a note.
///
/// These values are deliberately limited to short machine identifiers. Human
/// messages, provider response bodies, note text, and credentials must never
/// be passed through this API.
pub fn validate_ai_failure_identifiers(stage: &str, code: &str) -> Result<(), DomainError> {
    validate_ai_failure_identifier("ai_error_stage", stage)?;
    validate_ai_failure_identifier("ai_error_code", code)
}

fn validate_ai_failure_identifier(field: &'static str, value: &str) -> Result<(), DomainError> {
    validate_required(field, value, MAX_AI_FAILURE_IDENTIFIER_CHARS)?;
    if value != value.trim()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
    {
        return Err(DomainError::InvalidValue {
            field,
            reason: "must be a lowercase ASCII identifier containing only letters, digits, '_' or '-'",
        });
    }
    Ok(())
}

fn validate_machine_identifier(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), DomainError> {
    validate_required(field, value, max)?;
    if value != value.trim()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
    {
        return Err(DomainError::InvalidValue {
            field,
            reason: "must be a lowercase ASCII identifier containing only letters, digits, '_' or '-'",
        });
    }
    Ok(())
}

fn validate_structured_fields(value: &serde_json::Value) -> Result<(), DomainError> {
    if !value.is_object() {
        return Err(DomainError::InvalidValue {
            field: "structured_record.fields",
            reason: "must be a JSON object",
        });
    }
    let mut nodes = 0usize;
    validate_structured_value(value, 1, &mut nodes)
}

fn validate_structured_value(
    value: &serde_json::Value,
    depth: usize,
    nodes: &mut usize,
) -> Result<(), DomainError> {
    *nodes = nodes.saturating_add(1);
    if depth > MAX_STRUCTURED_FIELDS_DEPTH || *nodes > MAX_STRUCTURED_FIELDS_NODES {
        return Err(DomainError::InvalidValue {
            field: "structured_record.fields",
            reason: "exceeds the JSON depth or size limit",
        });
    }
    match value {
        serde_json::Value::Object(object) => {
            for (key, child) in object {
                validate_required(
                    "structured_record.fields.key",
                    key.trim(),
                    MAX_STRUCTURED_FIELD_KEY_CHARS,
                )?;
                validate_structured_value(child, depth + 1, nodes)?;
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                validate_structured_value(child, depth + 1, nodes)?;
            }
        }
        serde_json::Value::String(text) => validate_length(
            "structured_record.fields.value",
            text,
            MAX_STRUCTURED_FIELD_STRING_CHARS,
        )?,
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
    Ok(())
}

impl UpdateNoteInput {
    pub fn into_parts(self) -> Result<(String, String, Option<ContentDocument>), DomainError> {
        validate_required(
            "content_text",
            self.content_text.trim(),
            MAX_ORIGINAL_TEXT_CHARS,
        )?;
        validate_length("content_text", &self.content_text, MAX_ORIGINAL_TEXT_CHARS)?;
        let purpose = self.purpose.trim().to_owned();
        validate_required("purpose", &purpose, MAX_PURPOSE_CHARS)?;
        if let Some(document) = &self.content_document {
            document.validate()?;
            if document.plain_text_projection()? != self.content_text {
                return Err(DomainError::InvalidValue {
                    field: "content_text",
                    reason: "must exactly match the content_document plain-text projection",
                });
            }
        }
        Ok((self.content_text, purpose, self.content_document))
    }
}

impl UpdateNoteWithAssetsInput {
    pub fn into_parts(
        self,
    ) -> Result<(String, String, Option<ContentDocument>, Vec<Uuid>), DomainError> {
        if self.asset_ids.len() > 20 {
            return Err(DomainError::InvalidValue {
                field: "asset_ids",
                reason: "must contain at most 20 assets",
            });
        }
        if self.content_text.trim().is_empty() && self.asset_ids.is_empty() {
            return Err(DomainError::Required("content_text_or_assets"));
        }
        validate_length("content_text", &self.content_text, MAX_ORIGINAL_TEXT_CHARS)?;
        let purpose = self.purpose.trim().to_owned();
        validate_required("purpose", &purpose, MAX_PURPOSE_CHARS)?;
        if let Some(document) = &self.content_document {
            document.validate()?;
            if document.plain_text_projection()? != self.content_text {
                return Err(DomainError::InvalidValue {
                    field: "content_text",
                    reason: "must exactly match the content_document plain-text projection",
                });
            }
        }
        Ok((
            self.content_text,
            purpose,
            self.content_document,
            self.asset_ids,
        ))
    }
}

impl CheckpointNoteInput {
    pub fn into_parts(self) -> Result<(String, String, Option<ContentDocument>), DomainError> {
        validate_required(
            "content_text",
            self.content_text.trim(),
            MAX_ORIGINAL_TEXT_CHARS,
        )?;
        validate_length("content_text", &self.content_text, MAX_ORIGINAL_TEXT_CHARS)?;
        let purpose = self.purpose.trim().to_owned();
        validate_required("purpose", &purpose, MAX_PURPOSE_CHARS)?;
        if let Some(document) = &self.content_document {
            document.validate()?;
            if document.plain_text_projection()? != self.content_text {
                return Err(DomainError::InvalidValue {
                    field: "content_text",
                    reason: "must exactly match the content_document plain-text projection",
                });
            }
        }
        Ok((self.content_text, purpose, self.content_document))
    }
}

impl Note {
    pub fn effective_text(&self) -> &str {
        if self.content_text.is_empty() {
            &self.original_text
        } else {
            &self.content_text
        }
    }
}

fn validate_content(
    original_text: String,
    purpose: String,
) -> Result<(String, String), DomainError> {
    let purpose = purpose.trim().to_owned();
    validate_required(
        "original_text",
        original_text.trim(),
        MAX_ORIGINAL_TEXT_CHARS,
    )?;
    validate_length("original_text", &original_text, MAX_ORIGINAL_TEXT_CHARS)?;
    validate_required("purpose", &purpose, MAX_PURPOSE_CHARS)?;
    Ok((original_text, purpose))
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn validate_required(field: &'static str, value: &str, max: usize) -> Result<(), DomainError> {
    if value.is_empty() {
        return Err(DomainError::Required(field));
    }
    validate_length(field, value, max)
}

fn validate_length(field: &'static str, value: &str, max: usize) -> Result<(), DomainError> {
    let length = value.chars().count();
    if length > max {
        return Err(DomainError::TooLong { field, max });
    }
    Ok(())
}

fn validate_content_blocks(blocks: &[serde_json::Value]) -> Result<(), DomainError> {
    if blocks.is_empty() || blocks.len() > MAX_CONTENT_BLOCKS {
        return Err(DomainError::InvalidValue {
            field: "content_document.document.blocks",
            reason: "must contain between 1 and 10000 blocks",
        });
    }
    for block in blocks {
        let object = block.as_object().ok_or(DomainError::InvalidValue {
            field: "content_document.document.blocks[]",
            reason: "must be a JSON object",
        })?;
        let block_type = object
            .get("type")
            .and_then(serde_json::Value::as_str)
            .ok_or(DomainError::InvalidValue {
                field: "content_document.document.blocks[].type",
                reason: "must be a string",
            })?;
        match block_type {
            "paragraph" | "quote" => validate_text_block(object, &["type", "text", "runs"])?,
            "heading" => {
                validate_text_block(object, &["type", "text", "runs", "level"])?;
                if !matches!(
                    object.get("level").and_then(serde_json::Value::as_u64),
                    Some(2 | 3)
                ) {
                    return Err(DomainError::InvalidValue {
                        field: "content_document.document.blocks[].level",
                        reason: "must be 2 or 3",
                    });
                }
            }
            "bullet_list" | "ordered_list" => {
                ensure_only_keys(object, &["type", "items"])?;
                validate_string_array(
                    object.get("items"),
                    "content_document.document.blocks[].items",
                )?;
            }
            "table" => validate_table_block(object)?,
            "code" => {
                ensure_only_keys(object, &["type", "language", "text"])?;
                require_string(
                    object.get("language"),
                    "content_document.document.blocks[].language",
                )?;
                require_string(
                    object.get("text"),
                    "content_document.document.blocks[].text",
                )?;
            }
            _ => {
                return Err(DomainError::InvalidValue {
                    field: "content_document.document.blocks[].type",
                    reason: "is not a supported shiyong_blocks type",
                });
            }
        }
    }
    Ok(())
}

fn validate_text_block(
    object: &serde_json::Map<String, serde_json::Value>,
    allowed_keys: &[&str],
) -> Result<(), DomainError> {
    ensure_only_keys(object, allowed_keys)?;
    let text = require_string(
        object.get("text"),
        "content_document.document.blocks[].text",
    )?;
    let Some(runs_value) = object.get("runs") else {
        return Ok(());
    };
    let runs = runs_value.as_array().ok_or(DomainError::InvalidValue {
        field: "content_document.document.blocks[].runs",
        reason: "must be an array",
    })?;
    if runs.is_empty() || runs.len() > MAX_INLINE_RUNS_PER_BLOCK {
        return Err(DomainError::InvalidValue {
            field: "content_document.document.blocks[].runs",
            reason: "must contain between 1 and 10000 runs",
        });
    }
    let mut projected = String::new();
    for run in runs {
        let run = run.as_object().ok_or(DomainError::InvalidValue {
            field: "content_document.document.blocks[].runs[]",
            reason: "must be a JSON object",
        })?;
        ensure_only_keys(run, &["text", "marks"])?;
        let run_text = require_string(
            run.get("text"),
            "content_document.document.blocks[].runs[].text",
        )?;
        if run_text.is_empty() {
            return Err(DomainError::InvalidValue {
                field: "content_document.document.blocks[].runs[].text",
                reason: "must not be empty",
            });
        }
        projected.push_str(run_text);
        if let Some(marks) = run.get("marks") {
            let marks = marks.as_array().ok_or(DomainError::InvalidValue {
                field: "content_document.document.blocks[].runs[].marks",
                reason: "must be an array",
            })?;
            let mut unique = HashSet::new();
            for mark in marks {
                let mark = mark.as_str().ok_or(DomainError::InvalidValue {
                    field: "content_document.document.blocks[].runs[].marks[]",
                    reason: "must be a string",
                })?;
                if !matches!(mark, "bold" | "italic" | "underline" | "strike" | "code")
                    || !unique.insert(mark)
                {
                    return Err(DomainError::InvalidValue {
                        field: "content_document.document.blocks[].runs[].marks[]",
                        reason: "must contain unique supported inline marks",
                    });
                }
            }
        }
    }
    if projected != text {
        return Err(DomainError::InvalidValue {
            field: "content_document.document.blocks[].runs",
            reason: "must concatenate exactly to the block text",
        });
    }
    Ok(())
}

fn validate_table_block(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), DomainError> {
    ensure_only_keys(object, &["type", "columns", "rows"])?;
    let columns = validate_string_array(
        object.get("columns"),
        "content_document.document.blocks[].columns",
    )?;
    let rows = object
        .get("rows")
        .and_then(serde_json::Value::as_array)
        .ok_or(DomainError::InvalidValue {
            field: "content_document.document.blocks[].rows",
            reason: "must be an array",
        })?;
    let width = if columns.is_empty() {
        rows.first()
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len)
    } else {
        columns.len()
    };
    if width == 0 {
        return Err(DomainError::InvalidValue {
            field: "content_document.document.blocks[].columns",
            reason: "or the first row must define at least one column",
        });
    }
    for row in rows {
        let row = row.as_array().ok_or(DomainError::InvalidValue {
            field: "content_document.document.blocks[].rows[]",
            reason: "must be an array",
        })?;
        if row.len() != width || row.iter().any(|cell| !cell.is_string()) {
            return Err(DomainError::InvalidValue {
                field: "content_document.document.blocks[].rows[]",
                reason: "must contain strings matching the table width",
            });
        }
    }
    Ok(())
}

fn ensure_only_keys(
    object: &serde_json::Map<String, serde_json::Value>,
    allowed: &[&str],
) -> Result<(), DomainError> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(DomainError::InvalidValue {
            field: "content_document.document.blocks[]",
            reason: "contains an unsupported field",
        });
    }
    Ok(())
}

fn require_string<'a>(
    value: Option<&'a serde_json::Value>,
    field: &'static str,
) -> Result<&'a str, DomainError> {
    value
        .and_then(serde_json::Value::as_str)
        .ok_or(DomainError::InvalidValue {
            field,
            reason: "must be a string",
        })
}

fn validate_string_array<'a>(
    value: Option<&'a serde_json::Value>,
    field: &'static str,
) -> Result<&'a Vec<serde_json::Value>, DomainError> {
    let values = value
        .and_then(serde_json::Value::as_array)
        .ok_or(DomainError::InvalidValue {
            field,
            reason: "must be an array",
        })?;
    if values.iter().any(|value| !value.is_string()) {
        return Err(DomainError::InvalidValue {
            field,
            reason: "must contain only strings",
        });
    }
    Ok(values)
}

fn content_block_plain_text(block: &serde_json::Value) -> Option<String> {
    let object = block.as_object()?;
    match object.get("type")?.as_str()? {
        "paragraph" | "heading" | "quote" | "code" => {
            object.get("text")?.as_str().map(str::to_owned)
        }
        "bullet_list" => Some(
            object
                .get("items")?
                .as_array()?
                .iter()
                .filter_map(serde_json::Value::as_str)
                .filter(|item| !item.is_empty())
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        "ordered_list" => Some(
            object
                .get("items")?
                .as_array()?
                .iter()
                .filter_map(serde_json::Value::as_str)
                .filter(|item| !item.is_empty())
                .enumerate()
                .map(|(index, item)| format!("{}. {item}", index + 1))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        "table" => {
            let mut lines = Vec::new();
            let columns = object.get("columns")?.as_array()?;
            if !columns.is_empty() {
                lines.push(
                    columns
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\t"),
                );
            }
            for row in object.get("rows")?.as_array()? {
                lines.push(
                    row.as_array()?
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\t"),
                );
            }
            Some(lines.join("\n"))
        }
        _ => None,
    }
}

#[derive(Debug, Error)]
pub enum DomainError {
    #[error("{0} is required")]
    Required(&'static str),
    #[error("{field} must contain at most {max} characters")]
    TooLong { field: &'static str, max: usize },
    #[error("unknown AI status: {0}")]
    UnknownAiStatus(String),
    #[error("{field} {reason}")]
    InvalidValue {
        field: &'static str,
        reason: &'static str,
    },
    #[error("unsupported {model} version {found}; supported version is {supported}")]
    UnsupportedModelVersion {
        model: &'static str,
        found: u32,
        supported: u32,
    },
    #[error("duplicate knowledge node id: {0}")]
    DuplicateKnowledgeNode(Uuid),
    #[error("duplicate sibling knowledge title: {0}")]
    DuplicateSiblingTitle(String),
    #[error("note {0} is referenced by more than one knowledge node")]
    DuplicateRecordReference(Uuid),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_ai_edit_instruction_uses_safe_formatting_default() {
        assert_eq!(
            effective_ai_edit_instruction(" \r\n ").unwrap(),
            DEFAULT_AI_EDIT_INSTRUCTION
        );
        assert_eq!(
            effective_ai_edit_instruction("  整理成步骤  ").unwrap(),
            "整理成步骤"
        );
    }

    #[test]
    fn checkpoint_requires_document_projection_to_match_working_text() {
        let input = CheckpointNoteInput {
            content_text: "人工保留内容".into(),
            content_document: Some(ContentDocument {
                schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [{"type": "paragraph", "text": "不同内容"}]
                }),
            }),
            purpose: "本地检查点".into(),
        };

        assert!(matches!(
            input.into_parts(),
            Err(DomainError::InvalidValue {
                field: "content_text",
                ..
            })
        ));
    }

    #[test]
    fn preserves_original_text_and_normalizes_metadata() {
        let note = CreateNoteInput {
            original_text: "  SELECT * FROM sales;\n".into(),
            content_text: None,
            content_document: None,
            purpose: "  月报查询  ".into(),
            source_app: Some("  DataGrip  ".into()),
            source_title: None,
            source_url: None,
        }
        .into_note()
        .unwrap();

        assert_eq!(note.original_text, "  SELECT * FROM sales;\n");
        assert_eq!(note.purpose, "月报查询");
        assert_eq!(note.source.app.as_deref(), Some("DataGrip"));
        assert_eq!(note.ai_status, AiStatus::NotConfigured);
    }

    #[test]
    fn asset_note_keeps_text_provenance_empty() {
        let note = CreateAssetNoteInput {
            asset_ids: vec![Uuid::new_v4()],
            purpose: "  保存合同附件  ".into(),
            source_app: Some("  手动录入  ".into()),
            source_title: None,
            source_url: None,
        }
        .into_note()
        .unwrap();

        assert!(note.original_text.is_empty());
        assert!(note.content_text.is_empty());
        assert!(note.content_document.is_none());
        assert_eq!(note.purpose, "保存合同附件");
        assert_eq!(note.source.app.as_deref(), Some("手动录入"));
    }

    #[test]
    fn asset_backed_update_allows_an_empty_text_working_copy() {
        let asset_id = Uuid::new_v4();
        let (_, purpose, document, asset_ids) = UpdateNoteWithAssetsInput {
            content_text: String::new(),
            content_document: None,
            purpose: "  更新附件用途  ".into(),
            asset_ids: vec![asset_id],
        }
        .into_parts()
        .unwrap();

        assert_eq!(purpose, "更新附件用途");
        assert!(document.is_none());
        assert_eq!(asset_ids, vec![asset_id]);
        assert!(matches!(
            UpdateNoteWithAssetsInput {
                content_text: String::new(),
                content_document: None,
                purpose: "用途".into(),
                asset_ids: Vec::new(),
            }
            .into_parts(),
            Err(DomainError::Required("content_text_or_assets"))
        ));
    }

    #[test]
    fn accepts_versioned_ai_block_document_without_rewriting_capture() {
        let note = CreateNoteInput {
            original_text: "  姓名：张三\n销售额：1200\n".into(),
            content_text: Some("姓名：[PRIVATE_NAME_1]\n\n项目\t数值\n销售额\t1200".into()),
            content_document: Some(ContentDocument {
                schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [
                        {"type": "paragraph", "text": "姓名：[PRIVATE_NAME_1]"},
                        {"type": "table", "columns": ["项目", "数值"], "rows": [["销售额", "1200"]]}
                    ]
                }),
            }),
            purpose: "整理销售数据".into(),
            source_app: Some("企业微信".into()),
            source_title: None,
            source_url: None,
        }
        .into_note()
        .unwrap();

        assert_eq!(note.original_text, "  姓名：张三\n销售额：1200\n");
        assert_eq!(
            note.effective_text(),
            "姓名：[PRIVATE_NAME_1]\n\n项目\t数值\n销售额\t1200"
        );
        assert!(note.content_document.is_some());
    }

    #[test]
    fn create_rejects_document_projection_mismatch() {
        let result = CreateNoteInput {
            original_text: "原始内容".into(),
            content_text: Some("搜索文本".into()),
            content_document: Some(ContentDocument {
                schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [{"type": "paragraph", "text": "显示内容"}]
                }),
            }),
            purpose: "验证投影".into(),
            source_app: None,
            source_title: None,
            source_url: None,
        }
        .into_note();

        assert!(matches!(
            result,
            Err(DomainError::InvalidValue {
                field: "content_text",
                ..
            })
        ));
    }

    #[test]
    fn validates_ai_edit_projection_and_supported_block_schema() {
        let result = AiContentEditResult {
            content_text: "操作步骤\n\n1. 打开设置\n2. 保存配置\n\n字段\t说明\n模型\t文本模型"
                .into(),
            content_document: ContentDocument {
                schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [
                        {"type": "heading", "level": 2, "text": "操作步骤"},
                        {"type": "ordered_list", "items": ["打开设置", "保存配置"]},
                        {"type": "table", "columns": ["字段", "说明"], "rows": [["模型", "文本模型"]]}
                    ]
                }),
            },
        };

        result.validate().unwrap();
    }

    #[test]
    fn rejects_ai_edit_projection_mismatch_and_unknown_block_fields() {
        let mismatch = AiContentEditResult {
            content_text: "被篡改的投影".into(),
            content_document: ContentDocument {
                schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [{"type": "paragraph", "text": "真实内容"}]
                }),
            },
        };
        assert!(matches!(
            mismatch.validate(),
            Err(DomainError::InvalidValue {
                field: "content_text",
                ..
            })
        ));

        let unknown = ContentDocument {
            schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
            engine: "shiyong_blocks".into(),
            document: serde_json::json!({
                "blocks": [{"type": "paragraph", "text": "内容", "html": "<script>"}]
            }),
        };
        assert!(unknown.validate().is_err());
    }

    #[test]
    fn inline_runs_must_match_text_and_use_supported_marks() {
        let valid = ContentDocument {
            schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
            engine: "shiyong_blocks".into(),
            document: serde_json::json!({
                "blocks": [{
                    "type": "paragraph",
                    "text": "重点内容",
                    "runs": [
                        {"text": "重点", "marks": ["bold"]},
                        {"text": "内容"}
                    ]
                }]
            }),
        };
        valid.validate().unwrap();

        let invalid = ContentDocument {
            schema_version: CONTENT_DOCUMENT_SCHEMA_VERSION,
            engine: "shiyong_blocks".into(),
            document: serde_json::json!({
                "blocks": [{
                    "type": "paragraph",
                    "text": "重点内容",
                    "runs": [{"text": "不同内容", "marks": ["color"]}]
                }]
            }),
        };
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn rejects_blank_required_fields() {
        let error = CreateNoteInput {
            original_text: "  ".into(),
            content_text: None,
            content_document: None,
            purpose: "用途".into(),
            source_app: None,
            source_title: None,
            source_url: None,
        }
        .into_note()
        .unwrap_err();

        assert!(matches!(error, DomainError::Required("original_text")));
    }

    #[test]
    fn accepts_only_short_machine_identifiers_for_ai_failures() {
        validate_ai_failure_identifiers("planning", "model_not_found").unwrap();

        assert!(matches!(
            validate_ai_failure_identifiers("planning", "Model not found: provider detail"),
            Err(DomainError::InvalidValue {
                field: "ai_error_code",
                ..
            })
        ));
        assert!(matches!(
            validate_ai_failure_identifiers("planning stage", "timeout"),
            Err(DomainError::InvalidValue {
                field: "ai_error_stage",
                ..
            })
        ));
    }

    #[test]
    fn validates_recursive_plan_with_multiple_records_under_one_title() {
        let first_note = Uuid::new_v4();
        let second_note = Uuid::new_v4();
        let root_id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        let plan = KnowledgePlan {
            schema_version: KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![KnowledgeNode {
                id: root_id,
                title: "数据分析".into(),
                description: None,
                record_ids: Vec::new(),
                children: vec![KnowledgeNode {
                    id: child_id,
                    title: "月度销售".into(),
                    description: Some("月报相关公式与查询".into()),
                    record_ids: vec![first_note, second_note],
                    children: Vec::new(),
                }],
            }],
        };
        let placement = NotePlacement {
            path: vec![root_id, child_id],
            node_id: child_id,
            reason: Some("与已有月报记录同类".into()),
        };

        plan.validate().unwrap();
        plan.validate_placement(first_note, &placement).unwrap();
        plan.validate_placement(second_note, &placement).unwrap();
    }

    #[test]
    fn rejects_duplicate_sibling_titles_after_normalization() {
        let plan = KnowledgePlan {
            schema_version: KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![
                KnowledgeNode {
                    id: Uuid::new_v4(),
                    title: "Excel".into(),
                    description: None,
                    record_ids: Vec::new(),
                    children: Vec::new(),
                },
                KnowledgeNode {
                    id: Uuid::new_v4(),
                    title: " excel ".into(),
                    description: None,
                    record_ids: Vec::new(),
                    children: Vec::new(),
                },
            ],
        };

        assert!(matches!(
            plan.validate(),
            Err(DomainError::DuplicateSiblingTitle(_))
        ));
    }

    #[test]
    fn validates_non_secret_ai_settings() {
        let settings = AiSettings {
            schema_version: AI_SETTINGS_SCHEMA_VERSION,
            enabled: true,
            privacy_mode: false,
            provider: AiProviderSettings {
                kind: "openai_compatible".into(),
                base_url: "http://127.0.0.1:11434/v1".into(),
                chat_model: "qwen3".into(),
                embedding_model: None,
                embedding_dimensions: None,
            },
            embedding: Some(EmbeddingProviderSettings {
                kind: "openai_compatible".into(),
                base_url: "http://127.0.0.1:11434/v1".into(),
                model: "bge-m3".into(),
                dimensions: 1_024,
            }),
            request: AiRequestSettings::default(),
            retrieval: RetrievalSettings::default(),
        };

        settings.validate().unwrap();
    }

    #[test]
    fn general_settings_have_safe_deserialization_defaults() {
        let settings: GeneralSettings = serde_json::from_str(
            r#"{
                "schema_version": 1,
                "theme": "dark",
                "start_on_login": true
            }"#,
        )
        .unwrap();

        settings.validate().unwrap();
        assert_eq!(settings.theme, ThemePreference::Dark);
        assert_eq!(settings.overlay_effect, OverlayEffect::Frosted);
        assert!(settings.start_minimized);
        assert!(settings.selection_popup_enabled);
        assert_eq!(settings.close_behavior, CloseBehavior::Background);
    }

    #[test]
    fn validates_text_only_ai_settings_without_embedding() {
        let settings = AiSettings {
            schema_version: AI_SETTINGS_SCHEMA_VERSION,
            enabled: true,
            privacy_mode: false,
            provider: AiProviderSettings {
                kind: "openai_compatible".into(),
                base_url: "https://api.example.com/v1".into(),
                chat_model: "text-only-model".into(),
                embedding_model: None,
                embedding_dimensions: None,
            },
            embedding: None,
            request: AiRequestSettings::default(),
            retrieval: RetrievalSettings::default(),
        };

        settings.validate().unwrap();
        assert!(settings.effective_embedding().is_none());
    }

    #[test]
    fn reads_legacy_v1_embedding_fields_without_requiring_migration() {
        let settings: AiSettings = serde_json::from_str(
            r#"{
                "schema_version": 1,
                "enabled": true,
                "provider": {
                    "kind": "openai_compatible",
                    "base_url": "https://api.example.com/v1",
                    "chat_model": "chat-model",
                    "embedding_model": "legacy-embedding",
                    "embedding_dimensions": 768
                },
                "request": {"timeout_seconds": 60, "temperature": 0.2},
                "retrieval": {"max_fragments": 8, "max_cosine_distance": 0.35}
            }"#,
        )
        .unwrap();

        settings.validate().unwrap();
        let embedding = settings.effective_embedding().unwrap();
        assert_eq!(embedding.model, "legacy-embedding");
        assert_eq!(embedding.dimensions, 768);
    }

    #[test]
    fn rejects_remote_http_and_urls_that_can_hide_credentials() {
        assert!(is_safe_provider_url("https://api.example.com/v1"));
        assert!(is_safe_provider_url("http://localhost:11434/v1"));
        assert!(is_safe_provider_url("http://127.0.0.1:11434/v1"));
        assert!(!is_safe_provider_url("http://api.example.com/v1"));
        assert!(!is_safe_provider_url("https://user:secret@example.com/v1"));
        assert!(!is_safe_provider_url(
            "https://api.example.com/v1?key=secret"
        ));
    }

    #[test]
    fn validates_optional_application_proxy() {
        assert!(is_safe_proxy_url("http://127.0.0.1:7890"));
        assert!(is_safe_proxy_url("https://proxy.example.com:8443"));
        assert!(!is_safe_proxy_url("socks5://127.0.0.1:7890"));
        assert!(!is_safe_proxy_url("http://user:secret@127.0.0.1:7890"));
        assert!(!is_safe_proxy_url("http://127.0.0.1:7890/?token=secret"));
    }
}
