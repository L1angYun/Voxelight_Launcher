// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  prefersLightTheme,
  persistResolvedTheme,
  readStoredTheme,
  RESOLVED_THEME_STORAGE_KEY,
  resolveEarlyTheme,
} from "./earlyTheme";

function memoryStorage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    get length() { return values.size; },
    clear() { values.clear(); },
    getItem(key: string) { return values.get(key) ?? null; },
    key(index: number) { return [...values.keys()][index] ?? null; },
    removeItem(key: string) { values.delete(key); },
    setItem(key: string, value: string) { values.set(key, String(value)); },
  };
}

function brokenStorage(): Storage {
  return {
    get length(): number { throw new Error("storage locked"); },
    clear() { throw new Error("storage locked"); },
    getItem() { throw new Error("storage locked"); },
    key() { throw new Error("storage locked"); },
    removeItem() { throw new Error("storage locked"); },
    setItem() { throw new Error("storage locked"); },
  };
}

/** The node test environment has no Web Storage: one memory Storage for the whole file. */
const testStorage = memoryStorage();

beforeEach(() => {
  vi.stubGlobal("localStorage", testStorage);
  // jsdom exposes the Storage on `window`; the bare global can be shadowed by
  // the Node webstorage getter, so tests use the same entry point as the app.
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  testStorage.clear();
});

describe("early theme resolution", () => {
  it("uses the last resolved theme before the media query, then the inline boot value, then prefers-color-scheme", () => {
    window.localStorage.setItem(RESOLVED_THEME_STORAGE_KEY, "dark");
    expect(resolveEarlyTheme({ current: "light", prefersLight: true })).toBe("dark");
    expect(resolveEarlyTheme({ stored: "dark", current: "light", prefersLight: true })).toBe("dark");
    expect(resolveEarlyTheme({ stored: "light", current: "dark", prefersLight: false })).toBe("light");
    // No stored value: the inline script already chose the current attribute.
    expect(resolveEarlyTheme({ stored: null, current: "light", prefersLight: false })).toBe("light");
    expect(resolveEarlyTheme({ stored: null, current: "dark", prefersLight: true })).toBe("dark");
    // Invalid or missing values fall back to the system preference.
    expect(resolveEarlyTheme({ stored: null, current: "sepia", prefersLight: true })).toBe("light");
    expect(resolveEarlyTheme({ stored: null, current: undefined, prefersLight: false })).toBe("dark");
  });

  it("reads only the two accepted stored values and survives a locked storage", () => {
    expect(readStoredTheme(memoryStorage({ [RESOLVED_THEME_STORAGE_KEY]: "light" }))).toBe("light");
    expect(readStoredTheme(memoryStorage({ [RESOLVED_THEME_STORAGE_KEY]: "dark" }))).toBe("dark");
    expect(readStoredTheme(memoryStorage({ [RESOLVED_THEME_STORAGE_KEY]: "sepia" }))).toBeNull();
    expect(readStoredTheme(memoryStorage())).toBeNull();
    expect(readStoredTheme(brokenStorage())).toBeNull();
  });

  it("writes every resolved theme to storage so the next first paint is already correct", () => {
    expect(window.localStorage.getItem(RESOLVED_THEME_STORAGE_KEY)).toBeNull();
    persistResolvedTheme("dark");
    expect(window.localStorage.getItem(RESOLVED_THEME_STORAGE_KEY)).toBe("dark");
    persistResolvedTheme("light");
    expect(window.localStorage.getItem(RESOLVED_THEME_STORAGE_KEY)).toBe("light");
    expect(() => persistResolvedTheme("dark", brokenStorage())).not.toThrow();
  });

  it("reads prefers-color-scheme through matchMedia", () => {
    // The app reads `window.matchMedia`; stub that entry point, not the bare
    // global that jsdom copies separately.
    const original = Object.getOwnPropertyDescriptor(window, "matchMedia");
    let mode: "light" | "dark" | "throw" = "light";
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn((query: string) => {
        if (mode === "throw") throw new Error("no media queries");
        return {
          matches: mode === "light" ? query.includes("light") : !query.includes("light"),
          media: query,
        };
      }),
    });
    try {
      expect(prefersLightTheme()).toBe(true);
      mode = "dark";
      expect(prefersLightTheme()).toBe(false);
      mode = "throw";
      expect(prefersLightTheme()).toBe(false);
    } finally {
      if (original) Object.defineProperty(window, "matchMedia", original);
      else delete (window as { matchMedia?: unknown }).matchMedia;
    }
  });
});
