// SPDX-License-Identifier: GPL-3.0-only
// One foreground point pool: pointer orbit, corner brackets on a control, then back.
import { DOT_SUBSTEP_SECONDS, DotField, seededRandom } from "./dots";
import { DEFAULT_ACCENT } from "../../design/accent";
import { isThemeTransitionActive, onThemeTransitionSettled } from "../../design/themeTransition";
import { MOTION } from "../../design/motion";
import { bracketPoints, LATTICE, LATTICE_CONTOUR_OUTSET_PX, LATTICE_POINT_BUDGET, paintSquares, snapCenter } from "./grammar";

export const CURSOR_HALO_POINT_COUNT = 30;
export const CURSOR_HALO_RADIUS_PX = MOTION.cursor.radiusPx;
export const CURSOR_HALO_OUTSET_PX = LATTICE_CONTOUR_OUTSET_PX;
const CANVAS_PAD = CURSOR_HALO_OUTSET_PX + 4;
/** Room for a dot's radius (heated dots grow) around the farthest dot. */
const DOT_MARGIN = 6;
/** Bitmap sizes snap to this step so a moving pointer rarely reallocates it. */
const CANVAS_STEP = 32;
const MAX_BITMAP_PIXELS = 512 * 1024 / 4;
const TWO_PI = Math.PI * 2;
const CONTROLS = [
  "a[href]",
  "button:not([disabled])",
  "[role='tab']",
  "[role='switch']",
  "[role='option']",
  "[role='combobox']",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[data-halo]",
].join(",");
const BLOCKED = "[data-no-halo],[data-no-cursor-halo],[inert]";
// The same controls without the :not([disabled]) filters, to notice unavailable ones.
const CONTROLS_ANY = CONTROLS.replace(/:not\(\[disabled\]\)/g, "");
const HOVER_BLOCKED = "[data-selected],[aria-current='page']";

type SavedStyle = {
  element: HTMLElement;
  property: string;
  value: string;
  priority: string;
};

function saveStyle(element: HTMLElement, property: string): SavedStyle {
  return {
    element,
    property,
    value: element.style.getPropertyValue(property),
    priority: element.style.getPropertyPriority(property),
  };
}

function restoreStyle(saved: SavedStyle | null) {
  if (!saved) return;
  if (saved.value)
    saved.element.style.setProperty(
      saved.property,
      saved.value,
      saved.priority,
    );
  else saved.element.style.removeProperty(saved.property);
}

function frameOf(element: Element): HTMLElement | null {
  for (const child of element.children) {
    if (
      child instanceof HTMLElement &&
      child.classList.contains("vx-lattice-frame")
    )
      return child;
  }
  return null;
}

function nativeLayer(source: EventTarget | null): boolean {
  // A document canvas cannot paint above native top-layer surfaces. Keep their
  // own focus/frame intact rather than claim a contour the user cannot see.
  return (
    source instanceof Element &&
    Boolean(source.closest("dialog[open],[popover]"))
  );
}

function usable(element: Element, mode: "pointer" | "keyboard" = "pointer"): boolean {
  const blocked = mode === "pointer" ? `${BLOCKED},${HOVER_BLOCKED}` : BLOCKED;
  if (
    element.closest(`${blocked},[aria-hidden='true'],[aria-disabled='true']`) ||
    element.matches(":disabled")
  )
    return false;
  const style = getComputedStyle(element);
  const bounds = element.getBoundingClientRect();
  return (
    style.display !== "none" &&
    style.visibility !== "hidden" &&
    bounds.width > 0 &&
    bounds.height > 0
  );
}

