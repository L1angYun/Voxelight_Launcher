// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { MOTION } from "../../design/motion";
import { gateOpensInMs, LaunchStage, STAGE_FLOATS, stageInstances, type LaunchCue, type LaunchMoment } from "./launchStage";

const cue = (moment: LaunchMoment, delayMs = 0): LaunchCue => ({ moment, cell: 40, delayMs });
function run(stage: LaunchStage, at: LaunchCue | null, ms: number) {
  for (let left = ms; left > 1e-6; left -= 10) stage.step(at, Math.min(10, left) / 1000, true);
}
const { travelMs, closeMs, litMs, releaseMs, fallMs, fireMs, douseMs, sparkMs, hurry } = MOTION.stage;

describe("launch stage", () => {
  it("waits for the light, then lights the gate only once the arch is closed", () => {
    const stage = new LaunchStage();
    run(stage, cue("gate", 600), 590);
    expect(stage.gateVisible).toBe(false);
    run(stage, cue("gate", 600), 20 + travelMs + closeMs);
    expect(stage.gateVisible).toBe(true);
    expect(stage.gateLight).toBeLessThan(.1);
    run(stage, cue("gate", 600), litMs - closeMs);
    expect(stage.gateLight).toBeCloseTo(1);
    run(stage, cue("gate", 600), 20_000);
    expect(stage.gateLight).toBeCloseTo(1);
  });

  it("finishes the arch before a quick handoff opens it, and opens it once", () => {
    const stage = new LaunchStage();
    run(stage, cue("handoff"), 100);
    expect(stage.release).toBe(-1);
    run(stage, cue("handoff"), (travelMs + litMs) / MOTION.stage.hurry);
    expect(stage.release).toBeGreaterThanOrEqual(0);
    run(stage, cue("handoff"), releaseMs + 50);
    expect(stage.active).toBe(false);
    run(stage, cue("handoff"), 2000);
    expect(stage.active).toBe(false);
    run(stage, cue("gate"), 400);
    expect(stage.gateVisible).toBe(true);
  });

  it("drops a cancelled gate from where it is", () => {
    const stage = new LaunchStage();
    run(stage, cue("gate"), 700);
    const built = stage.build;
    run(stage, cue("cancel"), 100);
    expect(stage.build - built).toBeLessThan(.02);
    expect(stage.fall).toBeGreaterThan(0);
    run(stage, null, fallMs);
    expect(stage.active).toBe(false);
  });

  it("burns one campfire per return and puts it out early when it is dismissed", () => {
    const stage = new LaunchStage();
    run(stage, cue("return"), sparkMs);
    expect(stage.fireLight).toBeLessThan(.05);
    run(stage, cue("return"), 1000);
    expect(stage.fireLight).toBeGreaterThan(.7);
    run(stage, cue("return"), fireMs + douseMs);
    expect(stage.active).toBe(false);
    run(stage, cue("return"), 3000);
    expect(stage.active).toBe(false);

    run(stage, null, 10);
    run(stage, cue("return"), 1500);
    run(stage, null, 200);
    expect(stage.fireLight).toBeGreaterThan(0);
    run(stage, null, douseMs);
    expect(stage.active).toBe(false);
  });

  it("catches the blocks when the game takes over just after the launch ended", () => {
    const stage = new LaunchStage();
    run(stage, cue("gate"), 900);
    const built = stage.build;
    run(stage, cue("cancel"), 60);
    let lowest = built;
    for (let step = 0; step < 90 && stage.release < 0; step++) {
      run(stage, cue("handoff"), 16);
      lowest = Math.min(lowest, stage.build);
    }
    expect(stage.release).toBeGreaterThanOrEqual(0);
    expect(lowest).toBeGreaterThanOrEqual(built);
  });

  it("tells the launch sound how long a handoff still needs to finish the arch", () => {
    const stage = new LaunchStage();
    const full = (travelMs + litMs) / hurry;
    stage.reset();
    expect(gateOpensInMs()).toBeCloseTo(full);
    run(stage, { ...cue("gate"), delayMs: 600 }, 16);
    expect(gateOpensInMs()).toBeGreaterThan(full + 500 / hurry);
    run(stage, { ...cue("gate"), delayMs: 600 }, 600 + travelMs + litMs + 100);
    expect(gateOpensInMs()).toBe(0);
    run(stage, cue("handoff"), releaseMs + 200);
    expect(gateOpensInMs()).toBeCloseTo(full);
  });

  it("is empty at once on a still or paused world", () => {
    const stage = new LaunchStage();
    run(stage, cue("gate"), 900);
    stage.step(cue("gate"), .016, false);
    expect(stage.active).toBe(false);
  });

  it("lands every gate block by the keystone's beat", () => {
    const data = stageInstances();
    expect(data.length % STAGE_FLOATS).toBe(0);
    let blocks = 0;
    for (let index = 0; index < data.length; index += STAGE_FLOATS) {
      if (data[index + 4] !== 0) continue;
      blocks++;
      expect(data[index + 3]).toBeGreaterThanOrEqual(0);
      expect(data[index + 3]).toBeLessThanOrEqual(closeMs / 1000);
    }
    expect(blocks).toBeGreaterThan(200);
  });
});
