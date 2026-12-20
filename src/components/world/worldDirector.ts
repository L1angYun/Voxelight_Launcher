// SPDX-License-Identifier: GPL-3.0-only
import type { Vec3 } from "./camera";
import { INTRO_WAKE_START_MS, introDollyAt, introWakeRing } from "./introTimeline";
import { LIST_CAM, WORLD_PRESETS } from "./presets";
import type { WorldMaterial, WorldPage, WorldPhase, WorldSceneId } from "./types";
import { createSpring, advanceSpring, isMoving, snapSpring } from "../../visual/glass/jelly";
import { MOTION } from "../../design/motion";
import type { InstanceIconFamily } from "../InstanceIconTiles";
import { TERRAIN_FLIP_MS, type TerrainFlip } from "./terrainFlip";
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

/**
 * Advance the crystal frontier on the visual clock without ever taking a step larger
 * than the full visible span over one settle window. Progress snapshots arrive in
 * bursts; capping the travel keeps the outer blocks rising instead of popping in.
 */
function advanceFront(current: number, target: number, visualDt: number, frontMax: number): number {
  if (!(visualDt > 0) || target === current) return current;
  const wanted = current + (target - current) * (1 - Math.exp(-visualDt * MOTION.world.settleRate));
  const span = Math.max(1, frontMax - FRONT_START);
  const maxStep = (span / Math.max(.001, MOTION.world.settleMs / 1000)) * visualDt;
  const next = current + Math.max(-maxStep, Math.min(maxStep, wanted - current));
  return Math.abs(target - next) < .05 ? target : next;
}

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

/**
 * The capped visual clock can lag the wall clock on a slow frame. The deadline and
 * a user skip must never cut the wordmark off, so the remaining intro plays as one
 * short finish driven by real time, through the fall, the landing and the camera's
 * arrival on the Home framing.
 */
export const INTRO_FINISH_MS = 440;
const INTRO_GATHER_END_MS = MOTION.intro.restMs + MOTION.intro.gatherStaggerMs + MOTION.intro.gatherDotMs;
const INTRO_FALL_START_MS = MOTION.intro.leaveStartMs;
const INTRO_LAND_END_MS = MOTION.intro.leaveStartMs + MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs;

export function compressedIntroTime(fromMs: number, toMs: number, progress: number): number {
  const start = Math.max(0, Number.isFinite(fromMs) ? fromMs : 0);
  const end = Math.max(start + 1, Number.isFinite(toMs) ? toMs : start + 1);
  if (!(progress > 0)) return start;
  if (progress >= 1) return end;
  // One eased progress drives the whole finish, mapped piecewise-linearly over the
  // remaining beats, so the shot speeds up and settles once instead of stopping at
  // every beat. The fall owns the largest share and the ease is mild, so even a
  // deadline that arrives while the dots gather gives them ~220 ms of real frames
  // to drop and land.
  const boundaries: Array<{ at: number; weight: number }> = [
    { at: INTRO_GATHER_END_MS, weight: .08 },
    { at: INTRO_FALL_START_MS, weight: .02 },
    { at: INTRO_LAND_END_MS, weight: .62 },
    { at: end, weight: .28 },
  ];
  const segments: Array<{ from: number; to: number; weight: number }> = [];
  let cursor = start;
  for (const boundary of boundaries) {
    if (boundary.at <= cursor) continue;
    const to = Math.min(boundary.at, end);
    segments.push({ from: cursor, to, weight: boundary.weight * (to - cursor) / Math.max(1, boundary.at - cursor) });
    cursor = to;
    if (cursor >= end) break;
  }
  if (cursor < end) segments.push({ from: cursor, to: end, weight: .16 });
  const total = segments.reduce((sum, segment) => sum + segment.weight, 0);
  let remaining = (1 - Math.pow(1 - progress, 1.5)) * total;
  for (const segment of segments) {
    if (remaining <= segment.weight || segment === segments[segments.length - 1]) {
      const local = segment.weight <= 0 ? 1 : Math.min(1, remaining / segment.weight);
      return segment.from + (segment.to - segment.from) * local;
    }
    remaining -= segment.weight;
  }
  return end;
}

function smoothstep(edge0: number, edge1: number, value: number): number {
  const t = Math.max(0, Math.min(1, (value - edge0) / Math.max(1e-9, edge1 - edge0)));
  return t * t * (3 - 2 * t);
}

// One visual clock accumulates at most one 30 Hz step. A paused tab or a main-thread
// stall therefore freezes the transition instead of fast-forwarding every approach,
// thaw and phase envelope in a single frame (C8b / real exit).
const VISUAL_STEP_SECONDS = 1 / 30;

