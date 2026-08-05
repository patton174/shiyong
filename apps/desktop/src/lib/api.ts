import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  applyGeneralAppearance,
  type CloseBehavior,
  type GeneralAppearanceSettings,
  type OverlayEffect,
  type ThemePreference,
} from "./theme";

export type {
  CloseBehavior,
  GeneralAppearanceSettings,
  OverlayEffect,
  ThemePreference,
} from "./theme";

export type AiStatus =
  | "not_configured"
  | "queued"
  | "processing"
  | "completed"
  | "failed";

export interface NoteSource {
  app: string | null;
  title: string | null;
  url: string | null;
}

export type AssetKind = "image" | "document" | "file";
export type AssetPickerKind = "image" | "document" | "file";

export interface Asset {
  id: string;
  sha256: string;
  original_name: string;
  mime_type: string;
  kind: AssetKind;
  byte_length: number;
  object_path: string;
  created_at: string;
}

export interface CreateAssetNoteInput {
  asset_ids: string[];
  purpose: string;
  source_app?: string;
  source_title?: string;
  source_url?: string;
}

export interface ContentDocument {
  schema_version: 1;
  engine: "shiyong_blocks";
  document: Record<string, unknown>;
}

export interface AiContentEditResult {
  content_text: string;
  content_document: ContentDocument;
}

export interface Note {
  id: string;
  original_text: string;
  content_text: string;
  content_document: ContentDocument | null;
  purpose: string;
  ai_summary: string | null;
  ai_tags: string[];
  ai_status: AiStatus;
  /** Safe classifier only. Provider messages and response bodies are never exposed here. */
  ai_error_code?: string | null;
  /** Safe pipeline stage identifier, for example `planning` or `persistence`. */
  ai_error_stage?: string | null;
  placement?: NotePlacement | null;
  source: NoteSource;
  created_at: string;
  updated_at: string;
}

export interface NoteSummary {
  id: string;
  original_preview: string;
  purpose: string;
  ai_status: AiStatus;
  source_app: string | null;
  created_at: string;
  updated_at: string;
}

export interface NoteSavedPayload {
  noteId?: string;
  note_id?: string;
}

export interface CreateNoteInput {
  original_text: string;
  content_text?: string;
  content_document?: ContentDocument;
  purpose: string;
  source_app?: string;
  source_title?: string;
  source_url?: string;
}

export interface UpdateNoteInput {
  content_text: string;
  content_document?: ContentDocument;
  purpose: string;
}

export interface UpdateNoteWithAssetsInput extends UpdateNoteInput {
  asset_ids: string[];
}

export interface CheckpointNoteInput {
  content_text: string;
  content_document?: ContentDocument;
  purpose: string;
}

export function noteContentText(note: Pick<Note, "content_text" | "original_text">): string {
  return note.content_text || note.original_text;
}

export interface RuntimeStatus {
  desktopRuntime: boolean;
  visualQa: boolean;
  shortcutRegistered: boolean;
  shortcutLabel: string;
  selectionCaptureReady: boolean;
  capturePluginStatus: "loading" | "ready" | "missing" | "failed" | "disabled";
  captureShortcutRegistered: boolean;
  lastCaptureFailure: CaptureFailureReason | null;
  storageMode: "installed" | "portable" | "visual-qa" | "browser-preview";
}

export interface GeneralSettings extends GeneralAppearanceSettings {
  schema_version: number;
  start_on_login: boolean;
  start_minimized: boolean;
  selection_popup_enabled: boolean;
  close_behavior: CloseBehavior;
}

export interface GeneralConfiguration {
  settings: GeneralSettings;
  startOnLoginSupported: boolean;
  dataDirectory: string;
  databasePath: string;
  logDirectory: string;
  version: string;
}

export type CaptureFailureReason =
  | "protected_text"
  | "unsupported_control"
  | "selection_not_ready"
  | "selection_too_large"
  | "target_unavailable"
  | "provider_unavailable";

export interface CapturedSelection {
  text: string;
  sourceApp: string | null;
  sourceIcon: string | null;
  sourceTitle: string | null;
}

export interface AiProviderSettings {
  kind: "openai_compatible" | string;
  base_url: string;
  chat_model: string;
  /** Legacy v1 fields; new configurations use the independent embedding block. */
  embedding_model?: string | null;
  embedding_dimensions?: number | null;
}

export interface EmbeddingProviderSettings {
  kind: "openai_compatible" | string;
  base_url: string;
  model: string;
  dimensions: number;
}

export interface AiRequestSettings {
  timeout_seconds: number;
  temperature: number;
  /** Optional app-only HTTP(S) proxy; empty means follow system settings. */
  proxy_url?: string | null;
}

export interface RetrievalSettings {
  max_fragments: number;
  max_cosine_distance: number;
}

export interface AiSettings {
  schema_version: number;
  enabled: boolean;
  privacy_mode: boolean;
  provider: AiProviderSettings;
  embedding?: EmbeddingProviderSettings | null;
  request: AiRequestSettings;
  retrieval: RetrievalSettings;
}

export interface AiConfiguration {
  settings: AiSettings;
  has_api_key: boolean;
  has_embedding_api_key: boolean;
}

export interface SaveAiConfigurationInput {
  settings: AiSettings;
  /** Empty means keep the protected key already stored by the desktop app. */
  api_key?: string;
  /** Empty means keep the separate protected Embedding key, or reuse the text key. */
  embedding_api_key?: string;
}

