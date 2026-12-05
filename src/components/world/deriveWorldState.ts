// SPDX-License-Identifier: GPL-3.0-only
import type { Progress, RunningGame } from "../../lib/launcher";
import type { WorldStatus } from "./types";

export interface WorldStateInput {
  preparing: boolean;
  progress: Progress | null;
  running: readonly RunningGame[];
  gamePid?: number;
}

function fraction(completed: number, total: number): number | null {
  if (!Number.isFinite(completed) || !Number.isFinite(total) || total <= 0) return null;
  return Math.max(0, Math.min(1, completed / total));
}

/** Derives current business state; preparation history belongs to the director. */
export function deriveWorldState({ preparing, progress, running, gamePid }: WorldStateInput): WorldStatus & { starting: boolean } {
  if (running.length > 0 || (Number.isFinite(gamePid) && (gamePid ?? 0) > 0)) {
    return { phase: "running", fraction: null, starting: false };
  }
  if (!preparing) return { phase: "idle", fraction: null, starting: false };
  const fractionValue = progress
    ? fraction(progress.bytesCompleted, progress.bytesTotal) ?? fraction(progress.completed, progress.total)
    : null;
  // "Starting" is the same boundary the console uses: the download is complete and the JVM
  // is booting. The world holds its frontier and breathes instead of standing still (C14).
  return {
    phase: "preparing",
    fraction: fractionValue,
    starting: progress?.stage === "complete" || (fractionValue !== null && fractionValue >= 1),
  };
}
