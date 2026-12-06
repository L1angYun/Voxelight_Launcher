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
import {
  subscribeGlassCapability,
  type GlassCapabilitySubscription,
} from "./capability";
import {
  RIM_COUPLING_INTERVAL_MS,
  computeLightHighlightTint,
  computeRimTint,
  sampleAmbientFieldSamples,
  syncSurfaceRimTint,
} from "./rimCoupling";
import {
  setBackdropLuminanceProvider,
  solveSurfaceTint,
  type BackdropLuminanceProvider,
} from "./contrastTint";
import { subscribeAmbientState } from "../ambient/ambientController";
import type { GlassMode, GlassOptics, GlassQuality, GlassVariant } from "./types";
import { cn } from "../../lib/utils";
import { GlassContext, useOverlayGlass, type GlassContextValue, type RegisteredSurface, type RegisteredTintTarget } from "./glassContext";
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
  const coolPrismPath = showPrismLines ? lensBoundaryPath(shape, 0.5) : null;
  const warmPrismPath = showPrismLines ? lensBoundaryPath(shape, -0.5) : null;
  const topHighlightColor =
    theme === "light"
      ? "var(--vx-lens-light-highlight, var(--vx-lens-rim-tint, white))"
      : "var(--vx-lens-rim-tint, white)";
  const topStopOpacity = theme === "light" ? "0.35" : "0.86";
  const midStopOpacity = theme === "light" ? "0.18" : "0.3";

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
          <stop offset="0" stopColor={topHighlightColor} stopOpacity={topStopOpacity} />
          <stop offset="0.27" stopColor={topHighlightColor} stopOpacity={midStopOpacity} />
          <stop offset="0.52" stopColor="white" stopOpacity="0" />
          <stop offset="0.82" stopColor="white" stopOpacity="0.04" />
          <stop offset="1" stopColor="var(--vx-lens-rim-tint, white)" stopOpacity="0.18" />
        </linearGradient>
        <filter id={`${id}-soft`} x="-15%" y="-15%" width="130%" height="130%">
          <feGaussianBlur stdDeviation="2.2" />
        </filter>
      </defs>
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
  const glintControllerRef = useRef<GlassGlintController | null>(null);
  const surfacesRef = useRef(new Map<string, RegisteredSurface>());
  const tintTargetsRef = useRef(new Map<string, RegisteredTintTarget>());
  const tintFramesRef = useRef(new Map<string, number>());
  const tintSyncFrameRef = useRef<number | null>(null);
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
  const [surfaceCount, setSurfaceCount] = useState(0);

  const mode: GlassMode = reducedTransparency || highContrast ? "fallback" : effects === "lite" ? "lite" : nativeMode;
  const refractionEnabled = mode === "full" && effects === "full";
  const glintActive = refractionEnabled && !reducedMotion && !reducedTransparency && !highContrast;

  const currentTheme = (): "dark" | "light" => {
    const snapTheme = glassColourSource?.getSnapshot?.().theme;
    if (snapTheme === "dark" || snapTheme === "light") return snapTheme;
    return typeof document !== "undefined" && document.documentElement.dataset.theme === "light"
      ? "light"
      : "dark";
  };
  const [theme, setTheme] = useState<"dark" | "light">(currentTheme);

  const applyTintToElement = useCallback((element: HTMLElement, level: GlassLevelSpec) => {
    const theme = currentTheme();
    const bounds = element.getBoundingClientRect();
    const rect = { x: bounds.left, y: bounds.top, width: bounds.width, height: bounds.height };
    const solved = solveSurfaceTint({ level, theme, rect });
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
  }, []);

  const syncAllTints = useCallback(() => {
    for (const surface of surfacesRef.current.values()) {
      applyTintToElement(surface.element, surface.level);
    }
    for (const target of tintTargetsRef.current.values()) {
      if (target.overlay !== "rim") applyTintToElement(target.element, target.level);
    }
  }, [applyTintToElement]);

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
    for (const surface of surfacesRef.current.values()) {
      syncSurfaceRim(surface.element);
    }
    for (const target of tintTargetsRef.current.values()) {
      if (target.overlay) syncSurfaceRim(target.element, true);
    }
  }, [syncSurfaceRim]);

  // Theme/accent/ambient events arrive inside the React commit (and inside a
  // View Transition update callback). Re-measuring every glass surface there
  // chains layout reads and CSS writes into that commit; one frame later the
  // new theme is painted and the reads are free.
  const scheduleTintSync = useCallback(() => {
    if (tintSyncFrameRef.current !== null) return;
    if (typeof requestAnimationFrame === "undefined") {
      setTheme(currentTheme());
      syncAllTints();
      syncAllRimTints();
      return;
    }
    tintSyncFrameRef.current = requestAnimationFrame(() => {
      tintSyncFrameRef.current = null;
      if (document.hidden) return;
      // Theme re-render and all measured tints land together, off the commit.
      setTheme(currentTheme());
      syncAllTints();
      syncAllRimTints();
    });
  }, [syncAllRimTints, syncAllTints]);

  const syncSurface = useCallback((id: string, surface: RegisteredSurface) => {
    applyTintToElement(surface.element, surface.level);
    const optics = readGlassOptics(surface.element);
    if (optics) liveSurfacesRef.current.add(id);
    else liveSurfacesRef.current.delete(id);
    surface.syncOptics?.(optics);
  }, [applyTintToElement]);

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

  const register = useCallback((id: string, surface: RegisteredSurface) => {
    surfacesRef.current.set(id, surface);
    setSurfaceCount(surfacesRef.current.size);
    glintControllerRef.current?.invalidateRects();
    rebuildPoseObserver();
    syncSurface(id, surface);
    if (liveSurfacesRef.current.size > 0) scheduleLiveOptics();
  }, [rebuildPoseObserver, scheduleLiveOptics, syncSurface]);

  const unregister = useCallback((id: string) => {
    surfacesRef.current.delete(id);
    liveSurfacesRef.current.delete(id);
    glintControllerRef.current?.onSurfaceRemoved(id);
    setSurfaceCount(surfacesRef.current.size);
    rebuildPoseObserver();
  }, [rebuildPoseObserver]);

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

  useEffect(() => () => {
    for (const frame of tintFramesRef.current.values()) cancelAnimationFrame(frame);
    tintFramesRef.current.clear();
    if (tintSyncFrameRef.current !== null) cancelAnimationFrame(tintSyncFrameRef.current);
    tintSyncFrameRef.current = null;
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
      syncAllTints();
    };
    const resizeObserver = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(onLayoutShift);
    resizeObserver?.observe(root);

    const onVisibility = () => {
      glintController.onVisibilityChange(document.hidden);
      if (!document.hidden) {
        onLayoutShift();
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

    const themeObserver = new MutationObserver(() => {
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
    syncAllTints();
  }, [effects, highContrast, reducedMotion, reducedTransparency, syncAllTints]);

  useEffect(() => {
    glintControllerRef.current?.setActive(glintActive);
  }, [glintActive]);

  useEffect(() => {
    syncAllRimTints();
    if (!glintActive || surfaceCount === 0) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) syncAllRimTints();
    }, RIM_COUPLING_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [glintActive, surfaceCount, syncAllRimTints]);

  useEffect(() => {
    syncAllTints();
    if (surfaceCount === 0 || !refractionEnabled || reducedMotion || reducedTransparency || highContrast) {
      return;
    }
    const timer = window.setInterval(() => {
      if (!document.hidden) syncAllTints();
    }, 500);
    return () => window.clearInterval(timer);
  }, [highContrast, reducedMotion, reducedTransparency, refractionEnabled, surfaceCount, syncAllTints]);

  useEffect(() => {
    if (!refractionEnabled) clearCurvatureMapCache();
    else if (liveSurfacesRef.current.size > 0) scheduleLiveOptics();
  }, [refractionEnabled, scheduleLiveOptics]);

  const context = useMemo<GlassContextValue>(
    () => ({
      register,
      unregister,
      registerTintTarget,
      unregisterTintTarget,
      syncSurfaceRim,
      refractionEnabled,
      mode,
      theme,
    }),
    [mode, refractionEnabled, register, registerTintTarget, syncSurfaceRim, theme, unregister, unregisterTintTarget],
  );

  return (
    <div
      ref={rootRef}
      className={cn("vx-glass-provider", className)}
      data-glass-mode={mode}
      data-glass-surface-count={surfaceCount}
      data-liquid-refraction="curvature"
    >
      <GlassContext.Provider value={context}>
        <div className="vx-glass-content">{children}</div>
      </GlassContext.Provider>
    </div>
  );
}

export function GlassSurface({
  id,
  variant = "lens",
  active = true,
  overlayRim = false,
  className,
  style,
  children,
  ...attributes
}: Omit<React.HTMLAttributes<HTMLDivElement>, "id"> & {
  id?: string;
  variant?: GlassVariant;
  active?: boolean;
  overlayRim?: boolean;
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
      context.syncSurfaceRim(element);
    } else {
      resetSurfaceOptics(element);
    }
  }, [context, image, shape]);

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
        : new ResizeObserver(() => context.register(surfaceId, surface));
    observer?.observe(element);
    return () => {
      observer?.disconnect();
      context.unregister(surfaceId);
    };
  }, [active, context, level, overlayRim, surfaceId, variant]);

  const theme = context.theme;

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
