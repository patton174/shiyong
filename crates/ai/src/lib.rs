//! Bounded OpenAI-compatible enrichment for Shiyong notes.
//!
//! This crate deliberately owns no persistence and never asks a model to emit
//! SQL. The model returns a small placement decision; Rust applies that
//! decision to a cloned knowledge plan and validates the complete result using
//! `shiyong-domain` before it can reach storage.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    net::IpAddr,
    time::Duration,
};

use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
pub use shiyong_ai_abi::RetrievedFragment;
use shiyong_ai_abi::{AiContractHarnessFailure, AiContractHarnessReport};
use shiyong_domain::{
    AiContentEditResult, AiPlanningResult, AiSettings, ContentDocument,
    DEFAULT_AI_EDIT_INSTRUCTION, DomainError, KnowledgeNode, KnowledgePlan, KnowledgeReplanResult,
    MAX_BATCH_REPLAN_NOTES, MAX_STRUCTURED_RECORDS, MAX_STRUCTURED_RECORDS_PER_NOTE, Note,
    NotePlacement, StructuredKnowledgeRecord, effective_ai_edit_instruction,
};
use thiserror::Error;
use uuid::Uuid;

const EMBEDDINGS_ENDPOINT: &str = "embeddings";
const CHAT_COMPLETIONS_ENDPOINT: &str = "chat/completions";
const MAX_EMBEDDING_INPUT_CHARS: usize = 16_000;
const MAX_NOTE_CONTEXT_CHARS: usize = 12_000;
const MAX_PURPOSE_CONTEXT_CHARS: usize = 2_000;
const MAX_CONTEXT_FRAGMENTS: usize = 16;
const MAX_FRAGMENT_CHARS: usize = 800;
const MAX_FRAGMENT_SUMMARY_CHARS: usize = 400;
const MAX_PATH_SEGMENTS: usize = 16;
const MAX_PATH_TITLE_CHARS: usize = 200;
const MAX_OUTLINE_NODES: usize = 64;
const MAX_OUTLINE_DESCRIPTION_CHARS: usize = 400;
const MAX_CHAT_OUTPUT_TOKENS: u32 = 1_600;
const MAX_CHAT_RESPONSE_BYTES: usize = 256 * 1_024;
const MAX_EMBEDDING_RESPONSE_BYTES: usize = 4 * 1_024 * 1_024;
const MAX_PROVIDER_ERROR_RESPONSE_BYTES: usize = 8 * 1_024;
const MAX_PROVIDER_ERROR_CLASSIFIER_BYTES: usize = 64;
const MIN_REPLAN_PATH_DEPTH: usize = 2;
const MAX_REPLAN_PATH_DEPTH: usize = 4;
const MAX_REPLAN_TITLE_CHARS: usize = 48;
const MAX_REPLAN_PURPOSE_CHARS: usize = 500;
const MAX_REPLAN_SUMMARY_CHARS: usize = 700;
const MAX_REPLAN_ORIGINAL_CHARS: usize = 120_000;
const MAX_BATCH_REPLAN_ORIGINAL_CHARS: usize = 120_000;
const MAX_REPLAN_TAGS: usize = 8;
const MAX_REPLAN_SOURCE_APP_CHARS: usize = 80;
const MAX_REPLAN_EXISTING_PATHS: usize = 80;
const MAX_BATCH_CHAT_OUTPUT_TOKENS: u32 = 6_000;
const MAX_CONTENT_EDIT_OUTPUT_TOKENS: u32 = 8_000;
const MAX_CONTENT_EDIT_SOURCE_CHARS: usize = 24_000;
const MAX_REPAIR_INPUT_CHARS: usize = 64_000;

const JSON_REPAIR_SYSTEM_PROMPT: &str = r#"
你是拾用的结构化输出修复器。只返回一个 JSON 对象，禁止 Markdown、解释或思考过程。
只修复给定输出的 JSON 语法、字段、类型和约束，不得增加、删减或改写事实。必须原样保留输出中已经出现的每个 [PRIVATE_*] 占位符；不得猜测、补全或恢复占位符所代表的真实值。严格服从 schema_hint；无法确认的可选字段应省略，不得自创字段。
"#;
const PLANNING_SCHEMA_HINT: &str = "planning: summary:string, tags:string[2..5], content_text:string, content_document:shiyong_blocks, placement:use_existing|create_path; no extra fields";
const CONTENT_EDIT_SCHEMA_HINT: &str = "content_edit: content_text:string and content_document:{schema_version:1,engine:shiyong_blocks,document:{blocks:[supported blocks]}}; no extra fields";
const BATCH_REPLAN_SCHEMA_HINT: &str = "batch_replan: {records:[{source_ref,title,content,record_type,fields,tags,path,reason?}]}; no extra fields";

const CONTENT_EDIT_SYSTEM_PROMPT: &str = r#"
你是拾用的知识内容编辑器。只返回一个 JSON 对象，禁止 Markdown、解释、SQL 或数据库操作指令。
任务：根据 edit_intent 和用户指令，把原始捕获和当前整理内容组织为编辑器能够直接呈现的结构化工作知识。相关片段只用于统一术语、格式和边界，不得作为当前资料的新事实来源。
硬性规则：
1. 不得添加原始捕获或当前整理内容中不存在的事实。保留公式、编号、数字、代码、占位符和关键限定条件。
2. 输出固定为 {"content_text":"...","content_document":{"schema_version":1,"engine":"shiyong_blocks","document":{"blocks":[...]}}}，不得增加其他字段。
3. blocks 只允许 paragraph、heading、bullet_list、ordered_list、table、code、quote。
4. paragraph、quote 使用 text；heading 使用 level 2 或 3 和 text；列表使用 items 字符串数组；table 使用 columns 字符串数组和等宽 rows 二维字符串数组；code 使用 language 和 text。禁止 HTML。
5. content_text 必须与 blocks 的纯文本投影完全一致：块之间两个换行；列表分别使用“- ”或“数字. ”；表格单元格用制表符、行用换行连接。
6. 若 privacy_mode=true，[PRIVATE_*] 是本地脱敏占位符。必须原样保留当前资料中的每个占位符，不得猜测、补全或恢复真实值。
7. 若指令与保真规则冲突，以保真规则为准。
8. edit_intent=format_only 时，只能调整分段、标题、列表、表格、代码块和强调层次；不得摘要、删减、扩写、改写措辞或改变信息顺序。
9. format_only 输入包含两个及以上逻辑单元时，必须按语义拆成多个可见 block；步骤使用 ordered_list，平行要点使用 bullet_list，重复字段使用 table，命令或代码使用 code。除非当前内容确实只有一句简短文本，不得把全部内容原样包进单个 paragraph。
10. edit_intent=directed 时执行用户指定方向，但仍须遵守全部保真规则。
"#;

const PLANNING_SYSTEM_PROMPT: &str = r#"
你是拾用的知识归类器。你只能返回一个 JSON 对象，禁止 Markdown、SQL、解释文本或修改数据库的指令。

目标：
1. 生成简洁的 summary、2—5 个可检索 tags，以及忠实于原文的结构化 content_document。不得添加原文没有的事实。
2. content_text 是 content_document 的纯文本投影；content_document 固定为 {"schema_version":1,"engine":"shiyong_blocks","document":{"blocks":[...]}}。blocks 只允许 paragraph、heading、bullet_list、ordered_list、table、code、quote。heading 使用 level 2 或 3；列表使用 items 字符串数组；table 使用 columns 字符串数组和 rows 二维字符串数组；code 使用 language 和 text；其余文本块使用 text。
3. 分类必须是稳定的工作知识体系，而不是照抄当前记录。推荐 2—4 层：工作领域 → 系统或能力 → 资料类型或任务场景。
4. 根标题必须是可容纳多条资料的宽泛领域；禁止使用服务器、数据库实例、文件名、账号、IP、URL、年份或当前记录原句作为标题。
5. 同级标题保持相同粒度；父子标题不得同义重复。标题使用简短名词短语，避免“相关资料”“其他”“信息汇总”等空泛措辞。
6. 涉及账号、密码、Token 或连接信息时，只能归入“访问配置”“凭据管理”等抽象类别，标题不得泄露具体值。
7. 优先复用语义相同且层级合适的已有标题；只有确实没有合适节点时才创建新路径。
8. 使用已有节点时，node_id 必须来自 retrieved_candidates 或 plan_outline。
9. 创建路径时，parent_node_id 只能是上下文中已有节点的 ID，也可为 null 表示根节点；nodes 必须从父级到叶子顺序给出，最终完整路径为 2—4 层。
10. 若 original_text_redacted=true，[PRIVATE_*] 是本地脱敏占位符，必须在 content_text 和 content_document 中原样保留且不得猜测真实值。

仅允许下列两种格式之一：
{"summary":"...","tags":["..."],"content_text":"...","content_document":{"schema_version":1,"engine":"shiyong_blocks","document":{"blocks":[{"type":"paragraph","text":"..."}]}},"placement":{"action":"use_existing","node_id":"UUID","reason":"..."}}
{"summary":"...","tags":["..."],"content_text":"...","content_document":{"schema_version":1,"engine":"shiyong_blocks","document":{"blocks":[{"type":"heading","level":2,"text":"..."},{"type":"table","columns":["..."],"rows":[["..."]] }]}},"placement":{"action":"create_path","parent_node_id":null,"nodes":[{"title":"...","description":"..."}],"reason":"..."}}
"#;

const BATCH_REPLAN_SYSTEM_PROMPT: &str = r#"
你是拾用的知识架构师。你只能返回一个 JSON 对象，禁止 Markdown、解释文本、SQL 或修改数据库的指令。

你会同时看到多条资料的原文、用途、已有摘要、标签和来源应用。请先把每条原文拆成独立、可复用的知识记录，再从全局视角为每条记录生成共享、稳定的分类路径。

硬性规则：
1. 每个 source_ref 必须至少生成 1 条、最多 12 条记录，全部来源合计不得超过 160 条；只在原文确实包含多个独立知识点时拆分，禁止机械地按行切割。所有 source_ref 都必须覆盖，不得增加来源。
2. 每条记录包含简洁 title、可独立理解的 content、英文小写 record_type、2—8 个 tags、可嵌套的 fields JSON 对象和 path。fields 用于公式参数、步骤、环境、前置条件、注意事项等结构；没有结构字段时返回 {}。
3. 每条 path 必须有 2—4 层，顺序为：工作领域 → 系统或能力 → 资料类型或任务场景；信息不足时优先 2—3 层，禁止为了凑层级创建单节点链。
4. 根标题必须是可长期复用的宽泛工作领域，不能是某一服务器、数据库实例、文件、命令、客户、账号或当前记录原句。
5. 标题应是 2—16 个中文字符或简短技术名词；同级保持同一粒度，父子不得同义重复。
6. 不得在标题中出现 IP、URL、账号、密码、Token、密钥、连接串、长数字或其他具体标识。敏感资料只能使用“访问配置”“凭据管理”“权限管理”等抽象类别。
7. 多条记录语义接近时必须共享前缀路径；不要为每条记录单独创建根节点。
8. 优先复用 existing_paths 和 related_context 中语义、层级都合适的路径；related_context 是本地向量或关键词召回的相近资料。旧路径若过于具体或层级错误，不要继续沿用。
9. 禁止“相关资料”“其他”“杂项”“信息汇总”等无意义分类。
10. 若 original_text_redacted=true，原文中的 [PRIVATE_*] 是本地脱敏占位符；必须原样保留，不得猜测、补全或恢复真实值。

输出格式：
{"records":[{"source_ref":"r1","title":"数据库访问参数","content":"连接数据库时需要的参数与注意事项。","record_type":"configuration","fields":{"parameters":{"host":"[PRIVATE_IP_1]","port":5432}},"tags":["数据库","访问配置"],"path":[{"title":"技术运维","description":"系统运行与维护知识"},{"title":"数据库","description":"数据库管理与故障处理"},{"title":"访问配置","description":"连接方式与访问配置"}],"reason":"简短归类原因"}]}
"#;

/// OpenAI-compatible client configured exclusively with non-secret settings.
///
/// Credentials are accepted per call so they are not retained inside a
/// long-lived client or a serializable settings value.
#[derive(Debug, Clone)]
pub struct OpenAiClient {
    settings: AiSettings,
    chat_base_url: Url,
    embedding_base_url: Option<Url>,
    http: Client,
}

impl OpenAiClient {
    pub fn new(settings: AiSettings) -> Result<Self, AiClientError> {
        settings.validate()?;
        if settings.provider.kind.trim() != "openai_compatible" {
            return Err(AiClientError::UnsupportedProvider);
        }

        let chat_base_url = parse_base_url(&settings.provider.base_url)?;
        let embedding_base_url = settings
            .effective_embedding()
            .map(|embedding| parse_base_url(&embedding.base_url))
            .transpose()?;
        let timeout = Duration::from_secs(settings.request.timeout_seconds);
        let connect_timeout = Duration::from_secs(settings.request.timeout_seconds.min(15));
        let mut http_builder = Client::builder()
            .timeout(timeout)
            .connect_timeout(connect_timeout)
            .redirect(reqwest::redirect::Policy::none());
        if let Some(proxy_url) = settings
            .request
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            http_builder = http_builder.proxy(reqwest::Proxy::all(proxy_url)?);
        }
        let http = http_builder.build()?;

