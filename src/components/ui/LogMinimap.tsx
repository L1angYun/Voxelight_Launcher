import { useMemo, useRef, type CSSProperties, type PointerEvent } from "react";
import { cn } from "../../lib/utils";
import "./log-minimap.css";

export type LogMinimapLevel = "error" | "warn" | "info" | "debug" | "other";
export type LogMinimapSeverity = "empty" | "other" | "info" | "warn" | "error";

const SEVERITY_RANK: Record<LogMinimapSeverity, number> = {
  empty: 0,
  other: 1,
  info: 2,
  warn: 3,
  error: 4,
};

function toSeverity(level: LogMinimapLevel): LogMinimapSeverity {
  if (level === "error") return "error";
  if (level === "warn") return "warn";
  if (level === "info") return "info";
  return "other";
}

/**
 * Bucket log lines into at most `bucketCount` cells, preserving the highest
 * severity inside each bucket (`error > warn > info > other`).
 */
export function bucketLogLevels(
  levels: readonly LogMinimapLevel[],
  bucketCount = 48,
): LogMinimapSeverity[] {
  if (!levels.length || bucketCount <= 0) return [];
  const count = Math.min(bucketCount, levels.length);
  const buckets = Array<LogMinimapSeverity>(count).fill("empty");
  for (let i = 0; i < levels.length; i++) {
    const bucketIndex = Math.min(count - 1, Math.floor((i * count) / levels.length));
    const severity = toSeverity(levels[i]);
    if (SEVERITY_RANK[severity] > SEVERITY_RANK[buckets[bucketIndex]]) {
      buckets[bucketIndex] = severity;
    }
  }
  return buckets;
}

/**
 * Vertical game-log density minimap showing error/warn clusters and current viewport window.
 */
export function LogMinimap({
  levels,
  scrollFraction,
  viewportFraction,
  onJump,
  className,
}: {
  levels: readonly LogMinimapLevel[];
  scrollFraction: number;
  viewportFraction: number;
  onJump: (fraction: number) => void;
  className?: string;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const draggingRef = useRef(false);
  const buckets = useMemo(() => bucketLogLevels(levels), [levels]);
  if (!buckets.length) return null;

  const span = Math.min(1, Math.max(0.08, Number.isFinite(viewportFraction) ? viewportFraction : 0.25));
  const clampedScroll = Math.min(1, Math.max(0, Number.isFinite(scrollFraction) ? scrollFraction : 0));
  const topPct = clampedScroll * (1 - span) * 100;
  const heightPct = span * 100;

  function jumpFromClientY(clientY: number) {
    const rect = rootRef.current?.getBoundingClientRect();
    if (!rect || rect.height <= 0) return;
    const raw = (clientY - rect.top) / rect.height;
    onJump(Math.min(1, Math.max(0, raw)));
  }

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    draggingRef.current = true;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    jumpFromClientY(event.clientY);
  }

  function onPointerMove(event: PointerEvent<HTMLDivElement>) {
    if (!draggingRef.current) return;
    jumpFromClientY(event.clientY);
  }

  function onPointerUp(event: PointerEvent<HTMLDivElement>) {
    if (!draggingRef.current) return;
    draggingRef.current = false;
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  }

  return (
    <div
      ref={rootRef}
      className={cn("vx-log-minimap", className)}
      aria-hidden="true"
      style={{
        "--vx-minimap-top": `${topPct.toFixed(2)}%`,
        "--vx-minimap-height": `${heightPct.toFixed(2)}%`,
      } as CSSProperties}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
    >
      <div className="vx-log-minimap__track">
        {buckets.map((severity, index) => (
          <span
            key={index}
            className="vx-log-minimap__cell"
            data-severity={severity}
          />
        ))}
      </div>
      <div className="vx-log-minimap__viewport" />
    </div>
  );
}
