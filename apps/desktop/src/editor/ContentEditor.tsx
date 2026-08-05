import { BlockNoteView } from "@blocknote/mantine";
import "@blocknote/mantine/style.css";
import { TableHandlesExtension } from "@blocknote/core/extensions";
import {
  BasicTextStyleButton,
  BlockTypeSelect,
  FormattingToolbar,
  FormattingToolbarController,
  SuggestionMenuController,
  blockTypeSelectItems,
  getDefaultReactSlashMenuItems,
  useCreateBlockNote,
  useSelectedBlocks,
} from "@blocknote/react";
import { zh } from "@blocknote/core/locales";
import { filterSuggestionItems } from "@blocknote/core/extensions";
import {
  BetweenHorizontalEnd,
  BetweenVerticalEnd,
  PanelBottomClose,
  PanelRightClose,
  TableProperties,
  Trash2,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { ContentDocument } from "../lib/api";
import {
  blockNoteToContentDocument,
  contentDocumentPlainText,
  contentDocumentToBlockNote,
  shiyongEditorSchema,
} from "./contentDocument";
import type { ShiyongEditorBlock } from "./contentDocument";
import "./editor.css";

interface ContentEditorProps {
  value: ContentDocument;
  onChange: (document: ContentDocument, plainText: string) => void;
  disabled?: boolean;
}

type ShiyongTableBlock = Extract<ShiyongEditorBlock, { type: "table" }>;

const supportedBlockTypeItems = blockTypeSelectItems(zh).filter((item) => {
  if (item.type === "heading") {
    return item.props?.level === 2 || item.props?.level === 3;
  }
  return ["paragraph", "bulletListItem", "numberedListItem", "quote", "codeBlock"].includes(
    item.type,
  );
});

const supportedSlashMenuTitles = new Set([
  zh.slash_menu.heading_2.title,
  zh.slash_menu.heading_3.title,
  zh.slash_menu.paragraph.title,
  zh.slash_menu.bullet_list.title,
  zh.slash_menu.numbered_list.title,
  zh.slash_menu.quote.title,
  zh.slash_menu.code_block.title,
  zh.slash_menu.table.title,
]);

function SupportedFormattingToolbar() {
  const selectedBlocks = useSelectedBlocks();
  const supportsInlineMarks = selectedBlocks.every((block) =>
    ["paragraph", "heading", "quote"].includes(block.type)
  );
  return (
    <FormattingToolbar>
      <BlockTypeSelect items={supportedBlockTypeItems} />
      {supportsInlineMarks && (
        <>
          <BasicTextStyleButton basicTextStyle="bold" />
          <BasicTextStyleButton basicTextStyle="italic" />
          <BasicTextStyleButton basicTextStyle="underline" />
          <BasicTextStyleButton basicTextStyle="strike" />
          <BasicTextStyleButton basicTextStyle="code" />
        </>
      )}
    </FormattingToolbar>
  );
}

function currentTheme(): "light" | "dark" {
  return document.documentElement.dataset.theme === "dark" ? "dark" : "light";
}

export function ContentEditor({ value, onChange, disabled = false }: ContentEditorProps) {
  const [theme, setTheme] = useState(currentTheme);
  const [characterCount, setCharacterCount] = useState(
    () => contentDocumentPlainText(value).length,
  );
  const lastEmittedDocumentRef = useRef<string | null>(null);
  const applyingExternalValueRef = useRef(false);
  const editor = useCreateBlockNote({
    schema: shiyongEditorSchema,
    initialContent: contentDocumentToBlockNote(value),
    dictionary: zh,
    tables: {
      splitCells: false,
      cellBackgroundColor: false,
      cellTextColor: false,
      headers: false,
    },
  });
  const selectedBlocks = useSelectedBlocks(editor);
  const selectedTable = selectedBlocks.find(
    (block): block is ShiyongTableBlock => block.type === "table",
  );
  const selectedTableRows = selectedTable?.content.rows.length ?? 0;
  const selectedTableColumns = selectedTable?.content.rows[0]?.cells.length ?? 0;
  const getSlashMenuItems = useCallback(
    async (query: string) => filterSuggestionItems(
      getDefaultReactSlashMenuItems(editor).filter((item) =>
        supportedSlashMenuTitles.has(item.title)
      ),
      query,
    ),
    [editor],
  );

  useEffect(() => {
    const observer = new MutationObserver(() => setTheme(currentTheme()));
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const incomingDocument = JSON.stringify(value);
    if (lastEmittedDocumentRef.current === incomingDocument) return;
    const current = blockNoteToContentDocument(editor.document).document;
    if (JSON.stringify(current) === incomingDocument) return;

    applyingExternalValueRef.current = true;
    editor.replaceBlocks(editor.document, contentDocumentToBlockNote(value));
    setCharacterCount(contentDocumentPlainText(value).length);
    queueMicrotask(() => {
      applyingExternalValueRef.current = false;
    });
  }, [editor, value]);

  function handleChange() {
    if (applyingExternalValueRef.current) return;
    const converted = blockNoteToContentDocument(editor.document);
    lastEmittedDocumentRef.current = JSON.stringify(converted.document);
    setCharacterCount(converted.text.length);
    onChange(converted.document, converted.text);
  }

  function resizeSelectedTable(
    resizeType: "rows" | "columns",
    amount: 1 | -1,
  ) {
    if (!selectedTable || disabled) return;
    const table = editor.getBlock(selectedTable.id);
    if (!table || table.type !== "table") return;

    const currentRows = table.content.rows.length;
    const currentColumns = table.content.rows[0]?.cells.length ?? 0;
    if (
      amount < 0 &&
      ((resizeType === "rows" && currentRows <= 1) ||
        (resizeType === "columns" && currentColumns <= 1))
    ) {
      return;
    }

    const tableHandles = editor.getExtension(TableHandlesExtension);
    if (!tableHandles) return;
    const rows = tableHandles.addRowsOrColumns(table, resizeType, amount);
    editor.updateBlock(table, {
      type: "table",
      content: {
        ...table.content,
        rows,
      } as ShiyongTableBlock["content"],
    });
    editor.setTextCursorPosition(table);
  }

  function removeSelectedTable() {
    if (!selectedTable || disabled) return;
    if (editor.document.length === 1) {
      editor.updateBlock(selectedTable, {
        type: "paragraph",
        content: "",
      });
      return;
    }
    editor.removeBlocks([selectedTable.id]);
  }

  const keepEditorSelection = (event: React.MouseEvent<HTMLButtonElement>) => {
    event.preventDefault();
  };

  return (
    <section
      className={`content-editor${selectedTable && !disabled ? " has-table-tools" : ""}`}
      aria-label="内容工作副本"
    >
      {selectedTable && !disabled && (
        <div
          className="content-editor-table-tools"
          role="toolbar"
          aria-label="表格编辑工具"
        >
          <span className="content-editor-table-context" aria-live="polite">
            <TableProperties aria-hidden="true" />
            <span>表格</span>
            <span className="content-editor-table-size">
              {selectedTableRows} × {selectedTableColumns}
            </span>
          </span>
          <span className="content-editor-table-actions">
            <span className="content-editor-table-action-group">
              <button
                type="button"
                className="content-editor-table-action"
                aria-label="末尾增加行"
                title="末尾增加行"
                onMouseDown={keepEditorSelection}
                onClick={() => resizeSelectedTable("rows", 1)}
              >
                <BetweenVerticalEnd aria-hidden="true" />
              </button>
              <button
                type="button"
                className="content-editor-table-action"
                aria-label="末尾增加列"
                title="末尾增加列"
                onMouseDown={keepEditorSelection}
                onClick={() => resizeSelectedTable("columns", 1)}
              >
                <BetweenHorizontalEnd aria-hidden="true" />
              </button>
            </span>
            <span className="content-editor-table-action-group">
              <button
                type="button"
                className="content-editor-table-action"
                aria-label="删除末尾行"
                title="删除末尾行"
                disabled={selectedTableRows <= 1}
                onMouseDown={keepEditorSelection}
                onClick={() => resizeSelectedTable("rows", -1)}
              >
                <PanelBottomClose aria-hidden="true" />
              </button>
              <button
                type="button"
                className="content-editor-table-action"
                aria-label="删除末尾列"
                title="删除末尾列"
                disabled={selectedTableColumns <= 1}
                onMouseDown={keepEditorSelection}
                onClick={() => resizeSelectedTable("columns", -1)}
              >
                <PanelRightClose aria-hidden="true" />
              </button>
            </span>
            <button
              type="button"
              className="content-editor-table-action is-danger"
              aria-label="删除表格"
              title="删除表格"
              onMouseDown={keepEditorSelection}
              onClick={removeSelectedTable}
            >
              <Trash2 aria-hidden="true" />
            </button>
          </span>
        </div>
      )}
      <div className="content-editor-scroll">
        <BlockNoteView
          className="content-editor-view"
          editor={editor}
          editable={!disabled}
          theme={theme}
          onChange={handleChange}
          aria-label="结构化内容编辑区"
          formattingToolbar={false}
          slashMenu={false}
          tableHandles={false}
        >
          <FormattingToolbarController
            formattingToolbar={SupportedFormattingToolbar}
          />
          <SuggestionMenuController
            triggerCharacter="/"
            getItems={getSlashMenuItems}
          />
        </BlockNoteView>
      </div>
      <footer className="content-editor-status">
        <span>输入 / 插入内容，使用左侧手柄移动或删除内容块</span>
        <span>{characterCount.toLocaleString()} 字符</span>
      </footer>
    </section>
  );
}

export default ContentEditor;
