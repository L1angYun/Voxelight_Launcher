// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useLayoutEffect, useRef, useState, type AnimationEvent, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { useMotionTier } from "../../design/useMotionTier";
import { formatPlaytime } from "../../features/library/utils";
import { cn } from "../../lib/utils";
import "./instance-rings.css";

/** Eight rings, one per rolling week; the newest week is the outermost ring. */
export const INSTANCE_RING_WEEKS = 8;
export const INSTANCE_RING_DAYS = INSTANCE_RING_WEEKS * 7;
/** Arc length is reported in eighths of the busiest week (12.5% steps). */
export const INSTANCE_RING_STEPS = 8;

/**
 * One fixed 40 px instrument (`--icon-tile`), drawn 1:1 in CSS pixels so the
 * geometry snaps to whole pixels: every ring is centred on a half pixel and
 * the rings are 2 px apart, which keeps a clear 1 px gap between them at
 * DPR 1. Eight rings cannot be told apart in anything smaller.
 */
const VIEWBOX = 40;
const CENTER = VIEWBOX / 2;
const OUTER_RADIUS = 18.5;
const RING_PITCH = 2;
/** Unlit weeks are rings of square lattice dots about 3 px apart. */
const DOT_PITCH = 3;
const DOT_SIZE = 1;
const MS_PER_DAY = 86_400_000;
const DRAW_ANIMATION = "vx-instance-rings-draw";
/** A window that is unfocused, running the game or showing the scenic view stays still. */
const QUIET_SCOPE = '[data-quiet-mode], [data-scenic="true"]';

const round = (value: number) => Number(value.toFixed(3));

/**
 * Ring radii and the track dot pattern in `pathLength="100"` units. Each ring
 * holds a multiple of eight dots, each centred in its own slot, so an eighth
 * of a ring always holds whole dots and an arc never ends on one.
 */
const RING_GEOMETRY = Array.from({ length: INSTANCE_RING_WEEKS }, (_, week) => {
  const radius = OUTER_RADIUS - (INSTANCE_RING_WEEKS - 1 - week) * RING_PITCH;
  const circumference = 2 * Math.PI * radius;
  const dots = Math.max(8, Math.round(circumference / DOT_PITCH / 8) * 8);
  const dot = (DOT_SIZE * 100) / circumference;
  const margin = (100 / dots - dot) / 2;
  return { radius, dots: `0 ${round(margin)} ${round(dot)} ${round(margin)}` };
});

export interface PlayRing {
  /** 0 is the oldest week, 7 the current week. */
  week: number;
  seconds: number;
  /** 0 for a silent week, otherwise 1..8 eighths of the busiest week. */
  step: number;
  /** `step` as a percentage of the ring's circumference. */
  arc: number;
}

export interface PlayRingSummary {
  rings: PlayRing[];
  recentSeconds: number;
}

const dayNumber = (date: Date) =>
  Math.floor(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / MS_PER_DAY);

/** Strict local `YYYY-MM-DD`; invalid or impossible dates are not history. */
function localDay(key: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(key);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const date = new Date(year, month - 1, day);
  if (
    date.getFullYear() !== year
    || date.getMonth() !== month - 1
    || date.getDate() !== day
  ) {
    return null;
  }
  return dayNumber(date);
}

/**
 * Fold real local play-day totals into eight rolling weeks ending today.
 *
 * Each arc is that week's seconds as a share of the busiest visible week,
 * rounded up to one of eight steps so a short but real session never becomes
 * an empty ring. No ledger entries in the window means no rings at all.
 */
export function derivePlayRings(
  playDays: Record<string, number> | null | undefined,
  now: Date = new Date(),
): PlayRingSummary {
  const today = dayNumber(now);
  const totals = Array<number>(INSTANCE_RING_WEEKS).fill(0);
  if (playDays) {
    for (const [key, raw] of Object.entries(playDays)) {
      const date = localDay(key);
      if (date === null || typeof raw !== "number" || !Number.isFinite(raw) || raw <= 0) continue;
      const age = today - date;
      if (age < 0 || age >= INSTANCE_RING_DAYS) continue;
      const week = INSTANCE_RING_WEEKS - 1 - Math.floor(age / 7);
      totals[week] += Math.floor(raw);
    }
  }
  const busiest = Math.max(...totals);
  const rings = totals.map((seconds, week) => {
    const step = seconds > 0
      ? Math.max(1, Math.min(INSTANCE_RING_STEPS, Math.ceil((seconds / busiest) * INSTANCE_RING_STEPS)))
      : 0;
    return { week, seconds, step, arc: (step * 100) / INSTANCE_RING_STEPS };
  });
  return {
    rings,
    recentSeconds: totals.reduce((sum, seconds) => sum + seconds, 0),
  };
}

