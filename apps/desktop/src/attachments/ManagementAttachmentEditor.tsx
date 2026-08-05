import {
  File as FileIcon,
  FileText,
  Image as ImageIcon,
  LoaderCircle,
  Paperclip,
  X,
} from "lucide-react";
import type { Asset, AssetPickerKind } from "../lib/api";

interface ManagementAttachmentEditorProps {
  assets: Asset[];
  busy: boolean;
  disabled?: boolean;
  onPick: (kind: AssetPickerKind) => void;
  onRemove: (assetId: string) => void;
}

function formatSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function ManagementAttachmentEditor({
  assets,
  busy,
  disabled = false,
  onPick,
  onRemove,
}: ManagementAttachmentEditorProps) {
  return (
    <section className="management-attachment-editor" aria-labelledby="management-attachment-title">
      <header>
        <div>
          <Paperclip size={15} aria-hidden="true" />
          <h2 id="management-attachment-title">附件</h2>
          <span>{assets.length}/20</span>
        </div>
        <div className="management-attachment-actions" aria-label="添加附件">
          {busy && <LoaderCircle className="spin" size={15} aria-label="正在导入附件" />}
          <button type="button" onClick={() => onPick("image")} disabled={disabled || busy} aria-label="添加图片" title="添加图片">
            <ImageIcon size={16} aria-hidden="true" />
          </button>
          <button type="button" onClick={() => onPick("document")} disabled={disabled || busy} aria-label="添加文档" title="添加文档">
            <FileText size={16} aria-hidden="true" />
          </button>
          <button type="button" onClick={() => onPick("file")} disabled={disabled || busy} aria-label="添加文件" title="添加文件">
            <FileIcon size={16} aria-hidden="true" />
          </button>
        </div>
      </header>
      {assets.length > 0 ? (
        <ul>
          {assets.map((asset) => (
            <li key={asset.id}>
              <span className={`management-attachment-type is-${asset.kind}`}>
                {asset.kind === "image" ? <ImageIcon size={15} aria-hidden="true" /> : asset.kind === "document" ? <FileText size={15} aria-hidden="true" /> : <FileIcon size={15} aria-hidden="true" />}
              </span>
              <span title={asset.original_name}>{asset.original_name}</span>
              <small>{formatSize(asset.byte_length)}</small>
              <button type="button" onClick={() => onRemove(asset.id)} disabled={disabled || busy} aria-label={`移除 ${asset.original_name}`} title="移除">
                <X size={14} aria-hidden="true" />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p>没有附件，可添加图片、Office/PDF 文档或任意文件。</p>
      )}
    </section>
  );
}