export interface AiConnectionTestResult {
  ok: boolean;
  message: string;
  latency_ms?: number | null;
}

export interface KnowledgePlan {
  schema_version: number;
  roots: KnowledgeNode[];
}

export interface KnowledgeNode {
  id: string;
  title: string;
  description: string | null;
  record_ids: string[];
  children: KnowledgeNode[];
}

export interface StructuredKnowledgeRecord {
  id: string;
  source_note_id: string;
  title: string;
  content: string;
  record_type: string;
  fields: Record<string, unknown>;
  tags: string[];
  placement: NotePlacement;
}

export interface ReplanKnowledgeResult {
  replanned: number;
  structured_records: number;
  node_count: number;
}

export interface NotePlacement {
  path: string[];
  node_id: string;
  reason: string | null;
}

export interface SemanticIndexResult {
  indexed: number;
  skipped?: number;
  message?: string;
}

export interface AiContractHarnessFailure {
  case_id: string;
  error_code: string;
}

export interface AiContractHarnessReport {
  schema_version: number;
  total: number;
  passed: number;
  failures: AiContractHarnessFailure[];
}

export interface NoteAiUpdated {
  noteId: string;
  status: AiStatus;
  aiErrorCode?: string | null;
  aiErrorStage?: string | null;
}

export type OverlayOpenMode = "search" | "capture";

const PREVIEW_STORAGE_KEY = "shiyong.preview.notes.v2";
const PREVIEW_GENERAL_SETTINGS_KEY = "shiyong.preview.general-settings.v1";

const defaultGeneralSettings: GeneralSettings = {
  schema_version: 1,
  theme: "system",
  overlay_effect: "frosted",
  reduce_motion: false,
  start_on_login: false,
  start_minimized: true,
  selection_popup_enabled: true,
  close_behavior: "background",
};

let previewGeneralSettings = structuredClone(defaultGeneralSettings);

function isThemePreference(value: unknown): value is ThemePreference {
  return value === "system" || value === "light" || value === "dark";
}

function isOverlayEffect(value: unknown): value is OverlayEffect {
  return value === "frosted" || value === "reduced" || value === "solid";
}

function isCloseBehavior(value: unknown): value is CloseBehavior {
  return value === "background" || value === "exit";
}

function normalizeGeneralSettings(value: unknown): GeneralSettings {
  if (!value || typeof value !== "object") {
    return structuredClone(defaultGeneralSettings);
  }

  const candidate = value as Partial<GeneralSettings>;
  return {
    schema_version:
      candidate.schema_version === 1 ? 1 : defaultGeneralSettings.schema_version,
    theme: isThemePreference(candidate.theme)
      ? candidate.theme
      : defaultGeneralSettings.theme,
    overlay_effect: isOverlayEffect(candidate.overlay_effect)
      ? candidate.overlay_effect
      : defaultGeneralSettings.overlay_effect,
    reduce_motion:
      typeof candidate.reduce_motion === "boolean"
        ? candidate.reduce_motion
        : defaultGeneralSettings.reduce_motion,
    start_on_login:
      typeof candidate.start_on_login === "boolean"
        ? candidate.start_on_login
        : defaultGeneralSettings.start_on_login,
    start_minimized:
      typeof candidate.start_minimized === "boolean"
        ? candidate.start_minimized
        : defaultGeneralSettings.start_minimized,
    selection_popup_enabled:
      typeof candidate.selection_popup_enabled === "boolean"
        ? candidate.selection_popup_enabled
        : defaultGeneralSettings.selection_popup_enabled,
    close_behavior: isCloseBehavior(candidate.close_behavior)
      ? candidate.close_behavior
      : defaultGeneralSettings.close_behavior,
  };
}

function readPreviewGeneralSettings(): GeneralSettings {
  try {
    const stored = localStorage.getItem(PREVIEW_GENERAL_SETTINGS_KEY);
    if (!stored) return structuredClone(previewGeneralSettings);
    previewGeneralSettings = normalizeGeneralSettings(JSON.parse(stored));
  } catch {
    // The in-memory settings keep browser preview usable when storage is blocked.
  }
  return structuredClone(previewGeneralSettings);
}

function writePreviewGeneralSettings(settings: GeneralSettings) {
  previewGeneralSettings = structuredClone(settings);
  try {
    localStorage.setItem(
      PREVIEW_GENERAL_SETTINGS_KEY,
      JSON.stringify(previewGeneralSettings),
    );
  } catch {
    // The in-memory settings keep browser preview usable when storage is blocked.
  }
}

function previewGeneralConfiguration(
  settings: GeneralSettings,
): GeneralConfiguration {
  return {
    settings,
    startOnLoginSupported: false,
    dataDirectory: "浏览器本地存储",
    databasePath: "浏览器预览不使用 SQLite",
    logDirectory: "浏览器预览不写入日志",
    version: "0.1.4",
  };
}

const previewAiConfiguration: AiConfiguration = {
  settings: {
    schema_version: 1,
    enabled: true,
    privacy_mode: false,
    provider: {
      kind: "openai_compatible",
      base_url: "https://api.openai.com/v1",
      chat_model: "gpt-4.1-mini",
    },
    embedding: null,
    request: {
      timeout_seconds: 60,
      temperature: 0.2,
      proxy_url: null,
    },
    retrieval: {
      max_fragments: 8,
      max_cosine_distance: 0.35,
    },
  },
  has_api_key: true,
  has_embedding_api_key: false,
};

