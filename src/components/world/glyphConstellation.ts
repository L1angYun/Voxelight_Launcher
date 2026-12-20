// SPDX-License-Identifier: GPL-3.0-only
import { GLYPHS, type InstanceIconFamily } from "../InstanceIconTiles";
import { loaderFamily, loaderFamilyForVersionDirectory } from "../../lib/instanceLoader";
import type { Camera, Vec3 } from "./camera";

export const GLYPH_TEX_SIDE = 32;
export const GLYPH_TEX_SLOTS = GLYPH_TEX_SIDE * GLYPH_TEX_SIDE;
export const GLYPH_CELL_SUBGRID = 6;
export const GLYPH_CELL_FILL = 0.68;

export const GLYPH_TIMING = {
  gatherSec: 0.9,
  holdSec: 0.6,
  fallSec: 1.1,
  totalSec: 2.6,
  interruptSec: 0.35,
  cooldownMs: 2500,
} as const;

/**
 * The wall-clock flight of one glyph particle (mirrored by `glyphPath()` in the simulation
 * shader and by `glyphPathPosition()` below). Every value is a fraction of its phase, so the
 * flight never depends on frame dt: the glyph locks at the same moment at 30, 60 or 240 Hz.
 * - Gather: each particle leaves its terrain home after `seed * departSpread`, flies for
 *   `travel` on an ease-out arc that rises `lift + liftSpread * seed2` units at mid-flight, and
 *   lands with zero velocity. The last one lands at 0.84 of the gather (0.76 s), so the whole
 *   glyph is locked, exactly on its targets, for at least the last 0.14 s of the gather and
 *   the whole 0.6 s hold.
 * - Fall: the whole glyph sags `sink` units as one piece while it fades (a per-particle sag
 *   would smear each column, since rows sit only a third of a cell apart), then each particle
 *   glides home between `returnStart + returnSpread * seed` and that plus `returnSpan`, so every
 *   particle is back on the terrain, at rest, when the fall ends.
 */
export const GLYPH_PATH = {
  controlRamp: 0.1,
  departSpread: 0.26,
  travel: 0.58,
  lift: 3,
  liftSpread: 5,
  sink: 2.4,
  sinkSpan: 0.6,
  returnStart: 0.3,
  returnSpread: 0.2,
  returnSpan: 0.5,
} as const;

/** NDC clearance between the glyph and the far edge of the terrain floor (the sky line). */
export const GLYPH_SKY_MARGIN_NDC = 0.04;
/**
 * World height of the terrain floor's far edge, with a little margin: the massif's far
 * terrain is flat (column tops near 0, particles 0.62 above them). The horizon's far ridges
 * stand higher, but its level camera keeps them under the unconstrained placement.
 */
export const GLYPH_FLOOR_HEIGHT = 2.5;
/** CSS px kept clear under the top of the canvas: the floating navigation ends at 70 px. */
export const GLYPH_NAV_CLEARANCE_CSS = 88;
const GLYPH_MIN_HALF_HEIGHT_NDC = 0.085;

export const WORLD_GLYPH_EVENT = "vx:world-glyph";
export const WORLD_GLYPH_INTERRUPT_EVENT = "vx:world-glyph-interrupt";

export type GlyphPhase = "idle" | "gather" | "hold" | "fall" | "interrupt";

export interface WorldGlyphFrame {
  active: boolean;
  phase: GlyphPhase;
  family: InstanceIconFamily | null;
  id: number;
  pull: number;
  glow: number;
  drop: number;
  progress: number;
}

export interface WorldGlyphEventDetail {
  family: InstanceIconFamily;
  /** A committed Home selection leads with a terrain flip. Standalone glyphs omit this. */
  direction?: -1 | 1;
}

export interface GlyphSample {
  /** Normalized glyph X coordinate in [-1, 1], left to right. */
  u: number;
  /** Normalized glyph Y coordinate in [-1, 1], bottom to top. */
  v: number;
  /** Slight depth thickness along the camera forward axis in world units. */
  zOffset: number;
  /** Luminance/tone weight in (0, 1]; primary "#" > secondary "+". */
  weight: number;
  /** Source 5x5 cell column [0..4]. */
  col: number;
  /** Source 5x5 cell row [0..4]. */
  row: number;
  /** Tone marker from GLYPHS ("#" or "+"). */
  tone: "#" | "+";
}

