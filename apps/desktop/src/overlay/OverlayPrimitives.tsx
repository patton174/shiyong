import { useEffect, useState, type ReactNode } from "react";
import { getSourceAppMeta } from "./sourceMeta";

export function SourceGlyph({
  sourceApp,
  sourceIcon,
}: {
  sourceApp: string | null;
  sourceIcon?: string | null;
}) {
  const meta = getSourceAppMeta(sourceApp);
  const Icon = meta.icon;
  const [imageFailed, setImageFailed] = useState(false);
  useEffect(() => setImageFailed(false), [sourceIcon]);
  return (
    <span className={`overlay-source-glyph overlay-source-glyph-${meta.key}`} aria-hidden="true">
      {sourceIcon && !imageFailed ? (
        <img src={sourceIcon} alt="" onError={() => setImageFailed(true)} />
      ) : (
        <Icon size={15} strokeWidth={1.8} />
      )}
    </span>
  );
}

export function SourceIdentity({
  sourceApp,
  sourceIcon,
  sourceTitle,
  compact = false,
}: {
  sourceApp: string | null;
  sourceIcon?: string | null;
  sourceTitle?: string | null;
  compact?: boolean;
}) {
  const meta = getSourceAppMeta(sourceApp);
  const title = sourceTitle?.trim();
  const showTitle = Boolean(
    !compact &&
      title &&
      title !== meta.label &&
      title.toLocaleLowerCase() !== sourceApp?.trim().toLocaleLowerCase(),
  );
  return (
    <span className={`overlay-source-identity${compact ? " overlay-source-identity-compact" : ""}`}>
      <SourceGlyph sourceApp={sourceApp} sourceIcon={sourceIcon} />
      <span className="overlay-source-identity-copy">
        <strong>{meta.label}</strong>
        {showTitle ? <small title={title}>{title}</small> : null}
      </span>
    </span>
  );
}

export function ShortcutHint({ children }: { children: ReactNode }) {
  return <kbd className="overlay-shortcut" aria-hidden="true">{children}</kbd>;
}

export function OverlaySpinner({ label }: { label: string }) {
  return (
    <span className="overlay-spinner" role="status">
      <span aria-hidden="true" />
      <span className="overlay-visually-hidden">{label}</span>
    </span>
  );
}

export function OverlayStatus({ children }: { children: ReactNode }) {
  return (
    <div className="overlay-status" role="status" aria-live="polite">
      {children}
    </div>
  );
}

export function AiSummary({
  summary,
  fallback,
}: {
  summary: string | null;
  fallback: string;
}) {
  const value = summary?.trim() || fallback;
  const items = value
    .split(/(?:\r?\n)+|[；;]\s*/)
    .map((item) => item.trim())
    .filter(Boolean);

  if (items.length < 2) return <p className="overlay-ai-summary">{value}</p>;
  return (
    <ul className="overlay-ai-summary-list">
      {items.map((item, index) => <li key={`${index}-${item}`}>{item}</li>)}
    </ul>
  );
}
