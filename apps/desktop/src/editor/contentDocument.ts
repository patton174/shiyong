import {
  BlockNoteSchema,
  defaultBlockSpecs,
  defaultInlineContentSpecs,
  defaultStyleSpecs,
} from "@blocknote/core";
import type { ContentDocument } from "../lib/api";

type UnknownRecord = Record<string, unknown>;

interface InlineRun {
  text: string;
  marks?: string[];
}

const allowedMarks = new Set(["bold", "italic", "underline", "strike", "code"]);

export const shiyongEditorSchema = BlockNoteSchema.create({
  blockSpecs: {
    paragraph: defaultBlockSpecs.paragraph,
    heading: defaultBlockSpecs.heading,
    bulletListItem: defaultBlockSpecs.bulletListItem,
    numberedListItem: defaultBlockSpecs.numberedListItem,
    quote: defaultBlockSpecs.quote,
    codeBlock: defaultBlockSpecs.codeBlock,
    table: defaultBlockSpecs.table,
  },
  inlineContentSpecs: {
    text: defaultInlineContentSpecs.text,
    link: defaultInlineContentSpecs.link,
  },
  styleSpecs: {
    bold: defaultStyleSpecs.bold,
    italic: defaultStyleSpecs.italic,
    underline: defaultStyleSpecs.underline,
    strike: defaultStyleSpecs.strike,
    code: defaultStyleSpecs.code,
  },
});

export type ShiyongEditorBlock = typeof shiyongEditorSchema.Block;
export type ShiyongEditorPartialBlock = typeof shiyongEditorSchema.PartialBlock;

function record(value: unknown): UnknownRecord | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as UnknownRecord)
    : null;
}

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.map(text).filter(Boolean) : [];
}

function tableCells(value: unknown): string[] {
  return Array.isArray(value) ? value.map(text) : [];
}

function blockPlainText(value: unknown): string {
  const block = record(value);
  if (!block) return "";
  const type = text(block.type);
  if (type === "bullet_list") {
    return stringList(block.items).map((item) => `- ${item}`).join("\n");
  }
  if (type === "ordered_list") {
    return stringList(block.items)
      .map((item, index) => `${index + 1}. ${item}`)
      .join("\n");
  }
  if (type === "table") {
    const lines = [
      tableCells(block.columns),
      ...(Array.isArray(block.rows) ? block.rows.map(tableCells) : []),
    ];
    return lines
      .filter((row) => row.length > 0)
      .map((row) => row.join("\t"))
      .join("\n");
  }
  return ["paragraph", "heading", "quote", "code"].includes(type)
    ? text(block.text)
    : "";
}

export function contentDocumentPlainText(document: ContentDocument): string {
  const root = record(document.document);
  const blocks = Array.isArray(root?.blocks) ? root.blocks : [];
  return blocks.map(blockPlainText).filter(Boolean).join("\n\n");
}

export function validateAiEditPreview(
  contentText: string,
  document: ContentDocument,
): void {
  if (document.schema_version !== 1 || document.engine !== "shiyong_blocks") {
    throw new Error("AI 返回了当前编辑器不支持的内容格式。");
  }
  if (contentDocumentPlainText(document) !== contentText) {
    throw new Error("AI 返回的文本与结构化内容不一致，请重试。");
  }
}

type ShiyongInlineContent = string | Array<{
  type: "text";
  text: string;
  styles: {
    bold?: boolean;
    italic?: boolean;
    underline?: boolean;
    strike?: boolean;
    code?: boolean;
  };
}>;

function inlineContent(block: UnknownRecord): ShiyongInlineContent {
  const sourceRuns = Array.isArray(block.runs) ? block.runs : [];
  const runs = sourceRuns
    .map(record)
    .filter((run): run is UnknownRecord => run !== null)
    .flatMap((run) => {
      const value = text(run.text);
      if (!value) return [];
      const styles = Object.fromEntries(
        stringList(run.marks)
          .filter((mark) => allowedMarks.has(mark))
          .map((mark) => [mark, true]),
      );
      return [{ type: "text" as const, text: value, styles }];
    });
  if (runs.length > 0) return runs;
  return text(block.text);
}

function listBlocks(
  type: "bulletListItem" | "numberedListItem",
  items: string[],
): ShiyongEditorPartialBlock[] {
  return items.map((item) => ({ type, content: item }));
}

function tableBlock(block: UnknownRecord): ShiyongEditorPartialBlock | null {
  const columns = tableCells(block.columns);
  const bodyRows = Array.isArray(block.rows) ? block.rows.map(tableCells) : [];
  const width = Math.max(columns.length, ...bodyRows.map((row) => row.length), 0);
  if (width === 0) return null;
  const rows = [
    ...(columns.length > 0 ? [columns] : []),
    ...bodyRows,
  ].map((row) => ({
    cells: Array.from({ length: width }, (_, index) => row[index] ?? ""),
  }));
  return {
    type: "table",
    content: {
      type: "tableContent",
      columnWidths: Array.from({ length: width }),
      headerRows: columns.length > 0 ? 1 : 0,
      headerCols: 0,
      rows,
    },
  };
}

