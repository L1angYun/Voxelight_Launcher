// SPDX-License-Identifier: GPL-3.0-only
import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import { easeAt } from "../../components/ui/glide";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

const EMPTY = ".vx-assistant-empty";

interface Point { x: number; y: number }

/** A picture of an element: no second element may answer to its ids. */
function picture(element: HTMLElement) {
  const copy = element.cloneNode(true) as HTMLElement;
  for (const node of [copy, ...copy.querySelectorAll("[id]")]) node.removeAttribute("id");
  return copy;
}

/** Fades out a copy of what the transcript showed, over the place where it stood. */
function leave(box: HTMLElement, copies: { node: HTMLElement; rect: DOMRect }[]) {
  if (!copies.length) return;
  const frame = box.getBoundingClientRect();
  const layer = document.createElement("div");
  layer.className = "vx-assistant-leaving";
  layer.inert = true;
  layer.setAttribute("aria-hidden", "true");
  for (const { node, rect } of copies) {
    node.classList.add("vx-assistant-leaving__item");
    Object.assign(node.style, {
      left: `${rect.left - frame.left}px`, top: `${rect.top - frame.top}px`,
      width: `${rect.width}px`, height: `${rect.height}px`,
    });
    layer.append(node);
  }
  box.append(layer);
  const fade = layer.animate([{ opacity: 1 }, { opacity: 0 }], {
    duration: MOTION.duration.content * 1000, easing: `cubic-bezier(${MOTION.ease.join(",")})`, fill: "forwards",
  });
  void fade.finished.catch(() => undefined).then(() => layer.remove());
}

/**
 * The two hand-overs of a transcript that starts or ends: what was there fades
 * out in place, and a sent message travels from the composer into its bubble.
 * The copies live outside the scroll area, so a first token, a glide to the
 * latest message or a new row never cuts them.
 */
export function useSentMessage({ shell, transcript, field, entries, open }: {
  shell: RefObject<HTMLDivElement | null>;
  transcript: RefObject<HTMLDivElement | null>;
  field: RefObject<HTMLTextAreaElement | null>;
  /** The transcript itself: a new conversation can be as long as the one it replaces. */
  entries: readonly unknown[];
  open: boolean;
}) {
  const { tier } = useMotionTier();
  const pending = useRef<{ from?: Point; copies: { node: HTMLElement; rect: DOMRect }[] } | null>(null);
  const flight = useRef<(() => void) | null>(null);

  const capture = useCallback((sending: boolean) => {
    pending.current = null;
    const view = transcript.current;
    const input = field.current;
    if (!view || !input || tier !== "full" || !view.animate || view.closest('[data-gliding="true"]')) return;
    if (window.matchMedia("(prefers-reduced-motion: reduce), (forced-colors: active), (prefers-contrast: more)").matches) return;
    const bounds = view.getBoundingClientRect();
    const empty = view.querySelector<HTMLElement>(EMPTY);
    const shown = empty ? [empty] : sending ? [] : [...view.querySelectorAll<HTMLElement>(".vx-assistant-transcript-content > *")];
    const copies = shown.flatMap((element) => {
      const rect = element.getBoundingClientRect();
      if (!rect.height || rect.bottom <= bounds.top || rect.top >= bounds.bottom) return [];
      return [{ node: picture(element), rect }];
    });
    const rect = input.getBoundingClientRect();
    const style = getComputedStyle(input);
    pending.current = {
      copies,
      from: sending && input.value.trim() ? {
        x: rect.left + Number.parseFloat(style.paddingLeft), y: rect.top + Number.parseFloat(style.paddingTop),
      } : undefined,
    };
  }, [field, tier, transcript]);

  useLayoutEffect(() => {
    const start = pending.current;
    pending.current = null;
    const view = transcript.current;
    const host = shell.current;
    if (!start || !view?.parentElement || !host || !open) return;
    leave(view.parentElement, start.copies);
    // A cleared transcript hands over to the welcome, which arrives under the star.
    if (!entries.length) {
      const parts = view.querySelectorAll<HTMLElement>(`${EMPTY} > p, ${EMPTY} .vx-button`);
      parts.forEach((part, index) => part.animate(
        [{ opacity: 0, translate: `0 ${MOTION.overlay.offset}px` }, { opacity: 1, translate: "0 0" }],
        {
          duration: MOTION.duration.slow * 1000, delay: MOTION.duration.content * 1000 + index * MOTION.duration.exit * 500,
          easing: `cubic-bezier(${MOTION.ease.join(",")})`, fill: "backwards",
        },
      ));
      return;
    }
    const bubble = [...view.querySelectorAll<HTMLElement>(".vx-assistant-message--user")].at(-1);
    if (!start.from || !bubble) return;
    const size = bubble.getBoundingClientRect();
    // A pasted wall of text has no short way to travel; it only arrives.
    if (!size.height || size.height > view.clientHeight * .6) return;
    flight.current?.();
    const origin = host.getBoundingClientRect();
    const style = getComputedStyle(bubble);
    const from = {
      x: start.from.x - Number.parseFloat(style.paddingLeft), y: start.from.y - Number.parseFloat(style.paddingTop),
    };
    const copy = picture(bubble);
    copy.inert = true;
    copy.classList.add("vx-assistant-sent");
    copy.setAttribute("aria-hidden", "true");
    copy.style.width = `${size.width}px`;
    copy.style.height = `${size.height}px`;
    const place = (x: number, y: number) => { copy.style.transform = `translate(${x - origin.left}px, ${y - origin.top}px)`; };
    place(from.x, from.y);
    host.append(copy);
    // Transparent, not hidden: the log still announces the message at once.
    bubble.style.opacity = "0";
    const ms = MOTION.flightMs * Math.min(1, Math.max(.6, Math.sqrt(Math.hypot(size.left - from.x, size.top - from.y) / view.clientHeight)));
    copy.animate([{ backgroundColor: "transparent" }, {}], { duration: ms / 2, easing: "ease-out" });
    // The empty composer shows its hint only once the words have left it.
    const input = field.current;
    input?.setAttribute("data-sending", "");
    let frame = 0;
    const land = () => {
      cancelAnimationFrame(frame);
      copy.remove();
      bubble.style.removeProperty("opacity");
      input?.removeAttribute("data-sending");
      window.removeEventListener("resize", land);
      if (flight.current === land) flight.current = null;
    };
    const began = performance.now();
    const step = (now: number) => {
      const t = Math.max(0, now - began) / ms;
      // The bubble's own place moves while the view glides to it.
      const to = bubble.getBoundingClientRect();
      if (t >= 1 || !to.height || view.closest('[data-gliding="true"]')) {
        land();
        return;
      }
      const at = easeAt(MOTION.easeTravel, t);
      if (from.y - copy.getBoundingClientRect().top > size.height) input?.removeAttribute("data-sending");
      const y = from.y + (to.top - from.y) * at;
      // A quick, long answer can carry the bubble out of the view: the copy leaves
      // over the same edge as the real one would.
      const over = view.getBoundingClientRect().top - y;
      if (over >= size.height) {
        land();
        return;
      }
      copy.style.clipPath = over > 0 ? `inset(${over}px 0 0)` : "";
      place(from.x + (to.left - from.x) * at, y);
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    window.addEventListener("resize", land);
    flight.current = land;
  }, [entries, field, open, shell, transcript]);

  // A closed window, a changed tier or a conversation that is gone lands it at once.
  useLayoutEffect(() => () => flight.current?.(), [open, tier]);

  return capture;
}
