import {
  advanceSpring,
  createSpring,
  glintTargetAngle,
  isMoving,
  nearestTurn,
  snapSpring,
  type SpringState,
  type SpringTuning,
} from "./jelly";

const GLINT_SPRING: SpringTuning = { stiffness: 220, damping: 24 };
const GLINT_PRESS_BOOST = 1.3;

export interface GlintSurfaceView {
  element: HTMLElement;
  active: boolean;
}

interface GlintSpringEntry {
  angle: SpringState;
  boost: SpringState;
}

interface CachedSurfaceDom {
  svg: SVGSVGElement | null;
  gradient: SVGLinearGradientElement | null;
}

function resolveSurfaceDom(
  element: HTMLElement,
  domCache: WeakMap<HTMLElement, CachedSurfaceDom>,
): CachedSurfaceDom {
  const cached = domCache.get(element);
  if (cached && cached.svg?.isConnected) return cached;
  const svg = element.querySelector<SVGSVGElement>("svg.vx-lens-reflection");
  const gradient = svg?.querySelector<SVGLinearGradientElement>("linearGradient[data-vx-reflection]") ?? null;
  const entry = { svg, gradient };
  if (svg) domCache.set(element, entry);
  return entry;
}

function applySurfaceGlint(
  element: HTMLElement,
  angleDeg: number,
  boost: number,
  domCache: WeakMap<HTMLElement, CachedSurfaceDom>,
): void {
  const { svg, gradient } = resolveSurfaceDom(element, domCache);
  if (!svg) return;
  const nextGlint = boost.toFixed(3);
  if (svg.style.getPropertyValue("--vx-lens-glint") !== nextGlint) {
    svg.style.setProperty("--vx-lens-glint", nextGlint);
  }
  if (!gradient) return;
  const transform = `rotate(${angleDeg.toFixed(2)} 0.5 0.5)`;
  if (gradient.getAttribute("gradientTransform") !== transform) {
    gradient.setAttribute("gradientTransform", transform);
  }
}

export interface GlassGlintController {
  setActive: (active: boolean) => void;
  setPointer: (client: { x: number; y: number }) => void;
  clearPointer: () => void;
  onVisibilityChange: (hidden: boolean) => void;
  onSurfaceRemoved: (id: string) => void;
  invalidateRects: () => void;
  reset: () => void;
  dispose: () => void;
}

/**
 * Drives smooth pointer/focus/press specular glint rotation on registered lens reflections.
 * Caches surface DOMRects across frames (invalidated on scroll/resize/RO) and batches all
 * DOM reads before all DOM writes to eliminate layout thrashing.
 */
