import {
  Fragment,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import {
  lensBoundaryPath,
  lensChromaticScales,
  lensSingleScale,
  type CurvatureGeometry,
} from "./geometry";
import { createGlassGlintController, type GlassGlintController } from "./glintController";
import {
  SMALL_LENS_MAX_AREA_PX2,
  resolveGlassLevel,
  type GlassLevelSpec,
} from "./levels";
import { readGlassOptics } from "./optics";
import {
  clearCurvatureMapCache,
  curvatureMapImage,
  getCachedAsyncCurvatureMap,
  prewarmGlassMap,
  requestCurvatureMap,
} from "./refractionImage";
import { resetSurfaceOptics, syncSurfaceOptics } from "./liveOptics";
import { applyGlassHoles, cssDurationMs, insetHole, insideBackdropRoot, layoutBoxWithin, type GlassHole } from "./glassHoles";
import {
  subscribeGlassCapability,
  type GlassCapabilitySubscription,
} from "./capability";
import {
  RIM_COUPLING_INTERVAL_MS,
  computeLightHighlightTint,
  computeRimTint,
  createAmbientFieldContext,
  sampleAmbientFieldSamples,
  sampleAmbientFieldSamplesWithContext,
  syncSurfaceRimTint,
} from "./rimCoupling";
import {
  hasVisibleCustomBackground,
  setBackdropLuminanceProvider,
  solveSurfaceTint,
  type BackdropLuminanceProvider,
} from "./contrastTint";
import { subscribeAmbientState } from "../ambient/ambientController";
import { isThemeTransitionActive, onThemeTransitionSettled } from "../../design/themeTransition";
import type { GlassMode, GlassOptics, GlassQuality, GlassVariant } from "./types";
import { cn } from "../../lib/utils";
import { GlassContext, GlassThemeContext, useOverlayGlass, type GlassContextValue, type RegisteredSurface, type RegisteredTintTarget } from "./glassContext";
import "./glass.css";

export { prewarmGlassMap, setBackdropLuminanceProvider };
export { useGlassTint } from "./glassContext";
export type { BackdropLuminanceProvider };

export interface GlassColourSnapshot {
  theme?: "dark" | "light";
  accent?: string;
}

export interface GlassColourSource {
  subscribe: (listener: () => void) => () => void;
  getSnapshot?: () => GlassColourSnapshot;
}

let glassColourSource: GlassColourSource | null = null;

/** DL-03 merge hook: wire colourStore ({ subscribe, getSnapshot }) here. */
export function setGlassColourSource(source: GlassColourSource | null): void {
  glassColourSource = source;
}

const DYNAMIC_INSET_PX = 3;
const PUBLISHER_REACH = 4;

/** A tint target that paints `--vx-glass-tint` scaled by its material (the
 *  top bar's light frost) declares `--vx-glass-tint-scale`, a non-inherited
 *  property, so the contrast solver can hold the floor after the scale. */
function readTintScale(element: HTMLElement): number | undefined {
  if (typeof getComputedStyle === "undefined") return undefined;
  const value = Number.parseFloat(getComputedStyle(element).getPropertyValue("--vx-glass-tint-scale"));
  return Number.isFinite(value) && value > 0 ? value : undefined;
}

function hasLiveOpticsHost(element: HTMLElement): boolean {
  let node: HTMLElement | null = element;
  for (let depth = 0; node && depth <= PUBLISHER_REACH; depth += 1) {
    if (
      node.dataset.glassLive !== undefined ||
      node.classList.contains("vx-jelly-control") ||
      node.classList.contains("vx-floating-nav__indicator-slot") ||
      node.classList.contains("vx-select--glass") ||
      node.style.getPropertyValue("--jelly-press") !== "" ||
      node.style.getPropertyValue("--jelly-matrix") !== ""
    ) {
      return true;
    }
    node = node.parentElement;
  }
  return false;
}

function collectPublisherElements(
  surfaceElement: HTMLElement,
  root: HTMLElement | null,
): HTMLElement[] {
  const nodes: HTMLElement[] = [];
  let node: HTMLElement | null = surfaceElement;
  for (let depth = 0; node && depth <= PUBLISHER_REACH; depth += 1) {
    nodes.push(node);
    if (node === root) break;
    node = node.parentElement;
  }
  return nodes;
}

function LiquidRefractionDefs({
  id,
  shape,
  image,
  useRgb,
}: {
  id: string;
  shape: CurvatureGeometry;
  image: string;
  useRgb: boolean;
}) {
  return (
    <svg
      className="vx-liquid-filter-defs"
      aria-hidden="true"
      focusable="false"
      width="0"
      height="0"
    >
      <defs>
        <filter
          id={id}
          filterUnits="userSpaceOnUse"
          primitiveUnits="userSpaceOnUse"
          x="0"
          y="0"
          width={shape.width}
          height={shape.height}
          colorInterpolationFilters="sRGB"
        >
          <feImage
            data-vx-curvature
            href={image}
            x="0"
            y="0"
            width={shape.width}
            height={shape.height}
            preserveAspectRatio="none"
            result="curvature"
          />
          {useRgb ? (
            <>
              {lensChromaticScales(0, 0, shape.refraction, shape.dispersion).map((scale, channel) => (
                <Fragment key={channel}>
                  <feDisplacementMap
                    data-vx-channel={channel}
                    in="SourceGraphic"
                    in2="curvature"
                    scale={scale}
                    xChannelSelector="R"
                    yChannelSelector="G"
                    result={`refracted-${channel}`}
                  />
                  <feColorMatrix
                    in={`refracted-${channel}`}
                    type="matrix"
                    result={`channel-${channel}`}
                    values={`${channel === 0 ? 1 : 0} 0 0 0 0  0 ${channel === 1 ? 1 : 0} 0 0 0  0 0 ${channel === 2 ? 1 : 0} 0 0  0 0 0 1 0`}
                  />
                </Fragment>
              ))}
              <feComposite in="channel-0" in2="channel-1" operator="arithmetic" k2="1" k3="1" result="redGreen" />
              <feComposite in="redGreen" in2="channel-2" operator="arithmetic" k2="1" k3="1" />
            </>
          ) : (
            <feDisplacementMap
              data-vx-channel={0}
              in="SourceGraphic"
              in2="curvature"
              scale={lensSingleScale(0, 0, shape.refraction)}
              xChannelSelector="R"
              yChannelSelector="G"
            />
          )}
        </filter>
      </defs>
    </svg>
  );
}

function LensReflection({
  id,
  shape,
  level,
  showPrismLines,
  theme,
}: {
  id: string;
  shape: CurvatureGeometry;
  level: GlassLevelSpec;
  showPrismLines: boolean;
  theme: "dark" | "light";
}) {
  const path = lensBoundaryPath(shape);
  const outerPath = lensBoundaryPath(shape, 0.5);
  const coolPrismPath = showPrismLines ? outerPath : null;
  const warmPrismPath = showPrismLines ? lensBoundaryPath(shape, -0.5) : null;
  const topHighlightColor =
    theme === "light"
      ? "var(--vx-lens-light-highlight, var(--vx-lens-rim-tint, white))"
      : "var(--vx-lens-rim-tint, white)";
  // The glass edge: a bright specular along the lit rim (--glass-specular per
  // theme) over a darkened outer edge (--glass-edge-shade).
  const stop = (share: number) => ({ stopOpacity: `calc(var(--glass-specular) * ${share})` });

  return (
    <svg
      className="vx-lens-reflection"
      viewBox={`-1 -1 ${shape.width + 2} ${shape.height + 2}`}
      preserveAspectRatio="none"
      aria-hidden="true"
      focusable="false"
    >
      <defs>
        <linearGradient id={`${id}-light`} data-vx-reflection x1="12%" y1="-8%" x2="88%" y2="108%">
          <stop offset="0" stopColor={topHighlightColor} style={stop(1)} />
          <stop offset="0.27" stopColor={topHighlightColor} style={stop(0.38)} />
          <stop offset="0.52" stopColor="white" stopOpacity="0" />
          <stop offset="0.82" stopColor="white" style={stop(0.05)} />
          <stop offset="1" stopColor="var(--vx-lens-rim-tint, white)" style={stop(0.22)} />
        </linearGradient>
        <filter id={`${id}-soft`} x="-15%" y="-15%" width="130%" height="130%">
          <feGaussianBlur stdDeviation="2.2" />
        </filter>
      </defs>
      <path
        data-vx-contour
        data-vx-normal-offset="0.5"
        data-vx-edge-shade
        d={outerPath}
        fill="none"
        style={{ stroke: "var(--glass-edge-shade)" }}
        strokeWidth="1"
      />
      <path
        data-vx-contour
        data-vx-glint="soft"
        d={path}
        fill="none"
        stroke={`url(#${id}-light)`}
        strokeWidth="10"
        filter={`url(#${id}-soft)`}
      />
      <path
        data-vx-contour
        data-vx-glint="crisp"
        d={path}
        fill="none"
        stroke={`url(#${id}-light)`}
        strokeWidth="1.15"
      />
      {coolPrismPath && warmPrismPath ? (
        <>
          <path
            data-vx-contour
            data-vx-normal-offset="0.5"
            data-vx-prism="cool"
            d={coolPrismPath}
            fill="none"
            stroke="oklch(0.85 0.08 210 / 0.35)"
            strokeWidth="0.75"
          />
          <path
            data-vx-contour
            data-vx-normal-offset="-0.5"
            data-vx-prism="warm"
            d={warmPrismPath}
            fill="none"
            stroke="oklch(0.85 0.08 30 / 0.35)"
            strokeWidth="0.75"
          />
        </>
      ) : null}
      {level.isControl ? (
        <path
          data-vx-contour
          data-vx-boundary
          d={path}
          fill="none"
          stroke="var(--vx-lens-boundary, transparent)"
          strokeWidth="2"
        />
      ) : null}
    </svg>
  );
}

export function GlassProvider({
  effects = "full",
  reducedMotion = false,
  reducedTransparency = false,
  highContrast = false,
  className,
  children,
}: {
  effects?: GlassQuality;
  reducedMotion?: boolean;
  reducedTransparency?: boolean;
  highContrast?: boolean;
  background?: TexImageSource | null;
  className?: string;
  children?: ReactNode;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const unmountedRef = useRef(false);
  const glintControllerRef = useRef<GlassGlintController | null>(null);
  const surfacesRef = useRef(new Map<string, RegisteredSurface>());
  const tintTargetsRef = useRef(new Map<string, RegisteredTintTarget>());
  const tintFramesRef = useRef(new Map<string, number>());
  const tintSyncFrameRef = useRef<number | null>(null);
  const cancelSettledTintSyncRef = useRef<(() => void) | null>(null);
  const pendingRegisterIdsRef = useRef(new Set<string>());
  const registerFlushQueuedRef = useRef(false);
  const poseObserverDirtyRef = useRef(false);
  const rimTimerRef = useRef<number | null>(null);
  const tintTimerRef = useRef<number | null>(null);
  const liveSurfacesRef = useRef(new Set<string>());
  const liveRafRef = useRef<number | null>(null);
  const capabilitySubRef = useRef<GlassCapabilitySubscription | null>(null);
  const poseObserverRef = useRef<MutationObserver | null>(null);
  const observedTargetsRef = useRef(new Map<HTMLElement, Set<string>>());
  const lastJellyPressRef = useRef(new WeakMap<HTMLElement, string>());
  const preferencesRef = useRef({ effects, reducedMotion, reducedTransparency, highContrast });
  preferencesRef.current = { effects, reducedMotion, reducedTransparency, highContrast };

  const [nativeMode, setNativeMode] = useState<GlassMode>(() => {
    if (reducedTransparency || highContrast) return "fallback";
    if (effects === "lite") return "lite";
    return "full";
  });

  const mode: GlassMode = reducedTransparency || highContrast ? "fallback" : effects === "lite" ? "lite" : nativeMode;
  const refractionEnabled = mode === "full" && effects === "full";
  const glintActive = refractionEnabled && !reducedMotion && !reducedTransparency && !highContrast;
  const glintActiveRef = useRef(glintActive);
  glintActiveRef.current = glintActive;
  const refractionEnabledRef = useRef(refractionEnabled);
  refractionEnabledRef.current = refractionEnabled;

  const currentTheme = (): "dark" | "light" => {
    const snapTheme = glassColourSource?.getSnapshot?.().theme;
    if (snapTheme === "dark" || snapTheme === "light") return snapTheme;
    return typeof document !== "undefined" && document.documentElement.dataset.theme === "light"
      ? "light"
      : "dark";
  };
  const [theme, setTheme] = useState<"dark" | "light">(currentTheme);

  const writeSurfaceTintStyles = useCallback(
    (element: HTMLElement, solved: { alpha: number; blurOverride: string | null }) => {
      const nextTint = solved.alpha.toFixed(3);
      if (element.style.getPropertyValue("--vx-glass-tint") !== nextTint) {
        element.style.setProperty("--vx-glass-tint", nextTint);
      }
      if (solved.blurOverride) {
        if (element.style.getPropertyValue("--vx-lens-blur") !== solved.blurOverride) {
          element.style.setProperty("--vx-lens-blur", solved.blurOverride);
        }
      } else if (element.style.getPropertyValue("--vx-lens-blur")) {
        element.style.removeProperty("--vx-lens-blur");
      }
    },
    [],
  );

  const applyTintToElement = useCallback(
    (element: HTMLElement, level: GlassLevelSpec, themeNow = currentTheme(), customBg?: boolean) => {
      const bounds = element.getBoundingClientRect();
      const rect = { x: bounds.left, y: bounds.top, width: bounds.width, height: bounds.height };
      const solved = solveSurfaceTint({
        level, theme: themeNow, rect, customBackgroundActive: customBg, tintScale: readTintScale(element),
      });
      writeSurfaceTintStyles(element, solved);
    },
    [writeSurfaceTintStyles],
  );

  const syncAllTints = useCallback(() => {
    const themeNow = currentTheme();
    const customBg = hasVisibleCustomBackground();
    // Phase 1: batch all DOM rect reads before any style writes.
    const items: Array<{
      element: HTMLElement;
      level: GlassLevelSpec;
      rect: { x: number; y: number; width: number; height: number };
      tintScale?: number;
    }> = [];
    for (const surface of surfacesRef.current.values()) {
      if (!surface.element.isConnected) continue;
      const b = surface.element.getBoundingClientRect();
      items.push({ element: surface.element, level: surface.level, rect: { x: b.left, y: b.top, width: b.width, height: b.height } });
    }
    for (const target of tintTargetsRef.current.values()) {
      if (target.overlay === "rim" || !target.element.isConnected) continue;
      const b = target.element.getBoundingClientRect();
      items.push({
        element: target.element,
        level: target.level,
        rect: { x: b.left, y: b.top, width: b.width, height: b.height },
        tintScale: readTintScale(target.element),
      });
    }
    // Phase 2: solve and write CSS custom properties.
    for (const item of items) {
      const solved = solveSurfaceTint({
        level: item.level,
        theme: themeNow,
        rect: item.rect,
        customBackgroundActive: customBg,
        tintScale: item.tintScale,
      });
      writeSurfaceTintStyles(item.element, solved);
    }
  }, [writeSurfaceTintStyles]);

  const syncSurfaceRim = useCallback((element: HTMLElement, overlay = false) => {
    if (!glintActive && !overlay) {
      syncSurfaceRimTint(element, null, null);
      return;
    }
    const themeNow = currentTheme();
    const bounds = element.getBoundingClientRect();
    const samples = sampleAmbientFieldSamples(
      { x: bounds.left, y: bounds.top, width: bounds.width, height: bounds.height },
      themeNow,
    );
    const rimTint = computeRimTint(samples, themeNow);
    const lightHighlight = themeNow === "light" ? computeLightHighlightTint(samples) : null;
    if (overlay) {
      const tint = lightHighlight ?? rimTint;
      if (element.style.getPropertyValue("--vx-overlay-rim-tint") !== tint) {
        element.style.setProperty("--vx-overlay-rim-tint", tint);
      }
    } else {
      syncSurfaceRimTint(element, rimTint, lightHighlight);
    }
  }, [glintActive]);

  const syncAllRimTints = useCallback(() => {
    const active = glintActiveRef.current;
    const themeNow = currentTheme();
    const needsSampling = active || [...tintTargetsRef.current.values()].some((t) => Boolean(t.overlay));
    const fieldCtx = needsSampling ? createAmbientFieldContext(themeNow) : null;

    // Phase 1: read all rects before writing rim custom properties.
    const items: Array<{
      element: HTMLElement;
      overlay: boolean;
      rect: { x: number; y: number; width: number; height: number } | null;
    }> = [];
    for (const surface of surfacesRef.current.values()) {
      if (!surface.element.isConnected) continue;
      if (!active) {
        items.push({ element: surface.element, overlay: false, rect: null });
      } else {
        const b = surface.element.getBoundingClientRect();
        items.push({ element: surface.element, overlay: false, rect: { x: b.left, y: b.top, width: b.width, height: b.height } });
      }
    }
    for (const target of tintTargetsRef.current.values()) {
      if (!target.overlay || !target.element.isConnected) continue;
      const b = target.element.getBoundingClientRect();
      items.push({ element: target.element, overlay: true, rect: { x: b.left, y: b.top, width: b.width, height: b.height } });
    }

    // Phase 2: write rim tints.
    for (const item of items) {
      if (!item.rect) {
        syncSurfaceRimTint(item.element, null, null);
        continue;
      }
      const samples = sampleAmbientFieldSamplesWithContext(item.rect, fieldCtx);
      const rimTint = computeRimTint(samples, themeNow);
      const lightHighlight = themeNow === "light" ? computeLightHighlightTint(samples) : null;
      if (item.overlay) {
        const tint = lightHighlight ?? rimTint;
        if (item.element.style.getPropertyValue("--vx-overlay-rim-tint") !== tint) {
          item.element.style.setProperty("--vx-overlay-rim-tint", tint);
        }
      } else {
        syncSurfaceRimTint(item.element, rimTint, lightHighlight);
      }
    }
  }, []);

  const syncAllTintsRef = useRef(syncAllTints);
  syncAllTintsRef.current = syncAllTints;
  const syncAllRimTintsRef = useRef(syncAllRimTints);
  syncAllRimTintsRef.current = syncAllRimTints;

  const syncIntervals = useCallback(() => {
    const count = surfacesRef.current.size;
    const prefs = preferencesRef.current;
    const shouldRim = glintActiveRef.current && count > 0;
    if (shouldRim && rimTimerRef.current === null && typeof window !== "undefined") {
      rimTimerRef.current = window.setInterval(() => {
        if (!document.hidden && !isThemeTransitionActive()) syncAllRimTintsRef.current();
      }, RIM_COUPLING_INTERVAL_MS);
    } else if (!shouldRim && rimTimerRef.current !== null && typeof window !== "undefined") {
      window.clearInterval(rimTimerRef.current);
      rimTimerRef.current = null;
    }

    const shouldTint =
      count > 0 &&
      refractionEnabledRef.current &&
      !prefs.reducedMotion &&
      !prefs.reducedTransparency &&
      !prefs.highContrast;
    if (shouldTint && tintTimerRef.current === null && typeof window !== "undefined") {
      tintTimerRef.current = window.setInterval(() => {
        if (!document.hidden && !isThemeTransitionActive()) syncAllTintsRef.current();
      }, 500);
    } else if (!shouldTint && tintTimerRef.current !== null && typeof window !== "undefined") {
      window.clearInterval(tintTimerRef.current);
      tintTimerRef.current = null;
    }
  }, []);

  // Theme/accent/ambient events arrive inside the React commit (and inside a
  // View Transition update callback). Deferring out of the View Transition
  // snapshot window and coalescing into one rAF avoids layout thrashing.
  const scheduleTintSync = useCallback(() => {
    if (isThemeTransitionActive()) {
      if (!cancelSettledTintSyncRef.current) {
        cancelSettledTintSyncRef.current = onThemeTransitionSettled(() => {
          cancelSettledTintSyncRef.current = null;
          if (!unmountedRef.current) scheduleTintSync();
        });
      }
      return;
    }
    if (tintSyncFrameRef.current !== null) return;
    if (typeof requestAnimationFrame === "undefined") {
      setTheme(currentTheme());
      syncAllTints();
      syncAllRimTints();
      return;
    }
    tintSyncFrameRef.current = requestAnimationFrame(() => {
      tintSyncFrameRef.current = null;
      if (unmountedRef.current || document.hidden) return;
      if (isThemeTransitionActive()) {
        scheduleTintSync();
        return;
      }
      // Theme re-render and all measured tints land together, off the commit.
      setTheme(currentTheme());
      syncAllTints();
      syncAllRimTints();
    });
  }, [syncAllRimTints, syncAllTints]);

  const scheduleLiveOptics = useCallback(() => {
    if (
      liveRafRef.current !== null ||
      liveSurfacesRef.current.size === 0 ||
      !refractionEnabled ||
      typeof requestAnimationFrame === "undefined" ||
      (typeof document !== "undefined" && document.hidden)
    ) {
      return;
    }
    const tick = () => {
      liveRafRef.current = null;
      if (typeof document !== "undefined" && document.hidden) return;
      for (const id of [...liveSurfacesRef.current]) {
        const surface = surfacesRef.current.get(id);
        if (!surface) {
          liveSurfacesRef.current.delete(id);
          continue;
        }
        const optics = readGlassOptics(surface.element);
        if (!optics) {
          liveSurfacesRef.current.delete(id);
          surface.syncOptics?.(undefined);
        } else {
          surface.syncOptics?.(optics);
        }
      }
      if (liveSurfacesRef.current.size > 0 && refractionEnabled) {
        liveRafRef.current = requestAnimationFrame(tick);
      }
    };
    liveRafRef.current = requestAnimationFrame(tick);
  }, [refractionEnabled]);

  const rebuildPoseObserver = useCallback(() => {
    const observer = poseObserverRef.current;
    if (!observer) return;
    observer.disconnect();
    const map = new Map<HTMLElement, Set<string>>();
    const root = rootRef.current;
    for (const [id, surface] of surfacesRef.current) {
      for (const node of collectPublisherElements(surface.element, root)) {
        let ids = map.get(node);
        if (!ids) {
          ids = new Set<string>();
          map.set(node, ids);
        }
        ids.add(id);
      }
    }
    observedTargetsRef.current = map;
    for (const node of map.keys()) {
      observer.observe(node, { attributes: true, attributeFilter: ["style"] });
    }
  }, []);

  const flushRegistrations = useCallback(() => {
    registerFlushQueuedRef.current = false;
    if (unmountedRef.current) return;

    if (poseObserverDirtyRef.current) {
      poseObserverDirtyRef.current = false;
      rebuildPoseObserver();
    }

    if (pendingRegisterIdsRef.current.size > 0) {
      const ids = [...pendingRegisterIdsRef.current];
      pendingRegisterIdsRef.current.clear();

      const themeNow = currentTheme();
      const customBg = hasVisibleCustomBackground();
      const active = glintActiveRef.current;
      const fieldCtx = active ? createAmbientFieldContext(themeNow) : null;

      // Phase 1: batch all surface geometry & optics reads.
      const items: Array<{
        id: string;
        surface: RegisteredSurface;
        rect: { x: number; y: number; width: number; height: number };
        optics: GlassOptics | undefined;
      }> = [];
      for (const id of ids) {
        const surface = surfacesRef.current.get(id);
        if (!surface || !surface.element.isConnected) continue;
        const b = surface.element.getBoundingClientRect();
        const optics = readGlassOptics(surface.element);
        items.push({
          id,
          surface,
          rect: { x: b.left, y: b.top, width: b.width, height: b.height },
          optics,
        });
      }

      // Phase 2: write tints, optics, and rim coupling in one batch.
      for (const { id, surface, rect, optics } of items) {
        const solved = solveSurfaceTint({
          level: surface.level,
          theme: themeNow,
          rect,
          customBackgroundActive: customBg,
        });
        writeSurfaceTintStyles(surface.element, solved);
        if (optics) liveSurfacesRef.current.add(id);
        else liveSurfacesRef.current.delete(id);
        surface.syncOptics?.(optics);

        if (!active) {
          syncSurfaceRimTint(surface.element, null, null);
        } else {
          const samples = sampleAmbientFieldSamplesWithContext(rect, fieldCtx);
          const rimTint = computeRimTint(samples, themeNow);
          const lightHighlight = themeNow === "light" ? computeLightHighlightTint(samples) : null;
          syncSurfaceRimTint(surface.element, rimTint, lightHighlight);
        }
      }
    }

    if (liveSurfacesRef.current.size > 0) scheduleLiveOptics();
  }, [rebuildPoseObserver, scheduleLiveOptics, writeSurfaceTintStyles]);

  const scheduleRegistrationFlush = useCallback(() => {
    if (registerFlushQueuedRef.current) return;
    registerFlushQueuedRef.current = true;
    queueMicrotask(flushRegistrations);
  }, [flushRegistrations]);

  const register = useCallback((id: string, surface: RegisteredSurface) => {
    surfacesRef.current.set(id, surface);
    rootRef.current?.setAttribute("data-glass-surface-count", String(surfacesRef.current.size));
    glintControllerRef.current?.invalidateRects();
    syncIntervals();
    pendingRegisterIdsRef.current.add(id);
    poseObserverDirtyRef.current = true;
    scheduleRegistrationFlush();
  }, [scheduleRegistrationFlush, syncIntervals]);

  const notifySurfaceResize = useCallback((id: string) => {
    if (!surfacesRef.current.has(id)) return;
    glintControllerRef.current?.invalidateRects();
    pendingRegisterIdsRef.current.add(id);
    scheduleRegistrationFlush();
  }, [scheduleRegistrationFlush]);

  const unregister = useCallback((id: string) => {
    surfacesRef.current.delete(id);
    liveSurfacesRef.current.delete(id);
    pendingRegisterIdsRef.current.delete(id);
    rootRef.current?.setAttribute("data-glass-surface-count", String(surfacesRef.current.size));
    glintControllerRef.current?.onSurfaceRemoved(id);
    syncIntervals();
    poseObserverDirtyRef.current = true;
    scheduleRegistrationFlush();
  }, [scheduleRegistrationFlush, syncIntervals]);

  const syncTintTarget = useCallback((id: string, target: RegisteredTintTarget) => {
    // A stale frame (unregistered or re-registered target) must not touch a
    // detached element.
    if (tintTargetsRef.current.get(id) !== target || !target.element.isConnected) return;
    if (target.overlay !== "rim") applyTintToElement(target.element, target.level);
    if (target.overlay) syncSurfaceRim(target.element, true);
  }, [applyTintToElement, syncSurfaceRim]);

  const registerTintTarget = useCallback((id: string, target: RegisteredTintTarget) => {
    tintTargetsRef.current.set(id, target);
    if (!target.overlay) {
      // In-flow bar targets keep their synchronous paint: their size is already
      // laid out when the effect runs.
      syncTintTarget(id, target);
      return;
    }
    // Overlay sheets (dialog, drawer) mount before the incoming page has ever
    // been laid out. Reading their rect in the commit would force that whole
    // page's layout; sample the tint one frame later, after the shell paints.
    if (typeof requestAnimationFrame === "undefined") {
      syncTintTarget(id, target);
      return;
    }
    const previous = tintFramesRef.current.get(id);
    if (previous !== undefined) cancelAnimationFrame(previous);
    tintFramesRef.current.set(id, requestAnimationFrame(() => {
      tintFramesRef.current.delete(id);
      syncTintTarget(id, target);
    }));
  }, [syncTintTarget]);

  const unregisterTintTarget = useCallback((id: string) => {
    tintTargetsRef.current.delete(id);
    const frame = tintFramesRef.current.get(id);
    if (frame !== undefined) {
      cancelAnimationFrame(frame);
      tintFramesRef.current.delete(id);
    }
  }, []);

  useLayoutEffect(() => {
    rootRef.current?.setAttribute("data-glass-surface-count", String(surfacesRef.current.size));
  });

  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      for (const frame of tintFramesRef.current.values()) cancelAnimationFrame(frame);
      tintFramesRef.current.clear();
      if (tintSyncFrameRef.current !== null) cancelAnimationFrame(tintSyncFrameRef.current);
      tintSyncFrameRef.current = null;
      cancelSettledTintSyncRef.current?.();
      cancelSettledTintSyncRef.current = null;
      if (rimTimerRef.current !== null) window.clearInterval(rimTimerRef.current);
      rimTimerRef.current = null;
      if (tintTimerRef.current !== null) window.clearInterval(tintTimerRef.current);
      tintTimerRef.current = null;
    };
  }, []);

  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;

    capabilitySubRef.current = subscribeGlassCapability({
      effects: preferencesRef.current.effects,
      reducedTransparency: preferencesRef.current.reducedTransparency,
      highContrast: preferencesRef.current.highContrast,
      onModeChange: setNativeMode,
    });

    const glintController = createGlassGlintController({
      root,
      getSurfaces: () => surfacesRef.current,
    });
    glintControllerRef.current = glintController;
    glintController.setActive(glintActive);

    const onLayoutShift = () => {
      glintController.invalidateRects();
      scheduleTintSync();
    };
    const resizeObserver = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(onLayoutShift);
    resizeObserver?.observe(root);

    const onVisibility = () => {
      glintController.onVisibilityChange(document.hidden);
      if (!document.hidden) {
        glintController.invalidateRects();
        syncAllTintsRef.current();
        if (liveSurfacesRef.current.size > 0) scheduleLiveOptics();
      } else if (liveRafRef.current !== null && typeof cancelAnimationFrame !== "undefined") {
        cancelAnimationFrame(liveRafRef.current);
        liveRafRef.current = null;
      }
    };

    const onPointer = (event: PointerEvent) => {
      glintController.setPointer({ x: event.clientX, y: event.clientY });
    };
    const onPointerLeave = () => {
      glintController.clearPointer();
    };

    document.addEventListener("visibilitychange", onVisibility);
    root.addEventListener("pointermove", onPointer, { passive: true });
    root.addEventListener("pointerleave", onPointerLeave);
    root.addEventListener("scroll", onLayoutShift, { capture: true, passive: true });

    const themeObserver = new MutationObserver((records) => {
      if (isThemeTransitionActive() && records.every((record) => record.attributeName === "style")) {
        return;
      }
      scheduleTintSync();
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-accent-source", "style"],
    });

    const unsubscribeAmbient = subscribeAmbientState(() => {
      scheduleTintSync();
    });
    const unsubscribeColour = glassColourSource?.subscribe?.(() => {
      scheduleTintSync();
    });

    const poseObserver = new MutationObserver((records) => {
      let addedLive = false;
      for (const { target } of records) {
        if (!(target instanceof HTMLElement)) continue;
        const next = target.style.getPropertyValue("--jelly-press");
        const prev = lastJellyPressRef.current.get(target) ?? "";
        if (next === prev) continue;
        if (next === "") {
          lastJellyPressRef.current.delete(target);
          const linked = observedTargetsRef.current.get(target);
          if (linked) {
            for (const id of linked) {
              const surface = surfacesRef.current.get(id);
              if (surface && !readGlassOptics(surface.element)) {
                liveSurfacesRef.current.delete(id);
                surface.syncOptics?.(undefined);
              }
            }
          }
          continue;
        }
        lastJellyPressRef.current.set(target, next);
        const linked = observedTargetsRef.current.get(target);
        if (linked) {
          for (const id of linked) {
            liveSurfacesRef.current.add(id);
            addedLive = true;
          }
        }
      }
      if (addedLive) scheduleLiveOptics();
    });
    poseObserverRef.current = poseObserver;
    rebuildPoseObserver();

    return () => {
      if (liveRafRef.current !== null && typeof cancelAnimationFrame !== "undefined") {
        cancelAnimationFrame(liveRafRef.current);
        liveRafRef.current = null;
      }
      glintController.dispose();
      glintControllerRef.current = null;
      resizeObserver?.disconnect();
      document.removeEventListener("visibilitychange", onVisibility);
      root.removeEventListener("pointermove", onPointer);
      root.removeEventListener("pointerleave", onPointerLeave);
      root.removeEventListener("scroll", onLayoutShift, true);
      themeObserver.disconnect();
      unsubscribeAmbient();
      unsubscribeColour?.();
      poseObserver.disconnect();
      poseObserverRef.current = null;
      capabilitySubRef.current?.dispose();
      capabilitySubRef.current = null;
    };
    // Provider owns its single capability subscription and observers for its lifetime.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    capabilitySubRef.current?.update({
      effects,
      reducedTransparency,
      highContrast,
    });
    syncIntervals();
    if (surfacesRef.current.size > 0 || tintTargetsRef.current.size > 0) {
      syncAllTints();
      syncAllRimTints();
    }
  }, [effects, glintActive, highContrast, reducedMotion, reducedTransparency, refractionEnabled, syncAllRimTints, syncAllTints, syncIntervals]);

  useEffect(() => {
    glintControllerRef.current?.setActive(glintActive);
  }, [glintActive]);

  useEffect(() => {
    if (!refractionEnabled) clearCurvatureMapCache();
    else if (liveSurfacesRef.current.size > 0) scheduleLiveOptics();
  }, [refractionEnabled, scheduleLiveOptics]);

  const context = useMemo<GlassContextValue>(
    () => ({
      register,
      unregister,
      notifySurfaceResize,
      registerTintTarget,
      unregisterTintTarget,
      syncSurfaceRim,
      refractionEnabled,
      mode,
    }),
    [mode, notifySurfaceResize, refractionEnabled, register, registerTintTarget, syncSurfaceRim, unregister, unregisterTintTarget],
  );

  return (
    <div
      ref={rootRef}
      className={cn("vx-glass-provider", className)}
      data-glass-mode={mode}
      data-glass-surface-count={surfacesRef.current.size}
      data-liquid-refraction="curvature"
    >
      <GlassContext.Provider value={context}>
        <GlassThemeContext.Provider value={theme}>
          <div className="vx-glass-content">{children}</div>
        </GlassThemeContext.Provider>
      </GlassContext.Provider>
    </div>
  );
}

