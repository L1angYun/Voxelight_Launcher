// SPDX-License-Identifier: GPL-3.0-only
import { useLayoutEffect, useRef } from "react";
import { MOTION, type MotionTier } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import "../../design/text-reveal.css";

// The latest three 140 ms batches may still be developing. The fourth
// slot accommodates the last unscheduled fragment of the final answer.
const slots = [
  ["vx-text-reveal", "--reveal-ink"],
  ["vx-text-middle", "--middle-ink"],
  ["vx-text-tail", "--tail-ink"],
  ["vx-text-last", "--last-ink"],
] as const;
type Batch = { from: number; to: number; start: number };
export interface InkHandoff {
  batches: Batch[];
  length: number;
  suffix: string;
}

function duration(tier: MotionTier) {
  return tier === "none" ? 0 : (tier === "full" ? MOTION.duration.enter * 2 : MOTION.duration.slow) * 1000;
}

export function createInkTrail() {
  let visible = "";
  let batches: Batch[] = [];
  return {
    update(body: HTMLElement | undefined, tier: MotionTier) {
      const before = visible;
      visible = body?.textContent ?? "";
      const now = performance.now();
      const ms = duration(tier);
      if (!body || !ms) {
        batches = [];
        return;
      }
      // Finishing a bold span or inline code can remove the literal
      // delimiters from the previous render. Fade only the new suffix.
      let offset = before.length;
      if (!visible.startsWith(before)) {
        batches = [];
        const plain = before.replace(/[*_`~]/g, "");
        if (!plain || !visible.startsWith(plain)) return;
        offset = plain.length;
      }
      if (visible.length > offset) {
        batches.unshift({ from: offset, to: visible.length, start: now });
      }
      batches = batches.filter(batch => now - batch.start < ms).slice(0, slots.length - 1);
      return paint(body, batches, ms, now, tier === "full" && visible.length > offset);
    },
    handoff(): InkHandoff {
      return { batches, length: visible.length, suffix: visible.slice(-32) };
    },
  };
}

// React can replace a text node even when its prefix did not change.
// Rebind the active ranges, preserving their original clocks. Offsets
// are UTF-16 just like Range. No extra spans, copies or layout work.
function paint(body: HTMLElement, batches: Batch[], ms: number, now: number, follow = false) {
  if (!batches.length || !ms || typeof CSS === "undefined" || !CSS.highlights
    || typeof Highlight === "undefined" || !body.animate) return;
  const cleanups: Array<() => void> = [];
  const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  let node = walker.nextNode() as Text | null;
  let base = 0;
  for (let i = batches.length - 1; i >= 0; i--) {
    const { from, to, start } = batches[i];
    const elapsed = Math.max(0, now - start);
    if (elapsed >= ms) continue;
    while (node && base + node.length <= from) {
      base += node.length;
      node = walker.nextNode() as Text | null;
    }
    if (!node) break;
    const range = document.createRange();
    range.setStart(node, from - base);
    while (node && base + node.length < to) {
      base += node.length;
      node = walker.nextNode() as Text | null;
    }
    if (!node) break;
    range.setEnd(node, to - base);
    // The spark already sits at the end of the latest text. Move it from
    // the first new glyph on that line, never across the preceding line.
    if (follow && i === 0 && typeof range.getClientRects === "function") {
      const block = node.parentElement?.closest("p, h3, h4, h5, h6, li");
      const rects = block ? range.getClientRects() : undefined;
      const last = rects?.[rects.length - 1];
      if (block && last && last.width > 0) {
        // Catch up at the leading edge of a burst, without sweeping
        // the whole paragraph if the provider delivers a screenful.
        const travel = Math.min(last.width, last.height * 6);
        const glide = block.animate(
          [{ translate: `-${travel}px` }, { translate: "0px" }],
          { pseudoElement: "::after", easing: "linear", duration: MOTION.duration.content * 1000 },
        );
        cleanups.push(() => glide.cancel());
      }
    }
    const [name, prop] = slots[i];
    const highlight = CSS.highlights.get(name) ?? new Highlight();
    highlight.add(range);
    CSS.highlights.set(name, highlight);
    const fade = body.animate([{ [prop]: "6%" }, { [prop]: "100%" }],
      { duration: ms, delay: -elapsed, easing: "ease-in-out", fill: "backwards" });
    const release = () => {
      highlight.delete(range);
      if (!highlight.size && CSS.highlights.get(name) === highlight) CSS.highlights.delete(name);
    };
    fade.onfinish = release;
    cleanups.push(() => { fade.cancel(); release(); });
  }
  return () => cleanups.forEach(cleanup => cleanup());
}

// A long render can use up the whole fade before React commits the
// final DOM. Start only the unseen tail on that commit. Remember its
// clock across remounts without retaining a conversation after closure.
const firstPaint = new WeakMap<InkHandoff, number>();

// The final Markdown replaces the inert preview. Finish the current fades
// there without delaying the actual reply, even when the last packet is big.
export function useFinalInk(handoff: InkHandoff | undefined) {
  const ref = useRef<HTMLDivElement>(null);
  const { tier } = useMotionTier();
  useLayoutEffect(() => {
    const body = ref.current;
    if (!handoff || !body) return;
    const now = performance.now();
    const at = firstPaint.get(handoff) ?? now;
    firstPaint.set(handoff, at);
    const ms = duration(tier);
    if (now - at >= ms) return;
    const final = body.textContent ?? "";
    const { length, suffix, batches } = handoff;
    if (final.length < length || final.slice(length - suffix.length, length) !== suffix) return;
    const rest = { from: length, to: final.length, start: at };
    return paint(body, final.length > length ? [rest, ...batches] : batches, ms, now);
  }, [handoff, tier]);
  return ref;
}
