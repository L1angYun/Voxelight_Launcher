// SPDX-License-Identifier: GPL-3.0-only
//
// The first painted frame must already be the last resolved theme: the app
// cannot wait for bootstrap or the system-appearance IPC. `index.html` runs the
// same lookup inline before the module script, so the key and the accepted
// values here mirror that snippet. Every storage access is wrapped: a locked
// profile falls back to the system preference instead of breaking the boot.
export const RESOLVED_THEME_STORAGE_KEY = "vx:resolved-theme";

export type ResolvedTheme = "light" | "dark";

function safeStorage(): Storage | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) return window.localStorage;
  } catch {
    // A locked-down WebView can throw on the property access itself.
  }
  try {
    if (typeof localStorage !== "undefined" && localStorage) return localStorage;
  } catch {
    // Same as above for the global shorthand.
  }
  return null;
}

export function isResolvedTheme(value: unknown): value is ResolvedTheme {
  return value === "light" || value === "dark";
}

export function readStoredTheme(storage: Storage | null = safeStorage()): ResolvedTheme | null {
  try {
    const value = storage?.getItem(RESOLVED_THEME_STORAGE_KEY);
    return isResolvedTheme(value) ? value : null;
  } catch {
    return null;
  }
}

export function prefersLightTheme(): boolean {
  try {
    const media = window.matchMedia?.("(prefers-color-scheme: light)");
    return Boolean(media?.matches);
  } catch {
    return false;
  }
}

/**
 * The inline boot value already on `<html>` is the next source after storage;
 * it is the fallback to `prefers-color-scheme` the inline script chose. The
 * media query is the last resort for a server/test render with no boot value.
 */
export function resolveEarlyTheme(options: {
  stored?: ResolvedTheme | null;
  current?: string;
  prefersLight?: boolean;
} = {}): ResolvedTheme {
  const stored = options.stored === undefined ? readStoredTheme() : options.stored;
  if (isResolvedTheme(stored)) return stored;
  if (isResolvedTheme(options.current)) return options.current;
  const prefersLight = options.prefersLight ?? prefersLightTheme();
  return prefersLight ? "light" : "dark";
}

/** Called from the layout effect that writes `data-theme`, so it follows every resolved change. */
export function persistResolvedTheme(theme: ResolvedTheme, storage: Storage | null = safeStorage()): void {
  if (!storage) return;
  try {
    if (storage.getItem(RESOLVED_THEME_STORAGE_KEY) === theme) return;
  } catch {
    // An unreadable entry is no reason to skip the write below.
  }
  try {
    storage.setItem(RESOLVED_THEME_STORAGE_KEY, theme);
  } catch {
    // Private mode, quota or a disabled storage area: the next boot falls back.
  }
}
