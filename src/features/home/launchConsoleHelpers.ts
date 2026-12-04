// SPDX-License-Identifier: GPL-3.0-only
import type { TFunction } from "i18next";
import { formatBytes, formatNumber } from "../../i18n/format";
import { resolveLocale } from "../../i18n";
import type { Progress } from "../../lib/launcher";

export type ConsolePhase = "idle" | "preparing" | "starting" | "running";

export interface ProgressSnapshot {
  percent: number | null;
  knownTotal: boolean;
  useBytes: boolean;
  completed: number;
  total: number;
}

export function readProgressSnapshot(progress: Progress | null): ProgressSnapshot {
  if (!progress) {
    return { percent: null, knownTotal: false, useBytes: false, completed: 0, total: 0 };
  }
  const useBytes = progress.bytesTotal > 0;
  const completed = useBytes ? progress.bytesCompleted : progress.completed;
  const total = useBytes ? progress.bytesTotal : progress.total;
  const knownTotal = total > 0;
  const percent = knownTotal ? Math.max(0, Math.min(1, completed / total)) : null;
  return { percent, knownTotal, useBytes, completed, total };
}

export function deriveConsolePhase({
  preparing,
  running,
  progress,
}: {
  preparing: boolean;
  running: boolean;
  progress: Progress | null;
}): ConsolePhase {
  // A launch that is still preparing owns the console even after the game
  // reports that it started: the launch call has not returned yet, so the
  // preparation (and its 250 ms cancel guard) is still the real action. This
  // also keeps focus on the cancel until the hand-off to running is complete.
  if (preparing) {
    const snapshot = readProgressSnapshot(progress);
    if (progress?.stage === "complete" || (snapshot.percent !== null && snapshot.percent >= 1)) {
      return "starting";
    }
    return "preparing";
  }
  if (running) return "running";
  return "idle";
}

export function formatLaunchStatusMetric(
  progress: Progress | null,
  locale: string,
  t: TFunction,
): string {
  const snapshot = readProgressSnapshot(progress);
  if (snapshot.useBytes) {
    return `${formatBytes(progress!.bytesCompleted, locale)} / ${formatBytes(progress!.bytesTotal, locale)}`;
  }
  if (progress && progress.total > 0) {
    return t("home:files", {
      completed: formatNumber(progress.completed, locale),
      total: formatNumber(progress.total, locale),
    });
  }
  // Nothing measured yet: show no figure rather than "0 files checked".
  if (!progress || progress.completed <= 0) return "";
  return t("home:filesChecked", {
    completed: formatNumber(progress.completed, locale),
  });
}

export function formatElapsed(elapsedMs: number): string {
  const totalSeconds = Math.max(0, Math.floor(elapsedMs / 1000));
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  }
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

export function formatLastPlayed(isoTime: string | undefined, locale: string, nowMs = Date.now()): string {
  if (!isoTime) return "";
  const parsed = Date.parse(isoTime);
  if (Number.isNaN(parsed)) return "";
  const diffSeconds = Math.round((parsed - nowMs) / 1000);
  const resolved = resolveLocale(locale, locale);
  const rtf = new Intl.RelativeTimeFormat(resolved, { numeric: "auto" });
  const abs = Math.abs(diffSeconds);
  if (abs < 60) return rtf.format(diffSeconds, "second");
  const diffMinutes = Math.round(diffSeconds / 60);
  if (Math.abs(diffMinutes) < 60) return rtf.format(diffMinutes, "minute");
  const diffHours = Math.round(diffSeconds / 3600);
  if (Math.abs(diffHours) < 24) return rtf.format(diffHours, "hour");
  const diffDays = Math.round(diffSeconds / 86400);
  return rtf.format(diffDays, "day");
}
