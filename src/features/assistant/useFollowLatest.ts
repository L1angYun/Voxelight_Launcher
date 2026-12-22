// SPDX-License-Identifier: GPL-3.0-only
import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

/** Closer to the end than this counts as reading the latest message. */
const NEAR_PX = 24;
/** The view covers all but a twentieth of the way to a new end in duration.enter. */
const FOLLOW_MS = MOTION.duration.enter * 1000 / 3;
const UPWARD_KEYS = new Set(["ArrowUp", "PageUp", "Home"]);

/**
 * Keeps a transcript at its latest message. New content glides into view in the
 * Full tier, and a view that changes its own size (the tabs, the approval card,
 * the window) stays at the end without a glide. A player who scrolls up is left
 * alone until they come back.
 */
export function useFollowLatest(view: RefObject<HTMLDivElement | null>) {
  const { tier } = useMotionTier();
  const [atLatest, setAtLatest] = useState(true);
  const latest = useRef(true);
  const frame = useRef<number | null>(null);
  // The last position this hook knows about: anything else is the player's scroll.
  const known = useRef(0);

  const measure = useCallback(() => {
    const el = view.current;
    if (!el || !el.clientHeight) return;
    known.current = el.scrollTop;
    latest.current = el.scrollHeight - el.scrollTop - el.clientHeight <= NEAR_PX;
    setAtLatest(latest.current);
  }, [view]);

  const stop = useCallback(() => {
    if (frame.current === null) return false;
    cancelAnimationFrame(frame.current);
    frame.current = null;
    return true;
  }, []);

  const jump = useCallback(() => {
    const el = view.current;
    if (!el || !latest.current || !el.clientHeight) return;
    stop();
    el.scrollTop = el.scrollHeight;
    known.current = el.scrollTop;
  }, [stop, view]);

  const follow = useCallback(() => {
    const el = view.current;
    if (!el || !latest.current || !el.clientHeight) return;
    if (tier !== "full") {
      jump();
      return;
    }
    if (frame.current !== null) return;
    let shown = el.scrollTop;
    let before = performance.now();
    const step = (now: number) => {
      // Someone else moved the view: the player, or a report that opens itself.
      if (Math.abs(el.scrollTop - shown) > 1.5) {
        frame.current = null;
        measure();
        return;
      }
      const gap = el.scrollHeight - el.clientHeight - shown;
      if (gap <= 0.5) {
        frame.current = null;
        jump();
        return;
      }
      const elapsed = Math.min(50, Math.max(0, now - before));
      before = now;
      shown += Math.min(gap, Math.max(0.5, gap * (1 - Math.exp(-elapsed / FOLLOW_MS))));
      el.scrollTop = shown;
      known.current = el.scrollTop;
      frame.current = requestAnimationFrame(step);
    };
    frame.current = requestAnimationFrame(step);
  }, [jump, measure, tier, view]);

  const toLatest = useCallback(() => {
    latest.current = true;
    setAtLatest(true);
    follow();
  }, [follow]);

  /**
   * The browser reports a scroll late, this hook's own included, when a view that
   * is still changing size is already past it. Reads the view again only if it
   * really stands somewhere else.
   */
  const settle = useCallback(() => {
    const el = view.current;
    if (el && frame.current === null && Math.abs(el.scrollTop - known.current) > 1) measure();
  }, [measure, view]);

  useLayoutEffect(() => {
    const el = view.current;
    if (!el) return;
    const release = () => { if (stop()) measure(); };
    const wheel = (event: WheelEvent) => { if (event.deltaY < 0) release(); };
    const key = (event: KeyboardEvent) => { if (UPWARD_KEYS.has(event.key)) release(); };
    // A press on the view itself is its scroll bar.
    const press = (event: PointerEvent) => { if (event.target === el) release(); };
    el.addEventListener("wheel", wheel, { passive: true });
    el.addEventListener("touchmove", release, { passive: true });
    el.addEventListener("keydown", key);
    el.addEventListener("pointerdown", press);
    const observer = typeof ResizeObserver === "undefined" ? null
      : new ResizeObserver(() => { if (frame.current === null) jump(); });
    observer?.observe(el);
    return () => {
      el.removeEventListener("wheel", wheel);
      el.removeEventListener("touchmove", release);
      el.removeEventListener("keydown", key);
      el.removeEventListener("pointerdown", press);
      observer?.disconnect();
      stop();
    };
  }, [jump, measure, stop, view]);

  return { atLatest, follow, jump, toLatest, settle };
}
