import { useEffect, type RefObject } from "react";
import { cn } from "../../lib/utils";
import "./card-glow.css";

const HOST_SELECTOR = "[data-card-glow-host]";
const GLOW_SELECTOR = ":scope > .vx-card-glow";
const COARSE_POINTER_QUERY = "(hover: none), (pointer: coarse)";

/**
 * Decorative near-field lattice layer for a card. It is intentionally inert:
 * the list container owns the single delegated pointer listener and writes
 * `--vx-card-glow-x` / `--vx-card-glow-y` onto this span only.
 */
export function CardGlow({ className }: { className?: string }) {
  return <span className={cn("vx-card-glow", className)} aria-hidden="true" data-active="false" />;
}

function matchesMedia(query: string): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
  try {
    return window.matchMedia(query).matches;
  } catch {
    // A host without a working MediaQueryList is treated as a capable desktop.
    return false;
  }
}

/**
 * The resolved effects tier is the primary gate. The document attributes and
 * media queries are a second, environment-level line of defence so the glow
 * can never keep a listener alive in Lite, reduced-motion, reduced-transparency,
 * high-contrast, forced-colors or coarse-pointer sessions.
 */
function glowEnvironmentDisabled(): boolean {
  if (typeof document !== "undefined") {
    const { dataset } = document.documentElement;
    if (
      dataset.effects === "lite"
      || dataset.reducedMotion === "true"
      || dataset.reducedTransparency === "true"
      || dataset.highContrast === "true"
    ) {
      return true;
    }
  }
  return matchesMedia(COARSE_POINTER_QUERY)
    || matchesMedia("(prefers-reduced-motion: reduce)")
    || matchesMedia("(prefers-reduced-transparency: reduce)")
    || matchesMedia("(prefers-contrast: more)")
    || matchesMedia("(forced-colors: active)");
}

/**
 * One passive pointermove + pointerleave delegation per card list. The active
 * host is resolved through `closest`; only its own `.vx-card-glow` child is
 * written, and only once per animation frame. No listener is attached when the
 * effect is disabled.
 */
export function useCardGlowContainer(
  containerRef: RefObject<HTMLElement | null>,
  enabled: boolean,
) {
  useEffect(() => {
    if (!enabled) return;
    const container = containerRef.current;
    if (!container || glowEnvironmentDisabled()) return;

    let frame = 0;
    let host: HTMLElement | null = null;
    let glow: HTMLElement | null = null;
    let hostLeft = 0;
    let hostTop = 0;
    let pointerX = 0;
    let pointerY = 0;

    const cancelFrame = () => {
      if (!frame) return;
      cancelAnimationFrame(frame);
      frame = 0;
    };

    const deactivate = () => {
      cancelFrame();
      if (glow) glow.dataset.active = "false";
      host = null;
      glow = null;
    };

    const flush = () => {
      frame = 0;
      if (!glow) return;
      glow.style.setProperty("--vx-card-glow-x", `${pointerX}px`);
      glow.style.setProperty("--vx-card-glow-y", `${pointerY}px`);
      glow.dataset.active = "true";
    };

    const activate = (nextHost: HTMLElement) => {
      if (nextHost === host) return;
      if (glow) glow.dataset.active = "false";
      host = nextHost;
      glow = nextHost.querySelector<HTMLElement>(GLOW_SELECTOR);
      if (!glow) {
        host = null;
        cancelFrame();
        return;
      }
      // One synchronous read per entered card, never once per pointer frame.
      const rect = nextHost.getBoundingClientRect();
      hostLeft = rect.left;
      hostTop = rect.top;
    };

    const onPointerMove = (event: PointerEvent) => {
      if (event.pointerType === "touch") {
        deactivate();
        return;
      }
      const target = event.target;
      if (!(target instanceof Element)) {
        deactivate();
        return;
      }
      const nextHost = target.closest<HTMLElement>(HOST_SELECTOR);
      if (!nextHost || !container.contains(nextHost)) {
        deactivate();
        return;
      }
      activate(nextHost);
      if (!glow) return;
      pointerX = Math.round(event.clientX - hostLeft);
      pointerY = Math.round(event.clientY - hostTop);
      if (!frame) frame = requestAnimationFrame(flush);
    };

    const onPointerLeave = () => deactivate();

    container.addEventListener("pointermove", onPointerMove, { passive: true });
    container.addEventListener("pointerleave", onPointerLeave, { passive: true });
    return () => {
      deactivate();
      container.removeEventListener("pointermove", onPointerMove);
      container.removeEventListener("pointerleave", onPointerLeave);
    };
  }, [containerRef, enabled]);
}
