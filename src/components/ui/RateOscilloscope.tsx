import { useEffect, useRef, useState } from "react";
import { cn } from "../../lib/utils";
import "./rate-oscilloscope.css";

const DEFAULT_COLUMNS = 16;
const DEFAULT_ROWS = 5;
const MIN_SCALE_BPS = 64 * 1024;
const PEAK_HOLD_MS = 400;

export interface ScopeColumns {
  levels: number[];
  peakCol: number;
  peakRow: number;
}

/**
 * Normalize up to `columns` download rate samples into discrete dot-matrix heights
 * (`0..rows`) and locate the highest active sample peak.
 */
export function computeScopeColumns(
  samples: readonly number[],
  columns = DEFAULT_COLUMNS,
  rows = DEFAULT_ROWS,
): ScopeColumns {
  const levels = Array<number>(columns).fill(0);
  if (!samples.length || columns <= 0 || rows <= 0) {
    return { levels, peakCol: -1, peakRow: -1 };
  }

  const tail = samples.slice(-columns);
  const startOffset = columns - tail.length;
  let peakValue = 0;
  for (const sample of tail) {
    if (Number.isFinite(sample) && sample > peakValue) peakValue = sample;
  }
  if (peakValue <= 0) {
    return { levels, peakCol: -1, peakRow: -1 };
  }

  const scale = Math.max(MIN_SCALE_BPS, peakValue);
  let peakCol = -1;
  let peakRow = -1;

  for (let i = 0; i < tail.length; i++) {
    const sample = tail[i];
    if (!Number.isFinite(sample) || sample <= 0) continue;
    const col = startOffset + i;
    const height = Math.min(rows, Math.max(1, Math.round((sample / scale) * rows)));
    levels[col] = height;
    const topRow = height - 1;
    if (topRow >= peakRow) {
      peakRow = topRow;
      peakCol = col;
    }
  }

  return { levels, peakCol, peakRow };
}

/**
 * 16x5 dot-matrix rate oscilloscope consuming existing throttled rate updates
 * without scheduling extra network or polling timers.
 */
export function RateOscilloscope({
  rate,
  animated = true,
  className,
}: {
  rate: number;
  animated?: boolean;
  className?: string;
}) {
  const [samples, setSamples] = useState<number[]>(() =>
    Number.isFinite(rate) && rate > 0 ? [rate] : [],
  );
  const lastRecordedRate = useRef<number | null>(null);

  useEffect(() => {
    if (!Number.isFinite(rate) || rate <= 0) return;
    if (lastRecordedRate.current === rate) return;
    lastRecordedRate.current = rate;
    setSamples((current) => [...current.slice(-(DEFAULT_COLUMNS - 1)), rate]);
  }, [rate]);

  const { levels, peakCol, peakRow } = computeScopeColumns(samples);
  const [heldPeak, setHeldPeak] = useState<{ col: number; row: number } | null>(() =>
    peakCol >= 0 ? { col: peakCol, row: peakRow } : null,
  );

  useEffect(() => {
    if (peakCol < 0) {
      setHeldPeak(null);
      return;
    }
    if (!animated) {
      setHeldPeak({ col: peakCol, row: peakRow });
      return;
    }
    setHeldPeak((current) => {
      if (!current || peakRow >= current.row) {
        return { col: peakCol, row: peakRow };
      }
      return current;
    });
    const timer = window.setTimeout(() => {
      setHeldPeak({ col: peakCol, row: peakRow });
    }, PEAK_HOLD_MS);
    return () => window.clearTimeout(timer);
  }, [animated, peakCol, peakRow]);

  return (
    <svg
      className={cn("vx-rate-scope", className)}
      data-animated={animated ? "true" : "false"}
      width="96"
      height="24"
      viewBox="0 0 96 24"
      fill="none"
      aria-hidden="true"
      focusable="false"
    >
      {Array.from({ length: DEFAULT_COLUMNS }, (_, col) =>
        Array.from({ length: DEFAULT_ROWS }, (__, row) => {
          const lit = row < levels[col];
          const isPeak = heldPeak?.col === col && heldPeak?.row === row;
          const x = 1.5 + col * 6;
          const y = 19.5 - row * 4.5;
          return (
            <rect
              key={`${col}-${row}`}
              className="vx-rate-scope__dot"
              data-lit={lit ? "true" : "false"}
              data-peak={isPeak ? "true" : undefined}
              x={x}
              y={y}
              width="3"
              height="3"
              rx="0.5"
            />
          );
        }),
      )}
    </svg>
  );
}
