import { ExternalLink, Search, X } from "lucide-react";
import type { KeyboardEvent, RefObject } from "react";
import { noteContentText, type Note, type NoteSummary } from "../lib/api";
import {
  formatOverlayTime,
  type OverlayView,
} from "./overlayTypes";
import { sourceDisplayName } from "./sourceMeta";
import {
  AiSummary,
  OverlaySpinner,
  ShortcutHint,
  SourceGlyph,
} from "./OverlayPrimitives";

interface SearchOverlayProps {
  view: Extract<OverlayView, "search-initial" | "search-results">;
  query: string;
  notes: NoteSummary[];
  sourceIcons: Record<string, string>;
  selectedId: string | null;
  selectedNote: Note | null;
  loading: boolean;
  detailLoading: boolean;
  error: string | null;
  searchRef: RefObject<HTMLInputElement | null>;
  onQueryChange: (value: string) => void;
  onSearchKeyDown: (event: KeyboardEvent<HTMLInputElement>) => void;
  onSelect: (id: string) => void;
  onOpen: (id: string) => void;
  onCopy: (text: string) => void;
  onDismiss: () => void;
}

function ResultRow({
  note,
  sourceIcons,
  selected,
  onSelect,
  onOpen,
}: {
  note: NoteSummary;
  sourceIcons: Record<string, string>;
  selected: boolean;
  onSelect: (id: string) => void;
  onOpen: (id: string) => void;
}) {
  return (
    <li role="presentation">
      <button
        id={`overlay-result-${note.id}`}
        className="overlay-result-row"
        type="button"
        data-selected={selected || undefined}
        role="option"
        aria-selected={selected}
        onFocus={() => onSelect(note.id)}
        onPointerEnter={() => onSelect(note.id)}
        onClick={() => onOpen(note.id)}
      >
        <SourceGlyph sourceApp={note.source_app} sourceIcon={note.source_app ? sourceIcons[note.source_app] : undefined} />
        <span className="overlay-result-copy">
          <strong>{note.purpose}</strong>
          <span>{note.original_preview.replace(/\s+/g, " ")}</span>
          <span className="overlay-result-meta">
            <span>{sourceDisplayName(note.source_app)}</span>
            <time dateTime={note.created_at}>{formatOverlayTime(note.created_at)}</time>
          </span>
        </span>
      </button>
    </li>
  );
}

