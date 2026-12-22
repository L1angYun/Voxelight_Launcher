// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import type { Vec3 } from "./camera";

export type LaunchMoment = "gate" | "handoff" | "cancel" | "return";

/** Home decides what happens on the island; the world renderer stages it. */
export interface LaunchCue {
  moment: LaunchMoment;
  /** One gate block in CSS pixels, so the gate keeps its size beside the character. */
  cell: number;
  /** The light needs this long to travel from the last launch step to the island. */
  delayMs: number;
}

let currentCue: LaunchCue | null = null;
export const launchCue = () => currentCue;
export function setLaunchCue(cue: LaunchCue | null) { currentCue = cue; }
/** What is left of the arch in seconds, null while no gate is going up. */
let gateLeft: number | null = null;
/** How long a handoff that arrives now still needs to finish the arch, for the sound that opens it. */
export const gateOpensInMs = () => (gateLeft ?? T.travel + T.lit) * 1000 / MOTION.stage.hurry;

const seconds = (ms: number) => ms / 1000;
const T = {
  row: seconds(MOTION.stage.rowMs), close: seconds(MOTION.stage.closeMs), travel: seconds(MOTION.stage.travelMs),
  lit: seconds(MOTION.stage.litMs), release: seconds(MOTION.stage.releaseMs), fall: seconds(MOTION.stage.fallMs),
  spark: seconds(MOTION.stage.sparkMs), fire: seconds(MOTION.stage.fireMs), douse: seconds(MOTION.stage.douseMs),
};

/**
 * The clocks behind the gate and the campfire. Every exit starts from the
 * blocks' current places: a cancelled gate falls, a handed-off gate finishes
 * building first, and a fire that is no longer wanted burns down.
 */
export class LaunchStage {
  /** Seconds since the first block landed. Blocks are already on their way before zero. */
  build = -T.travel;
  release = -1;
  fall = -1;
  fire = -1;
  douse = -1;
  time = 0;
  cell = 0;
  private wait = 0;
  private gate = false;
  /** The moment that already played to its end, so a cue that stays set never repeats it. */
  private spent: LaunchMoment | null = null;

  get gateVisible() { return this.gate && this.build > -T.travel; }
  get fireVisible() { return this.fire >= 0; }
  get active() { return this.gate || this.fire >= 0; }
  /** How brightly the stage lights the island, 0 to 1. */
  get gateLight() {
    if (!this.gateVisible) return 0;
    const rise = Math.min(1, Math.max(0, (this.build - T.close) / (T.lit - T.close)));
    if (this.fall >= 0) return rise * Math.max(0, 1 - this.fall / (T.fall * .5));
    if (this.release < 0) return rise;
    const flare = Math.min(1, this.release / .25);
    return (1 + .8 * flare) * Math.max(0, 1 - Math.max(0, this.release - .25) / (T.release - .45));
  }
  get fireLight() {
    if (this.fire < 0) return 0;
    const rise = Math.min(1, Math.max(0, (this.fire - T.spark) / .4));
    const flicker = .88 + .08 * Math.sin(this.time * 11.3) + .04 * Math.sin(this.time * 23.7 + 1);
    return rise * flicker * (this.douse < 0 ? 1 : Math.max(0, 1 - this.douse / (T.douse * .7)));
  }

  reset() {
    this.build = -T.travel;
    this.release = this.fall = this.fire = this.douse = -1;
    this.wait = 0;
    this.gate = false;
    this.spent = null;
    gateLeft = null;
  }

