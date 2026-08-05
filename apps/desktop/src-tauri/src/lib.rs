use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use shiyong_ai_abi::{AiContractHarnessReport, RetrievedFragment};
use shiyong_capture_abi::{
    CaptureError, CaptureEvent, CaptureFailureReason, CaptureTrigger, CapturedSelection,
};
use shiyong_domain::{
    AI_SETTINGS_SCHEMA_VERSION, AiContentEditResult, AiProviderSettings, AiRequestSettings,
    AiSettings, AiStatus, Asset, AssetKind, CheckpointNoteInput, CloseBehavior,
    CreateAssetNoteInput, CreateNoteInput, GeneralSettings, KnowledgeNode, KnowledgePlan,
    MAX_BATCH_REPLAN_NOTES, Note, NoteSummary, RetrievalSettings, StructuredKnowledgeRecord,
    UpdateNoteInput, UpdateNoteWithAssetsInput, effective_ai_edit_instruction,
};
use shiyong_storage::{EmbeddingFragment, NoteStore, SemanticMatch};
use tauri::{AppHandle, Emitter, Manager, Position, RunEvent, Runtime, Size, State, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use uuid::Uuid;

mod ai_plugin;
mod app_paths;
mod capture_plugin;
mod diagnostics;
mod native_chip;
mod secret;
mod source_icons;
mod startup;

use ai_plugin::{AiClientError, AiPluginClient as OpenAiClient};
use app_paths::AppPaths;
use capture_plugin::CapturePluginService;
use diagnostics::{AiDiagnosticStage, DiagnosticEvent, DiagnosticLogger};
use native_chip::NativeSelectionChip;

struct AppState {
    store: NoteStore,
    diagnostics: DiagnosticLogger,
    ai_planning_lock: tauri::async_runtime::Mutex<()>,
    ai_jobs: Mutex<HashMap<Uuid, Uuid>>,
    shortcut_registered: AtomicBool,
    close_to_tray: AtomicBool,
    visual_qa: bool,
}

struct CaptureState {
    pending: Mutex<Option<CapturedSelection>>,
    service: Mutex<Option<CapturePluginService>>,
    capture_ready: AtomicBool,
    plugin_status: std::sync::atomic::AtomicU8,
    shortcut_registered: AtomicBool,
    selection_popup_enabled: AtomicBool,
    last_failure: Mutex<Option<CaptureFailureReason>>,
    diagnostics: DiagnosticLogger,
    chip: NativeSelectionChip,
}

impl CaptureState {
    fn new(
        diagnostics: DiagnosticLogger,
        chip: NativeSelectionChip,
        selection_popup_enabled: bool,
    ) -> Self {
        Self {
            pending: Mutex::new(None),
            service: Mutex::new(None),
            capture_ready: AtomicBool::new(false),
            plugin_status: std::sync::atomic::AtomicU8::new(CapturePluginStatus::Loading as u8),
            shortcut_registered: AtomicBool::new(false),
            selection_popup_enabled: AtomicBool::new(selection_popup_enabled),
            last_failure: Mutex::new(None),
            diagnostics,
            chip,
        }
    }

    fn shutdown(&self) {
        match self.service.lock() {
            Ok(mut service) => {
                if let Some(mut service) = service.take() {
                    match service.shutdown() {
                        Ok(()) => self
                            .diagnostics
                            .log(DiagnosticEvent::capture_service_shutdown_succeeded()),
                        Err(error) => self
                            .diagnostics
                            .log(DiagnosticEvent::capture_service_shutdown_failed(&error)),
                    }
                }
            }
            Err(_) => self
                .diagnostics
                .log(DiagnosticEvent::capture_service_state_unavailable()),
        }
        self.capture_ready.store(false, Ordering::Release);
        self.chip.shutdown();
        self.diagnostics.shutdown();
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum CapturePluginStatus {
    Loading = 0,
    Ready = 1,
    Missing = 2,
    Failed = 3,
    Disabled = 4,
}

impl CapturePluginStatus {
    fn label(value: u8) -> &'static str {
        match value {
            value if value == Self::Ready as u8 => "ready",
            value if value == Self::Missing as u8 => "missing",
            value if value == Self::Failed as u8 => "failed",
            value if value == Self::Disabled as u8 => "disabled",
            _ => "loading",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeStatus {
    desktop_runtime: bool,
    visual_qa: bool,
    shortcut_registered: bool,
    shortcut_label: &'static str,
    selection_capture_ready: bool,
    capture_plugin_status: &'static str,
    capture_shortcut_registered: bool,
    last_capture_failure: Option<&'static str>,
    storage_mode: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CapturedSelectionPayload {
    text: String,
    source_app: Option<String>,
    source_icon: Option<String>,
    source_title: Option<String>,
}

const BROWSER_PREVIEW_TITLE_MARKER: &str = "拾用 · 本地界面预览";

fn is_browser_preview_selection(selection: &CapturedSelection) -> bool {
    let title_matches = selection
        .source_title
        .as_deref()
        .is_some_and(|title| title.contains(BROWSER_PREVIEW_TITLE_MARKER));
    if !title_matches {
        return false;
    }
    selection
        .source_executable_path
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "chrome.exe" | "msedge.exe" | "brave.exe"
            )
        })
}

fn captured_selection_payload<R: Runtime>(
    app: &AppHandle<R>,
    selection: &CapturedSelection,
) -> CapturedSelectionPayload {
    let source_icon = app.try_state::<AppPaths>().and_then(|paths| {
        source_icons::resolve(
            paths.icon_cache_dir(),
            selection.source_executable_path.as_deref(),
            selection.source_app.as_deref(),
        )
    });
    CapturedSelectionPayload {
        text: selection.text.clone(),
        source_app: selection.source_app.clone(),
        source_icon,
        source_title: selection.source_title.clone(),
    }
}

#[tauri::command]
fn get_source_app_icons<R: Runtime>(
    app: AppHandle<R>,
    source_apps: Vec<String>,
) -> HashMap<String, String> {
    app.try_state::<AppPaths>()
        .map(|paths| source_icons::lookup_by_display_names(paths.icon_cache_dir(), &source_apps))
        .unwrap_or_default()
}

#[derive(Debug, Serialize)]
struct AiConfiguration {
    settings: AiSettings,
    has_api_key: bool,
    has_embedding_api_key: bool,
}

#[derive(Debug, Deserialize)]
struct SaveAiConfigurationInput {
    settings: AiSettings,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    embedding_api_key: Option<String>,
}

#[derive(Debug, Serialize)]
struct AiConnectionTestResult {
    ok: bool,
    message: String,
    latency_ms: Option<u128>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GeneralConfiguration {
    settings: GeneralSettings,
    start_on_login_supported: bool,
    data_directory: String,
    database_path: String,
    log_directory: String,
    version: &'static str,
}

fn build_general_configuration(
    settings: GeneralSettings,
    state: &AppState,
    paths: &AppPaths,
) -> GeneralConfiguration {
    GeneralConfiguration {
        settings,
        start_on_login_supported: cfg!(windows) && !state.visual_qa,
        data_directory: paths.data_dir().to_string_lossy().into_owned(),
        database_path: paths.database_path().to_string_lossy().into_owned(),
        log_directory: paths.log_dir().to_string_lossy().into_owned(),
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[tauri::command]
fn get_general_configuration(
    state: State<'_, AppState>,
    paths: State<'_, AppPaths>,
) -> Result<GeneralConfiguration, String> {
    let settings = state
        .store
        .get_general_settings()
        .map_err(|_| "无法读取通用设置。".to_owned())?;
    Ok(build_general_configuration(settings, &state, &paths))
}

#[tauri::command]
fn save_general_configuration(
    app: AppHandle,
    state: State<'_, AppState>,
    capture: State<'_, CaptureState>,
    paths: State<'_, AppPaths>,
    settings: GeneralSettings,
) -> Result<GeneralConfiguration, String> {
    settings
        .validate()
        .map_err(|_| "通用设置格式无效。".to_owned())?;
    let previous = state
        .store
        .get_general_settings()
        .map_err(|_| "无法读取当前通用设置。".to_owned())?;

    if !state.visual_qa {
        let executable = std::env::current_exe().map_err(|_| "无法定位拾用程序。".to_owned())?;
        startup::set_start_on_login(
            settings.start_on_login,
            &executable,
            settings.start_minimized,
        )?;
    }

    if let Err(error) = state.store.save_general_settings(&settings) {
        if !state.visual_qa
            && let Ok(executable) = std::env::current_exe()
        {
            let _ = startup::set_start_on_login(
                previous.start_on_login,
                &executable,
                previous.start_minimized,
            );
        }
        return Err(format!("无法保存通用设置：{error}"));
    }

    state.close_to_tray.store(
        settings.close_behavior == CloseBehavior::Background,
        Ordering::Release,
    );
    capture
        .selection_popup_enabled
        .store(settings.selection_popup_enabled, Ordering::Release);
    if settings.selection_popup_enabled && !state.visual_qa {
        let _ = ensure_capture_plugin(&app);
    } else if !settings.selection_popup_enabled {
        unload_capture_plugin(&capture);
        hide_selection_chip(&capture);
        if let Ok(mut pending) = capture.pending.lock() {
            *pending = None;
        }
    }

    let _ = app.emit("general-settings-updated", &settings);
    Ok(build_general_configuration(settings, &state, &paths))
}

#[derive(Debug, Serialize)]
struct SemanticIndexResult {
    indexed: usize,
    skipped: usize,
    message: String,
}

#[derive(Debug, Deserialize)]
struct ReplanKnowledgeInput {
    note_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize)]
struct ReplanKnowledgeResult {
    replanned: usize,
    structured_records: usize,
    node_count: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct NoteAiUpdatedPayload {
    note_id: Uuid,
    status: &'static str,
}

fn default_ai_settings() -> AiSettings {
    AiSettings {
        schema_version: AI_SETTINGS_SCHEMA_VERSION,
        enabled: false,
        privacy_mode: false,
        provider: AiProviderSettings {
            kind: "openai_compatible".to_owned(),
            base_url: "https://api.openai.com/v1".to_owned(),
            chat_model: "gpt-4.1-mini".to_owned(),
            embedding_model: None,
            embedding_dimensions: None,
        },
        embedding: None,
        request: AiRequestSettings::default(),
        retrieval: RetrievalSettings::default(),
    }
}

#[tauri::command]
fn create_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: CreateNoteInput,
) -> Result<Note, String> {
    let note = state
        .store
        .create(input)
        .map_err(|_| "无法保存记录，请稍后重试。".to_owned())?;
    let _ = app.emit("notes-changed", ());
    Ok(queue_ai_enrichment(&app, note))
}

#[tauri::command]
fn create_note_checkpoint(
    state: State<'_, AppState>,
    input: CreateNoteInput,
) -> Result<Note, String> {
    state
        .store
        .create(input)
        .map_err(|_| "无法保存本地检查点，请稍后重试。".to_owned())
}

fn parse_asset_ids(asset_ids: Vec<String>) -> Result<Vec<Uuid>, String> {
    if asset_ids.is_empty() || asset_ids.len() > 20 {
        return Err("每次请添加 1 到 20 个附件。".to_owned());
    }
    asset_ids
        .into_iter()
        .map(|asset_id| asset_id.parse().map_err(|_| "附件标识无效。".to_owned()))
        .collect()
}

#[tauri::command]
fn create_note_with_assets(
    app: AppHandle,
    state: State<'_, AppState>,
    input: CreateNoteInput,
    asset_ids: Vec<String>,
) -> Result<Note, String> {
    let asset_ids = parse_asset_ids(asset_ids)?;
    let note = state
        .store
        .create_with_assets(input, &asset_ids)
        .map_err(|_| "无法保存记录和附件，请稍后重试。".to_owned())?;
    let _ = app.emit("notes-changed", ());
    Ok(queue_ai_enrichment(&app, note))
}

#[tauri::command]
fn create_note_with_assets_checkpoint(
    state: State<'_, AppState>,
    input: CreateNoteInput,
    asset_ids: Vec<String>,
) -> Result<Note, String> {
    let asset_ids = parse_asset_ids(asset_ids)?;
    state
        .store
        .create_with_assets(input, &asset_ids)
        .map_err(|_| "无法保存本地检查点和附件，请稍后重试。".to_owned())
}

#[tauri::command]
fn import_assets(
    state: State<'_, AppState>,
    paths: State<'_, AppPaths>,
    source_paths: Vec<String>,
) -> Result<Vec<Asset>, String> {
    if source_paths.is_empty() || source_paths.len() > 20 {
        return Err("每次请选择 1 到 20 个文件。".to_owned());
    }
    let import_temp = paths.asset_import_temp_dir();
    source_paths
        .into_iter()
        .map(|source_path| {
            state
                .store
                .import_asset(source_path, paths.asset_object_root(), &import_temp)
                .map_err(|error| match error {
                    shiyong_storage::StoreError::InvalidAsset(reason) => reason.to_owned(),
                    _ => "无法导入文件，请检查文件是否可读。".to_owned(),
                })
        })
        .collect()
}

#[tauri::command]
fn import_clipboard_image(
    state: State<'_, AppState>,
    paths: State<'_, AppPaths>,
    data_url: String,
) -> Result<Asset, String> {
    const MAX_CLIPBOARD_IMAGE_BYTES: usize = 25 * 1024 * 1024;
    const MAX_DATA_URL_CHARS: usize = (MAX_CLIPBOARD_IMAGE_BYTES * 4 / 3) + 1_024;
    if data_url.len() > MAX_DATA_URL_CHARS {
        return Err("剪贴板图片超过 25 MiB 限制。".to_owned());
    }
    let (header, encoded) = data_url
        .split_once(',')
        .ok_or_else(|| "剪贴板图片格式无效。".to_owned())?;
    let extension = match header {
        "data:image/png;base64" => "png",
        "data:image/jpeg;base64" => "jpg",
        "data:image/webp;base64" => "webp",
        "data:image/gif;base64" => "gif",
        "data:image/bmp;base64" => "bmp",
        _ => return Err("当前剪贴板图片格式暂不支持。".to_owned()),
    };
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "剪贴板图片格式无效。".to_owned())?;
    if bytes.is_empty() || bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err("剪贴板图片为空或超过 25 MiB 限制。".to_owned());
    }

    let temporary_root = paths
        .asset_import_temp_dir()
        .join(Uuid::new_v4().to_string());
    fs::create_dir_all(&temporary_root).map_err(|_| "无法准备图片导入目录。".to_owned())?;
    let temporary_path = temporary_root.join(format!("剪贴板图片.{extension}"));
    let import_result = fs::write(&temporary_path, bytes)
        .map_err(|_| "无法暂存剪贴板图片。".to_owned())
        .and_then(|_| {
            state
                .store
                .import_asset(
                    &temporary_path,
                    paths.asset_object_root(),
                    paths.asset_import_temp_dir(),
                )
                .map_err(|_| "无法导入剪贴板图片。".to_owned())
        });
    let _ = fs::remove_dir_all(temporary_root);
    import_result
}

#[tauri::command]
fn create_asset_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: CreateAssetNoteInput,
) -> Result<Note, String> {
    let note = state
        .store
        .create_asset_note(input)
        .map_err(|_| "无法保存附件记录，请稍后重试。".to_owned())?;
    let _ = app.emit("notes-changed", ());
    Ok(note)
}

#[tauri::command]
fn list_note_assets(state: State<'_, AppState>, note_id: String) -> Result<Vec<Asset>, String> {
    let note_id = note_id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    state
        .store
        .list_assets(note_id)
        .map_err(|_| "无法读取附件。".to_owned())
}

#[tauri::command]
fn attach_assets(
    state: State<'_, AppState>,
    note_id: String,
    asset_ids: Vec<String>,
) -> Result<Vec<Asset>, String> {
    let note_id = note_id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    if asset_ids.is_empty() || asset_ids.len() > 20 {
        return Err("每次请添加 1 到 20 个附件。".to_owned());
    }
    let asset_ids = parse_asset_ids(asset_ids)?;
    state
        .store
        .attach_assets(note_id, &asset_ids)
        .map_err(|_| "无法关联附件。".to_owned())?;
    state
        .store
        .list_assets(note_id)
        .map_err(|_| "无法读取附件。".to_owned())
}

#[tauri::command]
fn detach_asset(
    state: State<'_, AppState>,
    note_id: String,
    asset_id: String,
) -> Result<Vec<Asset>, String> {
    let note_id = note_id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let asset_id = asset_id.parse().map_err(|_| "附件标识无效。".to_owned())?;
    state
        .store
        .detach_asset(note_id, asset_id)
        .map_err(|_| "无法移除附件。".to_owned())?;
    state
        .store
        .list_assets(note_id)
        .map_err(|_| "无法读取附件。".to_owned())
}

#[tauri::command]
fn asset_preview_data_url(
    state: State<'_, AppState>,
    paths: State<'_, AppPaths>,
    asset_id: String,
) -> Result<String, String> {
    const MAX_PREVIEW_BYTES: u64 = 25 * 1024 * 1024;
    let asset_id = asset_id.parse().map_err(|_| "附件标识无效。".to_owned())?;
    let asset = state
        .store
        .get_asset(asset_id)
        .map_err(|_| "无法读取图片。".to_owned())?
        .ok_or_else(|| "附件不存在。".to_owned())?;
    if asset.kind != AssetKind::Image || asset.byte_length > MAX_PREVIEW_BYTES {
        return Err("当前附件不支持内联预览。".to_owned());
    }
    let asset_path = paths
        .asset_path(&asset.object_path)
        .ok_or_else(|| "附件路径无效。".to_owned())?;
    let bytes = fs::read(asset_path).map_err(|_| "无法读取图片。".to_owned())?;
    Ok(format!(
        "data:{};base64,{}",
        asset.mime_type,
        STANDARD.encode(bytes)
    ))
}

#[tauri::command]
fn open_asset(
    state: State<'_, AppState>,
    paths: State<'_, AppPaths>,
    asset_id: String,
) -> Result<(), String> {
    let asset_id = asset_id.parse().map_err(|_| "附件标识无效。".to_owned())?;
    let asset = state
        .store
        .get_asset(asset_id)
        .map_err(|_| "无法读取附件。".to_owned())?
        .ok_or_else(|| "附件不存在。".to_owned())?;
    let object_path = paths
        .asset_path(&asset.object_path)
        .filter(|path| path.is_file())
        .ok_or_else(|| "附件文件不存在或路径无效。".to_owned())?;
    let open_path = paths
        .asset_open_path(
            &asset.id.to_string(),
            &Uuid::new_v4().to_string(),
            &asset.original_name,
        )
        .ok_or_else(|| "附件名称无效。".to_owned())?;
    if let Some(parent) = open_path.parent() {
        fs::create_dir_all(parent).map_err(|_| "无法准备附件打开目录。".to_owned())?;
    }
    fs::copy(&object_path, &open_path).map_err(|_| "无法准备附件打开副本。".to_owned())?;
    let mut permissions = fs::metadata(&open_path)
        .map_err(|_| "无法保护附件打开副本。".to_owned())?
        .permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&open_path, permissions)
        .map_err(|_| "无法保护附件打开副本。".to_owned())?;

    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(open_path)
            .spawn()
            .map_err(|_| "无法使用系统应用打开附件。".to_owned())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = open_path;
        Err("当前平台暂不支持打开附件。".to_owned())
    }
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let url = url.trim();
    if !url.starts_with("https://github.com/") || url.chars().any(char::is_control) {
        return Err("仅允许打开 GitHub HTTPS 链接。".to_owned());
    }

    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(url)
            .spawn()
            .map_err(|_| "无法打开 GitHub 链接。".to_owned())?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|_| "无法打开 GitHub 链接。".to_owned())?;
        return Ok(());
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|_| "无法打开 GitHub 链接。".to_owned())?;
        Ok(())
    }
}

