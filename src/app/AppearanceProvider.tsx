import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { flushSync } from "react-dom";
import type { Config, EffectsLevel, SystemAppearance } from "../lib/launcher";
import { buildAccentScale, DEFAULT_ACCENT, type AccentScale } from "../design/accent";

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
  transitionTheme: (apply: () => void, origin?: { x: number; y: number }) => void;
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

export function AppearanceProvider({
  config,
  systemAppearance = defaultSystemAppearance,
  resolved = true,
  children,
}: {
  config: Config;
  systemAppearance?: SystemAppearance;
  resolved?: boolean;
  children?: ReactNode;
}) {
  const systemLight = useMedia("(prefers-color-scheme: light)");
  const reducedMotionMedia = useMedia("(prefers-reduced-motion: reduce)");
  const reducedTransparencyMedia = useMedia("(prefers-reduced-transparency: reduce)");
  const forcedColors = useMedia("(forced-colors: active)");
  const moreContrast = useMedia("(prefers-contrast: more)");
  const resolvedTheme = config.theme === "system" ? (systemLight ? "light" : "dark") : config.theme;
  const reducedMotion = reducedMotionMedia || !systemAppearance.animationsEnabled;
  const reducedTransparency =
    reducedTransparencyMedia || !systemAppearance.advancedEffectsEnabled;
  const highContrast = forcedColors || moreContrast;
  // "voxelight" is a legacy source from configurations written before the
  // brand accent was removed. It follows the system now instead of falling
  // back to the old green.
  const accentColor =
    config.accentSource === "custom"
      ? config.accentColor || DEFAULT_ACCENT
      : systemAppearance.accentColor || DEFAULT_ACCENT;
  const accentScale = useMemo(
    () => buildAccentScale(accentColor, resolvedTheme),
    [accentColor, resolvedTheme],
  );
  const transitionTheme = useCallback(
    (apply: () => void, origin?: { x: number; y: number }) => {
      const canAnimate =
        config.effects === "full" &&
        !reducedMotion &&
        !highContrast &&
        !reducedTransparency &&
        typeof document !== "undefined" &&
        typeof document.startViewTransition === "function";
      if (!canAnimate) {
        apply();
        return;
      }
      const root = document.documentElement;
      const vw = Math.max(1, window.innerWidth || 1280);
      const vh = Math.max(1, window.innerHeight || 720);
      const rawX = origin && Number.isFinite(origin.x) ? origin.x : vw / 2;
      const rawY = origin && Number.isFinite(origin.y) ? origin.y : vh / 2;
      const x = Math.round(rawX / 8) * 8;
      const y = Math.round(rawY / 8) * 8;
      const maxRadius = Math.ceil(Math.hypot(Math.max(x, vw - x), Math.max(y, vh - y)) / 8) * 8;
      root.style.setProperty("--vx-theme-wave-x", `${x}px`);
      root.style.setProperty("--vx-theme-wave-y", `${y}px`);
      root.style.setProperty("--vx-theme-wave-r", `${maxRadius}px`);
      const vt = document.startViewTransition(() => {
        flushSync(apply);
      });
      void Promise.resolve(vt?.finished)
        .catch(() => {})
        .finally(() => {
          root.style.removeProperty("--vx-theme-wave-x");
          root.style.removeProperty("--vx-theme-wave-y");
          root.style.removeProperty("--vx-theme-wave-r");
        });
    },
    [config.effects, highContrast, reducedMotion, reducedTransparency],
  );
  const value: AppearanceContextValue = {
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
  };

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = resolvedTheme;
    root.dataset.effects = config.effects;
    root.dataset.reducedMotion = String(reducedMotion);
    root.dataset.reducedTransparency = String(reducedTransparency);
    root.dataset.highContrast = String(highContrast);
    root.dataset.accentSource = config.accentSource;
    root.style.setProperty("--accent", accentScale.base);
    root.style.setProperty("--accent-hover", accentScale.hover);
    root.style.setProperty("--accent-active", accentScale.active);
    // Soft/border are CSS-derived from --accent and --accent-indicator in
    // tokens.css; writing them here would freeze the first theme's mix.
    root.style.setProperty("--accent-foreground", accentScale.foreground);
    root.style.setProperty("--accent-ink", accentScale.ink);
    root.style.setProperty("--accent-indicator", accentScale.indicator);
  }, [accentScale, config.accentSource, config.effects, highContrast, reducedMotion, reducedTransparency, resolvedTheme]);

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
