import type { ReactNode } from "react";
import type { ContentDocument } from "../lib/api";

interface StructuredContentProps {
  document: ContentDocument | null;
  fallbackText: string;
  compact?: boolean;
}

type UnknownRecord = Record<string, unknown>;

function record(value: unknown): UnknownRecord | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as UnknownRecord
    : null;
}

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function stringList(value: unknown, limit = 100): string[] {
  return Array.isArray(value)
    ? value.slice(0, limit).map(text).filter(Boolean)
    : [];
}

function inlineContent(block: UnknownRecord): ReactNode {
  if (!Array.isArray(block.runs)) return text(block.text);
  const rendered = block.runs.slice(0, 500).map((value, index) => {
    const run = record(value);
    if (!run) return null;
    const content = text(run.text);
    const marks = new Set(stringList(run.marks, 8));
    let node: ReactNode = content;
    if (marks.has("code")) node = <code>{node}</code>;
    if (marks.has("bold")) node = <strong>{node}</strong>;
    if (marks.has("italic")) node = <em>{node}</em>;
    if (marks.has("underline")) node = <u>{node}</u>;
    if (marks.has("strike")) node = <s>{node}</s>;
    return <span key={`run-${index}`}>{node}</span>;
  });
  return rendered.some(Boolean) ? rendered : text(block.text);
}

function renderBlock(blockValue: unknown, index: number) {
  const block = record(blockValue);
  if (!block) return null;
  const type = text(block.type);
  const key = `${type || "unknown"}-${index}`;

  switch (type) {
    case "heading": {
      const content = text(block.text);
      if (!content) return null;
      return Number(block.level) === 3
        ? <h4 key={key}>{inlineContent(block)}</h4>
        : <h3 key={key}>{inlineContent(block)}</h3>;
    }
    case "paragraph": {
      const content = text(block.text);
      return content ? <p key={key}>{inlineContent(block)}</p> : null;
    }
    case "bullet_list": {
      const items = stringList(block.items);
      return items.length > 0 ? (
        <ul key={key}>{items.map((item, itemIndex) => <li key={`${key}-${itemIndex}`}>{item}</li>)}</ul>
      ) : null;
    }
    case "ordered_list": {
      const items = stringList(block.items);
      return items.length > 0 ? (
        <ol key={key}>{items.map((item, itemIndex) => <li key={`${key}-${itemIndex}`}>{item}</li>)}</ol>
      ) : null;
    }
    case "quote": {
      const content = text(block.text);
      return content ? <blockquote key={key}>{inlineContent(block)}</blockquote> : null;
    }
    case "code": {
      const content = text(block.text);
      const language = text(block.language);
      return content ? (
        <pre key={key} data-language={language || undefined}><code>{content}</code></pre>
      ) : null;
    }
    case "table": {
      const columns = stringList(block.columns, 24);
      const rows = Array.isArray(block.rows)
        ? block.rows.slice(0, 200).map((row) => stringList(row, Math.max(columns.length, 24)))
        : [];
      if (columns.length === 0 && rows.length === 0) return null;
      return (
        <div className="overlay-structured-table-wrap" key={key} tabIndex={0}>
          <table>
            {columns.length > 0 && <thead><tr>{columns.map((column, columnIndex) => <th key={`${key}-h-${columnIndex}`}>{column}</th>)}</tr></thead>}
            <tbody>
              {rows.map((row, rowIndex) => (
                <tr key={`${key}-r-${rowIndex}`}>
                  {row.map((cell, cellIndex) => <td key={`${key}-r-${rowIndex}-c-${cellIndex}`}>{cell}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    }
    default:
      return null;
  }
}

export function StructuredContent({
  document,
  fallbackText,
  compact = false,
}: StructuredContentProps) {
  const root = record(document?.document);
  const blocks = Array.isArray(root?.blocks) ? root.blocks : [];
  const rendered = blocks.map(renderBlock).filter(Boolean);

  if (rendered.length === 0) {
    return <pre className="overlay-detail-original">{fallbackText}</pre>;
  }

  return (
    <div className={`overlay-structured-content${compact ? " is-compact" : ""}`}>
      {rendered}
    </div>
  );
}
