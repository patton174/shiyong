import {
  AppWindow,
  BookOpenText,
  Braces,
  Check,
  CircleAlert,
  CircleCheck,
  Copy,
  Database,
  Download,
  ExternalLink,
  File as FileIcon,
  FileText,
  FilePlus2,
  FolderTree,
  Gauge,
  Github,
  HardDrive,
  Image as ImageIcon,
  Info,
  Keyboard,
  KeyRound,
  Layers3,
  ListTree,
  LoaderCircle,
  Minus,
  Monitor,
  MousePointer2,
  Network,
  PencilLine,
  Palette,
  Plus,
  Power,
  Rocket,
  RefreshCw,
  Save,
  Search,
  Settings2,
  SlidersHorizontal,
  Sparkles,
  RotateCcw,
  ShieldCheck,
  Square,
  X,
} from "lucide-react";
import {
  type FormEvent,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  aiEditContent,
  checkpointNote,
  createAssetNote,
  createNote,
  createNoteWithAssets,
  closeMainWindow,
  getAiConfiguration,
  getGeneralConfiguration,
  getSourceAppIcons,
  getKnowledgePlan,
  getKnowledgeRecords,
  getNote,
  getRuntimeStatus,
  importAssets,
  listNoteAssets,
  listNotes,
  markReleaseSmokeFrontendReady,
  minimizeMainWindow,
  noteContentText,
  openCaptureOverlay,
  openAsset,
  pickAssetPaths,
  rebuildSemanticIndex,
  replanKnowledge,
  saveAiConfiguration,
  saveGeneralConfiguration,
  type Note,
  type NoteSummary,
  type Asset,
  type AiConfiguration,
  type AiSettings,
  type ContentDocument,
  type GeneralConfiguration,
  type GeneralSettings,
  type KnowledgeNode,
  type KnowledgePlan,
  type StructuredKnowledgeRecord,
  onFocusSearch,
  onNoteAiUpdated,
  onNoteSaved,
  quitApp,
  retryAiEnrichment,
  searchNotes,
  testAiConnection,
  toggleMainWindowMaximized,
  updateNoteWithAssets,
  type AssetPickerKind,
  openExternalUrl,
} from "./lib/api";
import { applyGeneralAppearance } from "./lib/theme";
import { animateProductState } from "./lib/motion";
import {
  plainTextContentDocument,
  validateAiEditPreview,
} from "./editor/contentDocument";
import { StructuredContent } from "./overlay/StructuredContent";
import { ManagementAttachmentEditor } from "./attachments/ManagementAttachmentEditor";
import { SelectMenu } from "./components/SelectMenu";
import {
  getSourceAppMeta,
  sourceDisplayName,
  sourceValueForStorage,
} from "./overlay/sourceMeta";

const ContentEditor = lazy(() => import("./editor/ContentEditor"));
const KnowledgeGraph = lazy(() =>
  import("./components/KnowledgeGraph").then((module) => ({
    default: module.KnowledgeGraph,
  })),
);

type View = "capture" | "library" | "plan" | "settings";
type SettingsCategory = "general" | "appearance" | "capture" | "ai" | "data" | "about";

const dateFormatter = new Intl.DateTimeFormat("zh-CN", {
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
});

const CAPTURE_DRAFT_KEY = "shiyong.capture.draft.v1";
const PLAN_NOTE_FETCH_LIMIT = 500;
const UNSAVED_PRIVACY_MESSAGE =
  "隐私模式有未保存的更改。请先保存配置，或将开关恢复到已保存状态。";

const githubRepositoryCandidate = String(
  import.meta.env.VITE_SHIYONG_GITHUB_REPOSITORY ?? "",
).trim().replace(/^https?:\/\/github\.com\//i, "").replace(/\.git$/, "");
const githubRepository = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(githubRepositoryCandidate)
  ? githubRepositoryCandidate
  : "";
const githubProjectUrl = githubRepository
  ? `https://github.com/${githubRepository}`
  : null;
const githubReleasesUrl = githubProjectUrl ? `${githubProjectUrl}/releases` : null;

type AboutCheckState = "idle" | "checking" | "current" | "available" | "error";

function compareVersions(left: string, right: string): number {
  const parse = (value: string) => value.replace(/^v/i, "").split("-")[0].split(".").map((part) => Number(part) || 0);
  const a = parse(left);
  const b = parse(right);
  for (let index = 0; index < 3; index += 1) {
    if ((a[index] ?? 0) !== (b[index] ?? 0)) return (a[index] ?? 0) - (b[index] ?? 0);
  }
  return 0;
}

function readCaptureDraft() {
  try {
    const stored = localStorage.getItem(CAPTURE_DRAFT_KEY);
    if (!stored) {
      return { originalText: "", purpose: "", sourceApp: "", sourceTitle: "" };
    }
    const parsed: unknown = JSON.parse(stored);
    if (!parsed || typeof parsed !== "object") {
      return { originalText: "", purpose: "", sourceApp: "", sourceTitle: "" };
    }
    const candidate = parsed as Record<string, unknown>;
    return {
      originalText:
        typeof candidate.originalText === "string" ? candidate.originalText : "",
      purpose: typeof candidate.purpose === "string" ? candidate.purpose : "",
      sourceApp:
        typeof candidate.sourceApp === "string" ? candidate.sourceApp : "",
      sourceTitle:
        typeof candidate.sourceTitle === "string" ? candidate.sourceTitle : "",
    };
  } catch {
    return { originalText: "", purpose: "", sourceApp: "", sourceTitle: "" };
  }
}

const initialDraft = readCaptureDraft();

function SourceAppVisual({
  app,
  nativeIcon,
  prominent = false,
}: {
  app: string | null | undefined;
  nativeIcon?: string;
  prominent?: boolean;
}) {
  if (nativeIcon) {
    return (
      <img
        className={`source-app-icon${prominent ? " source-app-icon-prominent" : ""}`}
        src={nativeIcon}
        alt=""
      />
    );
  }

  const meta = getSourceAppMeta(app);
  const Icon = meta.icon;
  return (
    <span
      className={`source-app-icon source-app-icon-fallback${prominent ? " source-app-icon-prominent" : ""}`}
      aria-label={meta.label}
      title={meta.label}
    >
      <Icon size={prominent ? 14 : 12} strokeWidth={1.8} aria-hidden="true" />
    </span>
  );
}

function aiStatusLabel(note: Pick<Note, "ai_status">) {
  switch (note.ai_status) {
    case "completed":
      return "AI 已归纳";
    case "queued":
      return "等待归纳";
    case "processing":
      return "正在归纳";
    case "failed":
      return "归纳失败";
    default:
      return "AI 未配置";
  }
}

type AiFailurePresentation = {
  message: string;
  stageLabel: string;
  settingsHelpful: boolean;
};

const AI_FAILURE_MESSAGES: Record<
  string,
  Pick<AiFailurePresentation, "message" | "settingsHelpful">
> = {
  model_not_found: {
    message: "当前模型不可用，请到 AI 设置中更换模型后重试。",
    settingsHelpful: true,
  },
  provider_http: {
    message: "AI 服务暂时不可用，请稍后重试或检查服务配置。",
    settingsHelpful: true,
  },
  http_status: {
    message: "AI 服务暂时不可用，请稍后重试或检查服务配置。",
    settingsHelpful: true,
  },
  transport: {
    message: "无法连接 AI 服务，请检查网络、服务地址或代理设置。",
    settingsHelpful: true,
  },
  provider_transport: {
    message: "无法连接 AI 服务，请检查网络、服务地址或代理设置。",
    settingsHelpful: true,
  },
  provider_timeout: {
    message: "连接 AI 服务超时，请检查网络、代理和服务地址后重试。",
    settingsHelpful: true,
  },
  provider_connect: {
    message: "无法建立到 AI 服务的连接，请检查网络、代理和 HTTPS 地址。",
    settingsHelpful: true,
  },
  provider_request: {
    message: "AI 请求未能发送，请检查服务地址和网络连接后重试。",
    settingsHelpful: true,
  },
  invalid_response: {
    message: "AI 返回了无法识别的结果，请检查模型兼容性后重试。",
    settingsHelpful: true,
  },
  response_too_large: {
    message: "AI 返回内容超出安全限制，请更换模型或缩短输入后重试。",
    settingsHelpful: true,
  },
  invalid_planning_json: {
    message: "模型未按要求返回归纳结构，请更换兼容模型后重试。",
    settingsHelpful: true,
  },
  storage: {
    message: "归纳结果未能写入本地资料库，请查看脱敏日志后重试。",
    settingsHelpful: false,
  },
  storage_error: {
    message: "归纳结果未能写入本地资料库，请查看脱敏日志后重试。",
    settingsHelpful: false,
  },
  persistence: {
    message: "归纳结果未能写入本地资料库，请查看脱敏日志后重试。",
    settingsHelpful: false,
  },
  interrupted: {
    message: "上次归纳被意外中断，请重新保存记录以发起归纳。",
    settingsHelpful: false,
  },
  missing_credentials: {
    message: "尚未配置可用的 API Key，请前往 AI 设置补充凭据。",
    settingsHelpful: true,
  },
  credentials: {
    message: "AI 服务凭据不可用，请前往 AI 设置检查 API Key。",
    settingsHelpful: true,
  },
  credentials_unavailable: {
    message: "AI 服务凭据不可用，请前往 AI 设置检查 API Key。",
    settingsHelpful: true,
  },
  config: {
    message: "AI 配置不完整或无效，请前往 AI 设置检查后重试。",
    settingsHelpful: true,
  },
  configuration: {
    message: "AI 配置不完整或无效，请前往 AI 设置检查后重试。",
    settingsHelpful: true,
  },
  configuration_invalid: {
    message: "AI 配置不完整或无效，请前往 AI 设置检查后重试。",
    settingsHelpful: true,
  },
  disabled: {
    message: "AI 归纳尚未启用，请前往 AI 设置启用并完成配置。",
    settingsHelpful: true,
  },
  ai_disabled: {
    message: "AI 归纳尚未启用，请前往 AI 设置启用并完成配置。",
    settingsHelpful: true,
  },
  unsupported_provider: {
    message: "当前服务类型不受支持，请改用兼容的 AI 服务。",
    settingsHelpful: true,
  },
  invalid_base_url: {
    message: "AI 服务地址无效，请前往 AI 设置检查服务地址。",
    settingsHelpful: true,
  },
  embedding_not_configured: {
    message: "语义服务配置不完整；可关闭 Embedding 或补全独立配置。",
    settingsHelpful: true,
  },
  embedding_dimensions: {
    message: "Embedding 向量维度与配置不一致，请检查语义服务设置。",
    settingsHelpful: true,
  },
  unknown_knowledge_node: {
    message: "归纳结果引用了已失效的知识节点，请重新归纳。",
    settingsHelpful: false,
  },
  knowledge_node_unavailable: {
    message: "归纳结果引用了已失效的知识节点，请重新归纳。",
    settingsHelpful: false,
  },
  empty_proposed_path: {
    message: "模型未能生成有效的知识路径，请更换兼容模型后重试。",
    settingsHelpful: true,
  },
  empty_knowledge_path: {
    message: "模型未能生成有效的知识路径，请更换兼容模型后重试。",
    settingsHelpful: true,
  },
  context_encoding: {
    message: "本地上下文无法安全编码，请查看脱敏日志后重试。",
    settingsHelpful: false,
  },
  domain_validation: {
    message: "归纳结果未通过本地安全校验，请查看脱敏日志后重试。",
    settingsHelpful: false,
  },
  input_empty: {
    message: "当前记录缺少可归纳的内容，请补充原文和用途后重试。",
    settingsHelpful: false,
  },
  note_unavailable: {
    message: "归纳时未能读取这条记录，请刷新资料库后重试。",
    settingsHelpful: false,
  },
  internal_error: {
    message: "归纳任务发生内部错误，请查看脱敏日志后重试。",
    settingsHelpful: false,
  },
};

const AI_FAILURE_STAGE_LABELS: Record<string, string> = {
  configuration: "配置检查",
  credentials: "凭据检查",
  embedding: "语义检索",
  retrieval: "资料召回",
  planning: "知识归纳",
  persistence: "本地保存",
  storage: "本地保存",
  runtime: "任务运行",
};

function aiFailurePresentation(
  note: Pick<Note, "ai_error_code" | "ai_error_stage">,
): AiFailurePresentation {
  const code = note.ai_error_code?.trim().toLocaleLowerCase() ?? "";
  const stage = note.ai_error_stage?.trim().toLocaleLowerCase() ?? "";
  const known =
    AI_FAILURE_MESSAGES[code] ??
    (/^provider_http_[0-9]{3}$/.test(code)
      ? AI_FAILURE_MESSAGES.provider_http
      : undefined);
  return {
    message:
      known?.message ?? "未能识别失败类别，请查看脱敏日志后再重试。",
    settingsHelpful: known?.settingsHelpful ?? false,
    stageLabel: AI_FAILURE_STAGE_LABELS[stage] ?? "AI 归纳",
  };
}

function countPlanNodes(nodes: KnowledgeNode[]): number {
  return nodes.reduce(
    (total, node) => total + 1 + countPlanNodes(node.children),
    0,
  );
}

function countPlanRecords(nodes: KnowledgeNode[]): number {
  return nodes.reduce(
    (total, node) =>
      total + node.record_ids.length + countPlanRecords(node.children),
    0,
  );
}

interface KnowledgeTreeProps {
  nodes: KnowledgeNode[];
  notesById: Map<string, NoteSummary>;
  recordsById: Map<string, StructuredKnowledgeRecord>;
  selectedNoteIds: Set<string>;
  selectionDisabled: boolean;
  onToggleNote: (noteId: string) => void;
  onToggleNotes: (noteIds: string[], selected: boolean) => void;
  depth?: number;
}

function nodeSourceNoteIds(
  node: KnowledgeNode,
  recordsById: Map<string, StructuredKnowledgeRecord>,
) {
  const ids = new Set<string>();
  for (const recordId of node.record_ids) {
    ids.add(recordsById.get(recordId)?.source_note_id ?? recordId);
  }
  for (const child of node.children) {
    for (const noteId of nodeSourceNoteIds(child, recordsById)) ids.add(noteId);
  }
  return Array.from(ids);
}

function SelectionCheckbox({
  checked,
  indeterminate = false,
  disabled = false,
  label,
  onChange,
}: {
  checked: boolean;
  indeterminate?: boolean;
  disabled?: boolean;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  const checkboxRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (checkboxRef.current) checkboxRef.current.indeterminate = indeterminate;
  }, [indeterminate]);
  return (
    <input
      ref={checkboxRef}
      className="selection-checkbox"
      type="checkbox"
      checked={checked}
      disabled={disabled}
      aria-label={label}
      onClick={(event) => event.stopPropagation()}
      onChange={(event) => onChange(event.target.checked)}
    />
  );
}

