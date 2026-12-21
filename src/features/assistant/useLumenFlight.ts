// SPDX-License-Identifier: GPL-3.0-only
import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

const welcome = ".vx-assistant-empty .vx-lumen-star";
const avatar = ".vx-assistant-avatar .vx-lumen-mark";

function visibleMark(view: HTMLElement, empty: boolean) {
  const bounds = view.getBoundingClientRect();
  return Array.from(view.querySelectorAll<SVGSVGElement>(empty ? welcome : avatar)).reverse().find(node => {
    const rect = node.getBoundingClientRect();
    return rect.width && rect.top >= bounds.top && rect.bottom <= bounds.bottom;
  });
}

// Measure only on the two user actions. The travelling mark lives outside
// the scroll area, so a first token can replace the waiting row mid-flight.
export function useLumenFlight(transcript: RefObject<HTMLDivElement | null>, open: boolean, empty: boolean, maximized: boolean) {
  const { tier } = useMotionTier();
  const source = useRef<{ rect: DOMRect; star?: SVGSVGElement } | null>(null);
  const capture = useCallback(() => {
    source.current = null;
    const view = transcript.current;
    if (!view || tier !== "full" || !view.animate || view.closest('[data-gliding="true"]')) return;
    if (window.matchMedia("(prefers-reduced-motion: reduce), (forced-colors: active), (prefers-contrast: more)").matches) return;
    const mark = visibleMark(view, empty);
    const moving = view.parentElement?.querySelector<SVGSVGElement>(".vx-assistant-flight");
    const from = moving ?? mark;
    if (from) source.current = { rect: from.getBoundingClientRect(), star: empty ? mark : undefined };
  }, [transcript, tier, empty]);

  useLayoutEffect(() => {
    const start = source.current;
    source.current = null;
    const view = transcript.current;
    const box = view?.parentElement;
    if (!open || tier !== "full" || !start || !view || !box) return;
    const target = visibleMark(view, empty);
    const template = empty ? target : start.star;
    if (!target || !template) return;
    const end = target.getBoundingClientRect();
    const frame = box.getBoundingClientRect();
    const star = template.cloneNode(true) as SVGSVGElement;
    star.classList.add("vx-assistant-flight");
    box.dataset.starFlight = empty ? "back" : "out";
    box.append(star);
    const size = star.getBoundingClientRect().width;
    const center = (rect: DOMRect) => ({
      x: rect.left - frame.left + (rect.width - size) / 2,
      y: rect.top - frame.top + (rect.height - size) / 2,
    });
    const a = center(start.rect);
    const b = center(end);
    const arc = Math.min(size, Math.abs(b.x - a.x) / 4, frame.height / 6);
    const frames = Array.from({ length: 25 }, (_, index) => {
      const t = index / 24;
      const lift = Math.sin(Math.PI * t);
      const x = a.x + (b.x - a.x) * t;
      const y = a.y + (b.y - a.y) * t + lift * arc;
      const scale = (start.rect.width * (1 - t) + end.width * t) / size + lift * .16;
      const turn = (empty ? -180 : 180) * t;
      return { transform: `translate(${x}px, ${y}px) rotate(${turn}deg) scale(${scale})` };
    });
    const animation = star.animate(frames, {
      duration: (MOTION.duration.ambient + MOTION.duration.enter) * 1000,
      easing: `cubic-bezier(${MOTION.easeInOut.join(",")})`, fill: "both",
    });
    const finish = () => {
      view.removeEventListener("scroll", finish);
      window.removeEventListener("resize", finish);
      if (star.parentElement !== box) return;
      star.remove();
      delete box.dataset.starFlight;
      animation.cancel();
    };
    view.addEventListener("scroll", finish, { passive: true });
    window.addEventListener("resize", finish);
    void animation.finished.then(finish, finish);
    return finish;
  }, [transcript, open, empty, maximized, tier]);

  return capture;
}