  step(cue: LaunchCue | null, elapsed: number, animated: boolean) {
    if (!animated) { this.reset(); return; }
    const dt = Math.max(0, Math.min(.05, elapsed));
    const moment = cue?.moment ?? null;
    const opening = moment === "gate" || moment === "handoff";
    if (cue) this.cell = cue.cell;
    if (moment !== this.spent) this.spent = null;

    if (opening && !this.gate && !this.spent) {
      this.gate = true;
      this.build = -T.travel;
      this.release = this.fall = -1;
      this.wait = seconds(cue!.delayMs);
    }
    if (this.gate) {
      // A quick handoff may arrive before the keystone. Finish the gate faster
      // instead of opening an arch that is not there yet.
      const rate = moment === "handoff" ? MOTION.stage.hurry : 1;
      if (this.wait > 0) this.wait = Math.max(0, this.wait - dt * rate);
      else if (this.fall < 0) this.build += dt * (this.build < T.lit ? rate : 1);
      if (this.release >= 0) this.release += dt;
      // A launch can end a moment before its game is known. Catch the blocks
      // then, or a new try would wait for this arch to fall first.
      else if (this.fall >= 0) { this.fall += opening ? -3 * dt : dt; if (this.fall < 0) this.fall = -1; }
      else if (moment === "handoff" && this.build >= T.lit) this.release = 0;
      else if (!opening) this.fall = 0;
      if (this.release > T.release || this.fall > T.fall || (this.fall >= 0 && this.build <= -T.travel)) {
        this.gate = false;
        if (this.release >= 0) this.spent = moment;
      }
    }

    gateLeft = this.gate && this.release < 0 ? this.wait + Math.max(0, T.lit - this.build) : null;

    if (moment === "return" && this.fire < 0 && !this.spent) { this.fire = 0; this.douse = -1; }
    if (this.fire >= 0) {
      this.fire += dt;
      if (this.douse >= 0) this.douse += dt;
      else if (moment !== "return" || this.fire > T.fire) this.douse = 0;
      if (this.douse > T.douse) {
        this.fire = this.douse = -1;
        this.spent = moment;
      }
    }
    if (this.active) this.time += dt;
  }
}

/** Where the gate and the campfire stand, in blocks from the character's feet. */
export const STAGE_GATE: Vec3 = [0, 0, -2.6];
export const STAGE_CAMP: Vec3 = [4, 0, 1.2];
/** A Minecraft campfire is a full block: about half as tall as the character. */
const CAMP_SCALE = 1.9;
export const STAGE_FIRE: Vec3 = [1, .47, .16];

const STONE = 0, DOT = 1, LOG = 2, FLAME = 3, SPARK = 4;
export const STAGE_FLOATS = 12;

/**
 * One instance per voxel. Slot: centre in blocks (the opening is centred on
 * x = 0, y = 0 is the ground) and landing time. Trait: kind, position along
 * the arch from the foot to the keystone, two seeds. Shape: offset inside the
 * parent block, or the size of a log, and which edges face the opening.
 */