function KnowledgeTreeNode({
  node,
  notesById,
  recordsById,
  selectedNoteIds,
  selectionDisabled,
  onToggleNote,
  onToggleNotes,
  depth,
}: Omit<KnowledgeTreeProps, "nodes"> & { node: KnowledgeNode; depth: number }) {
  const [open, setOpen] = useState(depth < 1);
  const nestedRecords = countPlanRecords(node.children);
  const totalRecords = node.record_ids.length + nestedRecords;
  const sourceNoteIds = nodeSourceNoteIds(node, recordsById);
  const selectedCount = sourceNoteIds.filter((noteId) =>
    selectedNoteIds.has(noteId),
  ).length;

  return (
    <li className="knowledge-node">
      <details
        open={open}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary>
          <SelectionCheckbox
            checked={sourceNoteIds.length > 0 && selectedCount === sourceNoteIds.length}
            indeterminate={selectedCount > 0 && selectedCount < sourceNoteIds.length}
            disabled={selectionDisabled || sourceNoteIds.length === 0}
            label={`选择${node.title}下的全部资料`}
            onChange={(checked) => onToggleNotes(sourceNoteIds, checked)}
          />
          <span className="tree-icon" aria-hidden="true">
            <FolderTree size={16} strokeWidth={1.8} />
          </span>
          <span className="tree-title-block">
            <strong>{node.title}</strong>
            <small>
              {node.children.length > 0
                ? `${node.children.length} 个子分类`
                : "末级分类"}
            </small>
          </span>
          <span className="tree-count">{totalRecords} 条</span>
        </summary>

        {open && <div className="tree-node-content">
          {node.description && <p>{node.description}</p>}
          {node.record_ids.length > 0 && (
            <ul className="tree-records" aria-label={`${node.title}下的记录`}>
              {node.record_ids.map((recordId) => {
                const record = recordsById.get(recordId);
                const sourceNoteId = record?.source_note_id ?? recordId;
                const note = notesById.get(sourceNoteId);
                return (
                  <li
                    key={recordId}
                    className={selectedNoteIds.has(sourceNoteId) ? "is-selected" : undefined}
                  >
                    <SelectionCheckbox
                      checked={selectedNoteIds.has(sourceNoteId)}
                      disabled={selectionDisabled}
                      label={`选择${record?.title ?? note?.purpose ?? "资料"}`}
                      onChange={() => onToggleNote(sourceNoteId)}
                    />
                    <span>
                      <strong>{record?.title ?? note?.purpose ?? "已归档记录"}</strong>
                      <small>
                        {record
                          ? `${record.record_type} · ${record.tags.slice(0, 2).join(" · ") || "结构化记录"}`
                          : note
                            ? aiStatusLabel({ ai_status: note.ai_status })
                            : recordId}
                      </small>
                    </span>
                  </li>
                );
              })}
            </ul>
          )}
          <KnowledgeTree
            nodes={node.children}
            notesById={notesById}
            recordsById={recordsById}
            selectedNoteIds={selectedNoteIds}
            selectionDisabled={selectionDisabled}
            onToggleNote={onToggleNote}
            onToggleNotes={onToggleNotes}
            depth={depth + 1}
          />
        </div>}
      </details>
    </li>
  );
}

function KnowledgeTree({
  nodes,
  notesById,
  recordsById,
  selectedNoteIds,
  selectionDisabled,
  onToggleNote,
  onToggleNotes,
  depth = 0,
}: KnowledgeTreeProps) {
  if (nodes.length === 0) return null;

  return (
    <ul className={`knowledge-tree depth-${Math.min(depth, 3)}`}>
      {nodes.map((node) => (
        <KnowledgeTreeNode
          key={node.id}
          node={node}
          notesById={notesById}
          recordsById={recordsById}
          selectedNoteIds={selectedNoteIds}
          selectionDisabled={selectionDisabled}
          onToggleNote={onToggleNote}
          onToggleNotes={onToggleNotes}
          depth={depth}
        />
      ))}
    </ul>
  );
}

