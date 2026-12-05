import { useEffect, useRef, useState, type CSSProperties } from "react";
import { MOTION } from "../../design/motion";
import { cn } from "../../lib/utils";
import "./lattice-grammar.css";
import "./lattice-placeholder.css";

/**
 * A skeleton block: a soft fill carrying the placeholder's own 4 px dot field
 * (the grammar only ships a 6 px fine pitch), and a second copy of the same
 * field whose gradient is the passing light. Both layers share the local mask,
 * so the band only ever lights the dots, never the fill.
 */
function DotBlock({ className }: { className: string }) {
  return (
    <span className={cn("vx-lattice-placeholder__block", className)}>
      <span className="vx-dot-field vx-lattice-placeholder__dots" />
      <span className="vx-dot-field vx-lattice-placeholder__sweep" />
    </span>
  );
}

/**
 * Context-free dot-matrix loading skeleton. Waits `delayMs` before showing so
 * instant cache hits never flicker, then holds at least `minHoldMs` once visible.
 * Every block of a row inherits the row's `--i`, and the sweep is positioned in
 * row coordinates, so each row has one light band at one x instead of one loop
 * per block.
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
          {variant === "media" ? <DotBlock className="vx-lattice-placeholder__icon" /> : null}
          <div className="vx-lattice-placeholder__body">
            {variant === "media" ? (
              <div className="vx-lattice-placeholder__title-line">
                <DotBlock className="vx-lattice-placeholder__title" />
              </div>
            ) : <DotBlock className="vx-lattice-placeholder__title" />}
            <div className="vx-lattice-placeholder__description">
              <div className="vx-lattice-placeholder__description-line">
                <DotBlock className="vx-lattice-placeholder__line vx-lattice-placeholder__line--first" />
              </div>
              <div className="vx-lattice-placeholder__description-line">
                <DotBlock className="vx-lattice-placeholder__line vx-lattice-placeholder__line--second" />
              </div>
            </div>
            {variant === "media" ? (
              <div className="vx-lattice-placeholder__chips">
                {[0, 1, 2].map((chip) => <DotBlock className="vx-lattice-placeholder__chip" key={chip} />)}
              </div>
            ) : null}
          </div>
        </div>
      ))}
    </div>
  );
}