/** Every destination the shell can frame. Home keeps its settled camera. */
export type WorldStation =
  | "home"
  | "library"
  | "discover"
  | "multiplayer"
  | "settings"
  | "downloads"
  | "accounts";

/**
 * WP-FX5 camera stations. A station is an offset from the page camera, not a
 * second scene: it moves only the camera (the terrain and particle field are
 * untouched), so a reading-page switch glides with no particle disturbance.
 *
 * Library, Discover and Settings turn the view left of the rail's world centre:
 * the ridge and terrain mass sit to the right of the 248 px rail instead of
 * under it. Downloads and Players sit low and nearly level, so the dense page
 * content keeps a quiet, level horizon.
 */
export interface WorldStationOffset {
  eye: Vec3;
  at: Vec3;
  fov: number;
}
export const WORLD_STATION_PARAMS: Record<Exclude<WorldStation, "home">, WorldStationOffset> = {
  library: { eye: [14, -4, 0], at: [-10, 0, 0], fov: 0 },
  discover: { eye: [10, -2, 3], at: [-7, 0, 2], fov: 2 },
  multiplayer: { eye: [8, -3, 0], at: [-6, 1, 0], fov: 0 },
  settings: { eye: [16, -5, 1], at: [-12, 1, 0], fov: -2 },
  downloads: { eye: [-2, -17, 2], at: [0, 8, 4], fov: 0 },
  accounts: { eye: [2, -15, 0], at: [1, 7, 2], fov: 1 },
};

export interface WorldInputs {
  phase: WorldPhase; fraction: number | null; page: WorldPage; scene: WorldSceneId; material: WorldMaterial;
  /** The page station for a reading page; Home ignores it and keeps its camera. */
  station?: WorldStation;
  scenic?: boolean;
  /** Download finished, JVM booting: the world holds its frontier and breathes. */
  starting?: boolean;
}
export interface CameraOffset {
  dolly?: number;
}
export type WorldIntroMode = "cold" | "replay";

/**
 * The L-21 intro timeline, advanced on the same capped visual clock as the world.
 * `timeMs` is visual time: a main-thread stall freezes it instead of fast-forwarding
 * the sweep. The wordmark painter reads only this frame, never `performance.now()`.
 */
