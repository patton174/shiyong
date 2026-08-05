import {
  AppWindow,
  Code2,
  Database,
  FileSpreadsheet,
  FileText,
  Globe2,
  MessageCircleMore,
  PencilLine,
  type LucideIcon,
} from "lucide-react";

export type SourceAppKind =
  | "wecom"
  | "browser"
  | "excel"
  | "word"
  | "database"
  | "developer"
  | "manual"
  | "unknown";

export interface SourceAppMeta {
  key: SourceAppKind;
  label: string;
  icon: LucideIcon;
}

const MANUAL_SOURCE: SourceAppMeta = {
  key: "manual",
  label: "手动记录",
  icon: PencilLine,
};

function normalizedSource(value: string | null | undefined): string {
  return (value ?? "")
    .trim()
    .toLocaleLowerCase()
    .replace(/\.exe$/u, "")
    .replace(/[\s_-]+/gu, "");
}

function unknownLabel(value: string): string {
  const trimmed = value.trim().replace(/\.exe$/iu, "");
  return trimmed || MANUAL_SOURCE.label;
}

export function getSourceAppMeta(value: string | null | undefined): SourceAppMeta {
  const normalized = normalizedSource(value);
  if (!normalized) return MANUAL_SOURCE;

  if (
    normalized.includes("wxwork") ||
    normalized.includes("wecom") ||
    normalized.includes("企业微信")
  ) {
    return { key: "wecom", label: "企业微信", icon: MessageCircleMore };
  }
  if (
    normalized.includes("chrome") ||
    normalized.includes("msedge") ||
    normalized.includes("edge") ||
    normalized.includes("firefox") ||
    normalized.includes("browser")
  ) {
    return { key: "browser", label: "浏览器", icon: Globe2 };
  }
  if (normalized.includes("excel") || normalized === "xl") {
    return { key: "excel", label: "Excel", icon: FileSpreadsheet };
  }
  if (normalized.includes("winword") || normalized === "word" || normalized.includes("wpswriter")) {
    return { key: "word", label: "Word", icon: FileText };
  }
  if (
    normalized.includes("datagrip") ||
    normalized.includes("dbeaver") ||
    normalized.includes("sql") ||
    normalized.includes("mysql")
  ) {
    return { key: "database", label: "数据库工具", icon: Database };
  }
  if (
    normalized.includes("code") ||
    normalized.includes("devenv") ||
    normalized.includes("idea") ||
    normalized.includes("studio") ||
    normalized.includes("jetbrains")
  ) {
    return { key: "developer", label: "开发工具", icon: Code2 };
  }

  return { key: "unknown", label: unknownLabel(value ?? ""), icon: AppWindow };
}

export function sourceDisplayName(value: string | null | undefined): string {
  return getSourceAppMeta(value).label;
}

export function sourceValueForStorage(value: string | null | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed ? getSourceAppMeta(trimmed).label : undefined;
}
