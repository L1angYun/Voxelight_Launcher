import { useEffect, useRef, useState, type CSSProperties } from "react";
import { DEFAULT_ACCENT } from "../../design/accent";
import {
  READING_DEEP_VEIL,
  READING_PALETTE_DEEP,
  deriveAmbientPalette,
  deriveReadingPalette,
  resolveAmbientPalette,
} from "../../design/ambient";
import { parseColor, rgbToHex, withAlpha } from "../../design/color";
import type { AmbientPalette } from "../../design/ambientPresets";
import { setAmbientBackdrop, useColourSnapshot } from "../../design/colourStore";
import type { EffectsLevel } from "../../lib/launcher";
import { getLauncherWindow } from "../../lib/window";
import { useModalPresence } from "../../app/modalPresence";
import { isThemeTransitionActive, onThemeTransitionSettled } from "../../design/themeTransition";
import {
  ambientPeakComposite,
  createAmbientController,
  focusRingBackdrop,
  notifyAmbientStateChanged,
  setActiveAmbientController,
  type AmbientController,
  type AmbientTheme,
} from "./ambientController";
import "./ambient.css";

export interface AmbientLayerProps {
  enabled?: boolean;
  theme: AmbientTheme;
  palette?: AmbientPalette;
  accentSource?: string;
  accentColor?: string;
  intensity?: number;
  effects: EffectsLevel;
  reducedMotion?: boolean;
  highContrast?: boolean;
  customBackgroundActive?: boolean;
  /** Like the world, stop drawing while a game runs; the last frame stays. */
  gameRunning?: boolean;
  /** Pause the ambient loop gently when the window is in quiet state. */
  quiet?: boolean;
}

export interface AmbientOverlayProps {
  visible: boolean;
  theme: AmbientTheme;
  palette?: AmbientPalette;
  accentSource?: string;
  accentColor?: string;
  intensity?: number;
  highContrast?: boolean;
}

interface AmbientTokens {
  ink: string;
  veil: string;
  layerOpacity: number;
  halo: string;
  shellHeight: number;
}

function sameAmbientTokens(a: AmbientTokens, b: AmbientTokens): boolean {
  return (
    a.ink === b.ink &&
    a.veil === b.veil &&
    a.layerOpacity === b.layerOpacity &&
    a.halo === b.halo &&
    a.shellHeight === b.shellHeight
  );
}

function readAmbientTokens(theme: AmbientTheme, previousShellHeight?: number): AmbientTokens {
  const fallback: AmbientTokens = {
    ink: theme === "light" ? "#f3f1eb" : "#07080b",
    veil: theme === "light" ? "rgb(0 0 0 / 0)" : "rgb(0 0 0 / .82)",
    layerOpacity: theme === "light" ? 0.85 : 0.9,
    halo: theme === "light" ? "rgb(255 255 255 / .9)" : "rgb(7 8 11 / .85)",
    shellHeight: previousShellHeight ?? 82,
  };
  if (typeof document === "undefined") return fallback;
  // During a View Transition theme switch, calling getComputedStyle() inside
  // the snapshot callback forces synchronous multi-pass layouts across the
  // whole page. Use inline root overrides + exact theme defaults instead, and
  // verify CSS tokens once the transition settles.
  if (isThemeTransitionActive()) {
    const inline = document.documentElement.style;
    const inlineOpacity = Number.parseFloat(inline.getPropertyValue("--ambient-opacity"));
    const inlineShell = Number.parseFloat(inline.getPropertyValue("--shell-height"));
    return {
      ink: inline.getPropertyValue("--world-ink").trim() || fallback.ink,
      veil: inline.getPropertyValue("--ambient-reading-veil-color").trim() || fallback.veil,
      layerOpacity: Number.isFinite(inlineOpacity) ? inlineOpacity : fallback.layerOpacity,
      halo: inline.getPropertyValue("--focus-halo-color").trim() || fallback.halo,
      shellHeight: Number.isFinite(inlineShell) ? inlineShell : fallback.shellHeight,
    };
  }
  if (typeof getComputedStyle !== "function") return fallback;
  // --shell-height lives on .vx-app, not :root; theme tokens only win once
  // <html> carries `theme`, matching readPeakAlphas.
  const themeMatches = document.documentElement.dataset.theme === theme;
  const scope = document.querySelector<HTMLElement>(".vx-app") ?? document.documentElement;
  const style = getComputedStyle(scope);
  const shellHeight = Number.parseFloat(style.getPropertyValue("--shell-height"));
  if (!themeMatches) {
    return {
      ...fallback,
      shellHeight: Number.isFinite(shellHeight) ? shellHeight : fallback.shellHeight,
    };
  }
  const layerOpacity = Number.parseFloat(style.getPropertyValue("--ambient-opacity"));
  return {
    ink: style.getPropertyValue("--world-ink").trim() || fallback.ink,
    veil: style.getPropertyValue("--ambient-reading-veil-color").trim() || fallback.veil,
    layerOpacity: Number.isFinite(layerOpacity) ? layerOpacity : fallback.layerOpacity,
    halo: style.getPropertyValue("--focus-halo-color").trim() || fallback.halo,
    shellHeight: Number.isFinite(shellHeight) ? shellHeight : fallback.shellHeight,
  };
}

