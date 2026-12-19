import {
  Fragment,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { Globe, Play, Library, Settings, Users } from "lucide-react";
import { navigationRegistry, type RegistryItem } from "./registry";
import { cn } from "../lib/utils";
import { WindowChrome } from "./WindowChrome";
import { useAppearance } from "./AppearanceProvider";
import { GlassSurface, prewarmGlassMap } from "../visual/glass/GlassSystem";
import { useGlassRefraction } from "../visual/glass/glassContext";
import { SMALL_LENS_MAX_AREA_PX2, lens as lensLevel } from "../visual/glass/levels";
import { clamp, jellyMatrix, Spring } from "../visual/glass/jelly";
import { labelLensMap } from "../visual/glass/labelLens";
import { LensTrail } from "../visual/lattice/LensTrail";
import { MOTION } from "../design/motion";
import { ICON } from "../design/icons";
import type { DownloadTask, DownloadTasksModel } from "../features/downloads/useDownloadTasks";
import type { Instance } from "../lib/launcher";
import { isLayerPage, type DestinationPage, type NavigationPage } from "./navigation";
import { SearchTrigger } from "./topbar/SearchTrigger";
import { InstanceAnchor } from "./topbar/InstanceAnchor";
import { QueueIndicator } from "./topbar/QueueIndicator";
import { LumenTrigger } from "./topbar/LumenTrigger";
import { AccountChip } from "./topbar/AccountChip";
import "./shell.css";
import "./topbar/topbar.css";

const NO_TASKS: readonly DownloadTask[] = [];

export type { NavigationPage } from "./navigation";

const NAV_INDICATOR_SPRING = MOTION.lens;

const icons: Record<string, typeof Play> = {
  home: Play,
  library: Library,
  discover: Globe,
  multiplayer: Users,
  settings: Settings,
};

type IndicatorRect = { x: number; y: number; width: number; height: number };
type NavigationGeometry = { nav: DOMRect; items: Map<string, DOMRect> };
const jellyPose = ["matrix", "bend-x", "bend-y", "energy", "press", "stretch", "heading", "radius", "x", "y"];

function sameIndicatorRect(left: IndicatorRect | null, right: IndicatorRect): boolean {
  return left !== null && Math.abs(left.x - right.x) < 0.5 && Math.abs(left.y - right.y) < 0.5
    && Math.abs(left.width - right.width) < 0.5 && Math.abs(left.height - right.height) < 0.5;
}

function JellyNavigationIndicator({
  activeId,
  visible,
  itemRefs,
  navRef,
  geometryRef,
  staticMotion,
  lens,
  dragging,
  pressRef,
  pressPointRef,
  onArrive,
}: {
  activeId: string;
  visible: boolean;
  itemRefs: MutableRefObject<Map<string, HTMLButtonElement>>;
  navRef: RefObject<HTMLElement | null>;
  geometryRef: MutableRefObject<NavigationGeometry | null>;
  staticMotion: boolean;
  /** The label lens runs only while the glass system really refracts. */
  lens: boolean;
  dragging: boolean;
  pressRef: MutableRefObject<(pressed: boolean) => void>;
  /** The pointer of the current press in client space; null for a key press. */
  pressPointRef: MutableRefObject<{ x: number; y: number } | null>;
  /** The lens covers the destination's label; it may still be coming to rest. */
  onArrive: (id: string) => void;
}) {
  const indicatorRef = useRef<HTMLDivElement>(null);
  const lensImageRef = useRef<SVGFEImageElement>(null);
  const lensMapRef = useRef<SVGFEDisplacementMapElement>(null);
  const lensId = `vx-nav-label-lens-${useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
  const target = useRef<IndicatorRect | null>(null);
  const frame = useRef<number | null>(null);
  const measureFrame = useRef<number | null>(null);
  const measureFramesRemaining = useRef(0);
  const previousTime = useRef(0);
  const initialized = useRef(false);
  const wasVisible = useRef(visible);
  const measuredActiveId = useRef<string | null>(null);
  const angle = useRef(0);
  const navigationSize = useRef({ width: 0, height: 0 });
  const springs = useMemo(() => ({
    x: new Spring(),
    y: new Spring(),
    width: new Spring(),
    height: new Spring(),
    press: new Spring(),
    stretch: new Spring(),
    bendX: new Spring(),
    bendY: new Spring(),
  }), []);

  // The label row's offset in the nav, read when the slider is measured so the
  // per-frame lens paint never forces a layout after writing the slider's size.
  const groupOffsetRef = useRef({ x: 0, y: 0 });
  const paintLens = useCallback((strength: number, x: number, y: number, width: number, height: number, lift: number, mapWidth = width, mapHeight = height) => {
    const nav = navRef.current;
    const group = nav?.querySelector<HTMLElement>(".vx-floating-nav__group") ?? null;
    const image = lensImageRef.current;
    const displacement = lensMapRef.current;
    if (strength < 0.01 || !group) {
      if (group?.style.filter) group.style.removeProperty("filter");
      return;
    }
    const map = labelLensMap(mapWidth, mapHeight);
    if (!map || !image || !displacement) return;
    if (image.getAttribute("href") !== map.url) image.setAttribute("href", map.url);
    const lensWidth = width * lift;
    const lensHeight = height * lift;
    image.setAttribute("x", (x - groupOffsetRef.current.x - (lensWidth - width) / 2).toFixed(2));
    image.setAttribute("y", (y - groupOffsetRef.current.y - (lensHeight - height) / 2).toFixed(2));
    image.setAttribute("width", lensWidth.toFixed(2));
    image.setAttribute("height", lensHeight.toFixed(2));
    displacement.setAttribute("scale", (map.scale * strength).toFixed(2));
    if (!group.style.filter) group.style.filter = `url(#${lensId})`;
  }, [lensId, navRef]);

  const paint = useCallback(() => {
    const indicator = indicatorRef.current;
    const rect = target.current;
    if (!indicator || !rect) return;
    const amount = staticMotion ? 0 : 0.7;
    const pressure = clamp(springs.press.value, 0, 1.16);
    const lift = 1 + pressure * amount * 0.035;
    const matrix = jellyMatrix(staticMotion ? 0 : springs.stretch.value, angle.current, lift);
    const energy = Math.abs(springs.stretch.value) + Math.hypot(springs.bendX.value, springs.bendY.value) * 0.015;
    const width = Math.max(0, springs.width.value);
    const height = Math.max(0, springs.height.value);
    indicator.style.width = `${width}px`;
    indicator.style.height = `${height}px`;
    const overspill = Math.max(0, (Math.abs(matrix.m11) * width + Math.abs(matrix.m12) * height - width) / 2);
    const x = clamp(springs.x.value, overspill, Math.max(overspill, navigationSize.current.width - width - overspill));
    const y = clamp(springs.y.value, 0, Math.max(0, navigationSize.current.height - height));
    indicator.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    // Lifted (pressed, dragged or travelling) the slider magnifies the labels
    // under it. It bends the bar it sits on and never opens the bar onto the
    // world behind it.
    const travel = Math.min(1, Math.hypot(springs.x.velocity, springs.y.velocity) / 900);
    paintLens(staticMotion || !lens ? 0 : Math.max(Math.min(1, pressure), travel), x, y, width, height, lift, rect.width, rect.height);
    if (staticMotion || !Object.values(springs).some((spring) => spring.moving) && pressure === 0) {
      for (const property of jellyPose) indicator.style.removeProperty(`--jelly-${property}`);
      return;
    }
    indicator.style.setProperty("--jelly-matrix", matrix.css);
    indicator.style.setProperty("--jelly-bend-x", `${springs.bendX.value}px`);
    indicator.style.setProperty("--jelly-bend-y", `${springs.bendY.value}px`);
    indicator.style.setProperty("--jelly-energy", energy.toFixed(4));
    indicator.style.setProperty("--jelly-press", pressure.toFixed(4));
    indicator.style.setProperty("--jelly-stretch", (staticMotion ? 0 : springs.stretch.value).toFixed(4));
    indicator.style.setProperty("--jelly-heading", angle.current.toFixed(4));
    indicator.style.setProperty("--jelly-radius", `${22 + pressure * 6}px`);
    // The press light rises under the finger, held to the slider's edge when
    // the finger is beside it; a key press lights it from the middle.
    const point = pressPointRef.current;
    const nav = geometryRef.current?.nav;
    const originX = point && nav && width > 0 ? clamp(((point.x - nav.left - x) / width) * 100, 0, 100) : 50;
    const originY = point && nav && height > 0 ? clamp(((point.y - nav.top - y) / height) * 100, 0, 100) : 50;
    indicator.style.setProperty("--jelly-x", `${originX.toFixed(1)}%`);
    indicator.style.setProperty("--jelly-y", `${originY.toFixed(1)}%`);
  }, [geometryRef, lens, paintLens, pressPointRef, springs, staticMotion]);

  const setSettled = useCallback((settled: boolean) => {
    navRef.current?.setAttribute("data-motion-settled", String(settled));
    if (settled) onArrive(activeId);
  }, [activeId, navRef, onArrive]);
  // A running slide outlives a page change and must report to the page of now.
  const setSettledRef = useRef(setSettled);
  setSettledRef.current = setSettled;

  // The spring's last small movements take several times as long as the way
  // itself. The label does not wait for them, but it does wait for a lens that
  // only passes over it.
  const lightCovered = useCallback(() => {
    const rect = target.current;
    if (!rect || measuredActiveId.current !== activeId) return;
    const missing = Math.hypot(springs.x.value - rect.x, springs.y.value - rect.y);
    const speed = Math.hypot(springs.x.velocity, springs.y.velocity);
    if (missing <= rect.width * MOTION.lens.coverShare && speed <= rect.width * MOTION.lens.coverSpeed) onArrive(activeId);
  }, [activeId, onArrive, springs]);
  const lightCoveredRef = useRef(lightCovered);
  lightCoveredRef.current = lightCovered;

  const start = useCallback(() => {
    if (!visible || staticMotion || frame.current !== null || typeof requestAnimationFrame === "undefined") return;
    setSettledRef.current(false);
    previousTime.current = 0;
    let stalled = false;
    const tick = (now: number) => {
      const elapsed = previousTime.current ? (now - previousTime.current) / 1000 : 1 / 60;
      previousTime.current = now;
      // One long frame is a page being built: the slide waits for it instead of
      // arriving unseen. Long frames in a row are a slow display, which keeps
      // up with the clock.
      const held = !stalled && elapsed > MOTION.lens.stallSeconds;
      stalled = elapsed > MOTION.lens.stallSeconds;
      const dt = held ? MOTION.lens.stallSeconds : elapsed;
      // Keep the shared spring's long-stall cap, but do not lose elapsed time
      // on every low-FPS navigation frame. Measure/paint only once per RAF.
      let remaining = Math.max(0, Math.min(dt, MOTION.lens.maxElapsedSeconds));
      while (remaining > 1e-9) {
        const seconds = Math.min(remaining, MOTION.lens.substepSeconds);
        const speed = Math.hypot(springs.x.velocity, springs.y.velocity);
        if (speed > 16) angle.current = Math.atan2(springs.y.velocity, springs.x.velocity);
        springs.stretch.target = Math.min(speed / 2400, 0.25) * 0.7;
        springs.bendX.target = clamp((springs.x.target - springs.x.value) * 0.12, -11, 11) * 0.7;
        springs.bendY.target = clamp((springs.y.target - springs.y.value) * 0.12, -11, 11) * 0.7;
        const xDamping = springs.press.value > 0.1 ? NAV_INDICATOR_SPRING.x.pressedDamping : NAV_INDICATOR_SPRING.x.damping;
        springs.x.step(seconds, NAV_INDICATOR_SPRING.x.stiffness, xDamping);
        springs.y.step(seconds, NAV_INDICATOR_SPRING.y.stiffness, NAV_INDICATOR_SPRING.y.damping);
        springs.width.step(seconds, NAV_INDICATOR_SPRING.x.stiffness, xDamping);
        springs.height.step(seconds, NAV_INDICATOR_SPRING.y.stiffness, NAV_INDICATOR_SPRING.y.damping);
        springs.press.step(seconds, NAV_INDICATOR_SPRING.press.stiffness, NAV_INDICATOR_SPRING.press.damping);
        springs.stretch.step(seconds, NAV_INDICATOR_SPRING.stretch.stiffness, NAV_INDICATOR_SPRING.stretch.damping);
        springs.bendX.step(seconds, NAV_INDICATOR_SPRING.bend.stiffness, NAV_INDICATOR_SPRING.bend.damping);
        springs.bendY.step(seconds, NAV_INDICATOR_SPRING.bend.stiffness, NAV_INDICATOR_SPRING.bend.damping);
        springs.press.value = clamp(springs.press.value, 0, 1.16);
        remaining -= seconds;
      }
      paint();
      lightCoveredRef.current();
      const moving = Object.values(springs).some((spring) => spring.moving);
      if (moving) frame.current = requestAnimationFrame(tick);
      else {
        frame.current = null;
        previousTime.current = 0;
        // A waiting measurement knows the next place and reports for it.
        if (measureFrame.current === null) setSettledRef.current(true);
      }
    };
    frame.current = requestAnimationFrame(tick);
  }, [paint, springs, staticMotion, visible]);

  useEffect(() => {
    pressRef.current = (pressed: boolean) => {
      springs.press.target = pressed ? 1 : 0;
      if (staticMotion) {
        springs.press.snap(0);
        paint();
      } else start();
    };
    return () => {
      pressRef.current = () => {};
    };
  }, [paint, pressRef, springs, start, staticMotion]);

  const readRect = useCallback((): IndicatorRect | null => {
    const nav = navRef.current;
    if (!nav) return null;
    if (!dragging) {
      geometryRef.current = {
        nav: nav.getBoundingClientRect(),
        items: new Map([...itemRefs.current].map(([id, item]) => [id, item.getBoundingClientRect()])),
      };
    }
    const navBounds = geometryRef.current?.nav;
    const bounds = geometryRef.current?.items.get(activeId);
    if (!navBounds || !bounds) return null;
    navigationSize.current = { width: navBounds.width, height: navBounds.height };
    const group = nav.querySelector<HTMLElement>(".vx-floating-nav__group");
    if (group) groupOffsetRef.current = { x: group.offsetLeft, y: group.offsetTop };
    return {
      x: bounds.left - navBounds.left,
      y: bounds.top - navBounds.top,
      width: bounds.width,
      height: bounds.height,
    };
  }, [activeId, dragging, geometryRef, itemRefs, navRef]);

  const readRectRef = useRef(readRect);
  readRectRef.current = readRect;

  const lastMeasuredRectRef = useRef<IndicatorRect | null>(null);

  const measure = useCallback((snap = false) => {
    const rect = readRect();
    if (!rect) return;
    lastMeasuredRectRef.current = rect;
    // Encode (and decode) the label lens for this size now, not on the first lifted frame.
    const lensMap = staticMotion || !lens ? null : labelLensMap(rect.width, rect.height);
    if (lensMap && lensImageRef.current?.getAttribute("href") !== lensMap.url) lensImageRef.current?.setAttribute("href", lensMap.url);
    // Only a different selected item earns travel/stretch. Layout and preference
    // updates must also clear velocity left over from an earlier navigation.
    const navigating = measuredActiveId.current !== null && measuredActiveId.current !== activeId;
    // A layout update on the way (a label or the bar changes its width, the
    // window is resized) only moves the end point; snapping there cut the slide
    // short. At rest, layout updates still snap.
    const travelling = !navigating && frame.current !== null && (springs.x.moving || springs.y.moving || springs.width.moving || springs.height.moving);
    const snapToLayout = !initialized.current || staticMotion || snap || !(navigating || travelling);
    measuredActiveId.current = activeId;
    target.current = rect;
    springs.x.target = target.current.x;
    springs.y.target = target.current.y;
    springs.width.target = target.current.width;
    springs.height.target = target.current.height;
    if (snapToLayout) {
      if (frame.current !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(frame.current);
      frame.current = null;
      previousTime.current = 0;
      springs.x.snap(target.current.x);
      springs.y.snap(target.current.y);
      springs.width.snap(target.current.width);
      springs.height.snap(target.current.height);
      // Drag entry and release can both measure the same selected item. Layout
      // snapping must preserve its independent press/release spring; only an
      // accessibility preference removes that deformation immediately.
      if (staticMotion) springs.press.snap(0);
      springs.stretch.snap(0);
      springs.bendX.snap(0);
      springs.bendY.snap(0);
      initialized.current = true;
    }
    paint();
    if ((snapToLayout && !springs.press.moving) || typeof requestAnimationFrame === "undefined") setSettled(true);
    else start();
  }, [activeId, lens, paint, readRect, setSettled, springs, start, staticMotion]);

  const measureRef = useRef(measure);
  measureRef.current = measure;

  const scheduleMeasure = useCallback((frames: number = MOTION.lens.settleFrames) => {
    measureFramesRemaining.current = frames;
    setSettled(false);
    if (staticMotion || typeof requestAnimationFrame === "undefined") {
      measureRef.current(true);
      return;
    }
    if (measureFrame.current !== null) return;
    const settleLayout = () => {
      measureFramesRemaining.current -= 1;
      if (measureFramesRemaining.current > 0) {
        measureFrame.current = requestAnimationFrame(settleLayout);
        return;
      }
      measureFrame.current = null;
      measureRef.current();
    };
    measureFrame.current = requestAnimationFrame(settleLayout);
  }, [setSettled, staticMotion]);

  const scheduleMeasureRef = useRef(scheduleMeasure);
  scheduleMeasureRef.current = scheduleMeasure;

  useLayoutEffect(() => {
    const entering = visible && !wasVisible.current;
    wasVisible.current = visible;
    if (!visible || entering) {
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      if (measureFrame.current !== null) cancelAnimationFrame(measureFrame.current);
      frame.current = null;
      measureFrame.current = null;
      // A slider that hides while held or on its way stops where it is and
      // must not leave the labels magnified.
      for (const spring of [springs.x, springs.y, springs.width, springs.height]) spring.snap(spring.value);
      for (const spring of [springs.press, springs.stretch, springs.bendX, springs.bendY]) spring.snap(0);
      paint();
      if (entering) measureRef.current(true);
      else setSettled(true);
      return;
    }
    if (!dragging) scheduleMeasure(measuredActiveId.current !== null && measuredActiveId.current !== activeId
      ? MOTION.lens.navigationFrames : MOTION.lens.settleFrames);
  }, [activeId, dragging, paint, scheduleMeasure, setSettled, springs, staticMotion, visible]);

  useEffect(() => {
    // Button callback refs are reattached after child layout effects, so drag
    // targets must be measured from the passive phase.
    if (dragging && visible) measureRef.current();
  }, [activeId, dragging, staticMotion, visible]);

  useEffect(() => {
    // Without RAF, the first layout effect can precede sibling button refs.
    if (typeof requestAnimationFrame === "undefined") scheduleMeasure();
  }, [activeId, scheduleMeasure, staticMotion]);

  useEffect(() => {
    const nav = navRef.current;
    if (!nav || typeof ResizeObserver === "undefined") return;
    // Item labels/counts can move the selected button without resizing the nav.
    // Keep the observer stable across activeId/dragging changes so navigation
    // never disconnects and re-reads all rects synchronously.
    lastMeasuredRectRef.current = readRectRef.current();
    const observer = new ResizeObserver(() => {
      const next = readRectRef.current();
      if (!next || sameIndicatorRect(lastMeasuredRectRef.current, next)) return;
      lastMeasuredRectRef.current = next;
      scheduleMeasureRef.current();
    });
    observer.observe(nav);
    for (const item of itemRefs.current.values()) observer.observe(item);
    return () => {
      observer.disconnect();
    };
  }, [itemRefs, navRef]);

  useEffect(() => {
    if (!visible || staticMotion || typeof window === "undefined") return;
    if (typeof Worker === "undefined" || typeof OffscreenCanvas === "undefined") return;
    let cancelled = false;
    let idleHandle: number | null = null;
    let timeoutHandle: number | null = null;
    const cancels: Array<() => void> = [];

    const run = () => {
      idleHandle = null;
      timeoutHandle = null;
      if (cancelled || document.hidden) return;
      const root = document.documentElement.dataset;
      if (root.effects !== "full" || root.reducedTransparency === "true" || root.highContrast === "true") {
        return;
      }
      const provider = navRef.current?.closest<HTMLElement>(".vx-glass-provider");
      if (provider && provider.dataset.glassMode !== "full") return;
      const surface = indicatorRef.current?.querySelector<HTMLElement>(".vx-glass-surface");
      if (!surface) return;

      // Batch all reads once before dispatching worker prewarm requests.
      const computed = getComputedStyle(surface);
      const radius = Number.parseFloat(computed.borderTopLeftRadius) || lensLevel.radiusFallbackPx;
      const bevel = Number.parseFloat(computed.getPropertyValue("--vx-lens-edge-width")) || lensLevel.edgeWidthPx;
      const refraction = Number.parseFloat(computed.getPropertyValue("--vx-lens-refraction")) || 0.9;
      const rawDispersion = Number.parseFloat(computed.getPropertyValue("--vx-lens-dispersion"));
      const dispersion = Number.isFinite(rawDispersion) ? rawDispersion : lensLevel.dispersion;
      const sizes = new Map<string, { w: number; h: number }>();
      for (const item of itemRefs.current.values()) {
        const w = item.offsetWidth;
        const h = item.offsetHeight;
        if (w > 0 && h > 0) sizes.set(`${w}x${h}`, { w, h });
      }
      for (const { w, h } of sizes.values()) {
        cancels.push(
          prewarmGlassMap({
            width: w + 6,
            height: h + 6,
            radius,
            bevel,
            inset: 3,
            refraction,
            dispersion,
            singlePass: !(w * h <= SMALL_LENS_MAX_AREA_PX2),
          }),
        );
      }
    };

    const w = window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number;
      cancelIdleCallback?: (id: number) => void;
    };
    if (typeof w.requestIdleCallback === "function") {
      idleHandle = w.requestIdleCallback(run, { timeout: 1000 });
    } else {
      timeoutHandle = window.setTimeout(run, 400);
    }

    return () => {
      cancelled = true;
      if (idleHandle !== null && typeof w.cancelIdleCallback === "function") {
        w.cancelIdleCallback(idleHandle);
      }
      if (timeoutHandle !== null) {
        window.clearTimeout(timeoutHandle);
      }
      for (const cancel of cancels) cancel();
    };
  }, [itemRefs, navRef, staticMotion, visible]);

  useEffect(() => {
    // Window resizes and late fonts move items with the layout. Subscribed once:
    // `fonts.ready` answers at once from then on, so subscribing again on each
    // navigation re-measured the lens just as it set off.
    let active = true;
    const remeasure = () => {
      if (active) scheduleMeasureRef.current();
    };
    window.addEventListener("resize", remeasure);
    void document.fonts?.ready.then(remeasure);
    document.fonts?.addEventListener?.("loadingdone", remeasure);
    return () => {
      active = false;
      window.removeEventListener("resize", remeasure);
      document.fonts?.removeEventListener?.("loadingdone", remeasure);
    };
  }, []);

  useEffect(() => {
    if (!staticMotion || frame.current === null || typeof cancelAnimationFrame === "undefined") return;
    cancelAnimationFrame(frame.current);
    frame.current = null;
    previousTime.current = 0;
    setSettled(true);
  }, [setSettled, staticMotion]);

  useEffect(() => () => {
    if (frame.current !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(frame.current);
    if (measureFrame.current !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(measureFrame.current);
    frame.current = null;
    measureFrame.current = null;
    previousTime.current = 0;
  }, []);

  useEffect(() => {
    if (staticMotion || !lens) paintLens(0, 0, 0, 0, 0, 1);
    return () => paintLens(0, 0, 0, 0, 0, 1);
  }, [lens, paintLens, staticMotion]);

  return (
    <div
      ref={indicatorRef}
      className={cn("vx-floating-nav__indicator-slot", staticMotion && "is-static")}
      data-active-id={activeId}
      data-dragging={dragging ? "true" : "false"}
      data-visible={visible}
      aria-hidden="true"
    >
      <GlassSurface variant="control" className="vx-floating-nav__indicator" />
      <svg className="vx-liquid-filter-defs" aria-hidden="true" focusable="false">
        {/* The region reaches past the label row so a focus ring drawn
            outside a button is not clipped while the lens is on; the neutral
            flood there leaves it unbent. */}
        <filter id={lensId} x="-6%" y="-40%" width="112%" height="180%" colorInterpolationFilters="sRGB">
          <feFlood floodColor="rgb(128 128 128)" result="rest" />
          <feImage ref={lensImageRef} preserveAspectRatio="none" result="lens" />
          <feComposite in="lens" in2="rest" operator="over" result="map" />
          <feDisplacementMap ref={lensMapRef} in="SourceGraphic" in2="map" scale="0" xChannelSelector="R" yChannelSelector="G" />
        </filter>
      </svg>
    </div>
  );
}

function releasePointer(element: Element, pointerId: number) {
  try {
    if (element.hasPointerCapture?.(pointerId)) element.releasePointerCapture(pointerId);
  } catch {
    // The capture can already be gone when the pointer is cancelled by the OS.
  }
}

export function FloatingNav({
  page,
  destination,
  inert,
  onNavigate,
  implemented,
  activeTaskCount = 0,
  attentionTaskCount = 0,
  taskProgress,
  recentlyCompleted = false,
  libraryBadgeCount = 0,
  libraryArrivalKey = 0,
  accountName,
  accountSkinUrl,
  accountRenewalNeeded,
  selectedInstance,
  onOpenInstance,
  onSearch,
  onOpenLumen,
  onManageFolders,
  onLibraryArrival,
  flightTasks = NO_TASKS,
  downloadModel,
  flightEnabled,
}: {
  page: NavigationPage;
  destination: DestinationPage;
  inert?: boolean;
  onNavigate: (page: NavigationPage, direction?: number, onCommit?: () => void) => void;
  implemented: ReadonlySet<NavigationPage>;
  activeTaskCount?: number;
  attentionTaskCount?: number;
  taskProgress?: DownloadTask;
  recentlyCompleted?: boolean;
  libraryBadgeCount?: number;
  libraryArrivalKey?: number;
  accountName?: string;
  accountSkinUrl?: string | null;
  accountRenewalNeeded?: boolean;
  selectedInstance?: Instance;
  onOpenInstance: (id: string) => void;
  onSearch: () => void;
  /** Set once Lumen is configured; the top bar then offers it on every page. */
  onOpenLumen?: () => void;
  /** Opens the Library's folder list; the callback runs once the page is there. */
  onManageFolders: (onCommit: () => void) => void;
  onLibraryArrival?: () => void;
  flightTasks?: readonly DownloadTask[];
  /** The app's download model; the queue popover reads it instead of loading its own copy. */
  downloadModel?: DownloadTasksModel;
  flightEnabled?: boolean;
}) {
  const { t } = useTranslation();
  const { effects, reducedMotion, reducedTransparency, highContrast } = useAppearance();
  const navRef = useRef<HTMLElement>(null);
  const geometryRef = useRef<NavigationGeometry | null>(null);
  const itemRefs = useRef(new Map<string, HTMLButtonElement>());
  const pressRef = useRef<(pressed: boolean) => void>(() => {});
  const [hoveredPage, setHoveredPage] = useState<NavigationPage>();
  const [dragPage, setDragPage] = useState<NavigationPage>();
  const [highlightPage, setHighlightPage] = useState<NavigationPage | null>(() => isLayerPage(page) ? null : page);
  const [libraryArrivalPulsing, setLibraryArrivalPulsing] = useState(false);
  const [badge, setBadge] = useState({ library: libraryBadgeCount, active: activeTaskCount, displayed: libraryBadgeCount, handoff: false });
  if (badge.library !== libraryBadgeCount || badge.active !== activeTaskCount) {
    const startingHandoff = badge.active > 0 && activeTaskCount === 0 && badge.library === 0 && libraryBadgeCount > 0;
    setBadge({
      library: libraryBadgeCount,
      active: activeTaskCount,
      displayed: libraryBadgeCount || badge.displayed,
      handoff: libraryBadgeCount > 0 && (startingHandoff || badge.handoff),
    });
  }
  const pageRef = useRef(page);
  pageRef.current = page;
  const previousPageRef = useRef(page);
  const highlightTimerRef = useRef<number | null>(null);
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    target: NavigationPage;
    moved: boolean;
    top: number;
    bottom: number;
    items: { id: NavigationPage; bounds: DOMRect }[];
  } | null>(null);
  /** The pointer whose drag a layer page ended; its release does nothing. */
  const cancelledPointerRef = useRef<number | null>(null);
  const suppressClickRef = useRef(false);
  const suppressClickTimer = useRef<number | null>(null);
  const prevLibraryArrivalKeyRef = useRef(0);
  const libraryArrivalTimerRef = useRef<number | null>(null);
  const items = navigationRegistry.enabled({}).filter((item) => implemented.has(item.id));
  const destinations = items.filter((item) => item.placement === "primary");
  const layerPage = isLayerPage(page);
  const staticMotion = reducedMotion || reducedTransparency || highContrast || effects === "lite";
  const glassRefracts = useGlassRefraction();
  const pressPointRef = useRef<{ x: number; y: number } | null>(null);
  // The lens owns the "current" look: a destination label only turns current when
  // the lens covers it, so travel never shows a second highlight.
  const arrivedHighlight = useCallback((id: string) => {
    const current = pageRef.current;
    // A layer -> destination mount settles immediately; the label still waits
    // for the midpoint of the lens fade-in (the layer effect owns that switch).
    if (isLayerPage(previousPageRef.current) || isLayerPage(current) || id !== current) return;
    setHighlightPage(current);
  }, []);

  useEffect(() => () => {
    if (suppressClickTimer.current !== null) window.clearTimeout(suppressClickTimer.current);
    if (libraryArrivalTimerRef.current !== null) {
      window.clearTimeout(libraryArrivalTimerRef.current);
      libraryArrivalTimerRef.current = null;
    }
    if (highlightTimerRef.current !== null) {
      window.clearTimeout(highlightTimerRef.current);
      highlightTimerRef.current = null;
    }
  }, []);

  useLayoutEffect(() => {
    const previous = previousPageRef.current;
    previousPageRef.current = page;
    if (highlightTimerRef.current !== null) {
      window.clearTimeout(highlightTimerRef.current);
      highlightTimerRef.current = null;
    }
    const snaps = staticMotion || typeof requestAnimationFrame === "undefined";
    if (previous === page) {
      if (snaps) setHighlightPage(isLayerPage(page) ? null : page);
      return;
    }
    const previousLayer = isLayerPage(previous);
    const nextLayer = isLayerPage(page);
    const halfFade = MOTION.duration.exit * 500;
    if (!previousLayer && nextLayer) {
      // The label that is lit stays so through the first half of the lens fade.
      if (snaps) {
        setHighlightPage(null);
        return;
      }
      highlightTimerRef.current = window.setTimeout(() => {
        highlightTimerRef.current = null;
        setHighlightPage(null);
      }, halfFade);
    } else if (previousLayer && !nextLayer) {
      // On return, the destination turns current at the midpoint of the fade-in.
      setHighlightPage(null);
      if (snaps) {
        setHighlightPage(page);
        return;
      }
      highlightTimerRef.current = window.setTimeout(() => {
        highlightTimerRef.current = null;
        setHighlightPage(page);
      }, halfFade);
    } else {
      // Destination to destination: hold every label at rest until the lens
      // covers the target; layer-to-layer keeps no destination current.
      setHighlightPage(snaps && !nextLayer ? page : null);
    }
    return () => {
      if (highlightTimerRef.current !== null) {
        window.clearTimeout(highlightTimerRef.current);
        highlightTimerRef.current = null;
      }
    };
  }, [page, staticMotion]);

  // A shortcut can open a layer page while the slider is held. The slider hides
  // then, so the drag ends with it: letting go must not leave the new page.
  useLayoutEffect(() => {
    const drag = dragRef.current;
    const nav = navRef.current;
    if (!layerPage || !drag || !nav) return;
    dragRef.current = null;
    cancelledPointerRef.current = drag.pointerId;
    nav.dataset.dragging = "false";
    setDragPage(undefined);
    pressRef.current(false);
    releasePointer(nav, drag.pointerId);
  }, [layerPage]);

  useLayoutEffect(() => {
    const prevKey = prevLibraryArrivalKeyRef.current;
    prevLibraryArrivalKeyRef.current = libraryArrivalKey;
    const mediaSuppressed = typeof window !== "undefined" && typeof window.matchMedia === "function"
      && (
        window.matchMedia("(prefers-reduced-motion: reduce)").matches
        || window.matchMedia("(forced-colors: active)").matches
      );
    if (staticMotion || mediaSuppressed) {
      if (libraryArrivalTimerRef.current !== null) {
        window.clearTimeout(libraryArrivalTimerRef.current);
        libraryArrivalTimerRef.current = null;
      }
      setLibraryArrivalPulsing(false);
      return;
    }
    if (libraryArrivalKey > 0 && libraryArrivalKey > prevKey) {
      if (libraryArrivalTimerRef.current !== null) window.clearTimeout(libraryArrivalTimerRef.current);
      setLibraryArrivalPulsing(true);
      libraryArrivalTimerRef.current = window.setTimeout(() => {
        libraryArrivalTimerRef.current = null;
        setLibraryArrivalPulsing(false);
      }, MOTION.duration.enter * 1000);
    }
  }, [libraryArrivalKey, staticMotion]);

  function pageAtPointer(drag: NonNullable<typeof dragRef.current>, clientX: number, clientY: number): NavigationPage | undefined {
    if (clientY < drag.top - 18 || clientY > drag.bottom + 18) return undefined;
    let closest: NavigationPage | undefined;
    let closestDistance = Number.POSITIVE_INFINITY;
    for (const { id, bounds } of drag.items) {
      const distance = Math.abs(clientX - (bounds.left + bounds.width / 2));
      if (distance < closestDistance) {
        closest = id;
        closestDistance = distance;
      }
    }
    return closest;
  }

  function clearSuppressedClick() {
    if (suppressClickTimer.current !== null) {
      window.clearTimeout(suppressClickTimer.current);
      suppressClickTimer.current = null;
    }
    suppressClickRef.current = false;
  }

  function suppressNextClick() {
    suppressClickRef.current = true;
    if (suppressClickTimer.current !== null) window.clearTimeout(suppressClickTimer.current);
    suppressClickTimer.current = window.setTimeout(() => {
      suppressClickRef.current = false;
      suppressClickTimer.current = null;
    }, 0);
  }

  function startPress(event: ReactPointerEvent<HTMLElement>) {
    const target = event.target as Element;
    const item = target.closest<HTMLButtonElement>(".vx-floating-nav__item[data-page]");
    if (!item || !event.currentTarget.contains(item)) return;
    clearSuppressedClick();
    cancelledPointerRef.current = null;
    pressPointRef.current = { x: event.clientX, y: event.clientY };
    pressRef.current(true);
    if (event.button !== 0 || !item.classList.contains("is-active") || dragRef.current) return;
    const targetPage = item.dataset.page as NavigationPage;
    const geometry = geometryRef.current;
    if (!geometry) return;
    dragRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      target: targetPage,
      moved: false,
      top: geometry.nav.top,
      bottom: geometry.nav.bottom,
      items: [...geometry.items].map(([id, bounds]) => ({ id: id as NavigationPage, bounds })),
    };
    event.currentTarget.dataset.dragging = "true";
    setDragPage(targetPage);
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      // Pointer capture is an enhancement; the normal click path still works without it.
    }
  }

  function movePress(event: ReactPointerEvent<HTMLElement>) {
    if (event.buttons & 1) pressPointRef.current = { x: event.clientX, y: event.clientY };
    const drag = dragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) return;
    if (!drag.moved) {
      if (Math.abs(event.clientX - drag.startX) < 4) return;
      drag.moved = true;
      event.preventDefault();
    }
    const next = pageAtPointer(drag, event.clientX, event.clientY);
    if (!next || next === drag.target) return;
    drag.target = next;
    setDragPage(next);
  }

  function finishPress(event: ReactPointerEvent<HTMLElement>, commit: boolean) {
    const drag = dragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      pressRef.current(false);
      if (cancelledPointerRef.current === event.pointerId) {
        cancelledPointerRef.current = null;
        suppressNextClick();
      }
      return;
    }
    dragRef.current = null;
    event.currentTarget.dataset.dragging = "false";
    setDragPage(undefined);
    pressRef.current(false);
    releasePointer(event.currentTarget, event.pointerId);
    if (!commit) return;
    suppressNextClick();
    if (!drag.moved) {
      // Native pointer capture can retarget click to the nav instead of its
      // button. Commit this tap here, and suppress any duplicate button click.
      const bounds = drag.items.find((item) => item.id === drag.target)?.bounds;
      if (bounds && event.clientX >= bounds.left && event.clientX <= bounds.right &&
        event.clientY >= bounds.top && event.clientY <= bounds.bottom) onNavigate(drag.target);
      return;
    }
    if (drag.target !== page) onNavigate(drag.target);
  }

  const renderItem = (item: RegistryItem<NavigationPage>) => {
    const { id } = item;
    const Icon = icons[item.id] ?? Play;
    const active = id === page;
    const highlighted = id === highlightPage;
    const label = t(item.labelKey);
    const activityLabel = id === "library" && libraryBadgeCount > 0 ? ` (${libraryBadgeCount})` : "";
    return (
      <Fragment key={id}>
        {item.dividerBefore ? <span className="vx-floating-nav__divider" aria-hidden="true" /> : null}
      <button
        ref={(node) => {
          if (node) itemRefs.current.set(item.id, node);
          else itemRefs.current.delete(item.id);
        }}
        type="button"
        className={cn(
          "vx-bar-control",
          "vx-floating-nav__item",
          active && "is-active",
          highlighted && "is-highlight",
          hoveredPage === id && "is-hovered",
          dragPage === id && !active && "is-drag-target",
        )}
        data-page={id}
        data-tour-anchor={id}
        data-arrival-pulse={id === "library" && libraryArrivalPulsing && !staticMotion ? "true" : undefined}
        aria-current={active ? "page" : undefined}
        aria-label={label + activityLabel}
        aria-keyshortcuts={`Control+${navigationRegistry.ids().indexOf(id) + 1}`}
        title={label}
        onClick={(event) => {
          if (suppressClickRef.current) {
            event.preventDefault();
            event.stopPropagation();
            clearSuppressedClick();
            return;
          }
          onNavigate(id);
        }}
        onPointerEnter={(event) => {
          if (event.pointerType !== "touch") setHoveredPage(id);
        }}
        onPointerLeave={() => setHoveredPage((current) => current === id ? undefined : current)}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            pressPointRef.current = null;
            pressRef.current(true);
          }
        }}
        onKeyUp={() => pressRef.current(false)}
        onBlur={() => pressRef.current(false)}
      >
        <Icon key={id === "library" ? libraryArrivalKey : undefined} size={ICON.md} aria-hidden="true" />
        <span className="vx-floating-nav__label" data-label={label}>{label}</span>
        {id === "library" ? <span className="vx-floating-nav__count-slot" data-visible={libraryBadgeCount > 0}
          data-handoff={badge.handoff || undefined} aria-hidden="true">
          <span key={badge.displayed} className={libraryBadgeCount > 0 ? "vx-floating-nav__count" : undefined}
            aria-hidden="true">{badge.displayed > 99 ? "99+" : badge.displayed}</span>
        </span> : null}
      </button>
      </Fragment>
    );
  };
  return (
    <WindowChrome inert={inert} cluster={<>
      <InstanceAnchor instance={selectedInstance} visible={page !== "home"} onViewDetails={onOpenInstance}
        preparing={flightTasks.some(task => task.kind === "launch" && ["queued", "running", "paused"].includes(task.status))}
        onManageFolders={onManageFolders} onDownloads={() => onNavigate("downloads")} />
      <SearchTrigger onOpen={onSearch} />
      {onOpenLumen ? <LumenTrigger onOpen={onOpenLumen} /> : null}
      {implemented.has("downloads") ? <QueueIndicator activeCount={activeTaskCount} attentionCount={attentionTaskCount}
        progress={taskProgress} recentlyCompleted={recentlyCompleted} selected={page === "downloads"}
        onOpen={() => onNavigate("downloads")} onBrowse={() => onNavigate("discover")} onOpenInstance={onOpenInstance}
        tasks={flightTasks} model={downloadModel} flightEnabled={flightEnabled} onLibraryArrival={onLibraryArrival} /> : null}
      {implemented.has("accounts") ? <AccountChip name={accountName} skinUrl={accountSkinUrl}
        renewalNeeded={accountRenewalNeeded} selected={page === "accounts"} onOpen={() => onNavigate("accounts")} /> : null}
    </>}>
      <nav
        ref={navRef}
        className="vx-floating-nav"
        data-visual-owner="lens"
        data-no-world-hover
        data-motion-settled="false"
        data-hover-other={dragPage === undefined && hoveredPage !== undefined && hoveredPage !== page ? "true" : "false"}
        data-dragging="false"
        aria-label={t("common:a11y.mainNavigation")}
        onPointerDown={startPress}
        onPointerMove={movePress}
        onPointerUp={(event) => finishPress(event, true)}
        onPointerCancel={(event) => finishPress(event, false)}
        onLostPointerCapture={(event) => {
          if (dragRef.current?.pointerId === event.pointerId) finishPress(event, false);
        }}
        onPointerLeave={(event) => {
          if (!dragRef.current) {
            pressRef.current(false);
            return;
          }
          if (typeof event.currentTarget.hasPointerCapture === "function"
            && !event.currentTarget.hasPointerCapture(event.pointerId)) {
            finishPress(event, false);
          }
        }}
      >
        <LensTrail
          activeId={page}
          orderedIds={destinations.map((item) => item.id)}
          itemRefs={itemRefs}
          navRef={navRef}
          enabled={!staticMotion && !layerPage}
        />
        <div className="vx-floating-nav__group">{destinations.map(renderItem)}</div>
        <JellyNavigationIndicator
          activeId={dragPage ?? destination}
          visible={!layerPage}
          itemRefs={itemRefs}
          navRef={navRef}
          geometryRef={geometryRef}
          staticMotion={staticMotion}
          lens={glassRefracts}
          dragging={dragPage !== undefined}
          pressRef={pressRef}
          pressPointRef={pressPointRef}
          onArrive={arrivedHighlight}
        />
      </nav>
    </WindowChrome>
  );
}
