import { useEffect, useRef } from "react";
import { cn } from "../../lib/utils";
import "./card-glow.css";

const glowListeners = new Set<(enabled: boolean) => void>();
let glowEnabled = false;
let stopWatchingGlow: (() => void) | undefined;

function watchGlowAvailability(listener: (enabled: boolean) => void) {
  if (!stopWatchingGlow) {
    const root = document.documentElement;
    const media = window.matchMedia?.("(hover: none), (pointer: coarse), (prefers-reduced-motion: reduce), (forced-colors: active)");
    const update = () => {
      const { dataset } = root;
      const enabled = !media?.matches && dataset.effects !== "lite" && dataset.motion !== "static"
        && dataset.reducedMotion !== "true" && dataset.highContrast !== "true";
      if (enabled === glowEnabled) return;
      glowEnabled = enabled;
      for (const notify of glowListeners) notify(enabled);
    };
    const observer = new MutationObserver(update);
    observer.observe(root, {
      attributes: true,
      attributeFilter: ["data-effects", "data-motion", "data-reduced-motion", "data-high-contrast"],
    });
    media?.addEventListener?.("change", update);
    stopWatchingGlow = () => {
      observer.disconnect();
      media?.removeEventListener?.("change", update);
    };
    update();
  }
  glowListeners.add(listener);
  listener(glowEnabled);
  return () => {
    glowListeners.delete(listener);
    if (glowListeners.size === 0) {
      stopWatchingGlow?.();
      stopWatchingGlow = undefined;
    }
  };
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
    let rafId = 0;
    let pendingX = 0;
    let pendingY = 0;

    const flush = () => {
      rafId = 0;
      el.style.setProperty("--vx-card-glow-x", `${pendingX}px`);
      el.style.setProperty("--vx-card-glow-y", `${pendingY}px`);
      el.dataset.active = "true";
    };

    const hideGlow = () => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      if (el.dataset.active === "true") el.dataset.active = "false";
    };

    const handlePointerMove = (event: PointerEvent) => {
      if (event.pointerType === "touch") return hideGlow();
      const rect = parent.getBoundingClientRect();
      pendingX = Math.round(event.clientX - rect.left);
      pendingY = Math.round(event.clientY - rect.top);
      if (!rafId) {
        rafId = requestAnimationFrame(flush);
      }
    };

    const detach = () => {
      parent.removeEventListener("pointermove", handlePointerMove);
      parent.removeEventListener("pointerleave", hideGlow);
      hideGlow();
    };
    const unsubscribe = watchGlowAvailability((enabled) => {
      if (enabled) {
        parent.addEventListener("pointermove", handlePointerMove);
        parent.addEventListener("pointerleave", hideGlow);
      } else {
        detach();
      }
    });
    return () => {
      unsubscribe();
      detach();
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