        Ok(Self {
            settings,
            chat_base_url,
            embedding_base_url,
            http,
        })
    }

    pub fn settings(&self) -> &AiSettings {
        &self.settings
    }

    /// Creates one embedding and verifies both its shape and numeric values.
    ///
    /// The input sent to the provider is bounded to keep enrichment lightweight
    /// and avoid exceeding common model context limits.
    pub async fn create_embedding(
        &self,
        text: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<f32>, AiClientError> {
        self.ensure_enabled()?;
        if text.trim().is_empty() {
            return Err(AiClientError::EmptyInput);
        }

        let embedding_profile = self
            .settings
            .effective_embedding()
            .ok_or(AiClientError::EmbeddingNotConfigured)?;
        let base_url = self
            .embedding_base_url
            .as_ref()
            .ok_or(AiClientError::EmbeddingNotConfigured)?;
        let endpoint = api_endpoint(base_url, EMBEDDINGS_ENDPOINT)?;
        let outbound_text = prepare_outbound_text(text, self.settings.privacy_mode);
        let request = EmbeddingRequest {
            model: &embedding_profile.model,
            input: truncate_chars(&outbound_text, MAX_EMBEDDING_INPUT_CHARS),
            dimensions: embedding_profile.dimensions,
        };
        let response = with_api_key(self.http.post(endpoint), api_key)
            .json(&request)
            .send()
            .await?;
        let response = require_success(response).await?;
        let mut response: EmbeddingResponse = read_json_limited(
            response,
            MAX_EMBEDDING_RESPONSE_BYTES,
            "embedding response is not valid JSON",
        )
        .await?;
        if response.data.len() != 1 {
            return Err(AiClientError::InvalidResponse(
                "embedding response must contain exactly one item",
            ));
        }

        let embedding = response.data.swap_remove(0).embedding;
        let expected = embedding_profile.dimensions;
        if embedding.len() != expected {
            return Err(AiClientError::EmbeddingDimensions {
                expected,
                actual: embedding.len(),
            });
        }
        if embedding.iter().any(|value| !value.is_finite()) {
            return Err(AiClientError::InvalidResponse(
                "embedding contains a non-finite value",
            ));
        }
        Ok(embedding)
    }

    /// Verifies the text-generation endpoint without requiring Embedding.
    pub async fn test_chat_connection(&self, api_key: Option<&str>) -> Result<(), AiClientError> {
        self.ensure_enabled()?;
        let request = ChatCompletionRequest {
            model: &self.settings.provider.chat_model,
            temperature: 0.0,
            max_tokens: 32,
            response_format: None,
            messages: [
                ChatMessage {
                    role: "system",
                    content: "你是连接测试助手。请简短回复 ok。",
                },
                ChatMessage {
                    role: "user",
                    content: "连接测试",
                },
            ],
        };
        let endpoint = api_endpoint(&self.chat_base_url, CHAT_COMPLETIONS_ENDPOINT)?;
        let response = self.send_chat_request(endpoint, request, api_key).await?;
        let response: ChatCompletionResponse = read_json_limited(
            response,
            MAX_CHAT_RESPONSE_BYTES,
            "chat response is not valid JSON",
        )
        .await?;
        let content =
            first_chat_content(&response, "chat response does not contain message content")?;
        if content.trim().is_empty() {
            return Err(AiClientError::InvalidResponse(
                "chat response does not contain message content",
            ));
        }
        Ok(())
    }

    /// Exercises the provider's structured-output path with synthetic content.
    /// No locally stored note, title, source or retrieval fragment is included.
    pub async fn test_structured_output(&self, api_key: Option<&str>) -> Result<(), AiClientError> {
        self.ensure_enabled()?;
        let user_content = serde_json::json!({
            "contract_test": true,
            "note": {
                "original_text": "步骤一：打开设置。步骤二：保存配置。",
                "original_text_truncated": false,
                "original_text_redacted": false,
                "purpose": "验证结构化输出",
                "purpose_truncated": false
            },
            "retrieved_candidates": [],
            "plan_outline": [],
            "context_limits": {
                "retrieved_candidates_included": 0,
                "retrieved_candidates_available": 0,
                "plan_nodes_included": 0,
                "plan_nodes_available": 0
            },
            "instruction": "这是合成契约测试。placement 必须使用 create_path，并返回两层通用路径。"
        })
        .to_string();
        let request = ChatCompletionRequest {
            model: &self.settings.provider.chat_model,
            temperature: 0.0,
            max_tokens: MAX_CHAT_OUTPUT_TOKENS,
            response_format: Some(ChatResponseFormat::json_object()),
            messages: [
                ChatMessage {
                    role: "system",
                    content: PLANNING_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: &user_content,
                },
            ],
        };
        let endpoint = api_endpoint(&self.chat_base_url, CHAT_COMPLETIONS_ENDPOINT)?;
        let response = self.send_chat_request(endpoint, request, api_key).await?;
        let response: ChatCompletionResponse = read_json_limited(
            response,
            MAX_CHAT_RESPONSE_BYTES,
            "contract-test response is not valid JSON",
        )
        .await?;
        let content = first_chat_content(
            &response,
            "contract-test response does not contain message content",
        )?;
        let plan = KnowledgePlan::default();
        let allowed = HashSet::new();
        match validate_planning_output(Uuid::nil(), &plan, content, &allowed) {
            Ok(_) => Ok(()),
            Err(error) if error.is_repairable_contract() => {
                let repaired = self
                    .repair_contract_output(
                        content,
                        PLANNING_SCHEMA_HINT,
                        MAX_CHAT_OUTPUT_TOKENS,
                        api_key,
                    )
                    .await?;
                validate_planning_output(Uuid::nil(), &plan, &repaired, &allowed).map(|_| ())
            }
            Err(error) => Err(error),
        }
    }

    /// Plans one note using bounded retrieval context and returns a fully
    /// domain-validated result.
    ///
    /// The provider only chooses an existing node or proposes a new title path.
    /// Rust applies the choice to a cloned plan, prevents duplicate sibling
    /// titles, attaches the note, and calls `AiPlanningResult::validate_for`.
    pub async fn plan_note(
        &self,
        note: &Note,
        retrieved: &[RetrievedFragment],
        current_plan: &KnowledgePlan,
        api_key: Option<&str>,
    ) -> Result<AiPlanningResult, AiClientError> {
        self.ensure_enabled()?;
        current_plan.validate()?;

        let context = build_planning_context(note, retrieved, current_plan, &self.settings);
        let allowed_existing_nodes = context
            .plan_outline
            .iter()
            .map(|entry| entry.node_id)
            .chain(
                context
                    .retrieved_candidates
                    .iter()
                    .filter_map(|candidate| candidate.node_id),
            )
            .collect::<HashSet<_>>();
        let user_content = serde_json::to_string(&context)?;
        let request = ChatCompletionRequest {
            model: &self.settings.provider.chat_model,
            temperature: self.settings.request.temperature,
            max_tokens: MAX_CHAT_OUTPUT_TOKENS,
            response_format: Some(ChatResponseFormat::json_object()),
            messages: [
                ChatMessage {
                    role: "system",
                    content: PLANNING_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: &user_content,
                },
            ],
        };

        let endpoint = api_endpoint(&self.chat_base_url, CHAT_COMPLETIONS_ENDPOINT)?;
        let response = self.send_chat_request(endpoint, request, api_key).await?;
        let response: ChatCompletionResponse = read_json_limited(
            response,
            MAX_CHAT_RESPONSE_BYTES,
            "chat response is not valid JSON",
        )
        .await?;
        let content =
            first_chat_content(&response, "chat response does not contain message content")?;
        match validate_planning_output(note.id, current_plan, content, &allowed_existing_nodes) {
            Ok(result) => Ok(result),
            Err(error) if error.is_repairable_contract() => {
                let repaired = self
                    .repair_contract_output(
                        content,
                        PLANNING_SCHEMA_HINT,
                        MAX_CHAT_OUTPUT_TOKENS,
                        api_key,
                    )
                    .await?;
                validate_planning_output(note.id, current_plan, &repaired, &allowed_existing_nodes)
            }
            Err(error) => Err(error),
        }
    }

    /// Produces a validated working-copy preview without mutating the note or
    /// writing to storage. Callers must persist the reviewed result explicitly.
    pub async fn edit_note_content(
        &self,
        note: &Note,
        instruction: &str,
        retrieved: &[RetrievedFragment],
        api_key: Option<&str>,
    ) -> Result<AiContentEditResult, AiClientError> {
        self.ensure_enabled()?;
        let instruction = effective_ai_edit_instruction(instruction)?;
        if note.original_text.chars().count() > MAX_CONTENT_EDIT_SOURCE_CHARS
            || note.effective_text().chars().count() > MAX_CONTENT_EDIT_SOURCE_CHARS
        {
            return Err(AiClientError::ContentEditInputTooLarge);
        }

        let context = build_content_edit_context(note, instruction, retrieved, &self.settings)?;
        let mut required_placeholders = private_placeholders(&context.original_text);
        required_placeholders.extend(private_placeholders(&context.current_content_text));
        let user_content = serde_json::to_string(&context)?;
        let request = ChatCompletionRequest {
            model: &self.settings.provider.chat_model,
            temperature: self.settings.request.temperature.min(0.3),
            max_tokens: MAX_CONTENT_EDIT_OUTPUT_TOKENS,
            response_format: Some(ChatResponseFormat::json_object()),
            messages: [
                ChatMessage {
                    role: "system",
                    content: CONTENT_EDIT_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: &user_content,
                },
            ],
        };

        let endpoint = api_endpoint(&self.chat_base_url, CHAT_COMPLETIONS_ENDPOINT)?;
        let response = self.send_chat_request(endpoint, request, api_key).await?;
        let response: ChatCompletionResponse = read_json_limited(
            response,
            MAX_CHAT_RESPONSE_BYTES,
            "content edit response is not valid JSON",
        )
        .await?;
        let content = first_chat_content(
            &response,
            "content edit response does not contain message content",
        )?;
        match validate_content_edit_output(content, &required_placeholders) {
            Ok(result) => Ok(result),
            Err(error) if error.is_repairable_contract() => {
                let repaired = self
                    .repair_contract_output(
                        content,
                        CONTENT_EDIT_SCHEMA_HINT,
                        MAX_CONTENT_EDIT_OUTPUT_TOKENS,
                        api_key,
                    )
                    .await?;
                validate_content_edit_output(&repaired, &required_placeholders)
            }
            Err(error) => Err(error),
        }
    }

    /// Rebuilds placements and structured records for a bounded batch using
    /// complete original text. Large selections are split into sequential
    /// requests; each request sees the plan produced by the previous one so
    /// shared taxonomy remains stable. Privacy mode redacts every user-derived
    /// text field before it is serialized.
    pub async fn replan_notes(
        &self,
        notes: &[Note],
        current_plan: &KnowledgePlan,
        existing_record_ids: &[Uuid],
        related: &[RetrievedFragment],
        api_key: Option<&str>,
    ) -> Result<KnowledgeReplanResult, AiClientError> {
        self.ensure_enabled()?;
        current_plan.validate()?;
        if notes.is_empty() || notes.len() > MAX_BATCH_REPLAN_NOTES {
            return Err(AiClientError::InvalidResponse(
                "batch replan must contain between one and forty notes",
            ));
        }
        let note_ids = notes.iter().map(|note| note.id).collect::<HashSet<_>>();
        if note_ids.len() != notes.len() {
            return Err(AiClientError::InvalidResponse(
                "batch replan contains duplicate notes",
            ));
        }
        let mut detached_ids = note_ids;
        detached_ids.extend(existing_record_ids.iter().copied());
        let mut base_plan = current_plan.clone();
        base_plan.remove_records_and_prune(&detached_ids);
        base_plan.validate()?;

        let mut records = Vec::new();
        for batch in partition_replan_notes(notes, self.settings.privacy_mode) {
            let remaining_records = MAX_STRUCTURED_RECORDS.saturating_sub(records.len());
            if remaining_records < batch.len() {
                return Err(AiClientError::InvalidResponse(
                    "batch replan exhausted the structured record budget",
                ));
            }
            let decision = self
                .request_batch_replan(batch, &base_plan, related, remaining_records, api_key)
                .await?;
            if decision.records.len() > remaining_records {
                return Err(AiClientError::InvalidResponse(
                    "batch replan exceeded the structured record budget",
                ));
            }
            let replanned = apply_batch_replan_decision(batch, base_plan, decision)?;
            base_plan = replanned.plan;
            records.extend(replanned.records);
        }

        let result = KnowledgeReplanResult {
            plan: base_plan,
            records,
        };
        let note_ids = notes.iter().map(|note| note.id).collect::<Vec<_>>();
        result.validate_for(&note_ids)?;
        Ok(result)
    }

    async fn request_batch_replan(
        &self,
        notes: &[Note],
        base_plan: &KnowledgePlan,
        related: &[RetrievedFragment],
        max_total_records: usize,
        api_key: Option<&str>,
    ) -> Result<RawBatchReplanDecision, AiClientError> {
        let context = build_batch_replan_context(
            notes,
            base_plan,
            related,
            max_total_records,
            self.settings.privacy_mode,
        );
        if context
            .sources
            .iter()
            .any(|source| source.original_text_truncated)
        {
            return Err(AiClientError::BatchInputTooLarge);
        }
        let user_content = serde_json::to_string(&context)?;
        let request = ChatCompletionRequest {
            model: &self.settings.provider.chat_model,
            temperature: self.settings.request.temperature.min(0.3),
            max_tokens: MAX_BATCH_CHAT_OUTPUT_TOKENS,
            response_format: Some(ChatResponseFormat::json_object()),
            messages: [
                ChatMessage {
                    role: "system",
                    content: BATCH_REPLAN_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: &user_content,
                },
            ],
        };

        let endpoint = api_endpoint(&self.chat_base_url, CHAT_COMPLETIONS_ENDPOINT)?;
        let response = self.send_chat_request(endpoint, request, api_key).await?;
        let response: ChatCompletionResponse = read_json_limited(
            response,
            MAX_CHAT_RESPONSE_BYTES,
            "batch replan response is not valid JSON",
        )
        .await?;
        let content = first_chat_content(
            &response,
            "batch replan response does not contain message content",
        )?;
        match parse_batch_replan_decision(content) {
            Ok(result) => Ok(result),
            Err(error) if error.is_repairable_contract() => {
                let repaired = self
                    .repair_contract_output(
                        content,
                        BATCH_REPLAN_SCHEMA_HINT,
                        MAX_BATCH_CHAT_OUTPUT_TOKENS,
                        api_key,
                    )
                    .await?;
                parse_batch_replan_decision(&repaired)
            }
            Err(error) => Err(error),
        }
    }

    async fn repair_contract_output(
        &self,
        invalid_output: &str,
        schema_hint: &'static str,
        max_tokens: u32,
        api_key: Option<&str>,
    ) -> Result<String, AiClientError> {
        let context = RepairContext {
            schema_hint,
            invalid_output: truncate_chars(invalid_output, MAX_REPAIR_INPUT_CHARS),
        };
        let user_content = serde_json::to_string(&context)?;
        let request = ChatCompletionRequest {
            model: &self.settings.provider.chat_model,
            temperature: 0.0,
            max_tokens,
            response_format: Some(ChatResponseFormat::json_object()),
            messages: [
                ChatMessage {
                    role: "system",
                    content: JSON_REPAIR_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: &user_content,
                },
            ],
        };
        let endpoint = api_endpoint(&self.chat_base_url, CHAT_COMPLETIONS_ENDPOINT)?;
        let response = self.send_chat_request(endpoint, request, api_key).await?;
        let response: ChatCompletionResponse = read_json_limited(
            response,
            MAX_CHAT_RESPONSE_BYTES,
            "JSON repair response is not valid JSON",
        )
        .await?;
        first_chat_content(
            &response,
            "JSON repair response does not contain message content",
        )
        .map(str::to_owned)
    }

    async fn send_chat_request(
        &self,
        endpoint: Url,
        mut request: ChatCompletionRequest<'_>,
        api_key: Option<&str>,
    ) -> Result<reqwest::Response, AiClientError> {
        let mut response = with_api_key(self.http.post(endpoint.clone()), api_key)
            .json(&request)
            .send()
            .await?;
        if request.response_format.is_some()
            && matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
            )
        {
            // Some OpenAI-compatible gateways reject the optional JSON-mode
            // parameter even though the underlying model can follow the same
            // contract through the system prompt. Retry once without the
            // extension; never retry authentication, rate-limit, or 5xx errors.
            request.response_format = None;
            response = with_api_key(self.http.post(endpoint), api_key)
                .json(&request)
                .send()
                .await?;
        }
        require_success(response).await
    }

    fn ensure_enabled(&self) -> Result<(), AiClientError> {
        self.settings
            .enabled
            .then_some(())
            .ok_or(AiClientError::Disabled)
    }
}

