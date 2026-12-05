// SPDX-License-Identifier: GPL-3.0-only
/**
 * Home's character stands on the floating island. The renderer owns the island's
 * world position and projects its top centre back to the viewport; this event
 * carries that point (CSS pixels, viewport coordinates) to the character layer.
 * The point is published, never measured from the character's own feet, so the
 * island cannot chase the character that is following it.
 */
export const WORLD_ISLAND_TOP_EVENT = "vx:island-top";

export interface WorldIslandTopDetail {
  x: number;
  y: number;
}