export function contentDocumentToBlockNote(
  document: ContentDocument,
): ShiyongEditorPartialBlock[] {
  const root = record(document.document);
  const blocks = Array.isArray(root?.blocks) ? root.blocks : [];
  const content = blocks.flatMap((value): ShiyongEditorPartialBlock[] => {
    const block = record(value);
    if (!block) return [];
    switch (text(block.type)) {
      case "heading":
        return [{
          type: "heading",
          props: { level: Number(block.level) === 3 ? 3 : 2 },
          content: inlineContent(block),
        }];
      case "paragraph":
        return [{ type: "paragraph", content: inlineContent(block) }];
      case "bullet_list":
        return listBlocks("bulletListItem", stringList(block.items));
      case "ordered_list":
        return listBlocks("numberedListItem", stringList(block.items));
      case "quote":
        return [{ type: "quote", content: inlineContent(block) }];
      case "code":
        return [{
          type: "codeBlock",
          props: { language: text(block.language) || "text" },
          content: text(block.text),
        }];
      case "table": {
        const table = tableBlock(block);
        return table ? [table] : [];
      }
      default:
        return [];
    }
  });
  return content.length > 0 ? content : [{ type: "paragraph", content: "" }];
}

function inlineRuns(value: unknown): InlineRun[] {
  const content = Array.isArray(value) ? value : [];
  const runs: InlineRun[] = [];
  function append(next: InlineRun) {
    const previous = runs.at(-1);
    if (previous && JSON.stringify(previous.marks ?? []) === JSON.stringify(next.marks ?? [])) {
      previous.text += next.text;
    } else {
      runs.push(next);
    }
  }
  for (const item of content) {
    const node = record(item);
    if (!node) continue;
    if (node.type === "link") {
      for (const run of inlineRuns(node.content)) append(run);
      continue;
    }
    if (node.type !== "text") continue;
    const value = text(node.text);
    if (!value) continue;
    const styles = record(node.styles);
    const marks = [...allowedMarks].filter((mark) => styles?.[mark] === true);
    append({ text: value, marks: marks.length > 0 ? marks : undefined });
  }
  return runs;
}

function inlineText(value: unknown): string {
  return inlineRuns(value).map((run) => run.text).join("");
}

function textBlock(
  type: "paragraph" | "heading" | "quote",
  block: UnknownRecord,
): UnknownRecord {
  const runs = inlineRuns(block.content);
  const result: UnknownRecord = {
    type,
    text: runs.map((run) => run.text).join(""),
  };
  if (runs.some((run) => run.marks && run.marks.length > 0)) result.runs = runs;
  if (type === "heading") {
    const props = record(block.props);
    result.level = Number(props?.level) === 3 ? 3 : 2;
  }
  return result;
}

function tableCellText(value: unknown): string {
  const cell = record(value);
  return inlineText(cell?.type === "tableCell" ? cell.content : value);
}

function tableToContentBlock(block: UnknownRecord): UnknownRecord | null {
  const content = record(block.content);
  if (content?.type !== "tableContent") return null;
  const rows = Array.isArray(content.rows) ? content.rows : [];
  if (rows.length === 0) return null;
  const parsedRows = rows.map((row) => {
    const cells = record(row)?.cells;
    return Array.isArray(cells) ? cells.map(tableCellText) : [];
  });
  const headerRows = Number(content.headerRows) || 0;
  const columns = headerRows > 0 ? (parsedRows[0] ?? []) : [];
  return {
    type: "table",
    columns,
    rows: headerRows > 0 ? parsedRows.slice(1) : parsedRows,
  };
}

function appendListItem(
  output: UnknownRecord[],
  type: "bullet_list" | "ordered_list",
  value: string,
): void {
  const previous = output.at(-1);
  if (previous?.type === type && Array.isArray(previous.items)) {
    previous.items.push(value);
    return;
  }
  output.push({ type, items: [value] });
}

function appendEditorBlock(output: UnknownRecord[], source: unknown): void {
  const block = record(source);
  if (!block) return;
  switch (block.type) {
    case "heading":
      output.push(textBlock("heading", block));
      break;
    case "paragraph": {
      const paragraph = textBlock("paragraph", block);
      if (paragraph.text) output.push(paragraph);
      break;
    }
    case "bulletListItem":
      appendListItem(output, "bullet_list", inlineText(block.content));
      break;
    case "numberedListItem":
      appendListItem(output, "ordered_list", inlineText(block.content));
      break;
    case "quote":
      output.push(textBlock("quote", block));
      break;
    case "codeBlock": {
      const props = record(block.props);
      output.push({
        type: "code",
        language: text(props?.language),
        text: inlineText(block.content),
      });
      break;
    }
    case "table": {
      const table = tableToContentBlock(block);
      if (table) output.push(table);
      break;
    }
  }

  // The persisted v1 schema is flat. Preserve nested BlockNote content in
  // reading order until a future schema version can retain nesting itself.
  const children = Array.isArray(block.children) ? block.children : [];
  for (const child of children) appendEditorBlock(output, child);
}

export function blockNoteToContentDocument(blocks: readonly ShiyongEditorBlock[]): {
  document: ContentDocument;
  text: string;
} {
  const output: UnknownRecord[] = [];
  for (const source of blocks) appendEditorBlock(output, source);
  if (output.length === 0) output.push({ type: "paragraph", text: "" });
  const document: ContentDocument = {
    schema_version: 1,
    engine: "shiyong_blocks",
    document: { blocks: output },
  };
  return { document, text: contentDocumentPlainText(document) };
}

export function plainTextContentDocument(value: string): ContentDocument {
  const blocks = value
    .split(/\r?\n\r?\n/)
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => ({ type: "paragraph", text: part }));
  return {
    schema_version: 1,
    engine: "shiyong_blocks",
    document: {
      blocks: blocks.length > 0 ? blocks : [{ type: "paragraph", text: value }],
    },
  };
}