export function SearchOverlay({
  view,
  query,
  notes,
  sourceIcons,
  selectedId,
  selectedNote,
  loading,
  detailLoading,
  error,
  searchRef,
  onQueryChange,
  onSearchKeyDown,
  onSelect,
  onOpen,
  onDismiss,
}: SearchOverlayProps) {
  const resultCountLabel = view === "search-results"
    ? `找到 ${notes.length} 条结果`
    : `最近使用 ${notes.length} 条`;
  const optionsId =
    view === "search-results" ? "overlay-search-options" : "overlay-recent-options";
  const optionsVisible =
    !error && (view === "search-initial" || loading || notes.length > 0);

  return (
    <main
      className={`overlay-surface overlay-search overlay-search-${view === "search-results" ? "results" : "initial"}`}
      data-overlay-state={view}
    >
      <header className="overlay-search-titlebar">
        <h1>{view === "search-results" ? "搜索结果" : "检索初始"}</h1>
        <button
          className="overlay-search-dismiss"
          type="button"
          onClick={onDismiss}
          aria-label="关闭搜索"
          title="关闭搜索"
        >
          <ShortcutHint>Esc</ShortcutHint>
          <span>关闭</span>
        </button>
      </header>

      <div className="overlay-search-commandline">
        <div className="overlay-searchbar">
          <Search size={22} aria-hidden="true" />
          <input
            ref={searchRef}
            type="search"
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
            onKeyDown={onSearchKeyDown}
            placeholder="搜索工作知识"
            role="combobox"
            aria-autocomplete="list"
            aria-controls={optionsVisible ? optionsId : undefined}
            aria-expanded={optionsVisible}
            aria-label="搜索工作知识"
            aria-describedby="overlay-search-status"
            aria-activedescendant={
              optionsVisible && selectedId
                ? `overlay-result-${selectedId}`
                : undefined
            }
            autoComplete="off"
            spellCheck={false}
          />
          {loading ? (
            <OverlaySpinner label="正在搜索" />
          ) : query ? (
            <button
              className="overlay-search-clear"
              type="button"
              onClick={() => onQueryChange("")}
              aria-label="清除搜索内容"
            >
              <X size={15} aria-hidden="true" />
            </button>
          ) : null}
          <ShortcutHint>Ctrl K</ShortcutHint>
        </div>
        {view === "search-results" && (
          <span className="overlay-search-result-count">{resultCountLabel}</span>
        )}
      </div>

      <p id="overlay-search-status" className="overlay-visually-hidden" aria-live="polite">
        {loading ? "正在搜索" : resultCountLabel}
      </p>

      {view === "search-initial" ? (
        <section className="overlay-recent" aria-labelledby="overlay-recent-title">
          <div className="overlay-section-label">
            <h1 id="overlay-recent-title">最近使用</h1>
            <span>{notes.length > 0 ? "输入关键词即可实时检索" : "暂无记录"}</span>
          </div>
          {error ? (
            <p className="overlay-inline-error" role="alert">{error}</p>
          ) : (
            <ul
              id={optionsId}
              className="overlay-recent-list"
              role="listbox"
              aria-label="最近使用"
            >
              {notes.map((note) => (
                <li key={note.id} role="presentation">
                  <button
                    id={`overlay-result-${note.id}`}
                    type="button"
                    role="option"
                    aria-selected={note.id === selectedId}
                    onFocus={() => onSelect(note.id)}
                    onPointerEnter={() => onSelect(note.id)}
                    onClick={() => onOpen(note.id)}
                  >
                    <SourceGlyph sourceApp={note.source_app} sourceIcon={note.source_app ? sourceIcons[note.source_app] : undefined} />
                    <span className="overlay-recent-copy">
                      <strong>{note.purpose}</strong>
                      <span>{note.original_preview.replace(/\s+/g, " ")}</span>
                    </span>
                    <time dateTime={note.created_at}>{formatOverlayTime(note.created_at)}</time>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
      ) : (
        <div className="overlay-results-layout">
          <section className="overlay-results-list-pane" aria-labelledby="overlay-results-title">
            <h2 id="overlay-results-title" className="overlay-visually-hidden">搜索结果</h2>
            {error ? (
              <div className="overlay-search-empty" role="alert">
                <strong>暂时无法搜索</strong>
                <p>{error}</p>
              </div>
            ) : !loading && notes.length === 0 ? (
              <div className="overlay-search-empty">
                <Search size={22} aria-hidden="true" />
                <strong>没有匹配的知识</strong>
                <p>试试用途、原文中的关键词或标签。</p>
              </div>
            ) : (
              <ul
                id={optionsId}
                className="overlay-result-list"
                role="listbox"
                aria-label="搜索结果"
              >
                {notes.map((note) => (
                  <ResultRow
                    key={note.id}
                    note={note}
                    sourceIcons={sourceIcons}
                    selected={note.id === selectedId}
                    onSelect={onSelect}
                    onOpen={onOpen}
                  />
                ))}
              </ul>
            )}
          </section>

          <section className="overlay-result-preview" aria-label="结果预览" aria-busy={detailLoading}>
            {detailLoading ? (
              <div className="overlay-preview-skeleton" aria-label="正在读取结果">
                <span />
                <span />
                <span />
              </div>
            ) : selectedNote ? (
              <>
                <header className="overlay-preview-header">
                  <div>
                    <h2>{selectedNote.purpose}</h2>
                    <p>
                      <SourceGlyph sourceApp={selectedNote.source.app} sourceIcon={selectedNote.source.app ? sourceIcons[selectedNote.source.app] : undefined} />
                      <span>{sourceDisplayName(selectedNote.source.app)}</span>
                      <span aria-hidden="true">·</span>
                      <time dateTime={selectedNote.created_at}>
                        {formatOverlayTime(selectedNote.created_at)}
                      </time>
                    </p>
                  </div>
                  <button
                    className="overlay-preview-open"
                    type="button"
                    onClick={() => onOpen(selectedNote.id)}
                  >
                    打开详情
                    <ExternalLink size={15} aria-hidden="true" />
                  </button>
                </header>

                <section className="overlay-preview-section">
                  <h3>用途</h3>
                  <p>{selectedNote.purpose}</p>
                </section>
                <section className="overlay-preview-section">
                  <h3>AI 归纳</h3>
                  <AiSummary
                    summary={selectedNote.ai_summary}
                    fallback="这条知识尚未完成 AI 归纳，原文仍可直接使用。"
                  />
                </section>
                {selectedNote.ai_tags.length > 0 && (
                  <ul className="overlay-preview-tags" aria-label="标签">
                    {selectedNote.ai_tags.slice(0, 5).map((tag) => <li key={tag}>{tag}</li>)}
                  </ul>
                )}
                <section className="overlay-preview-section overlay-preview-original">
                  <h3>{selectedNote.content_document ? "AI 整理内容" : "原文"}</h3>
                  <pre>{noteContentText(selectedNote)}</pre>
                </section>
              </>
            ) : (
              <div className="overlay-search-empty">
                <strong>选择一条结果</strong>
                <p>这里会显示用途、归纳和原文。</p>
              </div>
            )}
          </section>
        </div>
      )}

    </main>
  );
}
