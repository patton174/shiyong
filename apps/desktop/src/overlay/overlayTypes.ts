import type {
  KnowledgeNode,
  KnowledgePlan,
  Note,
  StructuredKnowledgeRecord,
} from "../lib/api";
import { sourceDisplayName } from "./sourceMeta";

export type OverlayView =
  | "capture"
  | "search-initial"
  | "search-results"
  | "detail";

export interface OverlayEntry {
  initialView: OverlayView;
  initialQuery?: string;
  initialNoteId?: string;
  runtime: boolean;
}

export interface DetailKnowledge {
  records: StructuredKnowledgeRecord[];
  pathTitles: string[];
}

const shortTimeFormatter = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

const shortDateFormatter = new Intl.DateTimeFormat("zh-CN", {
  month: "2-digit",
  day: "2-digit",
});

const detailDateFormatter = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

export function formatOverlayTime(value: string, now = new Date()): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  if (sameDay) return shortTimeFormatter.format(date);

  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  const isYesterday =
    date.getFullYear() === yesterday.getFullYear() &&
    date.getMonth() === yesterday.getMonth() &&
    date.getDate() === yesterday.getDate();
  return isYesterday ? "昨天" : shortDateFormatter.format(date);
}

export function formatDetailTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : detailDateFormatter.format(date);
}

export function sourceLabel(note: Note): string {
  return sourceDisplayName(note.source.app);
}

export function aiStatusLabel(note: Note): string {
  switch (note.ai_status) {
    case "queued":
      return "等待 AI 归纳";
    case "processing":
      return "AI 正在归纳";
    case "completed":
      return "AI 归纳完成";
    case "failed":
      return "AI 归纳未完成";
    default:
      return "已保存到本地";
  }
}

function indexKnowledgeNodes(nodes: KnowledgeNode[], output: Map<string, string>) {
  for (const node of nodes) {
    output.set(node.id, node.title);
    indexKnowledgeNodes(node.children, output);
  }
}

export function buildDetailKnowledge(
  noteId: string,
  plan: KnowledgePlan,
  records: StructuredKnowledgeRecord[],
): DetailKnowledge {
  const noteRecords = records.filter((record) => record.source_note_id === noteId);
  const titleById = new Map<string, string>();
  indexKnowledgeNodes(plan.roots, titleById);
  const pathIds = noteRecords[0]?.placement.path ?? [];
  return {
    records: noteRecords,
    pathTitles: pathIds
      .map((id) => titleById.get(id))
      .filter((title): title is string => Boolean(title)),
  };
}

export function formatStructuredValue(value: unknown): string {
  if (Array.isArray(value)) {
    if (value.length === 0) return "—";
    return value.map(formatStructuredValue).join("、");
  }
  if (value && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>);
    if (entries.length === 0) return "—";
    const summary = entries
      .slice(0, 4)
      .map(([key, nested]) => `${formatFieldName(key)}：${formatStructuredValue(nested)}`)
      .join("；");
    return entries.length > 4 ? `${summary}；…` : summary;
  }
  if (typeof value === "boolean") return value ? "是" : "否";
  return String(value ?? "—");
}

export function formatFieldName(value: string): string {
  const known: Record<string, string> = {
    function: "函数",
    fallback: "未匹配结果",
    output: "输出",
    time_range: "时间范围",
    metric: "统计指标",
    group_by: "分组字段",
    deadline_days: "期限（天）",
    required_materials: "所需材料",
  };
  return known[value] ?? value.replaceAll("_", " ");
}