let previewConfiguration = structuredClone(previewAiConfiguration);

function normalizeAiConfiguration(configuration: AiConfiguration): AiConfiguration {
  const normalized = structuredClone(configuration);
  normalized.settings.privacy_mode = Boolean(normalized.settings.privacy_mode);
  const legacyModel = normalized.settings.provider.embedding_model;
  const legacyDimensions = normalized.settings.provider.embedding_dimensions;
  if (
    !normalized.settings.embedding &&
    legacyModel &&
    typeof legacyDimensions === "number"
  ) {
    normalized.settings.embedding = {
      kind: "openai_compatible",
      base_url: normalized.settings.provider.base_url,
      model: legacyModel,
      dimensions: legacyDimensions,
    };
    delete normalized.settings.provider.embedding_model;
    delete normalized.settings.provider.embedding_dimensions;
  }
  return normalized;
}

const previewSeed: Note[] = [
  {
    id: "preview-excel",
    original_text: "=SUMIFS(销售表[金额], 销售表[产品线], A2, 销售表[订单状态], \"已完成\", 销售表[月份], $B$1)",
    content_text: "=SUMIFS(销售表[金额], 销售表[产品线], A2, 销售表[订单状态], \"已完成\", 销售表[月份], $B$1)",
    content_document: null,
    purpose: "月度销售额汇总公式",
    ai_summary: "使用 SUMIFS 按产品线汇总销售额；排除已取消或退款的订单；支持按月份动态筛选数据。",
    ai_tags: ["销售统计", "Excel 公式", "汇总", "月度报表"],
    ai_status: "completed",
    source: { app: "Microsoft Excel", title: "月度销售数据.xlsx", url: null },
    placement: {
      path: ["财务与报表", "销售管理", "销售统计", "月度报表"],
      node_id: "preview-node-monthly-report",
      reason: "用于经营报表的数据补全。",
    },
    created_at: "2026-07-22T01:18:00.000Z",
    updated_at: "2026-07-22T01:18:00.000Z",
  },
  {
    id: "preview-sql",
    original_text:
      "SELECT customer_id, SUM(amount) AS revenue\nFROM orders\nWHERE paid_at >= date('now', 'start of month')\nGROUP BY customer_id;",
    content_text:
      "SELECT customer_id, SUM(amount) AS revenue\nFROM orders\nWHERE paid_at >= date('now', 'start of month')\nGROUP BY customer_id;",
    content_document: null,
    purpose: "查询本月已支付订单的客户收入",
    ai_summary: null,
    ai_tags: [],
    ai_status: "failed",
    ai_error_code: "model_not_found",
    ai_error_stage: "planning",
    source: { app: "DataGrip", title: "monthly-revenue.sql", url: null },
    placement: {
      path: ["财务与报表", "销售管理", "查询脚本"],
      node_id: "preview-node-query",
      reason: "属于经营数据查询脚本。",
    },
    created_at: "2026-07-21T07:42:00.000Z",
    updated_at: "2026-07-21T07:42:00.000Z",
  },
  {
    id: "preview-policy",
    original_text: "退款申请需要在订单完成后的 30 个自然日内提交，并附上付款凭证。",
    content_text: "退款申请需要在订单完成后的 30 个自然日内提交，并附上付款凭证。",
    content_document: null,
    purpose: "回复客户关于退款时限的问题",
    ai_summary: "退款窗口为订单完成后 30 个自然日，申请时需要付款凭证。",
    ai_tags: ["退款", "客服"],
    ai_status: "completed",
    source: { app: "Microsoft Edge", title: "售后服务规范", url: null },
    placement: {
      path: ["客户服务", "售后规范"],
      node_id: "preview-node-after-sales",
      reason: "属于售后退款规范。",
    },
    created_at: "2026-07-18T03:26:00.000Z",
    updated_at: "2026-07-18T03:26:00.000Z",
  },
  {
    id: "preview-pricing",
    original_text: "标准版按年订阅，团队席位从 5 人起；超过 20 人可申请企业报价。",
    content_text: "标准版按年订阅，团队席位从 5 人起；超过 20 人可申请企业报价。",
    content_document: null,
    purpose: "查询产品定价策略与执行标准",
    ai_summary: "标准版按年收费，团队版至少 5 个席位，20 人以上支持企业报价。",
    ai_tags: ["产品", "定价"],
    ai_status: "completed",
    source: { app: "Google Chrome", title: "产品定价说明", url: null },
    created_at: "2026-07-17T04:10:00.000Z",
    updated_at: "2026-07-17T04:10:00.000Z",
  },
  {
    id: "preview-onboarding",
    original_text: "入职当天开通账号，三日内完成安全培训，并由直属负责人确认权限清单。",
    content_text: "入职当天开通账号，三日内完成安全培训，并由直属负责人确认权限清单。",
    content_document: null,
    purpose: "准备新员工入职所需材料和相关制度",
    ai_summary: "入职流程包含账号开通、安全培训和权限确认。",
    ai_tags: ["入职", "制度"],
    ai_status: "completed",
    source: { app: "企业微信", title: "新人入职指引", url: null },
    created_at: "2026-07-16T02:30:00.000Z",
    updated_at: "2026-07-16T02:30:00.000Z",
  },
];

let previewMemory = previewSeed;

