// SPDX-License-Identifier: GPL-3.0-only
import type { TFunction } from "i18next";
import { formatBytes, formatNumber } from "../../i18n/format";
import { resolveLocale } from "../../i18n";
import type { Progress } from "../../lib/launcher";
import type { LaunchProgress } from "../../lib/launchProgress";
import { MOTION, type MotionTier } from "../../design/motion";

export type ConsolePhase = "idle" | "preparing" | "starting" | "running";

/**
 * The L-24 capsule edge vocabulary. The CSS side only needs opacity on the
 * surface tints, so the whole edge is described by one timing object: the
 * surface duration follows the world where the world is the event, and the
 * content swap follows it on the same frame clock.
 */
export type LaunchEdgeKind = "launch" | "running" | "stop" | "exit" | "cancel" | "stage";

export interface LaunchEdge {
  kind: LaunchEdgeKind;
  /** Accent/track/running tint cross-fade, in milliseconds. */
  surfaceMs: number;
  surfaceEase: string;
  surfaceDelayMs: number;
  /** Old content leaves over this window. */
  outMs: number;
  /** New content waits this long, then enters. */
  inAtMs: number;
  inMs: number;
  /** The status line stays legible through the same window. */
  statusOutMs: number;
}

const EASE_IN_OUT = "cubic-bezier(0.45, 0, 0.55, 1)";
const EASE_WORLD = "cubic-bezier(0.22, 1, 0.36, 1)";
const EASE_OUT = "cubic-bezier(0.23, 1, 0.32, 1)";

function edge(kind: LaunchEdgeKind, values: Omit<LaunchEdge, "kind" | "surfaceEase"> & { surfaceEase?: string }): LaunchEdge {
  return { kind, ...values, surfaceEase: values.surfaceEase ?? EASE_IN_OUT };
}

/**
 * Resolve one phase edge. `stopRequested` only selects the 80 ms lead the world
 * takes after a self-exit; Stop starts with the thaw.
 */
export function resolveLaunchEdge(
  previous: ConsolePhase,
  next: ConsolePhase,
  tier: MotionTier,
  stopRequested = false,
): LaunchEdge | null {
  if (previous === next) return null;
  const fade = tier === "fade";
  const none = tier === "none";
  if (none) return edge("stage", { surfaceMs: 0, surfaceEase: EASE_OUT, surfaceDelayMs: 0, outMs: 0, inAtMs: 0, inMs: 0, statusOutMs: 0 });
  if (fade) return edge("stage", { surfaceMs: 240, surfaceEase: EASE_OUT, surfaceDelayMs: 0, outMs: 80, inAtMs: 80, inMs: 140, statusOutMs: 80 });

  const preparing = (phase: ConsolePhase) => phase === "preparing" || phase === "starting";
  if (preparing(previous) && preparing(next)) {
    return edge("stage", { surfaceMs: 0, surfaceDelayMs: 0, outMs: 120, inAtMs: 80, inMs: 200, statusOutMs: 120 });
  }
  if (previous === "idle" && preparing(next)) {
    return edge("launch", { surfaceMs: 360, surfaceDelayMs: 0, outMs: 120, inAtMs: 120, inMs: 200, statusOutMs: 120 });
  }
  if (previous === "preparing" && next === "running") {
    return edge("running", {
      surfaceMs: MOTION.world.settleMs, surfaceEase: EASE_WORLD, surfaceDelayMs: 0,
      outMs: 120, inAtMs: 160, inMs: 240, statusOutMs: 120,
    });
  }
  if (previous === "starting" && next === "running") {
    return edge("running", {
      surfaceMs: MOTION.world.settleMs, surfaceEase: EASE_WORLD, surfaceDelayMs: 0,
      outMs: 120, inAtMs: 160, inMs: 240, statusOutMs: 120,
    });
  }
  if (previous === "running" && next === "idle") {
    return edge(stopRequested ? "stop" : "exit", {
      surfaceMs: 560, surfaceDelayMs: stopRequested ? 0 : 80,
      outMs: 120, inAtMs: 240, inMs: 240, statusOutMs: 160,
    });
  }
  if (preparing(previous) && next === "idle") {
    // The thaw from this phase is max(300, 1000 x front / frontMax), clamped
    // to 300..480 ms; 420 is its fixture-independent middle.
    return edge("cancel", { surfaceMs: 420, surfaceDelayMs: 0, outMs: 120, inAtMs: 200, inMs: 240, statusOutMs: 160 });
  }
  if (previous === "running" && preparing(next)) {
    return edge("running", {
      surfaceMs: MOTION.world.settleMs, surfaceEase: EASE_WORLD, surfaceDelayMs: 0,
      outMs: 120, inAtMs: 160, inMs: 240, statusOutMs: 120,
    });
  }
  return edge("stage", { surfaceMs: 360, surfaceDelayMs: 0, outMs: 120, inAtMs: 120, inMs: 200, statusOutMs: 120 });
}

/** Inline transition for the tint layers; `none` when no edge is in flight. */
export function tintTransition(edge: LaunchEdge | null): string {
  if (!edge || edge.surfaceMs <= 0) return "none";
  return `opacity ${edge.surfaceMs}ms ${edge.surfaceEase} ${edge.surfaceDelayMs}ms`;
}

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

export interface StagePresentation {
  phase: ConsolePhase;
  stageKey: string;
  progress: Progress | null;
}

/** The identity of a stage: its phase and, while preparing, its progress stage. */
export function stageKeyFor(phase: ConsolePhase, progress: Progress | null): string {
  if (phase !== "preparing") return phase;
  const stage = progress?.stage ?? "queued";
  // The download task registry calls this stage `java-runtime`; Home labels it `java`.
  return stage === "java-runtime" ? "java" : stage;
}

/** A finished stage's own final snapshot: every known count and byte total complete. */
export function finalizeProgress(progress: Progress): Progress {
  if (!readProgressSnapshot(progress).knownTotal) return progress;
  return {
    ...progress,
    completed: progress.total,
    bytesCompleted: progress.bytesTotal,
  };
}

/** Only a confirmed handoff can finish the whole launch. File, Java and
 * sign-in events can each have their own totals, or no total at all. */
export function shouldHoldFinishedStage(
  previous: StagePresentation,
  next: StagePresentation,
): boolean {
  if (previous.phase !== "preparing" || !previous.progress) return false;
  if (!readProgressSnapshot(previous.progress).knownTotal) return false;
  return next.phase === "running" || (next.phase === "starting" && next.progress?.taskId === previous.progress.taskId);
}

/** How long the finished 100% stage stays before the next label enters. */
export function stageFinishHoldMs(tier: MotionTier): number {
  if (tier === "none") return 0;
  // The fill glides to 100% over --duration-slow; the hold adds one exit beat.
  if (tier === "fade") return MOTION.duration.slow * 1000;
  return (MOTION.duration.slow + MOTION.duration.exit) * 1000;
}

export function deriveConsolePhase({
  preparing,
  running,
  progress,
}: {
  preparing: boolean;
  running: boolean;
  progress: LaunchProgress | null;
}): ConsolePhase {
  // A launch that is still preparing owns the console even after the game
  // reports that it started: the launch call has not returned yet, so the
  // preparation (and its 250 ms cancel guard) is still the real action. This
  // also keeps focus on the cancel until the hand-off to running is complete.
  if (preparing) {
    return progress?.launch?.step === "starting" || progress?.stage === "complete" || progress?.stage === "starting"
      ? "starting" : "preparing";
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