#[tauri::command]
async fn preview_privacy_redaction(text: String) -> Result<String, String> {
    OpenAiClient::redact_sensitive_text(&text)
        .await
        .map_err(|error| format!("隐私预览失败（错误代码：{}）。", error.code))
}

#[tauri::command]
async fn run_ai_contract_harness() -> Result<AiContractHarnessReport, String> {
    OpenAiClient::run_contract_harness()
        .await
        .map_err(|error| format!("AI 模块自检失败（错误代码：{}）。", error.code))
}

#[tauri::command]
fn list_notes(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<NoteSummary>, String> {
    state
        .store
        .list(limit)
        .map_err(|_| "无法读取本地记录。".to_owned())
}

#[tauri::command]
fn get_note(state: State<'_, AppState>, id: String) -> Result<Option<Note>, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    state
        .store
        .get(id)
        .map_err(|_| "无法读取本地记录。".to_owned())
}

#[tauri::command]
fn retry_ai_enrichment(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Note, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let settings = state
        .store
        .get_ai_settings()
        .map_err(|_| "无法读取 AI 配置。".to_owned())?
        .filter(|settings| settings.enabled)
        .ok_or_else(|| "请先在 AI 设置中启用并保存文本模型。".to_owned())?;
    if settings.provider.chat_model.trim().is_empty() {
        return Err("请先填写文本模型名称。".to_owned());
    }
    let note = state
        .store
        .get(id)
        .map_err(|_| "无法读取本地记录。".to_owned())?
        .ok_or_else(|| "记录不存在。".to_owned())?;
    Ok(queue_ai_enrichment(&app, note))
}

#[tauri::command]
fn update_note(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    input: UpdateNoteInput,
) -> Result<Note, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let mut jobs = state
        .ai_jobs
        .lock()
        .map_err(|_| "无法更新记录，请稍后重试。".to_owned())?;
    jobs.remove(&id);
    let note = state
        .store
        .update(id, input)
        .map_err(|_| "无法更新记录，请稍后重试。".to_owned())?;
    drop(jobs);
    let _ = app.emit("notes-changed", ());
    Ok(queue_ai_enrichment(&app, note))
}

