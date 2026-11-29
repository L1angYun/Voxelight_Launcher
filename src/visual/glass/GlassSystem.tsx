import {
  Fragment,
  createContext,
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
import { relativeRect, intersectRects, lensBoundaryPath, lensChromaticScales, type CurvatureGeometry } from "./geometry";
import { advanceSpring, createSpring, glintTargetAngle, isMoving, snapSpring, type SpringState, type SpringTuning } from "./jelly";
import { readGlassOptics } from "./optics";
import { clearCurvatureMapCache, curvatureMapImage } from "./refractionImage";
import { resetSurfaceOptics, syncSurfaceOptics } from "./liveOptics";
import { createGlassRenderer } from "./renderer";
import type { GlassMode, GlassOptics, GlassQuality, GlassRenderer, GlassSurfaceModel, GlassVariant } from "./types";
import { getAmbientBusyness, subscribeAmbientState } from "../ambient/ambientController";
import { cn } from "../../lib/utils";
import { DEFAULT_ACCENT } from "../../design/accent";
import "./glass.css";

const presets: Record<GlassVariant, {
  radius: number;
  opacity: number;
  tint: { dark: readonly [number, number]; light: readonly [number, number] };
}> = {
  nav: { radius: 22, opacity: 0.32, tint: { dark: [0.20, 0.32], light: [0.22, 0.32] } },
  control: { radius: 999, opacity: 0.28, tint: { dark: [0.18, 0.28], light: [0.20, 0.28] } },
  dialog: { radius: 20, opacity: 0.64, tint: { dark: [0.42, 0.64], light: [0.44, 0.64] } },
  toast: { radius: 16, opacity: 0.54, tint: { dark: [0.34, 0.52], light: [0.38, 0.54] } },
};

interface RegisteredSurface {
  element: HTMLElement;
  variant: GlassVariant;
  active: boolean;
  syncOptics?: (optics?: GlassOptics) => void;
}

interface GlassContextValue {
  register: (id: string, surface: RegisteredSurface) => void;
  unregister: (id: string) => void;
  refractionEnabled: boolean;
}

const GlassContext = createContext<GlassContextValue | null>(null);

function LiquidRefractionDefs({ id, shape, image }: { id: string; shape: CurvatureGeometry; image: string }) {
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
          <feImage data-vx-curvature href={image} x="0" y="0" width={shape.width} height={shape.height}
            preserveAspectRatio="none" result="curvature" />
          {lensChromaticScales(0, 0, shape.refraction, shape.dispersion).map((scale, channel) => <Fragment key={channel}>
            <feDisplacementMap data-vx-channel={channel} in="SourceGraphic" in2="curvature" scale={scale}
              xChannelSelector="R" yChannelSelector="G" result={`refracted-${channel}`} />
            <feColorMatrix in={`refracted-${channel}`} type="matrix" result={`channel-${channel}`}
              values={`${channel === 0 ? 1 : 0} 0 0 0 0  0 ${channel === 1 ? 1 : 0} 0 0 0  0 0 ${channel === 2 ? 1 : 0} 0 0  0 0 0 1 0`} />
          </Fragment>)}
          <feComposite in="channel-0" in2="channel-1" operator="arithmetic" k2="1" k3="1" result="redGreen" />
          <feComposite in="redGreen" in2="channel-2" operator="arithmetic" k2="1" k3="1" />
        </filter>
      </defs>
    </svg>
  );
}

