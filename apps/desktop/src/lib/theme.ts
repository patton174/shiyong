export type ThemePreference = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";
export type OverlayEffect = "frosted" | "reduced" | "solid";
export type CloseBehavior = "background" | "exit";

export interface GeneralAppearanceSettings {
  theme: ThemePreference;
  overlay_effect: OverlayEffect;
  reduce_motion: boolean;
}

const APPEARANCE_CACHE_KEY = "shiyong.appearance.v1";

export const defaultGeneralAppearance: GeneralAppearanceSettings = {
  theme: "system",
  overlay_effect: "frosted",
  reduce_motion: false,
};

let currentAppearance = structuredClone(defaultGeneralAppearance);
let systemThemeQuery: MediaQueryList | null = null;
let systemThemeListener: ((event: MediaQueryListEvent) => void) | null = null;

function isThemePreference(value: unknown): value is ThemePreference {
  return value === "system" || value === "light" || value === "dark";
}

function isOverlayEffect(value: unknown): value is OverlayEffect {
  return value === "frosted" || value === "reduced" || value === "solid";
}

function normalizeAppearance(value: unknown): GeneralAppearanceSettings {
  if (!value || typeof value !== "object") {
    return structuredClone(defaultGeneralAppearance);
  }

  const candidate = value as Partial<GeneralAppearanceSettings>;
  return {
    theme: isThemePreference(candidate.theme)
      ? candidate.theme
      : defaultGeneralAppearance.theme,
    overlay_effect: isOverlayEffect(candidate.overlay_effect)
      ? candidate.overlay_effect
      : defaultGeneralAppearance.overlay_effect,
    reduce_motion:
      typeof candidate.reduce_motion === "boolean"
        ? candidate.reduce_motion
        : defaultGeneralAppearance.reduce_motion,
  };
}

function resolveTheme(preference: ThemePreference): ResolvedTheme {
  if (preference !== "system") return preference;
  return window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

function applyResolvedTheme(theme: ResolvedTheme) {
  const root = document.documentElement;
  root.dataset.theme = theme;
  root.style.colorScheme = theme;
}

function stopSystemThemeListener() {
  if (systemThemeQuery && systemThemeListener) {
    systemThemeQuery.removeEventListener("change", systemThemeListener);
  }
  systemThemeQuery = null;
  systemThemeListener = null;
}

function startSystemThemeListener() {
  stopSystemThemeListener();
  systemThemeQuery = window.matchMedia("(prefers-color-scheme: dark)");
  systemThemeListener = (event) => {
    if (currentAppearance.theme === "system") {
      applyResolvedTheme(event.matches ? "dark" : "light");
    }
  };
  systemThemeQuery.addEventListener("change", systemThemeListener);
}

export function cacheGeneralAppearance(settings: GeneralAppearanceSettings) {
  const appearance = normalizeAppearance(settings);
  try {
    localStorage.setItem(APPEARANCE_CACHE_KEY, JSON.stringify(appearance));
  } catch {
    // Applying the selected appearance does not depend on storage availability.
  }
}

export function readCachedGeneralAppearance(): GeneralAppearanceSettings {
  try {
    const stored = localStorage.getItem(APPEARANCE_CACHE_KEY);
    return stored
      ? normalizeAppearance(JSON.parse(stored))
      : structuredClone(defaultGeneralAppearance);
  } catch {
    return structuredClone(defaultGeneralAppearance);
  }
}

export function applyGeneralAppearance(
  settings: GeneralAppearanceSettings,
  options: { cache?: boolean } = {},
) {
  const appearance = normalizeAppearance(settings);
  currentAppearance = appearance;

  const root = document.documentElement;
  root.dataset.themePreference = appearance.theme;
  root.dataset.overlayEffect = appearance.overlay_effect;
  root.dataset.reduceMotion = String(appearance.reduce_motion);
  applyResolvedTheme(resolveTheme(appearance.theme));

  if (appearance.theme === "system") {
    startSystemThemeListener();
  } else {
    stopSystemThemeListener();
  }
  if (options.cache !== false) cacheGeneralAppearance(appearance);
}

export function applyCachedGeneralAppearance() {
  applyGeneralAppearance(readCachedGeneralAppearance());
}