#[tauri::command]
fn update_note_with_assets(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    input: UpdateNoteWithAssetsInput,
) -> Result<Note, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let mut jobs = state
        .ai_jobs
        .lock()
        .map_err(|_| "无法更新记录，请稍后重试。".to_owned())?;
    jobs.remove(&id);
    let note = state
        .store
        .update_with_assets(id, input)
        .map_err(|_| "无法更新记录和附件，请稍后重试。".to_owned())?;
    drop(jobs);
    let _ = app.emit("notes-changed", ());
    if note.content_text.trim().is_empty() {
        Ok(note)
    } else {
        Ok(queue_ai_enrichment(&app, note))
    }
}

#[tauri::command]
fn checkpoint_note(
    state: State<'_, AppState>,
    id: String,
    input: CheckpointNoteInput,
) -> Result<Note, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let mut jobs = state
        .ai_jobs
        .lock()
        .map_err(|_| "无法保存本地检查点，请稍后重试。".to_owned())?;
    jobs.remove(&id);
    state
        .store
        .checkpoint(id, input)
        .map_err(|_| "无法保存本地检查点，请稍后重试。".to_owned())
}

#[tauri::command]
fn checkpoint_note_with_assets(
    state: State<'_, AppState>,
    id: String,
    input: UpdateNoteWithAssetsInput,
) -> Result<Note, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let mut jobs = state
        .ai_jobs
        .lock()
        .map_err(|_| "无法保存本地检查点，请稍后重试。".to_owned())?;
    jobs.remove(&id);
    state
        .store
        .update_with_assets(id, input)
        .map_err(|_| "无法保存本地检查点和附件，请稍后重试。".to_owned())
}

