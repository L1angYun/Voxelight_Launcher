// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppearanceProvider, getAccentTokenStyleText, resolveEffects, useAppearance } from "./AppearanceProvider";
import { defaults, type Config, type SystemAppearance } from "../lib/launcher";
import type { AppearanceContextValue } from "./AppearanceProvider";
import { buildAccentScale, contrast, DEFAULT_ACCENT } from "../design/accent";
import { getColourSnapshot, resetColourStoreForTests } from "../design/colourStore";
import { RESOLVED_THEME_STORAGE_KEY } from "./earlyTheme";

const releaseViewer = vi.hoisted(() => vi.fn());
vi.mock("../visual/character/CharacterCanvas", () => ({ disposeWarmCharacterViewer: releaseViewer }));

let root: Root;
let container: HTMLDivElement;
let current: AppearanceContextValue;
let mediaMatches: Record<string, boolean>;
let mediaListeners: Map<string, Set<() => void>>;

/** The accent tokens live in a constructed @layer tokens sheet (or the jsdom style fallback). */
function accentToken(name: string): string {
  const style = document.querySelector<HTMLStyleElement>("style[data-vx-accent]");
  const text = style?.textContent ?? getAccentTokenStyleText();
  const marker = `${name}:`;
  const start = text.indexOf(marker);
  if (start < 0) return "";
  const end = text.indexOf(";", start);
  return text.slice(start + marker.length, end < 0 ? undefined : end);
}

function accentStyleText(): string {
  const style = document.querySelector<HTMLStyleElement>("style[data-vx-accent]");
  return style?.textContent ?? getAccentTokenStyleText();
}

function Harness() {
  current = useAppearance();
  return null;
}

function render(config: Config, system: SystemAppearance, resolved = true, bootstrapped = true) {
  act(() => {
    root.render(
      createElement(
        AppearanceProvider,
        { config, systemAppearance: system, resolved, bootstrapped },
        createElement(Harness),
      ),
    );
  });
}

function setSystemLight(light: boolean) {
  act(() => {
    mediaMatches["(prefers-color-scheme: light)"] = light;
    mediaListeners.get("(prefers-color-scheme: light)")?.forEach((listener) => listener());
  });
}

const systemAppearance: SystemAppearance = {
  accentColor: "#123456",
  animationsEnabled: true,
  advancedEffectsEnabled: true,
  locale: "en-US",
};

/** The node test environment has no Web Storage: a memory Storage, as in daylightAmbient.test.ts. */
function createMemoryStorage(): Storage {
  const store = new Map<string, string>();
  return {
    get length() { return store.size; },
    clear() { store.clear(); },
    getItem(key: string) { return store.has(key) ? store.get(key)! : null; },
    key(index: number) { return Array.from(store.keys())[index] ?? null; },
    removeItem(key: string) { store.delete(key); },
    setItem(key: string, value: string) { store.set(key, String(value)); },
  };
}
const memoryStorage = createMemoryStorage();