fn parse_base_url(value: &str) -> Result<Url, AiClientError> {
    let url = Url::parse(value.trim()).map_err(|_| AiClientError::InvalidBaseUrl)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (url.scheme() == "http" && !is_loopback_host(&url))
    {
        return Err(AiClientError::InvalidBaseUrl);
    }
    Ok(url)
}

fn is_loopback_host(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    })
}

fn api_endpoint(base_url: &Url, endpoint: &str) -> Result<Url, AiClientError> {
    let mut url = base_url.clone();
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| AiClientError::InvalidBaseUrl)?;
        segments.pop_if_empty();
        if url_path_is_root(base_url) {
            segments.push("v1");
        }
        for segment in endpoint.split('/') {
            segments.push(segment);
        }
    }
    Ok(url)
}

fn url_path_is_root(url: &Url) -> bool {
    url.path().is_empty() || url.path() == "/"
}

fn with_api_key(request: RequestBuilder, api_key: Option<&str>) -> RequestBuilder {
    match api_key.filter(|key| !key.is_empty()) {
        Some(api_key) => request.bearer_auth(api_key),
        None => request,
    }
}

async fn require_success(response: reqwest::Response) -> Result<reqwest::Response, AiClientError> {
    let status = response.status();
    if status.is_success() {
        Ok(response)
    } else {
        Err(AiClientError::HttpStatus(
            read_provider_http_error(response).await,
        ))
    }
}

async fn read_provider_http_error(mut response: reqwest::Response) -> ProviderHttpError {
    let status = response.status();
    if response
        .content_length()
        .is_some_and(|length| length > MAX_PROVIDER_ERROR_RESPONSE_BYTES as u64)
    {
        return ProviderHttpError::status_only(status);
    }

    // Provider error bodies can echo request data. Keep only a small temporary
    // buffer, extract the two documented classifiers, then overwrite the raw
    // bytes before returning. The body and provider message never become part
    // of the public error value.
    let mut body = Vec::with_capacity(
        response
            .content_length()
            .unwrap_or_default()
            .min(MAX_PROVIDER_ERROR_RESPONSE_BYTES as u64) as usize,
    );
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_PROVIDER_ERROR_RESPONSE_BYTES {
                    body.fill(0);
                    return ProviderHttpError::status_only(status);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => {
                body.fill(0);
                return ProviderHttpError::status_only(status);
            }
        }
    }

    let error = parse_provider_http_error(status, &body);
    body.fill(0);
    error
}

fn parse_provider_http_error(status: StatusCode, body: &[u8]) -> ProviderHttpError {
    if body.len() > MAX_PROVIDER_ERROR_RESPONSE_BYTES {
        return ProviderHttpError::status_only(status);
    }

    let Ok(envelope) = serde_json::from_slice::<ProviderErrorEnvelope>(body) else {
        return ProviderHttpError::status_only(status);
    };
    let Some(error) = envelope.error else {
        return ProviderHttpError::status_only(status);
    };

    ProviderHttpError {
        status,
        code: error.code.and_then(ProviderClassifier::into_sanitized),
        error_type: error
            .error_type
            .and_then(ProviderClassifier::into_sanitized),
    }
}

#[derive(Deserialize)]
struct ProviderErrorEnvelope {
    #[serde(default)]
    error: Option<ProviderErrorPayload>,
}

#[derive(Deserialize)]
struct ProviderErrorPayload {
    #[serde(default)]
    code: Option<ProviderClassifier>,
    #[serde(default, rename = "type")]
    error_type: Option<ProviderClassifier>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ProviderClassifier {
    Text(String),
    Number(serde_json::Number),
}

impl ProviderClassifier {
    fn into_sanitized(self) -> Option<String> {
        let value = match self {
            Self::Text(value) => value,
            Self::Number(value) => value.to_string(),
        };
        let value = value.trim();
        if value.is_empty() || value.len() > MAX_PROVIDER_ERROR_CLASSIFIER_BYTES {
            return None;
        }
        let known_classifier = matches!(
            value,
            "model_not_found"
                | "invalid_model"
                | "invalid_request_error"
                | "authentication_error"
                | "invalid_api_key"
                | "permission_denied"
                | "rate_limit_error"
                | "insufficient_quota"
                | "context_length_exceeded"
                | "server_error"
                | "service_unavailable"
                | "overloaded_error"
                | "timeout"
                | "content_filter"
                | "quota_error"
                | "AgnesAI_error"
                | "agnesai_error"
        );
        let numeric_classifier = value.bytes().all(|byte| byte.is_ascii_digit());
        (known_classifier || numeric_classifier).then(|| value.to_owned())
    }
}

async fn read_json_limited<T: DeserializeOwned>(
    mut response: reqwest::Response,
    max_bytes: usize,
    invalid_message: &'static str,
) -> Result<T, AiClientError> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(AiClientError::ResponseTooLarge);
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(AiClientError::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| AiClientError::InvalidResponse(invalid_message))
}

#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: String,
    dimensions: usize,
}

#[derive(Deserialize)]
struct EmbeddingResponse {
    data: Vec<EmbeddingItem>,
}

#[derive(Deserialize)]
struct EmbeddingItem {
    embedding: Vec<f32>,
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    temperature: f32,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<ChatResponseFormat>,
    messages: [ChatMessage<'a>; 2],
}

#[derive(Clone, Copy, Serialize)]
struct ChatResponseFormat {
    #[serde(rename = "type")]
    response_type: &'static str,
}

impl ChatResponseFormat {
    const fn json_object() -> Self {
        Self {
            response_type: "json_object",
        }
    }
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatResponseMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatResponseMessage {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
}

fn first_chat_content<'a>(
    response: &'a ChatCompletionResponse,
    missing_message: &'static str,
) -> Result<&'a str, AiClientError> {
    let choice = response
        .choices
        .first()
        .ok_or(AiClientError::InvalidResponse(missing_message))?;
    if choice.finish_reason.as_deref() == Some("length") {
        return Err(AiClientError::OutputTruncated);
    }
    choice
        .message
        .content
        .as_deref()
        .filter(|content| !content.trim().is_empty())
        .or(choice.message.reasoning_content.as_deref())
        .filter(|content| !content.trim().is_empty())
        .ok_or(AiClientError::InvalidResponse(missing_message))
}

#[derive(Serialize)]
struct PlanningContext {
    note: BoundedNote,
    retrieved_candidates: Vec<BoundedFragment>,
    plan_outline: Vec<PlanOutlineEntry>,
    context_limits: ContextLimits,
}

#[derive(Serialize)]
struct ContentEditContext {
    note_id: Uuid,
    edit_intent: ContentEditIntent,
    instruction: String,
    purpose: String,
    original_text: String,
    current_content_text: String,
    privacy_mode: bool,
    related_context: Vec<BoundedFragment>,
}