export function stageInstances(): Float32Array {
  const out: number[] = [];
  // A small fixed generator: the same gate on every launch, no visible pattern.
  let state = 7;
  const random = () => { state = (state * 16807) % 2147483647; return state / 2147483647; };
  const push = (slot: number[], trait: number[], shape: number[]) => out.push(...slot, ...trait, ...shape);

  // Edges: 1 faces the opening sideways, 2 from above, 3 both, 4 only the inner corner.
  const half: { x: number; y: number; z?: number; land: number; edge: number }[] = [];
  for (let row = 0; row < 9; row++) half.push({ x: 4.5, y: row + .5, land: row * T.row, edge: row < 8 ? 1 : 4 });
  half.push({ x: 3.5, y: 8.5, land: T.close - .08, edge: 3 });
  half.push({ x: 3.5, y: 9.5, land: T.close - .06, edge: 4 });
  half.push({ x: 2.5, y: 9.5, land: T.close - .04, edge: 2 });
  half.push({ x: 1.5, y: 9.5, land: T.close - .02, edge: 2 });
  half.push({ x: .5, y: 9.5, land: T.close, edge: 2 });
  // Footings. The lower ones stay in the ground where the island dips.
  half.push({ x: 5.5, y: .5, land: .05, edge: 0 });
  half.push({ x: 4.5, y: .5, z: 1, land: .05, edge: 0 });
  half.push({ x: 4.5, y: -.5, land: 0, edge: 0 }, { x: 4.5, y: -1.5, land: 0, edge: 0 });
  half.push({ x: 5.5, y: -.5, land: 0, edge: 0 }, { x: 4.5, y: -.5, z: 1, land: 0, edge: 0 });
  for (const side of [-1, 1]) for (const block of half) {
    const land = block.land + (side > 0 && block.land < T.close - .1 ? .035 : 0);
    const arc = Math.min(1, (block.y + Math.max(0, 4.5 - block.x)) / 14);
    for (const dx of [-.25, .25]) for (const dy of [-.25, .25]) for (const dz of [-.25, .25]) {
      push([block.x * side + dx, block.y + dy, (block.z ?? 0) + dz, land], [STONE, arc, random(), random()],
        [dx, dy, dz, block.edge * side]);
    }
  }
  for (let y = .25; y < 9; y += .5) for (let x = -3.75; x < 4; x += .5) {
    if (y > 8 && Math.abs(x) > 3) continue;
    push([x, y, 0, T.close + .05 * Math.hypot(x, y - 4.5)], [DOT, 0, random(), random()], [0, 0, 0, 0]);
  }
  // The campfire has its own origin beside the character.
  push([0, .16, 0, 0], [LOG, .6, 0, 0], [1.5, .3, .3, 0]);
  push([0, .2, .05, .04], [LOG, -.75, 0, 0], [1.4, .3, .3, 0]);
  push([-.05, .34, .1, .08], [LOG, 1.35, 0, 0], [1.75, .28, .28, 0]);
  for (let index = 0; index < 7; index++) {
    const angle = index / 7 * Math.PI * 2 + .3;
    push([Math.cos(angle) * 1.02, .1, Math.sin(angle) * .92, .02 * index], [LOG, angle, 1, random()], [.34, .3, .3, 0]);
  }
  for (let index = 0; index < 34; index++) push([0, 0, 0, 0], [FLAME, index / 34, random(), random()], [0, 0, 0, 0]);
  for (let index = 0; index < 14; index++) push([0, 0, 0, 0], [SPARK, index / 14, random(), random()], [0, 0, 0, 0]);
  return new Float32Array(out);
}

const float = (value: number) => (Number.isInteger(value) ? value.toFixed(1) : String(value));

