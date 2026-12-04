// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { createWorldDirector, FRONT_MAX, type WorldInputs } from "./worldDirector";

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
  it("keeps page point attenuation consistent at 60 Hz and 5 Hz", () => {
    const fast = timeline(), slow = timeline();
    fast.director.setInputs({ ...initial, page: "content" });
    slow.director.setInputs({ ...initial, page: "content" });
    const at60 = fast.advance(3, 60), at5 = slow.advance(3, 5);
    expect(at60.home).toBeLessThan(.001); expect(at60.pointGain).toBeCloseTo(.3, 2);
    expect(at5.home).toBeCloseTo(at60.home, 6);
    expect(at5.pointGain).toBeCloseTo(at60.pointGain, 6);
    expect(createWorldDirector({ ...initial, page: "content" }).step(0, 0)).toMatchObject({ home: 0, pointGain: .3 });
  });
  it("converges material and exposure in real time at 60 Hz and 5 Hz while capping simulation", () => {
    const fast = timeline(); const slow = timeline();
    const content: WorldInputs = { ...initial, material: "solid", page: "content" };
    fast.director.setInputs(content); slow.director.setInputs(content);
    const at60 = fast.advance(3, 60); const at5 = slow.advance(3, 5);
    expect(at60.lat).toBeLessThan(.01);
    expect(at5.lat).toBeLessThan(.01);
    expect(at5.lat).toBeCloseTo(at60.lat, 6);
    expect(at5.exposure).toBeCloseTo(at60.exposure, 6);
    expect(at5.paperInk).toBeCloseTo(at60.paperInk, 6);
    expect(at5.simTime).toBeCloseTo(.75, 6);
    expect(at60.simTime).toBeCloseTo(3, 6);
  });
  it("starts a preparation frontier outside the home island even at zero progress", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: 0 });
    expect(time.director.step(0, time.now)).toMatchObject({ front: 30, cry: 30, ring: 30 });
    expect(time.advance(2).front).toBe(30);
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

  it("flashes only on a successful home preparation and retires by 1400 ms", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .8 });
    time.advance(1);
    time.director.setInputs({ ...initial, phase: "running" });
    expect(time.director.step(0, time.now).flash).toBeCloseTo(1.1);
    expect(time.advance(.45).flash).toBeCloseTo(1.1 / Math.E);
    expect(time.advance(.949).flash).toBeGreaterThan(0);
    expect(time.advance(.001).flash).toBe(0);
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
  it("retreats on real elapsed time while a slow frame still caps simulation advancement", () => {
    const time = timeline({ ...initial, phase: "preparing", fraction: 1 }); time.advance(3);
    time.director.setInputs(initial);
    const before = time.director.step(0, time.now);
    const after = time.wake(.05, 1100);
    expect(after.cry).toBe(0); expect(after.thaw).toBe(0); expect(after.front).toBe(0);
    expect(after.simTime - before.simTime).toBeLessThanOrEqual(.050001);
  });
  it("tracks real preparation progress even when GPU frames arrive slowly", () => {
    const time = timeline(); time.director.setInputs({ ...initial, phase: "preparing", fraction: .37 });
    time.director.step(0, time.now);
    for (let index = 0; index < 12; index++) time.wake(.05, 250);
    expect(time.frame.front).toBeCloseTo(79.95, 0);
    expect(time.frame.simTime).toBeCloseTo(.6, 5);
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

  it("fills the remaining front linearly within six hundred real milliseconds on running", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .1 });
    const from = time.advance(1).front;
    time.director.setInputs({ ...initial, phase: "running" });
    expect(time.advance(.3).front).toBeCloseTo((from + 165) / 2, 5);
    const full = time.advance(.3);
    expect(full.front).toBe(FRONT_MAX);
    expect(full.ring).toBe(0);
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
      expect(mid.ring).toBe(0);
      const done = time.advance(.7);
      expect(done).toMatchObject({ cry: 0, thaw: 0, front: 0, settled: false });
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

  it("tracks dynamic R_vis via setFrontMax for both preparation progress and running fill", () => {
    const time = timeline();
    time.director.setFrontMax(230);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .5 });
    expect(time.advance(3).front).toBeCloseTo(130, 0);
    time.director.setInputs({ ...initial, phase: "running" });
    expect(time.advance(.6)).toMatchObject({ front: 230, frontMax: 230 });
  });

  it("clears previous progress even when a new launch begins before retreat finishes", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .8 });
    time.advance(3);
    time.director.setInputs(initial);
    time.director.setInputs({ ...initial, phase: "preparing", fraction: .05 });
    const restart = time.advance(2);
    expect(restart.front).toBeCloseTo(36.75, 0);
    expect(restart.cry).toBeLessThan(37);
  });

  it("dims and settles a running world and ignores later pointer activity", () => {
    const time = timeline({ ...initial, phase: "running" });
    const frame = time.advance(5);
    expect(frame).toMatchObject({ front: 165, settled: true, active: false, timeScale: .12 });
    expect(frame.exposure).toBeCloseTo(.3, 3);
    expect(frame.bloom).toBeCloseTo(.1, 3);
    expect(frame.runDim).toBeCloseTo(.3, 3);
    time.director.noteInteraction(time.now);
    expect(time.advance(.05)).toMatchObject({ settled: true, active: false });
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

  it("interrupts composition changes smoothly and releases the same field for morphing", () => {
    const time = timeline();
    time.director.setInputs({ ...initial, scene: "massif", page: "content" });
    const begin = time.advance(1 / 60);
    expect(begin.eye[0]).toBeLessThan(-6);
    expect(begin.eye[0]).toBeGreaterThan(-22);
    expect(begin.morph).toMatchObject({ start: 0, dur: 1.2, toWord: false, fromWord: false, transit: 26 });
    expect(begin.active).toBe(true);
    expect(time.advance(2.1).active).toBe(false);
    expect(time.advance(3).eye[0]).toBeCloseTo(-22, 2);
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

    // Switching back to lattice never restarts the intro and keeps camera continuous.
    time.director.setInputs({ ...initial, material: "lattice" });
    time.director.beginIntro();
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

  it("keeps beginIntro and replayIntro as clean no-ops when scene preview options change", () => {
    const time = timeline();
    time.director.beginIntro();
    expect(time.advance(.3).introActive).toBe(false);
    time.director.setInputs({ ...initial, scene: "massif" });
    expect(time.advance(.016)).toMatchObject({ introActive: false, morph: { transit: 0, toWord: false, fromWord: false } });
    time.director.setInputs({ ...initial, scene: "horizon" });
    time.director.beginIntro();
    expect(time.advance(.05).introActive).toBe(false);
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
});