#[derive(Serialize)]
struct RepairContext {
    schema_hint: &'static str,
    invalid_output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContentEditIntent {
    FormatOnly,
    Directed,
}

fn build_content_edit_context(
    note: &Note,
    instruction: &str,
    retrieved: &[RetrievedFragment],
    settings: &AiSettings,
) -> Result<ContentEditContext, AiClientError> {
    if let Some(document) = &note.content_document {
        document.validate()?;
    }
    let mut redactor = PrivacyRedactor::default();
    let edit_intent = if instruction == DEFAULT_AI_EDIT_INSTRUCTION {
        ContentEditIntent::FormatOnly
    } else {
        ContentEditIntent::Directed
    };
    let instruction = truncate_chars(
        &prepare_outbound_text_with_redactor(
            instruction.trim(),
            settings.privacy_mode,
            &mut redactor,
        ),
        shiyong_domain::MAX_AI_EDIT_INSTRUCTION_CHARS,
    );
    let purpose = truncate_chars(
        &prepare_outbound_text_with_redactor(&note.purpose, settings.privacy_mode, &mut redactor),
        MAX_PURPOSE_CONTEXT_CHARS,
    );
    let original_text = prepare_outbound_text_with_redactor(
        &note.original_text,
        settings.privacy_mode,
        &mut redactor,
    );
    let current_content_text = prepare_outbound_text_with_redactor(
        note.effective_text(),
        settings.privacy_mode,
        &mut redactor,
    );
    let related_context = retrieved
        .iter()
        .filter(|fragment| within_retrieval_distance(fragment, settings))
        .take(settings.retrieval.max_fragments.min(MAX_CONTEXT_FRAGMENTS))
        .map(|fragment| BoundedFragment {
            note_id: fragment.note_id,
            node_id: fragment.node_id,
            path_titles: fragment
                .path_titles
                .iter()
                .take(MAX_PATH_SEGMENTS)
                .map(|title| {
                    truncate_chars(
                        &prepare_outbound_text_with_redactor(
                            title,
                            settings.privacy_mode,
                            &mut redactor,
                        ),
                        MAX_PATH_TITLE_CHARS,
                    )
                })
                .collect(),
            summary: fragment.summary.as_deref().map(|summary| {
                truncate_chars(
                    &prepare_outbound_text_with_redactor(
                        summary,
                        settings.privacy_mode,
                        &mut redactor,
                    ),
                    MAX_FRAGMENT_SUMMARY_CHARS,
                )
            }),
            text: truncate_chars(
                &prepare_outbound_text_with_redactor(
                    &fragment.text,
                    settings.privacy_mode,
                    &mut redactor,
                ),
                MAX_FRAGMENT_CHARS,
            ),
            cosine_distance: fragment.cosine_distance.filter(|value| value.is_finite()),
        })
        .collect();

    Ok(ContentEditContext {
        note_id: note.id,
        edit_intent,
        instruction,
        purpose,
        original_text,
        current_content_text,
        privacy_mode: settings.privacy_mode,
        related_context,
    })
}

#[derive(Serialize)]
struct BoundedNote {
    id: Uuid,
    original_text: String,
    original_text_truncated: bool,
    original_text_redacted: bool,
    purpose: String,
    purpose_truncated: bool,
}

#[derive(Serialize)]
struct BoundedFragment {
    note_id: Uuid,
    node_id: Option<Uuid>,
    path_titles: Vec<String>,
    summary: Option<String>,
    text: String,
    cosine_distance: Option<f32>,
}

#[derive(Serialize)]
struct PlanOutlineEntry {
    node_id: Uuid,
    parent_node_id: Option<Uuid>,
    title: String,
    description: Option<String>,
}

#[derive(Serialize)]
struct ContextLimits {
    retrieved_candidates_included: usize,
    retrieved_candidates_available: usize,
    plan_nodes_included: usize,
    plan_nodes_available: usize,
}

#[derive(Serialize)]
struct BatchReplanContext {
    sources: Vec<BatchReplanSource>,
    existing_paths: Vec<ExistingKnowledgePath>,
    related_context: Vec<BatchRelatedContext>,
    constraints: BatchReplanConstraints,
}

#[derive(Serialize)]
struct BatchReplanSource {
    source_ref: String,
    original_text: String,
    original_text_redacted: bool,
    original_text_truncated: bool,
    purpose: String,
    summary: Option<String>,
    tags: Vec<String>,
    source_app: Option<String>,
}

#[derive(Serialize)]
struct ExistingKnowledgePath {
    path: Vec<String>,
    record_count: usize,
}

#[derive(Serialize)]
struct BatchRelatedContext {
    path_titles: Vec<String>,
    summary: Option<String>,
    text: String,
    cosine_distance: Option<f32>,
}

#[derive(Serialize)]
struct BatchReplanConstraints {
    minimum_depth: usize,
    maximum_depth: usize,
    source_count: usize,
    max_records_per_source: usize,
    max_total_records: usize,
}

/// Keeps complete source texts in each request while allowing a selection of
/// many notes. The caller applies each response to the evolving plan, so the
/// later requests can reuse taxonomy created by earlier ones.
fn partition_replan_notes(notes: &[Note], privacy_mode: bool) -> Vec<&[Note]> {
    let mut batches = Vec::new();
    let mut batch_start = 0;
    let mut batch_chars = 0usize;

    for (index, note) in notes.iter().enumerate() {
        let note_chars = replan_source_char_count(note, privacy_mode);
        let would_exceed = batch_start < index
            && batch_chars.saturating_add(note_chars) > MAX_BATCH_REPLAN_ORIGINAL_CHARS;
        if would_exceed {
            batches.push(&notes[batch_start..index]);
            batch_start = index;
            batch_chars = 0;
        }
        batch_chars = batch_chars.saturating_add(note_chars);
    }
    if batch_start < notes.len() {
        batches.push(&notes[batch_start..]);
    }
    batches
}

fn replan_source_char_count(note: &Note, privacy_mode: bool) -> usize {
    if privacy_mode {
        redact_original_text(note.effective_text()).chars().count()
    } else {
        note.effective_text().chars().count()
    }
}

fn build_batch_replan_context(
    notes: &[Note],
    base_plan: &KnowledgePlan,
    related: &[RetrievedFragment],
    max_total_records: usize,
    privacy_mode: bool,
) -> BatchReplanContext {
    let mut redactor = PrivacyRedactor::default();
    let sources = notes
        .iter()
        .enumerate()
        .map(|(index, note)| {
            let prepared_original = prepare_outbound_text_with_redactor(
                note.effective_text(),
                privacy_mode,
                &mut redactor,
            );
            BatchReplanSource {
                source_ref: format!("r{}", index + 1),
                original_text: truncate_chars(&prepared_original, MAX_REPLAN_ORIGINAL_CHARS),
                original_text_redacted: privacy_mode,
                original_text_truncated: prepared_original.chars().count()
                    > MAX_REPLAN_ORIGINAL_CHARS,
                purpose: truncate_chars(
                    &prepare_outbound_text_with_redactor(
                        &note.purpose,
                        privacy_mode,
                        &mut redactor,
                    ),
                    MAX_REPLAN_PURPOSE_CHARS,
                ),
                summary: note.ai_summary.as_deref().map(|summary| {
                    truncate_chars(
                        &prepare_outbound_text_with_redactor(summary, privacy_mode, &mut redactor),
                        MAX_REPLAN_SUMMARY_CHARS,
                    )
                }),
                tags: note
                    .ai_tags
                    .iter()
                    .take(MAX_REPLAN_TAGS)
                    .map(|tag| {
                        truncate_chars(
                            &prepare_outbound_text_with_redactor(tag, privacy_mode, &mut redactor),
                            MAX_PATH_TITLE_CHARS,
                        )
                    })
                    .collect(),
                source_app: note.source.app.as_deref().map(|app| {
                    truncate_chars(
                        &prepare_outbound_text_with_redactor(app, privacy_mode, &mut redactor),
                        MAX_REPLAN_SOURCE_APP_CHARS,
                    )
                }),
            }
        })
        .collect();
    let mut existing_paths = Vec::new();
    collect_existing_knowledge_paths(
        &base_plan.roots,
        &mut Vec::new(),
        &mut existing_paths,
        MAX_REPLAN_EXISTING_PATHS,
        privacy_mode,
        &mut redactor,
    );
    let related_context = related
        .iter()
        .take(MAX_CONTEXT_FRAGMENTS)
        .map(|fragment| BatchRelatedContext {
            path_titles: fragment
                .path_titles
                .iter()
                .take(MAX_PATH_SEGMENTS)
                .map(|title| {
                    truncate_chars(
                        &prepare_outbound_text_with_redactor(title, privacy_mode, &mut redactor),
                        MAX_PATH_TITLE_CHARS,
                    )
                })
                .collect(),
            summary: fragment.summary.as_deref().map(|summary| {
                truncate_chars(
                    &prepare_outbound_text_with_redactor(summary, privacy_mode, &mut redactor),
                    MAX_FRAGMENT_SUMMARY_CHARS,
                )
            }),
            text: truncate_chars(
                &prepare_outbound_text_with_redactor(&fragment.text, privacy_mode, &mut redactor),
                MAX_FRAGMENT_CHARS,
            ),
            cosine_distance: fragment.cosine_distance.filter(|value| value.is_finite()),
        })
        .collect();
    BatchReplanContext {
        sources,
        existing_paths,
        related_context,
        constraints: BatchReplanConstraints {
            minimum_depth: MIN_REPLAN_PATH_DEPTH,
            maximum_depth: MAX_REPLAN_PATH_DEPTH,
            source_count: notes.len(),
            max_records_per_source: MAX_STRUCTURED_RECORDS_PER_NOTE,
            max_total_records,
        },
    }
}

fn collect_existing_knowledge_paths(
    nodes: &[KnowledgeNode],
    path: &mut Vec<String>,
    output: &mut Vec<ExistingKnowledgePath>,
    limit: usize,
    privacy_mode: bool,
    redactor: &mut PrivacyRedactor,
) {
    for node in nodes {
        if output.len() >= limit {
            return;
        }
        path.push(truncate_chars(
            &prepare_outbound_text_with_redactor(&node.title, privacy_mode, redactor),
            MAX_REPLAN_TITLE_CHARS,
        ));
        if (MIN_REPLAN_PATH_DEPTH..=MAX_REPLAN_PATH_DEPTH).contains(&path.len())
            && (!node.record_ids.is_empty() || node.children.is_empty())
        {
            output.push(ExistingKnowledgePath {
                path: path.clone(),
                record_count: count_node_records(node),
            });
        }
        collect_existing_knowledge_paths(
            &node.children,
            path,
            output,
            limit,
            privacy_mode,
            redactor,
        );
        path.pop();
    }
}

fn count_node_records(node: &KnowledgeNode) -> usize {
    node.record_ids.len() + node.children.iter().map(count_node_records).sum::<usize>()
}

fn build_planning_context(
    note: &Note,
    retrieved: &[RetrievedFragment],
    current_plan: &KnowledgePlan,
    settings: &AiSettings,
) -> PlanningContext {
    let mut redactor = PrivacyRedactor::default();
    let outbound_original = prepare_outbound_text_with_redactor(
        note.effective_text(),
        settings.privacy_mode,
        &mut redactor,
    );
    let fragment_limit = settings.retrieval.max_fragments.min(MAX_CONTEXT_FRAGMENTS);
    let eligible_fragments = retrieved
        .iter()
        .filter(|fragment| within_retrieval_distance(fragment, settings))
        .count();
    let retrieved_candidates = retrieved
        .iter()
        .filter(|fragment| within_retrieval_distance(fragment, settings))
        .take(fragment_limit)
        .map(|fragment| BoundedFragment {
            note_id: fragment.note_id,
            node_id: fragment
                .node_id
                .filter(|node_id| find_node_path(&current_plan.roots, *node_id).is_some()),
            path_titles: fragment
                .path_titles
                .iter()
                .take(MAX_PATH_SEGMENTS)
                .map(|title| {
                    truncate_chars(
                        &prepare_outbound_text_with_redactor(
                            title,
                            settings.privacy_mode,
                            &mut redactor,
                        ),
                        MAX_PATH_TITLE_CHARS,
                    )
                })
                .collect(),
            summary: fragment.summary.as_deref().map(|summary| {
                truncate_chars(
                    &prepare_outbound_text_with_redactor(
                        summary,
                        settings.privacy_mode,
                        &mut redactor,
                    ),
                    MAX_FRAGMENT_SUMMARY_CHARS,
                )
            }),
            text: truncate_chars(
                &prepare_outbound_text_with_redactor(
                    &fragment.text,
                    settings.privacy_mode,
                    &mut redactor,
                ),
                MAX_FRAGMENT_CHARS,
            ),
            cosine_distance: fragment.cosine_distance.filter(|value| value.is_finite()),
        })
        .collect::<Vec<_>>();

    let mut plan_outline = Vec::new();
    collect_plan_outline(
        &current_plan.roots,
        None,
        &mut plan_outline,
        MAX_OUTLINE_NODES,
        settings.privacy_mode,
        &mut redactor,
    );
    let plan_nodes_available = count_nodes(&current_plan.roots);

    PlanningContext {
        note: BoundedNote {
            id: note.id,
            original_text: truncate_chars(&outbound_original, MAX_NOTE_CONTEXT_CHARS),
            original_text_truncated: outbound_original.chars().count() > MAX_NOTE_CONTEXT_CHARS,
            original_text_redacted: settings.privacy_mode,
            purpose: truncate_chars(
                &prepare_outbound_text_with_redactor(
                    &note.purpose,
                    settings.privacy_mode,
                    &mut redactor,
                ),
                MAX_PURPOSE_CONTEXT_CHARS,
            ),
            purpose_truncated: note.purpose.chars().count() > MAX_PURPOSE_CONTEXT_CHARS,
        },
        context_limits: ContextLimits {
            retrieved_candidates_included: retrieved_candidates.len(),
            retrieved_candidates_available: eligible_fragments,
            plan_nodes_included: plan_outline.len(),
            plan_nodes_available,
        },
        retrieved_candidates,
        plan_outline,
    }
}

fn within_retrieval_distance(fragment: &RetrievedFragment, settings: &AiSettings) -> bool {
    fragment.cosine_distance.is_none_or(|distance| {
        distance.is_finite()
            && distance >= 0.0
            && distance <= settings.retrieval.max_cosine_distance
    })
}

fn collect_plan_outline(
    nodes: &[KnowledgeNode],
    parent_node_id: Option<Uuid>,
    output: &mut Vec<PlanOutlineEntry>,
    limit: usize,
    privacy_mode: bool,
    redactor: &mut PrivacyRedactor,
) {
    for node in nodes {
        if output.len() >= limit {
            return;
        }
        output.push(PlanOutlineEntry {
            node_id: node.id,
            parent_node_id,
            title: truncate_chars(
                &prepare_outbound_text_with_redactor(&node.title, privacy_mode, redactor),
                MAX_PATH_TITLE_CHARS,
            ),
            description: node.description.as_deref().map(|value| {
                truncate_chars(
                    &prepare_outbound_text_with_redactor(value, privacy_mode, redactor),
                    MAX_OUTLINE_DESCRIPTION_CHARS,
                )
            }),
        });
        collect_plan_outline(
            &node.children,
            Some(node.id),
            output,
            limit,
            privacy_mode,
            redactor,
        );
    }
}

fn count_nodes(nodes: &[KnowledgeNode]) -> usize {
    nodes
        .iter()
        .map(|node| 1usize.saturating_add(count_nodes(&node.children)))
        .fold(0usize, usize::saturating_add)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlanningDecision {
    summary: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    content_text: Option<String>,
    #[serde(default)]
    content_document: Option<ContentDocument>,
    placement: RawPlacementDecision,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum RawPlacementDecision {
    UseExisting {
        node_id: Uuid,
        #[serde(default)]
        reason: Option<String>,
    },
    CreatePath {
        #[serde(default)]
        parent_node_id: Option<Uuid>,
        nodes: Vec<ProposedNode>,
        #[serde(default)]
        reason: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposedNode {
    title: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBatchReplanDecision {
    records: Vec<RawStructuredKnowledgeRecord>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStructuredKnowledgeRecord {
    source_ref: String,
    title: String,
    content: String,
    record_type: String,
    #[serde(default = "empty_json_object")]
    fields: serde_json::Value,
    #[serde(default)]
    tags: Vec<String>,
    path: Vec<ProposedNode>,
    #[serde(default)]
    reason: Option<String>,
}

fn empty_json_object() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn parse_planning_decision(content: &str) -> Result<RawPlanningDecision, AiClientError> {
    let json = extract_json_object(content)?;
    deserialize_contract(json)
}

fn validate_planning_output(
    note_id: Uuid,
    current_plan: &KnowledgePlan,
    content: &str,
    allowed_existing_nodes: &HashSet<Uuid>,
) -> Result<AiPlanningResult, AiClientError> {
    let decision = parse_planning_decision(content)?;
    apply_planning_decision(note_id, current_plan, decision, allowed_existing_nodes)
}

fn parse_content_edit_result(content: &str) -> Result<AiContentEditResult, AiClientError> {
    let json = extract_json_object(content)?;
    deserialize_contract(json)
}

fn validate_content_edit_output(
    content: &str,
    required_placeholders: &HashSet<String>,
) -> Result<AiContentEditResult, AiClientError> {
    let result = parse_content_edit_result(content)?;
    result.validate()?;
    ensure_private_placeholders_preserved(&result, required_placeholders)?;
    Ok(result)
}

fn private_placeholders(value: &str) -> HashSet<String> {
    let mut placeholders = HashSet::new();
    let mut remainder = value;
    while let Some(start) = remainder.find("[PRIVATE_") {
        remainder = &remainder[start..];
        let Some(end) = remainder.find(']') else {
            break;
        };
        let candidate = &remainder[..=end];
        if candidate
            .trim_matches(['[', ']'])
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        {
            placeholders.insert(candidate.to_owned());
        }
        remainder = &remainder[end + 1..];
    }
    placeholders
}

fn ensure_private_placeholders_preserved(
    result: &AiContentEditResult,
    required: &HashSet<String>,
) -> Result<(), AiClientError> {
    if required
        .iter()
        .any(|placeholder| !result.content_text.contains(placeholder))
    {
        return Err(AiClientError::InvalidResponse(
            "content edit response removed a privacy placeholder",
        ));
    }
    Ok(())
}

fn parse_batch_replan_decision(content: &str) -> Result<RawBatchReplanDecision, AiClientError> {
    let json = extract_json_object(content)?;
    deserialize_contract(json)
}

fn deserialize_contract<T: DeserializeOwned>(json: &str) -> Result<T, AiClientError> {
    serde_json::from_str(json).map_err(|error| {
        let detail = match error.classify() {
            serde_json::error::Category::Io => AiContractError::JsonIo,
            serde_json::error::Category::Syntax => AiContractError::JsonSyntax,
            serde_json::error::Category::Data => AiContractError::JsonSchema,
            serde_json::error::Category::Eof => AiContractError::JsonEof,
        };
        AiClientError::Contract(detail)
    })
}

/// Extracts one JSON object from the small amount of wrapper text emitted by
/// some OpenAI-compatible reasoning models. The object itself is still parsed
/// with `deny_unknown_fields` and domain validation by the caller; this only
/// removes presentation wrappers such as `<think>`, prose, or code fences.
fn extract_json_object(content: &str) -> Result<&str, AiClientError> {
    let mut remaining = content.trim();

    // Reasoning models commonly put their hidden chain of thought in a
    // visible `<think>...</think>` wrapper when JSON mode is unavailable.
    while let Some(start) = remaining.find("<think") {
        let Some(open_end) = remaining[start..].find('>') else {
            break;
        };
        let body_start = start + open_end + 1;
        let Some(close_offset) = remaining[body_start..].find("</think>") else {
            break;
        };
        let after = body_start + close_offset + "</think>".len();
        remaining = remaining[after..].trim_start();
    }

    // Handle a fenced object even when a provider adds a short preamble
    // before the fence. We intentionally do not trust the fence language.
    if let Some(fence_start) = remaining.find("```") {
        let after_open = &remaining[fence_start + 3..];
        if let Some(line_end) = after_open.find('\n') {
            let fenced = &after_open[line_end + 1..];
            if let Some(close) = fenced.find("```") {
                let fenced_body = fenced[..close].trim();
                if fenced_body.starts_with('{') {
                    return balanced_json_object(fenced_body)
                        .ok_or(AiClientError::Contract(AiContractError::JsonUnbalanced));
                }
            }
        }
    }

    if !remaining.contains('{') {
        return Err(AiClientError::Contract(AiContractError::JsonObjectNotFound));
    }
    balanced_json_object(remaining).ok_or(AiClientError::Contract(AiContractError::JsonUnbalanced))
}

fn balanced_json_object(content: &str) -> Option<&str> {
    let start = content.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for (offset, character) in content[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }

        match character {
            '"' => in_string = true,
            '{' => depth = depth.saturating_add(1),
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let end = start + offset + character.len_utf8();
                    return Some(&content[start..end]);
                }
            }
            _ => {}
        }
    }

    None
}

fn apply_planning_decision(
    note_id: Uuid,
    current_plan: &KnowledgePlan,
    decision: RawPlanningDecision,
    allowed_existing_nodes: &HashSet<Uuid>,
) -> Result<AiPlanningResult, AiClientError> {
    current_plan.validate()?;
    if !(2..=5).contains(&decision.tags.len()) {
        return Err(AiClientError::InvalidResponse(
            "planning response must contain between two and five tags",
        ));
    }
    let mut plan = current_plan.clone();
    plan.remove_record(note_id);

    let (path, node_id, reason) = match decision.placement {
        RawPlacementDecision::UseExisting { node_id, reason } => {
            if !allowed_existing_nodes.contains(&node_id) {
                return Err(AiClientError::UnknownKnowledgeNode);
            }
            let path =
                find_node_path(&plan.roots, node_id).ok_or(AiClientError::UnknownKnowledgeNode)?;
            let node = find_node_mut(&mut plan.roots, node_id)
                .ok_or(AiClientError::UnknownKnowledgeNode)?;
            attach_note(node, note_id);
            (path, node_id, normalize_optional(reason))
        }
        RawPlacementDecision::CreatePath {
            parent_node_id,
            nodes,
            reason,
        } => {
            if nodes.is_empty() {
                return Err(AiClientError::EmptyProposedPath);
            }
            if nodes.len() > MAX_PATH_SEGMENTS {
                return Err(AiClientError::InvalidResponse(
                    "proposed knowledge path is too deep",
                ));
            }
            if parent_node_id.is_some_and(|node_id| !allowed_existing_nodes.contains(&node_id)) {
                return Err(AiClientError::UnknownKnowledgeNode);
            }

            let mut path = match parent_node_id {
                Some(parent_id) => find_node_path(&plan.roots, parent_id)
                    .ok_or(AiClientError::UnknownKnowledgeNode)?,
                None => Vec::new(),
            };
            if !(MIN_REPLAN_PATH_DEPTH..=MAX_REPLAN_PATH_DEPTH)
                .contains(&path.len().saturating_add(nodes.len()))
            {
                return Err(AiClientError::InvalidResponse(
                    "complete knowledge path depth must be between two and four",
                ));
            }
            let mut parent_id = parent_node_id;
            let mut previous_title: Option<String> = None;

            for proposed in nodes {
                let title = proposed.title.trim();
                if title.is_empty() {
                    return Err(AiClientError::Contract(AiContractError::EmptyTitle));
                }
                validate_taxonomy_title(title, None, previous_title.as_deref())?;
                let description = normalize_optional(proposed.description);
                let siblings = children_for_parent_mut(&mut plan.roots, parent_id)
                    .ok_or(AiClientError::UnknownKnowledgeNode)?;
                let existing = siblings
                    .iter()
                    .find(|node| normalized_title(&node.title) == normalized_title(title))
                    .map(|node| node.id);
                let selected_id = match existing {
                    Some(node_id) => node_id,
                    None => {
                        let node_id = Uuid::new_v4();
                        siblings.push(KnowledgeNode {
                            id: node_id,
                            title: title.to_owned(),
                            description,
                            record_ids: Vec::new(),
                            children: Vec::new(),
                        });
                        node_id
                    }
                };
                path.push(selected_id);
                parent_id = Some(selected_id);
                previous_title = Some(title.to_owned());
            }

            let node_id = parent_id.ok_or(AiClientError::EmptyProposedPath)?;
            let node = find_node_mut(&mut plan.roots, node_id)
                .ok_or(AiClientError::UnknownKnowledgeNode)?;
            attach_note(node, note_id);
            (path, node_id, normalize_optional(reason))
        }
    };

    let result = AiPlanningResult {
        summary: decision.summary,
        tags: decision.tags,
        content_text: decision.content_text,
        content_document: decision.content_document,
        placement: NotePlacement {
            path,
            node_id,
            reason,
        },
        plan,
    };
    result.validate_for(note_id)?;
    Ok(result)
}

fn apply_batch_replan_decision(
    notes: &[Note],
    mut plan: KnowledgePlan,
    decision: RawBatchReplanDecision,
) -> Result<KnowledgeReplanResult, AiClientError> {
    if decision.records.is_empty() || decision.records.len() > MAX_STRUCTURED_RECORDS {
        return Err(AiClientError::InvalidResponse(
            "batch replan must return between one and 160 structured records",
        ));
    }
    let references = notes
        .iter()
        .enumerate()
        .map(|(index, note)| (format!("r{}", index + 1), note))
        .collect::<HashMap<_, _>>();
    let mut covered_notes = HashSet::new();
    let mut records_per_note = HashMap::<Uuid, usize>::new();
    let mut records = Vec::with_capacity(decision.records.len());

    for proposed_record in decision.records {
        let note = references.get(proposed_record.source_ref.trim()).ok_or(
            AiClientError::InvalidResponse("batch replan returned an unknown record reference"),
        )?;
        let record_title = proposed_record.title.trim();
        if record_title.is_empty()
            || record_title.chars().count() > 200
            || title_looks_specific_or_sensitive(record_title)
            || proposed_record.content.trim().is_empty()
        {
            return Err(AiClientError::InvalidResponse(
                "structured record title or content is invalid",
            ));
        }
        covered_notes.insert(note.id);
        let source_count = records_per_note.entry(note.id).or_default();
        *source_count += 1;
        if *source_count > MAX_STRUCTURED_RECORDS_PER_NOTE {
            return Err(AiClientError::InvalidResponse(
                "batch replan returned too many records for one source",
            ));
        }
        if !(MIN_REPLAN_PATH_DEPTH..=MAX_REPLAN_PATH_DEPTH).contains(&proposed_record.path.len()) {
            return Err(AiClientError::InvalidResponse(
                "batch replan path depth must be between two and four",
            ));
        }

        let mut parent_id = None;
        let mut path_ids = Vec::with_capacity(proposed_record.path.len());
        let mut previous_title: Option<String> = None;
        for proposed in proposed_record.path {
            let title = proposed.title.trim();
            validate_taxonomy_title(title, Some(&note.purpose), previous_title.as_deref())?;
            let description = normalize_optional(proposed.description);
            let siblings = children_for_parent_mut(&mut plan.roots, parent_id)
                .ok_or(AiClientError::UnknownKnowledgeNode)?;
            let existing = siblings
                .iter()
                .find(|node| normalized_title(&node.title) == normalized_title(title))
                .map(|node| node.id);
            let selected_id = match existing {
                Some(node_id) => node_id,
                None => {
                    let node_id = Uuid::new_v4();
                    siblings.push(KnowledgeNode {
                        id: node_id,
                        title: title.to_owned(),
                        description,
                        record_ids: Vec::new(),
                        children: Vec::new(),
                    });
                    node_id
                }
            };
            path_ids.push(selected_id);
            parent_id = Some(selected_id);
            previous_title = Some(title.to_owned());
        }

        let record_id = Uuid::new_v4();
        let node_id = parent_id.ok_or(AiClientError::EmptyProposedPath)?;
        let node =
            find_node_mut(&mut plan.roots, node_id).ok_or(AiClientError::UnknownKnowledgeNode)?;
        attach_note(node, record_id);
        records.push(StructuredKnowledgeRecord {
            id: record_id,
            source_note_id: note.id,
            title: record_title.to_owned(),
            content: proposed_record.content.trim().to_owned(),
            record_type: normalize_record_type(&proposed_record.record_type),
            fields: proposed_record.fields,
            tags: {
                let tags = normalize_generated_tags(proposed_record.tags);
                if !(2..=8).contains(&tags.len()) {
                    return Err(AiClientError::InvalidResponse(
                        "structured record tags must contain between two and eight tags",
                    ));
                }
                tags
            },
            placement: NotePlacement {
                path: path_ids,
                node_id,
                reason: normalize_optional(proposed_record.reason),
            },
        });
    }

    if covered_notes.len() != notes.len() {
        return Err(AiClientError::InvalidResponse(
            "batch replan did not cover every note",
        ));
    }
    let result = KnowledgeReplanResult { plan, records };
    let note_ids = notes.iter().map(|note| note.id).collect::<Vec<_>>();
    result.validate_for(&note_ids)?;
    Ok(result)
}

fn normalize_record_type(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len().min(64));
    for byte in value.trim().bytes().take(64) {
        let byte = byte.to_ascii_lowercase();
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-') {
            normalized.push(char::from(byte));
        } else if !normalized.ends_with('_') {
            normalized.push('_');
        }
    }
    let normalized = normalized.trim_matches('_');
    if normalized.is_empty() {
        "reference".to_owned()
    } else {
        normalized.to_owned()
    }
}

fn normalize_generated_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.into_iter()
        .filter_map(|tag| {
            let tag = tag.trim();
            (!tag.is_empty() && seen.insert(tag.to_lowercase())).then(|| truncate_chars(tag, 100))
        })
        .take(20)
        .collect()
}

fn validate_taxonomy_title(
    title: &str,
    purpose: Option<&str>,
    previous_title: Option<&str>,
) -> Result<(), AiClientError> {
    let length = title.chars().count();
    if title.is_empty() || title != title.trim() || !(2..=MAX_REPLAN_TITLE_CHARS).contains(&length)
    {
        return Err(AiClientError::InvalidResponse(
            "knowledge title length is invalid",
        ));
    }
    let normalized = normalized_title(title);
    if previous_title.is_some_and(|previous| normalized_title(previous) == normalized)
        || purpose.is_some_and(|purpose| normalized_title(purpose) == normalized)
        || title_looks_specific_or_sensitive(title)
    {
        return Err(AiClientError::InvalidResponse(
            "knowledge title is too specific or repeats its parent",
        ));
    }
    Ok(())
}

fn title_looks_specific_or_sensitive(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    if title.contains("://")
        || title.contains('@')
        || title.contains('=')
        || title.contains('\\')
        || title.contains("账号密码")
        || has_long_digit_run(title, 6)
        || contains_ipv4_like_token(title)
    {
        return true;
    }
    let mentions_secret = title.contains("密码")
        || title.contains("密钥")
        || lower.contains("password")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("api key");
    mentions_secret && !title.contains("管理") && !title.contains("配置")
}

fn has_long_digit_run(value: &str, threshold: usize) -> bool {
    let mut run = 0usize;
    for character in value.chars() {
        if character.is_ascii_digit() {
            run += 1;
            if run >= threshold {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn contains_ipv4_like_token(value: &str) -> bool {
    value
        .split(|character: char| !(character.is_ascii_digit() || character == '.'))
        .filter(|token| token.matches('.').count() == 3)
        .any(|token| {
            let parts = token.split('.').collect::<Vec<_>>();
            parts.len() == 4
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && part.parse::<u8>().is_ok())
        })
}

fn attach_note(node: &mut KnowledgeNode, note_id: Uuid) {
    if !node.record_ids.contains(&note_id) {
        node.record_ids.push(note_id);
    }
}

fn children_for_parent_mut(
    roots: &mut Vec<KnowledgeNode>,
    parent_node_id: Option<Uuid>,
) -> Option<&mut Vec<KnowledgeNode>> {
    match parent_node_id {
        None => Some(roots),
        Some(parent_node_id) => find_node_mut(roots, parent_node_id).map(|node| &mut node.children),
    }
}

fn find_node_mut(nodes: &mut [KnowledgeNode], node_id: Uuid) -> Option<&mut KnowledgeNode> {
    for node in nodes {
        if node.id == node_id {
            return Some(node);
        }
        if let Some(found) = find_node_mut(&mut node.children, node_id) {
            return Some(found);
        }
    }
    None
}

fn find_node_path(nodes: &[KnowledgeNode], node_id: Uuid) -> Option<Vec<Uuid>> {
    fn visit(nodes: &[KnowledgeNode], node_id: Uuid, path: &mut Vec<Uuid>) -> bool {
        for node in nodes {
            path.push(node.id);
            if node.id == node_id || visit(&node.children, node_id, path) {
                return true;
            }
            path.pop();
        }
        false
    }

    let mut path = Vec::new();
    visit(nodes, node_id, &mut path).then_some(path)
}

fn normalized_title(value: &str) -> String {
    value.trim().to_lowercase()
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    value.chars().take(max_chars).collect()
}

fn redact_original_text(value: &str) -> String {
    let mut redactor = PrivacyRedactor::default();
    redact_text_with_redactor(value, &mut redactor)
}

/// Produces the exact local-only privacy preview used by outbound AI calls.
/// The returned text may be shown and further edited by the user; the source
/// text is never modified by this function.
pub fn redact_sensitive_text(value: &str) -> String {
    redact_original_text(value)
}

/// Runs deterministic, content-free contract fixtures through the exact
/// parsers and validators compiled into the production AI module.
pub fn run_contract_harness() -> AiContractHarnessReport {
    let mut report = AiContractHarnessReport {
        schema_version: 1,
        total: 0,
        passed: 0,
        failures: Vec::new(),
    };

    let valid_planning = r#"{
        "summary":"合成月报步骤",
        "tags":["月报","步骤"],
        "placement":{"action":"create_path","parent_node_id":null,"nodes":[
            {"title":"业务运营"},{"title":"月报流程"}
        ]}
    }"#;
    record_harness_case(
        &mut report,
        "planning_valid",
        parse_planning_decision(valid_planning).map(|_| ()),
    );
    record_harness_expected_contract(
        &mut report,
        "planning_no_object",
        parse_planning_decision("no structured object"),
        AiContractError::JsonObjectNotFound,
    );
    record_harness_expected_contract(
        &mut report,
        "planning_unbalanced",
        parse_planning_decision("{\"summary\":\"truncated\""),
        AiContractError::JsonUnbalanced,
    );
    record_harness_expected_contract(
        &mut report,
        "planning_schema",
        parse_planning_decision("{\"unexpected\":true}"),
        AiContractError::JsonSchema,
    );

    let valid_edit = r#"{
        "content_text":"操作步骤\n\n1. 打开设置\n2. 保存配置",
        "content_document":{"schema_version":1,"engine":"shiyong_blocks","document":{"blocks":[
            {"type":"heading","level":2,"text":"操作步骤"},
            {"type":"ordered_list","items":["打开设置","保存配置"]}
        ]}}
    }"#;
    record_harness_case(
        &mut report,
        "content_edit_valid",
        validate_content_edit_output(valid_edit, &HashSet::new()).map(|_| ()),
    );

    let private_edit = r#"{
        "content_text":"联系人：[PRIVATE_NAME_1]",
        "content_document":{"schema_version":1,"engine":"shiyong_blocks","document":{"blocks":[
            {"type":"paragraph","text":"联系人：[PRIVATE_NAME_1]"}
        ]}}
    }"#;
    record_harness_case(
        &mut report,
        "privacy_placeholder_preserved",
        validate_content_edit_output(
            private_edit,
            &HashSet::from(["[PRIVATE_NAME_1]".to_owned()]),
        )
        .map(|_| ()),
    );

    let valid_batch = r#"{"records":[{
        "source_ref":"r1","title":"合成记录","content":"仅用于契约测试。",
        "record_type":"procedure","fields":{},"tags":["测试","契约"],
        "path":[{"title":"工程质量"},{"title":"契约测试"}]
    }]}"#;
    record_harness_case(
        &mut report,
        "batch_replan_valid",
        parse_batch_replan_decision(valid_batch).map(|_| ()),
    );

    let repair_path_ok = parse_content_edit_result("{\"content_text\":").is_err()
        && validate_content_edit_output(valid_edit, &HashSet::new()).is_ok();
    record_harness_bool(&mut report, "bounded_repair_fixture", repair_path_ok);
    report
}

