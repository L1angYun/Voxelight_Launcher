// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { PlayerObject } from "skinview3d";
import { CAPE_REST, GAIT, GAIT_TICKS_PER_SECOND, Gait, GaitAnimation, STANDING, stepGait } from "./gait";

const FRAME = 1 / 60;

/** Plays an animation at 60 fps and records the joints the gait writes. */
function play(animation: GaitAnimation, seconds: number, player = new PlayerObject()) {
  const frames: { t: number; leftLeg: number; rightLeg: number; leftArm: number; rightArm: number; cape: number }[] = [];
  for (let frame = 0; frame * FRAME <= seconds; frame += 1) {
    player.resetJoints();
    animation.update(player, FRAME);
    frames.push({
      t: frame * FRAME,
      leftLeg: player.skin.leftLeg.rotation.x,
      rightLeg: player.skin.rightLeg.rotation.x,
      leftArm: player.skin.leftArm.rotation.x,
      rightArm: player.skin.rightArm.rotation.x,
      cape: player.cape.rotation.x,
    });
  }
  return frames;
}

/** Seconds between successive upward zero crossings of the left leg. */
function strideCycle(frames: { t: number; leftLeg: number }[]) {
  const crossings: number[] = [];
  for (let i = 1; i < frames.length; i += 1)
    if (frames[i - 1].leftLeg < 0 && frames[i].leftLeg >= 0) crossings.push(frames[i].t);
  return (crossings.at(-1)! - crossings[0]) / (crossings.length - 1);
}

