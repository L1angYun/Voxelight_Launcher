// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { createHash } from "node:crypto";
import {
  createCurvatureMap,
  lensBoundaryPath,
  lensChromaticScales,
  LENS_REST_SLOPE,
  LENS_SLOPE_LIMIT,
  lensFoldRoom,
  lensSingleScale,
  sampleCurvatureDisplacement,
} from "./geometry";
import { createNormalDerivativeCheck } from "./curvatureBounds";
import baseline from "./__fixtures__/curvature-before-r6.json";

describe("C1 convex bevel bounds and size-bounded source sampling", () => {
  it("keeps a pressed or stretched resting map under the fold limit", () => {
    expect(lensFoldRoom(0, 0)).toBe(1);
    // A full press deepens the resting 0.7 px/px bevel to about 0.8, still under the limit.
    expect(lensFoldRoom(1, 0)).toBe(1);
    for (const [pressure, stretch] of [[1.16, 0.34], [1.16, -0.2], [0, 0.34], [0.5, 0.2], [1.16, 0.6]]) {
      const clamped = Math.max(-0.2, Math.min(0.34, stretch));
      const squeeze = Math.min(1 + clamped, 1 / (1 + clamped));
      const growth = lensSingleScale(pressure, stretch, 1) / lensSingleScale(0, 0, 1);
      const room = lensFoldRoom(pressure, stretch);
      expect(room).toBeLessThanOrEqual(1);
      expect((LENS_REST_SLOPE * growth * room) / squeeze).toBeLessThanOrEqual(LENS_SLOPE_LIMIT + 1e-9);
    }
  });

  for (const [width, height, radius] of [[68, 44, 22], [40, 32, 16], [96, 40, 20], [168, 44, 20], [280, 200, 20]]) {
    it(`${width}x${height}: the actual encoded top-bevel mapping keeps 0.15 of its length (no fold) and a smooth inner edge`, () => {
      const shape = { width, height, radius, bevel: 20, inset: 3, refraction: 0.9, dispersion: 1.15 };
      const bevel = Math.min(20, (width - 6) * 0.44, (height - 6) * 0.44);
      const scales = lensChromaticScales(0, 0, 0.9, 1.15);
      const map = createCurvatureMap(shape);
      expect([map.width, map.height]).toEqual([width, height]);

      const check = createNormalDerivativeCheck(
        { width, height, inset: 3, radius, bendX: 0, bendY: 0 },
        map.width,
        map.height,
      );
      expect(check.accepts(map.data, Math.max(...scales), 1 - LENS_SLOPE_LIMIT + 1e-7)).toBe(true);

      const column = Math.floor(width / 2);
      const derivatives: number[] = [];
      for (let row = 3; row + 1.5 < 3 + bevel; row++) {
        const before = map.data[(row * map.width + column) * 4 + 1] / 255 - 0.5;
        const after = map.data[((row + 1) * map.width + column) * 4 + 1] / 255 - 0.5;
        for (const scale of scales) derivatives.push(1 + scale * (after - before));
      }
      expect(derivatives.length).toBeGreaterThan(0);
      expect(Math.min(...derivatives)).toBeGreaterThanOrEqual(1 - LENS_SLOPE_LIMIT);
      // The resting bevel is steepest at LENS_REST_SLOPE, leaving a press room to deepen it.
      expect(Math.min(...derivatives)).toBeGreaterThanOrEqual(1 - LENS_REST_SLOPE - 0.1);

      const peak = Math.abs(sampleCurvatureDisplacement(shape, width / 2, 3).y) * Math.max(...scales);
      expect(peak).toBeLessThanOrEqual(0.53 * bevel);
      expect(peak).toBeGreaterThanOrEqual(0.45 * bevel);

      // Inner bevel transition: no crease. The bevel's own curvature there is
      // 4A/w² (about 0.13–0.18 px on these sizes) and a map step is about 0.12 px.
      const innerCenter = Math.round(3 + bevel);
      let maxD2 = 0;
      for (let row = Math.max(4, innerCenter - 3); row <= Math.min(height - 2, innerCenter + 3); row++) {
        const p0 = (map.data[((row - 1) * map.width + column) * 4 + 1] / 255 - 0.5) * Math.max(...scales);
        const p1 = (map.data[(row * map.width + column) * 4 + 1] / 255 - 0.5) * Math.max(...scales);
        const p2 = (map.data[((row + 1) * map.width + column) * 4 + 1] / 255 - 0.5) * Math.max(...scales);
        maxD2 = Math.max(maxD2, Math.abs(p2 - 2 * p1 + p0));
      }
      expect(maxD2).toBeLessThanOrEqual(0.3);
    });
  }

  it("316x268 E4 menu achieves >= 12px peak displacement without folding, and inner |Δ²| <= 0.15px", () => {
    const shape = {
      width: 316,
      height: 268,
      radius: 20,
      bevel: 28,
      inset: 0,
      refraction: 0.9,
      dispersion: 0,
      singlePass: true,
    };
    const scale = lensSingleScale(0, 0, shape.refraction);
    const map = createCurvatureMap(shape);
    const check = createNormalDerivativeCheck(
      { width: shape.width, height: shape.height, inset: 0, radius: shape.radius, bendX: 0, bendY: 0 },
      map.width,
      map.height,
    );
    expect(check.accepts(map.data, scale, 1 - LENS_SLOPE_LIMIT + 1e-7)).toBe(true);

    let peak = 0;
    for (let at = 0; at < map.data.length; at += 4) {
      peak = Math.max(peak, Math.hypot(map.data[at] / 255 - 0.5, map.data[at + 1] / 255 - 0.5) * scale);
    }
    // The 28px bevel follows the 20px corner (25px), pulling about 13px.
    expect(peak).toBeGreaterThanOrEqual(12);

    const col = Math.floor(shape.width / 2);
    let maxD2 = 0;
    for (let row = 24; row <= 32; row++) {
      const p0 = (map.data[((row - 1) * map.width + col) * 4 + 1] / 255 - 0.5) * scale;
      const p1 = (map.data[(row * map.width + col) * 4 + 1] / 255 - 0.5) * scale;
      const p2 = (map.data[((row + 1) * map.width + col) * 4 + 1] / 255 - 0.5) * scale;
      maxD2 = Math.max(maxD2, Math.abs(p2 - 2 * p1 + p0));
    }
    expect(maxD2).toBeLessThanOrEqual(0.15);
  });

  const digest = (value: Uint8ClampedArray | string) => createHash("sha256").update(value).digest("hex");
  for (const entry of baseline.cases) {
    it(`keeps ${entry.owner} ${entry.shape.width}x${entry.shape.height} contour and R12 C1 bevel budget`, () => {
      const { shape } = entry;
      const map = createCurvatureMap(shape);
      const bevel = Math.min(shape.bevel ?? 20, (shape.width - 6) * 0.44, (shape.height - 6) * 0.44);
      const scales = lensChromaticScales(0, 0, shape.refraction, shape.dispersion);
      expect(shape.refraction).toBe(0.9);
      expect(shape.dispersion).toBe(0.65);
      scales.forEach((value, index) => expect(value).toBeCloseTo([31.69395, 30.6, 29.50605][index], 12));
      expect([map.width, map.height]).toEqual(entry.mapSize);
      expect(digest(lensBoundaryPath(shape))).toBe(entry.dl04BoundarySha256);
      expect(digest(map.data)).toBe(entry.dl04BytesSha256);
      expect(digest(map.data)).not.toBe(entry.beforeBytesSha256);

      const maxScale = Math.max(...scales);
      let maximum = 0;
      for (let at = 0; at < map.data.length; at += 4) {
        maximum = Math.max(maximum, Math.hypot(map.data[at] / 255 - 0.5, map.data[at + 1] / 255 - 0.5) * maxScale);
      }
      expect(maximum).toBeGreaterThanOrEqual(2);
      expect(maximum).toBeLessThanOrEqual(0.53 * bevel);
    });
  }

  for (const entry of baseline.compatibility) {
    it(`matches deterministic DL-04 encoded bytes for synthetic ${entry.shape.width}x${entry.shape.height} surface`, () => {
      const { shape } = entry;
      const map = createCurvatureMap(shape);
      expect([map.width, map.height]).toEqual(entry.mapSize);
      expect(digest(map.data)).toBe(entry.dl04BytesSha256);
    });
  }
});