function isTauriRuntime() {
  return "__TAURI_INTERNALS__" in window;
}

function readPreviewNotes(): Note[] {
  try {
    const stored = localStorage.getItem(PREVIEW_STORAGE_KEY);
    if (!stored) {
      localStorage.setItem(PREVIEW_STORAGE_KEY, JSON.stringify(previewSeed));
      return previewSeed;
    }
    return (JSON.parse(stored) as Note[]).map((note) => ({
      ...note,
      content_text: note.content_text || note.original_text,
      content_document: note.content_document ?? null,
    }));
  } catch {
    return previewMemory;
  }
}

function writePreviewNotes(notes: Note[]) {
  previewMemory = notes;
  try {
    localStorage.setItem(PREVIEW_STORAGE_KEY, JSON.stringify(notes));
  } catch {
    // The in-memory copy keeps browser preview usable when storage is blocked.
  }
}

const previewDetailAsset: Asset = {
  id: "preview-sales-workbook",
  sha256: "preview-sales-workbook",
  original_name: "月度销售数据.xlsx",
  mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  kind: "document",
  byte_length: 248_320,
  object_path: "",
  created_at: "2026-07-22T01:18:00.000Z",
};
const previewAssetsByNote = new Map<string, Asset[]>([
  ["preview-excel", [previewDetailAsset]],
]);
const previewAssetCatalog = new Map<string, Asset>([
  [previewDetailAsset.id, previewDetailAsset],
]);

function previewAssetKind(name: string): AssetKind {
  const extension = name.split(".").pop()?.toLocaleLowerCase() ?? "";
  if (["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"].includes(extension)) {
    return "image";
  }
  if (["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv"].includes(extension)) {
    return "document";
  }
  return "file";
}

export async function createNote(input: CreateNoteInput): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("create_note", { input });
  }

  if (!input.original_text.trim() || !input.purpose.trim()) {
    throw new Error("原文和用途不能为空。");
  }
  const now = new Date().toISOString();
  const note: Note = {
    id: crypto.randomUUID(),
    original_text: input.original_text,
    content_text: input.content_text ?? input.original_text,
    content_document: input.content_document ?? null,
    purpose: input.purpose.trim(),
    ai_summary: null,
    ai_tags: [],
    ai_status: "not_configured",
    ai_error_code: null,
    ai_error_stage: null,
    source: {
      app: input.source_app?.trim() || null,
      title: input.source_title?.trim() || null,
      url: input.source_url?.trim() || null,
    },
    created_at: now,
    updated_at: now,
  };
  writePreviewNotes([note, ...readPreviewNotes()]);
  return note;
}

export async function createNoteCheckpoint(input: CreateNoteInput): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("create_note_checkpoint", { input });
  }
  return createNote(input);
}

export async function pickAssetPaths(kind: AssetPickerKind): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const filters = kind === "image"
    ? [{ name: "图片", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"] }]
    : kind === "document"
      ? [{ name: "文档", extensions: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "rtf"] }]
      : undefined;
  const selected = await open({ multiple: true, directory: false, filters });
  if (!selected) return [];
  return Array.isArray(selected) ? selected : [selected];
}

export async function importAssets(sourcePaths: string[]): Promise<Asset[]> {
  if (isTauriRuntime()) {
    return invoke<Asset[]>("import_assets", { sourcePaths });
  }
  const assets = sourcePaths.map((path) => {
    const originalName = path.split(/[\\/]/).pop() || "未命名文件";
    return {
      id: crypto.randomUUID(),
      sha256: crypto.randomUUID().replaceAll("-", ""),
      original_name: originalName,
      mime_type: "application/octet-stream",
      kind: previewAssetKind(originalName),
      byte_length: 0,
      object_path: "",
      created_at: new Date().toISOString(),
    };
  });
  for (const asset of assets) previewAssetCatalog.set(asset.id, asset);
  return assets;
}

export async function importClipboardImage(dataUrl: string): Promise<Asset> {
  if (isTauriRuntime()) {
    return invoke<Asset>("import_clipboard_image", { dataUrl });
  }
  const asset: Asset = {
    id: crypto.randomUUID(),
    sha256: crypto.randomUUID().replaceAll("-", ""),
    original_name: "剪贴板图片.png",
    mime_type: dataUrl.slice(5, dataUrl.indexOf(";")) || "image/png",
    kind: "image",
    byte_length: 0,
    object_path: "",
    created_at: new Date().toISOString(),
  };
  previewAssetCatalog.set(asset.id, asset);
  return asset;
}

export async function createNoteWithAssets(
  input: CreateNoteInput,
  assetIds: string[],
  checkpoint = false,
): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>(
      checkpoint ? "create_note_with_assets_checkpoint" : "create_note_with_assets",
      { input, assetIds },
    );
  }
  const note = await createNote(input);
  previewAssetsByNote.set(
    note.id,
    assetIds.flatMap((assetId) => previewAssetCatalog.get(assetId) ?? []),
  );
  return note;
}

