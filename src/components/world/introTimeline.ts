// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";

export type IntroStage = "off" | "pending" | "word" | "world" | "character" | "console" | "skip";

function clamp(value: number, min = 0, max = 1): number {
  return Math.min(max, Math.max(min, value));
}

function cubicBezier(p1x: number, p1y: number, p2x: number, p2y: number, x: number): number {
  if (x <= 0) return 0;
  if (x >= 1) return 1;
  const sampleX = (u: number) => 3 * (1 - u) * (1 - u) * u * p1x + 3 * (1 - u) * u * u * p2x + u * u * u;
  const sampleY = (u: number) => 3 * (1 - u) * (1 - u) * u * p1y + 3 * (1 - u) * u * u * p2y + u * u * u;
  let lo = 0;
  let hi = 1;
  let mid = x;
  for (let i = 0; i < 16; i++) {
    mid = (lo + hi) * 0.5;
    const est = sampleX(mid);
    if (Math.abs(est - x) < 1e-6) break;
    if (est < x) lo = mid;
    else hi = mid;
  }
  return sampleY(mid);
}

const easeInOut = (t: number) => cubicBezier(MOTION.easeInOut[0], MOTION.easeInOut[1], MOTION.easeInOut[2], MOTION.easeInOut[3], t);
const smoothstep = (edge0: number, edge1: number, value: number) => {
  const t = clamp((value - edge0) / Math.max(1e-9, edge1 - edge0));
  return t * t * (3 - 2 * t);
};

/** The first fallen dot reaches the ground: the light ring leaves the island here. */
export const INTRO_WAKE_START_MS = MOTION.intro.leaveStartMs + MOTION.intro.leaveDotMs;
/** The camera push ends here, at rest, on the Home framing. */
export const INTRO_CAMERA_END_MS = MOTION.intro.dollyEndMs;
const REPLAY_PULL_MS = 700;

/**
 * The intro's camera offset along the view axis (a fraction of the eye-to-target
 * distance; 0 is the Home framing). It is a pure function of the intro clock:
 * held at `dolly` until the word breaks, then one ease-in-out push to 0. A hold
 * of the clock before the break therefore never stops a moving camera. A replay
 * starts on the settled Home camera, so it first eases out to the same distance.
 */
export function introDollyAt(tMs: number, mode: "cold" | "replay" = "cold"): number {
  const span = Math.max(1, INTRO_CAMERA_END_MS - MOTION.intro.leaveStartMs);
  let amount = MOTION.intro.dolly * (1 - easeInOut(clamp((tMs - MOTION.intro.leaveStartMs) / span)));
  if (mode === "replay") amount *= easeInOut(clamp(tMs / REPLAY_PULL_MS));
  return amount;
}

/**
 * The light ring the landing sends across the terrain, `elapsedMs` after the first
 * landing: its radius as a fraction of the visible ground (out of the island
 * quickly, slowing toward the edge) and its strength (a quick rise, then a fade
 * over the second half).
 */
export function introWakeRing(elapsedMs: number): { radius: number; amp: number } {
  const p = elapsedMs / Math.max(1, MOTION.intro.wakeRingMs);
  if (!(p > 0) || p >= 1) return { radius: 0, amp: 0 };
  const radius = 1 - (1 - p) * (1 - p);
  return { radius, amp: smoothstep(0, .06, p) * (1 - smoothstep(.5, 1, p)) };
}

/**
 * The console reveal (the 300 ms dock rise and the character fade) starts on the
 * first paint after the `console` stage publishes. The launch flag may only turn
 * off once those surfaces are fully opaque, so the stage holds for the reveal
 * span plus three compositor frames at 60 Hz. Until then a fully painted console
 * can be sampled (the Home contrast harness and a real user see the same state).
 */
export const CONSOLE_REVEAL_SETTLE_MS = 48;

export function introStageAt(tMs: number, coldConsolePaintAtMs: number = MOTION.intro.consoleStartMs): Exclude<IntroStage, "pending" | "skip"> {
  if (tMs < MOTION.intro.worldStartMs) return "word";
  if (tMs < MOTION.intro.characterStartMs) return "world";
  if (tMs < MOTION.intro.consoleStartMs) return "character";
  const consoleDurationMs = MOTION.intro.endMs - MOTION.intro.consoleStartMs + CONSOLE_REVEAL_SETTLE_MS;
  if (tMs < Math.min(coldConsolePaintAtMs + consoleDurationMs, MOTION.intro.deadlineMs)) return "console";
  return "off";
}

/**
 * The Home reveal surfaces stay warm for every stage that is still revealing:
 * pending/word/world keep them painted behind the wordmark, and the console,
 * skip and their tails are where the 240-300 ms ramps actually run. The hint
 * may only be released once the intro flag is off, never at an intermediate
 * stage boundary.
 */
export function introKeepsHomeWarm(stage: IntroStage): boolean {
  return stage !== "off";
}
