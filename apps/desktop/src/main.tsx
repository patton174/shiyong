import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import {
  getGeneralConfiguration,
  onGeneralSettingsUpdated,
} from "./lib/api";
import { applyCachedGeneralAppearance } from "./lib/theme";
import type { OverlayEntry, OverlayView } from "./overlay/overlayTypes";
import "./styles.css";

applyCachedGeneralAppearance();

if (!("__TAURI_INTERNALS__" in window)) {
  document.title = "拾用 · 本地界面预览";
  document.documentElement.dataset.shiyongPreview = "true";
}

async function synchronizeGeneralAppearance() {
  try {
    await onGeneralSettingsUpdated(() => undefined);
  } catch {
    // A cached appearance is enough to keep startup usable if events are unavailable.
  }

  try {
    await getGeneralConfiguration();
  } catch {
    // Keep the cached appearance when the persisted configuration cannot be read.
  }
}

void synchronizeGeneralAppearance();

const overlayViews = new Set<OverlayView>([
  "capture",
  "search-initial",
  "search-results",
  "detail",
]);

function parseOverlayView(value: string | null): OverlayView | null {
  if (!value) return null;
  if (value === "search") return "search-initial";
  return overlayViews.has(value as OverlayView) ? (value as OverlayView) : null;
}

async function resolveOverlayEntry(): Promise<OverlayEntry | null> {
  const params = new URLSearchParams(window.location.search);
  const requestedView = parseOverlayView(params.get("overlay") ?? params.get("state"));
  const runtime = "__TAURI_INTERNALS__" in window;
  let windowLabel: string | null = null;
  if (runtime) {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      windowLabel = getCurrentWindow().label;
    } catch {
      windowLabel = null;
    }
  }

  const isOverlaySurface =
    params.get("surface") === "overlay" || windowLabel === "overlay" || requestedView !== null;
  if (!isOverlaySurface) return null;

  return {
    initialView: requestedView ?? "search-initial",
    initialQuery: params.get("q") ?? undefined,
    initialNoteId: params.get("note") ?? undefined,
    runtime,
  };
}

async function bootstrap() {
  const root = createRoot(document.getElementById("root")!);
  const overlayEntry = await resolveOverlayEntry();
  if (overlayEntry) {
    const { OverlayApp } = await import("./overlay/OverlayApp");
    root.render(
      <StrictMode>
        <OverlayApp {...overlayEntry} />
      </StrictMode>,
    );
    return;
  }

  const { App } = await import("./App");
  root.render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

void bootstrap();