function currentPageIsReading(): boolean {
  if (typeof document === "undefined") return false;
  const body = document.querySelector<HTMLElement>(".vx-app-body");
  return Boolean(body && body.dataset.currentPage !== "home");
}

function buildAmbientVars(palette: AmbientPalette, intensity: number): CSSProperties {
  return {
    "--ambient-color-0": palette[0],
    "--ambient-color-1": palette[1],
    "--ambient-color-2": palette[2],
    "--ambient-color-3": palette[3],
    "--ambient-intensity": String(intensity),
  } as CSSProperties;
}

export function AmbientLayer({
  enabled = true,
  theme,
  palette,
  accentSource = "voxelight",
  accentColor = DEFAULT_ACCENT,
  intensity = 0.6,
  effects,
  reducedMotion = false,
  highContrast = false,
  customBackgroundActive = false,
  gameRunning = false,
  quiet = false,
}: AmbientLayerProps) {
  const colourSnapshot = useColourSnapshot();
  // The colour store is the single event once the provider has published; the
  // prop stays as the fallback for a standalone layer (tests, previews).
  const resolvedPalette = colourSnapshot.published
    ? colourSnapshot.ambientPalette
    : palette ?? resolveAmbientPalette({ accentSource, accentColor, theme });
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const controllerRef = useRef<AmbientController | null>(null);
  const [hidden, setHidden] = useState(() =>
    typeof document !== "undefined" ? document.hidden : false,
  );
  const [minimized, setMinimized] = useState(false);
  const [readingPage, setReadingPage] = useState<boolean>(currentPageIsReading);
  const [tokens, setTokens] = useState<AmbientTokens>(() => readAmbientTokens(theme));

  const modalPresent = useModalPresence() > 0;
  const isCanvasMode = enabled && !highContrast && effects === "full" && !reducedMotion;
  const shouldPause =
    !isCanvasMode || customBackgroundActive || gameRunning || quiet || hidden || minimized;
  const readingPalette = READING_PALETTE_DEEP ? deriveReadingPalette(resolvedPalette, theme) : null;
  // C5: the deep field is dimmer, so the veil steps down to keep the page at
  // today's luminance. With the flag off this is exactly the token.
  const veilColor = (() => {
    if (!READING_PALETTE_DEEP) return tokens.veil;
    const veil = parseColor(tokens.veil);
    return withAlpha(rgbToHex(veil.r, veil.g, veil.b), READING_DEEP_VEIL);
  })();

  const latestRef = useRef({
    enabled,
    theme,
    palette: resolvedPalette,
    readingPalette,
    veilColor,
    tokens,
    intensity,
    highContrast,
    reducedMotion,
    customBackgroundActive,
    readingPage,
    isCanvasMode,
    shouldPause,
    modalPresent,
  });
  latestRef.current = {
    enabled,
    theme,
    palette: resolvedPalette,
    readingPalette,
    veilColor,
    tokens,
    intensity,
    highContrast,
    reducedMotion,
    customBackgroundActive,
    readingPage,
    isCanvasMode,
    shouldPause,
    modalPresent,
  };

  function syncController(controller: AmbientController) {
    const latest = latestRef.current;
    if (!latest.isCanvasMode) {
      // Detach first, so a config change never paints a canvas that is leaving.
      controller.stop();
      controller.attachCanvas(null);
    }
    controller.updateConfig({
      enabled: latest.enabled,
      theme: latest.theme,
      palette: latest.palette,
      intensity: latest.intensity,
      highContrast: latest.highContrast,
      reducedMotion: latest.reducedMotion,
      customBackgroundActive: latest.customBackgroundActive,
      ink: latest.tokens.ink,
      layerOpacity: latest.tokens.layerOpacity,
      reading: latest.readingPage,
      readingPalette: latest.readingPalette,
      veilColor: latest.veilColor,
      veilStart: latest.tokens.shellHeight,
    });
    if (latest.isCanvasMode) {
      controller.attachCanvas(canvasRef.current);
      if (typeof window !== "undefined") {
        controller.resize(window.innerWidth, window.innerHeight);
      }
      controller.setPaused(latest.shouldPause || latest.modalPresent);
      if (!latest.shouldPause) {
        controller.start();
      } else {
        controller.stop();
      }
    }
    notifyAmbientStateChanged();
  }

  useEffect(() => {
    const latest = latestRef.current;
    const controller = createAmbientController({
      enabled: latest.enabled,
      theme: latest.theme,
      palette: latest.palette,
      intensity: latest.intensity,
      highContrast: latest.highContrast,
      reducedMotion: latest.reducedMotion,
      customBackgroundActive: latest.customBackgroundActive,
      viewportWidth: typeof window !== "undefined" ? window.innerWidth : 1280,
      viewportHeight: typeof window !== "undefined" ? window.innerHeight : 720,
      ink: latest.tokens.ink,
      layerOpacity: latest.tokens.layerOpacity,
      reading: latest.readingPage,
      readingPalette: latest.readingPalette,
      veilColor: latest.veilColor,
      veilStart: latest.tokens.shellHeight,
    });
    controllerRef.current = controller;
    setActiveAmbientController(controller);
    syncController(controller);

    const handleVisibility = () => {
      setHidden(document.hidden);
    };
    const handleResize = () => {
      controller.resize(window.innerWidth, window.innerHeight);
      notifyAmbientStateChanged();
    };

    document.addEventListener("visibilitychange", handleVisibility);
    window.addEventListener("resize", handleResize);
    let cancelSettledSync: (() => void) | null = null;
    const syncAfterTheme = () => {
      cancelSettledSync?.();
      cancelSettledSync = null;
      if (isThemeTransitionActive()) {
        cancelSettledSync = onThemeTransitionSettled(syncAfterTheme);
        return;
      }
      setTokens((prev) => {
        const next = readAmbientTokens(latestRef.current.theme, prev.shellHeight);
        return sameAmbientTokens(prev, next) ? prev : next;
      });
      controller.updateConfig({});
      notifyAmbientStateChanged();
    };
    // The appearance provider writes data-theme after this layer's effects ran.
    // Re-read the ambient tokens once the attribute names the theme (deferred
    // past View Transition capture if a wave transition is active).
    const themeObserver = typeof MutationObserver === "function"
      ? new MutationObserver(syncAfterTheme)
      : null;
    themeObserver?.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });

    // Home is the stage; every other page is a reading page and fades its veil
    // in through the same 450 ms mixer as the palette.
    const body = document.querySelector<HTMLElement>(".vx-app-body");
    const pageObserver = typeof MutationObserver === "function" && body
      ? new MutationObserver(() => setReadingPage(currentPageIsReading()))
      : null;
    pageObserver?.observe(body ?? document.documentElement, {
      attributes: true,
      attributeFilter: ["data-current-page"],
      subtree: !body,
    });

    let active = true;
    const launcherWindow = getLauncherWindow();
    let unlistenPromise: Promise<() => void> | undefined;
    if (launcherWindow) {
      const checkMinimized = () => {
        void launcherWindow
          .isMinimized()
          .then((value) => {
            if (active) setMinimized(value);
          })
          .catch(() => {});
      };
      checkMinimized();
      unlistenPromise = launcherWindow.onResized(checkMinimized);
    }

    return () => {
      active = false;
      cancelSettledSync?.();
      themeObserver?.disconnect();
      pageObserver?.disconnect();
      document.removeEventListener("visibilitychange", handleVisibility);
      window.removeEventListener("resize", handleResize);
      if (unlistenPromise) {
        void unlistenPromise.then((unlisten) => unlisten()).catch(() => {});
      }
      setActiveAmbientController(null);
      setAmbientBackdrop(null);
      controller.dispose();
      controllerRef.current = null;
      notifyAmbientStateChanged();
    };
  }, []);

  useEffect(() => {
    const controller = controllerRef.current;
    if (!controller) return;
    syncController(controller);
  }, [
    enabled,
    theme,
    resolvedPalette[0],
    resolvedPalette[1],
    resolvedPalette[2],
    resolvedPalette[3],
    readingPage,
    readingPalette?.[0],
    readingPalette?.[1],
    readingPalette?.[2],
    readingPalette?.[3],
    tokens.ink,
    veilColor,
    tokens.layerOpacity,
    tokens.shellHeight,
    intensity,
    highContrast,
    reducedMotion,
    customBackgroundActive,
    isCanvasMode,
    shouldPause,
  ]);

  useEffect(() => {
    setTokens((prev) => {
      const next = readAmbientTokens(theme, prev.shellHeight);
      return sameAmbientTokens(prev, next) ? prev : next;
    });
  }, [theme]);

  // The focus ring is painted over the halo on top of the ambient light. The
  // layer, which knows today's intensity and palette, measures the brightest
  // analytic composite and hands it to the accent scale through the store.
  useEffect(() => {
    if (!enabled || highContrast) {
      setAmbientBackdrop(null);
      return;
    }
    const peak = ambientPeakComposite(resolvedPalette, theme, intensity, tokens.layerOpacity);
    setAmbientBackdrop(focusRingBackdrop(peak, tokens.halo));
  }, [
    enabled,
    highContrast,
    theme,
    intensity,
    tokens.layerOpacity,
    tokens.halo,
    resolvedPalette[0],
    resolvedPalette[1],
    resolvedPalette[2],
    resolvedPalette[3],
  ]);

  // A modal holds the last painted frame. Keep its palette and canvas
  // configuration intact so opening and closing do not resample the glass.
  useEffect(() => {
    controllerRef.current?.setPaused(latestRef.current.shouldPause || modalPresent);
  }, [modalPresent]);

  if (!enabled || highContrast) {
    return null;
  }

  if (isCanvasMode) {
    return (
      <div
        className="vx-ambient"
        data-ambient-mode="canvas"
        data-ambient-theme={theme}
        aria-hidden="true"
      >
        <canvas ref={canvasRef} className="vx-ambient-canvas" aria-hidden="true" />
      </div>
    );
  }

  return (
    <div
      className="vx-ambient"
      data-ambient-mode="static"
      data-ambient-theme={theme}
      aria-hidden="true"
      style={buildAmbientVars(resolvedPalette, intensity)}
    >
      <div className="vx-ambient__static" />
    </div>
  );
}

export function AmbientOverlay({
  visible,
  theme,
  palette,
  accentSource = "voxelight",
  accentColor = DEFAULT_ACCENT,
  intensity = 0.6,
  highContrast = false,
}: AmbientOverlayProps) {
  const colourSnapshot = useColourSnapshot();
  if (!visible || highContrast) {
    return null;
  }
  const resolvedPalette = colourSnapshot.published
    ? colourSnapshot.ambientPalette
    : palette ?? resolveAmbientPalette({ accentSource, accentColor, theme });
  return (
    <div
      className="vx-ambient-overlay"
      data-ambient-overlay=""
      data-ambient-theme={theme}
      aria-hidden="true"
      style={buildAmbientVars(resolvedPalette, intensity)}
    />
  );
}