export const STAGE_VERTEX = `#version 300 es
precision highp float;
layout(location=0) in vec3 aPos;
layout(location=1) in vec3 aNor;
layout(location=2) in vec4 aSlot;
layout(location=3) in vec4 aTrait;
layout(location=4) in vec4 aShape;
uniform mat4 uVP;
uniform vec3 uSeat, uCamp;
uniform float uCell, uBuild, uRelease, uFall, uFire, uDouse, uTime, uN, uSpan;
uniform vec2 uOffset;
uniform sampler2D uField;
out vec3 vN, vBlock, vFace;
out vec4 vTone;
flat out float vKind;
const float TAU = 6.2831853;
mat2 turn(float a) { float c = cos(a), s = sin(a); return mat2(c, s, -s, c); }
// The terraces drift slowly. The logs rest on the highest one under them, and
// each stone on its own.
float ground(vec2 xz, float reach) {
  float top = 0.;
  for (int i = 0; i < 9; i++) {
    vec2 at = xz + vec2(float(i % 3) - 1., float(i / 3) - 1.) * reach;
    vec4 f = texelFetch(uField, ivec2(((at - uOffset) / uSpan + .5) * uN), 0);
    top = max(top, (f.r * 65280. + f.g * 255.) * (40. / 65535.));
  }
  return top;
}
float ease(float t) { t = 1. - clamp(t, 0., 1.); return 1. - t * t * t; }
void main() {
  float kind = aTrait.x, seed = aTrait.z, seed2 = aTrait.w;
  vec3 local = aPos, at = aSlot.xyz, normal = aNor;
  float size = 0., glow = 0., hot = 0., arc = aTrait.y;
  vKind = kind; vFace = aNor; vBlock = vec3(9.);
  bool gate = kind < 1.5;
  if (gate) {
    // Leaving: the flare crosses the arch first, then the top lets go before the feet.
    float leave = uRelease < 0. ? 0.
      : clamp((uRelease - .25 - .42 * (1. - at.y / 10.) - .12 * seed) / .85, 0., 1.);
    float drop = uFall < 0. ? 0. : clamp((uFall - .14 * seed) / ${float(T.fall - .14)}, 0., 1.);
    if (kind < .5) {
      float p = clamp((uBuild - aSlot.w) / ${float(T.travel)} + 1., 0., 1.);
      float e = ease(p);
      // Dust gathers from the island around each foot and climbs into its slot.
      float side = sign(at.x);
      vec3 from = vec3(at.x + side * (seed * 3.4 - .8), .1, at.z + (seed2 - .5) * 5.);
      at = mix(from, at, vec3(e, p * p * (3. - 2. * p), e));
      size = p <= 0. ? 0. : .502 * mix(.24, 1., smoothstep(.35, 1., p)) * smoothstep(0., .18, p);
      float spin = (1. - e) * (3. + 4. * seed);
      local.xz = turn(spin) * local.xz; normal.xz = turn(spin) * normal.xz;
      local.xy = turn(spin * .6) * local.xy; normal.xy = turn(spin * .6) * normal.xy;
      vBlock = aShape.xyz + aPos * .5;
      float since = uBuild - aSlot.w;
      // A landing block flashes. The keystone then lights both sides down to the ground.
      glow = step(0., since) * (.22 + .8 * exp(-7. * since));
      float lit = smoothstep(0., .16, uBuild - ${float(T.close)} - (1. - arc) * .34);
      float head = fract(uTime / 2.6) * 1.5;
      glow = max(glow, lit * (.62 + .5 * exp(-pow((arc - head) * 6., 2.))));
      hot = lit * exp(-pow((arc - head) * 9., 2.)) + .6 * exp(-9. * abs(uBuild - ${float(T.close)} - (1. - arc) * .34));
    } else {
      float on = smoothstep(0., .22, uBuild - aSlot.w);
      float far = length((at.xy - vec2(0., 4.5)) * vec2(1.2, 1.));
      float wave = .5 + .5 * sin(far * 1.45 - uTime * 3.4 + .6 * sin(uTime * .7 + at.y * .5));
      wave *= wave * wave;
      at.z += .42 * sin(at.x * .9 + uTime * 1.3) * cos(at.y * .55 - uTime * .9);
      size = on * (.075 + .15 * wave);
      glow = .32 + .75 * wave;
    }
    if (uRelease >= 0.) {
      float reach = length(at.xy - vec2(0., 4.5));
      float flare = exp(-pow((reach - uRelease * 17.) / 2.2, 2.)) + .36 * smoothstep(0., .25, uRelease);
      flare *= 1. - .75 * leave;
      glow += flare * .56; hot = max(hot, flare * .34);
      if (kind > .5) size += .14 * flare * step(.001, size);
      float up = leave * leave;
      at.xz = turn(up * (.5 + 1.1 * seed) * (seed2 > .5 ? 1. : -1.)) * at.xz * (1. + .35 * up * seed);
      at.y += (6. + 5. * seed) * up + .8 * leave;
      at.x += .5 * sin(leave * TAU * .5 + seed * TAU) * leave;
      float twist = leave * (2. + 5. * seed2);
      local.xy = turn(twist) * local.xy; normal.xy = turn(twist) * normal.xy;
      size *= mix(1., .3, smoothstep(0., .3, leave)) * (1. - smoothstep(.45, 1., leave));
      glow += .5 * smoothstep(0., .2, leave);
    }
    if (drop > 0.) {
      at.y = mix(at.y, min(at.y, .1), drop * drop);
      at.xz += (vec2(seed, seed2) - .5) * 2.2 * drop;
      local.xy = turn(drop * 4. * (seed - .5)) * local.xy;
      size *= 1. - smoothstep(.5, 1., drop);
      glow *= 1. - smoothstep(0., .5, drop);
    }
    // A quarter turn's fraction shows the depth of the arch.
    local *= size;
    vec2 yaw = vec2(.26, 0.);
    at.xz = turn(yaw.x) * at.xz; local.xz = turn(yaw.x) * local.xz; normal.xz = turn(yaw.x) * normal.xz;
    at += uSeat; // seat is already in blocks
  } else {
    float out_ = uDouse < 0. ? 0. : uDouse / ${float(T.douse)};
    float lit = smoothstep(${float(T.spark)}, ${float(T.spark + .45)}, uFire) * (1. - smoothstep(0., .6, out_));
    if (uFire < 0.) size = 0.;
    else if (kind < 2.5) {
      float in_ = ease((uFire - .1 - aSlot.w) / .28);
      float a = aTrait.y;
      local *= aShape.xyz * in_ * (1. - smoothstep(.55, 1., out_));
      size = 1.;
      if (seed < .5) { local.xy = turn(.16 * sign(a)) * local.xy; normal.xy = turn(.16 * sign(a)) * normal.xy; }
      local.xz = turn(a) * local.xz; normal.xz = turn(a) * normal.xz;
      at.y -= .4 * smoothstep(.55, 1., out_);
      // Embers stay in the wood after the flames are gone.
      glow = seed < .5 ? (.35 + .2 * sin(uTime * 3. + a * 4.)) * smoothstep(${float(T.spark)}, 1.4, uFire) : 0.;
    } else if (kind < 3.5) {
      float life = fract(uTime * (.9 + .5 * seed) + arc * 7.);
      float angle = seed * TAU + uTime * .6;
      float spread = .42 * (1. - life) * sqrt(seed2);
      at = vec3(cos(angle) * spread + .1 * sin(uTime * 5. + seed * 9.) * life, .28 + life * (1.15 + 1.05 * (1. - seed2)), sin(angle) * spread);
      size = (.46 - .34 * life) * smoothstep(0., .14, life) * (1. - smoothstep(.72, 1., life)) * lit;
      local.xz = turn(angle) * local.xz; normal.xz = turn(angle) * normal.xz;
      glow = 1. - life; hot = (1. - life) * (1. - seed2 * .7);
      local *= size; size = 1.;
    } else {
      float opening = 1. - smoothstep(${float(T.spark * .9)}, ${float(T.spark)}, uFire);
      float p = clamp((uFire - arc * .16) / ${float(T.spark - .16)}, 0., 1.);
      float life = fract(uTime * (.22 + .2 * seed) + arc);
      vec3 falling = vec3((seed - .5) * 5. * (1. - p), 5.5 * (1. - p * p) + .2, (seed2 - .5) * 3. * (1. - p));
      vec3 rising = vec3(.5 * sin(life * 5. + seed * TAU) * life + (seed - .5) * .5, .6 + life * 4.2, (seed2 - .5) * (.4 + life));
      at = mix(rising, falling, opening);
      size = mix(.1 * smoothstep(0., .1, life) * (1. - smoothstep(.5, 1., life)) * lit, .15 * smoothstep(0., .2, p), opening);
      if (opening < 1. && opening > 0.) size *= abs(opening - .5) * 2.;
      glow = mix(1. - life * .7, 1., opening); hot = glow * .6;
      local *= size; size = 1.;
    }
    local *= size * ${CAMP_SCALE};
    at *= ${CAMP_SCALE};
    bool stone = kind < 2.5 && seed > .5;
    vec2 rest = uCamp.xz + (stone ? at.xz : vec2(0.));
    at += vec3(uCamp.x, ground(rest * uCell, (stone ? .3 : 1.3) * uCell) / uCell, uCamp.z);
  }
  vN = normal;
  vTone = vec4(glow, hot, gate ? aShape.w : seed, size);
  gl_Position = size <= 0. ? vec4(2., 2., 2., 1.) : uVP * vec4((at + local) * uCell, 1.);
}`;