#[tauri::command]
fn search_notes(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<NoteSummary>, String> {
    state
        .store
        .search(&query, limit)
        .map_err(|_| "无法搜索本地记录。".to_owned())
}

#[tauri::command]
async fn ai_edit_content(
    state: State<'_, AppState>,
    id: String,
    instruction: String,
) -> Result<AiContentEditResult, String> {
    let id = id.parse().map_err(|_| "记录标识无效。".to_owned())?;
    let instruction = effective_ai_edit_instruction(&instruction)
        .map_err(|_| "AI 编辑要求不能超过 4000 字，且不能包含空字符。".to_owned())?
        .to_owned();
    let settings = state
        .store
        .get_ai_settings()
        .map_err(|_| "无法读取 AI 配置。".to_owned())?
        .filter(|settings| settings.enabled)
        .ok_or_else(|| "请先在 AI 设置中启用并保存文本模型。".to_owned())?;
    let api_key = resolve_api_key(&state.store, None)?;
    let client = OpenAiClient::new(settings)
        .map_err(|error| AiRunFailure::from_client(AiDiagnosticStage::Configuration, error))
        .map_err(|failure| failure.user_message("AI 智能编辑"))?;
    let note = state
        .store
        .get(id)
        .map_err(|_| "无法读取待编辑资料。".to_owned())?
        .ok_or_else(|| "待编辑资料已不存在，请刷新后重试。".to_owned())?;
    let current_plan = state
        .store
        .get_knowledge_plan()
        .map_err(|_| "无法读取当前知识规划。".to_owned())?
        .unwrap_or_default();
    let candidate_limit = client
        .settings()
        .retrieval
        .max_fragments
        .saturating_mul(3)
        .max(8);
    let mut lexical = state
        .store
        .search(instruction.trim(), Some(candidate_limit))
        .map_err(|_| "无法读取相关资料。".to_owned())?;
    lexical.extend(
        state
            .store
            .search(&note.purpose, Some(candidate_limit))
            .map_err(|_| "无法读取相关资料。".to_owned())?,
    );
    let semantic = if let Some(embedding) = client.settings().effective_embedding() {
        let embedding_api_key = resolve_embedding_api_key(
            &state.store,
            None,
            api_key.as_deref(),
            same_provider_url(&client.settings().provider.base_url, &embedding.base_url),
            true,
        )
        .ok()
        .flatten();
        match client
            .create_embedding(
                &content_edit_embedding_text(&note, &instruction),
                embedding_api_key.as_deref(),
            )
            .await
        {
            Ok(vector) => state
                .store
                .search_embeddings(
                    &embedding.model,
                    &vector,
                    Some(client.settings().retrieval.max_cosine_distance),
                    Some(candidate_limit),
                )
                .unwrap_or_default(),
            Err(error) => {
                state.diagnostics.log(
                    AiRunFailure::from_client(AiDiagnosticStage::Embedding, error)
                        .to_diagnostic_event(),
                );
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let related = build_retrieved_fragments(
        &state.store,
        &std::collections::HashSet::from([note.id]),
        &current_plan,
        semantic,
        lexical,
        client.settings().retrieval.max_fragments,
    )
    .map_err(|_| "无法读取相关资料。".to_owned())?;

    client
        .edit_note_content(&note, &instruction, &related, api_key.as_deref())
        .await
        .map_err(|error| AiRunFailure::from_client(AiDiagnosticStage::Planning, error))
        .map_err(|failure| {
            state.diagnostics.log(failure.to_diagnostic_event());
            failure.user_message("AI 智能编辑")
        })
}

#[tauri::command]
fn get_ai_configuration(state: State<'_, AppState>) -> Result<AiConfiguration, String> {
    let settings = state
        .store
        .get_ai_settings()
        .map_err(|_| "无法读取 AI 配置。".to_owned())?
        .unwrap_or_else(default_ai_settings);
    let has_api_key = state
        .store
        .get_ai_secret()
        .map_err(|_| "无法读取 AI 凭据状态。".to_owned())?
        .is_some();
    let has_embedding_api_key = state
        .store
        .get_embedding_secret()
        .map_err(|_| "无法读取 Embedding 凭据状态。".to_owned())?
        .is_some();
    Ok(AiConfiguration {
        settings,
        has_api_key,
        has_embedding_api_key,
    })
}

#[tauri::command]
fn save_ai_configuration(
    state: State<'_, AppState>,
    input: SaveAiConfigurationInput,
) -> Result<AiConfiguration, String> {
    input
        .settings
        .validate()
        .map_err(|_| "AI 配置字段无效，请检查后重试。".to_owned())?;
    let previous_settings = state
        .store
        .get_ai_settings()
        .map_err(|_| "无法读取现有 AI 配置。".to_owned())?;
    let text_provider_changed = previous_settings.as_ref().is_some_and(|previous| {
        previous.provider.base_url.trim() != input.settings.provider.base_url.trim()
    });
    let previous_embedding_url = previous_settings
        .as_ref()
        .and_then(AiSettings::effective_embedding)
        .map(|embedding| embedding.base_url);
    let next_embedding_url = input
        .settings
        .effective_embedding()
        .map(|embedding| embedding.base_url);
    let embedding_provider_changed = previous_embedding_url.is_some()
        && previous_embedding_url.as_deref().map(str::trim)
            != next_embedding_url.as_deref().map(str::trim);
    let protected_secret = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(secret::protect)
        .transpose()
        .map_err(|_| "无法安全保存 API Key。".to_owned())?;
    let protected_embedding_secret = input
        .embedding_api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(secret::protect)
        .transpose()
        .map_err(|_| "无法安全保存 Embedding API Key。".to_owned())?;

    state
        .store
        .save_ai_settings(&input.settings)
        .map_err(|_| "无法保存 AI 配置。".to_owned())?;
    if let Some(protected_secret) = protected_secret {
        state
            .store
            .save_ai_secret(&protected_secret)
            .map_err(|_| "无法保存 AI 凭据。".to_owned())?;
    } else if text_provider_changed {
        state
            .store
            .clear_ai_secret()
            .map_err(|_| "无法清理旧文本模型凭据。".to_owned())?;
    }
    if input.settings.effective_embedding().is_none() {
        state
            .store
            .clear_embedding_secret()
            .map_err(|_| "无法清理 Embedding 凭据。".to_owned())?;
    } else if let Some(protected_secret) = protected_embedding_secret {
        state
            .store
            .save_embedding_secret(&protected_secret)
            .map_err(|_| "无法保存 Embedding 凭据。".to_owned())?;
    } else if embedding_provider_changed {
        state
            .store
            .clear_embedding_secret()
            .map_err(|_| "无法清理旧 Embedding 凭据。".to_owned())?;
    }

    let has_api_key = state
        .store
        .get_ai_secret()
        .map_err(|_| "无法读取 AI 凭据状态。".to_owned())?
        .is_some();
    let has_embedding_api_key = state
        .store
        .get_embedding_secret()
        .map_err(|_| "无法读取 Embedding 凭据状态。".to_owned())?
        .is_some();
    Ok(AiConfiguration {
        settings: input.settings,
        has_api_key,
        has_embedding_api_key,
    })
}

#[tauri::command]
async fn test_ai_connection(
    state: State<'_, AppState>,
    input: SaveAiConfigurationInput,
) -> Result<AiConnectionTestResult, String> {
    let mut settings = input.settings;
    settings.enabled = true;
    let started = Instant::now();
    let client = match OpenAiClient::new(settings) {
        Ok(client) => client,
        Err(error) => {
            let failure = AiRunFailure::from_client(AiDiagnosticStage::Configuration, error);
            return Ok(AiConnectionTestResult {
                ok: false,
                message: failure.user_message("文本模型契约测试"),
                latency_ms: Some(started.elapsed().as_millis()),
            });
        }
    };
    let api_key = resolve_test_api_key(
        &state.store,
        input.api_key.as_deref(),
        &client.settings().provider.base_url,
    )?;
    if let Err(error) = client.test_chat_connection(api_key.as_deref()).await {
        let failure = AiRunFailure::from_client(AiDiagnosticStage::Planning, error);
        return Ok(AiConnectionTestResult {
            ok: false,
            message: failure.user_message("文本模型契约测试"),
            latency_ms: Some(started.elapsed().as_millis()),
        });
    }

    if let Some(embedding) = client.settings().effective_embedding() {
        let saved_embedding_matches = state
            .store
            .get_ai_settings()
            .map_err(|_| "无法读取现有 AI 配置。".to_owned())?
            .and_then(|settings| settings.effective_embedding())
            .is_some_and(|saved| same_provider_url(&saved.base_url, &embedding.base_url));
        let embedding_api_key = resolve_embedding_api_key(
            &state.store,
            input.embedding_api_key.as_deref(),
            api_key.as_deref(),
            same_provider_url(&client.settings().provider.base_url, &embedding.base_url),
            saved_embedding_matches,
        )?;
        if let Err(error) = client
            .create_embedding("拾用连接测试", embedding_api_key.as_deref())
            .await
        {
            let failure = AiRunFailure::from_client(AiDiagnosticStage::Embedding, error);
            return Ok(AiConnectionTestResult {
                ok: false,
                message: format!("文本模型正常；{}", failure.user_message("Embedding 连接")),
                latency_ms: Some(started.elapsed().as_millis()),
            });
        }
        return Ok(AiConnectionTestResult {
            ok: true,
            message: "文本生成、结构化输出契约与 Embedding 服务均已通过。".to_owned(),
            latency_ms: Some(started.elapsed().as_millis()),
        });
    }

    Ok(AiConnectionTestResult {
        ok: true,
        message: "文本生成与结构化输出契约已通过；未配置 Embedding，将使用 FTS5 与既有标题规划。"
            .to_owned(),
        latency_ms: Some(started.elapsed().as_millis()),
    })
}

#[tauri::command]
fn get_knowledge_plan(state: State<'_, AppState>) -> Result<KnowledgePlan, String> {
    state
        .store
        .get_knowledge_plan()
        .map_err(|_| "无法读取本地知识规划。".to_owned())
        .map(|plan| plan.unwrap_or_default())
}

#[tauri::command]
fn get_knowledge_records(
    state: State<'_, AppState>,
) -> Result<Vec<StructuredKnowledgeRecord>, String> {
    state
        .store
        .list_knowledge_records()
        .map_err(|_| "无法读取结构化知识记录。".to_owned())
}

#[tauri::command]
async fn rebuild_semantic_index(state: State<'_, AppState>) -> Result<SemanticIndexResult, String> {
    let settings = state
        .store
        .get_ai_settings()
        .map_err(|_| "无法读取 AI 配置。".to_owned())?
        .ok_or_else(|| "请先保存并启用 AI 配置。".to_owned())?;
    if !settings.enabled {
        return Err("请先启用 AI 配置。".to_owned());
    }
    let note_ids = state
        .store
        .all_note_ids()
        .map_err(|_| "无法读取待索引资料。".to_owned())?;
    let Some(embedding) = settings.effective_embedding() else {
        return Ok(SemanticIndexResult {
            indexed: 0,
            skipped: note_ids.len(),
            message: "未配置 Embedding；文本归纳仍可用，当前使用 FTS5 召回。".to_owned(),
        });
    };
    let text_api_key = resolve_api_key(&state.store, None)?;
    let embedding_api_key = resolve_embedding_api_key(
        &state.store,
        None,
        text_api_key.as_deref(),
        same_provider_url(&settings.provider.base_url, &embedding.base_url),
        true,
    )?;
    let client = OpenAiClient::new(settings.clone())
        .map_err(|_| "AI 配置字段无效，请检查后重试。".to_owned())?;
    let mut indexed = 0usize;
    let mut skipped = 0usize;

    for note_id in note_ids {
        let Some(note) = state
            .store
            .get(note_id)
            .map_err(|_| "重建索引时无法读取资料。".to_owned())?
        else {
            skipped += 1;
            continue;
        };
        let text = embedding_text(&note);
        let vector = client
            .create_embedding(&text, embedding_api_key.as_deref())
            .await
            .map_err(|_| "Embedding 服务调用失败，索引重建已停止。".to_owned())?;
        state
            .store
            .save_embeddings(
                note.id,
                &embedding.model,
                &[EmbeddingFragment {
                    fragment_id: "note:0".to_owned(),
                    text,
                    vector,
                }],
            )
            .map_err(|_| "无法写入本地语义索引。".to_owned())?;
        indexed += 1;
    }

    Ok(SemanticIndexResult {
        indexed,
        skipped,
        message: "本地语义索引已重建。".to_owned(),
    })
}

#[tauri::command]
async fn replan_knowledge(
    state: State<'_, AppState>,
    input: ReplanKnowledgeInput,
) -> Result<ReplanKnowledgeResult, String> {
    if input.note_ids.is_empty() || input.note_ids.len() > MAX_BATCH_REPLAN_NOTES {
        return Err(format!(
            "请选择 1 至 {MAX_BATCH_REPLAN_NOTES} 条资料后重新规划。"
        ));
    }
    let unique_ids = input
        .note_ids
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    if unique_ids.len() != input.note_ids.len() {
        return Err("选择中包含重复资料，请重新选择。".to_owned());
    }

    let settings = state
        .store
        .get_ai_settings()
        .map_err(|_| "无法读取 AI 配置。".to_owned())?
        .filter(|settings| settings.enabled)
        .ok_or_else(|| "请先在 AI 设置中启用并保存文本模型。".to_owned())?;
    let api_key = resolve_api_key(&state.store, None)?;
    let client = OpenAiClient::new(settings)
        .map_err(|error| AiRunFailure::from_client(AiDiagnosticStage::Configuration, error))
        .map_err(|failure| failure.user_message("批量重新规划"))?;

    let _planning_guard = state.ai_planning_lock.lock().await;
    let mut notes = Vec::with_capacity(input.note_ids.len());
    for note_id in &input.note_ids {
        let note = state
            .store
            .get(*note_id)
            .map_err(|_| "读取待规划资料失败。".to_owned())?
            .ok_or_else(|| "所选资料已不存在，请刷新后重试。".to_owned())?;
        if matches!(note.ai_status, AiStatus::Queued | AiStatus::Processing) {
            return Err("所选资料仍在归纳中，请完成后再重新规划。".to_owned());
        }
        notes.push(note);
    }
    let current_plan = state
        .store
        .get_knowledge_plan()
        .map_err(|_| "无法读取当前知识规划。".to_owned())?
        .unwrap_or_default();
    let existing_record_ids = state
        .store
        .knowledge_record_ids_for_notes(&input.note_ids)
        .map_err(|_| "无法读取已有结构化记录。".to_owned())?;
    let candidate_limit = client
        .settings()
        .retrieval
        .max_fragments
        .saturating_mul(4)
        .max(12);
    let mut lexical = Vec::new();
    for note in &notes {
        lexical.extend(
            state
                .store
                .search(&note.purpose, Some(candidate_limit))
                .map_err(|_| "无法读取相关资料。".to_owned())?,
        );
    }
    let semantic = if let Some(embedding) = client.settings().effective_embedding() {
        let embedding_api_key = resolve_embedding_api_key(
            &state.store,
            None,
            api_key.as_deref(),
            same_provider_url(&client.settings().provider.base_url, &embedding.base_url),
            true,
        )
        .ok()
        .flatten();
        let query = batch_embedding_text(&notes);
        match client
            .create_embedding(&query, embedding_api_key.as_deref())
            .await
        {
            Ok(vector) => state
                .store
                .search_embeddings(
                    &embedding.model,
                    &vector,
                    Some(client.settings().retrieval.max_cosine_distance),
                    Some(candidate_limit),
                )
                .unwrap_or_default(),
            Err(error) => {
                state.diagnostics.log(
                    AiRunFailure::from_client(AiDiagnosticStage::Embedding, error)
                        .to_diagnostic_event(),
                );
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let related = build_retrieved_fragments(
        &state.store,
        &unique_ids,
        &current_plan,
        semantic,
        lexical,
        client.settings().retrieval.max_fragments,
    )
    .map_err(|_| "无法读取相关资料。".to_owned())?;
    let replanned = match client
        .replan_notes(
            &notes,
            &current_plan,
            &existing_record_ids,
            &related,
            api_key.as_deref(),
        )
        .await
    {
        Ok(result) => result,
        Err(error) => {
            let failure = AiRunFailure::from_client(AiDiagnosticStage::Planning, error);
            state.diagnostics.log(failure.to_diagnostic_event());
            return Err(failure.user_message("批量重新规划"));
        }
    };
    let replanned_notes = notes.len();
    let node_count = count_knowledge_nodes(&replanned.plan.roots);
    let structured_records = state
        .store
        .apply_knowledge_replan(&input.note_ids, &replanned)
        .map_err(|_| "新规划未能写入本地资料库，原结构保持不变。".to_owned())?;
    Ok(ReplanKnowledgeResult {
        replanned: replanned_notes,
        structured_records,
        node_count,
    })
}

fn count_knowledge_nodes(nodes: &[KnowledgeNode]) -> usize {
    nodes
        .iter()
        .map(|node| 1usize.saturating_add(count_knowledge_nodes(&node.children)))
        .fold(0usize, usize::saturating_add)
}

fn resolve_api_key(store: &NoteStore, supplied: Option<&str>) -> Result<Option<String>, String> {
    if let Some(key) = supplied.map(str::trim).filter(|key| !key.is_empty()) {
        return Ok(Some(key.to_owned()));
    }
    let Some(protected) = store
        .get_ai_secret()
        .map_err(|_| "无法读取已保存的 AI 凭据。".to_owned())?
    else {
        return Ok(None);
    };
    secret::unprotect(&protected)
        .map(Some)
        .map_err(|_| "已保存的 AI 凭据无法解密，请重新填写 API Key。".to_owned())
}

fn resolve_test_api_key(
    store: &NoteStore,
    supplied: Option<&str>,
    candidate_base_url: &str,
) -> Result<Option<String>, String> {
    if supplied.is_some_and(|key| !key.trim().is_empty()) {
        return resolve_api_key(store, supplied);
    }
    let saved_matches = store
        .get_ai_settings()
        .map_err(|_| "无法读取现有 AI 配置。".to_owned())?
        .is_some_and(|settings| same_provider_url(&settings.provider.base_url, candidate_base_url));
    if saved_matches {
        resolve_api_key(store, None)
    } else {
        Ok(None)
    }
}

fn resolve_embedding_api_key(
    store: &NoteStore,
    supplied: Option<&str>,
    text_api_key: Option<&str>,
    reuse_text_key: bool,
    allow_stored_secret: bool,
) -> Result<Option<String>, String> {
    if let Some(key) = supplied.map(str::trim).filter(|key| !key.is_empty()) {
        return Ok(Some(key.to_owned()));
    }
    let protected = if allow_stored_secret {
        store
            .get_embedding_secret()
            .map_err(|_| "无法读取已保存的 Embedding 凭据。".to_owned())?
    } else {
        None
    };
    match protected {
        Some(protected) => secret::unprotect(&protected)
            .map(Some)
            .map_err(|_| "已保存的 Embedding 凭据无法解密，请重新填写。".to_owned()),
        None if reuse_text_key => Ok(text_api_key.map(str::to_owned)),
        None => Ok(None),
    }
}

fn same_provider_url(left: &str, right: &str) -> bool {
    left.trim().trim_end_matches('/') == right.trim().trim_end_matches('/')
}

fn queue_ai_enrichment(app: &AppHandle, note: Note) -> Note {
    let state = app.state::<AppState>();
    let enabled = match state.store.get_ai_settings() {
        Ok(settings) => settings.is_some_and(|settings| settings.enabled),
        Err(_) => {
            state.diagnostics.log(
                AiRunFailure::local(AiDiagnosticStage::Configuration, "storage_error")
                    .to_diagnostic_event(),
            );
            return note;
        }
    };
    if !enabled {
        state
            .diagnostics
            .log(DiagnosticEvent::ai_enrichment_skipped_disabled());
        return note;
    }

    let note_id = note.id;
    let job_id = Uuid::new_v4();
    let queued = match state.ai_jobs.lock() {
        Ok(mut jobs) => {
            jobs.insert(note_id, job_id);
            match state.store.update_ai_status(note_id, AiStatus::Queued) {
                Ok(queued) => queued,
                Err(_) => {
                    jobs.remove(&note_id);
                    state.diagnostics.log(
                        AiRunFailure::local(AiDiagnosticStage::Persistence, "storage_error")
                            .to_diagnostic_event(),
                    );
                    return note;
                }
            }
        }
        Err(_) => {
            state.diagnostics.log(
                AiRunFailure::local(AiDiagnosticStage::Runtime, "internal_error")
                    .to_diagnostic_event(),
            );
            return note;
        }
    };
    state
        .diagnostics
        .log(DiagnosticEvent::ai_enrichment_queued());
    let enrichment_app = app.clone();
    tauri::async_runtime::spawn(async move {
        match run_ai_enrichment(&enrichment_app, note_id, job_id).await {
            Ok(AiRunOutcome::Completed) => {
                enrichment_app
                    .state::<AppState>()
                    .diagnostics
                    .log(DiagnosticEvent::ai_enrichment_succeeded());
                emit_ai_status(&enrichment_app, note_id, AiStatus::Completed)
            }
            Ok(AiRunOutcome::Superseded) => {}
            Err(failure) => {
                let state = enrichment_app.state::<AppState>();
                let should_emit = state.ai_jobs.lock().ok().is_some_and(|mut jobs| {
                    if jobs.get(&note_id) != Some(&job_id) {
                        return false;
                    }
                    if state
                        .store
                        .mark_ai_failed(note_id, failure.stage.as_str(), &failure.error_code)
                        .is_err()
                    {
                        let _ = state.store.update_ai_status(note_id, AiStatus::Failed);
                    }
                    jobs.remove(&note_id);
                    true
                });
                if should_emit {
                    state.diagnostics.log(failure.to_diagnostic_event());
                    emit_ai_status(&enrichment_app, note_id, AiStatus::Failed);
                }
            }
        }
    });
    queued
}

enum AiRunOutcome {
    Completed,
    Superseded,
}

struct AiRunFailure {
    stage: AiDiagnosticStage,
    error_code: String,
    detail_code: Option<String>,
    http_status: Option<u16>,
    provider_code: Option<String>,
    provider_type: Option<String>,
}

impl AiRunFailure {
    fn local(stage: AiDiagnosticStage, error_code: &'static str) -> Self {
        Self {
            stage,
            error_code: error_code.to_owned(),
            detail_code: None,
            http_status: None,
            provider_code: None,
            provider_type: None,
        }
    }

    fn from_client(stage: AiDiagnosticStage, error: AiClientError) -> Self {
        let error_code = normalize_failure_identifier(&error.code)
            .unwrap_or_else(|| "ai_module_failure".to_owned());
        Self {
            stage,
            error_code,
            detail_code: error
                .detail_code
                .as_deref()
                .and_then(normalize_failure_identifier),
            http_status: error.http_status,
            provider_code: error.provider_code,
            provider_type: error.provider_type,
        }
    }

    fn to_diagnostic_event(&self) -> DiagnosticEvent {
        DiagnosticEvent::ai_enrichment_failed(
            self.stage,
            &self.error_code,
            self.detail_code.as_deref(),
            self.http_status,
            self.provider_code.as_deref(),
            self.provider_type.as_deref(),
        )
    }

    fn user_message(&self, subject: &str) -> String {
        match self.error_code.as_str() {
            "model_not_found" => format!(
                "{subject}失败：当前模型不可用（model_not_found），请更换为服务商账号下可用的模型。"
            ),
            "provider_transport" => {
                format!("{subject}失败：无法连接 AI 服务，请检查网络、代理和服务地址。")
            }
            "provider_timeout" => {
                format!("{subject}失败：连接 AI 服务超时，请检查网络、代理和服务地址后重试。")
            }
            "provider_connect" => {
                format!("{subject}失败：无法建立到 AI 服务的连接，请检查网络、代理和 HTTPS 地址。")
            }
            "provider_request" => {
                format!("{subject}失败：AI 请求未能发送，请检查服务地址和网络连接后重试。")
            }
            "ai_module_missing" => {
                format!("{subject}失败：AI 功能模块缺失，请修复安装或重新解压完整安装包。")
            }
            "ai_module_incompatible" => {
                format!("{subject}失败：AI 功能模块版本不兼容，请重新安装同一版本。")
            }
            "module_call_failed" | "module_response_invalid" | "ai_module_failure" => {
                format!("{subject}失败：AI 功能模块运行异常，请查看诊断日志中的模块错误码。")
            }
            "invalid_response" | "invalid_planning_json" => {
                format!("{subject}失败：服务返回了不兼容的响应格式。")
            }
            "response_too_large" => format!("{subject}失败：服务响应超过安全大小限制。"),
            "response_truncated" => {
                format!("{subject}失败：服务返回内容被截断，请减少选择后重试。")
            }
            "batch_input_too_large" => {
                format!("{subject}失败：所选原文总量过大，请减少选择后重试。")
            }
            "content_edit_input_too_large" => {
                format!("{subject}失败：当前资料过长，请先缩小编辑范围。")
            }
            "configuration_invalid" => {
                format!("{subject}失败：AI 配置无效，请检查服务地址和模型名称。")
            }
            _ if matches!(self.http_status, Some(401 | 403)) => {
                format!("{subject}失败：API Key 无效或没有访问权限。")
            }
            _ if self.http_status == Some(429) => {
                format!("{subject}失败：请求过于频繁或额度不足（HTTP 429）。")
            }
            _ if self.http_status.is_some_and(|status| status >= 500) => format!(
                "{subject}失败：AI 服务暂时不可用（HTTP {}，错误代码：{}）。",
                self.http_status.unwrap_or_default(),
                self.error_code
            ),
            _ => format!("{subject}失败（错误代码：{}）。", self.error_code),
        }
    }
}

fn normalize_failure_identifier(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let mut normalized = String::with_capacity(value.len().min(64));
    for byte in value.bytes().take(64) {
        let byte = byte.to_ascii_lowercase();
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-') {
            normalized.push(char::from(byte));
        } else {
            normalized.push('_');
        }
    }
    (!normalized.is_empty()).then_some(normalized)
}

async fn run_ai_enrichment(
    app: &AppHandle,
    note_id: Uuid,
    job_id: Uuid,
) -> Result<AiRunOutcome, AiRunFailure> {
    let state = app.state::<AppState>();
    let settings = state
        .store
        .get_ai_settings()
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Configuration, "storage_error"))?
        .filter(|settings| settings.enabled)
        .ok_or_else(|| AiRunFailure::local(AiDiagnosticStage::Configuration, "ai_disabled"))?;
    let api_key = resolve_api_key(&state.store, None).map_err(|_| {
        AiRunFailure::local(AiDiagnosticStage::Credentials, "credentials_unavailable")
    })?;
    let embedding_profile = settings.effective_embedding();
    let embedding_api_key = if embedding_profile.is_some() {
        let embedding = embedding_profile.as_ref().ok_or_else(|| {
            AiRunFailure::local(AiDiagnosticStage::Embedding, "embedding_not_configured")
        })?;
        resolve_embedding_api_key(
            &state.store,
            None,
            api_key.as_deref(),
            same_provider_url(&settings.provider.base_url, &embedding.base_url),
            true,
        )
        .map_err(|_| {
            AiRunFailure::local(AiDiagnosticStage::Credentials, "credentials_unavailable")
        })?
    } else {
        None
    };
    let client = OpenAiClient::new(settings.clone())
        .map_err(|error| AiRunFailure::from_client(AiDiagnosticStage::Configuration, error))?;
    if !update_ai_status_if_current(&state, note_id, job_id, AiStatus::Processing)? {
        return Ok(AiRunOutcome::Superseded);
    }
    state
        .diagnostics
        .log(DiagnosticEvent::ai_enrichment_processing());
    emit_ai_status(app, note_id, AiStatus::Processing);
    let note = state
        .store
        .get(note_id)
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Persistence, "storage_error"))?
        .ok_or_else(|| AiRunFailure::local(AiDiagnosticStage::Persistence, "note_unavailable"))?;
    if !is_current_ai_job(&state, note_id, job_id) {
        return Ok(AiRunOutcome::Superseded);
    }
    let text = embedding_text(&note);
    let query_vector = if embedding_profile.is_some() {
        Some(
            client
                .create_embedding(&text, embedding_api_key.as_deref())
                .await
                .map_err(|error| AiRunFailure::from_client(AiDiagnosticStage::Embedding, error))?,
        )
    } else {
        None
    };
    if !is_current_ai_job(&state, note_id, job_id) {
        return Ok(AiRunOutcome::Superseded);
    }

    // The recursive plan is a single JSON document. Serialize the read-plan,
    // model-decision and commit sequence to prevent concurrent enrichments
    // from overwriting each other's newly attached records.
    let _planning_guard = state.ai_planning_lock.lock().await;
    if !is_current_ai_job(&state, note_id, job_id) {
        return Ok(AiRunOutcome::Superseded);
    }
    let note = state
        .store
        .get(note_id)
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Persistence, "storage_error"))?
        .ok_or_else(|| AiRunFailure::local(AiDiagnosticStage::Persistence, "note_unavailable"))?;
    let mut plan = state
        .store
        .get_knowledge_plan()
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Retrieval, "storage_error"))?
        .unwrap_or_default();
    let structured_record_ids = state
        .store
        .knowledge_record_ids_for_notes(&[note_id])
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Retrieval, "storage_error"))?;
    let mut detached_ids = structured_record_ids
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    detached_ids.insert(note_id);
    plan.remove_records_and_prune(&detached_ids);
    let candidate_limit = settings.retrieval.max_fragments.saturating_mul(3).max(8);
    let semantic = match (&embedding_profile, &query_vector) {
        (Some(embedding), Some(query_vector)) => state
            .store
            .search_embeddings(
                &embedding.model,
                query_vector,
                Some(settings.retrieval.max_cosine_distance),
                Some(candidate_limit),
            )
            .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Retrieval, "storage_error"))?,
        _ => Vec::new(),
    };
    let lexical = state
        .store
        .search(&note.purpose, Some(candidate_limit))
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Retrieval, "storage_error"))?;
    let retrieved = build_retrieved_fragments(
        &state.store,
        &std::collections::HashSet::from([note.id]),
        &plan,
        semantic,
        lexical,
        settings.retrieval.max_fragments,
    )
    .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Retrieval, "storage_error"))?;
    let planning = client
        .plan_note(&note, &retrieved, &plan, api_key.as_deref())
        .await
        .map_err(|error| AiRunFailure::from_client(AiDiagnosticStage::Planning, error))?;

    let mut jobs = state
        .ai_jobs
        .lock()
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Runtime, "internal_error"))?;
    if jobs.get(&note_id) != Some(&job_id) {
        return Ok(AiRunOutcome::Superseded);
    }
    if let (Some(embedding), Some(query_vector)) = (embedding_profile, query_vector) {
        state
            .store
            .save_embeddings(
                note_id,
                &embedding.model,
                &[EmbeddingFragment {
                    fragment_id: "note:0".to_owned(),
                    text,
                    vector: query_vector,
                }],
            )
            .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Persistence, "storage_error"))?;
    }
    state
        .store
        .apply_ai_planning(note_id, planning)
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Persistence, "storage_error"))?;
    jobs.remove(&note_id);
    Ok(AiRunOutcome::Completed)
}

