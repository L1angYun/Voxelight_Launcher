import type { GlassOptics, GlassRect } from "./types";
import { createNormalDerivativeCheck } from "./curvatureBounds";
import { lensMaterial } from "./levels";

export function intersectRects(first: GlassRect, second: GlassRect): GlassRect {
  const x = Math.max(first.x, second.x);
  const y = Math.max(first.y, second.y);
  return {
    x,
    y,
    width: Math.max(0, Math.min(first.x + first.width, second.x + second.width) - x),
    height: Math.max(0, Math.min(first.y + first.height, second.y + second.height) - y),
  };
}

export function clampRadius(radius: number, width: number, height: number): number {
  return Math.max(0, Math.min(radius, Math.max(0, width) / 2, Math.max(0, height) / 2));
}

export function normalizeRect(rect: GlassRect, dpr = 1): GlassRect {
  return {
    x: rect.x * dpr,
    y: rect.y * dpr,
    width: Math.max(0, rect.width) * dpr,
    height: Math.max(0, rect.height) * dpr,
  };
}

export function relativeRect(
  root: Pick<DOMRect, "left" | "top">,
  surface: Pick<DOMRect, "left" | "top" | "width" | "height">,
): GlassRect {
  return {
    x: surface.left - root.left,
    y: surface.top - root.top,
    width: surface.width,
    height: surface.height,
  };
}

export interface CurvatureGeometry {
  width: number;
  height: number;
  radius: number;
  bevel?: number;
  inset?: number;
  optics?: GlassOptics;
  refraction?: number;
  dispersion?: number;
  singlePass?: boolean;
}

/** At most 512 samples per map axis. */
export const curvatureMapLimit = 512;
export const curvatureDisplacementScale = 24;

/** Base material tuning lives in levels.ts (one source with glass.css); levels override dispersion/edge-width per elevation. */
export { lensMaterial };

/**
 * Filter scale per unit of refraction. A map byte can pull at most half the
 * scale, so the gain leaves room for the deepest R12 bevel (28 px pulls about
 * 14.7 px); a step of the map is then about 0.12 px.
 */
const SCALE_GAIN = 34;

/**
 * R12 bevel: the pull follows A·(2t² − t³). It leaves the flat centre with zero
 * slope (C1, no crease) and is steepest, 4A/3 per bevel width, two thirds of the
 * way to the rim. At rest the steepest stretch is 0.7 px/px, so the rim pulls the
 * world about twice as far as the old A·t² bevel (0.5 px/px). A press may raise it
 * to the fold limit of 0.85 (the mapping keeps at least 0.15 of its length);
 * lensFoldRoom holds a pressed or stretched resting map under that limit.
 */
export const LENS_SLOPE_LIMIT = 0.85;
export const LENS_REST_SLOPE = 0.7;
const LENS_PROFILE_PEAK_SLOPE = 4 / 3;
/**
 * A bevel deeper than its corner meets itself along the corner diagonal, where
 * the pulls from the two sides converge and fold; the fold check then shrinks
 * the whole map (a 28 px bevel on a 16 px corner kept a third of its pull). The
 * bevel follows the corner instead, up to this multiple of the radius.
 */
const LENS_BEVEL_PER_RADIUS = 1.25;
/** RGB split per unit of dispersion; the fringe stays near 1.2 px now that the bevel pulls twice as far. */
const DISPERSION_SPLIT = 0.055;

export function lensSingleScale(
  pressure = 0,
  stretch = 0,
  refraction: number = lensMaterial.refraction,
): number {
  return (
    SCALE_GAIN *
    Math.max(0.05, Math.min(1.4, refraction)) *
    (1 + Math.max(0, Math.min(1.16, pressure)) * 0.14 + Math.abs(stretch) * 0.28)
  );
}

export function lensChromaticScales(
  pressure = 0,
  stretch = 0,
  refraction: number = lensMaterial.refraction,
  dispersion: number = lensMaterial.dispersion,
): [number, number, number] {
  const scale = lensSingleScale(pressure, stretch, refraction);
  const split = Math.max(0, Math.min(1.5, dispersion)) * DISPERSION_SPLIT;
  return [scale * (1 + split), scale, scale * (1 - split)];
}

/**
 * Live optics reuse the resting map: a press raises its filter scale and a
 * stretch squeezes it by up to 1/1.34 across the heading. Both steepen the
 * bevel, so this is the scale multiplier (at most 1) that keeps it under
 * LENS_SLOPE_LIMIT.
 */
export function lensFoldRoom(pressure = 0, stretch = 0): number {
  const clamped = Math.max(-0.2, Math.min(0.34, stretch));
  const squeeze = Math.min(1 + clamped, 1 / (1 + clamped));
  const growth = lensSingleScale(pressure, stretch, 1) / lensSingleScale(0, 0, 1);
  return Math.min(1, (LENS_SLOPE_LIMIT * squeeze) / (LENS_REST_SLOPE * growth));
}