export interface GlyphEnvelope {
  /** Wall-clock gather fraction: 0 to 1 over the gather, 1 through hold and fall, 0 once interrupted. */
  pull: number;
  glow: number;
  /** Wall-clock fall fraction: 0 through gather and hold, 0 to 1 over the fall, 1 once interrupted. */
  drop: number;
  progress: number;
}

/** Where the glyph may sit: the canvas height and the terrain floor's world extent. */
export interface GlyphSceneBounds {
  viewHeightCss?: number;
  terrainSpan: number;
  terrainOffset: readonly [number, number];
}

export const IDLE_GLYPH_FRAME: WorldGlyphFrame = Object.freeze({
  active: false,
  phase: "idle",
  family: null,
  id: 0,
  pull: 0,
  glow: 0,
  drop: 0,
  progress: 0,
});

const clamp01 = (value: number) => Math.max(0, Math.min(1, value));
const smoothstep = (edge0: number, edge1: number, x: number) => {
  const t = clamp01((x - edge0) / (edge1 - edge0));
  return t * t * (3 - 2 * t);
};

export function resolveGlyphFamily(instance: { loader?: string | null; versionId: string }): InstanceIconFamily {
  const declared = loaderFamily(instance.loader);
  const profile = loaderFamilyForVersionDirectory(instance.versionId);
  const family = (declared === "unknown" || declared === "vanilla") && profile !== "vanilla" ? profile : declared;
  return family === "unknown" ? "other" : family;
}

export function isInstanceIconFamily(value: unknown): value is InstanceIconFamily {
  return typeof value === "string" && Object.prototype.hasOwnProperty.call(GLYPHS, value);
}

export function requestWorldGlyph(family: InstanceIconFamily, direction?: -1 | 1): void {
  if (typeof window === "undefined") return;
  const detail = direction === undefined ? { family } : { family, direction };
  window.dispatchEvent(new CustomEvent<WorldGlyphEventDetail>(WORLD_GLYPH_EVENT, { detail }));
}

export function interruptWorldGlyph(): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new Event(WORLD_GLYPH_INTERRUPT_EVENT));
}

const sampleCache = new Map<InstanceIconFamily, readonly GlyphSample[]>();

export function sampleGlyphGrid(family: InstanceIconFamily): readonly GlyphSample[] {
  const cached = sampleCache.get(family);
  if (cached) return cached;

  const rows = GLYPHS[family];
  const samples: GlyphSample[] = [];
  const cellSpan = 0.4; // 5 cells across [-1, 1] => 2 / 5 = 0.4
  const halfInner = 0.5 * cellSpan * GLYPH_CELL_FILL;

  for (let row = 0; row < rows.length; row++) {
    const line = rows[row];
    for (let col = 0; col < line.length; col++) {
      const mark = line[col];
      if (mark !== "#" && mark !== "+") continue;
      const weight = mark === "#" ? 1.0 - row * 0.03 : 0.56 - row * 0.02;
      const cx = (col - 2) * cellSpan;
      const cy = (2 - row) * cellSpan;
      for (let sy = 0; sy < GLYPH_CELL_SUBGRID; sy++) {
        const fy = ((sy + 0.5) / GLYPH_CELL_SUBGRID) * 2 - 1;
        for (let sx = 0; sx < GLYPH_CELL_SUBGRID; sx++) {
          const fx = ((sx + 0.5) / GLYPH_CELL_SUBGRID) * 2 - 1;
          const hash = (((row * 5 + col) * 36 + sy * 6 + sx) * 2654435761) >>> 0;
          const zOffset = ((hash & 255) / 255 - 0.5) * 0.08;
          samples.push({
            u: cx + fx * halfInner,
            v: cy + fy * halfInner,
            zOffset,
            weight,
            col,
            row,
            tone: mark,
          });
        }
      }
    }
  }

  const frozen = Object.freeze(samples);
  sampleCache.set(family, frozen);
  return frozen;
}

