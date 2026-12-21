// SPDX-License-Identifier: GPL-3.0-only
import { measureLaunch, type LaunchProgress } from "../../lib/launchProgress";
import type { RunningGame } from "../../lib/launcher";
import type { WorldStatus } from "./types";

export interface WorldStateInput {
  preparing: boolean;
  progress: LaunchProgress | null;
  running: readonly RunningGame[];
  gamePid?: number;
}

/** Derives current business state; preparation history belongs to the director. */
export function deriveWorldState({ preparing, progress, running, gamePid }: WorldStateInput): WorldStatus & { starting: boolean } {
  if (running.length > 0 || (Number.isFinite(gamePid) && (gamePid ?? 0) > 0)) {
    return { phase: "running", fraction: null, starting: false };
  }
  if (!preparing) return { phase: "idle", fraction: null, starting: false };
  const reading = progress && (progress.launch ?? measureLaunch(progress, true));
  return {
    phase: "preparing",
    fraction: reading?.fraction ?? null,
    starting: reading?.step === "starting",
  };
}