function lensBody(shape: CurvatureGeometry) {
  const width = positiveSize(shape.width);
  const height = positiveSize(shape.height);
  const inset = Math.max(0, Math.min(shape.inset ?? 0, width / 8, height / 8));
  const pressure = Math.max(0, Math.min(1.16, shape.optics?.pressure ?? 0));
  const radius = clampRadius(
    (Number.isFinite(shape.radius) ? shape.radius : 0) * (1 + pressure * 0.08),
    width - 2 * inset,
    height - 2 * inset,
  );
  const bendX = Math.max(-8, Math.min(8, shape.optics?.bendX ?? 0)) * 0.32;
  const bendY = Math.max(-8, Math.min(8, shape.optics?.bendY ?? 0)) * 0.32;
  const warpIterations = bendX === 0 && bendY === 0 ? 0 : bendX === 0 || bendY === 0 ? 1 : 3;
  return { width, height, inset, pressure, radius, bendX, bendY, warpIterations };
}

function lensDistance(body: ReturnType<typeof lensBody>, x: number, y: number): number {
  const px = x - body.width / 2;
  const py = y - body.height / 2;
  let ux = px;
  let uy = py;
  for (let i = 0; i < body.warpIterations; i++) {
    const qx = Math.max(-1, Math.min(1, ux / (body.width / 2)));
    const qy = Math.max(-1, Math.min(1, uy / (body.height / 2)));
    ux = px - body.bendX * (1 - qy * qy);
    uy = py - body.bendY * (1 - qx * qx);
  }
  const qx = Math.abs(ux) - body.width / 2 + body.inset + body.radius;
  const qy = Math.abs(uy) - body.height / 2 + body.inset + body.radius;
  const outerX = Math.max(0, qx);
  const outerY = Math.max(0, qy);
  const outside = outerX === 0 ? outerY : outerY === 0 ? outerX : Math.hypot(outerX, outerY);
  return Math.min(Math.max(qx, qy), 0) + outside - body.radius;
}

/** The actual local silhouette, shared by clipping, directional reflection and E4 prism hairlines. */
export function lensBoundaryPath(shape: CurvatureGeometry, normalOffset = 0): string {
  const body = lensBody(shape);
  const cornerRadius = Math.max(0, body.radius + normalOffset);
  const points: string[] = [];
  const corners = [
    [1, -1],
    [1, 1],
    [-1, 1],
    [-1, -1],
  ];
  for (let corner = 0; corner < 4; corner++) {
    const [sx, sy] = corners[corner];
    const cx = sx * (body.width / 2 - body.inset - body.radius);
    const cy = sy * (body.height / 2 - body.inset - body.radius);
    for (let step = 0; step <= 12; step++) {
      const angle = -Math.PI / 2 + (corner * Math.PI) / 2 + (step * Math.PI) / 24;
      const x = cx + Math.cos(angle) * cornerRadius;
      const y = cy + Math.sin(angle) * cornerRadius;
      const qx = x / (body.width / 2);
      const qy = y / (body.height / 2);
      const warpedX = x + body.bendX * (1 - qy * qy) + body.width / 2;
      const warpedY = y + body.bendY * (1 - qx * qx) + body.height / 2;
      points.push(`${points.length ? "L" : "M"}${warpedX.toFixed(2)},${warpedY.toFixed(2)}`);
    }
  }
  return `${points.join(" ")} Z`;
}

function positiveSize(value: number): number {
  return Number.isFinite(value) ? Math.max(1, value) : 1;
}

function curvatureField(shape: CurvatureGeometry, body: ReturnType<typeof lensBody>) {
  const anisotropy = (shape.optics?.stretch ?? 0) * Math.cos(2 * (shape.optics?.heading ?? 0));
  const bevel = Math.min(
    positiveSize(shape.bevel ?? 20) * (1 + body.pressure * 0.16 + anisotropy * 0.2),
    (body.width - 2 * body.inset) * 0.44,
    (body.height - 2 * body.inset) * 0.44,
    Math.max(4, body.radius * LENS_BEVEL_PER_RADIUS),
  );
  const scales = shape.singlePass
    ? [lensSingleScale(body.pressure, shape.optics?.stretch ?? 0, shape.refraction)]
    : lensChromaticScales(
        body.pressure,
        shape.optics?.stretch ?? 0,
        shape.refraction,
        shape.dispersion,
      );
  const scale = Math.max(...scales, ...scales.map((value) => Number(value.toFixed(3))));
  // t = clamp(1 + d/pw, 0, 1), pull = A·(2t² − t³), steepest slope LENS_REST_SLOPE.
  const amplitudePx = (bevel * LENS_REST_SLOPE) / LENS_PROFILE_PEAK_SLOPE;
  return { bevel, scale, amplitudePx };
}

