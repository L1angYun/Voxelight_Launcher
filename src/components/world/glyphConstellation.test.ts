// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment node
import { describe, expect, it } from "vitest";
import { GLYPHS, type InstanceIconFamily } from "../InstanceIconTiles";
import { makeCamera, type Camera, type Vec3 } from "./camera";
import { WORLD_PRESETS } from "./presets";
import { createWorldDirector } from "./worldDirector";
import {
  GLYPH_CELL_SUBGRID,
  GLYPH_FLOOR_HEIGHT,
  GLYPH_NAV_CLEARANCE_CSS,
  GLYPH_PATH,
  GLYPH_SKY_MARGIN_NDC,
  GLYPH_TEX_SLOTS,
  GLYPH_TIMING,
  buildGlyphTargetBuffer,
  evaluateGlyphEnvelope,
  glyphPathPosition,
  glyphPlacement,
  isInstanceIconFamily,
  resolveGlyphFamily,
  sampleGlyphGrid,
} from "./glyphConstellation";

const FAMILIES = Object.keys(GLYPHS) as InstanceIconFamily[];

// The renderer's terrain floor (SPAN 160 around OFFSET [0, -46]).
const TERRAIN = { terrainSpan: 160, terrainOffset: [0, -46] as const };
const VIEWPORTS = [
  { width: 1440, height: 930 },
  { width: 1050, height: 720 },
  { width: 1050, height: 930 },
  { width: 1920, height: 1080 },
];

function project(viewProj: Float32Array, x: number, y: number, z: number): [number, number] {
  const cx = viewProj[0] * x + viewProj[4] * y + viewProj[8] * z + viewProj[12];
  const cy = viewProj[1] * x + viewProj[5] * y + viewProj[9] * z + viewProj[13];
  const cw = viewProj[3] * x + viewProj[7] * y + viewProj[11] * z + viewProj[15];
  return [cx / cw, cy / cw];
}

/** Highest projected point of the terrain floor's far edge between two screen x positions. */
function skyLineAbove(camera: Camera, minX: number, maxX: number) {
  const z = TERRAIN.terrainOffset[1] - TERRAIN.terrainSpan / 2;
  let top = -Infinity;
  for (let x = -TERRAIN.terrainSpan / 2; x <= TERRAIN.terrainSpan / 2; x += 0.25) {
    const [nx, ny] = project(camera.viewProj, x, GLYPH_FLOOR_HEIGHT, z);
    if (nx >= minX && nx <= maxX) top = Math.max(top, ny);
  }
  return top;
}

function glyphBounds(buffer: Float32Array, camera: Camera) {
  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity, active = 0;
  for (let i = 0; i < GLYPH_TEX_SLOTS; i++) {
    if (buffer[i * 4 + 3] <= 0) continue;
    active++;
    const [nx, ny] = project(camera.viewProj, buffer[i * 4], buffer[i * 4 + 1], buffer[i * 4 + 2]);
    minX = Math.min(minX, nx); maxX = Math.max(maxX, nx);
    minY = Math.min(minY, ny); maxY = Math.max(maxY, ny);
  }
  return { minX, maxX, minY, maxY, active };
}

// A small deterministic generator for particle seeds and terrain homes.
function lcg(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
}

