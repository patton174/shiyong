import { Check, FileText, PencilLine, ShieldCheck, Sparkles } from "lucide-react";
import { lazy, Suspense, type FormEvent, type RefObject } from "react";
import { AttachmentComposer } from "../attachments/AttachmentComposer";
import type {
  Asset,
  AssetPickerKind,
  CapturedSelection,
  ContentDocument,
} from "../lib/api";
import { StructuredContent } from "./StructuredContent";
import { OverlaySpinner, ShortcutHint, SourceIdentity } from "./OverlayPrimitives";

const ContentEditor = lazy(() => import("../editor/ContentEditor"));

interface CaptureOverlayProps {
  selection: CapturedSelection | null;
  originalText: string;
  workingText: string;
  workingDocument: ContentDocument | null;
  showStructuredPreview: boolean;
  editingWorkingCopy: boolean;
  purpose: string;
  purposeRef: RefObject<HTMLTextAreaElement | null>;
  privacyMode: boolean;
  privacyBusy: boolean;
  privacyAvailable: boolean;
  saving: boolean;
  saved: boolean;
  aiFormatting: boolean;
  checkpointed: boolean;
  assets: Asset[];
  assetBusy: boolean;
  assetDragActive: boolean;
  error: string | null;
  onWorkingTextChange: (value: string) => void;
  onWorkingDocumentChange: (document: ContentDocument, plainText: string) => void;
  onManualEdit: () => void;
  onAiFormat: () => void;
  onPurposeChange: (value: string) => void;
  onPrivacyChange: (enabled: boolean) => void;
  onPickAsset: (kind: AssetPickerKind) => void;
  onRemoveAsset: (assetId: string) => void;
  onSubmit: (event: FormEvent<HTMLFormElement>) => void;
  onDismiss: () => void;
}

