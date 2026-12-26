import { disposeWarmCharacterViewer } from "../visual/character/CharacterCanvas";
import { OVERLAY_MATERIAL } from "./overlayMaterial";
import { DRAWER_BANDS, INNER_MATERIAL, LIGHT_GLASS, LIGHT_SCRIM, MENU_TINT, PANEL_MATERIAL } from "./lookMaterial";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { Config, EffectsLevel, SystemAppearance } from "../lib/launcher";
import { buildAccentScale, DEFAULT_ACCENT, type AccentScale } from "../design/accent";
import { deriveAmbientPalette } from "../design/ambient";
import { modulateAmbientPalette } from "../design/daylightAmbient";
import { useDaylightAmbient } from "../design/useDaylightAmbient";
import { publishColourState, useColourSnapshot } from "../design/colourStore";
import { runThemeWaveTransition } from "../design/themeTransition";
import { resolveMotionTier } from "../design/motion";
import { persistResolvedTheme, resolveEarlyTheme } from "./earlyTheme";

export const defaultSystemAppearance: SystemAppearance = {
  accentColor: DEFAULT_ACCENT,
  animationsEnabled: true,
  advancedEffectsEnabled: true,
  locale: "en-US",
};

export interface ResolvedEffects {
  ambientMotion: boolean;
  glassMotion: boolean;
  transparency: boolean;
}

export function resolveEffects({
  effects,
  reducedMotion = false,
  reducedTransparency = false,
  highContrast = false,
}: {
  effects: EffectsLevel;
  reducedMotion?: boolean;
  reducedTransparency?: boolean;
  highContrast?: boolean;
}): ResolvedEffects {
  const transparency = !reducedTransparency && !highContrast;
  const ambientMotion = effects === "full" && !reducedMotion;
  return {
    ambientMotion,
    glassMotion: ambientMotion && transparency,
    transparency,
  };
}

export interface AppearanceContextValue {
  resolvedTheme: "dark" | "light";
  effects: EffectsLevel;
  accent: Config["accentSource"];
  accentColor: string;
  accentScale: AccentScale;
  reducedMotion: boolean;
  reducedTransparency: boolean;
  highContrast: boolean;
  systemAppearance: SystemAppearance;
  systemLocale: string;
  resolved: boolean;
  transitionTheme: (apply: () => void, origin?: { x: number; y: number }, nextTheme?: Config["theme"]) => void;
}

const AppearanceContext = createContext<AppearanceContextValue | null>(null);

function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia(query).matches
      : false,
  );
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const media = window.matchMedia(query);
    const update = () => setMatches(media.matches);
    update();
    media.addEventListener?.("change", update);
    media.addListener?.(update);
    return () => {
      media.removeEventListener?.("change", update);
      media.removeListener?.(update);
    };
  }, [query]);
  return matches;
}

/** The `@layer tokens` block the provider adopts; kept readable for the tests. */
export function accentTokenStyleText(scale: AccentScale): string {
  // Soft and border are CSS-derived in tokens.css; writing them here would
  // freeze the first theme's mix. Only the six registered roles are written.
  return `@layer tokens{:root{--accent:${scale.base};--accent-hover:${scale.hover};--accent-active:${scale.active};`
    + `--accent-foreground:${scale.foreground};--accent-ink:${scale.ink};--accent-indicator:${scale.indicator};}}`;
}

let lastAccentStyleText = "";

/** Test/debug access to the last constructed token text (no computed styles). */
export function getAccentTokenStyleText(): string {
  return lastAccentStyleText;
}