export function App() {
  const [view, setView] = useState<View>("library");
  const [settingsCategory, setSettingsCategory] =
    useState<SettingsCategory>("general");
  const [notes, setNotes] = useState<NoteSummary[]>([]);
  const [sourceIcons, setSourceIcons] = useState<Record<string, string>>({});
  const [selectedNote, setSelectedNote] = useState<Note | null>(null);
  const [selectedAssets, setSelectedAssets] = useState<Asset[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailRetryToken, setDetailRetryToken] = useState(0);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [managementEntry, setManagementEntry] = useState(false);
  const [editorAssets, setEditorAssets] = useState<Asset[]>([]);
  const [editorAssetBusy, setEditorAssetBusy] = useState(false);
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [shortcutReady, setShortcutReady] = useState(false);
  const [shortcutLabel, setShortcutLabel] = useState("Ctrl+Shift+Space");
  const [selectionCaptureReady, setSelectionCaptureReady] = useState(false);
  const [capturePluginStatus, setCapturePluginStatus] =
    useState<"loading" | "ready" | "missing" | "failed" | "disabled">("loading");
  const [captureShortcutReady, setCaptureShortcutReady] = useState(false);
  const [desktopRuntime, setDesktopRuntime] = useState(false);
  const [visualQa, setVisualQa] = useState(false);
  const [originalText, setOriginalText] = useState(initialDraft.originalText);
  const [editingOriginalText, setEditingOriginalText] = useState("");
  const [contentText, setContentText] = useState("");
  const [contentDocument, setContentDocument] = useState<ContentDocument | null>(null);
  const [editorRevision, setEditorRevision] = useState(0);
  const [aiEditInstruction, setAiEditInstruction] = useState("");
  const [aiEditing, setAiEditing] = useState(false);
  const [aiEditError, setAiEditError] = useState<string | null>(null);
  const [purpose, setPurpose] = useState(initialDraft.purpose);
  const [sourceApp, setSourceApp] = useState(initialDraft.sourceApp);
  const [sourceTitle, setSourceTitle] = useState(initialDraft.sourceTitle);
  const [knowledgePlan, setKnowledgePlan] = useState<KnowledgePlan | null>(null);
  const [knowledgeRecords, setKnowledgeRecords] = useState<StructuredKnowledgeRecord[]>([]);
  const [planNotes, setPlanNotes] = useState<NoteSummary[]>([]);
  const [planMode, setPlanMode] = useState<"tree" | "graph">("tree");
  const [selectedPlanNoteIds, setSelectedPlanNoteIds] = useState<Set<string>>(
    () => new Set(),
  );
  const [planPrivacyMode, setPlanPrivacyMode] = useState<boolean | null>(null);
  const [planReplanning, setPlanReplanning] = useState(false);
  const [planLoading, setPlanLoading] = useState(false);
  const [planError, setPlanError] = useState<string | null>(null);
  const [indexRebuilding, setIndexRebuilding] = useState(false);
  const [aiConfiguration, setAiConfiguration] =
    useState<AiConfiguration | null>(null);
  const [generalConfiguration, setGeneralConfiguration] =
    useState<GeneralConfiguration | null>(null);
  const [generalDraft, setGeneralDraft] = useState<GeneralSettings | null>(null);
  const [generalLoading, setGeneralLoading] = useState(false);
  const [generalSaving, setGeneralSaving] = useState(false);
  const [generalFeedback, setGeneralFeedback] = useState<{
    kind: "success" | "error";
    message: string;
  } | null>(null);
  const [aboutCheckState, setAboutCheckState] = useState<AboutCheckState>("idle");
  const [aboutCheckMessage, setAboutCheckMessage] = useState<string | null>(null);
  const [aboutLatestVersion, setAboutLatestVersion] = useState<string | null>(null);
  const [aboutLatestUrl, setAboutLatestUrl] = useState<string | null>(null);
  const [aiDraft, setAiDraft] = useState<AiSettings | null>(null);
  const [apiKey, setApiKey] = useState("");
  const [embeddingApiKey, setEmbeddingApiKey] = useState("");
  const [aiLoading, setAiLoading] = useState(false);
  const [aiSaving, setAiSaving] = useState(false);
  const [aiTesting, setAiTesting] = useState(false);
  const [retryingAiNoteId, setRetryingAiNoteId] = useState<string | null>(null);
  const [aiFeedback, setAiFeedback] = useState<{
    kind: "success" | "error";
    message: string;
  } | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const originalRef = useRef<HTMLTextAreaElement>(null);
  const purposeRef = useRef<HTMLTextAreaElement>(null);
  const aiEditInstructionRef = useRef<HTMLInputElement>(null);
  const requestIdRef = useRef(0);
  const detailRequestIdRef = useRef(0);
  const noteCacheRef = useRef(new Map<string, Note>());
  const noteRequestCacheRef = useRef(new Map<string, Promise<Note | null>>());
  const requestedSourceIconsRef = useRef(new Set<string>());
  const currentSelectionRef = useRef(selectedId);
  const currentQueryRef = useRef(query);
  const currentViewRef = useRef(view);
  const planRequestedRef = useRef(false);
  const aiRequestedRef = useRef(false);
  const generalRequestedRef = useRef(false);
  const retryingAiNoteIdRef = useRef<string | null>(null);

  const selectedSummary = useMemo(
    () => notes.find((note) => note.id === selectedId) ?? notes[0] ?? null,
    [notes, selectedId],
  );
  const planNotesById = useMemo(
    () => new Map(planNotes.map((note) => [note.id, note])),
    [planNotes],
  );
  const recordsById = useMemo(
    () => new Map(knowledgeRecords.map((record) => [record.id, record])),
    [knowledgeRecords],
  );
  const selectedPlanNotes = useMemo(
    () =>
      Array.from(selectedPlanNoteIds)
        .map((noteId) => planNotesById.get(noteId))
        .filter((note): note is NoteSummary => Boolean(note)),
    [planNotesById, selectedPlanNoteIds],
  );
  const eligiblePlanNoteCount = useMemo(
    () => planNotes.filter((note) => !["queued", "processing"].includes(note.ai_status)).length,
    [planNotes],
  );
  const planSelectionLimit = Math.min(eligiblePlanNoteCount, 40);
  const allPlanNotesSelected =
    eligiblePlanNoteCount > 0 &&
    eligiblePlanNoteCount <= 40 &&
    selectedPlanNoteIds.size === eligiblePlanNoteCount;
  const replanActionLabel = planReplanning
    ? "正在重新规划"
    : allPlanNotesSelected
      ? "全部重新规划"
      : selectedPlanNoteIds.size > 0
        ? `重新规划 ${selectedPlanNoteIds.size} 条`
        : "重新规划";
  const planNodeCount = useMemo(
    () => countPlanNodes(knowledgePlan?.roots ?? []),
    [knowledgePlan],
  );
  const planRecordCount = useMemo(
    () => countPlanRecords(knowledgePlan?.roots ?? []),
    [knowledgePlan],
  );
  const privacyModeDirty = Boolean(
    aiDraft &&
      aiConfiguration &&
      aiDraft.privacy_mode !== aiConfiguration.settings.privacy_mode,
  );
  const generalSettingsDirty = Boolean(
    generalDraft &&
      generalConfiguration &&
      JSON.stringify(generalDraft) !==
        JSON.stringify(generalConfiguration.settings),
  );
  const planOperationsBusy = planReplanning || indexRebuilding;
  const hasPlanContent = Boolean(
    knowledgePlan &&
      (planNotes.length > 0 ||
        knowledgePlan.roots.length > 0 ||
        knowledgeRecords.length > 0),
  );
  const requestView = useCallback(
    (nextView: View) => {
      if (
        view === "settings" &&
        nextView !== "settings" &&
        (privacyModeDirty || generalSettingsDirty)
      ) {
        if (privacyModeDirty) {
          setAiFeedback({ kind: "error", message: UNSAVED_PRIVACY_MESSAGE });
        }
        if (generalSettingsDirty) {
          setGeneralFeedback({
            kind: "error",
            message: "设置还有未保存的更改，请先保存或恢复后再离开。",
          });
        }
        return false;
      }
      setView(nextView);
      return true;
    },
    [generalSettingsDirty, privacyModeDirty, view],
  );
  const runtimeStatusLabel = !desktopRuntime
    ? "浏览器预览"
    : selectionCaptureReady
      ? captureShortcutReady
        ? "划词捕捉已启用"
        : "划词可用，快捷键冲突"
      : shortcutReady
        ? "仅快捷检索可用"
        : "桌面捕捉不可用";
  const selectedAiFailure =
    selectedNote?.ai_status === "failed"
      ? aiFailurePresentation(selectedNote)
      : null;

  currentSelectionRef.current = selectedId;
  currentQueryRef.current = query;
  currentViewRef.current = view;

  const refresh = useCallback(async (searchQuery: string) => {
    const requestId = ++requestIdRef.current;
    setLoading(true);
    setError(null);
    try {
      const nextNotes = searchQuery.trim()
        ? await searchNotes(searchQuery)
        : await listNotes();
      if (requestId !== requestIdRef.current) return;
      setNotes(nextNotes);
      setSelectedId((current) =>
        nextNotes.some((note) => note.id === current)
          ? current
          : (nextNotes[0]?.id ?? null),
      );
    } catch (reason) {
      if (requestId === requestIdRef.current) {
        setError(reason instanceof Error ? reason.message : String(reason));
      }
    } finally {
      if (requestId === requestIdRef.current) setLoading(false);
    }
  }, []);

  const loadNote = useCallback((noteId: string) => {
    const cached = noteCacheRef.current.get(noteId);
    if (cached) return Promise.resolve(cached);
    const pending = noteRequestCacheRef.current.get(noteId);
    if (pending) return pending;

    const request = getNote(noteId)
      .then((note) => {
        if (note) noteCacheRef.current.set(note.id, note);
        return note;
      })
      .finally(() => {
        noteRequestCacheRef.current.delete(noteId);
      });
    noteRequestCacheRef.current.set(noteId, request);
    return request;
  }, []);

  useEffect(() => {
    const sourceApps = Array.from(
      new Set(notes.map((note) => note.source_app).filter((value): value is string => Boolean(value))),
    );
    const missingApps = sourceApps.filter(
      (sourceApp) => !requestedSourceIconsRef.current.has(sourceApp),
    );
    if (missingApps.length === 0) return;
    for (const sourceApp of missingApps) requestedSourceIconsRef.current.add(sourceApp);
    let disposed = false;
    void getSourceAppIcons(missingApps)
      .then((icons) => {
        if (!disposed) setSourceIcons((current) => ({ ...current, ...icons }));
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
    };
  }, [notes]);

  useEffect(() => {
    void getRuntimeStatus().then((status) => {
      setShortcutReady(status.shortcutRegistered);
      setShortcutLabel(status.shortcutLabel);
      setSelectionCaptureReady(status.selectionCaptureReady);
      setCapturePluginStatus(status.capturePluginStatus);
      setCaptureShortcutReady(status.captureShortcutRegistered);
      setDesktopRuntime(status.desktopRuntime);
      setVisualQa(status.visualQa);
      if (status.visualQa) {
        setEditingId(null);
        setOriginalText("");
        setPurpose("");
        setSourceApp("");
        setSourceTitle("");
      }
      void markReleaseSmokeFrontendReady().catch(() => undefined);
    });
    let disposed = false;
    let unlisten: Awaited<ReturnType<typeof onFocusSearch>>;
    void onFocusSearch(() => {
      if (requestView("library")) {
        window.setTimeout(() => searchRef.current?.focus(), 0);
      }
    }).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [requestView]);

  useEffect(() => {
    const trimmedLength = query.trim().length;
    const delay = trimmedLength > 0 && trimmedLength < 3 ? 240 : 140;
    const timer = window.setTimeout(() => void refresh(query), delay);
    return () => window.clearTimeout(timer);
  }, [query, refresh]);

  const loadKnowledgePlan = useCallback(async () => {
    setPlanLoading(true);
    setPlanError(null);
    try {
      const [plan, records, completeNotes] = await Promise.all([
        getKnowledgePlan(),
        getKnowledgeRecords(),
        listNotes(PLAN_NOTE_FETCH_LIMIT),
      ]);
      setKnowledgePlan(plan);
      setKnowledgeRecords(records);
      setPlanNotes(completeNotes);
    } catch (reason) {
      setPlanError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setPlanLoading(false);
    }
  }, []);

  const loadPlanPrivacyMode = useCallback(async () => {
    try {
      const configuration = await getAiConfiguration();
      setPlanPrivacyMode(configuration.settings.privacy_mode);
    } catch {
      setPlanPrivacyMode(null);
    }
  }, []);

  const loadAiConfiguration = useCallback(async () => {
    setAiLoading(true);
    setAiFeedback(null);
    try {
      const configuration = await getAiConfiguration();
      setAiConfiguration(configuration);
      setAiDraft(structuredClone(configuration.settings));
      setPlanPrivacyMode(configuration.settings.privacy_mode);
      planRequestedRef.current = false;
      setApiKey("");
      setEmbeddingApiKey("");
    } catch (reason) {
      setAiFeedback({
        kind: "error",
        message: reason instanceof Error ? reason.message : String(reason),
      });
    } finally {
      setAiLoading(false);
    }
  }, []);

  const loadGeneralConfiguration = useCallback(async () => {
    setGeneralLoading(true);
    setGeneralFeedback(null);
    try {
      const configuration = await getGeneralConfiguration();
      setGeneralConfiguration(configuration);
      setGeneralDraft(structuredClone(configuration.settings));
    } catch (reason) {
      setGeneralFeedback({
        kind: "error",
        message: reason instanceof Error ? reason.message : String(reason),
      });
    } finally {
      setGeneralLoading(false);
    }
  }, []);

  useEffect(() => {
    if (view === "plan" && !planRequestedRef.current) {
      planRequestedRef.current = true;
      void loadKnowledgePlan();
      void loadPlanPrivacyMode();
    }
    if (view === "settings" && !aiRequestedRef.current) {
      aiRequestedRef.current = true;
      void loadAiConfiguration();
    }
    if (view === "settings" && !generalRequestedRef.current) {
      generalRequestedRef.current = true;
      void loadGeneralConfiguration();
    }
  }, [
    loadAiConfiguration,
    loadGeneralConfiguration,
    loadKnowledgePlan,
    loadPlanPrivacyMode,
    view,
  ]);

  useEffect(() => {
    if (generalDraft) applyGeneralAppearance(generalDraft, { cache: false });
  }, [generalDraft]);

  useEffect(() => {
    let disposed = false;
    let unlisten: Awaited<ReturnType<typeof onNoteAiUpdated>>;
    void onNoteAiUpdated((update) => {
      noteCacheRef.current.delete(update.noteId);
      void refresh(currentQueryRef.current);
      if (currentSelectionRef.current === update.noteId) {
        setDetailRetryToken((value) => value + 1);
      }
      planRequestedRef.current = false;
      if (currentViewRef.current === "plan" && update.status === "completed") {
        planRequestedRef.current = true;
        void loadKnowledgePlan();
      }
    }).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadKnowledgePlan, refresh]);

  useEffect(() => {
    let disposed = false;
    let unlisten: Awaited<ReturnType<typeof onNoteSaved>>;
    void onNoteSaved((payload) => {
      const noteId = payload?.noteId ?? payload?.note_id;
      if (noteId) noteCacheRef.current.delete(noteId);
      void refresh(currentQueryRef.current);
      if (noteId && currentSelectionRef.current === noteId) {
        setDetailRetryToken((value) => value + 1);
      }
      planRequestedRef.current = false;
      if (currentViewRef.current === "plan") {
        planRequestedRef.current = true;
        void loadKnowledgePlan();
      }
    }).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadKnowledgePlan, refresh]);

  useEffect(() => {
    if (!selectedId) {
      setSelectedNote(null);
      setSelectedAssets([]);
      return;
    }
    const requestId = ++detailRequestIdRef.current;
    setDetailError(null);
    setSelectedAssets([]);
    const cached = noteCacheRef.current.get(selectedId) ?? null;
    if (cached) {
      setSelectedNote(cached);
      setDetailLoading(false);
    } else {
      setSelectedNote(null);
      setDetailLoading(true);
    }
    void Promise.all([loadNote(selectedId), listNoteAssets(selectedId)])
      .then(([note, assets]) => {
        if (requestId === detailRequestIdRef.current) {
          setSelectedNote(note);
          setSelectedAssets(assets);
        }
      })
      .catch((reason) => {
        if (requestId === detailRequestIdRef.current) {
          setDetailError(reason instanceof Error ? reason.message : String(reason));
        }
      })
      .finally(() => {
        if (requestId === detailRequestIdRef.current) setDetailLoading(false);
      });
  }, [selectedId, detailRetryToken, loadNote]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 2200);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    if (editingId || visualQa) return;
    try {
      if (originalText || purpose) {
        localStorage.setItem(
          CAPTURE_DRAFT_KEY,
          JSON.stringify({ originalText, purpose, sourceApp, sourceTitle }),
        );
      } else {
        localStorage.removeItem(CAPTURE_DRAFT_KEY);
      }
    } catch {
      // Draft persistence is best-effort; the current session still retains it.
    }
  }, [editingId, originalText, purpose, sourceApp, sourceTitle, visualQa]);

  function openEditor(note: Note, focusTarget: "editor" | "ai" = "editor") {
    if (!requestView("capture")) return;
    setEditingId(note.id);
    setManagementEntry(false);
    setEditingOriginalText(note.original_text);
    setContentText(noteContentText(note));
    setContentDocument(
      note.content_document ?? plainTextContentDocument(noteContentText(note)),
    );
    setEditorRevision((revision) => revision + 1);
    setAiEditInstruction("");
    setAiEditError(null);
    setPurpose(note.purpose);
    setSourceApp(note.source.app ?? "");
    setSourceTitle(note.source.title ?? "");
    setEditorAssets(selectedNote?.id === note.id ? selectedAssets : []);
    setEditorAssetBusy(true);
    void listNoteAssets(note.id)
      .then(setEditorAssets)
      .catch((reason: unknown) => {
        setError(reason instanceof Error ? reason.message : "无法读取附件。");
      })
      .finally(() => setEditorAssetBusy(false));
    setError(null);
    window.setTimeout(() => {
      if (focusTarget === "ai") {
        aiEditInstructionRef.current?.focus();
        return;
      }
      purposeRef.current?.focus();
    }, 0);
  }

  function openManagementEntry() {
    if (!requestView("capture")) return;
    setEditingId(null);
    setManagementEntry(true);
    setEditingOriginalText("");
    setOriginalText("");
    setContentText("");
    setContentDocument(null);
    setPurpose("");
    setSourceApp("");
    setSourceTitle("");
    setAiEditInstruction("");
    setAiEditError(null);
    setEditorAssets([]);
    setEditorAssetBusy(false);
    setError(null);
    window.setTimeout(() => originalRef.current?.focus(), 0);
  }

  async function handlePickEditorAsset(kind: AssetPickerKind) {
    if (editorAssetBusy || saving) return;
    setEditorAssetBusy(true);
    setError(null);
    try {
      const paths = await pickAssetPaths(kind);
      if (!paths.length) return;
      const imported = await importAssets(paths.slice(0, 20));
      setEditorAssets((current) => {
        const assetIds = new Set(current.map((asset) => asset.id));
        const next = [...current];
        for (const asset of imported) {
          if (assetIds.has(asset.id)) continue;
          next.push(asset);
          assetIds.add(asset.id);
          if (next.length === 20) break;
        }
        return next;
      });
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "附件导入失败，请重试。");
    } finally {
      setEditorAssetBusy(false);
    }
  }

  async function openEditorById(
    noteId: string,
    focusTarget: "editor" | "ai" = "editor",
  ) {
    setSelectedId(noteId);
    setDetailError(null);
    try {
      const note = await loadNote(noteId);
      if (!note) throw new Error("这条记录已不存在，请刷新资料库后重试。");
      openEditor(note, focusTarget);
    } catch (reason) {
      setDetailError(reason instanceof Error ? reason.message : String(reason));
    }
  }

  async function handleSave(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const savableContent = editingId ? contentText : originalText;
    if ((!savableContent.trim() && editorAssets.length === 0) || !purpose.trim()) {
      setError(editingId ? "整理内容或附件至少保留一项，并填写用途。" : "请输入原文或添加附件，并填写用途。");
      return;
    }

    setSaving(true);
    setError(null);
    try {
      const assetIds = editorAssets.map((asset) => asset.id);
      const note = editingId
        ? await updateNoteWithAssets(editingId, {
            content_text: contentText,
            content_document: contentText.trim()
              ? (contentDocument ?? plainTextContentDocument(contentText))
              : undefined,
            purpose,
            asset_ids: assetIds,
          })
        : originalText.trim()
          ? assetIds.length > 0
            ? await createNoteWithAssets({
                original_text: originalText,
                purpose,
                source_app: sourceValueForStorage(sourceApp),
                source_title: sourceTitle || undefined,
              }, assetIds)
            : await createNote({
                original_text: originalText,
                purpose,
                source_app: sourceValueForStorage(sourceApp),
                source_title: sourceTitle || undefined,
              })
          : await createAssetNote({
              asset_ids: assetIds,
              purpose,
              source_app: sourceValueForStorage(sourceApp),
              source_title: sourceTitle || undefined,
            });
      const wasEditing = Boolean(editingId);
      noteCacheRef.current.set(note.id, note);
      if (wasEditing) {
        const draft = readCaptureDraft();
        setOriginalText(draft.originalText);
        setPurpose(draft.purpose);
        setSourceApp(draft.sourceApp);
        setSourceTitle(draft.sourceTitle);
      } else {
        try {
          localStorage.removeItem(CAPTURE_DRAFT_KEY);
        } catch {
          // The successful database save is authoritative.
        }
        setOriginalText("");
        setPurpose("");
        setSourceApp("");
        setSourceTitle("");
      }
      setEditingId(null);
      setManagementEntry(false);
      setEditingOriginalText("");
      setContentText("");
      setContentDocument(null);
      setAiEditInstruction("");
      setAiEditError(null);
      setSelectedAssets(editorAssets);
      setEditorAssets([]);
      setEditorAssetBusy(false);
      setQuery("");
      await refresh("");
      setSelectedId(note.id);
      setSelectedNote(note);
      setView("library");
      setNotice(editingId ? "修改已保存" : "已保存到本地");
      await new Promise<void>((resolve) => window.requestAnimationFrame(() => resolve()));
      void animateProductState(
        document.querySelector(".toast"),
        { opacity: [0, 1], transform: ["translateY(10px)", "translateY(0px)"] },
        { duration: 0.18 },
      );
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setSaving(false);
    }
  }

  async function copyOriginal(note: Note) {
    try {
      await navigator.clipboard.writeText(note.original_text);
      setNotice("原始捕获已复制");
    } catch {
      setError("无法写入剪贴板。");
    }
  }

  async function copyOrganized(note: Note) {
    try {
      await navigator.clipboard.writeText(noteContentText(note));
      setNotice("整理内容已复制");
    } catch {
      setError("无法写入剪贴板。");
    }
  }

  async function copySettingsPath(path: string | undefined, label: string) {
    if (!path) return;
    try {
      await navigator.clipboard.writeText(path);
      setNotice(`${label}已复制`);
    } catch {
      setGeneralFeedback({ kind: "error", message: "无法写入剪贴板。" });
    }
  }

  async function handleAiEdit(instruction = aiEditInstruction) {
    if (!editingId || aiEditing) return;
    setAiEditing(true);
    setAiEditError(null);
    try {
      const checkpoint = await checkpointNote(editingId, {
        content_text: contentText,
        content_document: contentDocument ?? plainTextContentDocument(contentText),
        purpose,
      });
      noteCacheRef.current.set(checkpoint.id, checkpoint);
      const preview = await aiEditContent(editingId, instruction.trim());
      validateAiEditPreview(preview.content_text, preview.content_document);
      await animateProductState(
        document.querySelector(".working-copy-section .content-editor"),
        { opacity: [1, 0.4], transform: ["translateY(0px)", "translateY(4px)"] },
        { duration: 0.12 },
      );
      setContentText(preview.content_text);
      setContentDocument(preview.content_document);
      setEditorRevision((revision) => revision + 1);
      setAiEditInstruction(instruction.trim());
      await new Promise<void>((resolve) => window.requestAnimationFrame(() => resolve()));
      await animateProductState(
        document.querySelector(".working-copy-section .content-editor"),
        { opacity: [0.4, 1], transform: ["translateY(4px)", "translateY(0px)"] },
        { duration: 0.19 },
      );
      setNotice("AI 编辑预览已生成，请确认后保存");
    } catch (reason) {
      setAiEditError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setAiEditing(false);
    }
  }

  async function handleRetryAiEnrichment(note: Note) {
    if (retryingAiNoteIdRef.current) return;
    retryingAiNoteIdRef.current = note.id;
    setRetryingAiNoteId(note.id);
    setError(null);
    try {
      const queuedNote = await retryAiEnrichment(note.id);
      setSelectedNote((current) =>
        current?.id === queuedNote.id ? queuedNote : current,
      );
      setNotes((current) =>
        current.map((summary) =>
          summary.id === queuedNote.id
            ? {
                ...summary,
                purpose: queuedNote.purpose,
                ai_status: queuedNote.ai_status,
                source_app: queuedNote.source.app,
                updated_at: queuedNote.updated_at,
              }
            : summary,
        ),
      );
      setNotice("已重新提交 AI 归纳");
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (retryingAiNoteIdRef.current === note.id) {
        retryingAiNoteIdRef.current = null;
        setRetryingAiNoteId(null);
      }
    }
  }

  async function handleRebuildIndex() {
    if (indexRebuilding || planReplanning) return;
    setIndexRebuilding(true);
    setPlanError(null);
    try {
      const result = await rebuildSemanticIndex();
      await loadKnowledgePlan();
      setNotice(result.message ?? `语义索引已更新 · ${result.indexed} 条`);
    } catch (reason) {
      setPlanError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setIndexRebuilding(false);
    }
  }

  function togglePlanNote(noteId: string) {
    if (planOperationsBusy) return;
    const next = new Set(selectedPlanNoteIds);
    if (next.has(noteId)) {
      next.delete(noteId);
    } else {
      const note = planNotesById.get(noteId);
      if (note && ["queued", "processing"].includes(note.ai_status)) {
        setPlanError("正在归纳的资料暂时不能重新规划。");
        return;
      }
      if (next.size < 40) {
        next.add(noteId);
      } else {
        setPlanError("每次最多重新规划 40 条资料。");
      }
    }
    setSelectedPlanNoteIds(next);
  }

  function togglePlanNotes(noteIds: string[], selected: boolean) {
    if (planOperationsBusy) return;
    const next = new Set(selectedPlanNoteIds);
    if (!selected) {
      for (const noteId of noteIds) next.delete(noteId);
      setSelectedPlanNoteIds(next);
      return;
    }
    let limited = false;
    for (const noteId of noteIds) {
      const note = planNotesById.get(noteId);
      if (note && ["queued", "processing"].includes(note.ai_status)) continue;
      if (next.size >= 40) {
        limited = true;
        break;
      }
      next.add(noteId);
    }
    if (limited) setPlanError("已选择前 40 条可规划资料。");
    setSelectedPlanNoteIds(next);
  }

  function selectAllPlanNotes() {
    if (planOperationsBusy) return;
    const eligible = planNotes
      .filter((note) => !["queued", "processing"].includes(note.ai_status))
      .map((note) => note.id);
    setSelectedPlanNoteIds(new Set(eligible.slice(0, 40)));
    setPlanError(eligible.length > 40 ? "已选择前 40 条可规划资料。" : null);
  }

  async function handleReplanKnowledge() {
    if (privacyModeDirty) {
      setPlanError(UNSAVED_PRIVACY_MESSAGE);
      return;
    }
    if (planPrivacyMode === null) {
      setPlanError("请先到 AI 设置确认隐私模式，再重新规划资料。");
      return;
    }
    if (selectedPlanNoteIds.size === 0 || planReplanning || indexRebuilding) return;
    setPlanReplanning(true);
    setPlanError(null);
    try {
      const result = await replanKnowledge(Array.from(selectedPlanNoteIds));
      setSelectedPlanNoteIds(new Set());
      await loadKnowledgePlan();
      setNotice(
        `规划完成：${result.replanned} 条来源资料拆分为 ${result.structured_records} 条知识记录，未选资料保持不变`,
      );
    } catch (reason) {
      setPlanError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setPlanReplanning(false);
    }
  }

  function openGraphSource(noteId: string) {
    if (!requestView("library")) return;
    setSelectedId(noteId);
    setQuery("");
  }

  async function handleSaveGeneralSettings() {
    if (!generalDraft || generalSaving) return;
    setGeneralSaving(true);
    setGeneralFeedback(null);
    try {
      const configuration = await saveGeneralConfiguration(generalDraft);
      setGeneralConfiguration(configuration);
      setGeneralDraft(structuredClone(configuration.settings));
      const status = await getRuntimeStatus();
      setShortcutReady(status.shortcutRegistered);
      setShortcutLabel(status.shortcutLabel);
      setSelectionCaptureReady(
        configuration.settings.selection_popup_enabled &&
          status.selectionCaptureReady,
      );
      setCaptureShortcutReady(status.captureShortcutRegistered);
      setGeneralFeedback({ kind: "success", message: "设置已保存并立即生效。" });
      setNotice("设置已保存");
    } catch (reason) {
      setGeneralFeedback({
        kind: "error",
        message: reason instanceof Error ? reason.message : String(reason),
      });
    } finally {
      setGeneralSaving(false);
    }
  }

  async function handleCheckForUpdate() {
    if (!githubRepository || aboutCheckState === "checking") {
      setAboutCheckState("error");
      setAboutCheckMessage("GitHub 发布仓库尚未配置，请先在 CI 中设置 VITE_SHIYONG_GITHUB_REPOSITORY。");
      return;
    }
    setAboutCheckState("checking");
    setAboutCheckMessage(null);
    setAboutLatestVersion(null);
    setAboutLatestUrl(null);
    const controller = new AbortController();
    const timeout = window.setTimeout(() => controller.abort(), 8_000);
    try {
      const response = await fetch(
        `https://api.github.com/repos/${githubRepository}/releases/latest`,
        {
          headers: {
            Accept: "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
          },
          signal: controller.signal,
        },
      );
      if (!response.ok) {
        throw new Error(response.status === 404 ? "还没有可用的稳定版本。" : "暂时无法连接 GitHub Releases。");
      }
      const payload: unknown = await response.json();
      if (!payload || typeof payload !== "object") throw new Error("GitHub 返回的数据格式无效。");
      const release = payload as { tag_name?: unknown; html_url?: unknown; prerelease?: unknown };
      const version = typeof release.tag_name === "string" ? release.tag_name : "";
      const url = typeof release.html_url === "string" ? release.html_url : githubReleasesUrl;
      if (!version || release.prerelease === true) throw new Error("没有可用的稳定版本。");
      setAboutLatestVersion(version);
      setAboutLatestUrl(url ?? null);
      if (compareVersions(version, generalConfiguration?.version ?? "0.1.4") > 0) {
        setAboutCheckState("available");
        setAboutCheckMessage(`发现新版本 ${version}，请打开 GitHub 发布页下载签名安装包。`);
      } else {
        setAboutCheckState("current");
        setAboutCheckMessage("当前已是最新版本。");
      }
    } catch (reason) {
      setAboutCheckState("error");
      setAboutCheckMessage(
        reason instanceof DOMException && reason.name === "AbortError"
          ? "连接 GitHub 超时，请稍后重试。"
          : reason instanceof Error
            ? reason.message
            : "检查更新失败。",
      );
    } finally {
      window.clearTimeout(timeout);
    }
  }

  async function handleOpenGitHub(url: string | null) {
    if (!url) return;
    try {
      await openExternalUrl(url);
    } catch (reason) {
      setAboutCheckState("error");
      setAboutCheckMessage(reason instanceof Error ? reason.message : "无法打开 GitHub 链接。");
    }
  }

  async function handleSaveAiSettings(event?: FormEvent<HTMLFormElement>) {
    event?.preventDefault();
    if (!aiDraft) return;
    const embeddingChanged = Boolean(
      aiConfiguration &&
        JSON.stringify(aiConfiguration.settings.embedding ?? null) !==
          JSON.stringify(aiDraft.embedding ?? null),
    );
    setAiSaving(true);
    setAiFeedback(null);
    try {
      const configuration = await saveAiConfiguration({
        settings: aiDraft,
        api_key: apiKey.trim() || undefined,
        embedding_api_key: embeddingApiKey.trim() || undefined,
      });
      setAiConfiguration(configuration);
      setAiDraft(structuredClone(configuration.settings));
      setPlanPrivacyMode(configuration.settings.privacy_mode);
      planRequestedRef.current = false;
      setApiKey("");
      setEmbeddingApiKey("");
      setAiFeedback({
        kind: "success",
        message:
          embeddingChanged && aiDraft.embedding
            ? "AI 配置已安全保存。Embedding 配置发生变化，请到知识规划重建语义索引。"
            : embeddingChanged
              ? "AI 配置已保存。Embedding 已关闭，将自动使用 FTS5 与既有标题规划。"
              : "AI 配置已安全保存。",
      });
      setNotice("AI 配置已保存");
    } catch (reason) {
      setAiFeedback({
        kind: "error",
        message: reason instanceof Error ? reason.message : String(reason),
      });
    } finally {
      setAiSaving(false);
    }
  }

  async function handleTestAiConnection() {
    if (!aiDraft) return;
    setAiTesting(true);
    setAiFeedback(null);
    try {
      const result = await testAiConnection({
        settings: aiDraft,
        api_key: apiKey.trim() || undefined,
        embedding_api_key: embeddingApiKey.trim() || undefined,
      });
      setAiFeedback({
        kind: result.ok ? "success" : "error",
        message:
          result.latency_ms == null
            ? result.message
            : `${result.message} · ${result.latency_ms} ms`,
      });
    } catch (reason) {
      setAiFeedback({
        kind: "error",
        message: reason instanceof Error ? reason.message : String(reason),
      });
    } finally {
      setAiTesting(false);
    }
  }

  return (
    <div className="window-shell">
      {desktopRuntime && (
        <>
          <div
            className="window-drag-region"
            data-tauri-drag-region
            onDoubleClick={() => void toggleMainWindowMaximized()}
            aria-hidden="true"
          />
          <div className="window-controls" aria-label="窗口控制">
            <button
              className="window-control"
              type="button"
              onClick={() => void minimizeMainWindow()}
              aria-label="最小化"
              title="最小化"
            >
              <Minus size={15} strokeWidth={1.7} aria-hidden="true" />
            </button>
            <button
              className="window-control"
              type="button"
              onClick={() => void toggleMainWindowMaximized()}
              aria-label="最大化或还原"
              title="最大化或还原"
            >
              <Square size={12} strokeWidth={1.6} aria-hidden="true" />
            </button>
            <button
              className="window-control window-control-close"
              type="button"
              onClick={() => void closeMainWindow()}
              aria-label="关闭到后台"
              title="关闭到后台"
            >
              <X size={15} strokeWidth={1.7} aria-hidden="true" />
            </button>
          </div>
        </>
      )}

      <main className={`app-layout mode-${view}`}>
      <aside className="sidebar" aria-label="主导航">
        <div className="brand-lockup">
          <span className="brand-mark" aria-hidden="true" />
          <span className="brand-copy">
            <span className="brand-name">拾用</span>
            <span className="brand-tagline">工作资料，随手可用</span>
          </span>
        </div>

        <button
          className="button primary create-button"
          onClick={() => void openCaptureOverlay()}
          aria-label="快速记录"
          title="快速记录"
        >
          <Plus size={17} aria-hidden="true" />
          快速记录
        </button>

        <div className="nav-section">
          <span className="nav-label">工作区</span>
          <nav className="nav-list" aria-label="工作区">
            <button
              className="nav-item"
              aria-current={view === "library" ? "page" : undefined}
              aria-label="资料库"
              title="资料库"
              onClick={() => requestView("library")}
            >
              <BookOpenText size={17} aria-hidden="true" />
              <span>资料库</span>
              <span className="nav-count">{notes.length}</span>
            </button>
            <button
              className="nav-item"
              aria-current={view === "plan" ? "page" : undefined}
              aria-label="知识规划"
              title="知识规划"
              onClick={() => requestView("plan")}
            >
              <Layers3 size={17} aria-hidden="true" />
              <span>知识规划</span>
            </button>
            <button
              className="nav-item"
              aria-current={view === "settings" ? "page" : undefined}
              aria-label="设置"
              title="设置"
              onClick={() => requestView("settings")}
            >
              <Settings2 size={17} aria-hidden="true" />
              <span>设置</span>
            </button>
          </nav>
        </div>

        <div className="sidebar-footer">
          <div className="runtime-state" title={runtimeStatusLabel}>
            <span
              className={`status-dot ${selectionCaptureReady || shortcutReady ? "ready" : "muted"}`}
              aria-hidden="true"
            />
            <span>{runtimeStatusLabel}</span>
          </div>
          {desktopRuntime && (
            <button
              className="sidebar-quit"
              onClick={() => void quitApp()}
              aria-label="退出拾用"
              title="退出拾用"
            >
              <Power size={15} aria-hidden="true" />
            </button>
          )}
        </div>
      </aside>

      {view === "library" && (
      <section className="library-pane" aria-label="资料库">
        <header className="library-header">
          <div>
            <span className="eyebrow">资料库</span>
            <h1>工作资料</h1>
          </div>
        </header>

        <div className="search-area">
          <div className="search-box">
            <Search size={16} aria-hidden="true" />
            <input
              ref={searchRef}
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onFocus={() => setView("library")}
              placeholder="搜索原文、用途或标签"
              aria-label="搜索资料库"
            />
            {loading ? (
              <LoaderCircle className="spin" size={15} aria-label="搜索中" />
            ) : (
              <kbd aria-hidden="true">Ctrl ⇧ Space</kbd>
            )}
          </div>
        </div>

        <div className="list-heading">
          <span>{query ? "搜索结果" : "最近使用"}</span>
          {query && <span>{notes.length} 条</span>}
        </div>

        <div className="note-list" aria-live="polite" aria-busy={loading}>
          {error && view === "library" ? (
            <div className="list-error" role="alert">
              <p>{error}</p>
              <button className="button secondary" onClick={() => void refresh(query)}>
                <RotateCcw size={15} aria-hidden="true" />
                重试
              </button>
            </div>
          ) : !loading && notes.length === 0 ? (
            <div className="empty-list">
              <BookOpenText size={22} aria-hidden="true" />
              <strong>{query ? "没有匹配的记录" : "资料库还是空的"}</strong>
              <p>{query ? "换一个关键词试试" : "先保存一条经常会用到的内容"}</p>
              {!query && (
                <button className="button secondary" onClick={openManagementEntry}>
                  <Plus size={16} aria-hidden="true" />
                  新建记录
                </button>
              )}
            </div>
          ) : (
            <ul>
              {notes.map((note) => (
                <li key={note.id}>
                  <div
                    className="note-row-shell"
                    aria-current={selectedSummary?.id === note.id ? "true" : undefined}
                  >
                    <button
                      className={`note-row${note.source_app ? " has-source-icon" : ""}`}
                      type="button"
                      onClick={() => {
                        setSelectedId(note.id);
                        setView("library");
                      }}
                    >
                      {note.source_app && (
                        <SourceAppVisual
                          app={note.source_app}
                          nativeIcon={sourceIcons[note.source_app]}
                          prominent
                        />
                      )}
                      <span className="note-row-copy">
                        <span className="note-purpose">{note.purpose}</span>
                        <span className="note-preview">
                          {note.original_preview.replace(/\s+/g, " ")}
                        </span>
                        <span className="note-meta">
                          <span>{sourceDisplayName(note.source_app)}</span>
                          <time dateTime={note.created_at}>
                            {dateFormatter.format(new Date(note.created_at))}
                          </time>
                        </span>
                      </span>
                    </button>
                    <span className="note-row-actions" aria-label="记录操作">
                      <button
                        className="note-row-action"
                        type="button"
                        onClick={() => void openEditorById(note.id)}
                        aria-label={`编辑内容：${note.purpose}`}
                        title="编辑内容"
                      >
                        <PencilLine size={15} aria-hidden="true" />
                      </button>
                      <button
                        className="note-row-action"
                        type="button"
                        onClick={() => void openEditorById(note.id, "ai")}
                        aria-label={`AI 编辑：${note.purpose}`}
                        title="AI 编辑"
                      >
                        <Sparkles size={15} aria-hidden="true" />
                      </button>
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>
      )}

      <section className={`workspace-pane${view === "library" && selectedNote ? " workspace-pane-detail" : ""}`}>
        {view === "capture" ? (
          <div className="workspace-inner capture-view">
            <header className="workspace-header capture-header">
              <div className="page-title-block">
                <span className="eyebrow capture-eyebrow">
                  <FilePlus2 size={14} aria-hidden="true" />
                  {editingId ? "内容工作副本" : managementEntry ? "管理端录入" : "快速记录"}
                </span>
                <h1>{editingId ? "整理并校对这条资料" : managementEntry ? "录入一条工作资料" : "保存一条工作资料"}</h1>
                <p>
                  {editingId
                    ? "AI 与人工只编辑工作副本；原始捕获始终保留，便于核对。"
                    : managementEntry
                      ? "在管理端直接录入文字或附件，不打断当前工作。"
                      : "保留原文，再写清楚它以后用来做什么。"}
                </p>
                {editingId && (sourceApp || sourceTitle) && (
                  <span className="capture-source capture-source-heading">
                    {sourceApp && (
                      <SourceAppVisual app={sourceApp} nativeIcon={sourceIcons[sourceApp]} />
                    )}
                    {[sourceDisplayName(sourceApp), sourceTitle].filter(Boolean).join(" · ")}
                  </span>
                )}
              </div>
              <span className="draft-indicator">
                <span aria-hidden="true" />
                {editingId ? "原始捕获已锁定" : "草稿自动保留"}
              </span>
            </header>

            <form
              className={`capture-form${editingId ? " is-editing" : ""}`}
              onSubmit={handleSave}
            >
              {editingId ? (
                <div className="editing-workspace">
                  <section className="ai-edit-panel" aria-labelledby="ai-edit-heading">
                    <div className="ai-edit-heading">
                      <span className="ai-edit-symbol" aria-hidden="true">
                        <Sparkles size={17} />
                      </span>
                      <div>
                        <h2 id="ai-edit-heading">AI 智能编辑</h2>
                        <p>生成结果先作为预览，确认后再保存。</p>
                      </div>
                    </div>
                    <div className="ai-edit-command">
                      <label className="sr-only" htmlFor="ai-edit-instruction">
                        AI 编辑要求
                      </label>
                      <input
                        ref={aiEditInstructionRef}
                        id="ai-edit-instruction"
                        value={aiEditInstruction}
                        onChange={(event) => setAiEditInstruction(event.target.value)}
                        placeholder="留空则仅优化内容结构与排版"
                        maxLength={1000}
                        disabled={aiEditing}
                      />
                      <button
                        className="button ai-edit-submit"
                        type="button"
                        disabled={aiEditing || !contentText.trim()}
                        onClick={() => void handleAiEdit()}
                      >
                        {aiEditing ? (
                          <LoaderCircle className="spin" size={16} aria-hidden="true" />
                        ) : (
                          <Sparkles size={16} aria-hidden="true" />
                        )}
                        {aiEditing ? "正在整理" : "生成预览"}
                      </button>
                    </div>
                    <div className="ai-edit-presets" aria-label="常用编辑要求">
                      {["整理成步骤", "提取成表格", "精简表达"].map((instruction) => (
                        <button
                          key={instruction}
                          type="button"
                          onClick={() => {
                            setAiEditInstruction(instruction);
                            void handleAiEdit(instruction);
                          }}
                          disabled={aiEditing || !contentText.trim()}
                        >
                          {instruction}
                        </button>
                      ))}
                    </div>
                    {aiEditError && (
                      <p className="ai-edit-error" role="alert">{aiEditError}</p>
                    )}
                  </section>

                  <div className="editor-reference-column">
                    <label className="field edit-purpose-field">
                      <span className="field-heading">
                        <span>
                          <strong>用途</strong>
                          <small>这段资料下次会用来做什么</small>
                        </span>
                        <span className="field-count">{purpose.length} / 2,000</span>
                      </span>
                      <textarea
                        ref={purposeRef}
                        value={purpose}
                        onChange={(event) => setPurpose(event.target.value)}
                        placeholder="例如：给月报补全客户所属行业"
                        maxLength={2000}
                        required
                      />
                    </label>

                    {editingOriginalText && <details className="original-reference">
                      <summary>
                        <span>
                          <strong>原始捕获</strong>
                          <small>只读，永久保留</small>
                        </span>
                        <span>{editingOriginalText.length.toLocaleString()} 字符</span>
                      </summary>
                      <pre>{editingOriginalText}</pre>
                    </details>}

                    <ManagementAttachmentEditor
                      assets={editorAssets}
                      busy={editorAssetBusy}
                      disabled={saving || aiEditing}
                      onPick={(kind) => void handlePickEditorAsset(kind)}
                      onRemove={(assetId) => {
                        setEditorAssets((current) => current.filter((asset) => asset.id !== assetId));
                      }}
                    />
                  </div>

                  <section className="working-copy-section" aria-labelledby="working-copy-heading">
                    <div className="section-heading editor-section-heading">
                      <div>
                        <h2 id="working-copy-heading">整理内容</h2>
                        <p>保存后用于搜索与复用。</p>
                      </div>
                      <span>{contentText.length.toLocaleString()} 字符</span>
                    </div>
                    {contentDocument && (
                      <Suspense fallback={<div className="content-editor-loading" aria-label="正在载入内容编辑器" />}>
                        <ContentEditor
                          key={editorRevision}
                          value={contentDocument}
                          disabled={saving || aiEditing}
                          onChange={(document, plainText) => {
                            setContentDocument(document);
                            setContentText(plainText);
                          }}
                        />
                      </Suspense>
                    )}
                  </section>

                </div>
              ) : (
                <div className="form-card">
                <label className="field large-field">
                  <span className="field-heading">
                    <span>
                      <strong>原文</strong>
                      <small>内容会按原样保存</small>
                    </span>
                    <span className="field-count">
                      {originalText.length.toLocaleString()} / 100,000
                    </span>
                  </span>
                  <textarea
                    ref={originalRef}
                    value={originalText}
                    onChange={(event) => setOriginalText(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.ctrlKey && event.key === "Enter") {
                        event.currentTarget.form?.requestSubmit();
                      }
                    }}
                    placeholder="划词后会自动带入，也可以在这里粘贴或输入"
                    maxLength={100000}
                    required={editorAssets.length === 0}
                  />
                  {(sourceApp || sourceTitle) && (
                    <span className="capture-source">
                      {sourceApp && (
                        <SourceAppVisual app={sourceApp} nativeIcon={sourceIcons[sourceApp]} />
                      )}
                      来源 · {[sourceDisplayName(sourceApp), sourceTitle].filter(Boolean).join(" · ")}
                    </span>
                  )}
                </label>

                <div className="form-divider" aria-hidden="true" />

                <label className="field purpose-field">
                  <span className="field-heading">
                    <span>
                      <strong>用途</strong>
                      <small>写成下次搜索时会想到的话</small>
                    </span>
                    <span className="field-count">{purpose.length} / 2,000</span>
                  </span>
                  <textarea
                    ref={purposeRef}
                    value={purpose}
                    onChange={(event) => setPurpose(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.ctrlKey && event.key === "Enter") {
                        event.currentTarget.form?.requestSubmit();
                      }
                    }}
                    placeholder="例如：给月报补全客户所属行业"
                    maxLength={2000}
                    required
                  />
                </label>

                <div className="form-divider" aria-hidden="true" />

                <ManagementAttachmentEditor
                  assets={editorAssets}
                  busy={editorAssetBusy}
                  disabled={saving}
                  onPick={(kind) => void handlePickEditorAsset(kind)}
                  onRemove={(assetId) => {
                    setEditorAssets((current) => current.filter((asset) => asset.id !== assetId));
                  }}
                />
                </div>
              )}

              {error && (
                <p className="form-error" role="alert">
                  {error}
                </p>
              )}

              <footer className="form-actions">
                <span className="save-state">
                  <ShieldCheck size={15} aria-hidden="true" />
                  {editingId
                    ? "确认后才会保存工作副本，原始捕获不会被修改"
                    : "先保存到本地，归纳失败也不会丢失"}
                </span>
                <div className="form-action-buttons">
                  {editingId && (
                    <button
                      className="button secondary"
                      type="button"
                      onClick={() => {
                        const draft = readCaptureDraft();
                        setOriginalText(draft.originalText);
                        setPurpose(draft.purpose);
                        setSourceApp(draft.sourceApp);
                        setSourceTitle(draft.sourceTitle);
                        setEditingOriginalText("");
                        setContentText("");
                        setContentDocument(null);
                        setAiEditInstruction("");
                        setAiEditError(null);
                        setEditorAssets([]);
                        setEditorAssetBusy(false);
                        setView("library");
                        setEditingId(null);
                        setError(null);
                      }}
                    >
                      取消
                    </button>
                  )}
                  <button className="button primary" type="submit" disabled={saving}>
                    {saving ? (
                      <LoaderCircle className="spin" size={16} aria-hidden="true" />
                    ) : (
                      <Save size={16} aria-hidden="true" />
                    )}
                    {saving ? "正在保存" : "保存到资料库"}
                  </button>
                </div>
              </footer>
            </form>
          </div>
        ) : view === "plan" ? (
          <div className="workspace-inner management-view plan-view">
            <header className="management-header">
              <div className="page-title-block">
                <span className="eyebrow">
                  <Layers3 size={14} aria-hidden="true" />
                  知识规划
                </span>
                <h1>知识结构</h1>
                <p>{planRecordCount} 条记录已归位到 {planNodeCount} 个分类节点</p>
              </div>
            </header>

            <div className="plan-overview-bar">
              <div className="management-metrics" aria-label="知识规划概览">
                <div>
                  <span>规划节点</span>
                  <strong>{planNodeCount}</strong>
                </div>
                <div>
                  <span>结构化记录</span>
                  <strong>{knowledgeRecords.length || planRecordCount}</strong>
                </div>
                <div>
                  <span>索引状态</span>
                  <strong className="metric-status">
                    <span aria-hidden="true" /> SQLite 本地
                  </strong>
                </div>
              </div>
              <div className="plan-header-actions">
                <button
                  className={`privacy-state${planPrivacyMode === true ? " is-private" : ""}${planPrivacyMode === null ? " is-unknown" : ""}`}
                  type="button"
                  onClick={() => requestView("settings")}
                  title="打开 AI 设置"
                  aria-label={`${
                    planPrivacyMode === null
                      ? "隐私设置待确认"
                      : planPrivacyMode
                        ? "隐私模式"
                        : "发送原文"
                  }，打开 AI 设置`}
                >
                  <ShieldCheck size={15} aria-hidden="true" />
                  {planPrivacyMode === null
                    ? "隐私设置待确认"
                    : planPrivacyMode
                      ? "隐私模式"
                      : "发送原文"}
                </button>
                <button
                  className="button secondary"
                  type="button"
                  onClick={() => void handleRebuildIndex()}
                  disabled={planOperationsBusy}
                >
                  {indexRebuilding ? (
                    <LoaderCircle className="spin" size={15} aria-hidden="true" />
                  ) : (
                    <Database size={15} aria-hidden="true" />
                  )}
                  {indexRebuilding ? "正在重建" : "重建语义索引"}
                </button>
              </div>
            </div>

            {planError && (
              <div className="management-feedback is-error" role="alert">
                <CircleAlert size={16} aria-hidden="true" />
                <span>{planError}</span>
                <button
                  className="text-button"
                  type="button"
                  onClick={() => {
                    void loadKnowledgePlan();
                    void loadPlanPrivacyMode();
                  }}
                >
                  刷新
                </button>
              </div>
            )}

            {planLoading && !knowledgePlan ? (
              <div className="plan-loading-skeleton" aria-label="正在读取知识规划">
                <span />
                <span />
                <span />
              </div>
            ) : hasPlanContent && knowledgePlan ? (
              <section
                className="management-card plan-workbench"
                aria-busy={planOperationsBusy}
              >
                <header className="plan-commandbar">
                  <div className="view-segment" aria-label="规划视图">
                    <button
                      type="button"
                      aria-pressed={planMode === "tree"}
                      onClick={() => setPlanMode("tree")}
                    >
                      <ListTree size={15} aria-hidden="true" />
                      结构
                    </button>
                    <button
                      type="button"
                      aria-pressed={planMode === "graph"}
                      onClick={() => setPlanMode("graph")}
                    >
                      <Network size={15} aria-hidden="true" />
                      图谱
                    </button>
                  </div>

                  <div className="plan-selection-actions">
                    <span className="selection-count" aria-live="polite">
                      已选 {selectedPlanNoteIds.size} / {planSelectionLimit}
                    </span>
                    <button
                      type="button"
                      className="text-button"
                      onClick={selectAllPlanNotes}
                      disabled={planOperationsBusy || planNotes.length === 0}
                    >
                      {eligiblePlanNoteCount <= 40 ? "全选" : "选前 40 条"}
                    </button>
                    <button
                      type="button"
                      className="text-button"
                      onClick={() => setSelectedPlanNoteIds(new Set())}
                      disabled={selectedPlanNoteIds.size === 0 || planOperationsBusy}
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      className="button primary replan-button"
                      onClick={() => void handleReplanKnowledge()}
                      disabled={
                        selectedPlanNoteIds.size === 0 ||
                        planOperationsBusy ||
                        planPrivacyMode === null
                      }
                      aria-busy={planReplanning}
                      title={
                        planPrivacyMode === null
                          ? "隐私设置读取失败，请先打开 AI 设置确认"
                          : undefined
                      }
                    >
                      {planReplanning ? (
                        <LoaderCircle className="spin" size={15} aria-hidden="true" />
                      ) : (
                        <RotateCcw size={15} aria-hidden="true" />
                      )}
                      {replanActionLabel}
                    </button>
                  </div>
                </header>

                {planMode === "tree" ? (
                  <div className="plan-structure-layout">
                    <section className="tree-pane" aria-label="知识结构">
                      <header className="workspace-pane-heading">
                        <div>
                          <h2>分类与记录</h2>
                          <span>2–4 层规划</span>
                        </div>
                        <span className="quiet-badge">{planRecordCount} 条归位</span>
                      </header>
                      {knowledgePlan.roots.length > 0 ? (
                        <KnowledgeTree
                          nodes={knowledgePlan.roots}
                          notesById={planNotesById}
                          recordsById={recordsById}
                          selectedNoteIds={selectedPlanNoteIds}
                          selectionDisabled={planOperationsBusy}
                          onToggleNote={togglePlanNote}
                          onToggleNotes={togglePlanNotes}
                        />
                      ) : (
                        <div className="pane-empty">
                          <Layers3 size={22} aria-hidden="true" />
                          <span>选择资料后重新规划</span>
                        </div>
                      )}
                    </section>

                    <aside className="plan-context-pane" aria-label="待重新规划资料">
                      <header className="workspace-pane-heading">
                        <div>
                          <h2>待重新规划</h2>
                          <span>按左侧勾选范围执行</span>
                        </div>
                      </header>
                      <div className="plan-context-body">
                        {selectedPlanNotes.length > 0 ? (
                          <ul className="plan-selection-preview" aria-label="已选资料">
                            {selectedPlanNotes.slice(0, 6).map((note) => (
                              <li key={note.id}>
                                <span>{note.purpose}</span>
                                <button
                                  type="button"
                                  onClick={() => togglePlanNote(note.id)}
                                  disabled={planOperationsBusy}
                                  aria-label={`移除${note.purpose}`}
                                  title="移出本次规划"
                                >
                                  <X size={13} aria-hidden="true" />
                                </button>
                              </li>
                            ))}
                            {selectedPlanNotes.length > 6 && (
                              <li className="plan-selection-more">
                                另有 {selectedPlanNotes.length - 6} 条已选资料
                              </li>
                            )}
                          </ul>
                        ) : (
                          <div className="plan-selection-empty">
                            <ListTree size={20} aria-hidden="true" />
                            <strong>勾选左侧资料即可开始</strong>
                            <span>全选时重新规划全部资料，单次最多 40 条。</span>
                          </div>
                        )}
                        <div className="plan-preserved-note">
                          <ShieldCheck size={15} aria-hidden="true" />
                          <span>未勾选资料保持不变</span>
                        </div>
                      </div>
                    </aside>
                  </div>
                ) : (
                  <Suspense fallback={<div className="plan-loading-skeleton" aria-label="正在载入知识图谱"><span /><span /><span /></div>}>
                    <KnowledgeGraph
                      plan={knowledgePlan}
                      records={knowledgeRecords}
                      notesById={planNotesById}
                      selectedNoteIds={selectedPlanNoteIds}
                      selectionDisabled={planOperationsBusy}
                      onToggleNote={togglePlanNote}
                      onOpenSource={openGraphSource}
                    />
                  </Suspense>
                )}
              </section>
            ) : (
              <div className="management-card management-empty">
                <Layers3 size={26} aria-hidden="true" />
                <h2>还没有知识规划</h2>
                <p>保存资料并启用 AI 后，系统会在本地逐步形成多层结构。</p>
                <button className="button primary" type="button" onClick={openManagementEntry}>
                  <Plus size={16} aria-hidden="true" />
                  保存第一条资料
                </button>
              </div>
            )}
          </div>
        ) : view === "settings" ? (
          <div className="workspace-inner management-view settings-view">
            <header className="management-header settings-header">
              <div className="page-title-block">
                <span className="eyebrow">
                  <Settings2 size={14} aria-hidden="true" />
                  设置
                </span>
                <h1>设置</h1>
                <p>管理应用行为、外观、捕捉能力和 AI 服务；配置只保存在这台设备。</p>
              </div>
            </header>

            <div className="settings-center-layout">
              <nav className="settings-category-nav" aria-label="设置分类">
                <button type="button" aria-current={settingsCategory === "general" ? "page" : undefined} onClick={() => setSettingsCategory("general")}>
                  <Rocket size={16} aria-hidden="true" /><span>常规</span>
                </button>
                <button type="button" aria-current={settingsCategory === "appearance" ? "page" : undefined} onClick={() => setSettingsCategory("appearance")}>
                  <Palette size={16} aria-hidden="true" /><span>外观</span>
                </button>
                <button type="button" aria-current={settingsCategory === "capture" ? "page" : undefined} onClick={() => setSettingsCategory("capture")}>
                  <MousePointer2 size={16} aria-hidden="true" /><span>捕捉与快捷键</span>
                </button>
                <button type="button" aria-current={settingsCategory === "ai" ? "page" : undefined} onClick={() => setSettingsCategory("ai")}>
                  <Sparkles size={16} aria-hidden="true" /><span>AI 服务</span>
                </button>
                <button type="button" aria-current={settingsCategory === "data" ? "page" : undefined} onClick={() => setSettingsCategory("data")}>
                  <HardDrive size={16} aria-hidden="true" /><span>数据与隐私</span>
                </button>
                <button type="button" aria-current={settingsCategory === "about" ? "page" : undefined} onClick={() => setSettingsCategory("about")}>
                  <Info size={16} aria-hidden="true" /><span>关于</span>
                </button>
              </nav>

              <section className="settings-category-content" aria-live="polite">
                {settingsCategory !== "ai" && settingsCategory !== "data" && generalFeedback && (
                  <div className={`management-feedback ${generalFeedback.kind === "success" ? "is-success" : "is-error"}`} role={generalFeedback.kind === "error" ? "alert" : "status"}>
                    {generalFeedback.kind === "success" ? <CircleCheck size={16} aria-hidden="true" /> : <CircleAlert size={16} aria-hidden="true" />}
                    <span>{generalFeedback.message}</span>
                  </div>
                )}

                {(settingsCategory === "ai" || settingsCategory === "data") && aiFeedback && (
                  <div className={`management-feedback ${aiFeedback.kind === "success" ? "is-success" : "is-error"}`} role={aiFeedback.kind === "error" ? "alert" : "status"}>
                    {aiFeedback.kind === "success" ? <CircleCheck size={16} aria-hidden="true" /> : <CircleAlert size={16} aria-hidden="true" />}
                    <span>{aiFeedback.message}</span>
                  </div>
                )}

                {generalLoading && !generalDraft && settingsCategory !== "ai" ? (
                  <div className="management-loading" aria-label="正在读取设置">
                    <LoaderCircle className="spin" size={20} aria-hidden="true" />
                    正在读取本地设置
                  </div>
                ) : settingsCategory === "general" && generalDraft ? (
                  <div className="settings-form settings-pane">
                    <header className="settings-pane-header">
                      <div><h2>常规</h2><p>控制拾用的启动方式和窗口行为。</p></div>
                    </header>
                    <section className="settings-section">
                      <h3>启动与窗口</h3>
                      <label className="setting-row">
                        <span className="setting-row-icon"><Rocket size={17} aria-hidden="true" /></span>
                        <span className="setting-row-copy"><strong>开机自动启动</strong><small>登录 Windows 后自动启动拾用。</small></span>
                        <span className="switch-field"><input type="checkbox" role="switch" checked={generalDraft.start_on_login} disabled={!generalConfiguration?.startOnLoginSupported} onChange={(event) => setGeneralDraft((current) => current ? { ...current, start_on_login: event.target.checked } : current)} /><span aria-hidden="true" /></span>
                      </label>
                      <label className={`setting-row is-nested${generalDraft.start_on_login ? "" : " is-disabled"}`}>
                        <span className="setting-row-icon"><AppWindow size={17} aria-hidden="true" /></span>
                        <span className="setting-row-copy"><strong>启动后保持后台运行</strong><small>不主动打开管理窗口，需要时再用快捷键唤起。</small></span>
                        <span className="switch-field"><input type="checkbox" role="switch" checked={generalDraft.start_minimized} disabled={!generalDraft.start_on_login} onChange={(event) => setGeneralDraft((current) => current ? { ...current, start_minimized: event.target.checked } : current)} /><span aria-hidden="true" /></span>
                      </label>
                      <div className="setting-row">
                        <span className="setting-row-icon"><Monitor size={17} aria-hidden="true" /></span>
                        <span className="setting-row-copy"><strong>关闭主窗口时</strong><small>后台运行仍可继续捕捉和响应快捷键。</small></span>
                        <SelectMenu
                          ariaLabel="关闭主窗口时"
                          value={generalDraft.close_behavior}
                          options={[
                            { value: "background", label: "保留在后台", description: "继续捕捉并响应快捷键" },
                            { value: "exit", label: "退出拾用", description: "关闭窗口时结束应用" },
                          ]}
                          onChange={(value) => setGeneralDraft((current) => current ? { ...current, close_behavior: value as GeneralSettings["close_behavior"] } : current)}
                        />
                      </div>
                    </section>
                    <section className="settings-section">
                      <h3>语言与版本</h3>
                      <div className="setting-row"><span className="setting-row-icon"><SlidersHorizontal size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>界面语言</strong><small>当前仅提供简体中文。</small></span><span className="setting-value">简体中文</span></div>
                      <div className="setting-row"><span className="setting-row-icon"><CircleCheck size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>当前版本</strong><small>版本检查与升级请前往“关于”。</small></span><span className="setting-value">{generalConfiguration?.version ?? "0.1.4"}</span></div>
                    </section>
                    <footer className="settings-pane-actions"><span>设置将同步应用到主窗口和浮层。</span><button className="button primary" type="button" disabled={generalSaving || !generalSettingsDirty} onClick={() => void handleSaveGeneralSettings()}>{generalSaving ? <LoaderCircle className="spin" size={15} aria-hidden="true" /> : <Save size={15} aria-hidden="true" />}{generalSaving ? "正在保存" : "保存更改"}</button></footer>
                  </div>
                ) : settingsCategory === "appearance" && generalDraft ? (
                  <div className="settings-form settings-pane">
                    <header className="settings-pane-header"><div><h2>外观</h2><p>保持界面清晰，也可以降低透明和动画开销。</p></div></header>
                    <section className="settings-section">
                      <h3>主题</h3>
                      <div className="theme-choice-grid" role="group" aria-label="主题">
                        {(["system", "light", "dark"] as const).map((theme) => (
                          <button className="theme-choice" type="button" key={theme} aria-pressed={generalDraft.theme === theme} onClick={() => setGeneralDraft((current) => current ? { ...current, theme } : current)}>
                            <span className={`theme-swatch theme-swatch-${theme}`} aria-hidden="true"><span /><span /></span>
                            <span>{theme === "system" ? "跟随系统" : theme === "light" ? "浅色" : "深色"}</span>
                            {generalDraft.theme === theme && <Check size={15} aria-hidden="true" />}
                          </button>
                        ))}
                      </div>
                    </section>
                    <section className="settings-section">
                      <h3>浮层效果</h3>
                      <div className="effect-choice-grid" role="group" aria-label="浮层效果">
                        {(["frosted", "reduced", "solid"] as const).map((effect) => (
                          <button className="effect-choice" type="button" key={effect} aria-pressed={generalDraft.overlay_effect === effect} onClick={() => setGeneralDraft((current) => current ? { ...current, overlay_effect: effect } : current)}>
                            <span className={`effect-preview effect-preview-${effect}`} aria-hidden="true"><span /></span>
                            <span><strong>{effect === "frosted" ? "标准磨砂" : effect === "reduced" ? "降低透明度" : "纯色遮罩"}</strong><small>{effect === "frosted" ? "层次最完整" : effect === "reduced" ? "更省图形资源" : "最轻量"}</small></span>
                          </button>
                        ))}
                      </div>
                      <label className="setting-row">
                        <span className="setting-row-icon"><Gauge size={17} aria-hidden="true" /></span>
                        <span className="setting-row-copy"><strong>减少界面动画</strong><small>同时尊重 Windows 的减少动画辅助功能设置。</small></span>
                        <span className="switch-field"><input type="checkbox" role="switch" checked={generalDraft.reduce_motion} onChange={(event) => setGeneralDraft((current) => current ? { ...current, reduce_motion: event.target.checked } : current)} /><span aria-hidden="true" /></span>
                      </label>
                    </section>
                    <footer className="settings-pane-actions"><span>外观变化已即时预览，保存后长期生效。</span><button className="button primary" type="button" disabled={generalSaving || !generalSettingsDirty} onClick={() => void handleSaveGeneralSettings()}>{generalSaving ? <LoaderCircle className="spin" size={15} aria-hidden="true" /> : <Save size={15} aria-hidden="true" />}{generalSaving ? "正在保存" : "保存更改"}</button></footer>
                  </div>
                ) : settingsCategory === "capture" && generalDraft ? (
                  <div className="settings-form settings-pane">
                    <header className="settings-pane-header"><div><h2>捕捉与快捷键</h2><p>配置划词标记，并检查全局快捷键状态。</p></div></header>
                    <section className="settings-section">
                      <h3>划词捕捉</h3>
                      <label className="setting-row"><span className="setting-row-icon"><MousePointer2 size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>选中文字后显示拾用标记</strong><small>关闭后仍可使用记录选区快捷键。</small></span><span className="switch-field"><input type="checkbox" role="switch" checked={generalDraft.selection_popup_enabled} onChange={(event) => setGeneralDraft((current) => current ? { ...current, selection_popup_enabled: event.target.checked } : current)} /><span aria-hidden="true" /></span></label>
                      <div className="capture-health-row"><span className={`status-dot ${selectionCaptureReady ? "ready" : "muted"}`} aria-hidden="true" /><strong>{selectionCaptureReady ? "选区读取已就绪" : capturePluginStatus === "missing" ? "捕捉插件未安装" : capturePluginStatus === "failed" ? "捕捉插件启动失败" : "当前仅支持手动录入"}</strong><span>{selectionCaptureReady ? "捕捉 DLL 已按需加载；UIA、IA2 与本地识别可用" : "快速检索与手动录入仍可正常使用"}</span></div>
                    </section>
                    <section className="settings-section">
                      <h3>全局快捷键</h3>
                      <div className="setting-row"><span className="setting-row-icon"><Search size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>快速检索</strong><small>{shortcutReady ? "已注册，无冲突" : "快捷键注册失败或冲突"}</small></span><kbd>{shortcutLabel.replaceAll("+", "  +  ")}</kbd></div>
                      <div className="setting-row"><span className="setting-row-icon"><Keyboard size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>记录选区</strong><small>{captureShortcutReady ? "已注册，无冲突" : "快捷键注册失败或冲突"}</small></span><kbd>Ctrl  +  Alt  +  Space</kbd></div>
                      <div className="setting-row"><span className="setting-row-icon"><X size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>关闭浮层</strong><small>无论焦点位于何处都可关闭当前浮层。</small></span><kbd>Esc</kbd></div>
                    </section>
                    <footer className="settings-pane-actions"><span>快捷键自定义将在后续版本开放。</span><button className="button primary" type="button" disabled={generalSaving || !generalSettingsDirty} onClick={() => void handleSaveGeneralSettings()}>{generalSaving ? <LoaderCircle className="spin" size={15} aria-hidden="true" /> : <Save size={15} aria-hidden="true" />}{generalSaving ? "正在保存" : "保存更改"}</button></footer>
                  </div>
                ) : settingsCategory === "data" ? (
                  <div className="settings-form settings-pane">
                    <header className="settings-pane-header"><div><h2>数据与隐私</h2><p>原文、结构化内容和索引均默认保存在本机。</p></div></header>
                    <section className="settings-section">
                      <h3>隐私</h3>
                      {aiDraft && <label className="setting-row"><span className="setting-row-icon"><ShieldCheck size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>发送给 AI 前进行脱敏</strong><small>仅替换敏感标识；本地保存的原始捕获不会被修改。</small></span><span className="switch-field"><input type="checkbox" role="switch" checked={aiDraft.privacy_mode} onChange={(event) => setAiDraft((current) => current ? { ...current, privacy_mode: event.target.checked } : current)} /><span aria-hidden="true" /></span></label>}
                    </section>
                    <section className="settings-section">
                      <h3>本地存储</h3>
                      <div className="setting-row path-row"><span className="setting-row-icon"><Database size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>资料数据库</strong><small>{generalConfiguration?.databasePath ?? "正在读取路径"}</small></span><button className="icon-button path-copy-button" type="button" disabled={!generalConfiguration?.databasePath} onClick={() => void copySettingsPath(generalConfiguration?.databasePath, "数据库路径")} aria-label="复制数据库路径" title="复制数据库路径"><Copy size={15} aria-hidden="true" /></button></div>
                      <div className="setting-row path-row"><span className="setting-row-icon"><HardDrive size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>日志目录</strong><small>{generalConfiguration?.logDirectory ?? "正在读取路径"}</small></span><button className="icon-button path-copy-button" type="button" disabled={!generalConfiguration?.logDirectory} onClick={() => void copySettingsPath(generalConfiguration?.logDirectory, "日志目录")} aria-label="复制日志目录" title="复制日志目录"><Copy size={15} aria-hidden="true" /></button></div>
                      <div className="setting-row"><span className="setting-row-icon"><Network size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>语义索引</strong><small>{aiDraft?.embedding ? "sqlite-vec 与 FTS5 已配置" : "当前使用 FTS5 轻量检索"}</small></span><button className="button secondary compact" type="button" disabled={indexRebuilding || !aiDraft?.embedding} onClick={() => void handleRebuildIndex()}>{indexRebuilding ? <LoaderCircle className="spin" size={14} aria-hidden="true" /> : <RotateCcw size={14} aria-hidden="true" />}{indexRebuilding ? "正在重建" : "重建索引"}</button></div>
                    </section>
                    <footer className="settings-pane-actions"><span><KeyRound size={14} aria-hidden="true" /> 密钥与普通配置分开保护</span><button className="button primary" type="button" disabled={aiSaving || !privacyModeDirty} onClick={() => void handleSaveAiSettings()}>{aiSaving ? <LoaderCircle className="spin" size={15} aria-hidden="true" /> : <Save size={15} aria-hidden="true" />}{aiSaving ? "正在保存" : "保存隐私设置"}</button></footer>
                  </div>
                ) : settingsCategory === "about" ? (
                  <div className="settings-form settings-pane about-pane">
                    <header className="settings-pane-header">
                      <div><h2>关于拾用</h2><p>版本、发布说明与帮助入口都从 GitHub 获取。</p></div>
                      <span className="about-version">v{generalConfiguration?.version ?? "0.1.4"}</span>
                    </header>
                    <section className="about-product-block">
                      <div className="about-product-intro">
                        <div><strong>拾用</strong><p>把工作中随手遇到的内容，整理成下一次能直接找到的知识。</p></div>
                      </div>
                      <div className="about-update-row">
                        <span className="setting-row-copy"><strong>{aboutLatestVersion ? `最新稳定版 ${aboutLatestVersion}` : "检查最新版本"}</strong><small>{aboutCheckMessage ?? "从 GitHub Releases 获取公开版本信息，不上传本地资料。"}</small></span>
                        <div className="about-update-actions">
                          <button className="button secondary compact" type="button" onClick={() => void handleCheckForUpdate()} disabled={aboutCheckState === "checking"}>
                            {aboutCheckState === "checking" ? <LoaderCircle className="spin" size={14} aria-hidden="true" /> : <RefreshCw size={14} aria-hidden="true" />}
                            {aboutCheckState === "checking" ? "检查中" : "检查更新"}
                          </button>
                          {aboutCheckState === "available" && <button className="button primary compact" type="button" onClick={() => void handleOpenGitHub(aboutLatestUrl ?? githubReleasesUrl)}><ExternalLink size={14} aria-hidden="true" />打开升级页</button>}
                        </div>
                      </div>
                    </section>
                    <section className="settings-section about-section">
                      <h3>GitHub 资源</h3>
                      <div className="about-link-list">
                        <button className="about-link-row" type="button" disabled={!githubProjectUrl} onClick={() => void handleOpenGitHub(githubProjectUrl ?? "")}>
                          <span className="setting-row-icon"><Github size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>项目主页</strong><small>{githubRepository || "等待 CI 配置 GitHub 仓库"}</small></span><ExternalLink size={15} aria-hidden="true" />
                        </button>
                        <button className="about-link-row" type="button" disabled={!githubReleasesUrl} onClick={() => void handleOpenGitHub(githubReleasesUrl ?? "")}>
                          <span className="setting-row-icon"><Download size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>发布说明与下载</strong><small>查看稳定版、变更记录和 Windows 安装包。</small></span><ExternalLink size={15} aria-hidden="true" />
                        </button>
                        <button className="about-link-row" type="button" disabled={!githubProjectUrl} onClick={() => void handleOpenGitHub(githubProjectUrl ? `${githubProjectUrl}/wiki` : "")}>
                          <span className="setting-row-icon"><BookOpenText size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>帮助中心</strong><small>从 GitHub Wiki 获取使用说明、常见问题和排障步骤。</small></span><ExternalLink size={15} aria-hidden="true" />
                        </button>
                        <button className="about-link-row" type="button" disabled={!githubProjectUrl} onClick={() => void handleOpenGitHub(githubProjectUrl ? `${githubProjectUrl}/issues` : "")}>
                          <span className="setting-row-icon"><CircleAlert size={17} aria-hidden="true" /></span><span className="setting-row-copy"><strong>问题反馈</strong><small>通过 GitHub Issues 提交问题和改进建议。</small></span><ExternalLink size={15} aria-hidden="true" />
                        </button>
                      </div>
                    </section>
                    <footer className="settings-pane-actions"><span><Github size={14} aria-hidden="true" /> GitHub 发布通道支持签名校验与 CI 自动发布。</span><button className="button secondary compact" type="button" disabled={!githubReleasesUrl} onClick={() => void handleOpenGitHub(githubReleasesUrl)}><ExternalLink size={14} aria-hidden="true" />打开发布页</button></footer>
                  </div>
                ) : settingsCategory === "ai" && aiLoading && !aiDraft ? (
              <div className="management-loading" aria-label="正在读取 AI 配置">
                <LoaderCircle className="spin" size={20} aria-hidden="true" />
                正在读取本地配置
              </div>
            ) : settingsCategory === "ai" && aiDraft ? (
              <form className="settings-form settings-pane" onSubmit={handleSaveAiSettings}>
                <header className="settings-pane-header">
                  <div><h2>AI 服务</h2><p>连接文本模型与可选的独立 Embedding 服务。</p></div>
                  {aiConfiguration?.has_api_key && <span className="key-state"><KeyRound size={14} aria-hidden="true" />文本密钥已保存</span>}
                </header>
                <section className="management-card settings-card">
                  <div className="settings-section-heading">
                    <div>
                      <h2 id="ai-service-setting-label">模型服务</h2>
                      <p>生成归纳、标签与分类规划时使用。</p>
                    </div>
                    <label className="switch-field">
                      <input
                        type="checkbox"
                        role="switch"
                        checked={aiDraft.enabled}
                        aria-labelledby="ai-service-setting-label ai-service-setting-state"
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current ? { ...current, enabled: event.target.checked } : current,
                          )
                        }
                      />
                      <span aria-hidden="true" />
                      <strong id="ai-service-setting-state" aria-live="polite">
                        {aiDraft.enabled ? "已启用" : "已停用"}
                      </strong>
                    </label>
                  </div>

                  <div className={`privacy-mode-setting${privacyModeDirty ? " is-dirty" : ""}`}>
                    <span className="privacy-mode-icon" aria-hidden="true">
                      <ShieldCheck size={17} />
                    </span>
                    <div>
                      <strong id="privacy-mode-label">隐私模式</strong>
                      <small id="privacy-mode-description">
                        {aiDraft.privacy_mode
                          ? "发送前在本地替换敏感标识"
                          : "使用原文获得完整拆分上下文"}
                      </small>
                    </div>
                    <label className="switch-field">
                      <input
                        type="checkbox"
                        role="switch"
                        checked={aiDraft.privacy_mode}
                        aria-labelledby="privacy-mode-label privacy-mode-state"
                        aria-describedby="privacy-mode-description"
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? { ...current, privacy_mode: event.target.checked }
                              : current,
                          )
                        }
                      />
                      <span aria-hidden="true" />
                      <strong id="privacy-mode-state" aria-live="polite">
                        {privacyModeDirty
                          ? `待保存 · ${aiDraft.privacy_mode ? "将开启" : "将关闭"}`
                          : aiDraft.privacy_mode
                            ? "已开启"
                            : "已关闭"}
                      </strong>
                    </label>
                  </div>

                  <p className="ai-privacy-note" aria-live="polite">
                    <ShieldCheck size={15} aria-hidden="true" />
                    {privacyModeDirty
                      ? "隐私模式更改尚未保存；保存前仍按已保存配置处理原文。"
                      : aiDraft.privacy_mode
                        ? "原文和相关片段会先在本地脱敏，再发送到模型服务；本地原文不变。"
                        : "原文和有限条相关片段会发送到模型服务；本地原文不变。"}
                  </p>

                  <div className="settings-grid">
                    <label className="setting-field field-span-2">
                      <span>OpenAI-compatible 地址</span>
                      <input
                        type="url"
                        value={aiDraft.provider.base_url}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  provider: {
                                    ...current.provider,
                                    base_url: event.target.value,
                                  },
                                }
                              : current,
                          )
                        }
                        placeholder="https://api.openai.com/v1"
                        required
                      />
                      <small>也可填写兼容该协议的企业网关或本地服务。</small>
                    </label>

                    <label className="setting-field">
                      <span>生成模型</span>
                      <input
                        type="text"
                        value={aiDraft.provider.chat_model}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  provider: {
                                    ...current.provider,
                                    chat_model: event.target.value,
                                  },
                                }
                              : current,
                          )
                        }
                        placeholder="gpt-4.1-mini"
                        required
                      />
                    </label>

                    <label className="setting-field">
                      <span>API Key</span>
                      <input
                        type="password"
                        value={apiKey}
                        onChange={(event) => setApiKey(event.target.value)}
                        placeholder={
                          aiConfiguration?.has_api_key
                            ? "留空以继续使用已保存密钥"
                            : "输入文本模型服务密钥"
                        }
                        autoComplete="new-password"
                      />
                      <small>留空不会覆盖已有密钥；前端不会回显密钥内容。</small>
                    </label>

                    <label className="setting-field field-span-2">
                      <span>应用专用 HTTP 代理（可选）</span>
                      <input
                        type="url"
                        value={aiDraft.request.proxy_url ?? ""}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  request: {
                                    ...current.request,
                                    proxy_url: event.target.value || null,
                                  },
                                }
                              : current,
                          )
                        }
                        placeholder="http://127.0.0.1:7890"
                        inputMode="url"
                      />
                      <small>留空跟随 Windows 系统代理；系统代理关闭时，可在这里填写本地 HTTP 代理。</small>
                    </label>
                  </div>
                </section>

                <section className="management-card settings-card">
                  <div className="settings-section-heading">
                    <div>
                      <h2>语义召回</h2>
                      <p>Embedding 是可选的，也可以连接与文本模型不同的服务。</p>
                    </div>
                    <label className="switch-field">
                      <input
                        type="checkbox"
                        checked={Boolean(aiDraft.embedding)}
                        onChange={(event) => {
                          const enabled = event.target.checked;
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  embedding: enabled
                                    ? {
                                        kind: "openai_compatible",
                                        base_url: current.provider.base_url,
                                        model: "",
                                        dimensions: 1024,
                                      }
                                    : null,
                                }
                              : current,
                          );
                          if (!enabled) setEmbeddingApiKey("");
                        }}
                      />
                      <span aria-hidden="true" />
                      <strong>{aiDraft.embedding ? "已启用" : "未启用"}</strong>
                    </label>
                  </div>

                  {aiDraft.embedding ? (
                    <>
                      <p className="ai-privacy-note">
                        <ShieldCheck size={15} aria-hidden="true" />
                        {aiDraft.privacy_mode
                          ? "用于检索的文本会先在本地脱敏，再发送到 Embedding 服务。"
                          : "用于检索的有限文本会发送到 Embedding 服务；远程地址必须使用 HTTPS。"}
                      </p>
                      <div className="settings-grid">
                        <label className="setting-field field-span-2">
                        <span>Embedding 服务地址</span>
                        <input
                          type="url"
                          value={aiDraft.embedding.base_url}
                          onChange={(event) =>
                            setAiDraft((current) =>
                              current?.embedding
                                ? {
                                    ...current,
                                    embedding: {
                                      ...current.embedding,
                                      base_url: event.target.value,
                                    },
                                  }
                                : current,
                            )
                          }
                          placeholder="http://127.0.0.1:11434/v1"
                          required
                        />
                        <small>可使用独立云服务，也可连接本机 OpenAI-compatible 服务。</small>
                      </label>

                      <label className="setting-field">
                        <span>Embedding 模型</span>
                        <input
                          type="text"
                          value={aiDraft.embedding.model}
                          onChange={(event) =>
                            setAiDraft((current) =>
                              current?.embedding
                                ? {
                                    ...current,
                                    embedding: {
                                      ...current.embedding,
                                      model: event.target.value,
                                    },
                                  }
                                : current,
                            )
                          }
                          placeholder="例如 bge-m3"
                          required
                        />
                      </label>

                      <label className="setting-field">
                        <span>向量维度</span>
                        <input
                          type="number"
                          min={1}
                          max={65536}
                          value={aiDraft.embedding.dimensions}
                          onChange={(event) =>
                            setAiDraft((current) =>
                              current?.embedding
                                ? {
                                    ...current,
                                    embedding: {
                                      ...current.embedding,
                                      dimensions: Number(event.target.value),
                                    },
                                  }
                                : current,
                            )
                          }
                          required
                        />
                      </label>

                      <label className="setting-field field-span-2">
                        <span>Embedding API Key（可选）</span>
                        <input
                          type="password"
                          value={embeddingApiKey}
                          onChange={(event) => setEmbeddingApiKey(event.target.value)}
                          placeholder={
                            aiConfiguration?.has_embedding_api_key
                              ? "留空以继续使用已保存的独立密钥"
                              : "同地址时复用文本密钥；本地免密服务可不填"
                          }
                          autoComplete="new-password"
                        />
                        <small>仅独立 Embedding 服务需要不同凭据时填写。</small>
                        </label>
                      </div>
                    </>
                  ) : (
                    <div className="embedding-fallback" role="status">
                      <Database size={18} aria-hidden="true" />
                      <div>
                        <strong>当前使用轻量降级模式</strong>
                        <p>
                          文本模型仍会完成归纳、标签和多层规划；相关资料通过 FTS5 与既有标题召回。
                        </p>
                      </div>
                    </div>
                  )}
                </section>

                <details className="settings-advanced">
                  <summary>
                    <div>
                      <strong>高级参数</strong>
                      <p>控制归纳稳定性，以及提供给 AI 的本地相关片段。</p>
                    </div>
                    <SlidersHorizontal size={16} aria-hidden="true" />
                  </summary>

                  <div className="settings-grid settings-grid-4 settings-advanced-content">
                    <label className="setting-field">
                      <span>Temperature</span>
                      <input
                        type="number"
                        min={0}
                        max={2}
                        step={0.1}
                        value={aiDraft.request.temperature}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  request: {
                                    ...current.request,
                                    temperature: Number(event.target.value),
                                  },
                                }
                              : current,
                          )
                        }
                        required
                      />
                      <small>越低越稳定，建议 0.1–0.3。</small>
                    </label>

                    <label className="setting-field">
                      <span>上下文条数</span>
                      <input
                        type="number"
                        min={1}
                        max={16}
                        value={aiDraft.retrieval.max_fragments}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  retrieval: {
                                    ...current.retrieval,
                                    max_fragments: Number(event.target.value),
                                  },
                                }
                              : current,
                          )
                        }
                        required
                      />
                      <small>相关资料片段的最大召回量。</small>
                    </label>

                    <label className="setting-field">
                      <span>近似标题阈值</span>
                      <input
                        type="number"
                        min={0}
                        max={1}
                        step={0.01}
                        disabled={!aiDraft.embedding}
                        value={Number((1 - aiDraft.retrieval.max_cosine_distance).toFixed(2))}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  retrieval: {
                                    ...current.retrieval,
                                    max_cosine_distance: Number(
                                      (1 - Number(event.target.value)).toFixed(2),
                                    ),
                                  },
                                }
                              : current,
                          )
                        }
                        required
                      />
                      <small>
                        {aiDraft.embedding
                          ? "相似度达到该值时优先复用标题。"
                          : "启用 Embedding 后生效。"}
                      </small>
                    </label>

                    <label className="setting-field">
                      <span>请求超时（秒）</span>
                      <input
                        type="number"
                        min={1}
                        max={600}
                        value={aiDraft.request.timeout_seconds}
                        onChange={(event) =>
                          setAiDraft((current) =>
                            current
                              ? {
                                  ...current,
                                  request: {
                                    ...current.request,
                                    timeout_seconds: Number(event.target.value),
                                  },
                                }
                              : current,
                          )
                        }
                        required
                      />
                    </label>
                  </div>
                </details>

                <details className="settings-json-preview">
                  <summary>
                    <Braces size={15} aria-hidden="true" />
                    查看将要保存的 JSON 结构
                  </summary>
                  <pre tabIndex={0}>{JSON.stringify(aiDraft, null, 2)}</pre>
                </details>

                <footer className="settings-actions">
                  <span>
                    <KeyRound size={14} aria-hidden="true" />
                    密钥与普通配置分开保存
                  </span>
                  <div>
                    <button
                      className="button secondary"
                      type="button"
                      onClick={() => void handleTestAiConnection()}
                      disabled={aiTesting || aiSaving}
                    >
                      {aiTesting && (
                        <LoaderCircle className="spin" size={15} aria-hidden="true" />
                      )}
                      {aiTesting ? "正在测试" : "测试连接"}
                    </button>
                    <button
                      className="button primary"
                      type="submit"
                      disabled={aiSaving || aiTesting}
                    >
                      {aiSaving ? (
                        <LoaderCircle className="spin" size={15} aria-hidden="true" />
                      ) : (
                        <Save size={15} aria-hidden="true" />
                      )}
                      {aiSaving ? "正在保存" : "保存配置"}
                    </button>
                  </div>
                </footer>
              </form>
            ) : (
              <div className="management-card management-empty">
                <CircleAlert size={26} aria-hidden="true" />
                <h2>无法读取设置</h2>
                <button
                  className="button secondary"
                  type="button"
                  onClick={() => void loadGeneralConfiguration()}
                >
                  <RotateCcw size={15} aria-hidden="true" />
                  重试
                </button>
              </div>
                )}
              </section>
            </div>
          </div>
        ) : detailLoading ? (
          <div className="workspace-inner detail-loading" aria-label="正在读取记录">
            <span />
            <span />
            <span />
          </div>
        ) : detailError ? (
          <div className="workspace-inner empty-workspace">
            <BookOpenText size={28} aria-hidden="true" />
            <p role="alert">{detailError}</p>
            <button
              className="button secondary"
              onClick={() => setDetailRetryToken((value) => value + 1)}
            >
              <RotateCcw size={15} aria-hidden="true" />
              重试
            </button>
          </div>
        ) : selectedNote ? (
          <article className="workspace-inner detail-view">
            <header className="detail-header">
              <div className="detail-title-block">
                <div className="detail-title-heading">
                  <h1>{selectedNote.purpose}</h1>
                  <div className={`ai-state status-${selectedNote.ai_status}`}>
                    <Sparkles size={14} aria-hidden="true" />
                    {aiStatusLabel(selectedNote)}
                  </div>
                  <div className="detail-actions">
                    <button
                      className="icon-button detail-quick-action"
                      type="button"
                      onClick={() => openEditor(selectedNote)}
                      aria-label="编辑内容"
                      title="编辑内容"
                    >
                      <PencilLine size={17} aria-hidden="true" />
                    </button>
                    <button
                      className="icon-button detail-quick-action"
                      type="button"
                      onClick={() => openEditor(selectedNote, "ai")}
                      aria-label="AI 编辑"
                      title="AI 编辑"
                    >
                      <Sparkles size={17} aria-hidden="true" />
                    </button>
                    {noteContentText(selectedNote) && (
                      <button
                        className="icon-button"
                        type="button"
                        onClick={() => void copyOrganized(selectedNote)}
                        aria-label="复制整理内容"
                        title="复制整理内容"
                      >
                        <Copy size={17} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                </div>
                <div className="detail-meta">
                  <span className="detail-source-app">
                    {selectedNote.source.app && (
                      <SourceAppVisual
                        app={selectedNote.source.app}
                        nativeIcon={sourceIcons[selectedNote.source.app]}
                      />
                    )}
                    {sourceDisplayName(selectedNote.source.app)}
                  </span>
                  <time dateTime={selectedNote.created_at}>
                    {dateFormatter.format(new Date(selectedNote.created_at))}
                  </time>
                </div>
              </div>
            </header>

            {selectedAiFailure && (
              <section
                className="ai-failure-card"
                role="status"
                aria-labelledby="ai-failure-title"
                aria-describedby="ai-failure-message"
              >
                <span className="ai-failure-icon" aria-hidden="true">
                  <CircleAlert size={18} />
                </span>
                <div className="ai-failure-content">
                  <div className="ai-failure-heading">
                    <h2 id="ai-failure-title">未能完成 AI 归纳</h2>
                    <span>{selectedAiFailure.stageLabel}</span>
                  </div>
                  <p id="ai-failure-message">{selectedAiFailure.message}</p>
                </div>
                <div className="ai-failure-actions">
                  <button
                    className="ai-retry-action"
                    type="button"
                    onClick={() => void handleRetryAiEnrichment(selectedNote)}
                    disabled={retryingAiNoteId === selectedNote.id}
                    aria-busy={retryingAiNoteId === selectedNote.id}
                  >
                    {retryingAiNoteId === selectedNote.id ? (
                      <LoaderCircle className="spin" size={14} aria-hidden="true" />
                    ) : (
                      <RotateCcw size={14} aria-hidden="true" />
                    )}
                    {retryingAiNoteId === selectedNote.id ? "正在提交" : "重新归纳"}
                  </button>
                  {selectedAiFailure.settingsHelpful && (
                    <button
                      className="ai-failure-action"
                      type="button"
                      onClick={() => requestView("settings")}
                      disabled={retryingAiNoteId === selectedNote.id}
                    >
                      打开 AI 设置
                    </button>
                  )}
                </div>
              </section>
            )}

            <div className={`detail-content-grid${selectedNote.ai_summary || selectedNote.ai_tags.length > 0 || (selectedNote.placement?.path?.length ?? 0) > 0 ? "" : " is-single-column"}`}>
              <div className="detail-primary-column">
                {selectedAssets.length > 0 && (
                  <section className="content-section detail-assets-section">
                    <div className="section-heading">
                      <h2>附件</h2>
                      <span>{selectedAssets.length} 个</span>
                    </div>
                    <ul className="detail-asset-list">
                      {selectedAssets.map((asset) => (
                        <li key={asset.id}>
                          <button
                            type="button"
                            onClick={() => void openAsset(asset.id).catch((reason: unknown) => {
                              setError(reason instanceof Error ? reason.message : "无法打开附件。");
                            })}
                          >
                            <span className={`detail-asset-icon is-${asset.kind}`}>
                              {asset.kind === "image" ? <ImageIcon size={17} aria-hidden="true" /> : asset.kind === "document" ? <FileText size={17} aria-hidden="true" /> : <FileIcon size={17} aria-hidden="true" />}
                            </span>
                            <span className="detail-asset-copy">
                              <strong>{asset.original_name}</strong>
                              <span>{asset.kind === "image" ? "图片" : asset.kind === "document" ? "文档" : "文件"} · {(asset.byte_length / 1024).toLocaleString(undefined, { maximumFractionDigits: 1 })} KB</span>
                            </span>
                            <ExternalLink size={15} aria-hidden="true" />
                          </button>
                        </li>
                      ))}
                    </ul>
                  </section>
                )}

                {noteContentText(selectedNote) && (
                  <section className="content-section">
                    <div className="section-heading">
                      <h2>整理内容</h2>
                      <span>{noteContentText(selectedNote).length.toLocaleString()} 字符</span>
                    </div>
                    <div className="management-structured-content">
                      <StructuredContent
                        document={selectedNote.content_document}
                        fallbackText={noteContentText(selectedNote)}
                      />
                    </div>
                  </section>
                )}

                {selectedNote.original_text && <details className="detail-original-reference">
                  <summary>
                    <span>
                      <strong>原始捕获</strong>
                      <small>未经 AI 或人工改写</small>
                    </span>
                    <span>{selectedNote.original_text.length.toLocaleString()} 字符</span>
                  </summary>
                  <div className="detail-original-toolbar">
                    <button
                      className="button text-button"
                      type="button"
                      onClick={() => void copyOriginal(selectedNote)}
                    >
                      <Copy size={14} aria-hidden="true" />
                      复制原始捕获
                    </button>
                  </div>
                  <pre className="original-content">{selectedNote.original_text}</pre>
                </details>}
              </div>

              {(selectedNote.ai_summary || selectedNote.ai_tags.length > 0 || (selectedNote.placement?.path?.length ?? 0) > 0) && (
                <aside className="detail-secondary-column">
                  {selectedNote.ai_summary && (
                    <section className="summary-section">
                      <h2>AI 归纳</h2>
                      <p>{selectedNote.ai_summary}</p>
                    </section>
                  )}

                  {selectedNote.ai_tags.length > 0 && (
                    <section className="detail-tags-section" aria-labelledby="detail-tags-title">
                      <h2 id="detail-tags-title">标签</h2>
                      <ul className="tag-list">
                        {selectedNote.ai_tags.map((tag) => (
                          <li key={tag}>{tag}</li>
                        ))}
                      </ul>
                    </section>
                  )}

                  {selectedNote.placement?.path && selectedNote.placement.path.length > 0 && (
                    <section className="detail-path-section" aria-labelledby="detail-path-title">
                      <h2 id="detail-path-title">知识结构</h2>
                      <ol className="detail-knowledge-path">
                        {selectedNote.placement.path.map((title, index) => (
                          <li key={`${title}-${index}`}>
                            <span>{title}</span>
                          </li>
                        ))}
                      </ol>
                    </section>
                  )}
                </aside>
              )}
            </div>
          </article>
        ) : (
          <div className="workspace-inner empty-workspace">
            <BookOpenText size={28} aria-hidden="true" />
            <h1>没有可显示的记录</h1>
            <button className="button primary" onClick={openManagementEntry}>
              <Plus size={16} aria-hidden="true" />
              新建记录
            </button>
          </div>
        )}
      </section>

      {notice && (
        <div className="toast" role="status">
          <Check size={16} aria-hidden="true" />
          {notice}
        </div>
      )}
      </main>
    </div>
  );
}