fn record_harness_case(
    report: &mut AiContractHarnessReport,
    case_id: &'static str,
    result: Result<(), AiClientError>,
) {
    report.total = report.total.saturating_add(1);
    match result {
        Ok(()) => report.passed = report.passed.saturating_add(1),
        Err(error) => report.failures.push(AiContractHarnessFailure {
            case_id: case_id.to_owned(),
            error_code: harness_error_code(&error).to_owned(),
        }),
    }
}

fn record_harness_expected_contract<T>(
    report: &mut AiContractHarnessReport,
    case_id: &'static str,
    result: Result<T, AiClientError>,
    expected: AiContractError,
) {
    record_harness_bool(
        report,
        case_id,
        matches!(result, Err(AiClientError::Contract(actual)) if actual == expected),
    );
}

fn record_harness_bool(report: &mut AiContractHarnessReport, case_id: &'static str, passed: bool) {
    report.total = report.total.saturating_add(1);
    if passed {
        report.passed = report.passed.saturating_add(1);
    } else {
        report.failures.push(AiContractHarnessFailure {
            case_id: case_id.to_owned(),
            error_code: "expectation_failed".to_owned(),
        });
    }
}

fn harness_error_code(error: &AiClientError) -> &'static str {
    match error {
        AiClientError::Contract(detail) => detail.code(),
        AiClientError::InvalidResponse(_) => "invalid_response",
        AiClientError::Domain(_) => "domain_validation",
        _ => "unexpected_error",
    }
}