describe("gait", () => {
  it("follows Minecraft's walk-animation rule tick by tick", () => {
    let previous = STANDING;
    for (let tick = 0; tick < 16; tick += 1) {
      const next = stepGait(previous, GAIT.run.amount);
      // Ground speed keeps .546 of itself (friction .6 x .91) and gains the rest toward the pace.
      expect(next.speed).toBeCloseTo(previous.speed * .546 + GAIT.run.amount * (1 - .546), 12);
      // limbSwingAmount closes .4 of its gap to the speed, and the limb phase advances by it.
      expect(next.amount).toBeCloseTo(previous.amount + (next.speed - previous.amount) * .4, 12);
      expect(next.position - previous.position).toBeCloseTo(next.amount, 12);
      // The cape trails the speed on a soft spring, so it eases into its lift
      // and out of it instead of starting to move at full rate.
      const capeVelocity = previous.capeVelocity + (next.speed - previous.cape) * .09 - previous.capeVelocity * .42;
      expect(next.capeVelocity).toBeCloseTo(capeVelocity, 12);
      expect(next.cape).toBeCloseTo(previous.cape + capeVelocity, 12);
      previous = next;
    }
    expect(previous.amount).toBeCloseTo(GAIT.run.amount, 2);
  });

  it("eases the cape into its lift and out of it, and lets it settle without a bounce", () => {
    const gait = new Gait(GAIT.run);
    const lift = [0, 1, 2, 3].map((tick) => gait.sample(tick).cape);
    // Each tick rises more than the last at first: no instant start.
    expect(lift[2] - lift[1]).toBeGreaterThan(lift[1] - lift[0]);
    expect(lift[3] - lift[2]).toBeGreaterThan(lift[2] - lift[1]);
    gait.retarget(0, 40);
    const fall = [40, 41, 42, 43].map((tick) => gait.sample(tick).cape);
    // Each tick drops more than the last at first: the cape does not start falling at full rate.
    expect(fall[1] - fall[2]).toBeGreaterThan(fall[0] - fall[1]);
    expect(fall[2] - fall[3]).toBeGreaterThan(fall[1] - fall[2]);
    let lowest = Infinity;
    for (let tick = 41; tick < 120; tick += 1) lowest = Math.min(lowest, gait.sample(tick).cape);
    expect(lowest).toBeGreaterThan(-.02);
  });

  it("grows cadence and stride together from standing instead of swinging small at full cadence", () => {
    const gait = new Gait(GAIT.run);
    let last = gait.sample(0);
    expect(last).toMatchObject({ speed: 0, amount: 0, position: 0, cape: 0 });
    for (let tick = 1; tick <= 30; tick += 1) {
      const now = gait.sample(tick);
      // The phase moved by exactly the stride it had: slow while the stride is small.
      expect(now.position - last.position).toBeCloseTo(now.amount, 12);
      expect(now.amount).toBeGreaterThanOrEqual(last.amount);
      last = now;
    }
    // Two ticks in, the stride and the cadence are both still well under half the sprint's.
    expect(gait.sample(2).amount).toBeLessThan(.5 * GAIT.run.amount);
    expect(gait.sample(2).position).toBeLessThan(GAIT.run.amount);
    expect(gait.sample(30).amount).toBeCloseTo(GAIT.run.amount, 3);
  });

  it("interpolates between ticks so no frame steps", () => {
    const gait = new Gait(GAIT.walk);
    for (let tick = 1; tick < 40; tick += 1) {
      const before = gait.sample(tick - 1e-7);
      const after = gait.sample(tick + 1e-7);
      for (const key of ["speed", "amount", "position", "cape", "age"] as const)
        expect(Math.abs(after[key] - before[key])).toBeLessThan(1e-5);
    }
    expect(gait.sample(10.25).age).toBeCloseTo(10.25, 12);
  });

  it("gives the same state for the same time in any sampling order", () => {
    const forward = new Gait(GAIT.walk);
    const samples = [3.5, 9.25, 17.75].map((tick) => forward.sample(tick));
    const backward = new Gait(GAIT.walk);
    backward.sample(30);
    expect([3.5, 9.25, 17.75].map((tick) => backward.sample(tick))).toEqual(samples);
  });

  it("winds down like a player stopping, from the first tick not yet on screen", () => {
    const gait = new Gait(GAIT.run);
    const onScreen = gait.sample(40.5);
    gait.retarget(0, 40.5);
    expect(gait.sample(40.5)).toEqual(onScreen);
    expect(gait.sample(41)).toEqual(new Gait(GAIT.run).sample(41));
    let last = onScreen;
    for (let tick = 40.75; tick <= 70; tick += .25) {
      const now = gait.sample(tick);
      // The legs keep going the way they were going while the stride shrinks.
      expect(now.position).toBeGreaterThanOrEqual(last.position);
      expect(now.amount).toBeLessThanOrEqual(last.amount + 1e-6);
      last = now;
    }
    expect(gait.sample(52).amount).toBeLessThan(.02 * GAIT.run.amount);
    expect(Math.abs(gait.sample(62).cape)).toBeLessThan(.02 * GAIT.run.amount);
  });

  it("hands its state over to a new pace without a jump", () => {
    const walk = new Gait(GAIT.walk);
    const handover = walk.sample(33.3);
    const run = new Gait(GAIT.run, handover, handover.age);
    expect(run.sample(0)).toMatchObject({ ...handover });
    // The new pace takes over gradually: the stride moves by at most a few hundredths a tick.
    expect(run.sample(1).amount - handover.amount).toBeLessThan(.25);
    expect(run.sample(1).amount).toBeGreaterThan(handover.amount);
  });
});