fn is_current_ai_job(state: &AppState, note_id: Uuid, job_id: Uuid) -> bool {
    state
        .ai_jobs
        .lock()
        .ok()
        .is_some_and(|jobs| jobs.get(&note_id) == Some(&job_id))
}

fn update_ai_status_if_current(
    state: &AppState,
    note_id: Uuid,
    job_id: Uuid,
    status: AiStatus,
) -> Result<bool, AiRunFailure> {
    let jobs = state
        .ai_jobs
        .lock()
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Runtime, "internal_error"))?;
    if jobs.get(&note_id) != Some(&job_id) {
        return Ok(false);
    }
    state
        .store
        .update_ai_status(note_id, status)
        .map_err(|_| AiRunFailure::local(AiDiagnosticStage::Persistence, "storage_error"))?;
    Ok(true)
}

fn emit_ai_status(app: &AppHandle, note_id: Uuid, status: AiStatus) {
    let _ = app.emit(
        "note-ai-updated",
        NoteAiUpdatedPayload {
            note_id,
            status: status.as_str(),
        },
    );
}

#[derive(Default)]
struct HybridRank {
    score: f64,
    semantic: Option<SemanticMatch>,
}

fn build_retrieved_fragments(
    store: &NoteStore,
    excluded_note_ids: &std::collections::HashSet<Uuid>,
    plan: &KnowledgePlan,
    semantic: Vec<SemanticMatch>,
    lexical: Vec<NoteSummary>,
    limit: usize,
) -> Result<Vec<RetrievedFragment>, ()> {
    const RRF_K: f64 = 60.0;
    let mut ranks = HashMap::<Uuid, HybridRank>::new();

    for (rank, candidate) in semantic.into_iter().enumerate() {
        if excluded_note_ids.contains(&candidate.note_id) {
            continue;
        }
        let entry = ranks.entry(candidate.note_id).or_default();
        if entry.semantic.is_none() {
            entry.score += 1.0 / (RRF_K + rank as f64 + 1.0);
            entry.semantic = Some(candidate);
        }
    }
    for (rank, candidate) in lexical.into_iter().enumerate() {
        if excluded_note_ids.contains(&candidate.id) {
            continue;
        }
        ranks.entry(candidate.id).or_default().score += 1.0 / (RRF_K + rank as f64 + 1.0);
    }

    let mut ranked = ranks.into_iter().collect::<Vec<_>>();
    ranked.sort_by(|(left_id, left), (right_id, right)| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left_id.cmp(right_id))
    });

    let mut retrieved = Vec::new();
    for (candidate_id, rank) in ranked.into_iter().take(limit.clamp(1, 50)) {
        let Some(candidate) = store.get(candidate_id).map_err(|_| ())? else {
            continue;
        };
        let placement = candidate.placement.clone().or(store
            .knowledge_record_placement_for_note(candidate.id)
            .map_err(|_| ())?);
        let node_id = placement.as_ref().map(|placement| placement.node_id);
        let path_titles = placement
            .as_ref()
            .map(|placement| titles_for_path(plan, &placement.path))
            .unwrap_or_default();
        let cosine_distance = rank
            .semantic
            .as_ref()
            .map(|semantic| semantic.cosine_distance);
        let fragment_text = rank
            .semantic
            .map(|semantic| semantic.text)
            .unwrap_or_else(|| embedding_text(&candidate));
        retrieved.push(RetrievedFragment {
            note_id: candidate.id,
            node_id,
            path_titles,
            summary: candidate.ai_summary,
            text: fragment_text,
            cosine_distance,
        });
    }
    Ok(retrieved)
}