export async function createAssetNote(input: CreateAssetNoteInput): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("create_asset_note", { input });
  }
  if (!input.asset_ids.length || !input.purpose.trim()) {
    throw new Error("请至少添加一个文件并填写用途。");
  }
  const now = new Date().toISOString();
  const note: Note = {
    id: crypto.randomUUID(),
    original_text: "",
    content_text: "",
    content_document: null,
    purpose: input.purpose.trim(),
    ai_summary: null,
    ai_tags: [],
    ai_status: "not_configured",
    source: {
      app: input.source_app?.trim() || null,
      title: input.source_title?.trim() || null,
      url: input.source_url?.trim() || null,
    },
    created_at: now,
    updated_at: now,
  };
  writePreviewNotes([note, ...readPreviewNotes()]);
  previewAssetsByNote.set(
    note.id,
    input.asset_ids.flatMap((assetId) => previewAssetCatalog.get(assetId) ?? []),
  );
  return note;
}

export async function listNoteAssets(noteId: string): Promise<Asset[]> {
  if (isTauriRuntime()) return invoke<Asset[]>("list_note_assets", { noteId });
  return previewAssetsByNote.get(noteId) ?? [];
}

export async function attachAssets(noteId: string, assetIds: string[]): Promise<Asset[]> {
  if (isTauriRuntime()) return invoke<Asset[]>("attach_assets", { noteId, assetIds });
  const current = previewAssetsByNote.get(noteId) ?? [];
  const seen = new Set(current.map((asset) => asset.id));
  const next = [...current];
  for (const assetId of assetIds) {
    const asset = previewAssetCatalog.get(assetId);
    if (asset && !seen.has(asset.id)) next.push(asset);
  }
  previewAssetsByNote.set(noteId, next);
  return next;
}

export async function detachAsset(noteId: string, assetId: string): Promise<Asset[]> {
  if (isTauriRuntime()) return invoke<Asset[]>("detach_asset", { noteId, assetId });
  const next = (previewAssetsByNote.get(noteId) ?? []).filter((asset) => asset.id !== assetId);
  previewAssetsByNote.set(noteId, next);
  return next;
}

export async function getAssetPreviewDataUrl(assetId: string): Promise<string> {
  if (isTauriRuntime()) return invoke<string>("asset_preview_data_url", { assetId });
  return "";
}

export async function openAsset(assetId: string): Promise<void> {
  if (isTauriRuntime()) await invoke<void>("open_asset", { assetId });
}

export async function openExternalUrl(url: string): Promise<void> {
  if (!/^https:\/\/github\.com(?:\/|$)/i.test(url)) {
    throw new Error("仅允许打开 GitHub HTTPS 链接。");
  }
  if (isTauriRuntime()) {
    await invoke<void>("open_external_url", { url });
    return;
  }
  window.open(url, "_blank", "noopener,noreferrer");
}

export async function previewPrivacyRedaction(text: string): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("preview_privacy_redaction", { text });
  }
  return text
    .replace(/\b[\w.+-]+@[\w.-]+\.[A-Za-z]{2,}\b/g, "[PRIVATE_EMAIL_1]")
    .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, "[PRIVATE_IP_1]")
    .replace(/\b1\d{10}\b/g, "[PRIVATE_NUMBER_1]")
    .replace(/\b(?:sk-|token[:=]?)[A-Za-z0-9._-]{12,}\b/gi, "[PRIVATE_VALUE_1]");
}

function toSummary(note: Note): NoteSummary {
  const textPreview = Array.from(noteContentText(note)).slice(0, 180).join("");
  const attachmentPreview = previewAssetsByNote.get(note.id)?.[0]?.original_name ?? "";
  return {
    id: note.id,
    original_preview: textPreview || attachmentPreview,
    purpose: note.purpose,
    ai_status: note.ai_status,
    source_app: note.source.app,
    created_at: note.created_at,
    updated_at: note.updated_at,
  };
}

export async function listNotes(limit = 100): Promise<NoteSummary[]> {
  if (isTauriRuntime()) {
    return invoke<NoteSummary[]>("list_notes", { limit });
  }
  return readPreviewNotes().slice(0, limit).map(toSummary);
}

export async function updateNote(
  id: string,
  input: UpdateNoteInput,
): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("update_note", { id, input });
  }
  if (!input.content_text.trim() || !input.purpose.trim()) {
    throw new Error("整理内容和用途不能为空。");
  }
  const notes = readPreviewNotes();
  const index = notes.findIndex((note) => note.id === id);
  if (index < 0) throw new Error("记录不存在。");
  const updated: Note = {
    ...notes[index],
    content_text: input.content_text,
    content_document: input.content_document ?? null,
    purpose: input.purpose.trim(),
    ai_summary: null,
    ai_tags: [],
    ai_status: "not_configured",
    ai_error_code: null,
    ai_error_stage: null,
    updated_at: new Date().toISOString(),
  };
  notes[index] = updated;
  writePreviewNotes(notes);
  return updated;
}

export async function updateNoteWithAssets(
  id: string,
  input: UpdateNoteWithAssetsInput,
): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("update_note_with_assets", { id, input });
  }
  if ((!input.content_text.trim() && !input.asset_ids.length) || !input.purpose.trim()) {
    throw new Error("整理内容或附件至少保留一项，并填写用途。");
  }
  const notes = readPreviewNotes();
  const index = notes.findIndex((note) => note.id === id);
  if (index < 0) throw new Error("记录不存在。");
  const updated: Note = {
    ...notes[index],
    content_text: input.content_text,
    content_document: input.content_document ?? null,
    purpose: input.purpose.trim(),
    ai_summary: null,
    ai_tags: [],
    ai_status: "not_configured",
    updated_at: new Date().toISOString(),
  };
  notes[index] = updated;
  writePreviewNotes(notes);
  previewAssetsByNote.set(
    id,
    input.asset_ids.flatMap((assetId) => previewAssetCatalog.get(assetId) ?? []),
  );
  return updated;
}