export const STAGE_FRAGMENT = `#version 300 es
precision highp float;
in vec3 vN, vBlock, vFace;
in vec4 vTone;
flat in float vKind;
out vec4 o;
uniform vec3 uAccent, uPoint, uInk, uWarm, uCold, uSun;
uniform float uLight, uExposure, uPaperInk;
void main() {
  float glow = vTone.x, hot = clamp(vTone.y, 0., 1.);
  vec3 n = normalize(vN);
  float sun = max(dot(n, uSun), 0.);
  vec3 col;
  bool ember = vKind > 2.5;
  if (vKind > .5 && vKind < 1.5) {
    vec3 dark = mix(uAccent, vec3(1.), .1 + .42 * hot) * (.55 + .7 * glow);
    vec3 paper = mix(mix(uInk, uAccent, clamp(.3 + .7 * glow, 0., 1.)), uPoint, .22 * hot);
    col = mix(dark, paper, uLight);
  } else if (ember) {
    vec3 core = vec3(1., .86, .56), flame = vec3(1., .52, .16), coal = vec3(.78, .2, .07);
    vec3 fire = mix(mix(coal, flame, smoothstep(0., .5, glow)), core, min(1., hot * (1. + .5 * uLight)));
    col = fire * mix(.9 + .6 * hot, 1.12, uLight) * (.86 + .14 * max(n.y, 0.));
  } else {
    bool wood = vKind > 1.5;
    vec3 albedo = wood ? mix(vec3(.34, .22, .14), vec3(.36, .35, .34), step(.5, vTone.z)) : uPoint * .5;
    vec3 dark = albedo * (vec3(.07, .08, .11) + vec3(2.5, 2.1, 1.62) * sun * (wood ? 1. : .3)) + albedo * vec3(.1, .13, .19) * max(n.z, 0.);
    dark *= uExposure;
    vec3 over = max(dark - .8, 0.);
    dark = min(dark, .8) + over / (1. + 5. * over);
    // The same paper model as the ground: light tops, warm sunny and cool shaded sides.
    vec3 top = mix(uInk, uPoint, .16 * uPaperInk);
    vec3 warm = mix(mix(uInk, uWarm, .34 * uPaperInk), uPoint, .10 * uPaperInk);
    vec3 cool = mix(mix(uInk, uCold, .36 * uPaperInk), uPoint, .26 * uPaperInk);
    vec3 paper = mix(mix(cool, warm, smoothstep(0., .7, sun)), top, smoothstep(.4, .8, n.y));
    if (wood) paper = mix(paper, albedo, .62);
    col = mix(dark, paper, uLight);
    vec3 b = abs(vBlock), f = abs(vFace);
    float edge = max(b.x * (1. - f.x), max(b.y * (1. - f.y), b.z * (1. - f.z)));
    if (!wood) col *= 1. - mix(.34, .1, uLight) * smoothstep(.43, .49, edge);
    float light = 0.;
    if (wood) light = glow * (.35 + .65 * max(-n.y, 0.)) * .7;
    else {
      // Light sits in the faces that look into the opening and in one groove beside them.
      float code = abs(vTone.z), side = vTone.z < 0. ? -1. : 1.;
      float dx = .5 + vBlock.x * side, dy = .5 + vBlock.y;
      float d = code < .5 ? 9. : code < 1.5 ? dx : code < 2.5 ? dy : code < 3.5 ? min(dx, dy) : max(dx, dy);
      float groove = smoothstep(.07, .1, d) * (1. - smoothstep(.2, .23, d));
      float inside = code > .5 && code < 3.5
        ? max(step(.5, -vFace.x * side) * step(.5, abs(code - 2.)) , step(.5, -vFace.y) * step(1.5, code)) : 0.;
      light = f.z * (groove + .22 * exp(-4.5 * d)) + inside * (.75 + .25 * smoothstep(.2, .5, .5 - edge));
      light = light * glow + .42 * max(0., glow - 1.14);
    }
    vec3 tint = wood ? vec3(1., .42, .12) : uAccent;
    vec3 emit = mix(tint, vec3(1.), wood ? 0. : .1 + .42 * hot);
    col = mix(col + emit * light * 1.15, mix(col, mix(tint, uPoint, wood ? 0. : .18 * hot), clamp(light, 0., .94)), uLight);
  }
  o = vec4(col, 1.);
}`;