fn redact_text_with_redactor(value: &str, redactor: &mut PrivacyRedactor) -> String {
    let mut output = String::with_capacity(value.len());
    for (index, line) in value.split('\n').enumerate() {
        if index > 0 {
            output.push('\n');
        }
        let (line, carriage_return) = line
            .strip_suffix('\r')
            .map_or((line, false), |line| (line, true));
        output.push_str(&redactor.redact_line(line));
        if carriage_return {
            output.push('\r');
        }
    }
    output
}

fn prepare_outbound_text(value: &str, privacy_mode: bool) -> String {
    if privacy_mode {
        redact_original_text(value)
    } else {
        value.to_owned()
    }
}

fn prepare_outbound_text_with_redactor(
    value: &str,
    privacy_mode: bool,
    redactor: &mut PrivacyRedactor,
) -> String {
    if privacy_mode {
        redact_text_with_redactor(value, redactor)
    } else {
        value.to_owned()
    }
}

#[derive(Default)]
struct PrivacyRedactor {
    replacements: HashMap<String, String>,
    counters: HashMap<&'static str, usize>,
}

impl PrivacyRedactor {
    fn redact_line(&mut self, line: &str) -> String {
        if let Some((delimiter_index, delimiter)) = sensitive_assignment_delimiter(line) {
            let value_index = delimiter_index + delimiter.len_utf8();
            let value = line[value_index..].trim();
            if !value.is_empty() {
                let mut redacted = line[..value_index].to_owned();
                redacted.push(' ');
                let kind = if looks_like_phone_number(value) {
                    "NUMBER"
                } else {
                    "CREDENTIAL"
                };
                redacted.push_str(&self.placeholder(kind, value));
                return redacted;
            }
        }
        if let Some((prefix, value)) = sensitive_whitespace_assignment(line) {
            let mut redacted = prefix.to_owned();
            redacted.push(' ');
            let kind = if looks_like_phone_number(value) {
                "NUMBER"
            } else {
                "CREDENTIAL"
            };
            redacted.push_str(&self.placeholder(kind, value));
            return redacted;
        }
        let trimmed = line.trim();
        if !trimmed.chars().any(char::is_whitespace)
            && (contains_ipv4_like_token(trimmed) || contains_ipv6_like_token(trimmed))
        {
            return self.placeholder("IP", trimmed);
        }
        if looks_like_phone_number(trimmed) {
            return self.placeholder("NUMBER", trimmed);
        }
        self.redact_tokens(line)
    }

    fn redact_tokens(&mut self, line: &str) -> String {
        let mut output = String::with_capacity(line.len());
        let mut token_start = 0usize;
        for (index, character) in line.char_indices() {
            if !character.is_whitespace() {
                continue;
            }
            output.push_str(&self.redact_token(&line[token_start..index]));
            output.push(character);
            token_start = index + character.len_utf8();
        }
        output.push_str(&self.redact_token(&line[token_start..]));
        output
    }

    fn redact_token(&mut self, token: &str) -> String {
        if token.is_empty() {
            return String::new();
        }
        let (prefix, core, suffix) = token_affixes(token);
        if core.is_empty() {
            return token.to_owned();
        }
        let lower = core.to_ascii_lowercase();
        let kind = if [
            "http://",
            "https://",
            "jdbc:",
            "mongodb://",
            "postgres://",
            "postgresql://",
            "mysql://",
            "redis://",
        ]
        .iter()
        .any(|scheme| lower.contains(scheme))
            || looks_like_url(core)
        {
            Some("URL")
        } else if looks_like_email(core) {
            Some("EMAIL")
        } else if contains_ipv4_like_token(core) || contains_ipv6_like_token(core) {
            Some("IP")
        } else if has_long_digit_run(core, 8) || looks_like_phone_number(core) {
            Some("NUMBER")
        } else if looks_like_secret_token(core) {
            Some("VALUE")
        } else {
            None
        };
        kind.map_or_else(
            || token.to_owned(),
            |kind| format!("{prefix}{}{suffix}", self.placeholder(kind, core)),
        )
    }

    fn placeholder(&mut self, kind: &'static str, value: &str) -> String {
        let key = format!("{kind}\0{value}");
        if let Some(existing) = self.replacements.get(&key) {
            return existing.clone();
        }
        let counter = self.counters.entry(kind).or_default();
        *counter += 1;
        let placeholder = format!("[PRIVATE_{kind}_{counter}]");
        self.replacements.insert(key, placeholder.clone());
        placeholder
    }
}

fn sensitive_assignment_delimiter(line: &str) -> Option<(usize, char)> {
    let (delimiter_index, delimiter) = line
        .char_indices()
        .find(|(_, character)| matches!(character, '=' | ':' | '：'))?;
    contains_sensitive_keyword(&line[..delimiter_index]).then_some((delimiter_index, delimiter))
}

fn sensitive_whitespace_assignment(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let key_end = trimmed.find(char::is_whitespace)?;
    let key = &trimmed[..key_end];
    let normalized_key = key.trim_start_matches('-');
    let lower = normalized_key.to_ascii_lowercase();
    let sensitive_key = [
        "password",
        "passwd",
        "pwd",
        "token",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "cookie",
        "username",
        "user_name",
        "account",
        "phone",
        "mobile",
        "telephone",
    ]
    .contains(&lower.as_str())
        || [
            "密码",
            "口令",
            "密钥",
            "令牌",
            "账号",
            "用户名",
            "手机号",
            "电话",
            "联系电话",
        ]
        .contains(&normalized_key);
    if !sensitive_key {
        return None;
    }

    let value = trimmed[key_end..].trim();
    (!value.is_empty()).then_some((&line[..line.len() - trimmed.len() + key_end], value))
}

