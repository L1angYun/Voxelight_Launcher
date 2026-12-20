// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import type { InstanceIconFamily } from "../InstanceIconTiles";

export interface TerrainFlip {
  family: InstanceIconFamily;
  direction: -1 | 1;
  elapsedMs: number;
}

const sweepMs = MOTION.duration.ambient * 1000;
const turnMs = MOTION.duration.slow * 1000;
export const TERRAIN_FLIP_MS = sweepMs + turnMs;

/** Submit only rows currently turning. Row zero starts at the leading edge
 * of the chosen direction, with identical timing on both grid sizes. */
export function terrainFlipBand(flip: TerrainFlip, grid: number) {
  const delayMs = sweepMs / (grid - 1);
  const first = Math.max(0, Math.ceil((flip.elapsedMs - turnMs) / delayMs));
  const last = Math.min(grid - 1, Math.floor(flip.elapsedMs / delayMs));
  return {
    count: (last - first + 1) * grid,
    // Row offset, local time at that row, time lag per row, sweep direction.
    uniform: [first, (flip.elapsedMs - first * delayMs) / turnMs, delayMs / turnMs, flip.direction] as const,
  };
}