/**
 * A container glass keeps a hole in its frost under every glass control inside
 * it (see glassHoles.ts), following their layout boxes as they resize, move,
 * mount or unmount.
 */
/** How often a container under a fading ancestor checks whether it has settled. */
const BACKDROP_ROOT_POLL_MS = 80;

function useContainerHoles(ref: React.RefObject<HTMLDivElement | null>, enabled: boolean): void {
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element || !enabled || typeof ResizeObserver === "undefined") return;
    let frame: number | null = null;
    let poll: ReturnType<typeof setTimeout> | null = null;
    // How far the holes are open. While an ancestor fades (the opening, a page
    // entrance) the controls sample the container's frost; once it settles the
    // holes open over --duration-slow, so the world comes through without a snap.
    let open = 1;
    let rampFrom = 0;
    let rampStart: number | null = null;
    const observed = new Set<Element>();
    const resize = new ResizeObserver(() => schedule());
    const update = () => {
      frame = null;
      let next: "frame" | "poll" | null = null;
      if (insideBackdropRoot(element)) {
        open = 0;
        rampStart = null;
        next = "poll";
      } else if (open < 1) {
        const now = performance.now();
        if (rampStart === null) {
          rampStart = now;
          rampFrom = open;
        }
        const duration = cssDurationMs(element, "--duration-slow");
        const progress = duration > 0 ? Math.min(1, (now - rampStart) / duration) : 1;
        open = progress < 1 ? rampFrom + (1 - rampFrom) * (1 - (1 - progress) ** 3) : 1;
        if (progress < 1) next = "frame";
        else rampStart = null;
      }
      const holes: GlassHole[] = [];
      for (const child of element.querySelectorAll<HTMLElement>(".vx-glass-surface")) {
        if (child.parentElement?.closest("[data-glass-container='true']") !== element) continue;
        if (!observed.has(child)) {
          observed.add(child);
          resize.observe(child);
          if (child.parentElement) resize.observe(child.parentElement);
        }
        const box = layoutBoxWithin(child, element);
        if (box) holes.push({ ...insetHole(box, 1), open });
      }
      applyGlassHoles(element, holes);
      if (next === "frame") schedule();
      else if (next === "poll" && poll === null) {
        poll = setTimeout(() => {
          poll = null;
          schedule();
        }, BACKDROP_ROOT_POLL_MS);
      }
    };
    function schedule() {
      if (frame !== null) return;
      frame = typeof requestAnimationFrame === "undefined" ? null : requestAnimationFrame(update);
      if (frame === null) update();
    }
    update();
    resize.observe(element);
    const mutation = typeof MutationObserver === "undefined" ? null : new MutationObserver(schedule);
    mutation?.observe(element, { childList: true, subtree: true });
    return () => {
      if (frame !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(frame);
      if (poll !== null) clearTimeout(poll);
      resize.disconnect();
      mutation?.disconnect();
      applyGlassHoles(element, []);
    };
  }, [enabled, ref]);
}