/**
 * P13 concentric play rings. Pure SVG: no canvas, no WebGL, no timer and no
 * animation frame. Played weeks are solid arcs over rings of unlit lattice
 * dots. Only the current week's arc draws (160 ms), once per mount, in the
 * Full tier of a window that is not quiet; the flag that runs it is cleared
 * when the draw ends, so a later quiet-mode exit or setting change can never
 * replay it. With no real ledger in the window nothing renders, and the
 * accessible summary only reports real totals.
 */
export function InstanceRings({
  playDays,
  now,
  className,
}: {
  playDays?: Record<string, number> | null;
  /** Test seam; production always uses today's local date. */
  now?: Date;
  className?: string;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const { rings, recentSeconds } = derivePlayRings(playDays, now);
  const visible = rings.some((ring) => ring.seconds > 0);
  const ref = useRef<HTMLSpanElement>(null);
  const [drawing, setDrawing] = useState(tier === "full");

  // Decide before the first paint of the rings: a quiet window never starts the draw.
  useLayoutEffect(() => {
    if (visible && ref.current?.closest(QUIET_SCOPE)) setDrawing(false);
  }, [visible]);

  // Leaving the Full tier ends the draw for good rather than pausing it.
  useEffect(() => {
    if (tier !== "full") setDrawing(false);
  }, [tier]);

  if (!visible) return null;

  const summary = t("library:rings.summary", { recent: formatPlaytime(recentSeconds, t) });
  const finish = (event: AnimationEvent<HTMLSpanElement>) => {
    if (event.animationName === DRAW_ANIMATION) setDrawing(false);
  };

  return (
    <span
      ref={ref}
      className={cn("vx-instance-rings", className)}
      data-drawing={drawing ? "true" : undefined}
      role="img"
      // The name is the summary; the tooltip adds how to read the chart.
      aria-label={summary}
      title={`${summary}\n${t("library:rings.legend")}`}
      onAnimationEnd={finish}
    >
      <svg
        className="vx-instance-rings__svg"
        viewBox={`0 0 ${VIEWBOX} ${VIEWBOX}`}
        width={VIEWBOX}
        height={VIEWBOX}
        fill="none"
        aria-hidden="true"
        focusable="false"
      >
        <g transform={`rotate(-90 ${CENTER} ${CENTER})`}>
          {RING_GEOMETRY.map(({ radius, dots }, week) => (
            <circle
              key={week}
              className="vx-instance-rings__track"
              cx={CENTER}
              cy={CENTER}
              r={radius}
              pathLength={100}
              strokeDasharray={dots}
            />
          ))}
          {rings.map((ring) => {
            if (ring.step === 0) return null;
            // A full week is a closed circle: a dash would leave a seam at 12 o'clock.
            const full = ring.step === INSTANCE_RING_STEPS;
            const dash = `${ring.arc} 100`;
            return (
              <circle
                key={ring.week}
                className="vx-instance-rings__arc"
                data-newest={ring.week === INSTANCE_RING_WEEKS - 1 ? "true" : undefined}
                cx={CENTER}
                cy={CENTER}
                r={RING_GEOMETRY[ring.week].radius}
                pathLength={100}
                strokeDasharray={full ? undefined : dash}
                style={{
                  "--vx-ring-mix": `${(ring.week / (INSTANCE_RING_WEEKS - 1)) * 100}%`,
                  "--vx-ring-arc": full ? "none" : dash,
                  "--vx-ring-draw": dash,
                } as CSSProperties}
              />
            );
          })}
        </g>
      </svg>
    </span>
  );
}
