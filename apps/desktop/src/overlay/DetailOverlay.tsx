import {
  ArrowLeft,
  Check,
  ChevronRight,
  Copy,
  ExternalLink,
  File as FileIcon,
  FileText,
  Image as ImageIcon,
  Sparkles,
} from "lucide-react";
import { noteContentText, type Asset, type Note } from "../lib/api";
import {
  aiStatusLabel,
  formatDetailTime,
  type DetailKnowledge,
} from "./overlayTypes";
import { AiSummary, OverlaySpinner, ShortcutHint, SourceGlyph } from "./OverlayPrimitives";
import { sourceDisplayName } from "./sourceMeta";
import { StructuredContent } from "./StructuredContent";

interface DetailOverlayProps {
  note: Note | null;
  sourceIcons: Record<string, string>;
  knowledge: DetailKnowledge;
  assets: Asset[];
  loading: boolean;
  error: string | null;
  copied: "content" | "original" | null;
  onBack: () => void;
  onDismiss: () => void;
  onRetry: () => void;
  onCopyContent: () => void;
  onCopyOriginal: () => void;
  onOpenAsset: (assetId: string) => void;
}

function detailAssetIcon(asset: Asset) {
  if (asset.kind === "image") return <ImageIcon size={17} aria-hidden="true" />;
  if (asset.kind === "document") return <FileText size={17} aria-hidden="true" />;
  return <FileIcon size={17} aria-hidden="true" />;
}

function detailAssetSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function DetailOverlay({
  note,
  sourceIcons,
  knowledge,
  assets,
  loading,
  error,
  copied,
  onBack,
  onDismiss,
  onRetry,
  onCopyContent,
  onCopyOriginal,
  onOpenAsset,
}: DetailOverlayProps) {
  if (loading) {
    return (
      <main className="overlay-surface overlay-detail overlay-detail-loading" data-overlay-state="detail">
        <OverlaySpinner label="正在读取知识详情" />
        <p>正在读取知识详情</p>
      </main>
    );
  }

  if (error || !note) {
    return (
      <main className="overlay-surface overlay-detail overlay-detail-error" data-overlay-state="detail">
        <h1>暂时无法打开这条知识</h1>
        <p role="alert">{error ?? "记录可能已被移除。"}</p>
        <div>
          <button className="overlay-button overlay-button-secondary" type="button" onClick={onBack}>
            返回搜索
          </button>
          <button className="overlay-button overlay-button-primary" type="button" onClick={onRetry}>
            重新读取
          </button>
        </div>
      </main>
    );
  }

  const tags = Array.from(
    new Set([...note.ai_tags, ...knowledge.records.flatMap((record) => record.tags)]),
  ).slice(0, 8);
  const effectiveText = noteContentText(note);
  const hasWorkingCopy = Boolean(
    note.content_document || effectiveText !== note.original_text,
  );

  return (
    <main className="overlay-surface overlay-detail" data-overlay-state="detail">
      <header className="overlay-detail-titlebar">
        <button className="overlay-back-button" type="button" onClick={onBack}>
          <ArrowLeft size={16} aria-hidden="true" />
          返回
        </button>
        <div className="overlay-detail-title-actions">
          <button className="overlay-close-button" type="button" onClick={onDismiss} aria-label="关闭详情">
            <ShortcutHint>Esc</ShortcutHint>
            <span>关闭</span>
          </button>
        </div>
      </header>

      <article className="overlay-detail-scroll">
        <header className="overlay-detail-header">
          <div className="overlay-detail-heading-line">
            <h1>{note.purpose}</h1>
            <span className="overlay-detail-heading-divider" aria-hidden="true" />
            <p className="overlay-detail-meta">
              <SourceGlyph sourceApp={note.source.app} sourceIcon={note.source.app ? sourceIcons[note.source.app] : undefined} />
              <span className="overlay-detail-source-app">{sourceDisplayName(note.source.app)}</span>
              {note.source.title && <span className="overlay-detail-source-title">来自 {note.source.title}</span>}
              <span className="overlay-detail-source-separator" aria-hidden="true">·</span>
              <time dateTime={note.created_at}>{formatDetailTime(note.created_at)}</time>
            </p>
          </div>
          {effectiveText && (
            <button className="overlay-copy-button" type="button" onClick={onCopyContent}>
              {copied === "content" ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
              {copied === "content" ? "已复制" : hasWorkingCopy ? "复制整理内容" : "复制原文"}
            </button>
          )}
        </header>

        <div className="overlay-detail-columns">
          <div className="overlay-detail-main">
            <section className="overlay-detail-section" aria-labelledby="overlay-detail-purpose">
              <h2 id="overlay-detail-purpose">用途</h2>
              <p>{note.purpose}</p>
            </section>

            <section className="overlay-detail-section overlay-ai-section" aria-labelledby="overlay-detail-ai">
              <div className="overlay-detail-section-heading">
                <h2 id="overlay-detail-ai">AI 归纳</h2>
                <span className={`overlay-ai-status overlay-ai-status-${note.ai_status}`}>
                  <Sparkles size={13} aria-hidden="true" />
                  {aiStatusLabel(note)}
                </span>
              </div>
              <AiSummary
                summary={note.ai_summary}
                fallback={assets.length > 0
                  ? "附件已保存在本地；文档解析与内容归纳将在下一阶段按需执行。"
                  : "AI 尚未生成归纳；你仍可以直接复制并使用原文。"}
              />
            </section>

            {assets.length > 0 && (
              <section className="overlay-detail-section" aria-labelledby="overlay-detail-assets">
                <div className="overlay-detail-section-heading">
                  <h2 id="overlay-detail-assets">附件</h2>
                  <span>{assets.length} 个</span>
                </div>
                <ul className="overlay-detail-assets">
                  {assets.map((asset) => (
                    <li key={asset.id}>
                      <button type="button" onClick={() => onOpenAsset(asset.id)}>
                        <span className={`overlay-detail-asset-icon is-${asset.kind}`}>
                          {detailAssetIcon(asset)}
                        </span>
                        <span className="overlay-detail-asset-copy">
                          <strong>{asset.original_name}</strong>
                          <span>{asset.kind === "image" ? "图片" : asset.kind === "document" ? "文档" : "文件"} · {detailAssetSize(asset.byte_length)}</span>
                        </span>
                        <ExternalLink size={15} aria-hidden="true" />
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            )}

            {effectiveText && (
              <section className="overlay-detail-section" aria-labelledby="overlay-detail-content">
                <div className="overlay-detail-section-heading">
                  <h2 id="overlay-detail-content">{hasWorkingCopy ? "整理内容" : "原文"}</h2>
                  <span>{effectiveText.length.toLocaleString()} 字符</span>
                </div>
                <StructuredContent
                  document={note.content_document}
                  fallbackText={effectiveText}
                />
              </section>
            )}

            {hasWorkingCopy && note.original_text && (
              <section className="overlay-detail-section" aria-labelledby="overlay-detail-original">
                <div className="overlay-detail-section-heading">
                  <h2 id="overlay-detail-original">原始捕获</h2>
                  <span className="overlay-detail-original-actions">
                    <span>{note.original_text.length.toLocaleString()} 字符</span>
                    <button type="button" onClick={onCopyOriginal}>
                      {copied === "original" ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
                      {copied === "original" ? "已复制" : "复制原始捕获"}
                    </button>
                  </span>
                </div>
                <pre className="overlay-detail-original">{note.original_text}</pre>
              </section>
            )}
          </div>

          <aside className="overlay-detail-aside">
            {tags.length > 0 && (
              <section className="overlay-detail-section" aria-labelledby="overlay-detail-tags">
                <h2 id="overlay-detail-tags">标签</h2>
                <ul className="overlay-detail-tags">
                  {tags.map((tag) => <li key={tag}>{tag}</li>)}
                </ul>
              </section>
            )}

            {knowledge.pathTitles.length > 0 && (
              <section className="overlay-detail-section overlay-path-section" aria-labelledby="overlay-detail-path">
                <h2 id="overlay-detail-path">知识结构</h2>
                <ol className="overlay-knowledge-path">
                  {knowledge.pathTitles.map((title, index) => (
                    <li key={`${title}-${index}`}>
                      <span>{title}</span>
                      {index < knowledge.pathTitles.length - 1 && <ChevronRight size={16} aria-hidden="true" />}
                    </li>
                  ))}
                </ol>
              </section>
            )}
          </aside>
        </div>
      </article>
    </main>
  );
}