export function GlassSurface({
  id,
  variant = "lens",
  active = true,
  overlayRim = false,
  container = false,
  className,
  style,
  children,
  ...attributes
}: Omit<React.HTMLAttributes<HTMLDivElement>, "id"> & {
  id?: string;
  variant?: GlassVariant;
  active?: boolean;
  overlayRim?: boolean;
  /** Holds glass controls: its frost opens under them (Apple's GlassEffectContainer). */
  container?: boolean;
  className?: string;
  style?: CSSProperties;
  children?: ReactNode;
}) {
  const generatedId = useId();
  const surfaceId = id ?? `glass-${generatedId}`;
  const elementRef = useRef<HTMLDivElement>(null);
  const level = resolveGlassLevel(variant);
  useOverlayGlass(elementRef, variant, overlayRim);

  const [measurement, setMeasurement] = useState<{
    shape: CurvatureGeometry;
    dynamic: boolean;
    layoutArea: number;
  } | null>(null);
  const measurementRef = useRef(measurement);
  measurementRef.current = measurement;

  const [asyncImage, setAsyncImage] = useState<string | null>(null);
  const context = useContext(GlassContext);
  if (!context) throw new Error("GlassSurface must be used inside GlassProvider");
  useContainerHoles(elementRef, container && context.refractionEnabled);

  const filterId = `vx-liquid-refraction-${generatedId.replace(/[^a-zA-Z0-9_-]/g, "")}`;
  const shape = measurement?.shape ?? null;
  const isDynamic = measurement?.dynamic ?? false;
  const layoutArea = measurement?.layoutArea ?? 0;
  const useRgb = Boolean(shape && level.filterTier === "rgb" && layoutArea <= SMALL_LENS_MAX_AREA_PX2);
  const isAsyncMenuTier = Boolean(shape && level.filterTier === "single");
  const useWorkerEncoding = Boolean(
    shape && (isAsyncMenuTier || (typeof Worker !== "undefined" && typeof OffscreenCanvas !== "undefined")),
  );

  const syncImage = useMemo(() => {
    if (!context.refractionEnabled || !shape || useWorkerEncoding) return null;
    return curvatureMapImage(shape);
  }, [context.refractionEnabled, shape, useWorkerEncoding]);

  useEffect(() => {
    if (!context.refractionEnabled || !shape || !useWorkerEncoding) {
      setAsyncImage(null);
      return;
    }
    const cached = getCachedAsyncCurvatureMap(shape);
    if (cached) {
      setAsyncImage(cached);
      return;
    }
    if (isAsyncMenuTier) {
      setAsyncImage(null);
    }
    return requestCurvatureMap(shape, (url) => {
      setAsyncImage(url);
    });
  }, [context.refractionEnabled, isAsyncMenuTier, shape, useWorkerEncoding]);

  const image = useWorkerEncoding ? asyncImage : syncImage;
  const imageRef = useRef<string | null>(null);
  imageRef.current = image;

  useLayoutEffect(() => {
    const element = elementRef.current;
    if (!element) return;
    if (image && shape) {
      syncSurfaceOptics(element, shape, readGlassOptics(element), image);
      context.notifySurfaceResize(surfaceId);
    } else {
      resetSurfaceOptics(element);
    }
  }, [context, image, shape, surfaceId]);

  useLayoutEffect(() => {
    const element = elementRef.current;
    return () => {
      if (element) resetSurfaceOptics(element);
    };
  }, []);

  useLayoutEffect(() => {
    const element = elementRef.current;
    if (!element || !context.refractionEnabled || level.filterTier === "none") {
      setMeasurement(null);
      return;
    }
    const measure = () => {
      const bounds = element.getBoundingClientRect();
      const layoutWidth = element.offsetWidth || bounds.width;
      const layoutHeight = element.offsetHeight || bounds.height;
      if (layoutWidth <= 0 || layoutHeight <= 0) return;

      const dynamic = level.name === "lens" && hasLiveOpticsHost(element);
      const inset = dynamic ? DYNAMIC_INSET_PX : 0;
      const width = layoutWidth + inset * 2;
      const height = layoutHeight + inset * 2;
      const computed = getComputedStyle(element);
      const radius = Number.parseFloat(computed.borderTopLeftRadius) || level.radiusFallbackPx;
      const bevel = Number.parseFloat(computed.getPropertyValue("--vx-lens-edge-width")) || level.edgeWidthPx;
      const refraction = Number.parseFloat(computed.getPropertyValue("--vx-lens-refraction")) || 0.9;
      const rawDispersion = Number.parseFloat(computed.getPropertyValue("--vx-lens-dispersion"));
      const dispersion = Number.isFinite(rawDispersion) ? rawDispersion : level.dispersion;
      const layoutArea = layoutWidth * layoutHeight;
      const singlePass = !(level.filterTier === "rgb" && layoutArea <= SMALL_LENS_MAX_AREA_PX2);

      setMeasurement((previous) => {
        const p = previous?.shape;
        if (
          previous &&
          previous.dynamic === dynamic &&
          previous.layoutArea === layoutArea &&
          p &&
          p.width === width &&
          p.height === height &&
          p.radius === radius &&
          p.bevel === bevel &&
          p.inset === inset &&
          p.refraction === refraction &&
          p.dispersion === dispersion &&
          Boolean(p.singlePass) === singlePass
        ) {
          return previous;
        }
        return {
          dynamic,
          layoutArea,
          shape: {
            width,
            height,
            radius,
            bevel,
            inset,
            refraction,
            dispersion,
            singlePass,
          },
        };
      });
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(element);
    return () => observer?.disconnect();
  }, [context.refractionEnabled, level]);

  useLayoutEffect(() => {
    const element = elementRef.current;
    if (!element || overlayRim) return;
    const surface: RegisteredSurface = {
      element,
      variant,
      level,
      active,
      syncOptics: (optics?: GlassOptics) => {
        if (context.refractionEnabled && measurementRef.current?.shape && imageRef.current) {
          syncSurfaceOptics(element, measurementRef.current.shape, optics, imageRef.current);
        }
      },
    };
    context.register(surfaceId, surface);
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(() => context.notifySurfaceResize(surfaceId));
    observer?.observe(element);
    return () => {
      observer?.disconnect();
      context.unregister(surfaceId);
    };
  }, [active, context, level, overlayRim, surfaceId, variant]);

  const theme = useContext(GlassThemeContext);

  const showPrismLines = Boolean(shape && (level.filterTier === "single" || (!useRgb && level.name !== "bar")));

  return (
    <div
      {...attributes}
      ref={elementRef}
      className={cn("vx-glass-surface", `vx-glass-surface--${variant}`, className)}
      style={{
        ...style,
        "--vx-glass-refraction": image ? `url("#${filterId}")` : undefined,
      } as CSSProperties}
      data-glass-variant={variant}
      data-glass-level={level.name}
      data-glass-dynamic={isDynamic ? "true" : "false"}
      data-visual-owner={overlayRim ? "overlay" : "lens"}
      data-glass-refraction={image ? "curvature" : "none"}
      data-glass-container={container ? "true" : undefined}
    >
      {image && shape ? (
        <LiquidRefractionDefs id={filterId} shape={shape} image={image} useRgb={useRgb} />
      ) : null}
      {isDynamic ? (
        <div className="vx-glass-surface__optic" aria-hidden="true">
          {image && shape ? (
            <LensReflection
              id={filterId}
              shape={shape}
              level={level}
              showPrismLines={showPrismLines}
              theme={theme}
            />
          ) : null}
        </div>
      ) : image && shape ? (
        <LensReflection
          id={filterId}
          shape={shape}
          level={level}
          showPrismLines={showPrismLines}
          theme={theme}
        />
      ) : null}
      {children}
    </div>
  );
}
