// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useLayoutEffect, useRef, useState, type AnimationEvent, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { useMotionTier } from "../../design/useMotionTier";
import { formatPlaytime } from "../../features/library/utils";
import { cn } from "../../lib/utils";
import "./play-weeks.css";

/** Eight columns, one per rolling week; the last one ends today. */
export const PLAY_WEEKS = 8;
export const PLAY_WEEKS_DAYS = PLAY_WEEKS * 7;
/** A short but real week still shows: the least share of its column, in percent. */
const LEAST_SHARE = 10;
const MS_PER_DAY = 86_400_000;
const RISE_ANIMATION = "vx-play-weeks-rise";
/** A window that is unfocused, running the game or showing the scenic view stays still. */
const QUIET_SCOPE = '[data-quiet-mode], [data-scenic="true"]';

export interface PlayWeek {
  /** 0 is the oldest week, 7 the last seven days. */
  week: number;
  seconds: number;
  /** The week as a percentage of the busiest one; 0 for a silent week. */
  share: number;
}

export interface PlayWeekSummary {
  weeks: PlayWeek[];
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
 * Each column is that week's seconds as a share of the busiest visible week.
 * No ledger entries in the window means no chart at all.
 */
export function derivePlayWeeks(
  playDays: Record<string, number> | null | undefined,
  now: Date = new Date(),
): PlayWeekSummary {
  const today = dayNumber(now);
  const totals = Array<number>(PLAY_WEEKS).fill(0);
  if (playDays) {
    for (const [key, raw] of Object.entries(playDays)) {
      const date = localDay(key);
      if (date === null || typeof raw !== "number" || !Number.isFinite(raw) || raw <= 0) continue;
      const age = today - date;
      if (age < 0 || age >= PLAY_WEEKS_DAYS) continue;
      totals[PLAY_WEEKS - 1 - Math.floor(age / 7)] += Math.floor(raw);
    }
  }
  const busiest = Math.max(...totals);
  return {
    weeks: totals.map((seconds, week) => ({
      week,
      seconds,
      share: seconds > 0 ? Math.max(LEAST_SHARE, Number(((seconds / busiest) * 100).toFixed(2))) : 0,
    })),
    recentSeconds: totals.reduce((sum, seconds) => sum + seconds, 0),
  };
}

/**
 * Play time of the last eight weeks as solid columns. Every week has its own
 * column, filled from the bottom to its share of the busiest week, so one
 * played week already reads as "this week, and nothing before it".
 *
 * Plain elements: no canvas, no timer, no animation frame. The fills rise
 * once per mount, in the Full tier of a window that is not quiet. The flag
 * that runs the rise goes when the last played week has arrived, so a later
 * quiet-mode exit or setting change can never replay it. With no real ledger
 * in the window nothing renders.
 */
export function PlayWeeks({
  playDays,
  now,
  byWeek = false,
  className,
}: {
  playDays?: Record<string, number> | null;
  /** Name every week instead of the total, where the total already stands beside the chart. */
  byWeek?: boolean;
  /** Test seam; production always uses today's local date. */
  now?: Date;
  className?: string;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const { weeks, recentSeconds } = derivePlayWeeks(playDays, now);
  const visible = recentSeconds > 0;
  const lastPlayed = weeks.filter((week) => week.seconds > 0).at(-1)?.week;
  const ref = useRef<HTMLSpanElement>(null);
  const [rising, setRising] = useState(tier === "full");

  // Decide before the first paint of the columns: a quiet window never starts the rise.
  useLayoutEffect(() => {
    if (visible && ref.current?.closest(QUIET_SCOPE)) setRising(false);
  }, [visible]);

  // Leaving the Full tier ends the rise for good rather than pausing it.
  useEffect(() => {
    if (tier !== "full") setRising(false);
  }, [tier]);

  if (!visible) return null;

  const summary = t("library:weeks.summary", { recent: formatPlaytime(recentSeconds, t) });
  const finish = (event: AnimationEvent<HTMLSpanElement>) => {
    const arrived = (event.target as HTMLElement).parentElement?.dataset.week;
    if (event.animationName === RISE_ANIMATION && arrived === String(lastPlayed)) setRising(false);
  };

  return (
    <span
      ref={ref}
      className={cn("vx-play-weeks", className)}
      data-rising={rising ? "true" : undefined}
      role="img"
      // The tooltip adds how to read the chart.
      aria-label={byWeek
        ? t("library:weeks.byWeek", { list: weeks.map(({ seconds }) => formatPlaytime(seconds, t)).join(t("library:weeks.separator")) })
        : summary}
      title={`${summary}\n${t("library:weeks.legend")}`}
      onAnimationEnd={finish}
    >
      {weeks.map(({ week, share }) => (
        <span
          key={week}
          className="vx-play-weeks__week"
          data-week={week}
          data-current={week === PLAY_WEEKS - 1 ? "true" : undefined}
          style={{ "--vx-week": week } as CSSProperties}
        >
          {share > 0 ? (
            <span className="vx-play-weeks__fill" style={{ "--vx-week-share": `${share}%` } as CSSProperties} />
          ) : null}
        </span>
      ))}
    </span>
  );
}