export async function checkpointNoteWithAssets(
  id: string,
  input: UpdateNoteWithAssetsInput,
): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("checkpoint_note_with_assets", { id, input });
  }
  return updateNoteWithAssets(id, input);
}

export async function checkpointNote(
  id: string,
  input: CheckpointNoteInput,
): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("checkpoint_note", { id, input });
  }
  if (!input.content_text.trim() || !input.purpose.trim()) {
    throw new Error("内容和用途不能为空。");
  }
  const notes = readPreviewNotes();
  const index = notes.findIndex((note) => note.id === id);
  if (index < 0) throw new Error("记录不存在。");
  const updated: Note = {
    ...notes[index],
    content_text: input.content_text,
    content_document: input.content_document ?? null,
    purpose: input.purpose.trim(),
    ai_summary: null,
    ai_tags: [],
    ai_status: "not_configured",
    ai_error_code: null,
    ai_error_stage: null,
    updated_at: new Date().toISOString(),
  };
  notes[index] = updated;
  writePreviewNotes(notes);
  return updated;
}

export async function aiEditContent(
  id: string,
  instruction: string,
): Promise<AiContentEditResult> {
  if (isTauriRuntime()) {
    return invoke<AiContentEditResult>("ai_edit_content", { id, instruction });
  }

  const note = readPreviewNotes().find((candidate) => candidate.id === id);
  if (!note) throw new Error("记录不存在。");

  const source = noteContentText(note).trim();
  const sentenceItems = source
    .split(/(?:\r?\n)+|(?<=[。！？；])\s*/)
    .map((item) => item.trim())
    .filter(Boolean);
  const useSteps = /步骤|流程|清单|分点/.test(instruction);
  const useTable = /表格|字段|列|参数/.test(instruction);
  const formatOnly = !instruction.trim();
  const useCode = !useTable && (
    /代码|命令|公式|脚本|sql|code/i.test(instruction)
    || (formatOnly && /(?:^|\n)\s*(?:=|SELECT\b|INSERT\b|UPDATE\b|DELETE\b|curl\b|npm\b|git\b|powershell\b)/i.test(source))
  );
  const formatItems = formatOnly
    ? source
        .split(/(?<=[，。！？；：])\s*/)
        .map((item) => item.trim())
        .filter(Boolean)
    : sentenceItems;
  const items = formatItems.length > 0 ? formatItems : [source];
  if (useTable) {
    const rows = items.map((item) => {
      const separator = item.search(/[：:]/);
      if (separator > 0) {
        return [item.slice(0, separator).trim(), item.slice(separator + 1).trim()];
      }
      return ["内容", item];
    });
    const columns = ["字段", "内容"];
    return {
      content_text: [columns.join("\t"), ...rows.map((row) => row.join("\t"))].join("\n"),
      content_document: {
        schema_version: 1,
        engine: "shiyong_blocks",
        document: { blocks: [{ type: "table", columns, rows }] },
      },
    };
  }
  if (useCode) {
    const language = /sql/i.test(source) ? "sql" : /excel|sumifs|公式/i.test(source) ? "excel" : "text";
    return {
      content_text: source,
      content_document: {
        schema_version: 1,
        engine: "shiyong_blocks",
        document: { blocks: [{ type: "code", language, text: source }] },
      },
    };
  }
  const blocks: Record<string, unknown>[] = useSteps
    ? [{ type: "ordered_list", items }]
    : formatOnly && items.length > 1
      ? [{ type: "bullet_list", items }]
      : items.map((item) => ({ type: "paragraph", text: item }));
  const contentText = useSteps
    ? items
        .map((item, index) => `${index + 1}. ${item}`)
        .join("\n")
    : formatOnly && items.length > 1
      ? items.map((item) => `- ${item}`).join("\n")
      : items.join("\n\n") || source;
  return {
    content_text: contentText,
    content_document: {
      schema_version: 1,
      engine: "shiyong_blocks",
      document: { blocks },
    },
  };
}

export async function retryAiEnrichment(id: string): Promise<Note> {
  if (isTauriRuntime()) {
    return invoke<Note>("retry_ai_enrichment", { id });
  }

  const notes = readPreviewNotes();
  const index = notes.findIndex((note) => note.id === id);
  if (index < 0) throw new Error("记录不存在。");
  const queued: Note = {
    ...notes[index],
    ai_status: "queued",
    ai_error_code: null,
    ai_error_stage: null,
    updated_at: new Date().toISOString(),
  };
  notes[index] = queued;
  writePreviewNotes(notes);
  return queued;
}

export async function searchNotes(
  query: string,
  limit = 100,
): Promise<NoteSummary[]> {
  if (isTauriRuntime()) {
    return invoke<NoteSummary[]>("search_notes", { query, limit });
  }
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return listNotes(limit);
  return readPreviewNotes()
    .filter((note) =>
      [note.purpose, noteContentText(note), note.ai_summary ?? "", ...note.ai_tags]
        .join("\n")
        .toLocaleLowerCase()
        .includes(needle),
    )
    .slice(0, limit)
    .map(toSummary);
}

export async function getNote(id: string): Promise<Note | null> {
  if (isTauriRuntime()) {
    return invoke<Note | null>("get_note", { id });
  }
  return readPreviewNotes().find((note) => note.id === id) ?? null;
}

