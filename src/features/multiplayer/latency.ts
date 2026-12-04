// SPDX-License-Identifier: GPL-3.0-only

/** The per-row latency state on the saved-server rail. */
export type LatencyBand = "good" | "slow" | "offline" | "unknown";

/**
 * Maps a server query onto its rail marker. An unchecked server is unknown, an
 * unreachable one is offline, and only a latency above 150 ms counts as slow;
 * an online server whose ping reported no time is still good.
 */
export function classifyLatency(online?: boolean, latencyMs?: number): LatencyBand {
  if (online === undefined) return "unknown";
  if (!online) return "offline";
  if (latencyMs !== undefined && latencyMs > 150) return "slow";
  return "good";
}
