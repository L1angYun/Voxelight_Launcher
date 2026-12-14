import { memo, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type HTMLAttributes, type Key, type RefObject } from "react";
import { MOTION, motionDuration, type MotionTier } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import "./selection.css";

interface SectionPanelProps extends HTMLAttributes<HTMLDivElement> {
  selectionKey: Key;
  inset?: boolean;
  /** Where this section stands among its siblings. With it, a change has a side: the
      old section leaves towards it and the new one comes from the other. */
  order?: number;
  /** The direction in which the tabs or the rail lists the sections. */
  axis?: "x" | "y";
  /** The sections share a visible box, which grows or shrinks to the new one. */
  boxed?: boolean;
  /** The new section's rows arrive one by one, so the panel does not move under them. */
  rows?: boolean;
  /** Runs when another section has taken the place of the last one. */
  onArrive?: () => void;
}

const animates = () => typeof Element !== "undefined" && typeof Element.prototype.animate === "function";
const ease = (curve: readonly number[]) => `cubic-bezier(${curve.join(",")})`;
const shift = (axis: "x" | "y", px: number) => axis === "x" ? `translate(${px}px, 0px)` : `translate(0px, ${px}px)`;

/**
 * Shows one of several sections. In the Full tier an ordered section leaves for
 * 80 ms, like a page does, before the next one slides in beside the moving
 * mark; a press half-way only changes which one comes. Everywhere else the
 * outgoing subtree unmounts at once and its replacement fades in from a visible
 * start, so the panel is never empty between the two.
 */
export function SectionPanel({ selectionKey, order, axis = "x", boxed = false, rows = false, onArrive, ...props }: SectionPanelProps) {
  const { tier } = useMotionTier();
  const node = useRef<HTMLDivElement>(null);
  const [shown, setShown] = useState({ key: selectionKey, order });
  const moves = order !== undefined && shown.order !== undefined && tier === "full" && animates();
  const changed = shown.key !== selectionKey;
  // Without a way out the next section is simply there, in this same render.
  if (changed && !moves) setShown({ key: selectionKey, order });
  const leaving = changed && moves;
  const next = useRef({ key: selectionKey, order });
  next.current = { key: selectionKey, order };
  const from = useRef<{ side: number; height: number } | null>(null);

  useLayoutEffect(() => {
    const element = node.current;
    if (!leaving || !element) return;
    const side = () => Math.sign((next.current.order ?? 0) - (shown.order ?? 0)) || 1;
    const wasInert = element.hasAttribute("inert");
    element.toggleAttribute("inert", true);
    // From how it looks now, spelled out: a list that waits for its next results
    // is being dimmed, and without a first frame the fade would start at that end.
    const { opacity, transform } = getComputedStyle(element);
    const exit = element.animate([{ opacity: opacity || "1", transform: transform && transform !== "none" ? transform : shift(axis, 0) }, { opacity: 0, transform: shift(axis, -side() * MOTION.page.exitOffset) }], { duration: motionDuration("full", "exit") * 1000, easing: ease(MOTION.easeExit), fill: "forwards" });
    // A timer rather than the animation's end: a hidden window pauses animations.
    const timer = window.setTimeout(() => {
      // Measured now: the box may still have been on its way to this section's height.
      from.current = { side: side(), height: element.getBoundingClientRect().height };
      setShown(next.current);
    }, motionDuration("full", "exit") * 1000);
    return () => {
      window.clearTimeout(timer);
      exit.cancel();
      if (!wasInert) element.removeAttribute("inert");
    };
  }, [axis, leaving, shown]);

  const arrive = useRef(onArrive);
  useEffect(() => { arrive.current = onArrive; });
  const mounted = useRef(shown.key);
  const entering = useRef<Animation[]>([]);
  const resizing = useRef<Animation | undefined>(undefined);
  useEffect(() => () => {
    for (const animation of entering.current) animation.cancel();
    entering.current = [];
  }, [tier]);
  useLayoutEffect(() => {
    if (mounted.current === shown.key) return;
    mounted.current = shown.key;
    const element = node.current;
    const start = from.current;
    from.current = null;
    entering.current = [];
    if (start && element) {
      const options = { duration: motionDuration("full", "enter") * 1000, easing: ease(MOTION.ease) };
      if (!rows) entering.current.push(element.animate([
        { opacity: 0, transform: shift(axis, start.side * MOTION.page.enterOffset) },
        { opacity: 1, transform: "translate(0px, 0px)" },
      ], options));
      const height = element.getBoundingClientRect().height;
      if (boxed && Math.abs(height - start.height) > 1) {
        resizing.current = element.animate([
          { height: `${start.height}px`, overflowY: "clip" },
          { height: `${height}px`, overflowY: "clip" },
        ], { ...options, duration: motionDuration("full", "slow") * 1000 });
        entering.current.push(resizing.current);
      }
    }
    arrive.current?.();
  }, [axis, boxed, rows, shown.key]);

  // A host that looks for something inside needs the whole section at once.
  useLayoutEffect(() => { if (!boxed) resizing.current?.cancel(); }, [boxed]);

  return <Section {...props} key={shown.key} node={node} tier={tier} frozen={leaving} />;
}

/** A section on its way out keeps its last content: the host already renders the next one. */
const Section = memo(function Section({ node, tier, frozen: _frozen, inset, className, style, ...props }: HTMLAttributes<HTMLDivElement> & {
  node: RefObject<HTMLDivElement | null>;
  tier: MotionTier;
  frozen: boolean;
  inset?: boolean;
}) {
  return <div {...props} ref={node} className={cn("vx-section-panel", className)}
    data-section-motion={tier} data-inset={inset ? "" : undefined}
    style={{ ...style, "--section-duration": `${motionDuration(tier, "content")}s` } as CSSProperties} />;
}, (_previous, next) => next.frozen);