export interface WorldIntroFrame {
  active: boolean;
  mode: WorldIntroMode | null;
  timeMs: number;
  /** 0..1 across the left-to-right light sweep. */
  sweep: number;
  /** 0..1 after the last cell starts falling. */
  fall: number;
  /** 0..1 user skip fade. */
  skip: number;
}
export const IDLE_INTRO_FRAME: WorldIntroFrame = Object.freeze({
  active: false,
  mode: null,
  timeMs: 0,
  sweep: 0,
  fall: 0,
  skip: 0,
});
export interface WorldFrame {
  page: WorldPage; flash: number; paperInk: number; pointGain: number; home: number;
  eye: Vec3; at: Vec3; fov: number; profile: number; mask: number; lat: number; island: number;
  exposure: number; fogD: number; bloom: number; horizon: number; runDim: number; dim: number;
  front: number; frontMax: number; cry: number; thaw: number; charge: number; timeScale: number; simTime: number;
  ring: number; ringAmp: number;
  /** 1 while the ring is the intro's landing wave (broader, brighter points), 0 for the launch frontier. */
  ringGlow: number;
  morph: { start: number; dur: number; toWord: boolean; fromWord: boolean; transit: number };
  terrainFlip: TerrainFlip | null;
  glyph: WorldGlyphFrame;
  intro: WorldIntroFrame;
  /** The intro's camera push (a fraction of the eye-to-target distance, 0 outside the
   *  intro): the renderer draws from that far out and seats the island with the Home camera. */
  introDolly: number;
  introTime: number; introActive: boolean; settled: boolean; active: boolean;
}
export interface WorldDirector {
  setInputs(inputs: WorldInputs): void;
  setFrontMax(rVis: number): void;
  setCameraOffset(offset: CameraOffset, mode: "snap" | "spring"): void;
  triggerInstanceSwitch(family: InstanceIconFamily, direction: -1 | 1): boolean;
  triggerGlyph(family: InstanceIconFamily, now?: number): boolean;
  interruptGlyph(): boolean;
  /** Resolve a static policy immediately, without advancing simulation time. */
  snap(): WorldFrame;
  beginIntro(mode?: WorldIntroMode): void;
  replayIntro(): void;
  skipIntro(): void;
  /**
   * Hold the visual intro clock at `ms` (null releases it). The cold-start
   * startup probe uses this to keep the lit wordmark in its hold while the
   * renderer, character canvas and dock finish their first frame, so the fall
   * never runs inside their start-up stall. The deadline/skip finish ignores it.
   */
  holdIntroAt(ms: number | null): void;
  /**
   * Deadline or skip: play the rest of the intro as one compressed, eased finish on
   * the wall clock (`now`), then let the caller end it. Returns false when no intro
   * is running. `toMs` defaults to the end of the wordmark fall.
   */
  beginIntroFinish(now: number, toMs: number, spanMs?: number): boolean;
  endIntro(): void;
  /** All clock values use monotonic milliseconds, like performance.now(). */
  noteInteraction(now: number): void;
  step(dtSeconds: number, now: number): WorldFrame;
}
const scalarKeys = ["fov", "profile", "mask", "lat", "island", "exposure", "fogD", "bloom", "horizon", "runDim", "dim", "paperInk", "pointGain", "home"] as const;
function sceneValues(input: WorldInputs) {
  const preset = WORLD_PRESETS[input.scene];
  const content = input.page === "content" ? LIST_CAM[input.scene] : null;
  const station = content && input.station && input.station !== "home"
    ? WORLD_STATION_PARAMS[input.station as Exclude<WorldStation, "home">] : null;
  const baseEye = content?.eye ?? preset.eye;
  const baseAt = content?.at ?? preset.at;
  const eye: Vec3 = [
    baseEye[0] + (station?.eye[0] ?? 0),
    baseEye[1] + (station?.eye[1] ?? 0),
    baseEye[2] + (station?.eye[2] ?? 0),
  ];
  const at: Vec3 = [
    baseAt[0] + (station?.at[0] ?? 0),
    baseAt[1] + (station?.at[1] ?? 0),
    baseAt[2] + (station?.at[2] ?? 0),
  ];
  return {
    eye, at, fov: preset.fov + (station?.fov ?? 0),
    profile: preset.profile, mask: preset.mask, lat: input.material === "lattice" ? 1 : 0,
    island: content ? -18 : input.material === "lattice" ? preset.island : 0, exposure: content?.exposure ?? preset.exposure,
    fogD: preset.fogD, bloom: (content?.bloom ?? preset.bloom)[input.material], horizon: content?.horizon ?? preset.horizon[input.material],
    runDim: content ? .5 : 1, dim: content ? .55 : 1, paperInk: content ? .12 : 1,
    pointGain: content ? .3 : 1, home: content ? 0 : 1,
  };
}
const approach = (value: number, target: number, amount: number) => Math.abs(value - target) < 1e-6 ? target : value + (target - value) * amount;
const clamp01 = (value: number) => Math.min(1, Math.max(0, value));
/** Below this a ring reads as gone and may move without a visible jump. */
const RING_GONE = .02;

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
    cry: inputs.phase === "preparing" ? FRONT_START : 0,
    thaw: 0,
    charge: inputs.phase === "preparing" ? 1 : 0,
    timeScale: 1,
    simTime: 0,
    ring: inputs.phase === "preparing" ? FRONT_START : 0,
    ringAmp: inputs.phase === "preparing" ? 1 : 0,
    ringGlow: 0,
    morph: { start: -1, dur: .001, toWord: false, fromWord: false, transit: 0 },
    terrainFlip: null,
    glyph: { ...IDLE_GLYPH_FRAME },
    intro: { ...IDLE_INTRO_FRAME },
    introDolly: 0,
    introTime: 0,
    introActive: false,
    settled: false,
    active: false,
  };
  // The director runs on a visual clock, not wall time. Phase timestamps are seeded on the
  // first step that observes the new phase, exactly like retreatAt already was (C8a/C8b).
  let clock: number | null = null;
  let preparationTarget = inputs.phase === "preparing" ? FRONT_START : 0;
  let prepAt: number | null = null;
  // Simulation time when the frontier started growing: the growth envelope runs on the
  // capped frame clock, so a stall at the click cannot swallow half of it in one frame.
  let prepSim: number | null = null;
  let runningAt: number | null = null;
  let startingAt: number | null = null;
  let flashAt: number | null = null, flashPending = false, ringPending = false;
  let runningFrom = 0;
  let ringAmpFrom = 0;
  let retreatAt: number | null = null, retreatFrom = 0, retreatStart = 0, retreatCharge = 0;
  // A lit ring left at the frontier by a cancelled launch: it fades out where it
  // is before the thaw edge lights up, instead of jumping to the island.
  let ringLeavingAt: number | null = null;
  let push = 0;
  /** The launch push belongs to the Home shot; a reading page keeps its quiet camera. */
  const launchPush = () => inputs.phase === "preparing" && inputs.page === "home" ? 1 : 0;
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
  let introMode: WorldIntroMode | null = null;
  // Visual-clock time of the intro's first landing. The light ring it sends out
  // runs on from here, past the end of the shot; only a composition change ends it.
  let wakeAt: number | null = null;
  let wakeFired = false;
  let introTime = 0;
  let introSeeded = false;
  let introSkipAt: number | null = null;
  // Set only while the caller's cold-start probes are not yet ready. It never
  // rewinds and never applies to the wall-clock finish.
  let introHoldAt: number | null = null;
  // A compressed finish replaces the visual-clock advance with a wall-clock one:
  // deadline/skip may arrive after less visual time than the timeline needs on a
  // slow frame, and it must never be cut off.
  let introFinishStartedAt: number | null = null;
  let introFinishFrom = 0;
  let introFinishTo = 0;
  let introFinishSpan = INTRO_FINISH_MS;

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

  function startGlyph(family: InstanceIconFamily, requestNow: number) {
    lastGlyphTriggerAt = requestNow;
    glyphSeq += 1;
    glyphFamily = family;
    glyphPhase = "gather";
    // The flight freezes with the visual clock. A request before the first
    // step seeds it with the caller's monotonic timestamp.
    glyphStartedAt = clock ?? requestNow;
    glyphInterruptAt = null;
    glyphInterruptGlow = 1;
    syncGlyphFrame(0);
  }

  function interruptGlyph() {
    const hadFlip = frame.terrainFlip !== null;
    frame.terrainFlip = null;
    if (glyphPhase === "idle" || glyphPhase === "interrupt") return hadFlip;
    if (frame.glyph.glow <= 0.001) {
      clearGlyph();
    } else {
      glyphInterruptGlow = frame.glyph.glow;
      glyphPhase = "interrupt";
      glyphInterruptAt = clock;
      syncGlyphFrame(0);
    }
    return true;
  }

  function applyDolly(eye: Vec3, at: Vec3, dolly: number): Vec3 {
    if (!dolly) return [...eye] as Vec3;
    return [0, 1, 2].map(index => at[index] + (eye[index] - at[index]) * (1 + dolly)) as Vec3;
  }

  /** The camera push belongs to the Home shot; a replay over a reading page keeps its camera. */
  function introCameraDolly(timeMs: number): number {
    if (introMode === null || inputs.page !== "home") return 0;
    return introDollyAt(timeMs, introMode);
  }

  function endIntro() {
    introMode = null;
    introTime = 0;
    introSeeded = false;
    introSkipAt = null;
    introHoldAt = null;
    introFinishStartedAt = null;
    introFinishFrom = 0;
    introFinishTo = 0;
    introFinishSpan = INTRO_FINISH_MS;
    frame.introActive = false;
    frame.introTime = 0;
    frame.intro = { ...IDLE_INTRO_FRAME };
    frame.introDolly = 0;
  }

  function beginIntro(mode: WorldIntroMode = "cold") {
    // A cold start belongs to the idle Home lattice. A replay is explicit and may
    // run over Settings or the tour (the old replay contract), so only cold is
    // restricted to Home; every other moving surface rejects both.
    if (inputs.phase !== "idle" || inputs.material !== "lattice" || inputs.scenic) return;
    if (mode === "cold" && inputs.page !== "home") return;
    interruptGlyph();
    introMode = mode;
    wakeAt = null;
    wakeFired = false;
    introTime = 0;
    introSeeded = false;
    introSkipAt = null;
    introHoldAt = null;
    introFinishStartedAt = null;
    introFinishFrom = 0;
    introFinishTo = 0;
    introFinishSpan = INTRO_FINISH_MS;
    frame.introActive = true;
    frame.introTime = 0;
    frame.intro = { active: true, mode, timeMs: 0, sweep: 0, fall: 0, skip: 0 };
    frame.introDolly = introCameraDolly(0);
  }

  function beginIntroFinish(now: number, toMs: number, spanMs = INTRO_FINISH_MS): boolean {
    if (!introMode || introFinishStartedAt !== null) return false;
    introFinishFrom = introTime;
    introFinishTo = Math.max(introTime, Number.isFinite(toMs) ? toMs : introTime);
    introFinishStartedAt = Number.isFinite(now) ? now : clock ?? 0;
    introFinishSpan = Math.max(1, Number.isFinite(spanMs) ? spanMs : INTRO_FINISH_MS);
    introSkipAt = null;
    introHoldAt = null;
    return true;
  }

  function skipIntro() {
    if (!introMode) return;
    introSkipAt = introTime;
  }

  function snapshot(): WorldFrame {
    return { ...frame, eye: [...frame.eye], at: [...frame.at], morph: { ...frame.morph }, glyph: { ...frame.glyph }, intro: { ...frame.intro } };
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
    triggerInstanceSwitch(family, direction) {
      if (inputs.page !== "home" || inputs.phase !== "idle" || inputs.scenic || introMode !== null) return false;
      interruptGlyph();
      frame.terrainFlip = { family, direction, elapsedMs: 0 };
      return true;
    },
    triggerGlyph(family, now) {
      if (inputs.page !== "home" || inputs.phase !== "idle" || inputs.material !== "lattice" || inputs.scenic || frame.terrainFlip) return false;
      const requestNow = now !== undefined && Number.isFinite(now) ? Math.max(clock ?? now, now) : (clock ?? 0);
      if (requestNow - lastGlyphTriggerAt < GLYPH_TIMING.cooldownMs) return false;
      startGlyph(family, requestNow);
      return true;
    },
    interruptGlyph,
    snap() {
      endIntro();
      frame.terrainFlip = null;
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
      push = launchPush();
      frame.eye = cameraEye.map((value, index) => value + (cameraAt[index] - value) * push * .09 * (index === 1 ? .4 : 1)) as Vec3;
      frame.at = [...cameraAt];
      if (inputs.phase === "preparing") {
        // The static tier and an initial preparing state resolve immediately to the island
        // frontier, including when the total is unknown.
        const reached = inputs.fraction !== null && Number.isFinite(inputs.fraction)
          ? progressRadius(inputs.fraction, frontMax) : FRONT_START;
        preparationTarget = Math.max(preparationTarget, FRONT_START, reached);
        frame.front = preparationTarget; frame.cry = preparationTarget;
      } else { frame.front = inputs.phase === "running" ? frontMax : 0; frame.cry = frame.front; }
      frame.thaw = 0;
      if (inputs.phase === "idle") { retreatAt = clock; retreatFrom = 0; retreatStart = 0; retreatCharge = 0; }
      ringLeavingAt = null;
      prepAt = inputs.phase === "preparing" ? clock : null;
      prepSim = null;
      runningAt = inputs.phase === "running" ? clock : null;
      runningFrom = frame.front;
      ringPending = false;
      startingAt = null;
      frame.frontMax = frontMax;
      frame.ring = inputs.phase === "preparing" ? frame.front : 0;
      frame.ringAmp = inputs.phase === "preparing" ? 1 : 0;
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
      // A page, scene, material, phase or scenic change always ends the intro: the
      // wordmark belongs to the untouched idle Home, not to a world already moving.
      if (compositionChanged || next.phase !== "idle" || next.scenic) { endIntro(); wakeAt = null; }
      if (next.phase === "idle" && inputs.phase !== "idle") {
        retreatAt = null;
        retreatFrom = frame.cry;
        retreatStart = Math.max(0, Math.min(retreatFrom, frame.island));
        retreatCharge = Math.max(0, Math.min(1, frame.charge));
        frame.thaw = retreatFrom > 0 ? retreatStart : 0;
        // Keep the current amplitude: a settled running ring is at 0, so the thaw
        // edge lights up over the first frames instead of popping on at the commit.
        // A ring still lit away from the thaw edge fades out where it is first.
        ringLeavingAt = retreatFrom > 0 && frame.ringAmp > RING_GONE && Math.abs(frame.ring - frame.thaw) > 1e-3
          ? frame.ring : null;
        if (retreatFrom > 0 && ringLeavingAt === null) frame.ring = frame.thaw;
      } else if (next.phase !== "idle") {
        retreatAt = null;
        retreatFrom = 0;
        retreatStart = 0;
        retreatCharge = 0;
        ringLeavingAt = null;
        frame.thaw = 0;
      }
      if (next.phase === "preparing" && inputs.phase !== "preparing") {
        // The frontier grows from where the world stands (0 from idle) over frontGrowMs;
        // the minimum is the home island, so the ring never contracts into the feet
        // while the total is still unknown.
        prepAt = null;
        prepSim = null;
        preparationTarget = Math.max(frame.front, FRONT_START);
        startingAt = null;
        frame.thaw = 0;
        if (inputs.phase === "idle") frame.charge = 0;
        frame.ring = frame.front;
      } else if (next.phase !== "preparing") {
        preparationTarget = 0;
        prepAt = null;
        prepSim = null;
        startingAt = null;
      }
      if (next.phase === "running" && inputs.phase !== "running") {
        // runningAt, the flash and the ring hold are all seeded on the first step after
        // the commit, on the same visual frame as the rest of the transition.
        runningAt = null;
        runningFrom = frame.front;
        frame.thaw = 0;
        frame.ring = frame.front;
        ringPending = inputs.phase === "preparing" && next.page === "home";
        ringAmpFrom = ringPending ? frame.ringAmp : 0;
        if (ringPending) {
          flashPending = true;
        } else {
          frame.ringAmp = 0;
          flashAt = null; flashPending = false; frame.flash = 0;
        }
      } else if (next.phase !== "running") { runningAt = null; ringPending = false; }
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
      if (compositionChanged || next.phase !== "idle" || next.page !== "home" || next.scenic) interruptGlyph();
      if (next.material !== "lattice") clearGlyph();
      inputs = { ...next };
      frame.page = inputs.page;
    },
    beginIntro,
    replayIntro() { beginIntro("replay"); },
    skipIntro,
    holdIntroAt(ms) {
      introHoldAt = ms !== null && Number.isFinite(ms) ? Math.max(0, ms) : null;
    },
    beginIntroFinish,
    endIntro,
    noteInteraction(now) {
      if (inputs.phase === "running") return;
      lastInteraction = clock ?? (Number.isFinite(now) ? now : 0);
    },
    step(dtSeconds, now) {
      const dt = Number.isFinite(dtSeconds) ? Math.max(0, Math.min(.05, dtSeconds)) : 0;
      const visualDt = Math.min(dt, VISUAL_STEP_SECONDS);
      if (clock === null) clock = Number.isFinite(now) ? Math.max(0, now) : 0;
      else clock += visualDt * 1000;
      if (flashPending) { flashAt = clock; flashPending = false; }
      // L-21: the intro normally advances on the same capped visual clock as every
      // world scalar. The first step after beginIntro only seeds it (0 ms), so a late
      // frame does not swallow the dim wordmark. A deadline/skip switches the intro
      // to the compressed wall-clock finish so it cannot be cut off.
      if (introMode !== null) {
        if (introFinishStartedAt !== null) {
          const finishNow = Number.isFinite(now) ? now : introFinishStartedAt + introFinishSpan;
          const progress = clamp01((finishNow - introFinishStartedAt) / Math.max(1, introFinishSpan));
          introTime = compressedIntroTime(introFinishFrom, introFinishTo, progress);
          introSeeded = true;
        } else if (introSeeded) {
          const next = introTime + visualDt * 1000;
          introTime = introHoldAt !== null && introTime <= introHoldAt && next > introHoldAt
            ? introHoldAt
            : next;
        } else introSeeded = true;
        const skip = introSkipAt === null ? 0 : clamp01((introTime - introSkipAt) / Math.max(1, MOTION.intro.skipMs));
        frame.introTime = introTime;
        frame.introActive = true;
        frame.intro = {
          active: true,
          mode: introMode,
          timeMs: introTime,
          sweep: clamp01((introTime - MOTION.intro.restMs) / Math.max(1, MOTION.intro.gatherStaggerMs + MOTION.intro.gatherDotMs)),
          fall: clamp01((introTime - MOTION.intro.leaveStartMs) / Math.max(1, MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs)),
          skip,
        };
        // The push is a pure function of the intro clock: a stall holds the shot,
        // and it reaches exactly 0 (the Home pose) at rest, so nothing snaps after it.
        frame.introDolly = introCameraDolly(introTime);
      }
      const flashElapsed = flashAt === null ? Infinity : clock - flashAt;
      frame.flash = flashElapsed < MOTION.overture.maxMs - 1e-6
        ? MOTION.overture.flashStrength * smoothstep(0, MOTION.world.flashAttackMs, flashElapsed)
          * Math.exp(-Math.max(0, flashElapsed - MOTION.world.flashAttackMs) / MOTION.overture.decayMs)
        : 0;
      if (pendingComposition) { compositionAt = clock; pendingComposition = false; }
      const target = sceneValues(inputs);
      if (inputs.phase === "running") { target.exposure = .3; target.bloom = .1; target.runDim = .3; }
      // One settle vocabulary for every scalar on the visual clock, so a stall or a paused
      // stretch never fast-forwards the world (C8b).
      const amount = 1 - Math.exp(-visualDt * MOTION.world.settleRate);
      for (const key of scalarKeys) frame[key] = approach(frame[key], target[key], amount);
      const baseEye = applyDolly(target.eye, target.at, cameraDolly);
      const orbiting = Boolean(inputs.scenic) && inputs.phase === "idle" && inputs.page === "home";
      const goalEye = orbiting ? applyScenicOrbit(baseEye, target.at, frame.simTime + dt) : baseEye;
      for (let index = 0; index < 3; index++) {
        eyeSprings[index].goal = goalEye[index]; atSprings[index].goal = target.at[index];
        advanceSpring(eyeSprings[index], visualDt, MOTION.camera); advanceSpring(atSprings[index], visualDt, MOTION.camera);
        cameraEye[index] = eyeSprings[index].position; cameraAt[index] = atSprings[index].position;
      }
      push = approach(push, launchPush(), 1 - Math.exp(-visualDt * 1.3));
      frame.eye = cameraEye.map((value, index) => value + (cameraAt[index] - value) * push * .09 * (index === 1 ? .4 : 1)) as Vec3;
      frame.at = [...cameraAt];
      frame.timeScale = approach(frame.timeScale, inputs.phase === "running" ? .12 : 1, amount);
      frame.simTime += dt;
      frame.frontMax = frontMax;
      if (inputs.phase === "preparing") {
        prepAt ??= clock;
        prepSim ??= frame.simTime;
        const fraction = inputs.fraction;
        let reached: number;
        if (inputs.starting) reached = frontMax;
        else if (fraction !== null && Number.isFinite(fraction)) reached = progressRadius(fraction, frontMax);
        else reached = Math.min(progressRadius(.15, frontMax), preparationTarget + (frontMax - FRONT_START) * .02 * visualDt);
        preparationTarget = Math.max(preparationTarget, reached);
        const growElapsed = Math.max(0, (frame.simTime - prepSim) * 1000);
        const growing = growElapsed < MOTION.world.frontGrowMs - 1e-6;
        // The envelope is applied after the approach, so the frontier really reaches FRONT_START
        // on frontGrowMs. It eases in and out: the front-loaded ease-out put half the island
        // down in the first frames and read as a pop.
        const envelope = FRONT_START * easeInOut(Math.min(1, growElapsed / MOTION.world.frontGrowMs));
        const approachTarget = growing ? Math.max(frame.front, Math.min(preparationTarget, envelope)) : preparationTarget;
        frame.front = advanceFront(frame.front, approachTarget, visualDt, frontMax);
        if (growing) frame.front = Math.max(frame.front, envelope);
        frame.cry = Math.max(frame.cry, frame.front);
        frame.thaw = 0;
        frame.ring = frame.front;
        frame.ringAmp = approach(frame.ringAmp, 1, 1 - Math.exp(-visualDt * 8));
        if (inputs.starting) {
          startingAt ??= clock;
          const period = Math.max(1, MOTION.world.startingBreathMs);
          const cycle = (Math.max(0, clock - startingAt) % period) / period;
          const rising = cycle <= .5;
          const eased = easeInOut(rising ? cycle * 2 : (cycle - .5) * 2);
          frame.charge = rising ? 1 - .45 * eased : .55 + .45 * eased;
        } else {
          startingAt = null;
          frame.charge = Math.min(1, frame.charge + visualDt * 2);
        }
      } else if (inputs.phase === "running") {
        runningAt ??= clock;
        const elapsed = Math.max(0, clock - runningAt);
        frame.front = advanceFront(frame.front, frontMax, visualDt, frontMax);
        frame.cry = Math.max(frame.cry, frame.front);
        frame.thaw = 0;
        // A launched world holds the lit band at the frontier it reached and lets it dissolve
        // with the flash; a direct or already-running world has no ring at all.
        frame.ring = ringPending ? runningFrom : 0;
        frame.ringAmp = ringPending ? ringAmpFrom * (1 - smoothstep(0, MOTION.overture.decayMs, elapsed)) : 0;
        frame.charge = Math.max(0, frame.charge - visualDt * .5);
      } else {
        if (retreatFrom > 0) {
          retreatAt ??= clock;
          const duration = Math.max(MOTION.world.thawMinMs, MOTION.world.thawMs * (retreatFrom / Math.max(1, frontMax)));
          const p = (clock - retreatAt) >= duration - 1e-6 ? 1 : Math.max(0, (clock - retreatAt) / duration);
          if (p >= 1) {
            retreatFrom = 0;
            retreatCharge = 0;
            ringLeavingAt = null;
            frame.cry = 0;
            frame.thaw = 0;
            frame.front = 0;
            frame.ring = 0;
            frame.ringAmp = 0;
            frame.charge = 0;
          } else {
            // The ring rides the thaw edge and fades with the same eased p, so the melt has a
            // lit edge in both themes and neither the band nor the charge cuts at the end.
            const eased = easeInOut(p);
            frame.cry = retreatFrom;
            frame.thaw = retreatStart + (retreatFrom - retreatStart) * eased;
            if (ringLeavingAt !== null) {
              frame.ring = ringLeavingAt;
              frame.ringAmp = approach(frame.ringAmp, 0, 1 - Math.exp(-visualDt * 20));
              if (frame.ringAmp <= RING_GONE) { ringLeavingAt = null; frame.ringAmp = 0; frame.ring = frame.thaw; }
            } else {
              frame.ring = frame.thaw;
              // The edge lights up over the first ~100 ms when the exit starts from a settled
              // running ring, then rides the thaw down with the same eased p.
              frame.ringAmp = approach(frame.ringAmp, 1 - eased, 1 - Math.exp(-visualDt * 12));
            }
            frame.charge = retreatCharge * (1 - eased);
          }
        } else {
          retreatCharge = 0;
          ringLeavingAt = null;
          frame.cry = 0;
          frame.thaw = 0;
          frame.front = 0;
          frame.ring = 0;
          frame.ringAmp = 0;
          frame.charge = 0;
        }
      }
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
      // The flip owns the one pending family. A later pick replaces it even
      // during the standalone glyph cooldown, and interruption drops it.
      const flip = frame.terrainFlip;
      if (flip) {
        const elapsedMs = flip.elapsedMs + visualDt * 1000;
        if (elapsedMs >= TERRAIN_FLIP_MS - 1e-6) {
          frame.terrainFlip = null;
          if (inputs.material === "lattice") startGlyph(flip.family, Number.isFinite(now) ? now : clock);
        } else {
          frame.terrainFlip = { ...flip, elapsedMs };
        }
      }
      if (introMode !== null && !wakeFired && introTime >= INTRO_WAKE_START_MS && inputs.page === "home") {
        wakeFired = true;
        wakeAt = clock - Math.min(introTime - INTRO_WAKE_START_MS, 34);
      }
      if (wakeAt !== null) {
        // The landing's light ring: the launch frontier's own band and swell, rolled
        // out of the island across the visible ground. The swell (which lifts the
        // particles regardless of the band's strength) stops while the band fades.
        const wake = inputs.phase === "idle" ? introWakeRing(clock - wakeAt) : { radius: 0, amp: 0 };
        frame.ring = wake.amp > .05 ? Math.max(.001, wake.radius * frontMax) : 0;
        frame.ringAmp = wake.amp;
        frame.ringGlow = wake.amp > 0 ? 1 : 0;
        if (!(wake.amp > 0) && clock - wakeAt > 0) wakeAt = null;
      } else frame.ringGlow = 0;
      frame.settled = inputs.phase === "running" && frame.front === frontMax &&
        Math.abs(frame.exposure - .3) < .001 && Math.abs(frame.bloom - .1) < .001 && Math.abs(frame.runDim - .3) < .001 &&
        Math.abs(frame.timeScale - .12) < .001 && frame.charge === 0 && frame.flash === 0 && frame.ringAmp === 0;
      // The transition is still moving while any settle scalar or the camera push approaches
      // its target; wake/frame activity must not end before the world has landed.
      const scalarSettling = scalarKeys.some(key => Math.abs(frame[key] - target[key]) > .001)
        || Math.abs(frame.timeScale - (inputs.phase === "running" ? .12 : 1)) > .001
        || Math.abs(push - launchPush()) > .001;
      // A running world calms to a slower pace, but it keeps moving: the frame stays
      // active so the scene never settles into a still picture while someone watches it.
      frame.active = introMode !== null ||
        inputs.phase === "running" ||
        (orbiting ||
        scalarSettling ||
        frame.terrainFlip !== null || frame.glyph.active ||
        frame.cry > 0 ||
        frame.ringAmp > 0 || frame.charge > 0 ||
        eyeSprings.some(isMoving) || atSprings.some(isMoving) ||
        clock - compositionAt < 2000 || clock - lastInteraction < 1000);
      return snapshot();
    },
  };
}
