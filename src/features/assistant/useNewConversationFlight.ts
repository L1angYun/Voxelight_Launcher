// SPDX-License-Identifier: GPL-3.0-only
import { useLayoutEffect, useRef, type RefObject } from "react";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

// Only a deliberate press of + starts the flight. Resuming a tab or opening
// an automatic diagnosis must never replay a new conversation's welcome.
export function useNewConversationFlight(
  dialog: RefObject<HTMLDialogElement | null>, selected: number, open: boolean, maximized: boolean,
) {
  const { tier } = useMotionTier();
  const source = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    const button = source.current;
    source.current = null;
    const host = dialog.current;
    if (!button || !host || !open || tier !== "full" || !button.animate || host.dataset.gliding) return;
    if (window.matchMedia("(prefers-reduced-motion: reduce), (forced-colors: active), (prefers-contrast: more)").matches) return;
    const panel = host.querySelector<HTMLElement>(".vx-threads__slot:not([inert]) .vx-assistant-empty");
    const target = panel?.querySelector<SVGSVGElement>(".vx-lumen-star");
    if (!panel || !target) return;
    const start = button.getBoundingClientRect();
    const flight = document.createElement("div");
    flight.className = "vx-thread-birth";
    flight.setAttribute("aria-hidden", "true");
    const star = target.cloneNode(true) as SVGSVGElement;
    const tail = Array.from({ length: 6 }, () => document.createElement("i"));
    flight.append(...tail, star);
    host.append(flight);
    // The modal itself may still be scaling in. Both endpoints must use
    // coordinates local to this layer, even during the first few frames.
    const layer = flight.getBoundingClientRect();
    if (!layer.width || !layer.height) { flight.remove(); return; }
    const originX = (start.left + start.width / 2 - layer.left) * flight.offsetWidth / layer.width;
    const originY = (start.top + start.height / 2 - layer.top) * flight.offsetHeight / layer.height;
    panel.dataset.arriving = "";
    const duration = (MOTION.duration.ambient + MOTION.duration.slow) * 1000;
    const easing = `cubic-bezier(${MOTION.ease.join(",")})`;
    const arrivals = Array.from(panel.querySelectorAll("p, button"), (node, i) =>
      node.animate([{ opacity: 0, transform: "translateY(45%)" }, { opacity: 1, transform: "translateY(0)" }], {
        duration: MOTION.duration.slow * 1000, delay: duration * (.58 + i * .095), easing, fill: "backwards",
      }));
    const spin = button.querySelector("svg")?.animate(
      [{ transform: "rotate(0)" }, { transform: "rotate(135deg) scale(.58)" }, { transform: "rotate(270deg)" }],
      { duration: MOTION.duration.ambient * 1000, easing },
    );
    let frame = 0;
    function finish() {
      cancelAnimationFrame(frame);
      flight.remove();
      panel?.removeAttribute("data-arriving");
      arrivals.forEach(animation => animation.cancel());
      spin?.cancel();
      window.removeEventListener("resize", finish);
    }
    // The tab strip is still opening. Follow its changing destination and
    // move only the travelling layers on each frame.
    const t0 = performance.now();
    function draw(now: number) {
      if (!target?.isConnected) { finish(); return; }
      const end = target.getBoundingClientRect();
      const box = flight.getBoundingClientRect();
      if (!box.width || !box.height) { finish(); return; }
      const dx = (end.left + end.width / 2 - box.left) * flight.offsetWidth / box.width - originX;
      const dy = (end.top + end.height / 2 - box.top) * flight.offsetHeight / box.height - originY;
      const time = Math.min(1, Math.max(0, (now - t0) / duration));
      const at = (p: number) => {
        const u = p * p * (3 - 2 * p);
        const arc = 4 * u * (1 - u);
        const x = originX + dx * u + dy * arc * .16;
        const y = originY + dy * u - dx * arc * .16;
        return `translate3d(${x}px,${y}px,0) translate(-50%, -50%)`;
      };
      const scale = .23 + .77 * time + .46 * Math.sin(Math.PI * time) ** 2;
      star.style.transform = `${at(time)} rotate(${90 * (1 - time) ** 2}deg) scale(${scale})`;
      tail.forEach((dot, i) => {
        const strength = Math.sin(Math.PI * time) * (1 - i / tail.length);
        dot.style.opacity = String(strength);
        dot.style.transform = `${at(Math.max(0, time - .033 * (i + 1)))} scale(${strength})`;
      });
      if (time < 1) frame = requestAnimationFrame(draw);
      else {
        flight.remove();
        panel?.removeAttribute("data-arriving");
        window.removeEventListener("resize", finish);
      }
    }
    window.addEventListener("resize", finish);
    draw(t0);
    return finish;
  }, [dialog, selected, open, maximized, tier]);

  return (button: HTMLButtonElement) => { source.current = button; };
}