function LensReflection({ id, shape }: { id: string; shape: CurvatureGeometry }) {
  const path = lensBoundaryPath(shape);
  return <svg className="vx-lens-reflection" viewBox={`0 0 ${shape.width} ${shape.height}`} aria-hidden="true" focusable="false">
    <defs>
      <linearGradient id={`${id}-light`} data-vx-reflection x1="12%" y1="-8%" x2="88%" y2="108%">
        <stop offset="0" stopColor="white" stopOpacity="0.86" />
        <stop offset="0.27" stopColor="white" stopOpacity="0.3" />
        <stop offset="0.52" stopColor="white" stopOpacity="0" />
        <stop offset="0.82" stopColor="white" stopOpacity="0.04" />
        <stop offset="1" stopColor="white" stopOpacity="0.18" />
      </linearGradient>
      <filter id={`${id}-soft`} x="-15%" y="-15%" width="130%" height="130%"><feGaussianBlur stdDeviation="2.2" /></filter>
    </defs>
    <path data-vx-contour data-vx-glint="soft" d={path} fill="none" stroke={`url(#${id}-light)`} strokeWidth="10"
      filter={`url(#${id}-soft)`} />
    <path data-vx-contour data-vx-glint="crisp" d={path} fill="none" stroke={`url(#${id}-light)`} strokeWidth="1.15" />
    {/* The surface clips at this contour. A centered 2px stroke leaves the
        requested 1px boundary inside the real, spring-driven silhouette. */}
    <path data-vx-contour data-vx-boundary d={path} fill="none"
      stroke="var(--vx-lens-boundary, transparent)" strokeWidth="2" />
  </svg>;
}

const GLINT_SPRING: SpringTuning = { stiffness: 220, damping: 24 };
const GLINT_PRESS_BOOST = 1.3;

interface GlintSpringEntry {
  angle: SpringState;
  boost: SpringState;
}

