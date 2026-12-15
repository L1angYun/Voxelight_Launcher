import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState, type HTMLAttributes, type Key, type ReactNode, type Ref } from "react";
import { MOTION, type MotionTier } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import { Glide, type GlideClock } from "./glide";
import "./size-glide.css";

export type SizeGlideAxis = "height" | "width" | "both";

export interface SizeGlideProps extends HTMLAttributes<HTMLDivElement> {
  children?: ReactNode;
  /** The sides that follow the content. Width only for a box that really changes width. */
  axis?: SizeGlideAxis;
  /** Names what is shown. A new name dissolves the old content into the new one inside the glide. */
  swapKey?: Key;
  /** Classes for the element that holds the content (each layer while swapping): its layout, such as a grid gap. */
  contentClassName?: string;
  ref?: Ref<HTMLDivElement>;
  /** For tests: the clock the glide runs on. */
  clock?: GlideClock;
}

const ease = (curve: readonly number[]) => `cubic-bezier(${curve.join(",")})`;

const animates = (node: Element) => typeof node.animate === "function";
const canAnimate = () => typeof Element !== "undefined" && typeof Element.prototype.animate === "function";

/** The motion tier; no motion outside the app's appearance or where nothing can animate (tests). */
function useTierOrStill(): MotionTier {
  let tier: MotionTier;
  try {
    tier = useMotionTier().tier;
  } catch {
    return "none";
  }
  return canAnimate() ? tier : "none";
}

/** A layer on its way out keeps its last content: the host already renders the next one. */
const Frozen = memo(function Frozen({ children }: { children: ReactNode; frozen: boolean }) {
  return <>{children}</>;
}, (_previous, next) => next.frozen);

/**
 * A box whose content changes size. In the Full tier the box glides from the
 * size on screen to the new one (MOTION.glide), picks up a new target mid-way
 * without a jerk, and clips its content only while it moves, so an open box
 * never cuts a focus ring or a popover. Lite and reduced motion take the new
 * size at once. With a `swapKey` the old content stays on top as a fading
 * layer while the new one fades in, so another item never cuts in.
 */