function projectNdc(viewProj: Float32Array, x: number, y: number, z: number) {
  const w = viewProj[3] * x + viewProj[7] * y + viewProj[11] * z + viewProj[15];
  return {
    x: (viewProj[0] * x + viewProj[4] * y + viewProj[8] * z + viewProj[12]) / w,
    y: (viewProj[1] * x + viewProj[5] * y + viewProj[9] * z + viewProj[13]) / w,
    w,
  };
}

/**
 * NDC y of the terrain floor's far edge (the sky line) at screen x `ndcX`, or null when the
 * edge is not in front of the camera. The edge is a straight world segment, so its
 * projection is a straight screen segment.
 */
export function glyphSkyLineNdcY(camera: Camera, ndcX: number, bounds: GlyphSceneBounds): number | null {
  const half = bounds.terrainSpan / 2;
  const z = bounds.terrainOffset[1] - half;
  const left = projectNdc(camera.viewProj, bounds.terrainOffset[0] - half, GLYPH_FLOOR_HEIGHT, z);
  const right = projectNdc(camera.viewProj, bounds.terrainOffset[0] + half, GLYPH_FLOOR_HEIGHT, z);
  if (!(left.w > 1e-6) || !(right.w > 1e-6) || Math.abs(right.x - left.x) < 1e-6) return null;
  const t = clamp01((ndcX - left.x) / (right.x - left.x));
  return left.y + (right.y - left.y) * t;
}

/**
 * Where the glyph floats: upper middle, clear of the console on the left and the character on
 * the right. With a camera it also stays in open sky: when the far edge of the terrain floor
 * projects into the glyph (the massif camera looks down steeply), the glyph rises to sit
 * `GLYPH_SKY_MARGIN_NDC` above it and shrinks if needed to stay under the navigation.
 */
export function glyphPlacement(aspect: number, camera?: Camera, bounds?: GlyphSceneBounds) {
  const safeAspect = Number.isFinite(aspect) && aspect > 0 ? aspect : 1.5;
  const depth = 34;
  const centerNdcX = safeAspect < 1.35 ? -0.14 : -0.18;
  let centerNdcY = safeAspect < 1.35 ? 0.40 : 0.42;
  let halfHeightNdc = safeAspect < 1.35 ? 0.16 : 0.175;
  if (camera && bounds) {
    const halfWidthNdc = halfHeightNdc / safeAspect;
    const leftSky = glyphSkyLineNdcY(camera, centerNdcX - halfWidthNdc, bounds);
    const rightSky = glyphSkyLineNdcY(camera, centerNdcX + halfWidthNdc, bounds);
    if (leftSky !== null && rightSky !== null) {
      const floor = Math.max(leftSky, rightSky) + GLYPH_SKY_MARGIN_NDC;
      if (centerNdcY - halfHeightNdc < floor) {
        const viewHeight = bounds.viewHeightCss;
        const ceiling = viewHeight !== undefined && Number.isFinite(viewHeight) && viewHeight > 0
          ? 1 - (2 * GLYPH_NAV_CLEARANCE_CSS) / viewHeight : 0.76;
        halfHeightNdc = Math.max(GLYPH_MIN_HALF_HEIGHT_NDC, Math.min(halfHeightNdc, (ceiling - floor) / 2));
        centerNdcY = floor + halfHeightNdc;
      }
    }
  }
  return { safeAspect, depth, centerNdcX, centerNdcY, halfHeightNdc };
}