describe("glyphConstellation", () => {
  it("resolves loader family identically to InstanceIcon and ignores custom iconPath", () => {
    expect(resolveGlyphFamily({ loader: "fabric", versionId: "1.21.1" })).toBe("fabric");
    expect(resolveGlyphFamily({ loader: "forge", versionId: "1.20.1" })).toBe("forge");
    expect(resolveGlyphFamily({ loader: "neoforge", versionId: "1.21.1" })).toBe("neoforge");
    expect(resolveGlyphFamily({ loader: "quilt", versionId: "1.21.1" })).toBe("quilt");
    expect(resolveGlyphFamily({ loader: "optifine", versionId: "1.21.1" })).toBe("optifine");
    expect(resolveGlyphFamily({ loader: "", versionId: "1.21.1" })).toBe("vanilla");
    expect(resolveGlyphFamily({ loader: "vanilla", versionId: "fabric-loader-0.16.9-1.21.1" })).toBe("fabric");
    expect(resolveGlyphFamily({ loader: "custom-loader", versionId: "1.21.1" })).toBe("other");
    expect(isInstanceIconFamily("fabric")).toBe(true);
    expect(isInstanceIconFamily("unknown")).toBe(false);
  });

  it("samples only '#' and '+' cells with crisp cell spacing and stronger primary tone", () => {
    const perCell = GLYPH_CELL_SUBGRID * GLYPH_CELL_SUBGRID;
    for (const family of FAMILIES) {
      const rows = GLYPHS[family];
      let expectedPrimary = 0;
      let expectedSecondary = 0;
      for (const row of rows) {
        for (const ch of row) {
          if (ch === "#") expectedPrimary += perCell;
          else if (ch === "+") expectedSecondary += perCell;
        }
      }
      const samples = sampleGlyphGrid(family);
      expect(samples.length).toBe(expectedPrimary + expectedSecondary);
      expect(samples.length).toBeLessThanOrEqual(GLYPH_TEX_SLOTS);
      const primaries = samples.filter((s) => s.tone === "#");
      const secondaries = samples.filter((s) => s.tone === "+");
      expect(primaries).toHaveLength(expectedPrimary);
      expect(secondaries).toHaveLength(expectedSecondary);
      if (primaries.length > 0 && secondaries.length > 0) {
        const minPrimary = Math.min(...primaries.map((s) => s.weight));
        const maxSecondary = Math.max(...secondaries.map((s) => s.weight));
        expect(minPrimary).toBeGreaterThan(maxSecondary);
      }
      for (const s of samples) {
        expect(rows[s.row][s.col]).toBe(s.tone);
        expect(s.u).toBeGreaterThanOrEqual(-1);
        expect(s.u).toBeLessThanOrEqual(1);
        expect(s.v).toBeGreaterThanOrEqual(-1);
        expect(s.v).toBeLessThanOrEqual(1);
      }
    }
  });

  it("keeps the glyph in open sky above the terrain's far edge and under the navigation in every scene", () => {
    const buffer = new Float32Array(GLYPH_TEX_SLOTS * 4);
    for (const sceneId of Object.keys(WORLD_PRESETS) as (keyof typeof WORLD_PRESETS)[]) {
      const preset = WORLD_PRESETS[sceneId];
      for (const { width, height } of VIEWPORTS) {
        const aspect = width / height;
        const camera = makeCamera(preset.eye, preset.at, preset.fov, aspect);
        const bounds = { ...TERRAIN, viewHeightCss: height };
        expect(buildGlyphTargetBuffer("neoforge", camera, aspect, buffer, bounds)).toBe(buffer);
        const { minX, maxX, minY, maxY, active } = glyphBounds(buffer, camera);
        expect(active).toBe(sampleGlyphGrid("neoforge").length);
        // Clear of the console rail on the left and the character on the right.
        expect(minX).toBeGreaterThan(-0.45);
        expect(maxX).toBeLessThan(0.10);
        // Fully in the sky: above the far edge of the terrain floor, below the navigation.
        expect(minY).toBeGreaterThan(skyLineAbove(camera, minX, maxX) + GLYPH_SKY_MARGIN_NDC - 0.01);
        expect(maxY).toBeLessThan(1 - (2 * GLYPH_NAV_CLEARANCE_CSS) / height);
        const placement = glyphPlacement(aspect, camera, bounds);
        expect((minX + maxX) * 0.5).toBeCloseTo(placement.centerNdcX, 1);
        expect((minY + maxY) * 0.5).toBeCloseTo(placement.centerNdcY, 1);
        // Square in CSS pixels, and never smaller than about 60 px.
        const cssW = (maxX - minX) * 0.5 * width;
        const cssH = (maxY - minY) * 0.5 * height;
        expect(cssW / cssH).toBeCloseTo(1, 1);
        expect(cssH).toBeGreaterThan(60);
        if (sceneId === "horizon") {
          // The horizon sky is open: the placement is the unconstrained one.
          expect(placement).toEqual(glyphPlacement(aspect));
        }
      }
    }
    // The massif camera looks down steeply, so its glyph rises above the far terrain.
    const massif = WORLD_PRESETS.massif;
    const camera = makeCamera(massif.eye, massif.at, massif.fov, 1440 / 930);
    expect(glyphPlacement(1440 / 930, camera, { ...TERRAIN, viewHeightCss: 930 }).centerNdcY)
      .toBeGreaterThan(glyphPlacement(1440 / 930).centerNdcY + 0.15);
  });

  it("evaluates wall-clock gather (0.9s), hold (0.6s), fall (1.1s) and interrupt envelopes", () => {
    expect(GLYPH_TIMING.totalSec).toBeCloseTo(2.6, 6);
    expect(GLYPH_TIMING.cooldownMs).toBe(2500);

    expect(evaluateGlyphEnvelope("gather", 0)).toMatchObject({ pull: 0, glow: 0, drop: 0 });
    const gMid = evaluateGlyphEnvelope("gather", 0.45);
    expect(gMid.pull).toBeCloseTo(0.5, 6);
    expect(gMid.glow).toBeGreaterThan(0.5);
    expect(evaluateGlyphEnvelope("gather", 0.9)).toMatchObject({ pull: 1, glow: 1, drop: 0 });

    expect(evaluateGlyphEnvelope("hold", 0.3)).toMatchObject({ pull: 1, glow: 1, drop: 0 });

    // The path keeps the particles through the fall; the glyph fades in about half a second.
    const fallMid = evaluateGlyphEnvelope("fall", 0.55);
    expect(fallMid.pull).toBe(1);
    expect(fallMid.drop).toBeCloseTo(0.5, 5);
    expect(fallMid.glow).toBeLessThan(0.1);
    expect(evaluateGlyphEnvelope("fall", 0.66).glow).toBe(0);
    expect(evaluateGlyphEnvelope("fall", 1.1)).toMatchObject({ glow: 0, drop: 1 });

    const int0 = evaluateGlyphEnvelope("interrupt", 0, 0.8);
    expect(int0).toMatchObject({ pull: 0, drop: 1 });
    expect(int0.glow).toBeCloseTo(0.8, 5);
    expect(evaluateGlyphEnvelope("interrupt", 0.35, 0.8).glow).toBe(0);
  });

  it("locks every particle exactly on its target from 0.76 s through the whole hold at 30, 60, 144 and 240 fps", () => {
    const width = 1440, height = 930, aspect = width / height;
    const preset = WORLD_PRESETS.horizon;
    const camera = makeCamera(preset.eye, preset.at, preset.fov, aspect);
    const buffer = buildGlyphTargetBuffer("fabric", camera, aspect, undefined, { ...TERRAIN, viewHeightCss: height });
    const random = lcg(7);
    const particles: { home: Vec3; target: Vec3; seed: number; seed2: number }[] = [];
    for (let slot = 0; slot < GLYPH_TEX_SLOTS; slot++) {
      if (buffer[slot * 4 + 3] <= 0) continue;
      particles.push({
        home: [random() * 160 - 80, 0.62 + random() * 36, random() * 160 - 126],
        target: [buffer[slot * 4], buffer[slot * 4 + 1], buffer[slot * 4 + 2]],
        seed: random() * 0.999,
        seed2: random(),
      });
    }
    const toPx = (point: Vec3): [number, number] => {
      const [nx, ny] = project(camera.viewProj, point[0], point[1], point[2]);
      return [(nx * 0.5 + 0.5) * width, (ny * 0.5 + 0.5) * height];
    };
    const targetsPx = particles.map(particle => toPx(particle.target));
    const homesPx = particles.map(particle => toPx(particle.home));
    const lastArrival = (GLYPH_PATH.departSpread + GLYPH_PATH.travel) * GLYPH_TIMING.gatherSec;
    expect(lastArrival).toBeLessThan(0.77);

    for (const fps of [30, 60, 144, 240]) {
      const director = createWorldDirector({ phase: "idle", fraction: null, page: "home", scene: "horizon", material: "lattice" });
      let now = 10_000;
      director.step(0, now);
      expect(director.triggerGlyph("fabric", now)).toBe(true);
      const start = now;
      let lockedMs = 0, checkedHoldPlus50 = false, sawFall = false;
      for (let frameIndex = 0; frameIndex < fps * 3; frameIndex++) {
        now += 1000 / fps;
        const frame = director.step(1 / fps, now);
        const elapsed = (now - start) / 1000;
        if (!frame.glyph.active) {
          // The glyph only ends after the full 2.6 s, and every particle is home by then.
          expect(elapsed).toBeGreaterThan(GLYPH_TIMING.totalSec - 1e-6);
          break;
        }
        const positions = particles.map(particle =>
          glyphPathPosition(particle.home, particle.target, particle.seed, particle.seed2, frame.glyph.pull, frame.glyph.drop));
        const errors = positions.map((position, index) => {
          const [x, y] = toPx(position);
          return Math.hypot(x - targetsPx[index][0], y - targetsPx[index][1]);
        });
        const worst = Math.max(...errors);
        if (frame.glyph.phase === "hold" || (frame.glyph.phase === "gather" && elapsed >= lastArrival)) {
          expect(worst).toBeLessThan(1e-6);
          lockedMs += 1000 / fps;
        }
        if (frame.glyph.phase === "hold" && elapsed >= GLYPH_TIMING.gatherSec + 0.05 && !checkedHoldPlus50) {
          checkedHoldPlus50 = true;
          expect(worst).toBeLessThan(0.5);
        }
        if (frame.glyph.phase === "fall") {
          sawFall = true;
          if (frame.glyph.progress > 0.999) {
            const homeError = Math.max(...positions.map((position, index) => {
              const [x, y] = toPx(position);
              return Math.hypot(x - homesPx[index][0], y - homesPx[index][1]);
            }));
            expect(homeError).toBeLessThan(0.5);
          }
        }
      }
      expect(checkedHoldPlus50).toBe(true);
      expect(sawFall).toBe(true);
      // Locked for the last 0.14 s of the gather and the whole 0.6 s hold, at every frame rate.
      expect(lockedMs).toBeGreaterThan(700);
    }
  });

  it("moves each particle continuously from home to target and back to rest", () => {
    const home: Vec3 = [30, 4, -80], target: Vec3 = [-2, 18, -4];
    const at = (pull: number, drop: number, seed = 0.6, seed2 = 0.3) => glyphPathPosition(home, target, seed, seed2, pull, drop);
    expect(at(0, 0)).toEqual(home);
    expect(at(1, 0)).toEqual(target);
    expect(at(1, 1)).toEqual(home);
    // Arrival and the start of the fall meet the hold without a jump.
    const holdStart = at(1, 0), fallStart = at(1, 1e-6);
    expect(Math.hypot(...fallStart.map((value, index) => value - holdStart[index]))).toBeLessThan(1e-6);
    // Until the dots peel off home, the glyph sags as one rigid piece, so no column smears.
    for (const drop of [0.1, 0.2, GLYPH_PATH.returnStart]) {
      const a = at(1, drop, 0), b = at(1, drop, 0.99, 0.9);
      expect(a[1]).toBeLessThan(target[1]);
      expect(b).toEqual(a);
    }
    // No step larger than a 240 Hz frame of a fast flight anywhere along the path.
    let previous = at(0, 0);
    const steps = 2000;
    for (let index = 1; index <= steps; index++) {
      const t = index / steps * 2;
      const point = t <= 1 ? at(t, 0) : at(1, t - 1);
      expect(Math.hypot(...point.map((value, axis) => value - previous[axis]))).toBeLessThan(1);
      previous = point;
    }
  });
});