fn contains_sensitive_keyword(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "pwd",
        "token",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "cookie",
        "username",
        "user_name",
        "account",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword))
        || ["密码", "口令", "密钥", "令牌", "账号", "用户名"]
            .iter()
            .any(|keyword| value.contains(keyword))
}

fn token_affixes(token: &str) -> (&str, &str, &str) {
    let Some((start, _)) = token
        .char_indices()
        .find(|(_, character)| !is_token_boundary(*character))
    else {
        return (token, "", "");
    };
    let (end, character) = token
        .char_indices()
        .rev()
        .find(|(_, character)| !is_token_boundary(*character))
        .expect("token has a non-boundary character");
    let end = end + character.len_utf8();
    (&token[..start], &token[start..end], &token[end..])
}

fn is_token_boundary(character: char) -> bool {
    matches!(
        character,
        ',' | ';'
            | ':'
            | '"'
            | '\''
            | '('
            | ')'
            | '<'
            | '>'
            | '['
            | ']'
            | '{'
            | '}'
            | '.'
            | '!'
            | '?'
            | '，'
            | '；'
            | '：'
            | '。'
            | '！'
            | '？'
            | '（'
            | '）'
            | '【'
            | '】'
            | '《'
            | '》'
    )
}

fn looks_like_url(value: &str) -> bool {
    let Some((scheme, remainder)) = value.split_once("://") else {
        return false;
    };
    !scheme.is_empty()
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        && !remainder.is_empty()
}

fn looks_like_email(value: &str) -> bool {
    let value = value.trim_matches(|character: char| {
        matches!(character, ',' | ';' | '"' | '\'' | '(' | ')' | '<' | '>')
    });
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !domain.ends_with('.')
}

fn looks_like_secret_token(value: &str) -> bool {
    let value = value.trim_matches(|character: char| !character.is_ascii_alphanumeric());
    value.len() >= 24
        && value.is_ascii()
        && value.bytes().any(|byte| byte.is_ascii_alphabetic())
        && value.bytes().any(|byte| byte.is_ascii_digit())
}

fn contains_ipv6_like_token(value: &str) -> bool {
    value
        .split(|character: char| {
            !(character.is_ascii_hexdigit() || matches!(character, ':' | '[' | ']'))
        })
        .map(|token| token.trim_matches(['[', ']']))
        .any(|token| {
            token.matches(':').count() >= 2
                && token
                    .chars()
                    .all(|character| character.is_ascii_hexdigit() || character == ':')
        })
}

fn looks_like_phone_number(value: &str) -> bool {
    let value = value
        .trim_matches(|character: char| matches!(character, ',' | ';' | '"' | '\'' | '<' | '>'));
    let digit_count = value.chars().filter(char::is_ascii_digit).count();
    digit_count >= 8
        && value.chars().all(|character| {
            character.is_ascii_digit()
                || character.is_whitespace()
                || matches!(character, '+' | '-' | '(' | ')' | '.')
        })
}

/// Safe, bounded metadata extracted from an OpenAI-compatible HTTP error.
///
/// Provider messages and response bodies are deliberately excluded because
/// they may echo note content, credentials, or other sensitive request data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderHttpError {
    pub status: StatusCode,
    pub code: Option<String>,
    pub error_type: Option<String>,
}

impl ProviderHttpError {
    fn status_only(status: StatusCode) -> Self {
        Self {
            status,
            code: None,
            error_type: None,
        }
    }
}