function applySurfaceGlint(element: HTMLElement, angleDeg: number, boost: number): void {
  const svg = element.querySelector<SVGSVGElement>("svg.vx-lens-reflection");
  if (!svg) return;
  const nextGlint = boost.toFixed(3);
  if (svg.style.getPropertyValue("--vx-lens-glint") !== nextGlint) {
    svg.style.setProperty("--vx-lens-glint", nextGlint);
  }
  const gradient = svg.querySelector<SVGLinearGradientElement>("linearGradient[data-vx-reflection]");
  if (!gradient) return;
  const transform = `rotate(${angleDeg.toFixed(2)} 0.5 0.5)`;
  if (gradient.getAttribute("gradientTransform") !== transform) {
    gradient.setAttribute("gradientTransform", transform);
  }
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
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rendererRef = useRef<GlassRenderer | null>(null);
  const surfacesRef = useRef(new Map<string, RegisteredSurface>());
  const preferencesRef = useRef({ reducedMotion, reducedTransparency, highContrast });
  preferencesRef.current = { reducedMotion, reducedTransparency, highContrast };
  const intersectingRef = useRef(true);
  const pointerRef = useRef({ x: -1, y: -1 });
  const glintClientRef = useRef<{ x: number; y: number } | null>(null);
  const glintFocusRef = useRef<HTMLElement | null>(null);
  const glintPressedIdRef = useRef<string | null>(null);
  const glintSpringsRef = useRef(new Map<string, GlintSpringEntry>());
  const glintRafRef = useRef<number | null>(null);
  const glintLastFrameRef = useRef<number | null>(null);
  const [nativeMode, setNativeMode] = useState<GlassMode>("full");
  const [surfaceCount, setSurfaceCount] = useState(0);
  const mode = reducedTransparency || highContrast ? "fallback" : nativeMode;
  const glintActiveRef = useRef(false);
  glintActiveRef.current = effects === "full" && mode === "full" && !reducedMotion && !reducedTransparency && !highContrast;

  const resetAllGlints = useCallback(() => {
    if (glintRafRef.current !== null) {
      window.cancelAnimationFrame(glintRafRef.current);
      glintRafRef.current = null;
    }
    glintLastFrameRef.current = null;
    for (const entry of glintSpringsRef.current.values()) {
      snapSpring(entry.angle, 0);
      snapSpring(entry.boost, 1);
    }
    for (const surface of surfacesRef.current.values()) {
      applySurfaceGlint(surface.element, 0, 1);
    }
  }, []);

  const stepGlint = useCallback((now: number) => {
    glintRafRef.current = null;
    if (!glintActiveRef.current || document.hidden) {
      resetAllGlints();
      return;
    }
    const dt = glintLastFrameRef.current === null ? 1 / 60 : Math.min(0.08, Math.max(0, (now - glintLastFrameRef.current) / 1000));
    glintLastFrameRef.current = now;
    let source = glintClientRef.current;
    if (!source && glintFocusRef.current?.isConnected) {
      const rect = glintFocusRef.current.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        source = { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
      }
    }
    let anyMoving = false;
    for (const [id, surface] of surfacesRef.current) {
      let entry = glintSpringsRef.current.get(id);
      if (!entry) {
        entry = { angle: createSpring(0), boost: createSpring(1) };
        glintSpringsRef.current.set(id, entry);
      }
      entry.angle.goal = surface.active ? glintTargetAngle(source, surface.element.getBoundingClientRect()) : 0;
      entry.boost.goal = surface.active && glintPressedIdRef.current === id ? GLINT_PRESS_BOOST : 1;
      advanceSpring(entry.angle, dt, GLINT_SPRING);
      advanceSpring(entry.boost, dt, GLINT_SPRING);
      applySurfaceGlint(surface.element, entry.angle.position, entry.boost.position);
      if (isMoving(entry.angle) || isMoving(entry.boost)) anyMoving = true;
    }
    for (const id of glintSpringsRef.current.keys()) {
      if (!surfacesRef.current.has(id)) glintSpringsRef.current.delete(id);
    }
    if (anyMoving) {
      glintRafRef.current = window.requestAnimationFrame(stepGlint);
    } else {
      glintLastFrameRef.current = null;
    }
  }, [resetAllGlints]);

  const kickGlint = useCallback(() => {
    if (!glintActiveRef.current || document.hidden || glintRafRef.current !== null || surfacesRef.current.size === 0) return;
    glintRafRef.current = window.requestAnimationFrame(stepGlint);
  }, [stepGlint]);

  const updateFrame = useCallback(() => {
    const preferences = preferencesRef.current;
    rendererRef.current?.update({
      time: performance.now(),
      accent: getComputedStyle(rootRef.current ?? document.documentElement)
        .getPropertyValue("--accent")
        .trim() || DEFAULT_ACCENT,
      motion: !preferences.reducedMotion && !preferences.reducedTransparency && !preferences.highContrast,
      light: document.documentElement.dataset.theme === "light",
      pointer: pointerRef.current,
    });
  }, []);

  const syncPause = useCallback(() => {
    const preferences = preferencesRef.current;
    rendererRef.current?.pause(document.hidden || !intersectingRef.current ||
      preferences.reducedMotion || preferences.reducedTransparency || preferences.highContrast);
  }, []);

  const syncSurface = useCallback((id: string, surface: RegisteredSurface) => {
    const root = rootRef.current;
    const renderer = rendererRef.current;
    if (!root || !renderer) return;
    const preset = presets[surface.variant];
    const theme = document.documentElement.dataset.theme === "light" ? "light" : "dark";
    const [tintBase, tintMax] = preset.tint[theme];
    const clientRect = surface.element.getBoundingClientRect();
    const busy = getAmbientBusyness(clientRect);
    const nextTint = (tintBase + (tintMax - tintBase) * busy).toFixed(3);
    if (surface.element.style.getPropertyValue("--vx-glass-tint") !== nextTint) {
      surface.element.style.setProperty("--vx-glass-tint", nextTint);
    }
    const rootBounds = root.getBoundingClientRect();
    const rect = relativeRect(rootBounds, clientRect);
    let clip = rect;
    for (let parent = surface.element.parentElement; parent && parent !== root; parent = parent.parentElement) {
      const style = getComputedStyle(parent);
      if (/(auto|scroll|hidden|clip)/.test(`${style.overflow} ${style.overflowX} ${style.overflowY}`)) {
        clip = intersectRects(clip, relativeRect(rootBounds, parent.getBoundingClientRect()));
      }
    }
    const optics = readGlassOptics(surface.element);
    surface.syncOptics?.(optics);
    const model: GlassSurfaceModel = {
      id,
      rect,
      clip,
      radius: Number.parseFloat(getComputedStyle(surface.element).borderTopLeftRadius) || preset.radius,
      variant: surface.variant,
      active: surface.active,
      opacity: preset.opacity,
      ...(optics ? { optics } : {}),
    };
    renderer.upsert(model);
  }, []);

  const syncAllTints = useCallback(() => {
    for (const surface of surfacesRef.current.values()) {
      const theme = document.documentElement.dataset.theme === "light" ? "light" : "dark";
      const [tintBase, tintMax] = presets[surface.variant].tint[theme];
      const busy = getAmbientBusyness(surface.element.getBoundingClientRect());
      const nextTint = (tintBase + (tintMax - tintBase) * busy).toFixed(3);
      if (surface.element.style.getPropertyValue("--vx-glass-tint") !== nextTint) {
        surface.element.style.setProperty("--vx-glass-tint", nextTint);
      }
    }
  }, []);

  // A control that publishes live deformation is measured again on every frame,
  // so the glass follows its spring-driven position, bend and pressure.
  const syncLiveSurfaces = useCallback(() => {
    for (const [id, surface] of surfacesRef.current) {
      if (readGlassOptics(surface.element)) syncSurface(id, surface);
    }
  }, [syncSurface]);

  const register = useCallback((id: string, surface: RegisteredSurface) => {
    surfacesRef.current.set(id, surface);
    setSurfaceCount(surfacesRef.current.size);
    syncSurface(id, surface);
  }, [syncSurface]);

  const unregister = useCallback((id: string) => {
    surfacesRef.current.delete(id);
    glintSpringsRef.current.delete(id);
    if (glintPressedIdRef.current === id) glintPressedIdRef.current = null;
    setSurfaceCount(surfacesRef.current.size);
    rendererRef.current?.remove(id);
  }, []);

  useEffect(() => {
    const root = rootRef.current;
    const canvas = canvasRef.current;
    if (!root || !canvas) return;
    const renderer = createGlassRenderer(canvas, { onModeChange: setNativeMode, beforeFrame: syncLiveSurfaces, drawSurfaces: false, initialQuality: effects });
    rendererRef.current = renderer;
    setNativeMode(renderer.mode);
    renderer.setQuality(effects);
    // Refraction is supplied by the browser's actual backdrop. The legacy
    // programmatic image prop must never masquerade as the live page behind it.
    renderer.setBackground(null);
    const resize = () => {
      const bounds = root.getBoundingClientRect();
      renderer.resize(bounds.width, bounds.height, window.devicePixelRatio || 1);
      for (const [id, surface] of surfacesRef.current) syncSurface(id, surface);
      updateFrame();
    };
    const syncPositions = () => {
      for (const [id, surface] of surfacesRef.current) syncSurface(id, surface);
      updateFrame();
    };
    resize();
    const resizeObserver = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resize);
    resizeObserver?.observe(root);
    const intersectionObserver =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver(([entry]) => {
            intersectingRef.current = entry.isIntersecting;
            syncPause();
          });
    intersectionObserver?.observe(root);
    const onVisibility = () => {
      syncPause();
      if (document.hidden) resetAllGlints();
      else {
        syncPositions();
        kickGlint();
      }
    };
    const onPointer = (event: PointerEvent) => {
      const bounds = root.getBoundingClientRect();
      pointerRef.current = { x: (event.clientX - bounds.left) / Math.max(1, bounds.width), y: 1 - (event.clientY - bounds.top) / Math.max(1, bounds.height) };
      glintClientRef.current = { x: event.clientX, y: event.clientY };
      kickGlint();
      updateFrame();
    };
    const onPointerLeave = () => {
      pointerRef.current = { x: -1, y: -1 };
      glintClientRef.current = null;
      glintPressedIdRef.current = null;
      kickGlint();
      updateFrame();
    };
    const onPointerDown = (event: PointerEvent) => {
      if (!(event.target instanceof Node)) return;
      for (const [id, surface] of surfacesRef.current) {
        if (surface.element.contains(event.target)) {
          glintPressedIdRef.current = id;
          kickGlint();
          return;
        }
      }
    };
    const onPointerRelease = () => {
      if (glintPressedIdRef.current !== null) {
        glintPressedIdRef.current = null;
        kickGlint();
      }
    };
    const onFocusIn = (event: FocusEvent) => {
      if (!(event.target instanceof HTMLElement)) return;
      glintFocusRef.current = event.target;
      kickGlint();
    };
    const onFocusOut = (event: FocusEvent) => {
      if (!event.relatedTarget || !(event.relatedTarget instanceof Node) || !root.contains(event.relatedTarget)) {
        glintFocusRef.current = null;
        kickGlint();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    root.addEventListener("pointermove", onPointer, { passive: true });
    root.addEventListener("pointerleave", onPointerLeave);
    root.addEventListener("pointerdown", onPointerDown, { passive: true });
    window.addEventListener("pointerup", onPointerRelease);
    window.addEventListener("pointercancel", onPointerRelease);
    root.addEventListener("focusin", onFocusIn);
    root.addEventListener("focusout", onFocusOut);
    root.addEventListener("scroll", syncPositions, { capture: true, passive: true });
    const themeObserver = new MutationObserver(() => {
      syncAllTints();
      updateFrame();
    });
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "style"] });
    const unsubscribeAmbient = subscribeAmbientState(syncAllTints);
    const lastJellyPress = new WeakMap<HTMLElement, string>();
    const poseObserver = new MutationObserver((records) => {
      // Only spring publishers request frames. The material's own clip, PNG,
      // tint and reflection writes cannot recursively request another optical frame.
      const hasSpringChange = records.some(({ target }) => {
        if (!(target instanceof HTMLElement)) return false;
        const next = target.style.getPropertyValue("--jelly-press");
        const prev = lastJellyPress.get(target) ?? "";
        if (next === prev) return false;
        if (next === "") lastJellyPress.delete(target);
        else lastJellyPress.set(target, next);
        return next !== "";
      });
      if (hasSpringChange) updateFrame();
    });
    poseObserver.observe(root, { subtree: true, attributes: true, attributeFilter: ["style"] });
    return () => {
      resetAllGlints();
      resizeObserver?.disconnect();
      intersectionObserver?.disconnect();
      document.removeEventListener("visibilitychange", onVisibility);
      root.removeEventListener("pointermove", onPointer);
      root.removeEventListener("pointerleave", onPointerLeave);
      root.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointerup", onPointerRelease);
      window.removeEventListener("pointercancel", onPointerRelease);
      root.removeEventListener("focusin", onFocusIn);
      root.removeEventListener("focusout", onFocusOut);
      root.removeEventListener("scroll", syncPositions, true);
      themeObserver.disconnect();
      unsubscribeAmbient();
      poseObserver.disconnect();
      renderer.dispose();
      rendererRef.current = null;
    };
    // The provider owns one renderer for its lifetime; quality and accessibility
    // updates are applied by the effect below without recreating the context.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setQuality(effects);
    syncPause();
    syncAllTints();
    updateFrame();
  }, [effects, highContrast, reducedMotion, reducedTransparency, syncAllTints, syncPause, updateFrame]);

  useEffect(() => {
    if (!glintActiveRef.current) resetAllGlints();
    else kickGlint();
  }, [effects, highContrast, kickGlint, mode, reducedMotion, reducedTransparency, resetAllGlints]);

  useEffect(() => {
    syncAllTints();
    if (surfaceCount === 0 || mode !== "full" || effects !== "full" || reducedMotion || reducedTransparency || highContrast) {
      return;
    }
    const timer = window.setInterval(() => {
      if (!document.hidden) syncAllTints();
    }, 500);
    return () => window.clearInterval(timer);
  }, [effects, highContrast, mode, reducedMotion, reducedTransparency, surfaceCount, syncAllTints]);

  const refractionEnabled = mode === "full" && effects === "full";
  useEffect(() => {
    if (!refractionEnabled) clearCurvatureMapCache();
  }, [refractionEnabled]);
  const context = useMemo(() => ({ register, unregister, refractionEnabled }), [register, unregister, refractionEnabled]);

  return (
    <div
      ref={rootRef}
      className={cn("vx-glass-provider", className)}
      data-glass-mode={mode}
      data-glass-surface-count={surfaceCount}
      data-liquid-refraction="curvature"
    >
      <canvas ref={canvasRef} className="vx-glass-canvas" aria-hidden="true" />
      <GlassContext.Provider value={context}>
        <div className="vx-glass-content">{children}</div>
      </GlassContext.Provider>
    </div>
  );
}