export function createGlassGlintController({
  root,
  getSurfaces,
}: {
  root: HTMLElement;
  getSurfaces: () => Map<string, GlintSurfaceView>;
}): GlassGlintController {
  let active = false;
  let disposed = false;
  let pointerClient: { x: number; y: number } | null = null;
  let focusElement: HTMLElement | null = null;
  let focusRect: DOMRect | null = null;
  let pressedId: string | null = null;
  let rafId: number | null = null;
  let lastFrameMs: number | null = null;
  const springs = new Map<string, GlintSpringEntry>();
  const rectCache = new Map<string, DOMRect>();
  const domCache = new WeakMap<HTMLElement, CachedSurfaceDom>();
  const pendingWrites: Array<{ element: HTMLElement; angle: number; boost: number }> = [];

  const invalidateRects = () => {
    rectCache.clear();
    focusRect = null;
  };

  const reset = () => {
    if (rafId !== null) {
      window.cancelAnimationFrame(rafId);
      rafId = null;
    }
    lastFrameMs = null;
    for (const entry of springs.values()) {
      snapSpring(entry.angle, 0);
      snapSpring(entry.boost, 1);
    }
    for (const surface of getSurfaces().values()) {
      applySurfaceGlint(surface.element, 0, 1, domCache);
    }
  };

  const step = (now: number) => {
    rafId = null;
    if (disposed || !active || document.hidden) {
      reset();
      return;
    }
    const dt = lastFrameMs === null ? 1 / 60 : Math.min(0.08, Math.max(0, (now - lastFrameMs) / 1000));
    lastFrameMs = now;

    // Phase 1: Read all cached/missing rects before any DOM style/attribute writes.
    let source = pointerClient;
    if (!source && focusElement?.isConnected) {
      focusRect ??= focusElement.getBoundingClientRect();
      if (focusRect.width > 0 && focusRect.height > 0) {
        source = { x: focusRect.left + focusRect.width / 2, y: focusRect.top + focusRect.height / 2 };
      }
    }

    const surfaces = getSurfaces();
    pendingWrites.length = 0;
    let anyMoving = false;

    for (const [id, surface] of surfaces) {
      let rect = rectCache.get(id);
      if (!rect) {
        rect = surface.element.getBoundingClientRect();
        rectCache.set(id, rect);
      }
      let entry = springs.get(id);
      if (!entry) {
        entry = { angle: createSpring(0), boost: createSpring(1) };
        springs.set(id, entry);
      }
      // The light turns the short way round, so a pointer crossing the corner
      // opposite the rest light does not send it spinning back the long way.
      entry.angle.goal = nearestTurn(surface.active ? glintTargetAngle(source, rect) : 0, entry.angle.position);
      entry.boost.goal = surface.active && pressedId === id ? GLINT_PRESS_BOOST : 1;
      advanceSpring(entry.angle, dt, GLINT_SPRING);
      advanceSpring(entry.boost, dt, GLINT_SPRING);
      // Once settled, bring a light that has gone round a few times back into
      // one turn; rotate() draws the same either way.
      if (!isMoving(entry.angle) && Math.abs(entry.angle.position) > 180) {
        snapSpring(entry.angle, nearestTurn(entry.angle.position, 0));
      }
      pendingWrites.push({
        element: surface.element,
        angle: entry.angle.position,
        boost: entry.boost.position,
      });
      if (isMoving(entry.angle) || isMoving(entry.boost)) anyMoving = true;
    }

    for (const id of springs.keys()) {
      if (!surfaces.has(id)) {
        springs.delete(id);
        rectCache.delete(id);
      }
    }

    // Phase 2: Commit all SVG/style writes after reads complete.
    for (let i = 0; i < pendingWrites.length; i += 1) {
      const item = pendingWrites[i];
      applySurfaceGlint(item.element, item.angle, item.boost, domCache);
    }
    pendingWrites.length = 0;

    if (anyMoving) {
      rafId = window.requestAnimationFrame(step);
    } else {
      lastFrameMs = null;
    }
  };

  const kick = () => {
    if (disposed || !active || document.hidden || rafId !== null || getSurfaces().size === 0) return;
    rafId = window.requestAnimationFrame(step);
  };

  const onPointerDown = (event: PointerEvent) => {
    if (!(event.target instanceof Node)) return;
    for (const [id, surface] of getSurfaces()) {
      if (surface.element.contains(event.target)) {
        pressedId = id;
        kick();
        return;
      }
    }
  };

  const onPointerRelease = () => {
    if (pressedId !== null) {
      pressedId = null;
      kick();
    }
  };

  const onFocusIn = (event: FocusEvent) => {
    if (!(event.target instanceof HTMLElement)) return;
    focusElement = event.target;
    focusRect = null;
    kick();
  };

  const onFocusOut = (event: FocusEvent) => {
    if (!event.relatedTarget || !(event.relatedTarget instanceof Node) || !root.contains(event.relatedTarget)) {
      focusElement = null;
      focusRect = null;
      kick();
    }
  };

  root.addEventListener("pointerdown", onPointerDown, { passive: true });
  window.addEventListener("pointerup", onPointerRelease);
  window.addEventListener("pointercancel", onPointerRelease);
  root.addEventListener("focusin", onFocusIn);
  root.addEventListener("focusout", onFocusOut);

  return {
    setActive(nextActive) {
      active = nextActive;
      if (!active) reset();
      else kick();
    },
    setPointer(client) {
      pointerClient = client;
      kick();
    },
    clearPointer() {
      pointerClient = null;
      pressedId = null;
      kick();
    },
    onVisibilityChange(hidden) {
      if (hidden) reset();
      else {
        invalidateRects();
        kick();
      }
    },
    onSurfaceRemoved(id) {
      springs.delete(id);
      rectCache.delete(id);
      if (pressedId === id) pressedId = null;
    },
    invalidateRects,
    reset,
    dispose() {
      disposed = true;
      reset();
      rectCache.clear();
      root.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointerup", onPointerRelease);
      window.removeEventListener("pointercancel", onPointerRelease);
      root.removeEventListener("focusin", onFocusIn);
      root.removeEventListener("focusout", onFocusOut);
    },
  };
}
