// SPDX-License-Identifier: GPL-3.0-only
import type { EffectsLevel } from "../../lib/launcher";

export interface Tier {
  kind: "animated" | "static" | "css";
  particleSide: 256 | 160 | 0;
  grid: 160 | 110;
  /**
   * Animated Full may render up to DPR 2 when the canvas area fits
   * MAX_SURFACE_PIXELS; the renderer lowers the effective scale on larger
   * surfaces. Static and CSS tiers stay at DPR 1.
   */
  dprCap: 2 | 1.5 | 1;
  forceSolid: boolean;
}
export function selectTier(cap: { webgl2: boolean; floatTargets: boolean; effects: EffectsLevel; reducedMotion: boolean; highContrast: boolean }): Tier {
  if (!cap.webgl2 || cap.effects === "lite") return { kind: "css", particleSide: 0, grid: 110, dprCap: 1, forceSolid: true };
  if (cap.reducedMotion || cap.highContrast)
    return { kind: "static", particleSide: 0, grid: 110, dprCap: 1, forceSolid: true };
  return { kind: "animated", particleSide: cap.floatTargets ? 256 : 0, grid: 160, dprCap: 2, forceSolid: !cap.floatTargets };
}
export function nextTier(tier: Tier): Tier | null {
  if (tier.kind !== "animated") return null;
  if (tier.dprCap > 1.5) return { ...tier, dprCap: 1.5 };
  if (tier.dprCap > 1) return { ...tier, dprCap: 1 };
  if (tier.grid > 110) return { ...tier, grid: 110, particleSide: tier.particleSide ? 160 : 0 };
  return null;
}

/** Workload cost and wall-clock sampling window are deliberately separate. */
export function createFrameBudget(budgetMs: number | (() => number), windowMs = 2000, requiredWindows = 1) {
  let elapsed = 0, cost = 0, count = 0, consecutiveOverruns = 0;
  return {
    sample(costMs: number, elapsedMs = costMs): "hold" | "downgrade" {
      if (!Number.isFinite(costMs) || costMs < 0 || !Number.isFinite(elapsedMs) || elapsedMs <= 0) return "hold";
      elapsed += elapsedMs; cost += costMs; count++;
      if (elapsed + 1e-6 < windowMs) return "hold";
      const limit = typeof budgetMs === "function" ? budgetMs() : budgetMs;
      const overrun = Number.isFinite(limit) && limit > 0 && cost / count > limit;
      elapsed = 0; cost = 0; count = 0;
      consecutiveOverruns = overrun ? consecutiveOverruns + 1 : 0;
      if (consecutiveOverruns < requiredWindows) return "hold";
      consecutiveOverruns = 0;
      return "downgrade";
    },
  };
}