export function GlassSurface({
  id,
  variant = "control",
  active = true,
  className,
  style,
  children,
}: {
  id?: string;
  variant?: GlassVariant;
  active?: boolean;
  className?: string;
  style?: CSSProperties;
  children?: ReactNode;
}) {
  const generatedId = useId();
  const surfaceId = id ?? `glass-${generatedId}`;
  const elementRef = useRef<HTMLDivElement>(null);
  const [shape, setShape] = useState<CurvatureGeometry | null>(null);
  const shapeRef = useRef(shape);
  shapeRef.current = shape;
  const context = useContext(GlassContext);
  if (!context) throw new Error("GlassSurface must be used inside GlassProvider");
  const filterId = `vx-liquid-refraction-${generatedId.replace(/[^a-zA-Z0-9_-]/g, "")}`;
  const image = useMemo(() => context.refractionEnabled && shape ? curvatureMapImage(shape) : null,
    [context.refractionEnabled, shape]);

  useLayoutEffect(() => {
    const element = elementRef.current;
    if (!element) return;
    if (image && shape) syncSurfaceOptics(element, shape, readGlassOptics(element));
    else resetSurfaceOptics(element);
  }, [image, shape]);

  useLayoutEffect(() => {
    const element = elementRef.current;
    return () => { if (element) resetSurfaceOptics(element); };
  }, []);

  useLayoutEffect(() => {
    const element = elementRef.current;
    if (!element || !context.refractionEnabled) return;
    const measure = () => {
      const bounds = element.getBoundingClientRect();
      // offsetWidth/Height ignore the spring's transform. A moving control
      // reuses its map; only an actual layout resize regenerates this image.
      const width = element.offsetWidth || bounds.width;
      const height = element.offsetHeight || bounds.height;
      if (width <= 0 || height <= 0) return;
      const computed = getComputedStyle(element);
      const radius = Number.parseFloat(computed.borderTopLeftRadius) || presets[variant].radius;
      const bevel = Number.parseFloat(computed.getPropertyValue("--vx-lens-edge-width")) || 20;
      const refraction = Number.parseFloat(computed.getPropertyValue("--vx-lens-refraction")) || 0.9;
      const rawDispersion = Number.parseFloat(computed.getPropertyValue("--vx-lens-dispersion"));
      const dispersion = Number.isFinite(rawDispersion) ? rawDispersion : 0.65;
      setShape((previous) => previous?.width === width && previous.height === height && previous.radius === radius
        && previous.bevel === bevel && previous.refraction === refraction && previous.dispersion === dispersion
        ? previous : { width, height, radius, bevel, inset: 3, refraction, dispersion });
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(element);
    return () => observer?.disconnect();
  }, [context.refractionEnabled, variant]);

  useLayoutEffect(() => {
    const element = elementRef.current;
    if (!element) return;
    const surface = { element, variant, active, syncOptics: (optics?: GlassOptics) => {
      if (context.refractionEnabled && shapeRef.current) syncSurfaceOptics(element, shapeRef.current, optics);
    } };
    context.register(surfaceId, surface);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => context.register(surfaceId, surface));
    observer?.observe(element);
    return () => {
      observer?.disconnect();
      context.unregister(surfaceId);
    };
  }, [active, context, surfaceId, variant]);

  return (
    <div
      ref={elementRef}
      className={cn("vx-glass-surface", `vx-glass-surface--${variant}`, className)}
      style={{ ...style, "--vx-glass-refraction": image ? `url("#${filterId}")` : undefined } as CSSProperties}
      data-glass-variant={variant}
      data-visual-owner="lens"
      data-glass-refraction={image ? "curvature" : "none"}
    >
      {image && shape ? <LiquidRefractionDefs id={filterId} shape={shape} image={image} /> : null}
      {image && shape ? <LensReflection id={filterId} shape={shape} /> : null}
      {children}
    </div>
  );
}
