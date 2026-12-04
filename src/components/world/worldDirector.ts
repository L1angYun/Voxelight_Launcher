// SPDX-License-Identifier: GPL-3.0-only
import type { Vec3 } from "./camera";
import { LIST_CAM, WORLD_PRESETS } from "./presets";
import type { WorldMaterial, WorldPage, WorldPhase, WorldSceneId } from "./types";
import { createSpring, advanceSpring, isMoving, snapSpring } from "../../visual/glass/jelly";
import { MOTION } from "../../design/motion";
import type { InstanceIconFamily } from "../InstanceIconTiles";
import {
  GLYPH_TIMING,
  IDLE_GLYPH_FRAME,
  evaluateGlyphEnvelope,
  type GlyphPhase,
  type WorldGlyphFrame,
} from "./glyphConstellation";

export const FRONT_MAX = 165;
const FRONT_START = MOTION.world.frontStart;
const progressRadius = (fraction: number, frontMax: number) =>
  FRONT_START + Math.max(0, Math.min(1, fraction)) * Math.max(0, frontMax - FRONT_START);

function cubicBezierY(t: number, x1: number, y1: number, x2: number, y2: number): number {
  const clamped = Math.max(0, Math.min(1, t));
  if (clamped === 0 || clamped === 1) return clamped;
  const cx = 3 * x1;
  const bx = 3 * (x2 - x1) - cx;
  const ax = 1 - cx - bx;
  const cy = 3 * y1;
  const by = 3 * (y2 - y1) - cy;
  const ay = 1 - cy - by;
  const sampleX = (u: number) => ((ax * u + bx) * u + cx) * u;
  const sampleDX = (u: number) => (3 * ax * u + 2 * bx) * u + cx;
  let u = clamped;
  for (let i = 0; i < 6; i++) {
    const err = sampleX(u) - clamped;
    if (Math.abs(err) < 1e-6) break;
    const dx = sampleDX(u);
    if (Math.abs(dx) < 1e-6) break;
    u -= err / dx;
  }
  u = Math.max(0, Math.min(1, u));
  return ((ay * u + by) * u + cy) * u;
}

function easeInOut(t: number): number {
  const [x1, y1, x2, y2] = MOTION.easeInOut;
  return cubicBezierY(t, x1, y1, x2, y2);
}

export interface WorldInputs {
  phase: WorldPhase; fraction: number | null; page: WorldPage; scene: WorldSceneId; material: WorldMaterial; scenic?: boolean;
}
export interface CameraOffset {
  dolly?: number;
}
export interface WorldFrame {
  page: WorldPage; flash: number; paperInk: number; pointGain: number; home: number;
  eye: Vec3; at: Vec3; fov: number; profile: number; mask: number; lat: number; island: number;
  exposure: number; fogD: number; bloom: number; horizon: number; runDim: number; dim: number;
  front: number; frontMax: number; cry: number; thaw: number; charge: number; timeScale: number; simTime: number; ring: number;
  morph: { start: number; dur: number; toWord: boolean; fromWord: boolean; transit: number };
  glyph: WorldGlyphFrame;
  introTime: number; introActive: boolean; settled: boolean; active: boolean;
}
export interface WorldDirector {
  setInputs(inputs: WorldInputs): void;
  setFrontMax(rVis: number): void;
  setCameraOffset(offset: CameraOffset, mode: "snap" | "spring"): void;
  triggerGlyph(family: InstanceIconFamily, now?: number): boolean;
  interruptGlyph(): void;
  /** Resolve a static policy immediately, without advancing simulation time. */
  snap(): WorldFrame;
  beginIntro(): void;
  replayIntro(): void;
  endIntro(): void;
  /** All clock values use monotonic milliseconds, like performance.now(). */
  noteInteraction(now: number): void;
  step(dtSeconds: number, now: number): WorldFrame;
}
const scalarKeys = ["fov", "profile", "mask", "lat", "island", "exposure", "fogD", "bloom", "horizon", "runDim", "dim", "paperInk", "pointGain", "home"] as const;
function sceneValues(input: WorldInputs) {
  const preset = WORLD_PRESETS[input.scene];
  const content = input.page === "content" ? LIST_CAM[input.scene] : null;
  return {
    eye: [...(content?.eye ?? preset.eye)] as Vec3, at: [...(content?.at ?? preset.at)] as Vec3,
    fov: preset.fov, profile: preset.profile, mask: preset.mask, lat: input.material === "lattice" ? 1 : 0,
    island: content ? -18 : input.material === "lattice" ? preset.island : 0, exposure: content?.exposure ?? preset.exposure,
    fogD: preset.fogD, bloom: (content?.bloom ?? preset.bloom)[input.material], horizon: content?.horizon ?? preset.horizon[input.material],
    runDim: content ? .5 : 1, dim: content ? .55 : 1, paperInk: content ? .12 : 1,
    pointGain: content ? .3 : 1, home: content ? 0 : 1,
  };
}
const approach = (value: number, target: number, amount: number) => Math.abs(value - target) < 1e-6 ? target : value + (target - value) * amount;