fn titles_for_path(plan: &KnowledgePlan, path: &[Uuid]) -> Vec<String> {
    let mut titles = Vec::new();
    let mut level = plan.roots.as_slice();
    for node_id in path {
        let Some(node) = level.iter().find(|node| node.id == *node_id) else {
            break;
        };
        titles.push(node.title.clone());
        level = node.children.as_slice();
    }
    titles
}

fn embedding_text(note: &Note) -> String {
    const MAX_CHARS: usize = 16_000;
    let text = format!("用途：{}\n原文：{}", note.purpose, note.effective_text());
    text.chars().take(MAX_CHARS).collect()
}

fn content_edit_embedding_text(note: &Note, instruction: &str) -> String {
    const MAX_CHARS: usize = 16_000;
    format!(
        "用途：{}\n编辑要求：{}\n当前内容：{}",
        note.purpose,
        instruction.trim(),
        note.effective_text()
    )
    .chars()
    .take(MAX_CHARS)
    .collect()
}

fn batch_embedding_text(notes: &[Note]) -> String {
    const MAX_CHARS: usize = 16_000;
    let per_note = (MAX_CHARS / notes.len().max(1)).max(300);
    notes
        .iter()
        .map(|note| {
            embedding_text(note)
                .chars()
                .take(per_note)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n\n")
        .chars()
        .take(MAX_CHARS)
        .collect()
}

#[tauri::command]
fn runtime_status(
    state: State<'_, AppState>,
    capture: State<'_, CaptureState>,
    paths: State<'_, AppPaths>,
) -> RuntimeStatus {
    RuntimeStatus {
        desktop_runtime: true,
        visual_qa: state.visual_qa,
        shortcut_registered: state.shortcut_registered.load(Ordering::Relaxed),
        shortcut_label: "Ctrl+Shift+Space",
        selection_capture_ready: capture.capture_ready.load(Ordering::Relaxed),
        capture_plugin_status: CapturePluginStatus::label(
            capture.plugin_status.load(Ordering::Relaxed),
        ),
        capture_shortcut_registered: capture.shortcut_registered.load(Ordering::Relaxed),
        last_capture_failure: capture
            .last_failure
            .lock()
            .ok()
            .and_then(|failure| failure.as_ref().map(capture_failure_code)),
        storage_mode: paths.storage_mode().label(),
    }
}

#[tauri::command]
fn release_smoke_frontend_ready(paths: State<'_, AppPaths>) -> bool {
    paths.mark_release_smoke_frontend_ready().unwrap_or(false)
}

fn capture_failure_code(reason: &CaptureFailureReason) -> &'static str {
    match reason {
        CaptureFailureReason::ProtectedText => "protected_text",
        CaptureFailureReason::UnsupportedControl => "unsupported_control",
        CaptureFailureReason::SelectionNotReady => "selection_not_ready",
        CaptureFailureReason::SelectionTooLarge => "selection_too_large",
        CaptureFailureReason::TargetUnavailable => "target_unavailable",
        CaptureFailureReason::ProviderUnavailable => "provider_unavailable",
    }
}

#[tauri::command]
fn accept_captured_selection(app: AppHandle, state: State<'_, CaptureState>) -> Result<(), String> {
    deliver_pending_selection(&app, &state)
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn dismiss_overlay(app: AppHandle) {
    if let Some(window) = app.get_webview_window("overlay") {
        let _ = window.hide();
    }
}

#[tauri::command]
fn open_capture_overlay(app: AppHandle) {
    reveal_overlay_window(&app, "capture");
}

#[tauri::command]
fn open_management_window(app: AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
    reveal_main_window(&app);
}

fn hide_selection_chip(state: &CaptureState) {
    state.chip.hide();
}

fn reveal_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<CaptureState>() {
        hide_selection_chip(&state);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit("focus-search", ());
    }
}

fn reveal_overlay_window<R: Runtime>(app: &AppHandle<R>, mode: &'static str) {
    if let Some(state) = app.try_state::<CaptureState>() {
        hide_selection_chip(&state);
    }
    let Some(window) = app.get_webview_window("overlay") else {
        return;
    };

    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|position| {
            app.monitor_from_point(position.x, position.y)
                .ok()
                .flatten()
        })
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let _ = window.set_position(Position::Physical(monitor.position().to_owned()));
        let _ = window.set_size(Size::Physical(monitor.size().to_owned()));
    }

    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    let _ = window.emit("overlay-open", mode);
}