export function CaptureOverlay({
  selection,
  originalText,
  workingText,
  workingDocument,
  showStructuredPreview,
  editingWorkingCopy,
  purpose,
  purposeRef,
  privacyMode,
  privacyBusy,
  privacyAvailable,
  saving,
  saved,
  aiFormatting,
  checkpointed,
  assets,
  assetBusy,
  assetDragActive,
  error,
  onWorkingTextChange,
  onWorkingDocumentChange,
  onManualEdit,
  onAiFormat,
  onPurposeChange,
  onPrivacyChange,
  onPickAsset,
  onRemoveAsset,
  onSubmit,
  onDismiss,
}: CaptureOverlayProps) {
  const canSave = Boolean(
    (workingText.trim() || assets.length > 0) &&
      purpose.trim() &&
      !privacyBusy &&
      !saving &&
      !saved &&
      !aiFormatting &&
      !assetBusy,
  );
  const canFormat = Boolean(
    originalText.trim() &&
      workingText.trim() &&
      purpose.trim() &&
      !privacyBusy &&
      !saving &&
      !saved &&
      !aiFormatting,
  );

  return (
    <main className="overlay-surface overlay-capture" data-overlay-state="capture">
      <header className="overlay-titlebar">
        <div className="overlay-capture-header-main">
          <span className="overlay-brand-mark" aria-hidden="true" />
          <span className="overlay-capture-header-identity-line">
            <p className="overlay-product-name">写入知识</p>
            <span className="overlay-header-dot" aria-hidden="true" />
            <span className="overlay-capture-source-inline" aria-label="来源应用">
              {selection?.sourceApp ? (
                <SourceIdentity
                  sourceApp={selection.sourceApp}
                  sourceIcon={selection.sourceIcon}
                  sourceTitle={selection.sourceTitle}
                  compact
                />
              ) : (
                <span className="overlay-manual-source">手动录入</span>
              )}
            </span>
          </span>
        </div>
        <div className="overlay-capture-header-actions">
          <span className="overlay-source-lock">
            <ShieldCheck size={14} aria-hidden="true" />
            {checkpointed ? "本地检查点已保存" : "原始捕获已锁定"}
          </span>
          <span className="overlay-header-divider" aria-hidden="true" />
          <button
            className="overlay-close-button"
            type="button"
            onClick={onDismiss}
            aria-label="关闭写入窗口"
          >
            <ShortcutHint>Esc</ShortcutHint>
            <span>关闭</span>
          </button>
        </div>
      </header>

      <form
        className="overlay-capture-form"
        onSubmit={onSubmit}
        onKeyDown={(event) => {
          if (event.ctrlKey && event.key === "Enter") {
            event.preventDefault();
            event.currentTarget.requestSubmit();
          }
        }}
      >
        <section className="overlay-field-group overlay-original-field" aria-labelledby="overlay-working-label">
          <div className="overlay-field-heading overlay-working-heading">
            <div>
              <label id="overlay-working-label" htmlFor="overlay-working-text">整理内容</label>
              <span>{showStructuredPreview ? "AI 仅调整了结构和排版" : "可手动处理敏感信息"}</span>
            </div>
            <div className="overlay-field-tools" aria-label="整理内容操作">
              {selection && (
                <details className="overlay-original-reference">
                  <summary aria-label="查看原始捕获" title="查看原始捕获">
                    <FileText size={16} aria-hidden="true" />
                  </summary>
                  <pre>{originalText}</pre>
                </details>
              )}
              <button
                className="overlay-tool-button"
                type="button"
                onClick={onManualEdit}
                aria-pressed={editingWorkingCopy}
                aria-label="人工编辑整理内容"
                title="人工编辑"
              >
                <PencilLine size={16} aria-hidden="true" />
              </button>
              <button
                className="overlay-tool-button overlay-ai-format-button"
                type="button"
                onClick={onAiFormat}
                disabled={!canFormat}
                aria-label={showStructuredPreview ? "重新进行 AI 排版" : "使用 AI 优化排版"}
                title={showStructuredPreview ? "重新排版" : "AI 排版"}
                aria-busy={aiFormatting}
              >
                {aiFormatting ? (
                  <OverlaySpinner label="正在进行 AI 排版" />
                ) : (
                  <Sparkles size={16} aria-hidden="true" />
                )}
              </button>
            </div>
          </div>
          <div className={`overlay-working-surface${aiFormatting ? " is-formatting" : ""}`}>
            <span className="overlay-format-scan" aria-hidden="true" />
            {editingWorkingCopy ? (
              <Suspense fallback={<div className="overlay-editor-loading" aria-label="正在载入内容编辑器" />}>
                <ContentEditor
                  value={workingDocument ?? {
                    schema_version: 1,
                    engine: "shiyong_blocks",
                    document: { blocks: [{ type: "paragraph", text: workingText }] },
                  }}
                  onChange={onWorkingDocumentChange}
                  disabled={aiFormatting || saving || saved}
                />
              </Suspense>
            ) : showStructuredPreview && workingDocument ? (
              <div className="overlay-working-preview" data-motion-content>
                <StructuredContent document={workingDocument} fallbackText={workingText} />
              </div>
            ) : (
              <textarea
                id="overlay-working-text"
                className="overlay-original-input"
                value={workingText}
                onChange={(event) => onWorkingTextChange(event.target.value)}
                placeholder={assets.length > 0 ? "可补充说明，也可以只保存附件" : "粘贴或输入需要保存的内容"}
                maxLength={100000}
                required={assets.length === 0}
              />
            )}
          </div>
        </section>

        <section className="overlay-field-group overlay-purpose-field" aria-labelledby="overlay-purpose-label">
          <div className="overlay-field-heading">
            <div>
              <label id="overlay-purpose-label" htmlFor="overlay-purpose-text">用途</label>
              <span>下次搜索时会想到的话</span>
            </div>
            <span>{purpose.length.toLocaleString()} / 2,000</span>
          </div>
          <textarea
            ref={purposeRef}
            id="overlay-purpose-text"
            className="overlay-purpose-input"
            value={purpose}
            onChange={(event) => onPurposeChange(event.target.value)}
            placeholder="例如：用于月底客户项目进度汇总"
            maxLength={2000}
            required
            aria-describedby={error ? "overlay-capture-error" : undefined}
          />
        </section>

        <AttachmentComposer
          assets={assets}
          busy={assetBusy}
          dragActive={assetDragActive}
          disabled={saving || saved || aiFormatting}
          onPick={onPickAsset}
          onRemove={onRemoveAsset}
        />

        <div className="overlay-capture-options">
          <label className="overlay-option-row overlay-privacy-row">
            <span
              className={`overlay-privacy-icon${privacyMode && privacyAvailable ? " is-enabled" : ""}`}
              aria-hidden="true"
            >
              <ShieldCheck size={16} />
            </span>
            <span className="overlay-option-copy">
              <strong>隐私模式</strong>
              <span>
                {!privacyAvailable
                  ? "当前配置不支持本地脱敏"
                  : privacyMode
                    ? "发送 AI 前替换敏感标识，原始捕获保持不变"
                  : "开启后，将在发送 AI 前替换敏感标识"}
              </span>
            </span>
            <span className="overlay-privacy-control">
              <span className={`overlay-option-state${privacyMode && privacyAvailable ? " is-enabled" : ""}`}>
                {!privacyAvailable ? "不可用" : privacyMode ? "已开启" : "已关闭"}
              </span>
              <span className="overlay-switch">
                <input
                  type="checkbox"
                  checked={privacyMode}
                  disabled={privacyBusy || !privacyAvailable}
                  onChange={(event) => onPrivacyChange(event.target.checked)}
                  aria-label={privacyAvailable ? "隐私模式" : "隐私模式设置暂不可用"}
                />
                <span aria-hidden="true" />
              </span>
            </span>
          </label>
        </div>

        <footer className="overlay-actionbar">
          <div className="overlay-message-slot" aria-live="polite">
            {error ? (
              <p id="overlay-capture-error" className="overlay-error" role="alert">{error}</p>
            ) : saved ? (
              <p className="overlay-success-message">
                <Check size={15} aria-hidden="true" />
                已保存到本地
              </p>
            ) : (
              <p className={`overlay-save-assurance${checkpointed ? " is-checkpointed" : ""}`}>
                <span aria-hidden="true" />
                {checkpointed ? "本地检查点已创建" : "保存后再进行 AI 处理"}
              </p>
            )}
          </div>
          <div className="overlay-action-buttons">
            <button className="overlay-button overlay-button-secondary" type="button" onClick={onDismiss}>
              取消
            </button>
            <button
              className={`overlay-button overlay-button-primary${saved ? " is-saved" : ""}`}
              type="submit"
              disabled={!canSave}
              aria-busy={saving}
              data-motion-save
            >
              {saving ? <OverlaySpinner label="正在保存" /> : saved ? <Check size={16} aria-hidden="true" /> : null}
              <span>{saving ? "正在保存" : saved ? "已保存" : showStructuredPreview ? "确认保存" : "保存"}</span>
            </button>
          </div>
        </footer>
      </form>
    </main>
  );
}