function sampleField(
  body: ReturnType<typeof lensBody>,
  bevel: number,
  amplitudePx: number,
  scale: number,
  x: number,
  y: number,
): { x: number; y: number } {
  const distance = lensDistance(body, x, y);
  if (!Number.isFinite(distance) || distance <= -bevel || !(bevel > 0) || !(scale > 0)) {
    return { x: 0, y: 0 };
  }
  const t = Math.max(0, Math.min(1, 1 + distance / bevel));
  const pull = (amplitudePx / scale) * t * t * (2 - t);
  const dx = lensDistance(body, x + 0.25, y) - lensDistance(body, x - 0.25, y);
  const dy = lensDistance(body, x, y + 0.25) - lensDistance(body, x, y - 0.25);
  const length = (dx === 0 ? Math.abs(dy) : dy === 0 ? Math.abs(dx) : Math.hypot(dx, dy)) || 1;
  return {
    x: dx === 0 ? 0 : (-dx / length) * pull,
    y: dy === 0 ? 0 : (-dy / length) * pull,
  };
}

/**
 * Sample the continuous C1 convex bevel displacement (normalized to filter scale).
 */
export function sampleCurvatureDisplacement(
  shape: CurvatureGeometry,
  x: number,
  y: number,
): { x: number; y: number } {
  const body = lensBody(shape);
  const field = curvatureField(shape, body);
  return sampleField(body, field.bevel, field.amplitudePx, field.scale, x, y);
}

function smoothSeparable1Texel(
  values: Float64Array,
  width: number,
  height: number,
): Float64Array {
  const temp = new Float64Array(width * height);
  for (let row = 0; row < height; row += 1) {
    const rowOffset = row * width;
    for (let col = 0; col < width; col += 1) {
      const left = values[rowOffset + Math.max(0, col - 1)];
      const center = values[rowOffset + col];
      const right = values[rowOffset + Math.min(width - 1, col + 1)];
      temp[rowOffset + col] = 0.25 * left + 0.5 * center + 0.25 * right;
    }
  }
  const output = new Float64Array(width * height);
  for (let row = 0; row < height; row += 1) {
    const upOffset = Math.max(0, row - 1) * width;
    const rowOffset = row * width;
    const downOffset = Math.min(height - 1, row + 1) * width;
    for (let col = 0; col < width; col += 1) {
      output[rowOffset + col] = 0.25 * temp[upOffset + col] + 0.5 * temp[rowOffset + col] + 0.25 * temp[downOffset + col];
    }
  }
  return output;
}

/** Raster size is bounded independently from the optical dimensions in CSS px. */
export function createCurvatureMap(shape: CurvatureGeometry): {
  width: number;
  height: number;
  data: Uint8ClampedArray;
} {
  const sourceWidth = positiveSize(shape.width);
  const sourceHeight = positiveSize(shape.height);
  const resolution = Math.min(1, curvatureMapLimit / Math.max(sourceWidth, sourceHeight));
  const width = Math.max(1, Math.round(sourceWidth * resolution));
  const height = Math.max(1, Math.round(sourceHeight * resolution));
  const data = new Uint8ClampedArray(width * height * 4);
  const body = lensBody(shape);
  const field = curvatureField(shape, body);
  const rawX = new Float64Array(width * height);
  const rawY = new Float64Array(width * height);

  for (let row = 0; row < height; row += 1) {
    const sy = ((row + 0.5) * sourceHeight) / height;
    for (let column = 0; column < width; column += 1) {
      const sx = ((column + 0.5) * sourceWidth) / width;
      const offset = sampleField(body, field.bevel, field.amplitudePx, field.scale, sx, sy);
      const index = row * width + column;
      rawX[index] = offset.x;
      rawY[index] = offset.y;
    }
  }

  const smoothX = width >= 3 && height >= 3 ? smoothSeparable1Texel(rawX, width, height) : rawX;
  const smoothY = width >= 3 && height >= 3 ? smoothSeparable1Texel(rawY, width, height) : rawY;

  const affected = new Uint32Array(width * height);
  let affectedCount = 0;
  for (let i = 0; i < width * height; i += 1) {
    const at = i * 4;
    data[at] = 128;
    data[at + 1] = 128;
    data[at + 2] = 0;
    data[at + 3] = 255;
    if (smoothX[i] !== 0 || smoothY[i] !== 0) {
      affected[affectedCount] = i;
      affectedCount += 1;
    }
  }

  const lowerBound = createNormalDerivativeCheck(body, width, height);
  let ratio = 1;
  for (let attempt = 0; attempt < 260; attempt += 1) {
    for (let sample = 0; sample < affectedCount; sample += 1) {
      const index = affected[sample];
      const at = index * 4;
      data[at] = Math.max(0, Math.min(255, Math.round((0.5 + smoothX[index] * ratio) * 255)));
      data[at + 1] = Math.max(0, Math.min(255, Math.round((0.5 + smoothY[index] * ratio) * 255)));
    }
    if (lowerBound.accepts(data, field.scale, 1 - LENS_SLOPE_LIMIT + 1e-7)) break;
    ratio = attempt >= 258 ? 0 : ratio * 0.995;
  }

  return { width, height, data };
}