export async function getRuntimeStatus(): Promise<RuntimeStatus> {
  if (isTauriRuntime()) {
    return invoke<RuntimeStatus>("runtime_status");
  }
  return {
    desktopRuntime: false,
    visualQa: false,
    shortcutRegistered: false,
    shortcutLabel: "Ctrl+Shift+Space",
    selectionCaptureReady: false,
    capturePluginStatus: "disabled",
    captureShortcutRegistered: false,
    lastCaptureFailure: null,
    storageMode: "browser-preview",
  };
}

export async function getGeneralConfiguration(): Promise<GeneralConfiguration> {
  const configuration = isTauriRuntime()
    ? await invoke<GeneralConfiguration>("get_general_configuration")
    : previewGeneralConfiguration(readPreviewGeneralSettings());
  applyGeneralAppearance(configuration.settings);
  return configuration;
}

export async function saveGeneralConfiguration(
  settings: GeneralSettings,
): Promise<GeneralConfiguration> {
  if (settings.schema_version !== 1) {
    throw new Error("通用设置格式无效。");
  }

  const configuration = isTauriRuntime()
    ? await invoke<GeneralConfiguration>("save_general_configuration", { settings })
    : previewGeneralConfiguration(normalizeGeneralSettings(settings));

  if (!isTauriRuntime()) {
    writePreviewGeneralSettings(configuration.settings);
  }
  applyGeneralAppearance(configuration.settings);
  return configuration;
}

export async function markReleaseSmokeFrontendReady(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<boolean>("release_smoke_frontend_ready");
  }
}

function previewKnowledgePlan(): KnowledgePlan {
  return {
    schema_version: 1,
    roots: [
      {
        id: "preview-node-operations",
        title: "财务与报表",
        description: "经营过程中的分析、报表与执行资料。",
        record_ids: [],
        children: [
          {
            id: "preview-node-analysis",
            title: "销售管理",
            description: "报表计算、查询与数据处理知识。",
            record_ids: [],
            children: [
              {
                id: "preview-node-formula",
                title: "销售统计",
                description: "可复用的表格公式和参数说明。",
                record_ids: [],
                children: [
                  {
                    id: "preview-node-monthly-report",
                    title: "月度报表",
                    description: "月度销售统计、汇总与趋势分析。",
                    record_ids: ["preview-record-excel"],
                    children: [],
                  },
                ],
              },
              {
                id: "preview-node-query",
                title: "查询脚本",
                description: "数据查询语句、口径与输出说明。",
                record_ids: ["preview-record-sql"],
                children: [],
              },
            ],
          },
        ],
      },
      {
        id: "preview-node-service",
        title: "客户服务",
        description: "面向客户沟通和问题处理的规范。",
        record_ids: [],
        children: [
          {
            id: "preview-node-after-sales",
            title: "售后规范",
            description: "退款、退换与凭证要求。",
            record_ids: ["preview-record-policy"],
            children: [],
          },
        ],
      },
    ],
  };
}

function previewKnowledgeRecords(): StructuredKnowledgeRecord[] {
  return [
    {
      id: "preview-record-excel",
      source_note_id: "preview-excel",
      title: "月度销售额汇总公式",
      content: "按产品线和月份汇总已完成订单的销售额。",
      record_type: "formula",
      fields: {
        function: "SUMIFS",
        status: "已完成",
        output: "月度销售额",
      },
      tags: ["销售统计", "Excel 公式", "汇总", "月度报表"],
      placement: {
        path: [
          "preview-node-operations",
          "preview-node-analysis",
          "preview-node-formula",
          "preview-node-monthly-report",
        ],
        node_id: "preview-node-monthly-report",
        reason: "用于经营报表的数据补全。",
      },
    },
    {
      id: "preview-record-sql",
      source_note_id: "preview-sql",
      title: "本月客户收入查询",
      content: "按客户汇总本月已支付订单金额。",
      record_type: "query",
      fields: {
        time_range: "本月",
        metric: "已支付订单金额",
        group_by: "customer_id",
      },
      tags: ["SQL", "收入", "订单"],
      placement: {
        path: [
          "preview-node-operations",
          "preview-node-analysis",
          "preview-node-query",
        ],
        node_id: "preview-node-query",
        reason: "属于经营数据查询脚本。",
      },
    },
    {
      id: "preview-record-policy",
      source_note_id: "preview-policy",
      title: "退款申请时限",
      content: "退款申请应在订单完成后 30 个自然日内提交，并附付款凭证。",
      record_type: "policy",
      fields: {
        deadline_days: 30,
        required_materials: ["付款凭证"],
      },
      tags: ["退款", "时限", "凭证"],
      placement: {
        path: ["preview-node-service", "preview-node-after-sales"],
        node_id: "preview-node-after-sales",
        reason: "属于售后退款规范。",
      },
    },
  ];
}

export async function getAiConfiguration(): Promise<AiConfiguration> {
  if (isTauriRuntime()) {
    return normalizeAiConfiguration(
      await invoke<AiConfiguration>("get_ai_configuration"),
    );
  }
  return normalizeAiConfiguration(previewConfiguration);
}

