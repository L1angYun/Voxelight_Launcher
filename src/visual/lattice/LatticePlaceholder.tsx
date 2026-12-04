import { useEffect, useRef, useState, type CSSProperties } from "react";
import { MOTION } from "../../design/motion";
import { cn } from "../../lib/utils";
import "./lattice-grammar.css";
import "./lattice-placeholder.css";

/**
 * Context-free dot-matrix loading skeleton. Waits `delayMs` before showing so
 * instant cache hits never flicker, then holds at least `minHoldMs` once visible.
 */
export function LatticePlaceholder({
  active,
  rows = 4,
  variant = "media",
  delayMs = MOTION.delay.loadingMs,
  minHoldMs = 300,
  className,
}: {
  active: boolean;
  rows?: number;
  variant?: "media" | "row";
  delayMs?: number;
  minHoldMs?: number;
  className?: string;
}) {
  const [visible, setVisible] = useState(false);
  const shownAtRef = useRef<number | null>(null);
  const showTimerRef = useRef<number | undefined>(undefined);
  const hideTimerRef = useRef<number | undefined>(undefined);

  useEffect(() => {
    window.clearTimeout(showTimerRef.current);
    window.clearTimeout(hideTimerRef.current);

    if (active) {
      if (shownAtRef.current !== null) return;
      if (delayMs <= 0) {
        shownAtRef.current = Date.now();
        setVisible(true);
        return;
      }
      showTimerRef.current = window.setTimeout(() => {
        shownAtRef.current = Date.now();
        setVisible(true);
      }, delayMs);
      return;
    }

    if (shownAtRef.current === null) {
      setVisible(false);
      return;
    }

    const elapsed = Date.now() - shownAtRef.current;
    const remaining = Math.max(0, minHoldMs - elapsed);
    if (remaining === 0) {
      shownAtRef.current = null;
      setVisible(false);
      return;
    }
    hideTimerRef.current = window.setTimeout(() => {
      shownAtRef.current = null;
      setVisible(false);
    }, remaining);
  }, [active, delayMs, minHoldMs]);

  useEffect(() => {
    return () => {
      window.clearTimeout(showTimerRef.current);
      window.clearTimeout(hideTimerRef.current);
    };
  }, []);

  if (!visible) return null;

  const rowCount = Math.min(8, Math.max(1, Math.round(rows)));

  return (
    <div
      className={cn("vx-lattice-placeholder", className)}
      data-variant={variant}
      aria-hidden="true"
    >
      {Array.from({ length: rowCount }, (_, index) => (
        <div className="vx-lattice-placeholder__item" key={index} style={{ "--i": index } as CSSProperties}>
          {variant === "media" ? <span className="vx-lattice-placeholder__tile"><span className="vx-dot-field" data-pitch="card" /></span> : null}
          <div className="vx-lattice-placeholder__lines">
            <span className="vx-lattice-placeholder__bar vx-lattice-placeholder__bar--title"><span className="vx-dot-field" data-pitch="card" /></span>
            <span className="vx-lattice-placeholder__bar vx-lattice-placeholder__bar--body"><span className="vx-dot-field" data-pitch="card" /></span>
            <span className="vx-lattice-placeholder__bar vx-lattice-placeholder__bar--meta"><span className="vx-dot-field" data-pitch="card" /></span>
          </div>
        </div>
      ))}
    </div>
  );
}
