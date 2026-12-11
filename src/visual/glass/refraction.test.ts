import { describe, expect, it } from "vitest";
import { createCurvatureMap, lensSingleScale, sampleCurvatureDisplacement } from "./geometry";
import * as geometry from "./geometry";

describe("rounded glass curvature", () => {
  const shape = { width: 220, height: 100, radius: 22, bevel: 14 };

  it("keeps the broad flat interior free of displacement", () => {
    expect(sampleCurvatureDisplacement(shape, 110, 50)).toEqual({ x: 0, y: 0 });
    expect(sampleCurvatureDisplacement(shape, 40, 25)).toEqual({ x: 0, y: 0 });
  });

  it("bends opposite bevels in opposite normal directions with C1 convex profile", () => {
    const left = sampleCurvatureDisplacement(shape, 3, 50);
    const right = sampleCurvatureDisplacement(shape, 217, 50);
    const top = sampleCurvatureDisplacement(shape, 110, 3);
    const bottom = sampleCurvatureDisplacement(shape, 110, 97);
    const maxScale = Math.max(...geometry.lensChromaticScales());
    expect(left.x).toBeGreaterThan(0);
    expect(left.x * maxScale).toBeLessThanOrEqual((shape.bevel * 0.7) / (4 / 3));
    expect(left.y).toBe(0);
    expect(right.x).toBeCloseTo(-left.x, 8);
    expect(top.y).toBeGreaterThan(0);
    expect(top.y * maxScale).toBeLessThanOrEqual((shape.bevel * 0.7) / (4 / 3));
    expect(top.x).toBe(0);
    expect(bottom.y).toBeCloseTo(-top.y, 8);
    expect(sampleCurvatureDisplacement(shape, 12, 50).x).toBeLessThan(left.x);
  });

  it("turns the displacement along the rounded corner instead of a rectangular edge", () => {
    const corner = sampleCurvatureDisplacement(shape, 9, 9);
    expect(corner.x).toBeGreaterThan(0.05);
    expect(corner.x).toBeCloseTo(corner.y, 8);
    // C1 convex outer extension avoids sharp cliff jumps across d = 0 at corners.
    const outer = sampleCurvatureDisplacement(shape, 0, 0);
    expect(outer.x).toBeCloseTo(outer.y, 8);
    expect(outer.x).toBeGreaterThan(0);
  });

  it("uses physical bevel width when a surface becomes much wider", () => {
    const wide = { ...shape, width: 1400 };
    expect(sampleCurvatureDisplacement(wide, 3, 50)).toEqual(
      sampleCurvatureDisplacement(shape, 3, 50),
    );
    expect(sampleCurvatureDisplacement(wide, 700, 50)).toEqual({ x: 0, y: 0 });
  });

  it("encodes a neutral center and bounds raster allocation for a large surface", () => {
    const map = createCurvatureMap({ width: 1440, height: 900, radius: 24 });
    expect(map.width).toBe(512);
    expect(map.height).toBe(320);
    expect(map.data).toHaveLength(512 * 320 * 4);
    const center = (160 * 512 + 256) * 4;
    expect(Array.from(map.data.slice(center, center + 4))).toEqual([128, 128, 0, 255]);
  });

  it("does not allocate invalid or empty map dimensions", () => {
    const map = createCurvatureMap({ width: Number.NaN, height: -4, radius: Infinity });
    expect(map.width).toBe(1);
    expect(map.height).toBe(1);
    expect(map.data).toHaveLength(4);
  });

  it("changes real backdrop curvature with pressure while preserving clear center", () => {
    const pressed = {
      ...shape,
      optics: { bendX: 0, bendY: 0, pressure: 0.9, energy: 0.1, stretch: 0.1, heading: 0 },
    };
    expect(sampleCurvatureDisplacement(pressed, 4, 50)).not.toEqual(sampleCurvatureDisplacement(shape, 4, 50));
    expect(sampleCurvatureDisplacement(pressed, 110, 50)).toEqual({ x: 0, y: 0 });
    expect(createCurvatureMap(pressed).data).not.toEqual(createCurvatureMap(shape).data);
  });

  it("bows the same contour and normal field with directional edge lag", () => {
    const bent = {
      ...shape,
      optics: { bendX: 7, bendY: -3, pressure: 0.4, energy: 0.2, stretch: 0.12, heading: 0.3 },
    };
    expect(sampleCurvatureDisplacement(bent, 5, 50)).not.toEqual(sampleCurvatureDisplacement(shape, 5, 50));
    expect(geometry.lensBoundaryPath(bent)).not.toBe(geometry.lensBoundaryPath(shape));
    expect(geometry.lensBoundaryPath(shape, 0.5)).not.toBe(geometry.lensBoundaryPath(shape, -0.5));
  });

  it("delivers visible 1.0–1.4px prismatic edge separation on small lenses and >= 12px peak on E4 menu", () => {
    const rest = geometry.lensChromaticScales(0, 0, 0.9, 1.15);
    const held = geometry.lensChromaticScales(1, 0.2, 0.9, 1.15);
    expect(rest[0]).toBeGreaterThan(rest[1]);
    expect(rest[1]).toBeGreaterThan(rest[2]);
    expect(held[1]).toBeGreaterThan(rest[1]);

    const navShape = { width: 74, height: 50, radius: 19, bevel: 20, inset: 3, refraction: 0.9, dispersion: 1.15 };
    const navMap = createCurvatureMap(navShape);
    const navEdgeIdx = (Math.floor(navShape.height / 2) * navMap.width + 3) * 4;
    const navEdgeNorm = Math.hypot(navMap.data[navEdgeIdx] / 255 - 0.5, navMap.data[navEdgeIdx + 1] / 255 - 0.5);
    const navRMinusB = navEdgeNorm * (rest[0] - rest[2]);
    expect(navRMinusB).toBeGreaterThanOrEqual(1.0);
    expect(navRMinusB).toBeLessThanOrEqual(1.4);

    const menuShape = {
      width: 316,
      height: 268,
      radius: 20,
      bevel: 28,
      inset: 0,
      refraction: 0.9,
      dispersion: 0,
      singlePass: true,
    };
    const menuMap = createCurvatureMap(menuShape);
    const menuScale = lensSingleScale(0, 0, menuShape.refraction);
    let menuPeak = 0;
    for (let i = 0; i < menuMap.data.length; i += 4) {
      menuPeak = Math.max(
        menuPeak,
        Math.hypot(menuMap.data[i] / 255 - 0.5, menuMap.data[i + 1] / 255 - 0.5) * menuScale,
      );
    }
    expect(menuPeak).toBeGreaterThanOrEqual(12);
  });
});
