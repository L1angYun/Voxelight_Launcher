import { useLayoutEffect, useRef, useState } from "react";
import { MOTION } from "../../design/motion";
import type { InstallQueue } from "./useInstallQueue";

interface Flight { key: string; art: HTMLElement; rect: DOMRect }

function fly({ art, rect }: Flight, icon: HTMLElement, land: () => void) {
  const end = icon.getBoundingClientRect();
  const clone = art.cloneNode(true) as HTMLElement;
  clone.classList.add("vx-queue-flight");
  clone.setAttribute("aria-hidden", "true");
  Object.assign(clone.style, { left: rect.left + "px", top: rect.top + "px", width: rect.width + "px", height: rect.height + "px" });
  document.body.append(clone);
  const x = end.left + end.width / 2 - rect.left - rect.width / 2;
  const y = end.top + end.height / 2 - rect.top - rect.height / 2;
  const scale = icon.offsetWidth / rect.width;
  const path = clone.animate([
    { transform: "translate(0,0) scale(1)", opacity: 1 },
    { transform: `translate(${x * .55}px,${y * .42 - 32}px) scale(1.06) rotate(-7deg)`, offset: .46 },
    { transform: `translate(${x}px,${y}px) scale(${scale}) rotate(var(--landing-angle, 0deg))`, opacity: 1 },
  ], { duration: MOTION.flightMs, easing: `cubic-bezier(${MOTION.easeInOut})`, fill: "forwards" });
  // The next slot can move when a previous flight lands or the bar expands.
  let frame: number;
  const follow = () => {
    const progress = path.effect?.getComputedTiming().progress ?? 0;
    if (progress > .46) {
      const blend = (progress - .46) / (1 - .46);
      const live = icon.getBoundingClientRect();
      const dx = live.left - end.left + (live.width - end.width) / 2;
      const dy = live.top - end.top + (live.height - end.height) / 2;
      clone.style.translate = `${dx * blend}px ${dy * blend}px`;
      clone.style.setProperty("--landing-angle", icon.closest('[data-expanded="true"]') ? "0deg" : "4deg");
    }
    frame = requestAnimationFrame(follow);
  };
  frame = requestAnimationFrame(follow);
  path.onfinish = path.oncancel = land;
  // Hold the final frame until React actually commits the tile in its place.
  return () => {
    cancelAnimationFrame(frame);
    path.onfinish = path.oncancel = null;
    path.cancel();
    clone.remove();
  };
}

// Selection is immediate. Only the dock's presentation waits for arrival.
export function useQueueFlight(queue: InstallQueue, full: boolean) {
  const [pending, setPending] = useState<Flight[]>([]);
  const target = useRef<HTMLDivElement>(null);
  const running = useRef(new Map<Flight, () => void>());
  const start = (key: string, art: HTMLElement) => {
    const rect = art.getBoundingClientRect();
    if (full && rect.width && typeof art.animate === "function") {
      setPending(list => [...list, { key, art, rect }]);
    }
  };
  useLayoutEffect(() => {
    const active = running.current;
    return () => {
      for (const stop of active.values()) stop();
      active.clear();
    };
  }, []);
  useLayoutEffect(() => {
    const active = running.current;
    for (const [flight, stop] of active) {
      if (!pending.includes(flight)) {
        stop();
        active.delete(flight);
      }
    }
    for (const flight of pending) {
      const land = () => setPending(list => list.filter(item => item !== flight));
      if (!full || !target.current || !queue.items.some(item => item.key === flight.key)) {
        land();
      } else if (!active.has(flight)) {
        active.set(flight, fly(flight, target.current, land));
      }
    }
  }, [full, pending, queue.items]);
  const landed = queue.items.filter(item => !pending.some(flight => flight.key === item.key));
  return { start, target, landed };
}