export function buildGlyphTargetBuffer(
  family: InstanceIconFamily,
  camera: Camera,
  aspect: number,
  out?: Float32Array,
  bounds?: GlyphSceneBounds,
): Float32Array {
  const buf = out && out.length === GLYPH_TEX_SLOTS * 4 ? out : new Float32Array(GLYPH_TEX_SLOTS * 4);
  buf.fill(0);

  const samples = sampleGlyphGrid(family);
  const { safeAspect, depth, centerNdcX, centerNdcY, halfHeightNdc } = glyphPlacement(aspect, camera, bounds);

  const halfY = depth * camera.tanHalfFov;
  const halfX = halfY * safeAspect;
  const halfSize = halfHeightNdc * halfY;

  const cx = camera.eye[0] + camera.forward[0] * depth + camera.right[0] * (centerNdcX * halfX) + camera.up[0] * (centerNdcY * halfY);
  const cy = camera.eye[1] + camera.forward[1] * depth + camera.right[1] * (centerNdcX * halfX) + camera.up[1] * (centerNdcY * halfY);
  const cz = camera.eye[2] + camera.forward[2] * depth + camera.right[2] * (centerNdcX * halfX) + camera.up[2] * (centerNdcY * halfY);

  const count = Math.min(samples.length, GLYPH_TEX_SLOTS);
  for (let i = 0; i < count; i++) {
    const sample = samples[i];
    // gcd(397, 1024) === 1 guarantees a collision-free scatter over all 1024 slots.
    const slot = (i * 397 + 173) & (GLYPH_TEX_SLOTS - 1);
    const offset = slot * 4;
    const su = sample.u * halfSize;
    const sv = sample.v * halfSize;
    buf[offset] = cx + camera.right[0] * su + camera.up[0] * sv + camera.forward[0] * sample.zOffset;
    buf[offset + 1] = cy + camera.right[1] * su + camera.up[1] * sv + camera.forward[1] * sample.zOffset;
    buf[offset + 2] = cz + camera.right[2] * su + camera.up[2] * sv + camera.forward[2] * sample.zOffset;
    buf[offset + 3] = sample.weight;
  }

  return buf;
}

export function evaluateGlyphEnvelope(
  phase: Exclude<GlyphPhase, "idle">,
  elapsedSec: number,
  interruptFromGlow = 1,
): GlyphEnvelope {
  const t = Math.max(0, Number.isFinite(elapsedSec) ? elapsedSec : 0);
  if (phase === "gather") {
    const u = clamp01(t / GLYPH_TIMING.gatherSec);
    return { pull: u, glow: smoothstep(0.06, 0.58, u), drop: 0, progress: u };
  }
  if (phase === "hold") {
    const u = clamp01(t / GLYPH_TIMING.holdSec);
    return { pull: 1, glow: 1, drop: 0, progress: u };
  }
  if (phase === "fall") {
    const u = clamp01(t / GLYPH_TIMING.fallSec);
    // The glyph fades in about half a second (faster than it gathered); its dots keep
    // drifting home until the fall ends.
    return { pull: 1, glow: 1 - smoothstep(0.08, 0.55, u), drop: u, progress: u };
  }
  const u = clamp01(t / GLYPH_TIMING.interruptSec);
  const startGlow = clamp01(interruptFromGlow);
  return {
    pull: 0,
    glow: startGlow * (1 - u) * (1 - u),
    drop: 1,
    progress: u,
  };
}

/**
 * TypeScript mirror of the simulation shader's `glyphPath()`: where a glyph particle is for a
 * given envelope, from its terrain `home` to its glyph `target` and back. It depends only on
 * the wall-clock envelope (`pull`, `drop`), never on frame dt.
 */
export function glyphPathPosition(home: Vec3, target: Vec3, seed: number, seed2: number, pull: number, drop: number): Vec3 {
  const s = clamp01((pull - seed * GLYPH_PATH.departSpread) / GLYPH_PATH.travel);
  const u = 1 - s;
  const e = 1 - u * u * u * (4 - 3 * u);
  const lift = (GLYPH_PATH.lift + GLYPH_PATH.liftSpread * seed2) * 4 * e * (1 - e);
  let point: Vec3 = [
    home[0] + (target[0] - home[0]) * e,
    home[1] + (target[1] - home[1]) * e + lift,
    home[2] + (target[2] - home[2]) * e,
  ];
  if (drop > 0) {
    const sink = GLYPH_PATH.sink * smoothstep(0, GLYPH_PATH.sinkSpan, drop);
    const start = GLYPH_PATH.returnStart + GLYPH_PATH.returnSpread * seed;
    const r = smoothstep(start, start + GLYPH_PATH.returnSpan, drop);
    point = [
      target[0] + (home[0] - target[0]) * r,
      target[1] - sink + (home[1] - (target[1] - sink)) * r,
      target[2] + (home[2] - target[2]) * r,
    ];
  }
  return point;
}