export async function saveAiConfiguration(
  input: SaveAiConfigurationInput,
): Promise<AiConfiguration> {
  if (isTauriRuntime()) {
    return invoke<AiConfiguration>("save_ai_configuration", { input });
  }
  previewConfiguration = {
    settings: structuredClone(input.settings),
    has_api_key: Boolean(input.api_key?.trim()) || previewConfiguration.has_api_key,
    has_embedding_api_key:
      input.settings.embedding != null &&
      (Boolean(input.embedding_api_key?.trim()) ||
        previewConfiguration.has_embedding_api_key),
  };
  return normalizeAiConfiguration(previewConfiguration);
}

export async function testAiConnection(
  input: SaveAiConfigurationInput,
): Promise<AiConnectionTestResult> {
  if (isTauriRuntime()) {
    return invoke<AiConnectionTestResult>("test_ai_connection", { input });
  }
  await new Promise((resolve) => window.setTimeout(resolve, 420));
  if (!input.settings.provider.base_url.trim()) {
    return { ok: false, message: "请先填写服务地址。" };
  }
  return {
    ok: true,
    message: input.settings.embedding
      ? "文本生成、结构化输出契约与 Embedding 服务均已通过。"
      : "文本生成与结构化输出契约已通过；未配置 Embedding，将使用 FTS5 召回。",
    latency_ms: 186,
  };
}

export async function runAiContractHarness(): Promise<AiContractHarnessReport> {
  if (isTauriRuntime()) {
    return invoke<AiContractHarnessReport>("run_ai_contract_harness");
  }
  return {
    schema_version: 1,
    total: 8,
    passed: 8,
    failures: [],
  };
}

export async function getKnowledgePlan(): Promise<KnowledgePlan> {
  if (isTauriRuntime()) {
    return invoke<KnowledgePlan>("get_knowledge_plan");
  }
  return previewKnowledgePlan();
}

export async function getKnowledgeRecords(): Promise<StructuredKnowledgeRecord[]> {
  if (isTauriRuntime()) {
    return invoke<StructuredKnowledgeRecord[]>("get_knowledge_records");
  }
  return previewKnowledgeRecords();
}

export async function replanKnowledge(noteIds: string[]): Promise<ReplanKnowledgeResult> {
  if (isTauriRuntime()) {
    return invoke<ReplanKnowledgeResult>("replan_knowledge", {
      input: { note_ids: noteIds },
    });
  }
  if (noteIds.length < 1 || noteIds.length > 40) {
    throw new Error("请选择 1 至 40 条资料后重新规划。");
  }
  await new Promise((resolve) => window.setTimeout(resolve, 900));
  const records = previewKnowledgeRecords().filter((record) =>
    noteIds.includes(record.source_note_id),
  );
  return {
    replanned: new Set(noteIds).size,
    structured_records: records.length,
    node_count: 6,
  };
}

export async function rebuildSemanticIndex(): Promise<SemanticIndexResult> {
  if (isTauriRuntime()) {
    return invoke<SemanticIndexResult>("rebuild_semantic_index");
  }
  await new Promise((resolve) => window.setTimeout(resolve, 520));
  if (!previewConfiguration.settings.embedding) {
    return {
      indexed: 0,
      skipped: readPreviewNotes().length,
      message: "未配置 Embedding；当前使用 FTS5 召回。",
    };
  }
  return { indexed: readPreviewNotes().length, skipped: 0 };
}

export async function quitApp(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("quit_app");
  }
}

export async function minimizeMainWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().minimize();
}

export async function toggleMainWindowMaximized(): Promise<void> {
  if (!isTauriRuntime()) return;
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().toggleMaximize();
}

export async function closeMainWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().close();
}

export async function acceptCapturedSelection(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("accept_captured_selection");
  }
}

export async function dismissOverlay(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("dismiss_overlay");
  }
}

export async function openCaptureOverlay(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_capture_overlay");
  }
}

export async function openManagementWindow(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_management_window");
  }
}

export async function getSourceAppIcons(sourceApps: string[]): Promise<Record<string, string>> {
  if (!isTauriRuntime() || sourceApps.length === 0) return {};
  return invoke<Record<string, string>>("get_source_app_icons", { sourceApps });
}

export async function onFocusSearch(
  handler: () => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen("focus-search", handler);
}

export async function onGeneralSettingsUpdated(
  handler: (settings: GeneralSettings) => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<GeneralSettings>("general-settings-updated", (event) => {
    applyGeneralAppearance(event.payload);
    handler(event.payload);
  });
}

export async function onOverlayOpen(
  handler: (mode: OverlayOpenMode) => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<OverlayOpenMode>("overlay-open", (event) => {
    handler(event.payload);
  });
}

export async function onCapturedSelection(
  handler: (selection: CapturedSelection) => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<CapturedSelection>("capture-selection", (event) => {
    handler(event.payload);
  });
}

export async function onCaptureUnavailable(
  handler: (reason: CaptureFailureReason | null) => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<CaptureFailureReason | null>("capture-unavailable", (event) => {
    handler(event.payload);
  });
}

export async function onNoteAiUpdated(
  handler: (update: NoteAiUpdated) => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<NoteAiUpdated>("note-ai-updated", (event) => {
    handler(event.payload);
  });
}

export async function onNoteSaved(
  handler: (payload?: NoteSavedPayload) => void,
): Promise<UnlistenFn | undefined> {
  if (!isTauriRuntime()) return undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<NoteSavedPayload | null>("notes-changed", (event) => {
    handler(event.payload ?? undefined);
  });
}