describe("gait pose", () => {
  it("swings Minecraft's limbs with no bounce, lean or twist", () => {
    const player = new PlayerObject();
    const frames = play(new GaitAnimation(new Gait(GAIT.run)), 3, player);
    for (const frame of frames) {
      expect(frame.rightLeg).toBeCloseTo(-frame.leftLeg, 12);
      // Each arm swings against the leg on its own side.
      if (Math.abs(frame.leftLeg) > .3) expect(Math.sign(frame.leftArm)).toBe(-Math.sign(frame.leftLeg));
    }
    expect(player.position.length()).toBe(0);
    expect(player.rotation.x).toBe(0);
    expect(player.rotation.z).toBe(0);
    expect(player.skin.body.rotation.x).toBe(0);
    expect(player.skin.body.rotation.y).toBe(0);
    expect(player.skin.head.rotation.x).toBe(0);
    expect(player.skin.head.rotation.y).toBe(0);
  });

  it("walks calmly and sprints clearly bigger and quicker", () => {
    const walk = play(new GaitAnimation(new Gait(GAIT.walk)), 5).filter((frame) => frame.t > 2);
    const run = play(new GaitAnimation(new Gait(GAIT.run)), 5).filter((frame) => frame.t > 2);
    const reach = (frames: typeof walk) => Math.max(...frames.map((frame) => Math.abs(frame.leftLeg)));
    // The owner's pick: a small, unhurried step (legs about 0.50 rad, a 1.31 s cycle).
    expect(reach(walk)).toBeCloseTo(.5, 1);
    expect(strideCycle(walk)).toBeGreaterThan(1.25);
    expect(strideCycle(walk)).toBeLessThan(1.37);
    expect(reach(run)).toBeGreaterThan(reach(walk) * 1.5);
    expect(strideCycle(run)).toBeLessThan(strideCycle(walk) * .65);
  });

  it("never jumps a joint between frames, from standing to stride and back to standing", () => {
    const gait = new Gait(GAIT.run);
    const animation = new GaitAnimation(gait);
    const player = new PlayerObject();
    const start = play(animation, 1.5, player);
    gait.retarget(0, animation.progress * GAIT_TICKS_PER_SECOND);
    const stop = play(animation, 1.5, player);
    const frames = [...start, ...stop];
    // The steady stride's own fastest frame-to-frame change bounds every frame.
    const steadyStep = Math.max(...start.slice(60).map((frame, i) => Math.abs(frame.leftLeg - start[59 + i].leftLeg)));
    for (let i = 1; i < frames.length; i += 1) {
      for (const key of ["leftLeg", "leftArm", "cape"] as const)
        expect(Math.abs(frames[i][key] - frames[i - 1][key])).toBeLessThanOrEqual(steadyStep * 1.02);
    }
    // The first frames barely move: no pop out of standing.
    expect(Math.abs(start[3].leftLeg)).toBeLessThan(.05);
    expect(Math.abs(stop.at(-1)!.leftLeg)).toBeLessThan(.002);
  });

  it("lifts the cape with speed, sways it twice a stride and lets it settle", () => {
    const at = (spec: typeof GAIT.walk | typeof GAIT.run) => {
      const frames = play(new GaitAnimation(new Gait(spec)), 6).filter((frame) => frame.t > 3);
      const capes = frames.map((frame) => frame.cape);
      let peaks = 0;
      for (let i = 1; i < capes.length - 1; i += 1) if (capes[i] > capes[i - 1] && capes[i] >= capes[i + 1]) peaks += 1;
      const mean = capes.reduce((sum, value) => sum + value, 0) / capes.length;
      return { mean, sway: Math.max(...capes) - Math.min(...capes), peaksPerStride: peaks / ((frames.at(-1)!.t - frames[0].t) / strideCycle(frames)) };
    };
    const walk = at(GAIT.walk);
    const run = at(GAIT.run);
    const degree = Math.PI / 180;
    expect(walk.mean - CAPE_REST).toBeGreaterThan(6 * degree);
    expect(run.mean - walk.mean).toBeGreaterThan(8 * degree);
    expect(walk.sway).toBeGreaterThan(1.5 * degree);
    expect(run.sway).toBeGreaterThan(walk.sway);
    expect(run.sway).toBeLessThan(12 * degree);
    expect(walk.peaksPerStride).toBeCloseTo(2, 0);
    expect(run.peaksPerStride).toBeCloseTo(2, 0);

    const gait = new Gait(GAIT.run);
    const animation = new GaitAnimation(gait);
    const player = new PlayerObject();
    play(animation, 3, player);
    gait.retarget(0, animation.progress * GAIT_TICKS_PER_SECOND);
    const settling = play(animation, 1.5, player);
    expect(Math.abs(settling.at(-1)!.cape - CAPE_REST)).toBeLessThan(.5 * degree);
  });
});