impl fmt::Display for ProviderHttpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "HTTP {}", self.status.as_u16())?;
        if let Some(code) = &self.code {
            write!(formatter, " code={code}")?;
        }
        if let Some(error_type) = &self.error_type {
            write!(formatter, " type={error_type}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum AiClientError {
    #[error("AI enrichment is disabled")]
    Disabled,
    #[error("only the openai_compatible provider adapter is supported")]
    UnsupportedProvider,
    #[error("AI provider base URL is invalid")]
    InvalidBaseUrl,
    #[error("embedding input must not be empty")]
    EmptyInput,
    #[error("batch planning input exceeds the complete-original-text limit")]
    BatchInputTooLarge,
    #[error("content edit input exceeds the supported source-text limit")]
    ContentEditInputTooLarge,
    #[error("embedding provider is not configured")]
    EmbeddingNotConfigured,
    #[error("AI service returned {0}")]
    HttpStatus(ProviderHttpError),
    #[error("AI transport failed")]
    Transport(#[from] reqwest::Error),
    #[error("AI response is invalid: {0}")]
    InvalidResponse(&'static str),
    #[error("AI response exceeded the allowed size")]
    ResponseTooLarge,
    #[error("AI response was truncated before the JSON completed")]
    OutputTruncated,
    #[error("AI response violates the structured-output contract: {0}")]
    Contract(AiContractError),
    #[error("embedding dimension mismatch: expected {expected}, got {actual}")]
    EmbeddingDimensions { expected: usize, actual: usize },
    #[error("AI selected a knowledge node that is not in the current plan")]
    UnknownKnowledgeNode,
    #[error("AI proposed an empty knowledge path")]
    EmptyProposedPath,
    #[error("AI planning context could not be encoded")]
    ContextEncoding(#[from] serde_json::Error),
    #[error(transparent)]
    Domain(#[from] DomainError),
}

impl AiClientError {
    fn is_repairable_contract(&self) -> bool {
        matches!(self, Self::Contract(_))
            || matches!(
                self,
                Self::InvalidResponse(detail)
                    if *detail != "content edit response removed a privacy placeholder"
            )
            || matches!(
                self,
                Self::UnknownKnowledgeNode | Self::EmptyProposedPath | Self::Domain(_)
            )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum AiContractError {
    #[error("no JSON object was found")]
    JsonObjectNotFound,
    #[error("the JSON object was not closed")]
    JsonUnbalanced,
    #[error("the JSON response has invalid syntax")]
    JsonSyntax,
    #[error("the JSON response ended early")]
    JsonEof,
    #[error("the JSON response does not match the required fields and types")]
    JsonSchema,
    #[error("the JSON parser reported an I/O category")]
    JsonIo,
    #[error("a proposed knowledge title is empty")]
    EmptyTitle,
}

impl AiContractError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::JsonObjectNotFound => "json_object_not_found",
            Self::JsonUnbalanced => "json_unbalanced",
            Self::JsonSyntax => "json_syntax",
            Self::JsonEof => "json_eof",
            Self::JsonSchema => "json_schema",
            Self::JsonIo => "json_io",
            Self::EmptyTitle => "empty_title",
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use shiyong_domain::{AiStatus, NoteSource};

    use super::*;

    fn settings(base_url: &str) -> AiSettings {
        AiSettings {
            schema_version: shiyong_domain::AI_SETTINGS_SCHEMA_VERSION,
            enabled: true,
            privacy_mode: false,
            provider: shiyong_domain::AiProviderSettings {
                kind: "openai_compatible".into(),
                base_url: base_url.into(),
                chat_model: "chat-model".into(),
                embedding_model: None,
                embedding_dimensions: None,
            },
            embedding: Some(shiyong_domain::EmbeddingProviderSettings {
                kind: "openai_compatible".into(),
                base_url: base_url.into(),
                model: "embedding-model".into(),
                dimensions: 3,
            }),
            request: shiyong_domain::AiRequestSettings::default(),
            retrieval: shiyong_domain::RetrievalSettings::default(),
        }
    }

    fn note(note_id: Uuid) -> Note {
        Note {
            id: note_id,
            original_text: "SELECT * FROM monthly_sales".into(),
            content_text: "SELECT * FROM monthly_sales".into(),
            content_document: None,
            purpose: "月度销售报表".into(),
            ai_summary: None,
            ai_tags: Vec::new(),
            ai_status: AiStatus::Queued,
            ai_error_code: None,
            ai_error_stage: None,
            placement: None,
            source: NoteSource {
                app: None,
                title: None,
                url: None,
            },
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn appends_v1_for_origin_and_preserves_configured_v1_path() {
        let origin = parse_base_url("https://api.example.com").unwrap();
        assert_eq!(
            api_endpoint(&origin, EMBEDDINGS_ENDPOINT).unwrap().as_str(),
            "https://api.example.com/v1/embeddings"
        );

        let versioned = parse_base_url("http://localhost:11434/v1/").unwrap();
        assert_eq!(
            api_endpoint(&versioned, CHAT_COMPLETIONS_ENDPOINT)
                .unwrap()
                .as_str(),
            "http://localhost:11434/v1/chat/completions"
        );
    }

    #[test]
    fn rejects_url_credentials_query_and_fragment() {
        assert!(parse_base_url("http://api.example.com/v1").is_err());
        assert!(parse_base_url("https://user:secret@example.com/v1").is_err());
        assert!(parse_base_url("https://example.com/v1?token=secret").is_err());
        assert!(parse_base_url("https://example.com/v1#fragment").is_err());
    }

    #[test]
    fn text_only_client_does_not_require_an_embedding_endpoint() {
        let mut settings = settings("https://api.example.com/v1");
        settings.embedding = None;
        let client = OpenAiClient::new(settings).unwrap();

        assert!(client.embedding_base_url.is_none());
        assert!(client.settings().effective_embedding().is_none());
    }

    #[test]
    fn embedding_request_serializes_model_input_and_dimensions() {
        let request = EmbeddingRequest {
            model: "embed-v1",
            input: "测试".into(),
            dimensions: 768,
        };
        let value = serde_json::to_value(request).unwrap();
        assert_eq!(value["model"], "embed-v1");
        assert_eq!(value["input"], "测试");
        assert_eq!(value["dimensions"], 768);
    }

    #[test]
    fn provider_http_error_retains_only_safe_classifiers() {
        let error = parse_provider_http_error(
            StatusCode::SERVICE_UNAVAILABLE,
            br#"{
                "error": {
                    "message": "secret-key and private note text",
                    "type": "AgnesAI_error",
                    "code": "model_not_found"
                }
            }"#,
        );

        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error.code.as_deref(), Some("model_not_found"));
        assert_eq!(error.error_type.as_deref(), Some("AgnesAI_error"));
        let rendered = format!("{error:?} {error}");
        assert!(!rendered.contains("secret-key"));
        assert!(!rendered.contains("private note text"));
    }

    #[test]
    fn provider_http_error_discards_invalid_or_oversized_bodies() {
        let invalid = parse_provider_http_error(StatusCode::BAD_REQUEST, b"not-json");
        assert_eq!(
            invalid,
            ProviderHttpError::status_only(StatusCode::BAD_REQUEST)
        );

        let oversized = vec![b'x'; MAX_PROVIDER_ERROR_RESPONSE_BYTES + 1];
        let oversized = parse_provider_http_error(StatusCode::BAD_GATEWAY, &oversized);
        assert_eq!(
            oversized,
            ProviderHttpError::status_only(StatusCode::BAD_GATEWAY)
        );
    }

    #[test]
    fn provider_http_error_drops_unsafe_fields_independently() {
        let error = parse_provider_http_error(
            StatusCode::TOO_MANY_REQUESTS,
            br#"{"error":{"code":"contains private prose","type":"rate_limit_error"}}"#,
        );
        assert_eq!(error.code, None);
        assert_eq!(error.error_type.as_deref(), Some("rate_limit_error"));

        let numeric = parse_provider_http_error(
            StatusCode::BAD_REQUEST,
            br#"{"error":{"code":42901,"type":"quota_error"}}"#,
        );
        assert_eq!(numeric.code.as_deref(), Some("42901"));
        assert_eq!(numeric.error_type.as_deref(), Some("quota_error"));
    }

    #[test]
    fn parses_plain_and_fenced_strict_json() {
        let node_id = Uuid::new_v4();
        let json = format!(
            r#"{{"summary":"月报 SQL","tags":["SQL"],"placement":{{"action":"use_existing","node_id":"{node_id}","reason":"相同用途"}}}}"#
        );
        assert!(parse_planning_decision(&json).is_ok());
        assert!(parse_planning_decision(&format!("```json\n{json}\n```")).is_ok());
        assert!(parse_planning_decision(&format!("result: {json}")).is_ok());
    }

    #[test]
    fn classifies_structured_output_failures_without_retaining_response_text() {
        assert!(matches!(
            parse_planning_decision("模型没有返回对象"),
            Err(AiClientError::Contract(AiContractError::JsonObjectNotFound))
        ));
        assert!(matches!(
            parse_planning_decision("{\"summary\":\"未闭合\""),
            Err(AiClientError::Contract(AiContractError::JsonUnbalanced))
        ));
        assert!(matches!(
            parse_planning_decision("{\"unexpected\":true}"),
            Err(AiClientError::Contract(AiContractError::JsonSchema))
        ));
    }

    #[test]
    fn structured_chat_request_serializes_json_mode_only_when_enabled() {
        let request = ChatCompletionRequest {
            model: "chat-model",
            temperature: 0.0,
            max_tokens: 100,
            response_format: Some(ChatResponseFormat::json_object()),
            messages: [
                ChatMessage {
                    role: "system",
                    content: "system",
                },
                ChatMessage {
                    role: "user",
                    content: "user",
                },
            ],
        };
        let value = serde_json::to_value(request).unwrap();
        assert_eq!(value["response_format"]["type"], "json_object");
    }

    #[test]
    fn extracts_json_after_reasoning_and_provider_preamble() {
        let node_id = Uuid::new_v4();
        let json = format!(
            r#"{{"summary":"月报 SQL","tags":["SQL","月报"],"placement":{{"action":"use_existing","node_id":"{node_id}"}}}}"#
        );
        let wrapped = format!(
            "<think>先分析资料，但不要把推理当作结果</think>\n下面是结构化结果：\n```\n{json}\n```\n"
        );
        let result = parse_planning_decision(&wrapped).unwrap();
        assert_eq!(result.summary, "月报 SQL");
    }

    #[test]
    fn extracts_balanced_json_without_touching_braces_inside_strings() {
        let node_id = Uuid::new_v4();
        let json = format!(
            r#"{{"summary":"包含 {{大括号}} 的说明","tags":["标签一","标签二"],"placement":{{"action":"use_existing","node_id":"{node_id}"}}}}"#
        );
        let result = parse_planning_decision(&format!("模型说明：{json}\n完成")).unwrap();
        assert_eq!(result.summary, "包含 {大括号} 的说明");
    }

    #[test]
    fn accepts_reasoning_content_when_compatible_provider_omits_content() {
        let response = ChatCompletionResponse {
            choices: vec![ChatChoice {
                message: ChatResponseMessage {
                    content: None,
                    reasoning_content: Some("{\"ok\":true}".to_owned()),
                },
                finish_reason: None,
            }],
        };
        assert_eq!(
            first_chat_content(&response, "missing").unwrap(),
            "{\"ok\":true}"
        );
    }

    #[test]
    fn applies_existing_node_and_domain_validates_result() {
        let note_id = Uuid::new_v4();
        let node_id = Uuid::new_v4();
        let plan = KnowledgePlan {
            schema_version: shiyong_domain::KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![KnowledgeNode {
                id: node_id,
                title: "SQL".into(),
                description: None,
                record_ids: Vec::new(),
                children: Vec::new(),
            }],
        };
        let decision = parse_planning_decision(&format!(
            r#"{{"summary":"月报 SQL","tags":["SQL","月报"],"placement":{{"action":"use_existing","node_id":"{node_id}"}}}}"#
        ))
        .unwrap();

        let result =
            apply_planning_decision(note_id, &plan, decision, &HashSet::from([node_id])).unwrap();
        assert_eq!(result.placement.path, vec![node_id]);
        assert_eq!(result.plan.roots[0].record_ids, vec![note_id]);
        result.validate_for(note_id).unwrap();
    }

    #[test]
    fn rejects_existing_node_that_was_not_disclosed_in_request_context() {
        let note_id = Uuid::new_v4();
        let node_id = Uuid::new_v4();
        let plan = KnowledgePlan {
            schema_version: shiyong_domain::KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![KnowledgeNode {
                id: node_id,
                title: "未发送给模型的节点".into(),
                description: None,
                record_ids: Vec::new(),
                children: Vec::new(),
            }],
        };
        let decision = parse_planning_decision(&format!(
            r#"{{"summary":"摘要","tags":["标签一","标签二"],"placement":{{"action":"use_existing","node_id":"{node_id}"}}}}"#
        ))
        .unwrap();

        assert!(matches!(
            apply_planning_decision(note_id, &plan, decision, &HashSet::new()),
            Err(AiClientError::UnknownKnowledgeNode)
        ));
    }

    #[test]
    fn create_path_reuses_case_insensitive_sibling_title() {
        let note_id = Uuid::new_v4();
        let root_id = Uuid::new_v4();
        let plan = KnowledgePlan {
            schema_version: shiyong_domain::KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![KnowledgeNode {
                id: root_id,
                title: "办公工具".into(),
                description: None,
                record_ids: Vec::new(),
                children: vec![KnowledgeNode {
                    id: Uuid::new_v4(),
                    title: "Excel".into(),
                    description: None,
                    record_ids: Vec::new(),
                    children: Vec::new(),
                }],
            }],
        };
        let excel_id = plan.roots[0].children[0].id;
        let decision = parse_planning_decision(
            &format!(r#"{{"summary":"表格公式","tags":["Excel","公式"],"placement":{{"action":"create_path","parent_node_id":"{root_id}","nodes":[{{"title":" excel ","description":null}}],"reason":"已有同类"}}}}"#),
        )
        .unwrap();

        let result =
            apply_planning_decision(note_id, &plan, decision, &HashSet::from([root_id])).unwrap();
        assert_eq!(result.plan.roots.len(), 1);
        assert_eq!(result.placement.node_id, excel_id);
        assert_eq!(result.plan.roots[0].children[0].record_ids, vec![note_id]);
    }

    #[test]
    fn planning_context_is_bounded_without_rewriting_local_note() {
        let note_id = Uuid::new_v4();
        let note = note(note_id);
        let fragments = (0..40)
            .map(|_| RetrievedFragment {
                note_id: Uuid::new_v4(),
                node_id: None,
                path_titles: vec!["x".repeat(500); 30],
                summary: Some("s".repeat(1_000)),
                text: "t".repeat(2_000),
                cosine_distance: Some(0.2),
            })
            .collect::<Vec<_>>();
        let settings = settings("https://api.example.com/v1");
        let context =
            build_planning_context(&note, &fragments, &KnowledgePlan::default(), &settings);

        assert_eq!(
            context.retrieved_candidates.len(),
            settings.retrieval.max_fragments
        );
        assert_eq!(context.retrieved_candidates[0].text.chars().count(), 800);
        assert_eq!(context.retrieved_candidates[0].path_titles.len(), 16);
        assert_eq!(note.original_text, "SELECT * FROM monthly_sales");
    }

    #[test]
    fn privacy_redactor_handles_whitespace_credentials_and_spaced_numbers() {
        let redacted = redact_original_text(
            "--password hunter2\nAuthorization Bearer short-token\n手机号 138 0013 8000\namy@corp.io.\n10.0.0.1.\nsftp://alice:hunter@server/x\n说明：请重置密码",
        );

        assert!(!redacted.contains("hunter2"));
        assert!(!redacted.contains("short-token"));
        assert!(!redacted.contains("138 0013 8000"));
        assert!(!redacted.contains("amy@corp.io"));
        assert!(!redacted.contains("10.0.0.1"));
        assert!(!redacted.contains("alice:hunter@server"));
        assert!(redacted.contains("说明：请重置密码"));
        assert!(redacted.contains("[PRIVATE_CREDENTIAL_1]"));
        assert!(redacted.contains("[PRIVATE_CREDENTIAL_2]"));
        assert!(redacted.contains("[PRIVATE_NUMBER_1]"));
    }

    #[test]
    fn privacy_mode_redacts_all_batch_user_text_with_stable_placeholders() {
        let note_id = Uuid::new_v4();
        let mut source = note(note_id);
        source.original_text = "数据库地址 10.20.30.40".into();
        source.content_text = source.original_text.clone();
        source.purpose = "访问 https://internal.example.test".into();
        source.ai_summary = Some("联系人 admin@example.test".into());
        source.ai_tags = vec!["10.20.30.40".into()];
        source.source.app = Some("https://internal.example.test".into());
        let plan = KnowledgePlan {
            schema_version: shiyong_domain::KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![KnowledgeNode {
                id: Uuid::new_v4(),
                title: "10.20.30.40".into(),
                description: None,
                record_ids: vec![Uuid::new_v4()],
                children: Vec::new(),
            }],
        };

        let context =
            build_batch_replan_context(&[source], &plan, &[], MAX_STRUCTURED_RECORDS, true);
        let encoded = serde_json::to_string(&context).unwrap();

        assert!(!encoded.contains("10.20.30.40"));
        assert!(!encoded.contains("https://internal.example.test"));
        assert!(!encoded.contains("admin@example.test"));
        assert!(encoded.matches("[PRIVATE_IP_1]").count() >= 2);
        assert_eq!(encoded.matches("[PRIVATE_URL_1]").count(), 2);
        assert!(encoded.contains("[PRIVATE_EMAIL_1]"));
    }

    #[test]
    fn partitions_large_replans_without_truncating_source_notes() {
        let mut first = note(Uuid::new_v4());
        first.original_text = "a".repeat(90_000);
        first.content_text = first.original_text.clone();
        let mut second = note(Uuid::new_v4());
        second.original_text = "b".repeat(40_000);
        second.content_text = second.original_text.clone();
        let notes = vec![first, second];

        let batches = partition_replan_notes(&notes, false);
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0][0].original_text.chars().count(), 90_000);
        assert_eq!(batches[1][0].original_text.chars().count(), 40_000);
    }

    #[test]
    fn privacy_mode_redacts_batch_related_context() {
        let source = note(Uuid::new_v4());
        let related = RetrievedFragment {
            note_id: Uuid::new_v4(),
            node_id: None,
            path_titles: vec!["服务 10.20.30.40".into()],
            summary: Some("联系 admin@example.test".into()),
            text: "访问 sftp://internal.example.test/private".into(),
            cosine_distance: Some(0.12),
        };

        let context = build_batch_replan_context(
            &[source],
            &KnowledgePlan::default(),
            &[related],
            MAX_STRUCTURED_RECORDS,
            true,
        );
        let encoded = serde_json::to_string(&context).unwrap();

        assert!(!encoded.contains("10.20.30.40"));
        assert!(!encoded.contains("admin@example.test"));
        assert!(!encoded.contains("internal.example.test"));
        assert_eq!(context.related_context.len(), 1);
    }

    #[test]
    fn content_edit_context_redacts_every_user_text_field_before_serialization() {
        let mut source = note(Uuid::new_v4());
        source.original_text = "账号 admin@example.test，地址 10.20.30.40".into();
        source.content_text = "访问 https://internal.example.test/private".into();
        source.purpose = "保存 token=secret-value".into();
        let related = RetrievedFragment {
            note_id: Uuid::new_v4(),
            node_id: None,
            path_titles: vec!["服务 10.20.30.40".into()],
            summary: Some("联系人 admin@example.test".into()),
            text: "相关 https://internal.example.test/context".into(),
            cosine_distance: Some(0.1),
        };
        let mut private_settings = settings("https://api.example.com/v1");
        private_settings.privacy_mode = true;

        let context = build_content_edit_context(
            &source,
            "整理 admin@example.test 的配置",
            &[related],
            &private_settings,
        )
        .unwrap();
        let encoded = serde_json::to_string(&context).unwrap();

        assert!(!encoded.contains("admin@example.test"));
        assert!(!encoded.contains("10.20.30.40"));
        assert!(!encoded.contains("internal.example.test"));
        assert!(!encoded.contains("secret-value"));
        assert!(encoded.contains("[PRIVATE_"));
        assert_eq!(
            source.original_text,
            "账号 admin@example.test，地址 10.20.30.40"
        );
    }

    #[test]
    fn content_edit_context_distinguishes_format_only_from_directed_edits() {
        let source = note(Uuid::new_v4());
        let settings = settings("https://api.example.com/v1");

        let format_only =
            build_content_edit_context(&source, DEFAULT_AI_EDIT_INSTRUCTION, &[], &settings)
                .unwrap();
        assert_eq!(format_only.edit_intent, ContentEditIntent::FormatOnly);
        assert_eq!(format_only.current_content_text, source.content_text);

        let directed = build_content_edit_context(&source, "整理成步骤", &[], &settings).unwrap();
        assert_eq!(directed.edit_intent, ContentEditIntent::Directed);

        let encoded = serde_json::to_value(format_only).unwrap();
        assert_eq!(encoded["edit_intent"], "format_only");
        assert_eq!(encoded["current_content_text"], source.content_text);
    }

    #[test]
    fn format_only_prompt_requires_editor_visible_structure_without_rewriting() {
        assert!(CONTENT_EDIT_SYSTEM_PROMPT.contains("不得摘要、删减、扩写、改写措辞"));
        assert!(CONTENT_EDIT_SYSTEM_PROMPT.contains("必须按语义拆成多个可见 block"));
        assert!(CONTENT_EDIT_SYSTEM_PROMPT.contains("不得把全部内容原样包进单个 paragraph"));
    }

    #[test]
    fn parses_and_validates_strict_content_edit_result() {
        let json = r#"{
            "content_text":"操作步骤\n\n1. 打开设置\n2. 保存配置",
            "content_document":{
                "schema_version":1,
                "engine":"shiyong_blocks",
                "document":{"blocks":[
                    {"type":"heading","level":2,"text":"操作步骤"},
                    {"type":"ordered_list","items":["打开设置","保存配置"]}
                ]}
            }
        }"#;
        let result = parse_content_edit_result(json).unwrap();
        result.validate().unwrap();

        let unknown = json.replacen(
            "\"content_text\"",
            "\"unexpected\":true,\"content_text\"",
            1,
        );
        assert!(parse_content_edit_result(&unknown).is_err());
    }

    #[test]
    fn rejects_content_edit_that_drops_privacy_placeholders() {
        let result = AiContentEditResult {
            content_text: "整理后的配置".into(),
            content_document: ContentDocument {
                schema_version: shiyong_domain::CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [{"type": "paragraph", "text": "整理后的配置"}]
                }),
            },
        };
        assert!(matches!(
            ensure_private_placeholders_preserved(
                &result,
                &HashSet::from(["[PRIVATE_TOKEN_1]".to_owned()])
            ),
            Err(AiClientError::InvalidResponse(_))
        ));
    }
}