fn deliver_pending_selection<R: Runtime>(
    app: &AppHandle<R>,
    state: &CaptureState,
) -> Result<(), String> {
    hide_selection_chip(state);
    let selection = state
        .pending
        .lock()
        .map_err(|_| "选区状态暂时不可用。".to_owned())?
        .clone();
    let Some(selection) = selection else {
        return Ok(());
    };

    let Some(window) = app.get_webview_window("overlay") else {
        show_selection_chip(state, &selection);
        return Err("无法打开记录窗口。".to_owned());
    };
    reveal_overlay_window(app, "capture");
    if window
        .emit(
            "capture-selection",
            captured_selection_payload(app, &selection),
        )
        .is_err()
    {
        show_selection_chip(state, &selection);
        return Err("无法打开记录窗口。".to_owned());
    }

    if let Ok(mut pending) = state.pending.lock()
        && pending.as_ref() == Some(&selection)
    {
        *pending = None;
    }
    Ok(())
}

fn show_selection_chip(state: &CaptureState, selection: &CapturedSelection) -> bool {
    const GAP: f64 = 8.0;
    const CHIP_SIZE: f64 = 44.0;

    let selection_bounds =
        selection
            .selection_rects
            .iter()
            .fold(None::<(f64, f64, f64, f64)>, |bounds, rect| {
                let next = (rect.x, rect.y, rect.right(), rect.bottom());
                Some(match bounds {
                    Some((left, top, right, bottom)) => (
                        left.min(next.0),
                        top.min(next.1),
                        right.max(next.2),
                        bottom.max(next.3),
                    ),
                    None => next,
                })
            });
    let (left, top, right, bottom) = selection_bounds.unwrap_or((
        f64::from(selection.anchor_x),
        f64::from(selection.anchor_y),
        f64::from(selection.anchor_x),
        f64::from(selection.anchor_y),
    ));
    let candidates = [
        (right + GAP, bottom + GAP),
        (right + GAP, top - CHIP_SIZE - GAP),
        (left - CHIP_SIZE - GAP, bottom + GAP),
        (left - CHIP_SIZE - GAP, top - CHIP_SIZE - GAP),
    ];
    let (mut x, mut y) = candidates[0];
    if let Some(work_area) = selection.work_area {
        if let Some(candidate) = candidates.into_iter().find(|(candidate_x, candidate_y)| {
            *candidate_x >= work_area.x
                && *candidate_y >= work_area.y
                && *candidate_x + CHIP_SIZE <= work_area.right()
                && *candidate_y + CHIP_SIZE <= work_area.bottom()
        }) {
            (x, y) = candidate;
        } else {
            x = x.clamp(
                work_area.x,
                (work_area.right() - CHIP_SIZE).max(work_area.x),
            );
            y = y.clamp(
                work_area.y,
                (work_area.bottom() - CHIP_SIZE).max(work_area.y),
            );
        }
    }
    state.chip.show(x.round() as i32, y.round() as i32)
}

fn handle_capture_event<R: Runtime>(app: &AppHandle<R>, event: CaptureEvent) {
    let state = app.state::<CaptureState>();
    match event {
        CaptureEvent::Selection { selection, trigger } => {
            if trigger == CaptureTrigger::Pointer && is_browser_preview_selection(&selection) {
                if let Ok(mut pending) = state.pending.lock() {
                    *pending = None;
                }
                hide_selection_chip(&state);
                return;
            }
            if trigger == CaptureTrigger::Pointer
                && !state.selection_popup_enabled.load(Ordering::Acquire)
            {
                if let Ok(mut pending) = state.pending.lock() {
                    *pending = None;
                }
                hide_selection_chip(&state);
                return;
            }
            if let Ok(mut failure) = state.last_failure.lock() {
                *failure = None;
            }
            if let Ok(mut pending) = state.pending.lock() {
                *pending = Some(selection.clone());
            } else {
                hide_selection_chip(&state);
                return;
            }

            if trigger == CaptureTrigger::Shortcut || !show_selection_chip(&state, &selection) {
                let _ = deliver_pending_selection(app, &state);
            }
        }
        CaptureEvent::Cleared { trigger } => {
            if let Ok(mut failure) = state.last_failure.lock() {
                *failure = None;
            }
            if let Ok(mut pending) = state.pending.lock() {
                *pending = None;
            }
            hide_selection_chip(&state);
            if trigger == CaptureTrigger::Shortcut
                && let Some(window) = app.get_webview_window("overlay")
            {
                reveal_overlay_window(app, "capture");
                let _ = window.emit("capture-unavailable", ());
            }
        }
        CaptureEvent::Unavailable {
            reason, trigger, ..
        } => {
            if let Ok(mut failure) = state.last_failure.lock() {
                *failure = Some(reason);
            }
            if let Ok(mut pending) = state.pending.lock() {
                *pending = None;
            }
            hide_selection_chip(&state);
            if trigger == CaptureTrigger::Shortcut
                && let Some(window) = app.get_webview_window("overlay")
            {
                reveal_overlay_window(app, "capture");
                let _ = window.emit("capture-unavailable", capture_failure_code(&reason));
            }
        }
    }
}

fn log_capture_callback_event(
    diagnostics: &DiagnosticLogger,
    pointer_activity_logged: &AtomicBool,
    event: &CaptureEvent,
) {
    let trigger = match event {
        CaptureEvent::Selection { trigger, .. }
        | CaptureEvent::Cleared { trigger }
        | CaptureEvent::Unavailable { trigger, .. } => *trigger,
    };
    if trigger == CaptureTrigger::Pointer && !pointer_activity_logged.swap(true, Ordering::AcqRel) {
        diagnostics.log(DiagnosticEvent::pointer_activity_observed());
    }

    match event {
        CaptureEvent::Selection { selection, trigger } => {
            diagnostics.log(DiagnosticEvent::capture_selection(
                *trigger,
                selection.method,
            ));
        }
        CaptureEvent::Unavailable {
            reason,
            trigger,
            diagnostics: capture_diagnostics,
        } => {
            diagnostics.log(DiagnosticEvent::capture_unavailable(
                *trigger,
                *reason,
                *capture_diagnostics,
            ));
        }
        CaptureEvent::Cleared {
            trigger: CaptureTrigger::Shortcut,
        } => {
            diagnostics.log(DiagnosticEvent::capture_cleared(CaptureTrigger::Shortcut));
        }
        CaptureEvent::Cleared {
            trigger: CaptureTrigger::Pointer,
        } => {}
    }
}

fn ensure_capture_plugin<R: Runtime>(app: &AppHandle<R>) -> bool {
    let state = app.state::<CaptureState>();
    let Ok(mut service_slot) = state.service.lock() else {
        state
            .diagnostics
            .log(DiagnosticEvent::capture_service_state_unavailable());
        state
            .plugin_status
            .store(CapturePluginStatus::Failed as u8, Ordering::Release);
        return false;
    };
    if service_slot.is_some() {
        return true;
    }

    state
        .plugin_status
        .store(CapturePluginStatus::Loading as u8, Ordering::Release);
    let capture_app = app.clone();
    let capture_diagnostics = state.diagnostics.clone();
    let pointer_activity_logged = AtomicBool::new(false);
    let dispatch_failure_logged = AtomicBool::new(false);
    match CapturePluginService::start(move |event| {
        log_capture_callback_event(&capture_diagnostics, &pointer_activity_logged, &event);
        let main_thread_app = capture_app.clone();
        let event_app = main_thread_app.clone();
        if main_thread_app
            .run_on_main_thread(move || {
                handle_capture_event(&event_app, event);
            })
            .is_err()
            && !dispatch_failure_logged.swap(true, Ordering::AcqRel)
        {
            capture_diagnostics.log(DiagnosticEvent::main_thread_dispatch_failed());
        }
    }) {
        Ok(service) => {
            *service_slot = Some(service);
            state.capture_ready.store(true, Ordering::Release);
            state
                .plugin_status
                .store(CapturePluginStatus::Ready as u8, Ordering::Release);
            state
                .diagnostics
                .log(DiagnosticEvent::capture_service_start_succeeded());
            true
        }
        Err(error) => {
            let status = if matches!(error, CaptureError::PluginMissing) {
                CapturePluginStatus::Missing
            } else {
                CapturePluginStatus::Failed
            };
            state.plugin_status.store(status as u8, Ordering::Release);
            state
                .diagnostics
                .log(DiagnosticEvent::capture_service_start_failed(&error));
            false
        }
    }
}

