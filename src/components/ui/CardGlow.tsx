import { useEffect, useRef } from "react";
import { cn } from "../../lib/utils";
import "./card-glow.css";

function isGlowDisabled(): boolean {
  if (typeof document !== "undefined") {
    const { dataset } = document.documentElement;
    if (
      dataset.effects === "lite"
      || dataset.motion === "static"
      || dataset.reducedMotion === "true"
      || dataset.highContrast === "true"
    ) {
      return true;
    }
  }
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    if (
      window.matchMedia("(hover: none), (pointer: coarse)").matches
      || window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      return true;
    }
  }
  return false;
}

/**
 * Context-free decorative pointer-proximity lattice layer for cards.
 * Writes `--vx-card-glow-x` / `--vx-card-glow-y` strictly onto its own `<span>`.
 */
export function CardGlow({ className }: { className?: string }) {
  const ref = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    const el = ref.current;
    const parent = el?.parentElement;
    if (!el || !parent) return;
    if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
      if (window.matchMedia("(hover: none), (pointer: coarse)").matches) return;
    }

    let rafId = 0;
    let pendingX = 0;
    let pendingY = 0;

    const flush = () => {
      rafId = 0;
      el.style.setProperty("--vx-card-glow-x", `${pendingX}px`);
      el.style.setProperty("--vx-card-glow-y", `${pendingY}px`);
      el.dataset.active = "true";
    };

    const handlePointerMove = (event: PointerEvent) => {
      if (event.pointerType === "touch" || isGlowDisabled()) {
        if (rafId) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
        el.dataset.active = "false";
        return;
      }
      const rect = parent.getBoundingClientRect();
      pendingX = Math.round(event.clientX - rect.left);
      pendingY = Math.round(event.clientY - rect.top);
      if (!rafId) {
        rafId = requestAnimationFrame(flush);
      }
    };

    const handlePointerLeave = () => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      el.dataset.active = "false";
    };

    parent.addEventListener("pointermove", handlePointerMove);
    parent.addEventListener("pointerleave", handlePointerLeave);
    return () => {
      if (rafId) cancelAnimationFrame(rafId);
      parent.removeEventListener("pointermove", handlePointerMove);
      parent.removeEventListener("pointerleave", handlePointerLeave);
    };
  }, []);

  return (
    <span
      ref={ref}
      className={cn("vx-card-glow", className)}
      aria-hidden="true"
      data-active="false"
    />
  );
}
