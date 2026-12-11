import { describe, expect, it } from "vitest";
import { SPIN, spinAtRest, stepSpinReturn, wrapAngle } from "./spin";

function settle(offset: number, velocity: number, frameMs: number) {
  const path = [offset];
  let state = { offset, velocity };
  for (let elapsed = 0; elapsed < 3000 && !spinAtRest(state.offset, state.velocity); elapsed += frameMs) {
    state = stepSpinReturn(state.offset, state.velocity, frameMs / 1000);
    path.push(state.offset);
  }
  return { path, state };
}

describe("character spin return", () => {
  it("wraps any turn to the nearest equivalent angle", () => {
    expect(wrapAngle(0)).toBe(0);
    expect(wrapAngle(Math.PI * 2 + .3)).toBeCloseTo(.3, 9);
    expect(wrapAngle(Math.PI * 1.75)).toBeCloseTo(-Math.PI * .25, 9);
    expect(wrapAngle(-Math.PI * 1.5)).toBeCloseTo(Math.PI * .5, 9);
  });

  it("eases from a half turn back to rest without a step or an overshoot", () => {
    const { path, state } = settle(Math.PI, 0, 1000 / 60);
    expect(spinAtRest(state.offset, state.velocity)).toBe(true);
    // Visually home inside 0.8 s, fully at rest well before 2 s.
    expect(Math.abs(path[Math.round(.8 * 60)])).toBeLessThan(.03);
    expect(path.length).toBeLessThan(2 * 60);
    for (let i = 1; i < path.length; i++) {
      expect(path[i]).toBeLessThanOrEqual(path[i - 1]);
      expect(path[i]).toBeGreaterThanOrEqual(0);
      // No frame moves faster than the spring's peak speed, rate * offset / e
      // (about 7 degrees per frame at 60 fps for a half turn): no hard cut.
      expect(path[i - 1] - path[i]).toBeLessThan(SPIN.returnRate * Math.PI / Math.E / 60 + .001);
    }
  });

  it("carries a fling past rest once and comes back, continuously", () => {
    const { path } = settle(.2, SPIN.maxVelocity, 1000 / 60);
    const peak = Math.max(...path);
    expect(peak).toBeGreaterThan(.2);
    expect(peak).toBeLessThan(.2 + SPIN.maxVelocity / SPIN.returnRate);
    for (let i = 1; i < path.length; i++) expect(Math.abs(path[i] - path[i - 1])).toBeLessThan(.2);
  });

  it("lands on the same path whatever the frame rate", () => {
    const fast = settle(1.2, -2, 1000 / 120);
    const slow = settle(1.2, -2, 1000 / 30);
    const at = (run: ReturnType<typeof settle>, ms: number, frameMs: number) => run.path[Math.round(ms / frameMs)] ?? 0;
    for (const ms of [100, 300, 600]) expect(at(fast, ms, 1000 / 120)).toBeCloseTo(at(slow, ms, 1000 / 30), 5);
    // A long stall is still one smooth step, never a jump past rest.
    const stalled = stepSpinReturn(1, 0, .5);
    expect(stalled.offset).toBeGreaterThan(0);
    expect(stalled.offset).toBeLessThan(1);
  });
});