/** Computes a gentle sinusoidal idle orbit eye position around the focus target. */
export function applyScenicOrbit(eye: Vec3, at: Vec3, simTime: number): Vec3 {
  const dx = eye[0] - at[0];
  const dz = eye[2] - at[2];
  const angle = Math.sin(simTime * 0.14) * 0.24;
  const dy = Math.sin(simTime * 0.09) * 1.4;
  const cos = Math.cos(angle);
  const sin = Math.sin(angle);
  return [at[0] + dx * cos - dz * sin, eye[1] + dy, at[2] + dx * sin + dz * cos];
}

export function createWorldDirector(initial: WorldInputs): WorldDirector {
  let inputs = { ...initial };
  let frontMax = FRONT_MAX;
  const initialValues = sceneValues(inputs);
  const cameraEye: Vec3 = [...initialValues.eye], cameraAt: Vec3 = [...initialValues.at];
  const eyeSprings = cameraEye.map(value => createSpring(value));
  const atSprings = cameraAt.map(value => createSpring(value));
  const frame: WorldFrame = {
    ...initialValues,
    page: inputs.page,
    flash: 0,
    front: inputs.phase === "preparing" ? FRONT_START : 0,
    frontMax,
    cry: 0,
    thaw: 0,
    charge: 0,
    timeScale: 1,
    simTime: 0,
    ring: 0,
    morph: { start: -1, dur: .001, toWord: false, fromWord: false, transit: 0 },
    glyph: { ...IDLE_GLYPH_FRAME },
    introTime: 0,
    introActive: false,
    settled: false,
    active: false,
  };
  let clock: number | null = null;
  let preparationTarget = inputs.phase === "preparing" ? FRONT_START : 0;
  let runningAt: number | null = null;
  let flashAt: number | null = null, flashPending = false;
  let runningFrom = 0;
  let retreatAt: number | null = null, retreatFrom = 0, retreatStart = 0;
  let push = 0;
  let lastInteraction = -Infinity;
  let compositionAt = -Infinity;
  let pendingComposition = false;
  let cameraDolly = 0;
  let lastGlyphTriggerAt = -Infinity;
  let glyphSeq = 0;
  let glyphPhase: GlyphPhase = "idle";
  let glyphFamily: InstanceIconFamily | null = null;
  let glyphStartedAt: number | null = null;
  let glyphInterruptAt: number | null = null;
  let glyphInterruptGlow = 1;

  function clearGlyph() {
    glyphPhase = "idle";
    glyphFamily = null;
    glyphStartedAt = null;
    glyphInterruptAt = null;
    glyphInterruptGlow = 1;
    frame.glyph = { ...IDLE_GLYPH_FRAME };
  }

  function syncGlyphFrame(phaseElapsed = 0) {
    if (glyphPhase === "idle" || !glyphFamily) {
      frame.glyph = { ...IDLE_GLYPH_FRAME };
      return;
    }
    const env = evaluateGlyphEnvelope(glyphPhase, phaseElapsed, glyphInterruptGlow);
    frame.glyph = {
      active: true,
      phase: glyphPhase,
      family: glyphFamily,
      id: glyphSeq,
      ...env,
    };
  }

  function interruptGlyph() {
    if (glyphPhase === "idle" || glyphPhase === "interrupt") return;
    if (frame.glyph.glow <= 0.001) {
      clearGlyph();
      return;
    }
    glyphInterruptGlow = frame.glyph.glow;
    glyphPhase = "interrupt";
    glyphInterruptAt = clock;
    syncGlyphFrame(0);
  }

  function applyDolly(eye: Vec3, at: Vec3, dolly: number): Vec3 {
    if (!dolly) return [...eye] as Vec3;
    return [0, 1, 2].map(index => at[index] + (eye[index] - at[index]) * (1 + dolly)) as Vec3;
  }

  function endIntro() {
    frame.introActive = false;
    frame.introTime = 0;
  }

  function snapshot(): WorldFrame {
    return { ...frame, eye: [...frame.eye], at: [...frame.at], morph: { ...frame.morph }, glyph: { ...frame.glyph } };
  }

  return {
    setFrontMax(rVis: number) {
      if (!Number.isFinite(rVis) || rVis < FRONT_START) return;
      frontMax = rVis;
      frame.frontMax = frontMax;
      if (inputs.phase === "running" && frame.settled) {
        frame.front = frontMax;
        frame.cry = frontMax;
      }
    },
    setCameraOffset(offset, mode) {
      cameraDolly = offset.dolly ?? 0;
      const target = sceneValues(inputs);
      const goalEye = applyDolly(target.eye, target.at, cameraDolly);
      for (let index = 0; index < 3; index++) {
        eyeSprings[index].goal = goalEye[index];
        if (mode === "snap") {
          snapSpring(eyeSprings[index], goalEye[index]);
          cameraEye[index] = goalEye[index];
        }
      }
      if (mode === "snap") {
        frame.eye = cameraEye.map((value, index) => value + (cameraAt[index] - value) * push * .09 * (index === 1 ? .4 : 1)) as Vec3;
      }
    },
    triggerGlyph(family, now) {
      if (inputs.page !== "home" || inputs.phase !== "idle" || inputs.material !== "lattice" || inputs.scenic) return false;
      const effectiveNow = now !== undefined && Number.isFinite(now) ? Math.max(clock ?? now, now) : (clock ?? 0);
      if (effectiveNow - lastGlyphTriggerAt < GLYPH_TIMING.cooldownMs) return false;
      lastGlyphTriggerAt = effectiveNow;
      glyphSeq += 1;
      glyphFamily = family;
      glyphPhase = "gather";
      glyphStartedAt = now !== undefined && Number.isFinite(now) ? effectiveNow : clock;
      glyphInterruptAt = null;
      glyphInterruptGlow = 1;
      syncGlyphFrame(0);
      return true;
    },
    interruptGlyph,
    snap() {
      endIntro();
      clearGlyph();
      cameraDolly = 0;
      flashAt = null; flashPending = false; frame.flash = 0;
      const target = sceneValues(inputs);
      if (inputs.phase === "running") { target.exposure = .3; target.bloom = .1; target.runDim = .3; }
      for (const key of scalarKeys) frame[key] = target[key];
      for (let index = 0; index < 3; index++) {
        cameraEye[index] = target.eye[index]; cameraAt[index] = target.at[index];
        snapSpring(eyeSprings[index], target.eye[index]); snapSpring(atSprings[index], target.at[index]);
      }
      push = inputs.phase === "preparing" ? 1 : 0;
      frame.eye = cameraEye.map((value, index) => value + (cameraAt[index] - value) * push * .09 * (index === 1 ? .4 : 1)) as Vec3;
      frame.at = [...cameraAt];
      if (inputs.phase === "preparing") {
        if (inputs.fraction !== null && Number.isFinite(inputs.fraction)) preparationTarget = Math.max(preparationTarget, progressRadius(inputs.fraction, frontMax));
        frame.front = preparationTarget; frame.cry = preparationTarget;
      } else { frame.front = inputs.phase === "running" ? frontMax : 0; frame.cry = frame.front; }
      frame.thaw = 0;
      if (inputs.phase === "idle") { retreatAt = clock; retreatFrom = 0; retreatStart = 0; }
      frame.frontMax = frontMax;
      frame.ring = inputs.phase === "preparing" ? frame.front : 0;
      frame.charge = inputs.phase === "preparing" ? 1 : 0;
      frame.timeScale = inputs.phase === "running" ? .12 : 1;
      frame.active = false; frame.settled = inputs.phase === "running";
      frame.morph = { start: frame.simTime - 2, dur: .001, toWord: false, fromWord: false, transit: 0 };
      return snapshot();
    },
    setInputs(next) {
      const pageChanged = inputs.page !== next.page;
      const appearanceChanged = inputs.scene !== next.scene || inputs.material !== next.material;
      const compositionChanged = pageChanged || appearanceChanged;
      if (next.phase === "idle" && inputs.phase !== "idle") {
        retreatAt = null;
        retreatFrom = frame.cry;
        retreatStart = Math.max(0, Math.min(retreatFrom, frame.island));
        frame.thaw = retreatFrom > 0 ? retreatStart : 0;
      } else if (next.phase !== "idle") {
        retreatAt = null;
        retreatFrom = 0;
        retreatStart = 0;
        frame.thaw = 0;
      }
      if (next.phase === "preparing" && inputs.phase !== "preparing") {
        preparationTarget = FRONT_START;
        frame.front = FRONT_START;
        frame.cry = FRONT_START;
        frame.thaw = 0;
        frame.charge = 0;
      } else if (next.phase !== "preparing") preparationTarget = 0;
      if (next.phase === "running" && inputs.phase !== "running") {
        runningAt = clock;
        runningFrom = frame.front;
        frame.thaw = 0;
        if (inputs.phase === "preparing" && next.page === "home") {
          flashAt = clock; flashPending = clock === null;
        }
      } else if (next.phase !== "running") runningAt = null;
      if (next.phase !== "running" || next.page !== "home") { flashAt = null; flashPending = false; frame.flash = 0; }
      if (compositionChanged) {
        // Page transitions release the field with a sweep; in-place appearance
        // changes morph parameters smoothly without replaying an assemble burst.
        frame.morph = pageChanged
          ? { start: frame.simTime, dur: 1.2, toWord: false, fromWord: false, transit: 26 }
          : { start: frame.simTime - 2, dur: .001, toWord: false, fromWord: false, transit: 0 };
        compositionAt = clock ?? -Infinity;
        pendingComposition = clock === null;
      }
      if (next.material !== "lattice") {
        clearGlyph();
      } else if (next.phase !== "idle" || next.page !== "home" || next.scene !== inputs.scene || next.scenic) {
        interruptGlyph();
      }
      inputs = { ...next };
      frame.page = inputs.page;
    },
    beginIntro() {},
    replayIntro() {},
    endIntro,
    noteInteraction(now) {
      if (inputs.phase !== "running" && Number.isFinite(now)) lastInteraction = Math.max(clock ?? now, now);
    },
    step(dtSeconds, now) {
      const dt = Number.isFinite(dtSeconds) ? Math.max(0, Math.min(.05, dtSeconds)) : 0;
      const previousClock = clock;
      clock = Number.isFinite(now) ? Math.max(clock ?? now, now) : (clock ?? 0) + dt * 1000;
      const statusDt = previousClock === null ? dt : Math.max(0, (clock - previousClock) / 1000);
      if (flashPending) { flashAt = clock; flashPending = false; }
      const flashElapsed = flashAt === null ? Infinity : clock - flashAt;
      frame.flash = flashElapsed < MOTION.overture.maxMs - 1e-6
        ? MOTION.overture.flashStrength * Math.exp(-flashElapsed / MOTION.overture.decayMs) : 0;
      if (pendingComposition) { compositionAt = clock; pendingComposition = false; }
      const target = sceneValues(inputs);
      if (inputs.phase === "running") { target.exposure = .3; target.bloom = .1; target.runDim = .3; }
      // Material and exposure follow wall time; only particle physics and the
      // camera integrator retain the stall cap below.
      const amount = 1 - Math.exp(-statusDt * 2.4);
      for (const key of scalarKeys) frame[key] = approach(frame[key], target[key], amount);
      const baseEye = applyDolly(target.eye, target.at, cameraDolly);
      const orbiting = Boolean(inputs.scenic) && inputs.phase === "idle" && inputs.page === "home";
      const goalEye = orbiting ? applyScenicOrbit(baseEye, target.at, frame.simTime + dt) : baseEye;
      for (let index = 0; index < 3; index++) {
        eyeSprings[index].goal = goalEye[index]; atSprings[index].goal = target.at[index];
        advanceSpring(eyeSprings[index], dt, MOTION.camera); advanceSpring(atSprings[index], dt, MOTION.camera);
        cameraEye[index] = eyeSprings[index].position; cameraAt[index] = atSprings[index].position;
      }
      push = approach(push, inputs.phase === "preparing" ? 1 : 0, 1 - Math.exp(-dt * 1.3));
      frame.eye = cameraEye.map((value, index) => value + (cameraAt[index] - value) * push * .09 * (index === 1 ? .4 : 1)) as Vec3;
      frame.at = [...cameraAt];
      frame.timeScale = inputs.phase === "running" ? .12 : 1;
      frame.simTime += dt;
      frame.frontMax = frontMax;
      if (inputs.phase === "preparing") {
        const fraction = inputs.fraction;
        const reached = fraction !== null && Number.isFinite(fraction)
          ? progressRadius(fraction, frontMax)
          : Math.min(progressRadius(.15, frontMax), preparationTarget + (frontMax - FRONT_START) * .02 * statusDt);
        preparationTarget = Math.max(preparationTarget, reached);
        frame.front = approach(frame.front, preparationTarget, 1 - Math.exp(-statusDt * 2.4));
        frame.cry = Math.max(frame.cry, frame.front);
        frame.thaw = 0;
      } else if (inputs.phase === "running") {
        runningAt ??= clock;
        const elapsed = clock - runningAt;
        const fraction = elapsed >= 600 - 1e-6 ? 1 : Math.max(0, elapsed / 600);
        frame.front = runningFrom + (frontMax - runningFrom) * fraction;
        frame.cry = Math.max(frame.cry, frame.front);
        frame.thaw = 0;
      } else {
        if (retreatFrom > 0) {
          retreatAt ??= clock;
          const duration = Math.max(MOTION.world.thawMinMs, MOTION.world.thawMs * (retreatFrom / Math.max(1, frontMax)));
          const p = (clock - retreatAt) >= duration - 1e-6 ? 1 : Math.max(0, (clock - retreatAt) / duration);
          if (p >= 1) {
            retreatFrom = 0;
            frame.cry = 0;
            frame.thaw = 0;
            frame.front = 0;
          } else {
            frame.cry = retreatFrom;
            frame.thaw = retreatStart + (retreatFrom - retreatStart) * easeInOut(p);
          }
        } else {
          frame.cry = 0;
          frame.thaw = 0;
          frame.front = 0;
        }
      }
      frame.charge = inputs.phase === "preparing" ? Math.min(1, frame.charge + dt * 2)
        : Math.max(0, frame.charge - dt * (inputs.phase === "running" ? .5 : 1.2));
      frame.ring = inputs.phase === "preparing" ? frame.front : 0;
      if (glyphPhase !== "idle") {
        if (glyphPhase === "interrupt") {
          glyphInterruptAt ??= clock;
          const elapsed = Math.max(0, (clock - glyphInterruptAt) / 1000);
          if (elapsed >= GLYPH_TIMING.interruptSec - 1e-6) clearGlyph();
          else syncGlyphFrame(elapsed);
        } else {
          glyphStartedAt ??= clock;
          const elapsed = Math.max(0, (clock - glyphStartedAt) / 1000);
          const gatherEnd = GLYPH_TIMING.gatherSec;
          const holdEnd = gatherEnd + GLYPH_TIMING.holdSec;
          if (elapsed >= GLYPH_TIMING.totalSec - 1e-6) {
            clearGlyph();
          } else if (elapsed < gatherEnd) {
            glyphPhase = "gather";
            syncGlyphFrame(elapsed);
          } else if (elapsed < holdEnd) {
            glyphPhase = "hold";
            syncGlyphFrame(elapsed - gatherEnd);
          } else {
            glyphPhase = "fall";
            syncGlyphFrame(elapsed - holdEnd);
          }
        }
      }
      frame.settled = inputs.phase === "running" && frame.front === frontMax &&
        Math.abs(frame.exposure - .3) < .001 && Math.abs(frame.bloom - .1) < .001 && Math.abs(frame.runDim - .3) < .001 && frame.charge === 0 && frame.flash === 0;
      frame.active = inputs.phase === "running" ? !frame.settled :
        orbiting ||
        frame.glyph.active ||
        frame.cry > 0 ||
        eyeSprings.some(isMoving) || atSprings.some(isMoving) ||
        clock - compositionAt < 2000 || clock - lastInteraction < 1000;
      return snapshot();
    },
  };
}