fn unload_capture_plugin(state: &CaptureState) {
    let Ok(mut service_slot) = state.service.lock() else {
        state
            .diagnostics
            .log(DiagnosticEvent::capture_service_state_unavailable());
        return;
    };
    if let Some(mut service) = service_slot.take() {
        let _ = service.shutdown();
    }
    state.capture_ready.store(false, Ordering::Release);
    state
        .plugin_status
        .store(CapturePluginStatus::Disabled as u8, Ordering::Release);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let visual_qa = std::env::var_os("SHIYONG_VISUAL_QA").is_some();
    let startup_hidden = startup::is_startup_launch();
    let mut context = tauri::generate_context!();
    if (visual_qa || startup_hidden)
        && let Some(main_window) = context
            .config_mut()
            .app
            .windows
            .iter_mut()
            .find(|window| window.label == "main")
    {
        if visual_qa {
            main_window.data_directory = Some("shiyong-visual-qa".into());
        }
        if startup_hidden {
            main_window.visible = false;
        }
    }
    let mut builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    if !visual_qa {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            reveal_main_window(app);
        }));
    }

    let app = builder
        .invoke_handler(tauri::generate_handler![
            create_note,
            create_note_checkpoint,
            create_note_with_assets,
            create_note_with_assets_checkpoint,
            import_assets,
            import_clipboard_image,
            create_asset_note,
            list_note_assets,
            attach_assets,
            detach_asset,
            asset_preview_data_url,
            open_asset,
            open_external_url,
            preview_privacy_redaction,
            run_ai_contract_harness,
            update_note,
            update_note_with_assets,
            checkpoint_note,
            checkpoint_note_with_assets,
            list_notes,
            get_note,
            retry_ai_enrichment,
            search_notes,
            ai_edit_content,
            get_general_configuration,
            save_general_configuration,
            get_ai_configuration,
            save_ai_configuration,
            test_ai_connection,
            get_knowledge_plan,
            get_knowledge_records,
            replan_knowledge,
            rebuild_semantic_index,
            runtime_status,
            release_smoke_frontend_ready,
            get_source_app_icons,
            accept_captured_selection,
            dismiss_overlay,
            open_capture_overlay,
            open_management_window,
            quit_app
        ])
        .setup(move |app| {
            let paths = if visual_qa {
                let root = std::env::var_os("SHIYONG_VISUAL_QA_DATA_DIR")
                    .map(std::path::PathBuf::from)
                    .unwrap_or(app.path().app_local_data_dir()?);
                AppPaths::visual_qa(&root)
            } else if let Some(root) = AppPaths::portable_root(&std::env::current_exe()?) {
                AppPaths::portable(&root)
            } else {
                AppPaths::installed(
                    app.path().app_config_dir()?,
                    app.path().app_local_data_dir()?,
                    app.path().app_cache_dir()?,
                    app.path().app_log_dir()?,
                    app.path().app_data_dir()?,
                )
            };
            paths.prepare()?;
            let _ = paths.reset_asset_open_cache();
            let store = NoteStore::open(paths.database_path())?;
            let _ = store.purge_orphan_assets(
                paths.asset_object_root(),
                chrono::Utc::now() - chrono::Duration::days(1),
            );
            let general_settings = store.get_general_settings().unwrap_or_default();
            let recovered_ai_jobs = store.recover_interrupted_ai_jobs().unwrap_or(0);
            let diagnostics = if visual_qa {
                DiagnosticLogger::disabled()
            } else {
                DiagnosticLogger::start(paths.log_file())
                    .unwrap_or_else(|_| DiagnosticLogger::disabled())
            };
            if recovered_ai_jobs > 0 {
                diagnostics.log(DiagnosticEvent::ai_jobs_recovered(recovered_ai_jobs));
            }

            let native_chip = if visual_qa {
                NativeSelectionChip::disabled()
            } else {
                let chip_app = app.handle().clone();
                NativeSelectionChip::start(move || {
                    let dispatch_app = chip_app.clone();
                    let event_app = dispatch_app.clone();
                    let _ = dispatch_app.run_on_main_thread(move || {
                        let state = event_app.state::<CaptureState>();
                        let _ = deliver_pending_selection(&event_app, &state);
                    });
                })
                .unwrap_or_else(|_| NativeSelectionChip::disabled())
            };
            app.manage(CaptureState::new(
                diagnostics.clone(),
                native_chip,
                general_settings.selection_popup_enabled,
            ));
            app.manage(paths);

            if visual_qa {
                app.state::<CaptureState>()
                    .plugin_status
                    .store(CapturePluginStatus::Disabled as u8, Ordering::Release);
                app.manage(AppState {
                    store,
                    diagnostics,
                    ai_planning_lock: tauri::async_runtime::Mutex::new(()),
                    ai_jobs: Mutex::new(HashMap::new()),
                    shortcut_registered: AtomicBool::new(false),
                    close_to_tray: AtomicBool::new(
                        general_settings.close_behavior == CloseBehavior::Background,
                    ),
                    visual_qa: true,
                });
                return Ok(());
            }

            if general_settings.selection_popup_enabled {
                let _ = ensure_capture_plugin(app.handle());
            } else {
                app.state::<CaptureState>()
                    .plugin_status
                    .store(CapturePluginStatus::Disabled as u8, Ordering::Release);
            }

            let search_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space);
            let capture_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
            let handler_shortcut = search_shortcut;
            let handler_capture_shortcut = capture_shortcut;
            app.handle()
                .plugin(
                    tauri_plugin_global_shortcut::Builder::new()
                        .with_handler(move |app, shortcut, event| {
                            if event.state() != ShortcutState::Pressed {
                                return;
                            }
                            if shortcut == &handler_shortcut {
                                reveal_overlay_window(app, "search");
                            } else if shortcut == &handler_capture_shortcut {
                                let state = app.state::<CaptureState>();
                                let requested = ensure_capture_plugin(app)
                                    && state
                                        .service
                                        .lock()
                                        .ok()
                                        .and_then(|service| {
                                            service.as_ref().map(CapturePluginService::capture_now)
                                        })
                                        .is_some_and(|result| result.is_ok());
                                state.diagnostics.log(if requested {
                                    DiagnosticEvent::capture_request_accepted()
                                } else {
                                    DiagnosticEvent::capture_request_rejected()
                                });
                                if !requested {
                                    reveal_overlay_window(app, "capture");
                                    if let Some(window) = app.get_webview_window("overlay") {
                                        let _ = window.emit(
                                            "capture-unavailable",
                                            Some("provider_unavailable"),
                                        );
                                    }
                                }
                            }
                        })
                        .build(),
                )
                .inspect_err(|_| {
                    diagnostics.log(DiagnosticEvent::shortcut_plugin_failed());
                })?;

            let shortcut_registered = app.global_shortcut().register(search_shortcut).is_ok();
            diagnostics.log(if shortcut_registered {
                DiagnosticEvent::search_shortcut_registration_succeeded()
            } else {
                DiagnosticEvent::search_shortcut_registration_failed()
            });
            let capture_state = app.state::<CaptureState>();
            let capture_shortcut_registered =
                app.global_shortcut().register(capture_shortcut).is_ok();
            diagnostics.log(if capture_shortcut_registered {
                DiagnosticEvent::capture_shortcut_registration_succeeded()
            } else {
                DiagnosticEvent::capture_shortcut_registration_failed()
            });
            capture_state
                .shortcut_registered
                .store(capture_shortcut_registered, Ordering::Release);
            app.manage(AppState {
                store,
                diagnostics,
                ai_planning_lock: tauri::async_runtime::Mutex::new(()),
                ai_jobs: Mutex::new(HashMap::new()),
                shortcut_registered: AtomicBool::new(shortcut_registered),
                close_to_tray: AtomicBool::new(
                    general_settings.close_behavior == CloseBehavior::Background,
                ),
                visual_qa: false,
            });

            if let Some(window) = app.get_webview_window("overlay") {
                let window_to_hide = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = window_to_hide.hide();
                    }
                });
            }

            if let Some(window) = app.get_webview_window("main") {
                let window_to_hide = window.clone();
                let close_app = app.handle().clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let keep_running = close_app
                            .try_state::<AppState>()
                            .is_some_and(|state| state.close_to_tray.load(Ordering::Acquire));
                        if keep_running {
                            api.prevent_close();
                            let _ = window_to_hide.hide();
                        } else {
                            close_app.exit(0);
                        }
                    }
                });
            }

            Ok(())
        })
        .build(context)
        .expect("failed to build Shiyong");

    app.run(|app, event| {
        if let RunEvent::Exit = event
            && let Some(state) = app.try_state::<CaptureState>()
        {
            state.shutdown();
        }
    });
}

/// Stable Windows ABI used by the small release launcher. The full Rust/Tauri
/// runtime stays in a separately signed DLL and is demand-paged by Windows.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn shiyong_runtime_entry() {
    run();
}

/// Increment only when the launcher's DLL entry contract changes.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn shiyong_runtime_abi_version() -> u32 {
    1
}

const fn runtime_version_hash(version: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut index = 0;
    while index < version.len() {
        hash ^= version[index] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        index += 1;
    }
    hash
}

#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn shiyong_runtime_version_hash() -> u64 {
    runtime_version_hash(env!("CARGO_PKG_VERSION").as_bytes())
}
