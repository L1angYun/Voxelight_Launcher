// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { MOTION } from "../../design/motion";
import { TERRAIN_FLIP_MS } from "./terrainFlip";
import { makeCamera, projectPoint } from "./camera";
import {
  compressedIntroTime,
  createWorldDirector,
  FRONT_MAX,
  INTRO_FINISH_MS,
  WORLD_STATION_PARAMS,
  type WorldInputs,
} from "./worldDirector";

const initial: WorldInputs = { phase: "idle", fraction: null, page: "home", scene: "horizon", material: "lattice" };

function timeline(inputs: WorldInputs = initial) {
  const director = createWorldDirector(inputs);
  let now = 0;
  let frame = director.step(0, now);
  return {
    director,
    get frame() { return frame; },
    get now() { return now; },
    advance(seconds: number, fps = 60) {
      let remaining = seconds;
      while (remaining > 1e-9) {
        const dt = Math.min(1 / fps, remaining);
        now += dt * 1000;
        frame = director.step(dt, now);
        remaining -= dt;
      }
      return frame;
    },
    wake(dt: number, elapsedMs: number) {
      now += elapsedMs;
      frame = director.step(dt, now);
      return frame;
    },
  };
}

describe("crystal world director", () => {
  it("interpolates point brightness and size between pages without a page-switch flash", () => {
    const time = timeline();
    expect(time.frame).toMatchObject({ home: 1, pointGain: 1 });
    time.director.setInputs({ ...initial, page: "content" });
    expect(time.director.step(0, time.now)).toMatchObject({ page: "content", home: 1, pointGain: 1 });
    const entering = time.advance(.1);
    expect(entering.home).toBeGreaterThan(0); expect(entering.home).toBeLessThan(1);
    expect(entering.pointGain).toBeGreaterThan(.3); expect(entering.pointGain).toBeLessThan(1);
    time.director.setInputs(initial);
    const reversing = time.director.step(0, time.now);
    expect(reversing.home).toBe(entering.home); expect(reversing.pointGain).toBe(entering.pointGain);
    const returning = time.advance(.1);
    expect(returning.home).toBeGreaterThan(entering.home);
    expect(returning.pointGain).toBeGreaterThan(entering.pointGain);
    expect(time.director.snap()).toMatchObject({ home: 1, pointGain: 1 });
    time.director.setInputs({ ...initial, page: "content" });
    expect(time.director.snap()).toMatchObject({ home: 0, pointGain: .3 });
  });
  it("keeps page point attenuation consistent per visual time at 60 Hz and 5 Hz", () => {
    const fast = timeline(), slow = timeline();
    fast.director.setInputs({ ...initial, page: "content" });
    slow.director.setInputs({ ...initial, page: "content" });
    const at60 = fast.advance(3, 60);
    // The visual clock accumulates at most 1/30 s per frame, so 5 Hz needs 18 s of wall
    // time to cover the same 3 s of visual settling.
    const at5 = slow.advance(18, 5);
    expect(at60.home).toBeLessThan(.001); expect(at60.pointGain).toBeCloseTo(.3, 2);
    expect(at5.home).toBeCloseTo(at60.home, 6);
    expect(at5.pointGain).toBeCloseTo(at60.pointGain, 6);
    expect(createWorldDirector({ ...initial, page: "content" }).step(0, 0)).toMatchObject({ home: 0, pointGain: .3 });
  });
  it("converges material and exposure per visual time while capping simulation at 5 Hz", () => {
    const fast = timeline(); const slow = timeline();
    const content: WorldInputs = { ...initial, material: "solid", page: "content" };
    fast.director.setInputs(content); slow.director.setInputs(content);
    const at60 = fast.advance(3, 60);
    const early5 = slow.advance(3, 5);
    // Simulation keeps its 50 ms cap, while the visual clock is frame-rate independent.
    expect(early5.simTime).toBeCloseTo(.75, 6);
    expect(early5.lat).toBeGreaterThan(at60.lat);
    slow.advance(15, 5);
    expect(slow.frame.lat).toBeLessThan(.01);
    expect(slow.frame.lat).toBeCloseTo(at60.lat, 6);
    expect(slow.frame.exposure).toBeCloseTo(at60.exposure, 6);
    expect(slow.frame.paperInk).toBeCloseTo(at60.paperInk, 6);
    expect(at60.simTime).toBeCloseTo(3, 6);
  });
  it("grows the preparation frontier from zero to the home island over the 420 ms envelope", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: 0 });
    // The commit itself plants nothing: no crystallised disk and no terrain lift.
    const first = time.director.step(0, time.now);
    expect(first).toMatchObject({ front: 0, cry: 0, ring: 0 });
    let previous = first.front;
    for (let index = 0; index < 24; index++) {
      const frame = time.advance(1 / 60);
      expect(frame.front).toBeGreaterThanOrEqual(previous);
      expect(frame.cry).toBeGreaterThanOrEqual(frame.front);
      previous = frame.front;
    }
    // frontGrowMs starts on the first step, so 420 ms of frames land on FRONT_START.
    expect(time.advance(.42 - 24 / 60).front).toBeCloseTo(30, 0);
    expect(time.advance(1).front).toBe(30);
  });

  it("keeps the immediate island frontier for an initial preparing static frame", () => {
    const time = timeline({ ...initial, phase: "preparing", fraction: null });
    expect(time.director.snap()).toMatchObject({ front: 30, cry: 30, ring: 30, ringAmp: 1, charge: 1 });
    expect(time.director.snap()).toMatchObject({ front: 30, cry: 30 });
  });

  it("dissolves the home island on content pages and lowers paper ink", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, page: "content" });
    const early = time.advance(.1);
    expect(early.island).toBeLessThan(9);
    expect(early.island).toBeGreaterThan(-18);
    expect(time.director.snap()).toMatchObject({ island: -18, paperInk: .12 });
    time.director.setInputs(initial);
    expect(time.director.snap()).toMatchObject({ island: 9, paperInk: 1 });
  });

  it("flashes only on a successful home preparation, attacks over 90 ms and retires by 1400 ms", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .8 });
    time.advance(1);
    time.director.setInputs({ ...initial, phase: "running" });
    // Deferred to the first step after the commit, and it starts from zero, not 92% strength.
    expect(time.director.step(0, time.now).flash).toBe(0);
    let peak = 0;
    for (let index = 0; index < 10; index++) peak = Math.max(peak, time.advance(1 / 60).flash);
    expect(peak).toBeGreaterThan(1.05);
    const decayed = time.advance(.45).flash;
    expect(decayed).toBeGreaterThan(.3);
    expect(decayed).toBeLessThan(.5);
    expect(time.advance(.7).flash).toBeGreaterThan(0);
    expect(time.advance(.2).flash).toBe(0);
  });

  it("seeds the running flash and fill on the first permitted step, not across a paused gap", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .2 });
    const from = time.advance(1).front;
    time.director.setInputs({ ...initial, phase: "running" });
    // A phase change made while the world is paused keeps its clock; the first step after
    // the commit owns t0 and the fill starts from the frozen frontier.
    const frozen = time.wake(0, 5000);
    expect(frozen.flash).toBe(0);
    expect(frozen.front).toBeCloseTo(from, 6);
    expect(frozen.timeScale).toBe(1);
    const attack = time.advance(.1);
    expect(attack.flash).toBeGreaterThan(0);
    expect(attack.front).toBeGreaterThan(from);
    expect(attack.timeScale).toBeLessThan(1);
  });

  it("never flashes initial running, direct idle-to-running, content launches or static policy", () => {
    expect(timeline({ ...initial, phase: "running" }).frame.flash).toBe(0);
    const idle = timeline(); idle.director.setInputs({ ...initial, phase: "running" });
    expect(idle.advance(.1).flash).toBe(0);
    const content = timeline({ ...initial, page: "content", phase: "preparing" });
    content.director.setInputs({ ...initial, page: "content", phase: "running" });
    expect(content.advance(.1).flash).toBe(0);
    const reduced = timeline({ ...initial, phase: "preparing" });
    reduced.director.setInputs({ ...initial, phase: "running" });
    expect(reduced.director.snap().flash).toBe(0);
    expect(reduced.advance(.1).flash).toBe(0);
  });
  it("starts the camera at zero speed and approaches with the 36/12 critical spring", () => {
    const time = timeline();
    const start = time.frame.eye[1];
    time.director.setInputs({ ...initial, page: "content" });
    const target = time.director.snap().eye[1];
    time.director.setInputs(initial); time.director.snap();
    time.director.setInputs({ ...initial, page: "content" });
    const first = time.advance(.001).eye[1];
    expect(Math.abs((first - start) / (target - start))).toBeLessThan(.0001);
    const halfway = time.advance(.499).eye[1];
    expect((halfway - start) / (target - start)).toBeGreaterThan(.8);
    expect((halfway - start) / (target - start)).toBeLessThan(.85);
    expect((time.advance(.5).eye[1] - start) / (target - start)).toBeGreaterThan(.97);
  });
  it("freezes the visual clock instead of fast-forwarding a thaw through a pause", () => {
    const time = timeline({ ...initial, phase: "preparing", fraction: 1 }); time.advance(3);
    time.director.setInputs(initial);
    const before = time.director.step(0, time.now);
    const frozen = time.wake(.05, 1100);
    // A 1.1 s gap advances at most one visual step; the thaw does not complete in one frame.
    expect(frozen.thaw - before.thaw).toBeLessThan(2);
    expect(frozen.cry).toBe(before.cry);
    expect(frozen.simTime - before.simTime).toBeLessThanOrEqual(.050001);
    const resumed = time.advance(.05);
    expect(resumed.thaw).toBeGreaterThan(before.thaw);
    expect(resumed.cry).toBeGreaterThan(0);
  });
  it("tracks preparation progress on the visual clock even when GPU frames arrive slowly", () => {
    const time = timeline(); time.director.setInputs({ ...initial, phase: "preparing", fraction: .37 });
    time.director.step(0, time.now);
    for (let index = 0; index < 12; index++) time.wake(.05, 250);
    // 12 capped visual steps (0.4 s): the frontier is inside the 420 ms envelope, not at its target.
    expect(time.frame.front).toBeGreaterThan(0);
    expect(time.frame.front).toBeLessThan(79.95);
    expect(time.frame.simTime).toBeCloseTo(.6, 5);
    // Once the visual clock has run long enough the frontier reaches the progress target.
    for (let index = 0; index < 80; index++) time.wake(.05, 250);
    expect(time.frame.front).toBeCloseTo(79.95, 0);
  });
  it("renders the selected scene and material correctly before the first animated frame", () => {
    expect(timeline().frame).toMatchObject({ eye: [-6, 14, 37], at: [2, 13, -40], fov: 36, profile: 0, mask: 0, lat: 1, island: 9, fogD: 150, bloom: .8, horizon: -1, exposure: 1 });
    expect(timeline({ ...initial, scene: "massif", material: "solid" }).frame)
      .toMatchObject({ eye: [-22, 33, 62], at: [-3, 8, -12], fov: 34, profile: 1, mask: 1, lat: 0, island: 0, fogD: 190, bloom: .7, horizon: -1, exposure: .95 });
    expect(timeline({ ...initial, material: "solid" }).frame).toMatchObject({ bloom: .6, horizon: .6, lat: 0 });
  });

  it("moves the crystal front from real progress without retreat within one preparation", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    const half = time.advance(3).front;
    expect(half).toBeCloseTo(97.5, 0);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .2 });
    const next = time.advance(1);
    expect(next.front).toBeGreaterThanOrEqual(half);
    expect(next.front).toBeCloseTo(97.5, 0);
    expect(next.ring).toBe(next.front);
    expect(next.cry).toBeGreaterThanOrEqual(next.front);
  });

  it("creeps with unknown totals but never invents more than fifteen percent", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: null });
    expect(time.advance(1).front).toBeGreaterThan(0);
    const frame = time.advance(119);
    expect(frame.front).toBeCloseTo(50.25, 0);
    expect(frame.front).toBeLessThanOrEqual(50.25 + 1e-6);
  });

  it("keeps confirmed progress when a later stage has an unknown total", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .8 });
    const known = time.advance(3).front;
    time.director.setInputs({ ...initial, phase: "preparing", fraction: null });
    expect(time.advance(2).front).toBeGreaterThanOrEqual(known);
  });

  it("grows the running front continuously to the visible edge before settling", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .1 });
    const from = time.advance(1).front;
    time.director.setInputs({ ...initial, phase: "running" });
    time.director.step(0, time.now);
    let previous = time.advance(1 / 60);
    expect(previous.front).toBeGreaterThan(from);
    expect(previous.front).toBeLessThan(FRONT_MAX);
    for (let index = 0; index < 120; index++) {
      const frame = time.advance(1 / 60);
      expect(frame.front).toBeGreaterThanOrEqual(previous.front - 1e-9);
      expect(frame.front - previous.front).toBeLessThanOrEqual(1.8 + 1e-6);
      previous = frame;
    }
    const full = time.advance(3);
    expect(full.front).toBe(FRONT_MAX);
    // The ring holds at the phase-edge frontier and fades instead of cutting off.
    expect(full.ring).toBeCloseTo(from, 6);
    expect(full.ringAmp).toBe(0);
  });

  it("retreats via outward thaw after cancel or failure, using proportional duration with a 300 ms minimum", () => {
    for (const prepared of [.8, 1]) {
      const time = timeline();
      time.director.setFrontMax(200);
      time.director.setInputs({ ...initial, phase: "preparing", fraction: prepared });
      time.advance(3);
      time.director.setInputs(initial);
      const first = time.director.step(.016, time.now);
      expect(first.thaw).toBeGreaterThanOrEqual(9);
      const mid = time.advance(.4);
      expect(mid.thaw).toBeGreaterThan(first.thaw);
      // The ring rides the thaw edge and fades with the same eased p.
      expect(mid.ring).toBe(mid.thaw);
      expect(mid.ringAmp).toBeGreaterThan(0);
      expect(mid.ringAmp).toBeLessThan(1);
      const done = time.advance(.7);
      expect(done).toMatchObject({ cry: 0, thaw: 0, front: 0, ring: 0, ringAmp: 0, settled: false });
    }
    // Small radius still respects the 300 ms minimum thaw duration.
    const mini = timeline();
    mini.director.setFrontMax(200);
    mini.director.setInputs({ ...initial, phase: "preparing", fraction: 0 });
    mini.advance(.2);
    mini.director.setInputs(initial);
    expect(mini.advance(.15).thaw).toBeGreaterThan(9);
    expect(mini.advance(.05).cry).toBeGreaterThan(0);
    expect(mini.advance(.15)).toMatchObject({ cry: 0, thaw: 0, front: 0 });
  });

  it("fades a cancelled launch's ring out at the frontier before the thaw edge lights up", () => {
    const time = timeline();
    time.director.setFrontMax(200);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    const grown = time.advance(3);
    expect(grown.ringAmp).toBe(1);
    expect(grown.ring).toBeGreaterThan(60);
    time.director.setInputs(initial);
    const frames = [grown, time.director.step(0, time.now)];
    for (let index = 0; index < 90; index++) frames.push(time.advance(1 / 60));
    // A lit ring may only move as fast as the thaw edge it rides; it never jumps.
    const jumps = frames.flatMap((frame, index) => {
      const before = frames[index - 1];
      if (!before) return [];
      const lit = Math.min(before.ringAmp, frame.ringAmp) > .02 || Math.max(before.ringAmp, frame.ringAmp) > .2;
      return lit && Math.abs(frame.ring - before.ring) > 6
        ? [`${before.ring.toFixed(1)}@${before.ringAmp.toFixed(2)} -> ${frame.ring.toFixed(1)}@${frame.ringAmp.toFixed(2)} at frame ${index}`]
        : [];
    });
    expect(jumps).toEqual([]);
    // The thaw edge still lights up and fades out with the melt.
    expect(Math.max(...frames.slice(20).map((frame) => frame.ringAmp))).toBeGreaterThan(.3);
    expect(time.advance(2)).toMatchObject({ cry: 0, thaw: 0, ring: 0, ringAmp: 0 });
  });

  it("tracks dynamic R_vis via setFrontMax for both preparation progress and running fill", () => {
    const time = timeline();
    time.director.setFrontMax(230);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    expect(time.advance(3).front).toBeCloseTo(130, 0);
    time.director.setInputs({ ...initial, phase: "running" });
    time.director.step(0, time.now);
    const growing = time.advance(.61);
    expect(growing.front).toBeGreaterThan(130);
    expect(growing.front).toBeLessThan(230);
    expect(time.advance(3)).toMatchObject({ front: 230, frontMax: 230 });
  });

  it("keeps the interrupted crystal rather than shrinking it when a new launch begins before retreat finishes", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .8 });
    const prepared = time.advance(3).front;
    time.director.setInputs(initial);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .05 });
    const restart = time.advance(2);
    // No one-frame shrink from the old frontier and no re-crystallised disk at 30.
    expect(restart.front).toBeGreaterThanOrEqual(prepared - 1e-6);
    expect(restart.cry).toBeGreaterThanOrEqual(prepared - 1e-6);
  });

  it("eases timeScale onto the one settle curve instead of flipping on the running edge", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "running" });
    expect(time.director.step(0, time.now).timeScale).toBe(1);
    const early = time.advance(.25);
    expect(early.timeScale).toBeLessThan(1);
    expect(early.timeScale).toBeGreaterThan(.12);
    const landed = time.advance(1);
    expect(landed.timeScale).toBeGreaterThan(.12);
    expect(landed.timeScale).toBeLessThan(.2);
    expect(time.advance(5)).toMatchObject({ timeScale: .12, settled: true });
  });

  it("keeps a running world active at its slow pace and glides back up when the game ends", () => {
    const time = timeline({ ...initial, phase: "running" });
    const running = time.advance(5);
    expect(running).toMatchObject({ settled: true, active: true });
    expect(running.timeScale).toBeCloseTo(.12, 4);
    time.director.setInputs(initial);
    const commit = time.director.step(0, time.now);
    expect(commit.timeScale).toBeCloseTo(.12, 4);
    const rising = time.advance(.25);
    expect(rising.timeScale).toBeGreaterThan(.12);
    expect(rising.timeScale).toBeLessThan(1);
    expect(rising.active).toBe(true);
    const restored = time.advance(5);
    expect(restored.timeScale).toBeCloseTo(1, 3);
    expect(restored.active).toBe(false);
  });

  it("holds the running ring radius while its amplitude decays, then rides and fades the thaw", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .8 });
    const prepared = time.advance(2);
    expect(prepared.ring).toBeCloseTo(prepared.front, 6);
    expect(prepared.ringAmp).toBe(1);
    time.director.setInputs({ ...initial, phase: "running" });
    const edge = time.director.step(0, time.now);
    expect(edge.ring).toBeCloseTo(prepared.front, 6);
    expect(edge.ringAmp).toBe(1);
    const fading = time.advance(.2);
    expect(fading.ringAmp).toBeGreaterThan(0);
    expect(fading.ringAmp).toBeLessThan(1);
    const held = time.advance(.3);
    expect(held.ringAmp).toBe(0);
    expect(held.ring).toBeCloseTo(prepared.front, 6);
    expect(held.front).toBeGreaterThan(prepared.front);
    time.director.setInputs(initial);
    const thawStart = time.director.step(0, time.now);
    // The exit starts from a settled running ring at 0; the thaw edge lights up without a pop.
    expect(thawStart.ringAmp).toBe(0);
    expect(thawStart.ring).toBe(thawStart.thaw);
    const mid = time.advance(.2);
    expect(mid.ring).toBe(mid.thaw);
    expect(mid.ringAmp).toBeLessThan(1);
    expect(mid.ringAmp).toBeGreaterThan(0);
  });

  it("breathes the charge while starting and repeats through a long JVM boot", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: 1, starting: true });
    // Capture the step's own frame: `time.frame` only updates through advance/wake.
    const start = time.director.step(0, time.now);
    expect(start.charge).toBeCloseTo(1, 5);
    let lowest = 1;
    for (let index = 0; index < 40; index++) lowest = Math.min(lowest, time.advance(1 / 60).charge);
    expect(lowest).toBeLessThan(.6);
    const long = time.advance(4);
    expect(long.front).toBeCloseTo(FRONT_MAX, 0);
    expect(long.charge).toBeGreaterThanOrEqual(.55);
    expect(long.charge).toBeLessThanOrEqual(1);
  });

  it("folds the preparation charge into the thaw so cancel leaves no origin band", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .6 });
    time.advance(1);
    expect(time.frame.charge).toBeGreaterThan(.9);
    time.director.setInputs(initial);
    const first = time.director.step(0, time.now);
    expect(first.charge).toBeGreaterThan(.5);
    const mid = time.advance(.15);
    expect(mid.charge).toBeLessThan(first.charge);
    expect(mid.charge).toBeGreaterThan(0);
    const done = time.advance(1);
    expect(done.charge).toBe(0);
    expect(done.ringAmp).toBe(0);
    expect(done.front).toBe(0);
  });

  it("dims and settles a running world and ignores later pointer activity", () => {
    const time = timeline({ ...initial, phase: "running" });
    const frame = time.advance(5);
    expect(frame).toMatchObject({ front: 165, settled: true, active: true });
    // timeScale rides the same exponential settle curve as the other scalars, so it
    // approaches .12 from above and lands inside the settled tolerance instead of snapping.
    expect(frame.timeScale).toBeGreaterThan(.12);
    expect(frame.timeScale).toBeCloseTo(.12, 4);
    expect(frame.exposure).toBeCloseTo(.3, 3);
    expect(frame.bloom).toBeCloseTo(.1, 3);
    expect(frame.runDim).toBeCloseTo(.3, 3);
    time.director.noteInteraction(time.now);
    expect(time.advance(.05)).toMatchObject({ settled: true, active: true });
    time.director.setInputs(initial);
    expect(time.advance(.05).settled).toBe(false);
    expect(time.advance(3).exposure).toBeCloseTo(1, 2);
  });

  it("dims content pages and uses the matching elevated camera", () => {
    const horizon = timeline({ ...initial, page: "content" }).frame;
    expect(horizon).toMatchObject({ eye: [-6, 34, 40], at: [0, 2, -46], exposure: .42, bloom: .4, horizon: -1, runDim: .5, dim: .55 });
    const massif = timeline({ ...initial, scene: "massif", page: "content", material: "solid" }).frame;
    expect(massif).toMatchObject({ eye: [-22, 46, 66], at: [-3, 6, -14], exposure: .42, bloom: .25, runDim: .5, lat: 0 });
  });

  it("frames each reading station without touching Home and keeps the interest right of the rail", () => {
    const home = timeline().frame;
    const homeWithStation = timeline({ ...initial, station: "library" }).frame;
    expect(homeWithStation.eye).toEqual(home.eye);
    expect(homeWithStation.at).toEqual(home.at);
    expect(homeWithStation.fov).toBe(home.fov);

    const content = timeline({ ...initial, page: "content" }).frame;
    const contentCamera = makeCamera(content.eye, content.at, content.fov, 1440 / 930);
    const contentInterest = projectPoint(contentCamera, 1440 / 930, [0, 6, -46])?.[0] ?? 0;
    for (const station of ["library", "discover", "settings"] as const) {
      const frame = timeline({ ...initial, page: "content", station }).frame;
      const params = WORLD_STATION_PARAMS[station];
      expect(frame.eye).toEqual([content.eye[0] + params.eye[0], content.eye[1] + params.eye[1], content.eye[2] + params.eye[2]]);
      expect(frame.at).toEqual([content.at[0] + params.at[0], content.at[1] + params.at[1], content.at[2] + params.at[2]]);
      const camera = makeCamera(frame.eye, frame.at, frame.fov, 1440 / 930);
      const interest = projectPoint(camera, 1440 / 930, [0, 6, -46])?.[0] ?? 0;
      // NDC -0.12 is the rail edge at 1440 (632 of 1440 px); the terrain centre
      // must land to its right.
      expect(interest).toBeGreaterThan(-.12);
      expect(interest).toBeGreaterThan(contentInterest);
    }
    for (const station of ["downloads", "accounts"] as const) {
      const frame = timeline({ ...initial, page: "content", station }).frame;
      expect(frame.eye[1]).toBeLessThan(content.eye[1]);
      expect(Math.abs(frame.eye[1] - frame.at[1])).toBeLessThan(Math.abs(content.eye[1] - content.at[1]));
    }
  });

  it("moves between reading stations on the camera alone: no morph burst and no intro replay", () => {
    const time = timeline({ ...initial, page: "content", station: "library" });
    time.advance(2);
    const beforeCamera = [...time.frame.eye];
    const beforeMorph = { ...time.frame.morph };
    expect(time.director.step(0, time.now).introActive).toBe(false);

    time.director.setInputs({ ...initial, page: "content", station: "downloads" });
    const first = time.director.step(0, time.now);
    // Particle simulation continues on the same field; only the camera target moved.
    expect(first.morph).toEqual(beforeMorph);
    expect(first.morph.transit).toBe(0);
    expect(first.page).toBe("content");
    expect(first.introActive).toBe(false);
    expect(first.eye).toEqual(beforeCamera);
    expect(first.active).toBe(true);

    const near = time.advance(1.25);
    const target = WORLD_STATION_PARAMS.downloads;
    expect(near.eye[0]).toBeCloseTo(-6 + target.eye[0], 0);
    expect(near.eye[1]).toBeCloseTo(34 + target.eye[1], 0);
    expect(near.eye[2]).toBeCloseTo(40 + target.eye[2], 0);
    const settled = time.advance(1.5);
    expect(settled.eye[0]).toBeCloseTo(-6 + target.eye[0], 2);
    expect(settled.eye[1]).toBeCloseTo(34 + target.eye[1], 2);
    expect(settled.eye[2]).toBeCloseTo(40 + target.eye[2], 2);
    expect(settled.active).toBe(false);
  });

  it("interrupts composition changes smoothly and releases the same field for morphing", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, scene: "massif", page: "content" });
    const begin = time.advance(1 / 60);
    expect(begin.eye[0]).toBeLessThan(-6);
    expect(begin.eye[0]).toBeGreaterThan(-22);
    expect(begin.morph).toMatchObject({ start: 0, dur: 1.2, toWord: false, fromWord: false, transit: 26 });
    expect(begin.active).toBe(true);
    // Activity now follows the field's landing, not just the 2 s composition window: at
    // 2.1 s the page's island and exposure are still settling, so the scene stays awake.
    expect(time.advance(2.1).active).toBe(true);
    const landed = time.advance(3);
    expect(landed.active).toBe(false);
    expect(landed.eye[0]).toBeCloseTo(-22, 2);
    time.director.setInputs({ ...initial, material: "solid" });
    expect(time.advance(3).lat).toBeCloseTo(0, 2);
  });

  it("pushes the preparing camera toward its target with a smaller vertical push", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .1 });
    const pushed = time.advance(10);
    expect(pushed.eye[0]).toBeCloseTo(-5.28, 3);
    expect(pushed.eye[1]).toBeCloseTo(13.964, 3);
    expect(pushed.eye[2]).toBeCloseTo(30.07, 3);
  });

  it("keeps a reading page's camera where it is while a launch prepares", () => {
    const reading: WorldInputs = { ...initial, page: "content", station: "library" };
    const time = timeline(reading);
    const before = time.advance(3).eye;
    time.director.setInputs({ ...reading, phase: "preparing", fraction: .1 });
    const preparing = time.advance(3).eye;
    for (let index = 0; index < 3; index++) expect(preparing[index]).toBeCloseTo(before[index], 3);
  });

  it("switches to the high frame cap only during interaction and its one-second tail", () => {
    const time = timeline();
    expect(time.frame.active).toBe(false);
    time.director.noteInteraction(0);
    expect(time.advance(.5).active).toBe(true);
    expect(time.advance(.51).active).toBe(false);
  });

  it("applies the 3% dolly at world start and settles within 1500 ms without changing morph or composition", () => {
    const time = timeline();
    const restEye = [...time.frame.eye];
    const restAt = [...time.frame.at];
    const morphBefore = { ...time.frame.morph };
    time.director.setCameraOffset({ dolly: .03 }, "snap");
    const snapped = time.director.step(0, time.now);
    for (let i = 0; i < 3; i++) {
      expect(snapped.eye[i]).toBeCloseTo(restAt[i] + (restEye[i] - restAt[i]) * 1.03, 5);
    }
    expect(snapped.morph).toEqual(morphBefore);

    time.director.setCameraOffset({ dolly: 0 }, "spring");
    const moving = time.advance(.1);
    expect(moving.active).toBe(true);
    expect(moving.morph).toEqual(morphBefore);
    const settled = time.advance(1.4);
    for (let i = 0; i < 3; i++) {
      expect(settled.eye[i]).toBeCloseTo(restEye[i], 3);
    }
    expect(settled.active).toBe(false);
    expect(settled.morph).toEqual(morphBefore);
  });

  it("ignores camera offsets on snap() for the static tier", () => {
    const time = timeline();
    const restEye = [...time.frame.eye];
    time.director.setCameraOffset({ dolly: .03 }, "snap");
    const snappedStatic = time.director.snap();
    expect(snappedStatic.eye).toEqual(restEye);
    expect(snappedStatic.active).toBe(false);
  });

  it("keeps the wall-clock timeline independent of low-FPS frame caps", () => {
    const time = timeline();
    const beforeSleep = time.director.step(.016, 16).simTime;
    const after = time.director.step(30, 30000);
    expect(after.simTime - beforeSleep).toBeLessThanOrEqual(.05 + 1e-9);
    expect(after.introActive).toBe(false);
  });

  it("keeps the camera and avoids replaying intro or assemble bursts during in-place appearance preview changes", () => {
    const time = timeline();
    const initialEye = [...time.frame.eye];
    const initialAt = [...time.frame.at];
    const initialFov = time.frame.fov;

    // Switching material keeps the camera framing fixed and morphs smoothly without scatter.
    time.director.setInputs({ ...initial, material: "solid" });
    const atSwitch = time.director.step(0, time.now);
    expect(atSwitch.eye).toEqual(initialEye);
    expect(atSwitch.at).toEqual(initialAt);
    expect(atSwitch.fov).toBe(initialFov);
    expect(atSwitch.morph).toMatchObject({ transit: 0, toWord: false, fromWord: false });
    expect(atSwitch.simTime - atSwitch.morph.start).toBeGreaterThanOrEqual(2);
    expect(atSwitch.introActive).toBe(false);

    const midMaterial = time.advance(.25);
    expect(midMaterial.eye).toEqual(initialEye);
    expect(midMaterial.at).toEqual(initialAt);
    expect(midMaterial.lat).toBeGreaterThan(0);
    expect(midMaterial.lat).toBeLessThan(1);

    // Switching back to lattice never restarts the intro by itself and keeps camera continuous.
    time.director.setInputs({ ...initial, material: "lattice" });
    const backToLattice = time.advance(.1);
    expect(backToLattice.introActive).toBe(false);
    expect(backToLattice.morph.transit).toBe(0);
    expect(backToLattice.eye).toEqual(initialEye);

    // Switching scene on the same page keeps the current camera at t=0, ends/prevents intro,
    // and morphs smoothly without the assemble transit burst.
    time.director.setInputs({ ...initial, scene: "massif" });
    const sceneStart = time.director.step(0, time.now);
    expect(sceneStart.eye).toEqual(initialEye);
    expect(sceneStart.at).toEqual(initialAt);
    expect(sceneStart.morph.transit).toBe(0);
    expect(sceneStart.introActive).toBe(false);
    const midScene = time.advance(.2);
    expect(midScene.profile).toBeGreaterThan(0);
    expect(midScene.profile).toBeLessThan(1);
    expect(midScene.eye[0]).toBeLessThan(initialEye[0]);
    expect(midScene.eye[0]).toBeGreaterThan(-22);

    // Reversing mid-transition never flashes or resets to an endpoint.
    time.director.setInputs({ ...initial, scene: "horizon" });
    const reversed = time.director.step(0, time.now);
    expect(reversed.profile).toBeCloseTo(midScene.profile, 6);
    expect(reversed.eye).toEqual(midScene.eye);
    expect(reversed.morph.transit).toBe(0);
  });

  it("starts the intro on Home idle lattice and ends it when the look or page changes", () => {
    const time = timeline();
    time.director.beginIntro();
    expect(time.director.step(0, time.now).intro).toMatchObject({
      active: true, mode: "cold", timeMs: 0, sweep: 0, fall: 0, skip: 0,
    });
    expect(time.advance(.3).introActive).toBe(true);

    time.director.setInputs({ ...initial, scene: "massif" });
    const sceneChanged = time.advance(.016);
    expect(sceneChanged.introActive).toBe(false);
    expect(sceneChanged.morph.transit).toBe(0);

    time.director.setInputs(initial);
    time.director.beginIntro();
    expect(time.advance(.05).introActive).toBe(true);

    time.director.endIntro();
    expect(time.director.step(0, time.now)).toMatchObject({
      introActive: false, intro: { active: false, mode: null, timeMs: 0 },
    });
  });

  it("advances the intro on the capped visual clock, never with a stall", () => {
    const time = timeline();
    time.director.beginIntro();
    const start = time.director.step(0, time.now);
    expect(start.intro.timeMs).toBe(0);

    // A 30 s frame may move the intro by at most one 1/30 s visual step.
    const afterStall = time.wake(30, 30000);
    expect(afterStall.intro.timeMs).toBeLessThanOrEqual(1000 / 30 + 1e-6);
    expect(afterStall.intro.timeMs).toBeGreaterThan(0);

    const gatherEnd = MOTION.intro.restMs + MOTION.intro.gatherStaggerMs + MOTION.intro.gatherDotMs;
    const gathered = time.advance(gatherEnd / 1000 - afterStall.intro.timeMs / 1000);
    expect(gathered.intro.sweep).toBeCloseTo(1, 5);
    const holdStart = gathered.intro.timeMs;
    const beforeFall = time.advance((MOTION.intro.leaveStartMs - gatherEnd) / 1000);
    expect(beforeFall.intro.fall).toBeLessThan(.05);
    expect(beforeFall.intro.timeMs - holdStart).toBeGreaterThanOrEqual(400);
    const landed = time.advance((MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs) / 1000);
    expect(landed.intro.fall).toBeCloseTo(1, 5);
  });

  it("pushes the camera in and sends one glowing ring out from the landing, once per intro", () => {
    const time = timeline();
    time.director.beginIntro();
    expect(time.director.step(0, time.now).introDolly).toBeCloseTo(MOTION.intro.dolly, 9);
    const beforeWake = time.advance((MOTION.intro.leaveStartMs + MOTION.intro.leaveDotMs - 20) / 1000);
    expect(beforeWake.ring).toBe(0);
    expect(beforeWake.ringGlow).toBe(0);
    const rings: number[] = [];
    let glowFrames = 0;
    for (let i = 0; i < 180; i++) {
      const frame = time.advance(1 / 60);
      rings.push(frame.ring);
      if (frame.ringGlow > 0) glowFrames++;
    }
    const lit = rings.map((ring, index) => ({ ring, index })).filter(entry => entry.ring > 0);
    expect(lit.length).toBeGreaterThan(30);
    // One ring: a single unbroken run of frames, growing outward.
    expect(lit[lit.length - 1].index - lit[0].index + 1).toBe(lit.length);
    for (let i = 1; i < lit.length; i++) expect(lit[i].ring).toBeGreaterThan(lit[i - 1].ring);
    expect(Math.max(...rings)).toBeLessThanOrEqual(time.frame.frontMax);
    expect(glowFrames).toBeGreaterThanOrEqual(lit.length);
    expect(time.frame.ring).toBe(0);
    expect(time.frame.ringGlow).toBe(0);
    expect(time.frame.introDolly).toBe(0);
  });

  it("holds the visual clock at the startup gate and releases it without rewinding", () => {
    const time = timeline();
    time.director.beginIntro();
    time.advance(.4);
    const gate = time.frame.intro.timeMs + 40;
    time.director.holdIntroAt(gate);
    const held = time.advance(.2);
    expect(held.intro.timeMs).toBeCloseTo(gate, 5);
    time.director.holdIntroAt(null);
    const released = time.advance(.1);
    expect(released.intro.timeMs).toBeGreaterThan(held.intro.timeMs);
  });

  it("compresses the remaining gather, fall and fade into one monotonic eased finish", () => {
    const fallStart = MOTION.intro.leaveStartMs;
    const landEnd = MOTION.intro.leaveStartMs + MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs;
    const target = landEnd + 400;
    // Wall-clock ms of the finish the fall gets, starting from `from`.
    const fallWallMs = (from: number) => {
      let enter = -1, leave = -1;
      for (let p = 0; p <= 1.0000001; p += .001) {
        const t = compressedIntroTime(from, target, Math.min(1, p));
        if (enter < 0 && t >= fallStart) enter = p;
        if (leave < 0 && t >= landEnd) leave = p;
      }
      return (leave - enter) * INTRO_FINISH_MS;
    };
    for (const from of [300, 700, 1100]) {
      expect(compressedIntroTime(from, target, 0)).toBe(from);
      expect(compressedIntroTime(from, target, 1)).toBe(target);
      let previous = from;
      for (let progress = .05; progress <= 1.0001; progress += .05) {
        const next = compressedIntroTime(from, target, Math.min(1, progress));
        expect(next).toBeGreaterThan(previous);
        previous = next;
      }
      // Even a deadline that lands mid-gather leaves the dots a readable drop.
      expect(fallWallMs(from), String(from)).toBeGreaterThanOrEqual(200);
    }
  });

  it("drives the finish on the wall clock while the visual clock lags", () => {
    const time = timeline();
    time.director.beginIntro();
    time.advance(.7);
    const from = time.frame.intro.timeMs;
    const target = MOTION.intro.leaveStartMs + MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs + 400;
    expect(time.director.beginIntroFinish(time.now, target)).toBe(true);
    expect(time.director.step(0, time.now).intro.timeMs).toBe(from);
    const half = time.advance(INTRO_FINISH_MS / 2000);
    expect(half.intro.timeMs).toBeCloseTo(compressedIntroTime(from, target, .5), 4);
    const done = time.advance(INTRO_FINISH_MS / 2000);
    expect(done.intro.timeMs).toBeCloseTo(target, 4);
    expect(time.director.step(0, time.now).intro.timeMs).toBeCloseTo(target, 4);
  });

  it("fades the intro on skip and keeps its state off after a snap", () => {
    const time = timeline();
    time.director.beginIntro();
    time.advance(.2);
    time.director.skipIntro();
    const early = time.advance(.06);
    expect(early.intro.skip).toBeGreaterThan(.2);
    const faded = time.advance(MOTION.intro.skipMs / 1000);
    expect(faded.intro.skip).toBe(1);
    expect(time.director.snap()).toMatchObject({
      introActive: false, intro: { active: false, mode: null, timeMs: 0, skip: 0 },
    });
  });

  it("never starts the intro on content, solid or scenic surfaces", () => {
    for (const inputs of [
      { ...initial, page: "content" as const },
      { ...initial, material: "solid" as const },
      { ...initial, phase: "preparing" as const, fraction: 0 },
      { ...initial, scenic: true },
    ]) {
      const time = timeline(inputs);
      time.director.beginIntro();
      expect(time.advance(.2).introActive).toBe(false);
    }
  });

  it("caps simulation steps and prevents negative or nonfinite time from poisoning the frame", () => {
    const time = timeline();
    expect(time.wake(30, 30000).simTime).toBeLessThanOrEqual(.05);
    const before = time.frame.simTime;
    expect(time.wake(-1, 1).simTime).toBe(before);
    expect(time.wake(NaN, 1).simTime).toBe(before);
    expect(time.wake(1 / 60, 1).simTime).toBeGreaterThan(before);
  });

  it("keeps camera and settled state intact across dolly offset and replay no-ops", () => {
    const home = timeline({ ...initial, scene: "massif" });
    home.advance(1);
    const settledHome = home.frame;
    const cameraBefore = { eye: [...settledHome.eye], at: [...settledHome.at], fov: settledHome.fov };

    home.director.setCameraOffset({ dolly: .03 }, "snap");
    expect(home.director.step(0, home.now).eye).not.toEqual(cameraBefore.eye);
    home.director.setCameraOffset({ dolly: 0 }, "spring");
    const resettled = home.advance(2);
    for (let i = 0; i < 3; i++) expect(resettled.eye[i]).toBeCloseTo(cameraBefore.eye[i], 3);
    expect(resettled.at).toEqual(cameraBefore.at);
    expect(resettled.fov).toBe(cameraBefore.fov);
    expect(resettled.island).toBeCloseTo(settledHome.island, 4);
    expect(resettled.exposure).toBeCloseTo(settledHome.exposure, 6);
    expect(resettled.bloom).toBeCloseTo(settledHome.bloom, 6);
    expect(resettled.profile).toBeCloseTo(settledHome.profile, 6);
    expect(resettled.lat).toBeCloseTo(settledHome.lat, 6);
  });

  it("orbits smoothly on idle home when scenic mode is active and never orbits during snap or running", () => {
    const time = timeline();
    const base = time.advance(2);
    expect(base.active).toBe(false);

    time.director.setInputs({ ...initial, scenic: true });
    const orbiting = time.advance(2);
    expect(orbiting.active).toBe(true);
    expect(orbiting.eye[0]).not.toBeCloseTo(base.eye[0], 3);

    expect(time.director.snap().eye).toEqual(base.eye);

    time.director.setInputs({ ...initial, phase: "running", scenic: true });
    const running = time.advance(.5);
    expect(running.eye[0]).not.toEqual(orbiting.eye[0]);

    time.director.setInputs({ ...initial, scenic: false });
    const restored = time.advance(3);
    for (let i = 0; i < 3; i++) expect(restored.eye[i]).toBeCloseTo(base.eye[i], 2);
  });

  it.each(["horizon", "massif"] as const)("Aurora flips both materials without moving the %s camera or island", scene => {
    for (const material of ["solid", "lattice"] as const) {
      const time = timeline({ ...initial, scene, material });
      const base = time.frame;
      expect(time.director.triggerInstanceSwitch("fabric", 1)).toBe(true);
      const crest = time.advance(TERRAIN_FLIP_MS / 2000);
      expect(crest).toMatchObject({
        active: true, eye: base.eye, at: base.at, fov: base.fov, island: base.island,
        ring: 0, cry: 0, flash: 0, glyph: { active: false }, terrainFlip: { direction: 1 },
      });
      const landed = time.advance(TERRAIN_FLIP_MS / 2000);
      expect(landed.terrainFlip).toBeNull();
      expect(landed.active).toBe(material === "lattice");
      expect(landed.glyph.phase).toBe(material === "lattice" ? "gather" : "idle");
      expect(time.advance(2.7).active).toBe(false);
    }
  });

  it("Aurora keeps only the latest switch on the capped visual clock, including during a glyph", () => {
    const time = timeline();
    time.director.triggerInstanceSwitch("forge", 1);
    expect(time.wake(1, 5000).terrainFlip?.elapsedMs).toBeCloseTo(1000 / 30);
    time.advance(.3);
    time.director.triggerInstanceSwitch("fabric", -1);
    const reversed = time.advance(TERRAIN_FLIP_MS / 1000 - .01);
    expect(reversed.terrainFlip).toMatchObject({ direction: -1, family: "fabric" });
    expect(reversed.glyph.active).toBe(false);
    expect(time.advance(.01).glyph).toMatchObject({ family: "fabric", phase: "gather", id: 1 });
    time.advance(.5);
    time.director.triggerInstanceSwitch("quilt", 1);
    expect(time.advance(.4).glyph.active).toBe(false);
    expect(time.advance(.4).glyph).toMatchObject({ family: "quilt", phase: "gather", id: 2 });
    expect(time.advance(3).active).toBe(false);
  });

  it("Aurora drops the pending glyph on interruption, snap, replay and world changes", () => {
    for (const change of [
      { phase: "preparing" }, { phase: "running" }, { page: "content" }, { scene: "massif" },
      { material: "solid" }, { scenic: true },
    ] as const) {
      const time = timeline();
      time.director.triggerInstanceSwitch("forge", 1);
      time.advance(.2);
      time.director.setInputs({ ...initial, ...change });
      expect(time.director.step(0, time.now).terrainFlip).toBeNull();
      time.director.setInputs(initial);
      expect(time.advance(1).glyph.active).toBe(false);
    }
    const time = timeline();
    time.director.triggerInstanceSwitch("forge", 1);
    expect(time.director.interruptGlyph()).toBe(true);
    expect(time.advance(1).glyph.active).toBe(false);
    time.director.triggerInstanceSwitch("forge", 1);
    expect(time.director.snap().terrainFlip).toBeNull();
    time.director.triggerInstanceSwitch("forge", 1);
    time.director.replayIntro();
    expect(time.director.triggerInstanceSwitch("fabric", -1)).toBe(false);
    expect(time.advance(1)).toMatchObject({ terrainFlip: null, glyph: { active: false } });
  });

  it("plays the 2.6 s glyph constellation lifecycle without touching introActive, and enforces a 2.5 s cooldown", () => {
    const time = timeline();
    expect(time.frame.glyph.active).toBe(false);
    expect(time.director.triggerGlyph("fabric", time.now)).toBe(true);
    const start = time.director.step(0, time.now);
    expect(start.glyph).toMatchObject({ active: true, phase: "gather", family: "fabric", id: 1 });
    expect(start.active).toBe(true);
    expect(start.introActive).toBe(false);

    // Cooldown rejects rapid retriggers within 2.5 s.
    time.advance(0.5);
    expect(time.director.triggerGlyph("forge", time.now)).toBe(false);

    // At 0.9 s -> hold phase.
    const hold = time.advance(0.5);
    expect(hold.glyph).toMatchObject({ active: true, phase: "hold", pull: 1, glow: 1, drop: 0 });
    expect(hold.introActive).toBe(false);

    // At 1.5 s -> fall phase.
    const fall = time.advance(0.6);
    expect(fall.glyph.active).toBe(true);
    expect(fall.glyph.phase).toBe("fall");

    // At 2.6 s -> idle and settled back to rest.
    const done = time.advance(1.1);
    expect(done.glyph).toMatchObject({ active: false, phase: "idle", family: null });
    expect(done.active).toBe(false);

    // After >= 2.5 s cooldown from initial trigger, a new glyph can trigger.
    expect(time.director.triggerGlyph("neoforge", time.now)).toBe(true);
    expect(time.director.step(0, time.now).glyph).toMatchObject({ active: true, phase: "gather", family: "neoforge", id: 2 });
  });

  it("seeds a glyph requested before the first step from its monotonic timestamp", () => {
    const director = createWorldDirector(initial);
    expect(director.triggerGlyph("fabric", 0)).toBe(true);
    // The visual clock does not exist yet, so the request timestamp seeds the flight: the
    // first step at 400 ms really is 400 ms into the 900 ms gather.
    const frame = director.step(.4, 400);
    expect(frame.glyph).toMatchObject({ active: true, phase: "gather", family: "fabric", id: 1 });
    expect(frame.glyph.pull).toBeGreaterThan(.4);
  });

  it("interrupts an active glyph smoothly on interaction, launch, page change, scene change, or snap", () => {
    const time = timeline();
    expect(time.director.triggerGlyph("forge", time.now)).toBe(true);
    time.advance(0.8);
    expect(time.frame.glyph.glow).toBeGreaterThan(0.8);

    // Explicit interruption smoothly decays over 0.35 s.
    time.director.interruptGlyph();
    const interrupted = time.director.step(0, time.now);
    expect(interrupted.glyph).toMatchObject({ active: true, phase: "interrupt", pull: 0, drop: 1 });
    const midInterrupt = time.advance(0.15);
    expect(midInterrupt.glyph.active).toBe(true);
    expect(midInterrupt.glyph.glow).toBeLessThan(interrupted.glyph.glow);
    const finishedInterrupt = time.advance(0.25);
    expect(finishedInterrupt.glyph).toMatchObject({ active: false, phase: "idle" });

    // Launch start (idle -> preparing) interrupts smoothly; solid and snap clear immediately; ineligible modes ignore trigger.
    time.advance(3);
    expect(time.director.triggerGlyph("quilt", time.now)).toBe(true);
    time.advance(0.9);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: 0 });
    expect(time.director.step(0, time.now).glyph).toMatchObject({ active: true, phase: "interrupt" });
    expect(time.director.snap().glyph.active).toBe(false);
    expect(time.director.triggerGlyph("quilt", time.now + 3000)).toBe(false);

    time.director.setInputs({ ...initial, material: "solid" });
    expect(time.director.triggerGlyph("vanilla", time.now + 6000)).toBe(false);

    time.director.setInputs({ ...initial, page: "content" });
    expect(time.director.triggerGlyph("vanilla", time.now + 9000)).toBe(false);

    time.director.setInputs({ ...initial, scenic: true });
    expect(time.director.triggerGlyph("vanilla", time.now + 12000)).toBe(false);
  });

  it("ramps the preparation ring from its current strength instead of setting it full on commit", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: null });
    const first = time.director.step(0, time.now);
    expect(first.ringAmp).toBe(0);
    const afterFrame = time.advance(1 / 60);
    expect(afterFrame.ringAmp).toBeGreaterThan(0);
    expect(afterFrame.ringAmp).toBeLessThan(.2);
  });

  it("keeps the unknown-total frontier monotonic and hands the ring over to progress without a snap", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: null });
    let previous = time.director.step(0, time.now).front;
    for (let index = 0; index < 120; index++) {
      const frame = time.advance(1 / 60);
      expect(frame.front).toBeGreaterThanOrEqual(previous - 1e-9);
      previous = frame.front;
    }
    expect(previous).toBeGreaterThanOrEqual(MOTION.world.frontStart - .01);
    const beforeProgress = previous;
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .1 });
    const handedOver = time.advance(1 / 60);
    expect(handedOver.front).toBeGreaterThanOrEqual(beforeProgress - 1e-9);
    expect(handedOver.front - beforeProgress).toBeLessThanOrEqual(2.1);
  });

  it("glides every launch scalar through progress jumps, starting and the running edge", () => {
    const time = timeline();
    const steps = (frame: ReturnType<typeof timeline>["frame"]) => ({
      front: frame.front, cry: frame.cry, ringAmp: frame.ringAmp, timeScale: frame.timeScale,
      exposure: frame.exposure, bloom: frame.bloom, runDim: frame.runDim,
    });
    let previous = steps(time.director.step(0, time.now));
    const changes: Array<{ name: string; step: number }> = [];
    const track = (next: ReturnType<typeof timeline>["frame"]) => {
      const current = steps(next);
      for (const key of Object.keys(current) as Array<keyof typeof current>) {
        changes.push({ name: key, step: Math.abs(current[key] - previous[key]) });
      }
      expect(next.front).toBeGreaterThanOrEqual(previous.front - 1e-9);
      previous = current;
    };
    const event = (inputs: WorldInputs, frames = 1) => {
      time.director.setInputs(inputs);
      track(time.director.step(0, time.now));
      for (let index = 0; index < frames; index++) track(time.advance(1 / 60));
    };
    event({ ...initial, phase: "preparing", fraction: null }, 18);
    event({ ...initial, phase: "preparing", fraction: .4 }, 6);
    event({ ...initial, phase: "preparing", fraction: .9 }, 6);
    event({ ...initial, phase: "preparing", fraction: 1, starting: true }, 12);
    event({ ...initial, phase: "running" }, 300);
    const bounds: Record<string, number> = {
      front: 2.2, cry: 2.2, ringAmp: .2, timeScale: .08, exposure: .08, bloom: .08, runDim: .08,
    };
    for (const { name, step } of changes) {
      expect(step, `${name} jumped by ${step}`).toBeLessThanOrEqual(bounds[name]);
    }
    expect(previous.front).toBe(FRONT_MAX);
    expect(previous.ringAmp).toBe(0);
    expect(previous.timeScale).toBeLessThanOrEqual(.121);
  });

  it("starts the running ring fade from the strength the preparation actually reached", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    time.director.step(0, time.now);
    time.advance(.05);
    const before = timeline();
    before.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    before.director.step(0, before.now);
    const reached = before.advance(.05).ringAmp;
    expect(reached).toBeGreaterThan(0);
    expect(reached).toBeLessThan(1);
    time.director.setInputs({ ...initial, phase: "running" });
    const running = time.director.step(0, time.now);
    expect(Math.abs(running.ringAmp - reached)).toBeLessThanOrEqual(.05);
  });

  it("caps the camera push to the visual clock on stall-sized frames", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    const held = time.advance(3);
    const before = [...held.eye];
    time.director.setInputs({ ...initial, phase: "running" });
    const stalled = time.wake(.05, time.now + 1000);
    expect(Math.abs(stalled.eye[2] - before[2])).toBeLessThan(.35);
  });
});
