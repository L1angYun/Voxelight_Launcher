// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { MOTION } from "../../design/motion";
import {
  CONSOLE_REVEAL_SETTLE_MS,
  INTRO_CAMERA_END_MS,
  INTRO_WAKE_START_MS,
  introDollyAt,
  introKeepsHomeWarm,
  introStageAt,
  introWakeRing,
} from "./introTimeline";

describe("introTimeline", () => {
  it("keeps the Home reveal warm through every stage until the intro closes", () => {
    for (const stage of ["pending", "word", "world", "character", "console", "skip"] as const) {
      expect(introKeepsHomeWarm(stage), stage).toBe(true);
    }
    expect(introKeepsHomeWarm("off")).toBe(false);
  });

  it("derives stage boundaries from MOTION.intro", () => {
    expect(introStageAt(0)).toBe("word");
    expect(introStageAt(MOTION.intro.worldStartMs - 1)).toBe("word");
    expect(introStageAt(MOTION.intro.worldStartMs)).toBe("world");
    expect(introStageAt(MOTION.intro.characterStartMs)).toBe("character");
    expect(introStageAt(MOTION.intro.consoleStartMs)).toBe("console");
    // The launch flag stays on until the console's 300 ms rise has painted
    // fully, plus the compositor settle frames.
    expect(introStageAt(MOTION.intro.endMs)).toBe("console");
    expect(introStageAt(MOTION.intro.endMs + CONSOLE_REVEAL_SETTLE_MS)).toBe("off");
  });

  it("gives a late cold console paint its reveal time within the hard intro deadline", () => {
    const { consoleStartMs, endMs, deadlineMs } = MOTION.intro;
    const latePaint = consoleStartMs + 100;
    expect(introStageAt(endMs, latePaint)).toBe("console");
    expect(introStageAt(endMs + 100 + CONSOLE_REVEAL_SETTLE_MS, latePaint)).toBe("off");
    expect(introStageAt(deadlineMs, deadlineMs - 150)).toBe("off");
  });

  it("keeps the beats in order: gather, a held word, the fall, the wake, then character and console", () => {
    const m = MOTION.intro;
    const gatheredAt = m.restMs + m.gatherStaggerMs + m.gatherDotMs;
    // The lit word holds long enough to read before it breaks.
    expect(m.leaveStartMs - gatheredAt).toBeGreaterThanOrEqual(400);
    // The world stage begins as the word breaks; the first landing starts the wake.
    expect(m.worldStartMs).toBe(m.leaveStartMs);
    expect(INTRO_WAKE_START_MS).toBe(m.leaveStartMs + m.leaveDotMs);
    // The character arrives after the rain has started landing, the console after it.
    expect(m.characterStartMs).toBeGreaterThan(INTRO_WAKE_START_MS + 100);
    expect(m.characterStartMs).toBeLessThan(m.consoleStartMs);
    expect(m.consoleStartMs + m.consoleMs).toBeLessThanOrEqual(m.endMs);
    // The camera comes to rest as the console finishes, before the deadline.
    expect(INTRO_CAMERA_END_MS).toBe(m.endMs);
    expect(m.endMs).toBeLessThan(m.deadlineMs);
    expect(m.dormantOpacity).toBeGreaterThan(0);
    expect(m.dormantOpacity).toBeLessThan(.5);
  });

  it("holds the camera still until the word breaks, then pushes in once to the Home framing", () => {
    const m = MOTION.intro;
    for (const t of [0, 300, m.leaveStartMs]) expect(introDollyAt(t)).toBeCloseTo(m.dolly, 9);
    let last = Infinity;
    for (let t = m.leaveStartMs; t <= INTRO_CAMERA_END_MS + 100; t += 10) {
      const amount = introDollyAt(t);
      expect(amount, String(t)).toBeLessThanOrEqual(last + 1e-12);
      expect(amount).toBeGreaterThanOrEqual(0);
      last = amount;
    }
    expect(introDollyAt(INTRO_CAMERA_END_MS)).toBe(0);
    // Eased at both ends: tiny steps at the start and end of the push.
    const step = (t: number) => Math.abs(introDollyAt(t + 16) - introDollyAt(t));
    const mid = (m.leaveStartMs + INTRO_CAMERA_END_MS) / 2;
    expect(step(m.leaveStartMs)).toBeLessThan(step(mid) / 4);
    expect(step(INTRO_CAMERA_END_MS - 16)).toBeLessThan(step(mid) / 4);
  });

  it("starts a replay on the settled Home camera and eases out before the push", () => {
    expect(introDollyAt(0, "replay")).toBe(0);
    let last = 0;
    for (let t = 0; t <= MOTION.intro.leaveStartMs; t += 10) {
      const amount = introDollyAt(t, "replay");
      expect(amount, String(t)).toBeGreaterThanOrEqual(last - 1e-12);
      last = amount;
    }
    expect(introDollyAt(MOTION.intro.leaveStartMs, "replay")).toBeCloseTo(MOTION.intro.dolly, 9);
    expect(introDollyAt(INTRO_CAMERA_END_MS, "replay")).toBe(0);
  });

  it("sends one ring out from the island: growing radius, quick rise, faded out by the end", () => {
    const ms = MOTION.intro.wakeRingMs;
    expect(introWakeRing(0)).toEqual({ radius: 0, amp: 0 });
    expect(introWakeRing(-10)).toEqual({ radius: 0, amp: 0 });
    expect(introWakeRing(ms)).toEqual({ radius: 0, amp: 0 });
    let lastRadius = 0;
    for (let t = 10; t < ms; t += 10) {
      const ring = introWakeRing(t);
      expect(ring.radius, String(t)).toBeGreaterThan(lastRadius);
      expect(ring.radius).toBeLessThanOrEqual(1);
      expect(ring.amp).toBeGreaterThanOrEqual(0);
      expect(ring.amp).toBeLessThanOrEqual(1);
      lastRadius = ring.radius;
    }
    expect(introWakeRing(.1 * ms).amp).toBe(1);
    expect(introWakeRing(.45 * ms).amp).toBe(1);
    expect(introWakeRing(.98 * ms).amp).toBeLessThan(.01);
    // The ring leaves the island fast and slows toward the edge.
    expect(introWakeRing(.25 * ms).radius).toBeGreaterThan(.4);
  });
});