export function SizeGlide({ children, axis = "height", swapKey, className, contentClassName, ref, clock, ...rest }: SizeGlideProps) {
  const tier = useTierOrStill();
  const tierRef = useRef<MotionTier>(tier);
  tierRef.current = tier;
  const outer = useRef<HTMLDivElement | null>(null);
  const inner = useRef<HTMLDivElement | null>(null);
  const glides = useRef<readonly Glide[]>([]);
  const leavingCount = useRef(0);

  const key = swapKey === undefined ? undefined : String(swapKey);
  const [shown, setShown] = useState(key);
  const [leaving, setLeaving] = useState<readonly string[]>([]);
  if (key !== shown) {
    setShown(key);
    setLeaving(list => {
      const rest = list.filter(item => item !== key && item !== shown);
      return tier === "full" && shown !== undefined && key !== undefined ? [...rest, shown] : rest;
    });
  }

  // How the box hides what does not fit yet while it moves, settled before it is held.
  const clipWith = useRef<Partial<CSSStyleDeclaration> | null | undefined>(undefined);
  const ownOverflow = useRef<Partial<CSSStyleDeclaration>>({});
  const prepareClip = useCallback(() => {
    const box = outer.current;
    if (!box || box.hasAttribute("data-glide-clip")) return;
    const style = getComputedStyle(box);
    // A scroll box already clips. It must not show a scroll bar for content that is
    // only on its way in, nor lose its scroll position, so it hides instead of clipping,
    // and one that scrolls already is left alone.
    clipWith.current = /auto|scroll/.test(`${style.overflowY} ${style.overflowX}`)
      ? box.scrollHeight > box.clientHeight + 1 ? null : { overflowY: "hidden" }
      : axis === "height" ? { overflowY: "clip" } : { overflow: "clip" };
  }, [axis]);
  const syncClip = useCallback(() => {
    const box = outer.current;
    if (!box) return;
    const clipping = leavingCount.current > 0 || glides.current.some(glide => glide.gliding);
    if (clipping === box.hasAttribute("data-glide-clip")) return;
    if (clipping && clipWith.current === undefined) prepareClip();
    box.toggleAttribute("data-glide-clip", clipping);
    if (clipping) {
      ownOverflow.current = { overflow: box.style.overflow, overflowY: box.style.overflowY };
      Object.assign(box.style, clipWith.current ?? {});
    } else {
      Object.assign(box.style, ownOverflow.current);
      clipWith.current = undefined;
    }
  }, [prepareClip]);

  const setOuter = useCallback((node: HTMLDivElement | null) => {
    outer.current = node;
    if (typeof ref === "function") return ref(node);
    if (ref) ref.current = node;
  }, [ref]);

  useLayoutEffect(() => {
    const box = outer.current, content = inner.current;
    if (!box || !content || typeof ResizeObserver === "undefined") return;
    // The box's own padding and border sit around the content it measures.
    const chrome = { x: 0, y: 0 };
    const measureChrome = () => {
      const style = getComputedStyle(box);
      if (style.boxSizing !== "border-box") return Object.assign(chrome, { x: 0, y: 0 });
      const sum = (...values: string[]) => values.reduce((total, value) => total + (Number.parseFloat(value) || 0), 0);
      chrome.x = sum(style.paddingLeft, style.paddingRight, style.borderLeftWidth, style.borderRightWidth);
      chrome.y = sum(style.paddingTop, style.paddingBottom, style.borderTopWidth, style.borderBottomWidth);
    };
    const height = new Glide(value => { box.style.height = value === null ? "" : `${value + chrome.y}px`; syncClip(); }, clock);
    const width = new Glide(value => { box.style.width = value === null ? "" : `${value + chrome.x}px`; syncClip(); }, clock);
    glides.current = [height, width];
    let last: { width: number; height: number } | null = null;
    const observer = new ResizeObserver(entries => {
      const { width: nextWidth, height: nextHeight } = entries[entries.length - 1].contentRect;
      const before = last;
      last = { width: nextWidth, height: nextHeight };
      // Nothing to glide from: the first size, a box that was not laid out (a closed
      // dialog), a window being resized (the width moved under a height glide), Lite,
      // reduced motion, or a hidden window.
      const still = !before || before.width < .5 || nextWidth < .5 || tierRef.current !== "full"
        || (axis === "height" && Math.abs(nextWidth - before.width) > .5)
        || document.visibilityState === "hidden";
      if (still) {
        height.settle();
        width.settle();
        return;
      }
      if (!height.gliding && !width.gliding) {
        measureChrome();
        prepareClip();
      }
      if (axis !== "width") height.to(nextHeight, before.height);
      if (axis !== "height") width.to(nextWidth, before.width);
      if (!box.hasAttribute("data-glide-clip")) clipWith.current = undefined;
    });
    observer.observe(content);
    return () => {
      observer.disconnect();
      height.settle();
      width.settle();
      glides.current = [];
    };
  }, [axis, clock, prepareClip, syncClip]);

  const nodes = useRef(new Map<string, HTMLDivElement>());
  const fades = useRef(new Map<string, Animation>());
  const timers = useRef(new Map<string, number>());
  const layerRef = (layer: string) => (node: HTMLDivElement) => {
    nodes.current.set(layer, node);
    return () => { if (nodes.current.get(layer) === node) nodes.current.delete(layer); };
  };

  useLayoutEffect(() => {
    leavingCount.current = leaving.length;
    syncClip();
  }, [leaving, syncClip]);

  const previous = useRef(shown);
  useLayoutEffect(() => {
    const old = previous.current;
    previous.current = shown;
    if (old === shown) return;
    const motion = tierRef.current;
    if (motion === "none") return;
    if (shown !== undefined) {
      const node = nodes.current.get(shown);
      const timer = timers.current.get(shown);
      if (timer !== undefined) window.clearTimeout(timer);
      timers.current.delete(shown);
      // Coming back before it was gone: it fades in again from where its fade-out got to.
      const running = fades.current.get(shown);
      const from = running && node ? getComputedStyle(node).opacity || "0" : "0";
      running?.cancel();
      fades.current.delete(shown);
      if (node && animates(node)) {
        fades.current.set(shown, node.animate([{ opacity: from }, { opacity: 1 }], motion === "full"
          ? { duration: MOTION.glide.inMs, delay: running ? 0 : MOTION.glide.inAtMs, easing: ease(MOTION.ease), fill: "backwards" }
          : { duration: MOTION.duration.content * 1000, easing: ease(MOTION.ease), fill: "backwards" }));
      }
    }
    if (motion !== "full" || old === undefined) return;
    const node = nodes.current.get(old);
    if (node && animates(node)) {
      const from = getComputedStyle(node).opacity || "1";
      fades.current.get(old)?.cancel();
      fades.current.set(old, node.animate([{ opacity: from }, { opacity: 0 }],
        { duration: MOTION.glide.outMs, easing: ease(MOTION.easeExit), fill: "forwards" }));
    }
    // A timer rather than the animation's end: a hidden window pauses animations.
    timers.current.set(old, window.setTimeout(() => {
      timers.current.delete(old);
      fades.current.get(old)?.cancel();
      fades.current.delete(old);
      setLeaving(list => list.filter(item => item !== old));
    }, MOTION.glide.outMs));
  }, [shown]);

  useEffect(() => () => {
    for (const timer of timers.current.values()) window.clearTimeout(timer);
    timers.current.clear();
    for (const fade of fades.current.values()) fade.cancel();
    fades.current.clear();
  }, []);

  const swapping = shown !== undefined;
  return (
    <div {...rest} ref={setOuter} className={cn("vx-size-glide", className)} data-axis={axis === "height" ? undefined : axis}>
      <div ref={inner} className={cn("vx-size-glide__content", !swapping && contentClassName)}>
        {swapping ? [shown, ...leaving.filter(item => item !== shown)].map(layer => {
          const live = layer === shown;
          return (
            <div key={layer} ref={layerRef(layer)} className={cn("vx-size-glide__layer", contentClassName)}
              data-leaving={live ? undefined : ""} inert={!live || undefined} aria-hidden={live ? undefined : true}>
              <Frozen frozen={!live}>{live ? children : null}</Frozen>
            </div>
          );
        }) : children}
      </div>
    </div>
  );
}