function resolveTarget(source: EventTarget | null, mode: "pointer" | "keyboard" = "pointer"): HTMLElement | null {
  const element = source instanceof Element ? source : null;
  const blocked = mode === "pointer" ? `${BLOCKED},${HOVER_BLOCKED}` : BLOCKED;
  if (
    !element ||
    nativeLayer(element) ||
    element.closest(blocked) ||
    element.closest("iframe")
  )
    return null;
  // A card is the interaction surface even when its inner icon/button is hit.
  for (
    let parent: Element | null = element;
    parent;
    parent = parent.parentElement
  ) {
    if (
      parent instanceof HTMLElement &&
      parent.dataset.visualOwner === "lattice" &&
      frameOf(parent) &&
      usable(parent, mode)
    )
      return parent;
  }
  // Standalone Lens surfaces keep their glass response as the main effect.
  if (element.closest("[data-visual-owner='lens'],.vx-glass-surface"))
    return null;
  const control = element.closest(CONTROLS);
  return control instanceof HTMLElement && usable(control, mode) ? control : null;
}

export interface CursorHalo {
  dispose(): void;
  setEnabled(enabled: boolean): void;
}

export function mountCursorHalo(container: HTMLElement): CursorHalo | null {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function")
    return null;
  const fine = window.matchMedia("(any-pointer: fine)");
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  const contrast = window.matchMedia("(prefers-contrast: more)");
  const forced = window.matchMedia("(forced-colors: active)");
  if (!fine.matches || reduced.matches || contrast.matches || forced.matches)
    return null;

  const canvas = document.createElement("canvas");
  canvas.className = "vx-cursor-halo";
  canvas.setAttribute("aria-hidden", "true");
  canvas.dataset.haloPoints = String(CURSOR_HALO_POINT_COUNT);
  canvas.dataset.haloState = "inactive";
  canvas.style.cssText =
    "position:fixed;top:0;left:0;pointer-events:none;z-index:var(--z-top);will-change:transform;image-rendering:pixelated";
  let context: CanvasRenderingContext2D | null;
  try {
    context = canvas.getContext("2d");
  } catch {
    return null;
  }
  if (!context) return null;
  const g = context;
  container.append(canvas);
  const dots = new DotField(LATTICE_POINT_BUDGET, seededRandom(42));
  dots.activeCount = CURSOR_HALO_POINT_COUNT;
  const squareX = new Float32Array(LATTICE_POINT_BUDGET);
  const squareY = new Float32Array(LATTICE_POINT_BUDGET);
  const orbit = Array.from({ length: CURSOR_HALO_POINT_COUNT }, (_, i) => {
    const angle = i * TWO_PI / CURSOR_HALO_POINT_COUNT;
    return { x: Math.cos(angle) * (CURSOR_HALO_RADIUS_PX - 2), y: Math.sin(angle) * (CURSOR_HALO_RADIUS_PX - 2) };
  });
  dots.stiffness = MOTION.cursor.stiffness;
  dots.damping = MOTION.cursor.damping;

  let enabled = true;
  let disposed = false;
  let initialized = false;
  let inside = false;
  let px = 0;
  let py = 0;
  // Where the pointer was when the dots last moved with it.
  let carriedX = 0;
  let carriedY = 0;
  let previousTime: number | null = null;
  let frame: number | null = null;
  let target: HTMLElement | null = null;
  let pointerElement: Element | null = null;
  let keyboardElement: HTMLElement | null = null;
  let keyboardNavigation = false;
  let opacity = 1;
  let opacityFrom = 1;
  let opacityGoal = 1;
  let fadeStartedAt = 0;
  let fadeMs: number = MOTION.cursor.lensFadeMs;
  // A free orbit (no control under the pointer) fades once the pointer rests:
  // a still ring of dots in empty space reads as a loading spinner.
  let resting = false;
  let restTimer: ReturnType<typeof setTimeout> | null = null;
  let ownedCard: HTMLElement | null = null;
  let savedFrame: SavedStyle | null = null;
  let savedOutline: SavedStyle | null = null;
  let savedHalo: SavedStyle | null = null;
  let savedOwnership: string | null = null;
  let targetObserver: MutationObserver | null = null;
  let bounds: DOMRect | null = null;
  let clip: DOMRect | null = null;
  let radius = 0;
  let signature: string | undefined;
  let contour: ReturnType<typeof bracketPoints> = [];
  let originX = NaN;
  let originY = NaN;
  let cssWidth = 0;
  let cssHeight = 0;
  let ratio = 1;
  let ink = "#ece7da";
  /** The root is gliding its accent tokens over to a new accent (tokens.css). */
  let accentGliding = false;
  let indicator = DEFAULT_ACCENT;
  let overturePlaying = false;
  let resizePending = false;
  // Watches the target and every box around it: a control that keeps its size
  // still moves when the card it sits in grows.
  const targetResize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => {
    // Switching targets observes the document again. Do it on the next
    // paint, outside the current resize delivery.
    resizePending = true;
    schedule();
  });

  function setState(state: string) {
    if (canvas.dataset.haloState !== state) canvas.dataset.haloState = state;
  }

  function readPalette() {
    const style = getComputedStyle(document.documentElement);
    indicator = style.getPropertyValue("--accent-indicator").trim()
      || style.getPropertyValue("--accent").trim() || DEFAULT_ACCENT;
    ink = style.getPropertyValue("--text-primary").trim() || "#ece7da";
  }

  function measureTarget() {
    if (!target) { bounds = clip = null; return; }
    const rect = target.getBoundingClientRect();
    const main = target.closest(".vx-app-main")?.getBoundingClientRect();
    clip = main && main.width > 0 && main.height > 0 ? main : null;
    if (clip && (rect.bottom <= clip.top || rect.top >= clip.bottom ||
      rect.right <= clip.left || rect.left >= clip.right)) {
      setTarget(null);
      keyboardElement = null;
      return;
    }
    if (!bounds || rect.width !== bounds.width || rect.height !== bounds.height) {
      const pad = CURSOR_HALO_OUTSET_PX;
      contour = bracketPoints(rect.width + 2 * pad, rect.height + 2 * pad, radius + pad, LATTICE.fine);
      if (contour.length) changeCount(contour.length);
    }
    bounds = rect;
  }

  function changeCount(count: number) {
    const before = dots.activeCount;
    for (let index = before; index < count; index += 1) {
      const from = index % before;
      dots.place(index, dots.x[from], dots.y[from]);
      dots.alpha[index] = dots.alpha[from];
      dots.heat[index] = 0;
      dots.delay[index] = 0;
    }
    dots.activeCount = count;
  }

  function fitCanvas(left: number, top: number, width: number, height: number) {
    const dpr = window.devicePixelRatio || 1;
    const limit = Math.sqrt(MAX_BITMAP_PIXELS / (width * height));
    // The cap lowers a high-DPR bitmap, never below one backing pixel per CSS
    // pixel: the bitmap now spans trailing dots (up to the viewport), and a
    // sub-pixel backing store would blur every dot it paints.
    const nextRatio = dpr <= limit ? dpr : Math.min(dpr, Math.max(1, Math.floor(limit)));
    if (nextRatio !== ratio || width !== cssWidth || height !== cssHeight) {
      ratio = nextRatio;
      cssWidth = width;
      cssHeight = height;
      canvas.width = Math.max(1, Math.floor(width * ratio));
      canvas.height = Math.max(1, Math.floor(height * ratio));
      canvas.style.width = `${canvas.width / ratio}px`;
      canvas.style.height = `${canvas.height / ratio}px`;
    }
    const x = Math.round(left * dpr) / dpr, y = Math.round(top * dpr) / dpr;
    if (x !== originX || y !== originY) {
      originX = x;
      originY = y;
      canvas.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    }
  }

  // The bitmap covers the home box (pointer orbit or target contour) and every
  // dot's current position: dots spring after a moving pointer, and a bitmap
  // sized to the home box alone clipped the trailing ones at an invisible edge.
  // The size is rounded up to CANVAS_STEP so a moving pointer does not
  // reallocate the bitmap every frame.
  function fitDotsCanvas(left: number, top: number, right: number, bottom: number) {
    for (let i = 0; i < dots.activeCount; i += 1) {
      const x = dots.x[i], y = dots.y[i];
      if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
      if (x < left) left = x;
      if (x > right) right = x;
      if (y < top) top = y;
      if (y > bottom) bottom = y;
    }
    const viewportWidth = window.innerWidth || right;
    const viewportHeight = window.innerHeight || bottom;
    left = Math.max(-DOT_MARGIN, Math.floor(left - DOT_MARGIN));
    top = Math.max(-DOT_MARGIN, Math.floor(top - DOT_MARGIN));
    right = Math.min(viewportWidth + DOT_MARGIN, Math.ceil(right + DOT_MARGIN));
    bottom = Math.min(viewportHeight + DOT_MARGIN, Math.ceil(bottom + DOT_MARGIN));
    const width = Math.max(CANVAS_STEP, Math.ceil((right - left) / CANVAS_STEP) * CANVAS_STEP);
    const height = Math.max(CANVAS_STEP, Math.ceil((bottom - top) / CANVAS_STEP) * CANVAS_STEP);
    fitCanvas(left, top, width, height);
  }

  // A control that is briefly unavailable (a launch guard, a busy button) keeps
  // its own fill; orbiting dots over its label would cut the label's contrast.
  const pointerOverUnavailable = () => {
    const control = pointerElement?.closest(CONTROLS_ANY);
    return control instanceof HTMLElement &&
      Boolean(control.closest("[aria-disabled='true']") || control.matches(":disabled"));
  };
  const pointerOverProtectedSurface = () => {
    const surface = pointerElement?.closest(".vx-launch-console:not([data-state='idle']) .vx-launch-console__actions");
    if (!surface) return false;
    const control = pointerElement?.closest(CONTROLS_ANY);
    return !(control instanceof HTMLElement && surface.contains(control));
  };
  const pointerOverLens = () => Boolean(pointerElement?.closest("[data-visual-owner='lens'],[data-no-cursor-halo]"))
    || pointerOverUnavailable()
    || pointerOverProtectedSurface();

  function updateOpacity(now: number) {
    const progress = Math.max(0, Math.min(1, (now - fadeStartedAt) / fadeMs));
    opacity = opacityFrom + (opacityGoal - opacityFrom) * progress;
  }

  function syncOpacity() {
    const now = performance.now();
    updateOpacity(now);
    // Keyboard contours and their native fallback are independent of the
    // pointer's Lens suppression, including when the pointer has stopped.
    if (keyboardElement) {
      opacity = opacityFrom = opacityGoal = 1;
      return;
    }
    const overLens = pointerOverLens();
    const next = overLens || (resting && !target) ? 0 : 1;
    if (opacityGoal === next) return;
    opacityFrom = opacity;
    opacityGoal = next;
    fadeStartedAt = now;
    fadeMs = next === 0 && !overLens ? MOTION.cursor.restFadeMs : MOTION.cursor.lensFadeMs;
  }

  function cancelRest() {
    if (restTimer !== null) clearTimeout(restTimer);
    restTimer = null;
    resting = false;
  }

  /** Pointer activity: show the orbit again and start counting toward rest. */
  function armRest() {
    cancelRest();
    restTimer = setTimeout(() => {
      restTimer = null;
      if (disposed || !inside || keyboardElement) return;
      resting = true;
      syncOpacity();
      schedule();
    }, MOTION.cursor.restMs);
  }

  const allowed = () => {
    const root = document.documentElement;
    return (
      enabled &&
      !disposed &&
      !document.hidden &&
      fine.matches &&
      !reduced.matches &&
      !contrast.matches &&
      !forced.matches &&
      root.dataset.motionTier !== "none" &&
      root.dataset.effects !== "lite" &&
      root.dataset.reducedMotion !== "true" &&
      root.dataset.highContrast !== "true" &&
      !overturePlaying
    );
  };

  // Keyboard focus keeps the native solid ring and its contrast halo: the
  // brackets settle on its corners as a lock-on cue and never replace it, so
  // focus is never drawn as a dotted outline.
  function restoreNativeFocus() {
    restoreStyle(savedOutline);
    restoreStyle(savedHalo);
    savedOutline = null;
    savedHalo = null;
  }

  function releaseOwnership() {
    restoreStyle(savedFrame);
    restoreNativeFocus();
    if (ownedCard) {
      if (savedOwnership === null) delete ownedCard.dataset.haloOwned;
      else ownedCard.dataset.haloOwned = savedOwnership;
    }
    savedFrame = null;
    ownedCard = null;
    savedOwnership = null;
  }

  function syncOwnedFrameVisibility() {
    if (!savedFrame) return;
    const focused = document.activeElement;
    const keyboardFocused = keyboardElement || focused instanceof HTMLElement &&
      target?.contains(focused) && focused.matches(":focus-visible");
    const value = keyboardFocused ? savedFrame.value : "hidden";
    const priority = keyboardFocused ? savedFrame.priority : "";
    if (savedFrame.element.style.getPropertyValue("visibility") === value &&
      savedFrame.element.style.getPropertyPriority("visibility") === priority) return;
    if (keyboardFocused) restoreStyle(savedFrame);
    else savedFrame.element.style.setProperty("visibility", "hidden");
  }

  function setTarget(next: HTMLElement | null) {
    if (target === next) { syncOwnedFrameVisibility(); return; }
    targetResize?.disconnect();
    resizePending = false;
    releaseOwnership();
    target = next;
    bounds = null;
    observeTargetAncestry();
    if (!next) {
      clip = null;
      changeCount(CURSOR_HALO_POINT_COUNT);
      return;
    }
    for (let element: Element | null = next; element; element = element.parentElement) targetResize?.observe(element);
    const outline = frameOf(next);
    signature = outline?.dataset.signature;
    const style = getComputedStyle(next);
    radius = parseFloat(style.borderTopLeftRadius) || parseFloat(style.borderRadius) || 0;
    measureTarget();
    if (target !== next) return;
    if (outline) {
      ownedCard = next;
      savedOwnership = next.getAttribute("data-halo-owned");
      next.dataset.haloOwned = "true";
      savedFrame = saveStyle(outline, "visibility");
      syncOwnedFrameVisibility();
    }
    dots.stagger(MOTION.cursor.staggerSeconds, (index) =>
      Math.hypot(dots.x[index] - px, dots.y[index] - py),
    );
  }

  function clear() {
    cancelRest();
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    previousTime = null;
    inside = false;
    initialized = false;
    pointerElement = null;
    keyboardElement = null;
    opacity = opacityFrom = opacityGoal = 1;
    setTarget(null);
    releaseOwnership();
    g.clearRect(0, 0, canvas.width, canvas.height);
    setState("inactive");
  }

  function initialize(x: number, y: number) {
    if (initialized) return;
    initialized = true;
    carriedX = x;
    carriedY = y;
    for (let index = 0; index < dots.activeCount; index += 1) {
      dots.place(index, x + orbit[index].x, y + orbit[index].y);
      dots.alpha[index] = 0.9;
      dots.delay[index] = 0;
    }
  }

  function schedule(resetClock = true) {
    if (frame === null && allowed() && (inside || target) && (opacity > 0 || opacityGoal > 0)) {
      if (resetClock) previousTime = performance.now();
      frame = requestAnimationFrame(tick);
    }
  }

  function tick(now: number) {
    frame = null;
    if (!allowed()) {
      clear();
      return;
    }
    if (!inside && !target) { clear(); return; }
    if (resizePending) refreshTarget();
    // The ring takes each step of the accent's glide, like everything drawn in CSS.
    if (accentGliding) readPalette();
    updateOpacity(now);
    g.clearRect(0, 0, canvas.width, canvas.height);
    if (opacity === 0 && opacityGoal === 0) {
      setState("lens");
      return;
    }
    // A focused card already paints this same contour, including its contrast halo.
    if (keyboardElement && savedFrame?.element.dataset.focused === "true" && savedFrame.element.firstElementChild) {
      setState("focus");
      return;
    }
    const elapsed = previousTime === null ? 1 / 60
      : Math.max(0, Math.min(MOTION.cursor.maxElapsedSeconds, (now - previousTime) / 1000));
    previousTime = now;
    const pad = CURSOR_HALO_OUTSET_PX;
    const free = CURSOR_HALO_RADIUS_PX;
    if (target && bounds) {
      fitDotsCanvas(bounds.left - CANVAS_PAD, bounds.top - CANVAS_PAD, bounds.right + CANVAS_PAD, bounds.bottom + CANVAS_PAD);
      for (let i = 0; i < contour.length; i += 1) {
        dots.setHome(i, bounds.left - pad + contour[i].x, bounds.top - pad + contour[i].y, 0.95);
      }
    } else {
      // Off a control the ring goes where the pointer goes, at once; the
      // springs only shape it, as it gathers from a control's corners.
      const carryX = px - carriedX, carryY = py - carriedY;
      if (carryX !== 0 || carryY !== 0) {
        for (let i = 0; i < dots.activeCount; i += 1) { dots.x[i] += carryX; dots.y[i] += carryY; }
      }
      fitDotsCanvas(px - free, py - free, px + free, py + free);
      for (let i = 0; i < dots.activeCount; i += 1) dots.setHome(i, px + orbit[i].x, py + orbit[i].y, 0.9);
    }
    carriedX = px;
    carriedY = py;
    // Advance low-FPS input by elapsed time without changing the field's stall cap.
    let remaining = elapsed;
    while (remaining > 1e-9) {
      const seconds = Math.min(remaining, DOT_SUBSTEP_SECONDS);
      dots.step(seconds);
      remaining -= seconds;
    }
    let heated = false;
    for (let index = 0; index < dots.activeCount; index += 1) heated ||= dots.heat[index] > MOTION.cursor.settleHeat;
    const moving = dots.moving() || heated;
    const locked = Boolean(target) && !moving;
    const colour = keyboardElement || !target ? indicator : ink;
    const clipped = Boolean(target && clip);
    if (clipped && clip) {
      g.save();
      g.beginPath();
      g.rect((clip.left - originX) * ratio, (clip.top - originY) * ratio, clip.width * ratio, clip.height * ratio);
      g.clip();
    }
    if (locked) {
      const size = Math.max(1, Math.round(LATTICE.dot * ratio));
      for (let i = 0; i < dots.activeCount; i += 1) {
        squareX[i] = snapCenter(dots.homeX[i] - originX, size, ratio) * ratio;
        squareY[i] = snapCenter(dots.homeY[i] - originY, size, ratio) * ratio;
      }
      g.globalAlpha = 0.95 * opacity;
      paintSquares(g, squareX, squareY, dots.activeCount, size, colour);
    } else {
      g.fillStyle = colour;
      g.globalAlpha = 0.9 * opacity;
      g.beginPath();
      let visible = false;
      for (let i = 0; i < dots.activeCount; i += 1) {
        const r = ((target ? 1.25 : 0.8) + dots.heat[i] * 0.8) * ratio;
        let x = (dots.x[i] - originX) * ratio, y = (dots.y[i] - originY) * ratio;
        visible ||= x + r >= 0 && x - r < canvas.width && y + r >= 0 && y - r < canvas.height;
        // Keep one incoming dot visible when a jump leaves the entire pool
        // outside this bitmap. The underlying spring positions still converge.
        if (target && !visible && i === dots.activeCount - 1) {
          x = Math.max(r, Math.min(canvas.width - r, x));
          y = Math.max(r, Math.min(canvas.height - r, y));
        }
        g.moveTo(x + r, y);
        g.arc(x, y, r, 0, TWO_PI);
      }
      if (inside && !target) {
        const x = (px - originX) * ratio, y = (py - originY) * ratio;
        g.moveTo(x + 2.2 * ratio, y);
        g.arc(x, y, 2.2 * ratio, 0, TWO_PI);
      }
      g.fill();
    }
    if (clipped) g.restore();
    else g.globalAlpha = 1;
    setState(target ? keyboardElement ? "focus" : "target" : "pointer");
    if (opacity !== opacityGoal || moving || accentGliding) schedule(false);
  }

  function move(event: PointerEvent) {
    if (event.pointerType === "touch" || !allowed()) return;
    if (
      nativeLayer(event.target) ||
      (event.target instanceof Element && event.target.closest("iframe"))
    ) {
      clear();
      return;
    }
    px = event.clientX;
    py = event.clientY;
    inside = true;
    const previous = pointerElement;
    const wasKeyboard = Boolean(keyboardElement);
    pointerElement = event.target instanceof Element ? event.target : null;
    keyboardNavigation = false;
    keyboardElement = null;
    if (wasKeyboard) restoreNativeFocus();
    initialize(px, py);
    armRest();
    if (wasKeyboard || previous !== pointerElement) {
      syncOpacity();
      setTarget(pointerOverLens() ? null : resolveTarget(pointerElement, "pointer"));
    } else {
      syncOpacity();
      if (savedFrame?.element.style.visibility !== "hidden") syncOwnedFrameVisibility();
    }
    schedule();
  }

  function press(event: PointerEvent) {
    if (nativeLayer(event.target)) {
      clear();
      return;
    }
    if (pointerElement && !pointerElement.isConnected) policyChanged();
    if (event.pointerType === "touch" || !allowed() || (!inside && !target) || (!keyboardElement && pointerOverLens()))
      return;
    if (inside && !keyboardElement) { armRest(); syncOpacity(); }
    dots.burst(
      bounds ? bounds.left + bounds.width / 2 : px,
      bounds ? bounds.top + bounds.height / 2 : py,
      180,
    );
    schedule();
  }

  function focusIn(event: FocusEvent) {
    const element = event.target;
    if (nativeLayer(element)) {
      clear();
      return;
    }
    if (!(element instanceof HTMLElement) || !allowed()) return;
    if (!keyboardNavigation && !element.matches(":focus-visible")) return;
    const next = resolveTarget(element, "keyboard");
    if (!next) return;
    restoreNativeFocus();
    keyboardElement = element;
    syncOpacity();
    const bounds = next.getBoundingClientRect();
    initialize(bounds.left + bounds.width / 2, bounds.top + bounds.height / 2);
    setTarget(next);
    schedule();
  }

  function focusOut(event: FocusEvent) {
    if (event.target !== keyboardElement) return;
    keyboardElement = null;
    restoreNativeFocus();
    const next = event.relatedTarget;
    if (next instanceof HTMLElement && allowed()) {
      const nextTarget = resolveTarget(next, "keyboard");
      if (
        nextTarget &&
        (keyboardNavigation || next.matches(":focus-visible"))
      ) {
        keyboardElement = next;
        syncOpacity();
        setTarget(nextTarget);
        schedule();
        return;
      }
    }
    syncOpacity();
    setTarget(inside && !pointerOverLens() ? resolveTarget(pointerElement, "pointer") : null);
    if (inside) schedule();
    else clear();
  }

  function keyDown(event: KeyboardEvent) {
    if (event.key === "Tab" || event.key.startsWith("Arrow"))
      keyboardNavigation = true;
  }
  function pointerOver(event: PointerEvent) {
    if (
      nativeLayer(event.target) ||
      (event.target instanceof Element && event.target.closest("iframe"))
    )
      clear();
  }
  function pointerOut(event: PointerEvent) {
    if (event.relatedTarget === null) clear();
  }
  function policyChanged() {
    if (!allowed() || target && nativeLayer(target)) { clear(); return; }
    if ((target && (!target.isConnected || !usable(target, keyboardElement ? "keyboard" : "pointer"))) ||
      (pointerElement && !pointerElement.isConnected)) {
      if (!inside) { clear(); return; }
      keyboardElement = null;
      // A control replaced under a resting pointer (Launch becoming Cancel) is
      // found again by hit-testing, so the halo outlines it instead of orbiting
      // over its label until the next pointer move.
      const under = typeof document.elementFromPoint === "function" ? document.elementFromPoint(px, py) : null;
      if (under && !nativeLayer(under)) pointerElement = under;
      else if (pointerElement && !pointerElement.isConnected) pointerElement = null;
      syncOpacity();
      setTarget(pointerOverLens() || !pointerElement ? null : resolveTarget(pointerElement));
      schedule();
    }
  }
  function observeTargetAncestry() {
    targetObserver?.disconnect();
    if (!target) return;
    for (let element: Element | null = target; element; element = element.parentElement) {
      targetObserver?.observe(element, {
        // Child-list observation detects removal/reparenting without scanning
        // descendant style/class writes from every animation in the app.
        childList: true, attributes: true,
        attributeFilter: ["hidden", "disabled", "inert", "aria-hidden", "aria-disabled", "open", "data-selected", "aria-current"],
      });
    }
  }
  function fit() {
    measureTarget();
    schedule();
  }
  /** The target may have moved under a resting pointer: measure it again and
      see what the pointer is on now. */
  function refreshTarget() {
    resizePending = false;
    measureTarget();
    if (inside && !keyboardElement && typeof document.elementFromPoint === "function") {
      pointerElement = document.elementFromPoint(px, py);
      syncOpacity();
      setTarget(pointerOverLens() ? null : resolveTarget(pointerElement, "pointer"));
    }
  }
  const relocated = () => {
    if (!allowed()) return;
    refreshTarget();
    schedule();
  };

  const listeners: Array<[string, EventListener]> = [
    ["pointermove", move as EventListener],
    ["pointerdown", press as EventListener],
    ["pointerover", pointerOver as EventListener],
    ["pointerout", pointerOut as EventListener],
    ["pointerleave", clear],
    ["focusin", focusIn as EventListener],
    ["focusout", focusOut as EventListener],
    ["keydown", keyDown as EventListener],
    ["visibilitychange", policyChanged],
  ];
  for (const [event, callback] of listeners)
    document.addEventListener(event, callback);
  window.addEventListener("blur", clear);
  window.addEventListener("resize", fit);
  document.addEventListener("scroll", relocated, true);
  const queries = [fine, reduced, contrast, forced];
  queries.forEach((query) => query.addEventListener?.("change", policyChanged));
  let cancelThemeSync: (() => void) | null = null;
  const syncAfterTheme = () => {
    cancelThemeSync?.();
    cancelThemeSync = null;
    if (disposed) return;
    if (isThemeTransitionActive()) {
      cancelThemeSync = onThemeTransitionSettled(syncAfterTheme);
      return;
    }
    readPalette();
    policyChanged();
    schedule();
  };
  // A new accent glides on the root, so the colour read when the launcher marks
  // it is still the old one: follow the glide until it ends.
  const accentGlide = (event: Event) => {
    if (event.target !== document.documentElement || (event as TransitionEvent).propertyName !== "--accent-indicator") return;
    accentGliding = event.type === "transitionrun";
    readPalette();
    schedule();
  };
  const glideEvents = ["transitionrun", "transitionend", "transitioncancel"] as const;
  glideEvents.forEach((type) => document.documentElement.addEventListener(type, accentGlide));
  const observer = new MutationObserver(syncAfterTheme);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: [
      "data-effects",
      "data-reduced-motion",
      "data-high-contrast",
      "data-theme", "data-motion-tier", "style",
      // The accent tokens are an adopted stylesheet; the launcher marks each new accent here.
      "data-accent",
    ],
  });
  targetObserver = new MutationObserver(() => { policyChanged(); observeTargetAncestry(); schedule(); });
  const overture = document.querySelector(".vx-overture-root");
  const readOverture = () => { overturePlaying = overture?.getAttribute("data-overture-playing") === "true"; };
  const overtureObserver = new MutationObserver(() => { readOverture(); policyChanged(); });
  if (overture) overtureObserver.observe(overture, { attributes: true, attributeFilter: ["data-overture-playing"] });
  readOverture();
  readPalette();
  fitCanvas(0, 0, 2 * CURSOR_HALO_RADIUS_PX, 2 * CURSOR_HALO_RADIUS_PX);

  return {
    setEnabled(next) {
      enabled = next;
      if (!next) clear();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      clear();
      cancelThemeSync?.();
      observer.disconnect();
      glideEvents.forEach((type) => document.documentElement.removeEventListener(type, accentGlide));
      targetObserver?.disconnect();
      overtureObserver.disconnect();
      targetResize?.disconnect();
      for (const [event, callback] of listeners)
        document.removeEventListener(event, callback);
      queries.forEach((query) =>
        query.removeEventListener?.("change", policyChanged),
      );
      window.removeEventListener("blur", clear);
      window.removeEventListener("resize", fit);
      document.removeEventListener("scroll", relocated, true);
      canvas.remove();
    },
  };
}