export function AppearanceProvider({
  config,
  systemAppearance = defaultSystemAppearance,
  resolved = true,
  bootstrapped = true,
  children,
}: {
  config: Config;
  systemAppearance?: SystemAppearance;
  resolved?: boolean;
  /** The real config (including the explicit theme) has arrived from bootstrap. */
  bootstrapped?: boolean;
  children?: ReactNode;
}) {
  const systemLight = useMedia("(prefers-color-scheme: light)");
  const reducedMotionMedia = useMedia("(prefers-reduced-motion: reduce)");
  const reducedTransparencyMedia = useMedia("(prefers-reduced-transparency: reduce)");
  const forcedColors = useMedia("(forced-colors: active)");
  const moreContrast = useMedia("(prefers-contrast: more)");
  // Until the native system-appearance answer lands, `matchMedia` can still
  // report the WebView's light default on a dark machine. The inline boot script
  // resolved the last stored theme (or prefers-color-scheme) before first paint;
  // trust that value, not a possibly stale media query, for the first frames.
  const [earlyTheme] = useState(() => resolveEarlyTheme({
    current: typeof document === "undefined" ? undefined : document.documentElement.dataset.theme,
  }));
  const themeReady = resolved && bootstrapped;
  const resolvedTheme = config.theme === "system"
    ? (themeReady ? (systemLight ? "light" : "dark") : earlyTheme)
    : config.theme;
  const reducedMotion = reducedMotionMedia || !systemAppearance.animationsEnabled;
  const reducedTransparency =
    reducedTransparencyMedia || !systemAppearance.advancedEffectsEnabled;
  const highContrast = forcedColors || moreContrast;
  useEffect(() => {
    if (config.effects === "lite") disposeWarmCharacterViewer();
  }, [config.effects]);

  const { tier } = resolveMotionTier({ effects: config.effects, reducedMotion, reducedTransparency, highContrast });
  // "voxelight" is a legacy source from configurations written before the
  // brand accent was removed. It follows the system now instead of falling
  // back to the old green.
  const accentColor =
    config.accentSource === "custom"
      ? config.accentColor || DEFAULT_ACCENT
      : systemAppearance.accentColor || DEFAULT_ACCENT;

  const colourSnapshot = useColourSnapshot();
  const ambientBackdrop = colourSnapshot.ambientBackdrop;
  const accentScale = useMemo(
    () => buildAccentScale(accentColor, resolvedTheme, {
      contrast: highContrast ? "more" : "normal",
      ambientBackdrop,
    }),
    [accentColor, resolvedTheme, highContrast, ambientBackdrop],
  );

  const daylight = useDaylightAmbient(config.ambientLightEnabled ?? true);
  const ambientPalette = useMemo(() => {
    const base = deriveAmbientPalette(accentColor, resolvedTheme);
    if (!daylight.enabled) return base;
    return modulateAmbientPalette(base, { theme: resolvedTheme, daylight: daylight.phase, at: daylight.at });
  }, [accentColor, resolvedTheme, daylight.enabled, daylight.phase, daylight.at]);

  const transitionTheme = useCallback(
    (apply: () => void, origin?: { x: number; y: number }, nextTheme?: Config["theme"]) => {
      runThemeWaveTransition({
        apply,
        origin,
        enabled: tier === "full",
        // The resolved target, not the stored setting: "follow system" while
        // the system is already dark is not a light↔dark change and must not
        // start a view transition at all.
        nextTheme: nextTheme === undefined
          ? undefined
          : nextTheme === "system"
            ? (systemLight ? "light" : "dark")
            : nextTheme,
      });
    },
    [systemLight, tier],
  );

  const value: AppearanceContextValue = useMemo(() => ({
    resolvedTheme,
    effects: config.effects,
    accent: config.accentSource,
    accentColor,
    accentScale,
    reducedMotion,
    reducedTransparency,
    highContrast,
    systemAppearance,
    systemLocale: systemAppearance.locale,
    resolved,
    transitionTheme,
  }), [
    resolvedTheme,
    config.effects,
    config.accentSource,
    accentColor,
    accentScale,
    reducedMotion,
    reducedTransparency,
    highContrast,
    systemAppearance,
    resolved,
    transitionTheme,
  ]);

  // One colour event: the provider publishes the scale and field; canvas
  // painters, the world palette and later packages sample it. The ambient
  // layer measures the brightest composite and writes it back, so this effect
  // can publish twice on a mount without starting a second blend.
  useLayoutEffect(() => {
    publishColourState({
      scale: accentScale,
      ambientPalette,
      theme: resolvedTheme,
      forcedColors,
      contrast: highContrast ? "more" : "normal",
      ambientBackdrop,
      now: typeof performance !== "undefined" ? performance.now() : 0,
    });
  }, [accentScale, ambientPalette, resolvedTheme, forcedColors, highContrast, ambientBackdrop]);

  useLayoutEffect(() => {
    const root = document.documentElement;
    const setData = (key: keyof DOMStringMap, value: string) => {
      if (root.dataset[key] !== value) root.dataset[key] = value;
    };
    setData("theme", resolvedTheme);
    // Do not poison the next boot with the pre-bootstrap fallback: only a theme
    // resolved against the real config is worth remembering.
    if (bootstrapped && resolved) persistResolvedTheme(resolvedTheme);
    setData("overlayMaterial", OVERLAY_MATERIAL);
    setData("lightGlass", LIGHT_GLASS);
    setData("panelMaterial", PANEL_MATERIAL);
    setData("innerMaterial", INNER_MATERIAL);
    setData("drawerBands", DRAWER_BANDS);
    setData("lightScrim", LIGHT_SCRIM);
    setData("menuTint", MENU_TINT);
    setData("effects", config.effects);
    setData("reducedMotion", String(reducedMotion));
    setData("reducedTransparency", String(reducedTransparency));
    setData("highContrast", String(highContrast));
    setData("motionTier", tier);
    setData("accentSource", config.accentSource);
  }, [bootstrapped, config.accentSource, config.effects, highContrast, reducedMotion, reducedTransparency, resolved, resolvedTheme, tier]);

  // The accent tokens go into a constructed `@layer tokens` stylesheet instead
  // of the root's inline style. Inline styles outrank every layer, which used
  // to defeat the overrides layer's forced-colours and high-contrast rules.
  // Environments without constructable stylesheets (jsdom) get one managed
  // <style data-vx-accent> with the same text.
  const sheetRef = useRef<CSSStyleSheet | null>(null);
  const styleRef = useRef<HTMLStyleElement | null>(null);
  const lastCssRef = useRef<string | null>(null);
  useLayoutEffect(() => {
    const css = accentTokenStyleText(accentScale);
    lastAccentStyleText = css;
    const canConstruct =
      typeof CSSStyleSheet !== "undefined"
      && typeof CSSStyleSheet.prototype.replaceSync === "function"
      && typeof document !== "undefined"
      && "adoptedStyleSheets" in document;
    if (canConstruct) {
      if (!sheetRef.current) {
        const sheet = new CSSStyleSheet();
        sheetRef.current = sheet;
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      }
      if (lastCssRef.current !== css) {
        lastCssRef.current = css;
        sheetRef.current.replaceSync(css);
      }
    } else if (typeof document !== "undefined") {
      if (!styleRef.current) {
        const style = document.createElement("style");
        style.dataset.vxAccent = "";
        document.head.append(style);
        styleRef.current = style;
      }
      if (lastCssRef.current !== css) {
        lastCssRef.current = css;
        styleRef.current.textContent = css;
      }
    }
    // The sheet changes no attribute, so canvas painters that read the accent
    // once (the lattice cursor) watch this mark for a new one.
    if (typeof document !== "undefined") document.documentElement.dataset.accent = accentScale.base;
  }, [accentScale]);

  useEffect(() => () => {
    const sheet = sheetRef.current;
    if (sheet && typeof document !== "undefined" && "adoptedStyleSheets" in document) {
      document.adoptedStyleSheets = document.adoptedStyleSheets.filter((entry) => entry !== sheet);
    }
    styleRef.current?.remove();
    sheetRef.current = null;
    styleRef.current = null;
  }, []);

  // --dpr feeds the DPR-snapped lattice pitches in tokens.css. It is written once, then
  // again only when the window moves to a display of another scale: a query for the
  // current resolution stops matching then, and the listener moves to the new one.
  useLayoutEffect(() => {
    const root = document.documentElement;
    let media: MediaQueryList | undefined;
    const update = () => {
      media?.removeEventListener?.("change", update);
      const dpr = window.devicePixelRatio || 1;
      root.style.setProperty("--dpr", String(dpr));
      media = window.matchMedia?.(`(resolution: ${dpr}dppx)`);
      media?.addEventListener?.("change", update);
    };
    update();
    return () => media?.removeEventListener?.("change", update);
  }, []);

  // The reading veil and the deep reading palette are constants of this
  // package; the layer reads them from the ambient module.

  return <AppearanceContext.Provider value={value}>{children}</AppearanceContext.Provider>;
}

export function useAppearance(): AppearanceContextValue {
  const value = useContext(AppearanceContext);
  if (!value) throw new Error("useAppearance must be used inside AppearanceProvider");
  return value;
}

export function useOptionalAppearance(): AppearanceContextValue | null {
  return useContext(AppearanceContext);
}
