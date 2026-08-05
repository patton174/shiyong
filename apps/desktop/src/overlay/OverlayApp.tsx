import {
  type FormEvent,
  type KeyboardEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  aiEditContent,
  checkpointNoteWithAssets,
  createAssetNote,
  createNote,
  createNoteCheckpoint,
  createNoteWithAssets,
  dismissOverlay,
  getAiConfiguration,
  getSourceAppIcons,
  getKnowledgePlan,
  getKnowledgeRecords,
  getNote,
  importAssets,
  importClipboardImage,
  listNoteAssets,
  listNotes,
  noteContentText,
  onCapturedSelection,
  onCaptureUnavailable,
  onNoteAiUpdated,
  onOverlayOpen,
  openAsset,
  pickAssetPaths,
  previewPrivacyRedaction,
  saveAiConfiguration,
  searchNotes,
  type AiConfiguration,
  type Asset,
  type AssetPickerKind,
  type CapturedSelection,
  type ContentDocument,
  type Note,
  type NoteSummary,
  updateNoteWithAssets,
} from "../lib/api";
import {
  plainTextContentDocument,
  validateAiEditPreview,
} from "../editor/contentDocument";
import { animateProductList, animateProductState } from "../lib/motion";
import { CaptureOverlay } from "./CaptureOverlay";
import { DetailOverlay } from "./DetailOverlay";
import { SearchOverlay } from "./SearchOverlay";
import {
  buildDetailKnowledge,
  type DetailKnowledge,
  type OverlayEntry,
  type OverlayView,
} from "./overlayTypes";
import { sourceValueForStorage } from "./sourceMeta";
import "./overlay.css";

const PREVIEW_SELECTION: CapturedSelection = {
  text: "各部门于每月 5 日 18:00 前，汇总上月销售数据，包含含税销售额、退货金额、折扣金额、实际回款金额四项，数据口径以 ERP 系统为准。",
  sourceApp: "企业微信",
  sourceIcon: null,
  sourceTitle: "2024 年度市场策略复盘",
};

const PREVIEW_ASSET: Asset = {
  id: "preview-quarterly-report",
  sha256: "preview-quarterly-report",
  original_name: "2026-Q2-经营分析附件.xlsx",
  mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  kind: "document",
  byte_length: 248_320,
  object_path: "",
  created_at: "2026-07-31T02:00:00.000Z",
};

const EMPTY_KNOWLEDGE: DetailKnowledge = { records: [], pathTitles: [] };

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.addEventListener("load", () => {
      if (typeof reader.result === "string") resolve(reader.result);
      else reject(new Error("无法读取剪贴板图片。"));
    });
    reader.addEventListener("error", () => reject(new Error("无法读取剪贴板图片。")));
    reader.readAsDataURL(file);
  });
}

function captureFailureMessage(reason: string | null): string {
  switch (reason) {
    case "protected_text":
      return "为避免记录密码或受保护信息，此内容不会被自动捕获。";
    case "selection_too_large":
      return "选中的内容超过 100,000 字符，请缩小选择范围。";
    case "selection_not_ready":
      return "选区尚未就绪，已切换到手动输入；也可以重新选择后再试。";
    case "unsupported_control":
      return "当前应用没有提供可读取的选区，已切换到手动输入。";
    default:
      return "暂时无法读取当前选区，已切换到手动输入。";
  }
}

function isEditableTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    (target instanceof HTMLElement && target.isContentEditable)
  );
}

