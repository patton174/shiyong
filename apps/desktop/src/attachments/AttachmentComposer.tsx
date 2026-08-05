import {
  File as FileIcon,
  FileText,
  Image as ImageIcon,
  LoaderCircle,
  Paperclip,
  X,
} from "lucide-react";
import type { Asset, AssetKind, AssetPickerKind } from "../lib/api";

interface AttachmentComposerProps {
  assets: Asset[];
  busy: boolean;
  dragActive: boolean;
  disabled?: boolean;
  onPick: (kind: AssetPickerKind) => void;
  onRemove: (assetId: string) => void;
}

function AssetIcon({ kind }: { kind: AssetKind }) {
  if (kind === "image") return <ImageIcon size={15} aria-hidden="true" />;
  if (kind === "document") return <FileText size={15} aria-hidden="true" />;
  return <FileIcon size={15} aria-hidden="true" />;
}

function formatBytes(bytes: number): string {
  if (bytes <= 0) return "已导入";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function AttachmentComposer({
  assets,
  busy,
  dragActive,
  disabled = false,
  onPick,
  onRemove,
}: AttachmentComposerProps) {
  return (
    <section
      className={`overlay-attachments${dragActive ? " is-drag-active" : ""}`}
      aria-labelledby="overlay-attachments-label"
      aria-busy={busy}
    >
      <div className="overlay-attachments-heading">
        <div>
          <Paperclip size={15} aria-hidden="true" />
          <span id="overlay-attachments-label">附件</span>
          {assets.length > 0 && <span className="overlay-attachment-count">{assets.length}</span>}
        </div>
        <div className="overlay-attachment-tools" aria-label="添加附件">
          {busy && <LoaderCircle className="overlay-attachment-spinner" size={15} aria-label="正在导入附件" />}
          <button
            type="button"
            onClick={() => onPick("image")}
            disabled={disabled || busy}
            aria-label="添加图片"
            title="添加图片"
          >
            <ImageIcon size={16} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={() => onPick("document")}
            disabled={disabled || busy}
            aria-label="添加文档"
            title="添加文档"
          >
            <FileText size={16} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={() => onPick("file")}
            disabled={disabled || busy}
            aria-label="添加任意文件"
            title="添加文件"
          >
            <FileIcon size={16} aria-hidden="true" />
          </button>
        </div>
      </div>

      {assets.length > 0 ? (
        <ul className="overlay-attachment-list" aria-label="待保存附件">
          {assets.map((asset) => (
            <li key={asset.id}>
              <span className={`overlay-attachment-kind is-${asset.kind}`}>
                <AssetIcon kind={asset.kind} />
              </span>
              <span className="overlay-attachment-name" title={asset.original_name}>
                {asset.original_name}
              </span>
              <span className="overlay-attachment-size">{formatBytes(asset.byte_length)}</span>
              <button
                type="button"
                onClick={() => onRemove(asset.id)}
                disabled={disabled || busy}
                aria-label={`移除 ${asset.original_name}`}
                title="移除"
              >
                <X size={14} aria-hidden="true" />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="overlay-attachment-empty">
          {dragActive ? "松开即可导入" : "可拖入文件，或粘贴剪贴板图片"}
        </p>
      )}
    </section>
  );
}