beforeEach(() => {
  vi.stubGlobal("localStorage", memoryStorage);
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetColourStoreForTests();
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
  delete document.documentElement.dataset.themeWave;
  mediaMatches = { "(prefers-color-scheme: light)": true };
  mediaListeners = new Map();
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn((query: string) => {
      if (!mediaListeners.has(query)) mediaListeners.set(query, new Set());
      return {
        get matches() { return Boolean(mediaMatches[query]); },
        media: query,
        addEventListener: (_event: string, listener: () => void) => mediaListeners.get(query)!.add(listener),
        removeEventListener: (_event: string, listener: () => void) => mediaListeners.get(query)!.delete(listener),
        addListener: (listener: () => void) => mediaListeners.get(query)!.add(listener),
        removeListener: (listener: () => void) => mediaListeners.get(query)!.delete(listener),
      };
    }),
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  current = undefined as unknown as AppearanceContextValue;
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("appearance and accessibility preferences", () => {
  it("publishes a contrast-safe light indicator and restores the base indicator with the system theme", () => {
    render({ ...defaults, theme: "system", accentSource: "system" }, { ...systemAppearance, accentColor: DEFAULT_ACCENT });
    const lightIndicator = accentToken("--accent-indicator");
    expect(lightIndicator).toMatch(/^#[0-9a-f]{6}$/);
    expect(accentToken("--accent")).toBe(buildAccentScale(DEFAULT_ACCENT, "light").base);
    for (const surface of ["#f3f1eb", "#fcfaf6", "#ffffff"])
      expect(contrast(lightIndicator, surface)).toBeGreaterThanOrEqual(3);
    setSystemLight(false);
    expect(accentToken("--accent-indicator")).toMatch(/^#[0-9a-f]{6}$/);
    for (const surface of ["#07080b", "#0e1013", "#131417", "#22252b", "#2f3033"])
      expect(contrast(accentToken("--accent-indicator"), surface)).toBeGreaterThanOrEqual(3);
    setSystemLight(true);
    expect(accentToken("--accent-indicator")).toBe(lightIndicator);
  });

  it("keeps the primary fill and foreground readable and leaves soft/border to CSS", () => {
    render({ ...defaults, theme: "dark", accentSource: "system" }, systemAppearance);
    const foreground = accentToken("--accent-foreground");
    for (const role of ["--accent", "--accent-hover", "--accent-active"])
      expect(contrast(accentToken(role), foreground), role).toBeGreaterThanOrEqual(4.5);
    // Soft/border stay derived in tokens.css; the constructed sheet must not
    // freeze them, and the root's inline style must not carry the accent at all.
    expect(accentStyleText()).not.toContain("--accent-soft");
    expect(accentStyleText()).not.toContain("--accent-border");
    expect(document.documentElement.style.getPropertyValue("--accent")).toBe("");
  });

  it("falls back to Windows' default blue when the system accent is unavailable", () => {
    render({ ...defaults, accentSource: "system", accentColor: "#123456" }, { ...systemAppearance, accentColor: "" });
    expect(current.accentColor).toBe(DEFAULT_ACCENT);
    expect(accentToken("--accent")).toBe(buildAccentScale(DEFAULT_ACCENT, "light").base);
  });

  // Canvas painters read the accent once and watch the root for changes; the
  // tokens sheet itself changes no attribute, so the root names each accent.
  it("marks the root with each accent it writes, including a system accent that arrives late", () => {
    render({ ...defaults, accentSource: "system", accentColor: "#0078d4" }, { ...systemAppearance, accentColor: "" });
    expect(document.documentElement.dataset.accent).toBe(accentToken("--accent"));
    render({ ...defaults, accentSource: "system", accentColor: "#0078d4" }, { ...systemAppearance, accentColor: "#f091a0" });
    expect(accentToken("--accent")).not.toBe(buildAccentScale(DEFAULT_ACCENT, "light").base);
    expect(document.documentElement.dataset.accent).toBe(accentToken("--accent"));
  });

  it("resolves the retired voxelight source through the system accent instead of the old green", () => {
    render({ ...defaults, accentSource: "voxelight", accentColor: "#123457" }, { ...systemAppearance, accentColor: "#123456" });
    expect(current.accentColor).toBe("#123456");
    expect(accentToken("--accent")).toBe("#123456");
  });

  it("follows the current system theme with an untouched default configuration", () => {
    render({ ...defaults }, systemAppearance);
    expect(current.resolvedTheme).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    setSystemLight(false);
    expect(current.resolvedTheme).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("uses the stored early theme until settings arrive and records every resolved change", () => {
    window.localStorage.setItem(RESOLVED_THEME_STORAGE_KEY, "dark");
    // The WebView media query still says light and the system-appearance IPC may
    // already have returned; the real config/bootstrap has not. The latest
    // resolved theme still owns the first frames.
    render({ ...defaults, theme: "system" }, systemAppearance, true, false);
    expect(current.resolvedTheme).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(RESOLVED_THEME_STORAGE_KEY)).toBe("dark");

    render({ ...defaults, theme: "system" }, systemAppearance, true, true);
    expect(current.resolvedTheme).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(window.localStorage.getItem(RESOLVED_THEME_STORAGE_KEY)).toBe("light");

    render({ ...defaults, theme: "dark" }, systemAppearance, true, true);
    expect(current.resolvedTheme).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(RESOLVED_THEME_STORAGE_KEY)).toBe("dark");
  });

  it("updates a system theme in both directions without remounting", () => {
    render({ ...defaults, theme: "system" }, systemAppearance);
    setSystemLight(false);
    expect(current.resolvedTheme).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    setSystemLight(true);
    expect(current.resolvedTheme).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it.each(["dark", "light"] as const)("preserves an explicit %s preference when the system changes", (theme) => {
    render({ ...defaults, theme }, systemAppearance);
    setSystemLight(false);
    expect(current.resolvedTheme).toBe(theme);
    expect(document.documentElement.dataset.theme).toBe(theme);
    setSystemLight(true);
    expect(current.resolvedTheme).toBe(theme);
    expect(document.documentElement.dataset.theme).toBe(theme);
  });

  it("gives reduced motion and transparency priority over full effects", () => {
    expect(resolveEffects({ effects: "full", reducedMotion: true }).ambientMotion).toBe(false);
    expect(resolveEffects({ effects: "full", reducedTransparency: true }).transparency).toBe(false);
    expect(resolveEffects({ effects: "lite", reducedMotion: false }).ambientMotion).toBe(false);
    expect(resolveEffects({ effects: "full", reducedMotion: false }).ambientMotion).toBe(true);
  });

  it("releases a parked Aurora viewer on entering Lite with no character mounted", () => {
    render({ ...defaults, effects: "full" }, systemAppearance);
    releaseViewer.mockClear();
    render({ ...defaults, effects: "lite" }, systemAppearance);
    expect(releaseViewer).toHaveBeenCalledOnce();
  });

  it("writes the one motion tier the CSS keys off on <html> and follows live preference changes", () => {
    const root = document.documentElement;
    const full: Config = { ...defaults, theme: "dark", effects: "full" };
    render(full, systemAppearance);
    expect(root.dataset.motionTier).toBe("full");
    render({ ...full, effects: "lite" }, systemAppearance);
    expect(root.dataset.motionTier).toBe("fade");
    render(full, { ...systemAppearance, advancedEffectsEnabled: false });
    expect(root.dataset.motionTier).toBe("fade");
    render(full, { ...systemAppearance, animationsEnabled: false });
    expect(root.dataset.motionTier).toBe("none");
    render(full, systemAppearance);
    expect(root.dataset.motionTier).toBe("full");
    for (const query of ["(prefers-contrast: more)", "(prefers-reduced-motion: reduce)"]) {
      act(() => {
        mediaMatches[query] = true;
        mediaListeners.get(query)?.forEach((listener) => listener());
      });
      expect(root.dataset.motionTier, query).toBe("none");
      act(() => {
        mediaMatches[query] = false;
        mediaListeners.get(query)?.forEach((listener) => listener());
      });
      expect(root.dataset.motionTier, query).toBe("full");
    }
  });

  it("publishes one colour event with the derived field and resolves forced colours to the system palette", () => {
    render({ ...defaults, theme: "dark", accentSource: "custom", accentColor: "#1661ab" }, systemAppearance);
    const snapshot = getColourSnapshot();
    expect(snapshot.published).toBe(true);
    expect(snapshot.theme).toBe("dark");
    expect(snapshot.ambientPalette).toHaveLength(4);
    expect(snapshot.ambientPalette[0]).toMatch(/^#[0-9a-f]{6}$/);
    expect(snapshot.scale.base).toBe(buildAccentScale("#1661ab", "dark").base);

    act(() => {
      mediaMatches["(forced-colors: active)"] = true;
      mediaListeners.get("(forced-colors: active)")?.forEach((listener) => listener());
    });
    const forced = getColourSnapshot();
    expect(forced.forcedColors).toBe(true);
    expect(forced.scale.base).toBe("Highlight");
    expect(forced.scale.ink).toBe("CanvasText");
    expect(forced.scale.foreground).toBe("CanvasText");
    expect(forced.ambientPalette).toEqual(["Canvas", "Canvas", "Canvas", "Canvas"]);

    act(() => {
      mediaMatches["(forced-colors: active)"] = false;
      mediaListeners.get("(forced-colors: active)")?.forEach((listener) => listener());
    });
    expect(getColourSnapshot().forcedColors).toBe(false);
    expect(getColourSnapshot().scale.base).toBe(buildAccentScale("#1661ab", "dark").base);
  });

  it("writes --dpr once and again only when the display scale changes (DL-01)", () => {
    const html = document.documentElement;
    const original = Object.getOwnPropertyDescriptor(window, "devicePixelRatio");
    let ratio = 1.25;
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, get: () => ratio });
    const setProperty = vi.spyOn(html.style, "setProperty");
    const dprWrites = () => setProperty.mock.calls.filter(([name]) => name === "--dpr").map(([, value]) => value);
    try {
      render({ ...defaults, theme: "dark" }, systemAppearance);
      expect(html.style.getPropertyValue("--dpr")).toBe("1.25");
      expect(mediaListeners.get("(resolution: 1.25dppx)")?.size).toBe(1);
      // A re-render (theme, accent, effects) does not write it again.
      render({ ...defaults, theme: "light" }, systemAppearance);
      expect(dprWrites()).toEqual(["1.25"]);

      // Moving to a 150% display: the 1.25dppx query stops matching and the listener moves on.
      ratio = 1.5;
      act(() => { [...mediaListeners.get("(resolution: 1.25dppx)")!].forEach((listener) => listener()); });
      expect(html.style.getPropertyValue("--dpr")).toBe("1.5");
      expect(dprWrites()).toEqual(["1.25", "1.5"]);
      expect(mediaListeners.get("(resolution: 1.25dppx)")?.size).toBe(0);
      expect(mediaListeners.get("(resolution: 1.5dppx)")?.size).toBe(1);
    } finally {
      if (original) Object.defineProperty(window, "devicePixelRatio", original);
      else delete (window as { devicePixelRatio?: number }).devicePixelRatio;
      html.style.removeProperty("--dpr");
    }
  });

  it("resolves system theme, system accent, and native accessibility flags", () => {
    const config: Config = {
      ...defaults,
      theme: "system",
      accentSource: "system",
      effects: "full",
    };
    render(config, {
      accentColor: "#123456",
      animationsEnabled: false,
      advancedEffectsEnabled: false,
      locale: "en-US",
    });
    expect(current.resolvedTheme).toBe("light");
    expect(current.accent).toBe("system");
    expect(current.accentColor).toBe("#123456");
    expect(current.reducedMotion).toBe(true);
    expect(current.reducedTransparency).toBe(true);
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it("runs a quantized 8px View Transition wave on manual theme switch in full mode and cleans CSS vars", async () => {
    const startViewTransition = vi.fn((cb: () => void) => {
      cb();
      return {
        finished: Promise.resolve(),
        ready: Promise.resolve(),
        updateCallbackDone: Promise.resolve(),
        skipTransition: vi.fn(),
      };
    });
    const orig = Object.getOwnPropertyDescriptor(document, "startViewTransition");
    Object.defineProperty(document, "startViewTransition", { value: startViewTransition, configurable: true });
    try {
      render(
        { ...defaults, theme: "dark", effects: "full" },
        { accentColor: "#2563eb", animationsEnabled: true, advancedEffectsEnabled: true, locale: "zh-CN" },
      );
      const apply = vi.fn();
      let setX = "";
      let setY = "";
      let setR = "";
      await act(async () => {
        current.transitionTheme(apply, { x: 123, y: 45 });
        setX = document.documentElement.style.getPropertyValue("--vx-theme-wave-x");
        setY = document.documentElement.style.getPropertyValue("--vx-theme-wave-y");
        setR = document.documentElement.style.getPropertyValue("--vx-theme-wave-r");
        await Promise.resolve();
      });
      expect(startViewTransition).toHaveBeenCalledTimes(1);
      expect(apply).toHaveBeenCalledTimes(1);
      expect(setX).toBe("120px");
      expect(setY).toBe("48px");
      expect(Number.parseInt(setR, 10) % 8).toBe(0);
      expect(document.documentElement.style.getPropertyValue("--vx-theme-wave-x")).toBe("");
      expect(document.documentElement.style.getPropertyValue("--vx-theme-wave-y")).toBe("");
      expect(document.documentElement.style.getPropertyValue("--vx-theme-wave-r")).toBe("");
    } finally {
      if (orig) {
        Object.defineProperty(document, "startViewTransition", orig);
      } else {
        delete (document as { startViewTransition?: unknown }).startViewTransition;
      }
    }
  });

  it("starts the wave only when the resolved target really changes the theme", () => {
    const startViewTransition = vi.fn((cb: () => void) => {
      cb();
      return {
        finished: Promise.resolve(),
        ready: Promise.resolve(),
        updateCallbackDone: Promise.resolve(),
        skipTransition: vi.fn(),
      };
    });
    const orig = Object.getOwnPropertyDescriptor(document, "startViewTransition");
    Object.defineProperty(document, "startViewTransition", { value: startViewTransition, configurable: true });
    try {
      render(
        { ...defaults, theme: "system", effects: "full" },
        { accentColor: "#2563eb", animationsEnabled: true, advancedEffectsEnabled: true, locale: "en-US" },
      );
      // The system resolves to light; choosing an explicit light is not a
      // light↔dark change.
      act(() => current.transitionTheme(() => {}, { x: 40, y: 40 }, "light"));
      expect(startViewTransition).not.toHaveBeenCalled();
      // "Follow system" while the system is already light is also a no-op.
      act(() => current.transitionTheme(() => {}, { x: 40, y: 40 }, "system"));
      expect(startViewTransition).not.toHaveBeenCalled();
      act(() => current.transitionTheme(() => {}, { x: 40, y: 40 }, "dark"));
      expect(startViewTransition).toHaveBeenCalledTimes(1);
    } finally {
      if (orig) Object.defineProperty(document, "startViewTransition", orig);
      else delete (document as { startViewTransition?: unknown }).startViewTransition;
    }
  });

  it("skips View Transition wave in lite, reducedMotion, reducedTransparency, highContrast, and automatic OS theme switches", () => {
    const startViewTransition = vi.fn(() => {
      throw new Error("startViewTransition should not be called");
    });
    const orig = Object.getOwnPropertyDescriptor(document, "startViewTransition");
    Object.defineProperty(document, "startViewTransition", { value: startViewTransition, configurable: true });
    try {
      const cases = [
        {
          config: { ...defaults, theme: "dark" as const, effects: "lite" as const },
          system: { accentColor: "#2563eb", animationsEnabled: true, advancedEffectsEnabled: true, locale: "zh-CN" },
          forcedColors: false,
        },
        {
          config: { ...defaults, theme: "dark" as const, effects: "full" as const },
          system: { accentColor: "#2563eb", animationsEnabled: false, advancedEffectsEnabled: true, locale: "zh-CN" },
          forcedColors: false,
        },
        {
          config: { ...defaults, theme: "dark" as const, effects: "full" as const },
          system: { accentColor: "#2563eb", animationsEnabled: true, advancedEffectsEnabled: false, locale: "zh-CN" },
          forcedColors: false,
        },
        {
          config: { ...defaults, theme: "dark" as const, effects: "full" as const },
          system: { accentColor: "#2563eb", animationsEnabled: true, advancedEffectsEnabled: true, locale: "zh-CN" },
          forcedColors: true,
        },
      ];
      for (const tc of cases) {
        render(tc.config, tc.system);
        act(() => {
          mediaMatches["(forced-colors: active)"] = tc.forcedColors;
          mediaListeners.get("(forced-colors: active)")?.forEach((listener) => listener());
        });
        const apply = vi.fn();
        act(() => {
          current.transitionTheme(apply, { x: 100, y: 100 });
        });
        expect(apply).toHaveBeenCalledTimes(1);
        expect(startViewTransition).not.toHaveBeenCalled();
      }
      act(() => {
        mediaMatches["(forced-colors: active)"] = false;
        mediaListeners.get("(forced-colors: active)")?.forEach((listener) => listener());
      });
      render(
        { ...defaults, theme: "system", effects: "full" },
        { accentColor: "#2563eb", animationsEnabled: true, advancedEffectsEnabled: true, locale: "zh-CN" },
      );
      expect(current.resolvedTheme).toBe("light");
      setSystemLight(false);
      expect(current.resolvedTheme).toBe("dark");
      expect(startViewTransition).not.toHaveBeenCalled();
    } finally {
      if (orig) {
        Object.defineProperty(document, "startViewTransition", orig);
      } else {
        delete (document as { startViewTransition?: unknown }).startViewTransition;
      }
    }
  });
});