export function OverlayApp({
  initialView,
  initialQuery = "",
  initialNoteId,
  runtime,
}: OverlayEntry) {
  const initialSearchQuery = initialQuery;
  const [view, setView] = useState<OverlayView>(initialView);
  const [selection, setSelection] = useState<CapturedSelection | null>(
    !runtime && initialView === "capture" ? PREVIEW_SELECTION : null,
  );
  const [manualCapture, setManualCapture] = useState(false);
  const [manualOriginal, setManualOriginal] = useState("");
  const [workingText, setWorkingText] = useState(
    !runtime && initialView === "capture" ? PREVIEW_SELECTION.text : "",
  );
  const [workingDocument, setWorkingDocument] = useState<ContentDocument | null>(null);
  const [showStructuredPreview, setShowStructuredPreview] = useState(false);
  const [editingWorkingCopy, setEditingWorkingCopy] = useState(false);
  const [checkpointNoteId, setCheckpointNoteId] = useState<string | null>(null);
  const [assets, setAssets] = useState<Asset[]>(
    !runtime && initialView === "capture" ? [PREVIEW_ASSET] : [],
  );
  const [assetBusy, setAssetBusy] = useState(false);
  const [assetDragActive, setAssetDragActive] = useState(false);
  const [aiFormatting, setAiFormatting] = useState(false);
  const [purpose, setPurpose] = useState(
    !runtime && initialView === "capture"
      ? "用于生成管理层季度业绩摘要，并对比分析营收、毛利率和费用率的变化趋势。"
      : "",
  );
  const [captureError, setCaptureError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [privacyMode, setPrivacyMode] = useState(false);
  const [privacyBusy, setPrivacyBusy] = useState(initialView === "capture");
  const [privacyText, setPrivacyText] = useState<string | null>(null);
  const [privacyPreviewBusy, setPrivacyPreviewBusy] = useState(false);
  const [aiConfiguration, setAiConfiguration] = useState<AiConfiguration | null>(null);
  const [captureSession, setCaptureSession] = useState(0);
  const [query, setQuery] = useState(initialSearchQuery);
  const [notes, setNotes] = useState<NoteSummary[]>([]);
  const [sourceIcons, setSourceIcons] = useState<Record<string, string>>({});
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(
    initialNoteId ?? (initialView === "detail" && !runtime ? "preview-excel" : null),
  );
  const [selectedNote, setSelectedNote] = useState<Note | null>(null);
  const [detailKnowledge, setDetailKnowledge] = useState<DetailKnowledge>(EMPTY_KNOWLEDGE);
  const [detailAssets, setDetailAssets] = useState<Asset[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailRetryToken, setDetailRetryToken] = useState(0);
  const [copied, setCopied] = useState<"content" | "original" | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const purposeRef = useRef<HTMLTextAreaElement>(null);
  const searchRequestRef = useRef(0);
  const detailRequestRef = useRef(0);
  const noteCacheRef = useRef(new Map<string, Note>());
  const noteRequestCacheRef = useRef(new Map<string, Promise<Note | null>>());
  const knowledgeCacheRef = useRef<{
    plan: Awaited<ReturnType<typeof getKnowledgePlan>>;
    records: Awaited<ReturnType<typeof getKnowledgeRecords>>;
  } | null>(null);
  const requestedSourceIconsRef = useRef(new Set<string>());
  const currentSelectionRef = useRef(selectedId);
  const dismissTimerRef = useRef<number | null>(null);
  const originalText = manualCapture ? manualOriginal : (selection?.text ?? "");

  currentSelectionRef.current = selectedId;

  const dismiss = useCallback(() => {
    if (dismissTimerRef.current !== null) {
      window.clearTimeout(dismissTimerRef.current);
      dismissTimerRef.current = null;
    }
    void dismissOverlay();
  }, []);

  const focusSearch = useCallback(() => {
    window.setTimeout(() => searchRef.current?.focus(), 0);
  }, []);

  const appendAssets = useCallback((incoming: Asset[]) => {
    setAssets((current) => {
      const next = [...current];
      const assetIds = new Set(current.map((asset) => asset.id));
      for (const asset of incoming) {
        if (assetIds.has(asset.id)) continue;
        next.push(asset);
        assetIds.add(asset.id);
        if (next.length === 20) break;
      }
      return next;
    });
  }, []);

  const importAssetPaths = useCallback(async (paths: string[]) => {
    if (!paths.length) return;
    setAssetBusy(true);
    setCaptureError(null);
    try {
      const imported = await importAssets(paths.slice(0, 20));
      appendAssets(imported);
      setAnnouncement(`已导入 ${imported.length} 个附件`);
    } catch (reason) {
      setCaptureError(reason instanceof Error ? reason.message : "附件导入失败，请重试。");
    } finally {
      setAssetBusy(false);
      setAssetDragActive(false);
    }
  }, [appendAssets]);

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

  const openSearch = useCallback(
    (reset = false) => {
      if (reset) setQuery("");
      setView(reset || !query.trim() ? "search-initial" : "search-results");
      focusSearch();
    },
    [focusSearch, query],
  );

  const acceptSelection = useCallback((nextSelection: CapturedSelection) => {
    setSelection(nextSelection);
    setManualCapture(false);
    setManualOriginal("");
    setWorkingText(nextSelection.text);
    setWorkingDocument(null);
    setShowStructuredPreview(false);
    setEditingWorkingCopy(false);
    setCheckpointNoteId(null);
    setAssets([]);
    setAssetBusy(false);
    setAssetDragActive(false);
    setAiFormatting(false);
    setPrivacyText(null);
    setPurpose("");
    setCaptureError(null);
    setSaved(false);
    setSaving(false);
    setView("capture");
    window.setTimeout(() => purposeRef.current?.focus(), 0);
  }, []);

  useEffect(() => {
    document.documentElement.classList.add("overlay-document");
    document.body.classList.add("overlay-body");
    document.title = "拾用 · 快速浮层";
    return () => {
      document.documentElement.classList.remove("overlay-document");
      document.body.classList.remove("overlay-body");
    };
  }, []);

  useEffect(() => {
    if (view !== "capture") return;
    let disposed = false;
    setPrivacyBusy(true);
    setAiConfiguration(null);
    void getAiConfiguration()
      .then((configuration) => {
        if (disposed) return;
        setAiConfiguration(configuration);
        setPrivacyMode(configuration.settings.privacy_mode);
      })
      .catch(() => {
        if (disposed) return;
        setCaptureError((current) =>
          current ??
          "无法读取隐私模式设置。保存仍会先落到本地，AI 将沿用管理页中的现有设置。",
        );
      })
      .finally(() => {
        if (!disposed) setPrivacyBusy(false);
      });
    return () => {
      disposed = true;
    };
  }, [captureSession, view]);

  useEffect(() => {
    let disposed = false;
    let unlistenOverlay: Awaited<ReturnType<typeof onOverlayOpen>>;
    let unlistenSelection: Awaited<ReturnType<typeof onCapturedSelection>>;
    let unlistenUnavailable: Awaited<ReturnType<typeof onCaptureUnavailable>>;

    void onOverlayOpen((mode) => {
      if (mode === "capture") {
        setSelection(null);
        setManualCapture(true);
        setManualOriginal("");
        setWorkingText("");
        setWorkingDocument(null);
        setShowStructuredPreview(false);
        setEditingWorkingCopy(false);
        setCheckpointNoteId(null);
        setAssets([]);
        setAssetBusy(false);
        setAssetDragActive(false);
        setAiFormatting(false);
        setPrivacyText(null);
        setPurpose("");
        setCaptureSession((value) => value + 1);
        setView("capture");
        setSaved(false);
        setCaptureError(null);
      } else {
        openSearch(true);
      }
    }).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlistenOverlay = cleanup;
    });
    void onCapturedSelection(acceptSelection).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlistenSelection = cleanup;
    });
    void onCaptureUnavailable((reason) => {
      setSelection(null);
      setManualCapture(true);
      setManualOriginal("");
      setWorkingText("");
      setWorkingDocument(null);
      setShowStructuredPreview(false);
      setEditingWorkingCopy(false);
      setCheckpointNoteId(null);
      setAssets([]);
      setAssetBusy(false);
      setAssetDragActive(false);
      setAiFormatting(false);
      setPrivacyText(null);
      setPurpose("");
      setSaved(false);
      setView("capture");
      setCaptureError(captureFailureMessage(reason));
    }).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlistenUnavailable = cleanup;
    });

    return () => {
      disposed = true;
      unlistenOverlay?.();
      unlistenSelection?.();
      unlistenUnavailable?.();
    };
  }, [acceptSelection, openSearch]);

  useEffect(() => {
    if (!runtime || view !== "capture") return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void getCurrentWebview().onDragDropEvent((event) => {
      if (disposed) return;
      if (event.payload.type === "over") {
        setAssetDragActive(true);
      } else if (event.payload.type === "drop") {
        setAssetDragActive(false);
        void importAssetPaths(event.payload.paths);
      } else {
        setAssetDragActive(false);
      }
    }).then((cleanup) => {
      if (disposed) cleanup();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
      setAssetDragActive(false);
    };
  }, [importAssetPaths, runtime, view]);

  useEffect(() => {
    if (view !== "capture") return;
    const handlePaste = (event: ClipboardEvent) => {
      const images = Array.from(event.clipboardData?.files ?? []).filter((file) =>
        file.type.startsWith("image/"),
      );
      if (!images.length) return;
      event.preventDefault();
      setAssetBusy(true);
      setCaptureError(null);
      void Promise.all(images.slice(0, 5).map(async (file) => {
        const dataUrl = await readFileAsDataUrl(file);
        return importClipboardImage(dataUrl);
      }))
        .then((imported) => {
          appendAssets(imported);
          setAnnouncement(`已从剪贴板导入 ${imported.length} 张图片`);
        })
        .catch((reason: unknown) => {
          setCaptureError(reason instanceof Error ? reason.message : "剪贴板图片导入失败。");
        })
        .finally(() => setAssetBusy(false));
    };
    window.addEventListener("paste", handlePaste);
    return () => window.removeEventListener("paste", handlePaste);
  }, [appendAssets, view]);

  useEffect(() => {
    if (view !== "search-initial" && view !== "search-results") return;
    const requestId = ++searchRequestRef.current;
    setSearchLoading(true);
    setSearchError(null);
    const timer = window.setTimeout(() => {
      const task = query.trim() ? searchNotes(query, 30) : listNotes(5);
      void task
        .then((nextNotes) => {
          if (requestId !== searchRequestRef.current) return;
          setNotes(nextNotes);
          setSelectedId((current) =>
            nextNotes.some((note) => note.id === current)
              ? current
              : (nextNotes[0]?.id ?? null),
          );
        })
        .catch((reason: unknown) => {
          if (requestId !== searchRequestRef.current) return;
          setSearchError(reason instanceof Error ? reason.message : "搜索暂时不可用，请稍后重试。");
          setNotes([]);
          setSelectedId(null);
        })
        .finally(() => {
          if (requestId === searchRequestRef.current) setSearchLoading(false);
        });
    }, query.trim().length > 0 && query.trim().length < 3 ? 220 : query.trim() ? 110 : 0);
    return () => window.clearTimeout(timer);
  }, [query, view]);

  useEffect(() => {
    const sourceApps = Array.from(
      new Set(
        [
          ...notes.map((note) => note.source_app),
          selectedNote?.source.app ?? null,
        ].filter((value): value is string => Boolean(value)),
      ),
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
  }, [notes, selectedNote?.source.app]);

  useEffect(() => {
    if (!selectedId) {
      detailRequestRef.current += 1;
      setSelectedNote(null);
      setDetailKnowledge(EMPTY_KNOWLEDGE);
      setDetailAssets([]);
      setDetailLoading(false);
      setDetailError(null);
      return;
    }

    if (view === "search-initial") {
      detailRequestRef.current += 1;
      setSelectedNote(null);
      setDetailKnowledge(EMPTY_KNOWLEDGE);
      setDetailAssets([]);
      setDetailLoading(false);
      setDetailError(null);
      return;
    }

    const requestId = ++detailRequestRef.current;
    setDetailError(null);

    const cachedNote = noteCacheRef.current.get(selectedId) ?? null;
    if (cachedNote) setSelectedNote(cachedNote);

    const timer = window.setTimeout(() => {
      if (!cachedNote) {
        setSelectedNote(null);
        setDetailLoading(true);
      } else if (view === "detail") {
        setDetailLoading(true);
      }

      const noteTask = cachedNote ? Promise.resolve(cachedNote) : loadNote(selectedId);
      const cachedKnowledge = knowledgeCacheRef.current;
      const knowledgeTask =
        view === "detail"
          ? cachedKnowledge
            ? Promise.resolve([cachedKnowledge.plan, cachedKnowledge.records] as const)
            : Promise.all([getKnowledgePlan(), getKnowledgeRecords()]).then(
                ([plan, records]) => {
                  knowledgeCacheRef.current = { plan, records };
                  return [plan, records] as const;
                },
              )
          : Promise.resolve([null, null] as const);
      const assetsTask = view === "detail" ? listNoteAssets(selectedId) : Promise.resolve([]);

      void Promise.all([noteTask, knowledgeTask, assetsTask])
        .then(([note, [plan, records], noteAssets]) => {
          if (requestId !== detailRequestRef.current) return;
          if (!note) throw new Error("这条知识已不存在，请返回搜索并选择其他结果。");
          noteCacheRef.current.set(note.id, note);
          setSelectedNote(note);
          setDetailAssets(noteAssets);
          setDetailKnowledge(
            plan && records ? buildDetailKnowledge(note.id, plan, records) : EMPTY_KNOWLEDGE,
          );
        })
        .catch((reason: unknown) => {
          if (requestId !== detailRequestRef.current) return;
          setSelectedNote(null);
          setDetailKnowledge(EMPTY_KNOWLEDGE);
          setDetailAssets([]);
          setDetailError(reason instanceof Error ? reason.message : "知识详情读取失败，请重试。");
        })
        .finally(() => {
          if (requestId === detailRequestRef.current) setDetailLoading(false);
        });
    }, view === "search-results" && !cachedNote ? 70 : 0);

    return () => window.clearTimeout(timer);
  }, [detailRetryToken, selectedId, view, loadNote]);

  useEffect(() => {
    let disposed = false;
    let unlisten: Awaited<ReturnType<typeof onNoteAiUpdated>>;
    void onNoteAiUpdated((update) => {
      noteCacheRef.current.delete(update.noteId);
      knowledgeCacheRef.current = null;
      if (update.noteId === currentSelectionRef.current) {
        setDetailRetryToken((value) => value + 1);
      }
    }).then((cleanup) => {
      if (disposed) cleanup?.();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    const handleWindowKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        if (view === "detail") {
          backToSearch();
          return;
        }
        dismiss();
        return;
      }
      if (event.ctrlKey && event.key === "Tab") {
        event.preventDefault();
        if (view === "capture") {
          openSearch(false);
        } else {
          if (!selection) setManualCapture(true);
          setView("capture");
          window.setTimeout(() => {
            if (selection) purposeRef.current?.focus();
            else document.getElementById("overlay-original-text")?.focus();
          }, 0);
        }
        return;
      }
      if (event.ctrlKey && event.key.toLocaleLowerCase() === "k") {
        event.preventDefault();
        openSearch(false);
        return;
      }
      if (
        view === "detail" &&
        selectedNote &&
        event.ctrlKey &&
        event.key.toLocaleLowerCase() === "c" &&
        !isEditableTarget(event.target) &&
        window.getSelection()?.isCollapsed !== false
      ) {
        event.preventDefault();
        void copyText(noteContentText(selectedNote), "content");
      }
    };
    window.addEventListener("keydown", handleWindowKeyDown);
    return () => window.removeEventListener("keydown", handleWindowKeyDown);
  }, [dismiss, openSearch, selectedNote, selection, view]);

  useEffect(() => {
    return () => {
      if (dismissTimerRef.current !== null) window.clearTimeout(dismissTimerRef.current);
    };
  }, []);

  async function handlePrivacyChange(enabled: boolean) {
    if (!aiConfiguration || privacyBusy) return;
    const previous = privacyMode;
    setPrivacyMode(enabled);
    setPrivacyBusy(true);
    setCaptureError(null);
    try {
      const configuration = await saveAiConfiguration({
        settings: { ...aiConfiguration.settings, privacy_mode: enabled },
      });
      setAiConfiguration(configuration);
      setPrivacyMode(configuration.settings.privacy_mode);
      if (!enabled) setPrivacyText(null);
      if (enabled && originalText.trim() && privacyText === null) {
        await preparePrivacyCopy();
      }
      setAnnouncement(enabled ? "隐私模式已开启" : "隐私模式已关闭");
    } catch {
      setPrivacyMode(previous);
      setCaptureError("隐私模式没有保存成功，请稍后重试。原文仍只保存在本地。");
    } finally {
      setPrivacyBusy(false);
    }
  }

  async function preparePrivacyCopy() {
    if (!originalText.trim() || privacyPreviewBusy) return;
    setPrivacyPreviewBusy(true);
    try {
      const redacted = await previewPrivacyRedaction(originalText);
      setPrivacyText(redacted);
      setAnnouncement("已在本地生成脱敏副本，请检查后保存");
    } catch {
      setCaptureError("无法生成脱敏副本。原文尚未发送，请稍后重试。");
    } finally {
      setPrivacyPreviewBusy(false);
    }
  }

  async function handlePickAsset(kind: AssetPickerKind) {
    if (assetBusy || saving || saved) return;
    try {
      const paths = await pickAssetPaths(kind);
      await importAssetPaths(paths);
    } catch (reason) {
      setCaptureError(reason instanceof Error ? reason.message : "无法打开文件选择器。");
    }
  }

  function handleRemoveAsset(assetId: string) {
    if (assetBusy || saving || saved) return;
    setAssets((current) => current.filter((asset) => asset.id !== assetId));
    setAnnouncement("已从本次记录中移除附件");
  }

  function handleWorkingTextChange(value: string) {
    setWorkingText(value);
    setWorkingDocument(null);
    setShowStructuredPreview(false);
    if (manualCapture && checkpointNoteId === null) {
      setManualOriginal(value);
    }
    if (captureError && aiConfiguration) setCaptureError(null);
  }

  function handleWorkingDocumentChange(document: ContentDocument, plainText: string) {
    setWorkingDocument(document);
    setWorkingText(plainText);
    setShowStructuredPreview(false);
    if (manualCapture && checkpointNoteId === null) {
      setManualOriginal(plainText);
    }
    if (captureError && aiConfiguration) setCaptureError(null);
  }

  async function persistCaptureCheckpoint(localOnly = false): Promise<Note> {
    const assetIds = assets.map((asset) => asset.id);
    if (checkpointNoteId) {
      const input = {
        content_text: workingText,
        content_document: workingText.trim()
          ? (workingDocument ?? plainTextContentDocument(workingText))
          : undefined,
        purpose,
        asset_ids: assetIds,
      };
      return localOnly
        ? checkpointNoteWithAssets(checkpointNoteId, input)
        : updateNoteWithAssets(checkpointNoteId, input);
    }

    if (!workingText.trim() && !originalText.trim()) {
      return createAssetNote({
        asset_ids: assetIds,
        purpose,
        source_app: manualCapture ? undefined : sourceValueForStorage(selection?.sourceApp),
        source_title: manualCapture ? undefined : (selection?.sourceTitle ?? undefined),
      });
    }

    const input = {
      original_text: originalText,
      ...(workingText.trim()
        ? {
            content_text: workingText,
            content_document: workingDocument ?? plainTextContentDocument(workingText),
          }
        : {}),
      purpose,
      source_app: manualCapture ? undefined : sourceValueForStorage(selection?.sourceApp),
      source_title: manualCapture ? undefined : (selection?.sourceTitle ?? undefined),
    };
    if (assetIds.length > 0) {
      const note = await createNoteWithAssets(input, assetIds, localOnly);
      setCheckpointNoteId(note.id);
      return note;
    }
    const create = localOnly ? createNoteCheckpoint : createNote;
    const note = await create(input);
    setCheckpointNoteId(note.id);
    return note;
  }

  async function handleAiFormat() {
    if (aiFormatting || saving) return;
    if (!originalText.trim() || !workingText.trim()) {
      setCaptureError("请先输入需要整理的内容。");
      return;
    }
    if (!purpose.trim()) {
      setCaptureError("请先写明这段内容以后用来做什么。");
      purposeRef.current?.focus();
      return;
    }

    setAiFormatting(true);
    setCaptureError(null);
    const surface = document.querySelector(".overlay-working-surface");
    void animateProductState(
      document.querySelector(".overlay-ai-format-button"),
      { transform: ["scale(1)", "scale(.96)", "scale(1)"] },
      { duration: 0.16 },
    );
    try {
      const checkpoint = await persistCaptureCheckpoint(true);
      const preview = await aiEditContent(checkpoint.id, "");
      validateAiEditPreview(preview.content_text, preview.content_document);
      await animateProductState(
        surface,
        { opacity: [1, 0.42], filter: ["blur(0px)", "blur(2px)"] },
        { duration: 0.12 },
      );
      setWorkingText(preview.content_text);
      setWorkingDocument(preview.content_document);
      setShowStructuredPreview(true);
      setEditingWorkingCopy(false);
      await new Promise<void>((resolve) => window.requestAnimationFrame(() => resolve()));
      const content = document.querySelector("[data-motion-content]");
      await animateProductState(
        content,
        {
          opacity: [0, 1],
          transform: ["translateY(8px)", "translateY(0px)"],
          clipPath: ["inset(0 0 100% 0 round 8px)", "inset(0 0 0% 0 round 8px)"],
        },
        { duration: 0.24 },
      );
      if (content) {
        await animateProductList(
          Array.from(content.querySelectorAll(":scope > *")),
          { opacity: [0, 1], transform: ["translateX(-6px)", "translateX(0px)"] },
          { duration: 0.18, delay: 0.035 },
        );
      }
      setAnnouncement("AI 排版预览已生成，确认后再保存");
    } catch (reason) {
      setCaptureError(
        reason instanceof Error
          ? `${reason.message} 本地检查点仍然保留。`
          : "AI 排版失败，本地检查点仍然保留。",
      );
    } finally {
      setAiFormatting(false);
    }
  }

  async function handleCaptureSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (aiFormatting) {
      setCaptureError("AI 正在生成排版预览，请稍候再保存。");
      return;
    }
    if (privacyBusy) {
      setCaptureError("正在确认隐私模式，请稍候再保存。");
      return;
    }
    if (!workingText.trim() && assets.length === 0) {
      setCaptureError("请输入内容，或至少添加一个文件。");
      document.getElementById("overlay-working-text")?.focus();
      return;
    }
    if (!purpose.trim()) {
      setCaptureError("请写明这段内容以后用来做什么。");
      purposeRef.current?.focus();
      return;
    }
    setSaving(true);
    setSaved(false);
    setCaptureError(null);
    try {
      await persistCaptureCheckpoint();
      setSaved(true);
      setAnnouncement("已保存到本地");
      await new Promise<void>((resolve) => window.requestAnimationFrame(() => resolve()));
      void animateProductState(
        document.querySelector("[data-motion-save]"),
        { transform: ["scale(.96)", "scale(1)"] },
        { duration: 0.16 },
      );
      dismissTimerRef.current = window.setTimeout(dismiss, 520);
    } catch (reason) {
      setCaptureError(reason instanceof Error ? reason.message : "保存失败，请保留窗口并重试。");
    } finally {
      setSaving(false);
    }
  }

  function handleQueryChange(value: string) {
    setQuery(value);
    setView(value.trim() ? "search-results" : "search-initial");
  }

  function handleSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (!notes.length) return;
    const currentIndex = Math.max(0, notes.findIndex((note) => note.id === selectedId));
    let nextIndex = currentIndex;
    if (event.key === "ArrowDown") nextIndex = (currentIndex + 1) % notes.length;
    else if (event.key === "ArrowUp") nextIndex = (currentIndex - 1 + notes.length) % notes.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = notes.length - 1;
    else if (event.key === "Enter" && selectedId) {
      event.preventDefault();
      setView("detail");
      window.setTimeout(() => document.querySelector<HTMLElement>(".overlay-back-button")?.focus(), 0);
      return;
    } else return;

    event.preventDefault();
    const nextId = notes[nextIndex]?.id ?? null;
    setSelectedId(nextId);
    if (nextId) {
      window.setTimeout(
        () => document.getElementById(`overlay-result-${nextId}`)?.scrollIntoView({ block: "nearest" }),
        0,
      );
    }
  }

  function openDetail(noteId: string) {
    setSelectedId(noteId);
    setView("detail");
    window.setTimeout(() => document.querySelector<HTMLElement>(".overlay-back-button")?.focus(), 0);
  }

  function backToSearch() {
    setView(query.trim() ? "search-results" : "search-initial");
    focusSearch();
  }

  async function copyText(text: string, target: "content" | "original") {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(target);
      setAnnouncement(target === "original" ? "原始捕获已复制" : "内容已复制");
      window.setTimeout(() => setCopied(null), 1500);
    } catch {
      setAnnouncement("复制失败，请选中文本后手动复制");
    }
  }

  const searchView = view === "search-results" ? "search-results" : "search-initial";

  return (
    <div
      className={`overlay-root ${runtime ? "overlay-runtime" : "overlay-preview-runtime"}`}
      data-view={view}
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) dismiss();
      }}
    >
      {view === "capture" ? (
        <CaptureOverlay
          selection={selection}
          originalText={originalText}
          workingText={workingText}
          workingDocument={workingDocument}
          showStructuredPreview={showStructuredPreview}
          editingWorkingCopy={editingWorkingCopy}
          purpose={purpose}
          purposeRef={purposeRef}
          privacyMode={privacyMode}
          privacyBusy={privacyBusy}
          privacyAvailable={aiConfiguration !== null}
          saving={saving}
          saved={saved}
          aiFormatting={aiFormatting}
          checkpointed={checkpointNoteId !== null}
          assets={assets}
          assetBusy={assetBusy}
          assetDragActive={assetDragActive}
          error={captureError}
          onWorkingTextChange={handleWorkingTextChange}
          onWorkingDocumentChange={handleWorkingDocumentChange}
          onManualEdit={() => {
            setWorkingDocument((current) => current ?? plainTextContentDocument(workingText));
            setEditingWorkingCopy(true);
            setShowStructuredPreview(false);
          }}
          onAiFormat={() => void handleAiFormat()}
          onPurposeChange={setPurpose}
          onPrivacyChange={(enabled) => void handlePrivacyChange(enabled)}
          onPickAsset={(kind) => void handlePickAsset(kind)}
          onRemoveAsset={handleRemoveAsset}
          onSubmit={(event) => void handleCaptureSubmit(event)}
          onDismiss={dismiss}
        />
      ) : view === "detail" ? (
        <DetailOverlay
          note={selectedNote}
          sourceIcons={sourceIcons}
          knowledge={detailKnowledge}
          assets={detailAssets}
          loading={detailLoading}
          error={detailError}
          copied={copied}
          onBack={backToSearch}
          onDismiss={dismiss}
          onRetry={() => setDetailRetryToken((value) => value + 1)}
          onCopyContent={() => selectedNote && void copyText(noteContentText(selectedNote), "content")}
          onCopyOriginal={() => selectedNote && void copyText(selectedNote.original_text, "original")}
          onOpenAsset={(assetId) => {
            void openAsset(assetId).catch((reason: unknown) => {
              setAnnouncement(reason instanceof Error ? reason.message : "无法打开附件。");
            });
          }}
        />
      ) : (
        <SearchOverlay
          view={searchView}
          query={query}
          notes={notes}
          selectedId={selectedId}
          selectedNote={selectedNote}
          sourceIcons={sourceIcons}
          loading={searchLoading}
          detailLoading={detailLoading}
          error={searchError}
          searchRef={searchRef}
          onQueryChange={handleQueryChange}
          onSearchKeyDown={handleSearchKeyDown}
          onSelect={setSelectedId}
          onOpen={openDetail}
          onCopy={(text) => void copyText(text, "content")}
          onDismiss={dismiss}
        />
      )}
      <p className="overlay-announcer" role="status" aria-live="polite">
        {announcement}
      </p>
    </div>
  );
}
