import { advanceSpring, createSpring, glintTargetAngle, isMoving, snapSpring, type SpringState, type SpringTuning } from "./jelly";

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

export interface GlassGlintController {
  setActive: (active: boolean) => void;
  setPointer: (client: { x: number; y: number }) => void;
  clearPointer: () => void;
  onVisibilityChange: (hidden: boolean) => void;
  onSurfaceRemoved: (id: string) => void;
  reset: () => void;
  dispose: () => void;
}

/** Drives smooth pointer/focus/press specular glint rotation on registered lens reflections. */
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
  let pressedId: string | null = null;
  let rafId: number | null = null;
  let lastFrameMs: number | null = null;
  const springs = new Map<string, GlintSpringEntry>();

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
      applySurfaceGlint(surface.element, 0, 1);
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
    let source = pointerClient;
    if (!source && focusElement?.isConnected) {
      const rect = focusElement.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        source = { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
      }
    }
    const surfaces = getSurfaces();
    let anyMoving = false;
    for (const [id, surface] of surfaces) {
      let entry = springs.get(id);
      if (!entry) {
        entry = { angle: createSpring(0), boost: createSpring(1) };
        springs.set(id, entry);
      }
      entry.angle.goal = surface.active ? glintTargetAngle(source, surface.element.getBoundingClientRect()) : 0;
      entry.boost.goal = surface.active && pressedId === id ? GLINT_PRESS_BOOST : 1;
      advanceSpring(entry.angle, dt, GLINT_SPRING);
      advanceSpring(entry.boost, dt, GLINT_SPRING);
      applySurfaceGlint(surface.element, entry.angle.position, entry.boost.position);
      if (isMoving(entry.angle) || isMoving(entry.boost)) anyMoving = true;
    }
    for (const id of springs.keys()) {
      if (!surfaces.has(id)) springs.delete(id);
    }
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
    kick();
  };

  const onFocusOut = (event: FocusEvent) => {
    if (!event.relatedTarget || !(event.relatedTarget instanceof Node) || !root.contains(event.relatedTarget)) {
      focusElement = null;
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
      else kick();
    },
    onSurfaceRemoved(id) {
      springs.delete(id);
      if (pressedId === id) pressedId = null;
    },
    reset,
    dispose() {
      disposed = true;
      reset();
      root.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointerup", onPointerRelease);
      window.removeEventListener("pointercancel", onPointerRelease);
      root.removeEventListener("focusin", onFocusIn);
      root.removeEventListener("focusout", onFocusOut);
    },
  };
}
