// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import type { Progress, RunningGame } from "../../lib/launcher";
import { measureLaunch } from "../../lib/launchProgress";
import { defaults } from "../../lib/launcher";
import { deriveWorldState } from "./deriveWorldState";

const progress = (overrides: Partial<Progress> = {}): Progress => ({
  taskId: "launch-fixture", operation: "launch", stage: "assets", completed: 0, total: 0,
  bytesCompleted: 0, bytesTotal: 0, message: "", versionId: "1.21.1", ...overrides,
});
const derive = (overrides: Partial<Progress> = {}) => deriveWorldState({
  preparing: true, progress: progress(overrides), running: [],
});

describe("world status from launcher state", () => {
  it("uses the same horizon and lattice defaults for new and upgraded installs", () => {
    expect(defaults).toMatchObject({ worldScene: "horizon", worldMaterial: "lattice" });
  });

  it("running wins over preparation without a selected instance", () => {
    const game: RunningGame = { gameId: "fixture-game", pid: 41, versionId: "another-version", instanceId: "another-instance" };
    expect(deriveWorldState({ preparing: true, progress: progress({ completed: 1, total: 2 }), running: [game] }))
      .toEqual({ phase: "running", fraction: null, starting: false });
    expect(deriveWorldState({ preparing: false, progress: null, running: [], gamePid: 7 }))
      .toEqual({ phase: "running", fraction: null, starting: false });
    expect(deriveWorldState({ preparing: true, progress: null, running: [game, { ...game, pid: 42 }] }).phase)
      .toBe("running");
  });

  it("does not prepare from progress without an owned launch", () => {
    expect(deriveWorldState({ preparing: false, progress: progress({ completed: 8, total: 10 }), running: [] }))
      .toEqual({ phase: "idle", fraction: null, starting: false });
  });

  it("prefers byte totals over item totals", () => {
    expect(derive({ bytesCompleted: 25, bytesTotal: 100, completed: 9, total: 10 }))
      .toEqual({ phase: "preparing", fraction: .25, starting: false });
    expect(derive({ bytesCompleted: 0, bytesTotal: 100, completed: 9, total: 10 }).fraction).toBe(.2);
    expect(derive({ completed: 1, total: 4 }).fraction).toBe(.25);
  });

  it("keeps the world preparing until the actual game handoff", () => {
    expect(derive({ completed: 10, total: 10 }).starting).toBe(false);
    expect(derive({ bytesCompleted: 425, bytesTotal: 425, completed: 2, total: 10 }).starting).toBe(false);
    expect(derive({ stage: "complete", completed: 2, total: 10 }).starting).toBe(true);
    expect(derive({ completed: 9, total: 10 }).starting).toBe(false);
    expect(derive({ bytesCompleted: 0, bytesTotal: 100 }).starting).toBe(false);
    expect(deriveWorldState({ preparing: false, progress: progress({ stage: "complete" }), running: [] }).starting).toBe(false);
    expect(deriveWorldState({ preparing: true, progress: null, running: [] }).starting).toBe(false);
  });

  it("uses the file step when batch totals are unknown", () => {
    expect(deriveWorldState({ preparing: true, progress: null, running: [] }))
      .toEqual({ phase: "preparing", fraction: null, starting: false });
    expect(derive().fraction).toBe(.2);
    for (const invalid of [NaN, Infinity, -Infinity, -1, 0]) {
      expect(derive({ bytesTotal: invalid, total: invalid }).fraction).toBe(.2);
    }
  });

  it("keeps Aurora on the offline route through a late file event", () => {
    const java = measureLaunch(progress({ stage: "java-check" }), false);
    expect(java.fraction).toBe(.5);
    const late = progress({ stage: "assets", completed: 1, total: 8 });
    const launch = measureLaunch(late, false, java);
    expect(launch.step).toBe("java");
    expect(deriveWorldState({ preparing: true, progress: { ...late, launch }, running: [] }).fraction).toBe(.5);
    expect(measureLaunch(progress({ stage: "natives" }), false, launch).fraction).toBe(.75);
  });

  it("clamps file progress to its own interval", () => {
    expect(derive({ completed: 5, total: 4 }).fraction).toBe(.4);
    expect(derive({ bytesCompleted: 500, bytesTotal: 100 }).fraction).toBe(.4);
    expect(derive({ bytesCompleted: -5, bytesTotal: 100 }).fraction).toBe(.2);
    expect(derive({ completed: -2, total: 4 }).fraction).toBe(.2);
  });

  it("rejects nonfinite counters and falls back to valid item progress", () => {
    for (const invalid of [NaN, Infinity, -Infinity]) {
      expect(derive({ bytesCompleted: invalid, bytesTotal: 100, completed: 1, total: 4 }).fraction).toBe(.25);
      expect(derive({ completed: invalid, total: 4 }).fraction).toBe(.2);
    }
  });

  it("does not treat invalid process identifiers as a running game", () => {
    for (const gamePid of [0, -1, NaN, Infinity]) {
      expect(deriveWorldState({ preparing: false, progress: null, running: [], gamePid }))
        .toEqual({ phase: "idle", fraction: null, starting: false });
    }
  });

  it("stays pure so a new preparation does not inherit a previous fraction", () => {
    const input = Object.freeze({ preparing: true, progress: Object.freeze(progress({ completed: 8, total: 10 })), running: Object.freeze([]) });
    expect(deriveWorldState(input).fraction).toBe(.36);
    expect(deriveWorldState({ preparing: false, progress: null, running: [] }).phase).toBe("idle");
    expect(derive({ completed: 1, total: 10 }).fraction).toBeCloseTo(.22);
    expect(deriveWorldState(input).fraction).toBe(.36);
  });
});
