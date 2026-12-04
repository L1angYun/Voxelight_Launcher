import { useEffect, useId, useRef, useState } from "react";
import { cn } from "../../lib/utils";
import "./rate-oscilloscope.css";

export const SCOPE_COLUMNS = 16;
export const SCOPE_ROWS = 4;
export const SCOPE_WIDTH = 96;
export const SCOPE_HEIGHT = 18;
/** One 3x3 voxel every 6 px horizontally and every 4.5 px vertically. */
const DOT_SIZE = 3;
const COLUMN_PITCH = SCOPE_WIDTH / SCOPE_COLUMNS;
const ROW_PITCH = SCOPE_HEIGHT / SCOPE_ROWS;
const DOT_X_OFFSET = (COLUMN_PITCH - DOT_SIZE) / 2;
const DOT_Y_OFFSET = (ROW_PITCH - DOT_SIZE) / 2;
const MIN_SCALE_BPS = 64 * 1024;
/** A peak dot stays put for this long after the visible maximum drops. */
const PEAK_HOLD_MS = 400;
const HISTORY_LIMIT = SCOPE_COLUMNS;

export interface ScopeColumns {
  levels: number[];
  peakCol: number;
  peakRow: number;
}

interface TimedSample {
  value: number;
  at: number;
}

interface ScopeState {
  samples: TimedSample[];
  peak: { col: number; row: number; at: number } | null;
}

/**
 * Normalize up to `columns` download rate samples into discrete dot-matrix
 * heights (`0..rows`) and locate the highest active sample peak.
 */
export function computeScopeColumns(
  samples: readonly number[],
  columns = SCOPE_COLUMNS,
  rows = SCOPE_ROWS,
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

function initialScope(rate: number): ScopeState {
  if (!Number.isFinite(rate) || rate <= 0) return { samples: [], peak: null };
  const columns = computeScopeColumns([rate], SCOPE_COLUMNS, SCOPE_ROWS);
  return {
    samples: [{ value: rate, at: 0 }],
    peak: columns.peakCol >= 0
      ? { col: columns.peakCol, row: columns.peakRow, at: 0 }
      : null,
  };
}

/**
 * P17 compact rate oscilloscope.
 *
 * One 6px dot `<pattern>` inside a single `<mask>` clips sixteen 3px-wide
 * vertical bars and one peak-hold dot; the whole graphic is 20 `<rect>`
 * nodes, replacing the old 80-dot grid. It only consumes the throttled `rate`
 * prop (<= 4 Hz) and schedules no polling timer or animation frame.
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
  const generatedId = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const patternId = `vx-scope-dots-${generatedId}`;
  const maskId = `vx-scope-mask-${generatedId}`;
  const [scope, setScope] = useState<ScopeState>(() => initialScope(rate));
  const lastRate = useRef(rate);

  useEffect(() => {
    if (!Number.isFinite(rate) || rate <= 0) {
      if (lastRate.current !== rate) {
        lastRate.current = rate;
        setScope({ samples: [], peak: null });
      }
      return;
    }
    if (lastRate.current === rate) return;
    lastRate.current = rate;
    const now = Date.now();
    setScope(current => {
      const samples = [...current.samples, { value: rate, at: now }].slice(-HISTORY_LIMIT);
      const columns = computeScopeColumns(samples.map(sample => sample.value), SCOPE_COLUMNS, SCOPE_ROWS);
      const currentPeak = columns.peakCol >= 0
        ? { col: columns.peakCol, row: columns.peakRow, at: now }
        : null;
      // Hold a higher previous peak for 400 ms; a lower or equal current peak
      // replaces it once that window expires.
      const held = animated
        && current.peak
        && currentPeak
        && current.peak.row > currentPeak.row
        && now - current.peak.at <= PEAK_HOLD_MS
        ? current.peak
        : currentPeak;
      return { samples, peak: held };
    });
  }, [animated, rate]);

  const { levels } = computeScopeColumns(
    scope.samples.map(sample => sample.value),
    SCOPE_COLUMNS,
    SCOPE_ROWS,
  );
  const peak = scope.peak;

  return (
    <svg
      className={cn("vx-rate-oscilloscope", className)}
      data-animated={animated ? "true" : "false"}
      width={SCOPE_WIDTH}
      height={SCOPE_HEIGHT}
      viewBox={`0 0 ${SCOPE_WIDTH} ${SCOPE_HEIGHT}`}
      fill="none"
      shapeRendering="crispEdges"
      aria-hidden="true"
      focusable="false"
    >
      <defs>
        <pattern
          id={patternId}
          width="6"
          height={ROW_PITCH}
          x={DOT_X_OFFSET}
          y={DOT_Y_OFFSET}
          patternUnits="userSpaceOnUse"
        >
          <rect width={DOT_SIZE} height={DOT_SIZE} fill="#fff" />
        </pattern>
        <mask
          id={maskId}
          maskUnits="userSpaceOnUse"
          x="0"
          y="0"
          width={SCOPE_WIDTH}
          height={SCOPE_HEIGHT}
        >
          <rect width={SCOPE_WIDTH} height={SCOPE_HEIGHT} fill={`url(#${patternId})`} />
        </mask>
      </defs>
      <g mask={`url(#${maskId})`}>
        <rect className="vx-rate-oscilloscope__grid" width={SCOPE_WIDTH} height={SCOPE_HEIGHT} />
        {Array.from({ length: SCOPE_COLUMNS }, (_, col) => {
          const height = levels[col] * ROW_PITCH;
          return (
            <rect
              key={col}
              className="vx-rate-oscilloscope__bar"
              data-level={levels[col]}
              x={DOT_X_OFFSET + col * COLUMN_PITCH}
              y={SCOPE_HEIGHT - height}
              width={DOT_SIZE}
              height={height}
            />
          );
        })}
        {peak ? (
          <rect
            className="vx-rate-oscilloscope__peak"
            data-column={peak.col}
            data-row={peak.row}
            x={DOT_X_OFFSET + peak.col * COLUMN_PITCH}
            y={DOT_Y_OFFSET + (SCOPE_ROWS - 1 - peak.row) * ROW_PITCH}
            width={DOT_SIZE}
            height={DOT_SIZE}
          />
        ) : null}
      </g>
    </svg>
  );
}
