// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { DOTO_ADVANCE_CELLS, DOTO_GLYPHS } from "../../visual/lattice/dotoCells";
import {
  WORDMARK_CELL_COUNT,
  WORDMARK_COLUMNS,
  WORDMARK_FADE_END_MS,
  WORDMARK_FALL_START_MS,
  WORDMARK_FIRST_LANDING_MS,
  WORDMARK_GATHER_END_MS,
  WORDMARK_GATHER_START_MS,
  WORDMARK_HOLD_MS,
  WORDMARK_LAND_END_MS,
  WORDMARK_ROWS,
  buildWordmarkPalette,
  createWordmarkPainter,
  evaluateWordmark,
  layoutWordmark,
  wordmarkCells,
  wordmarkFront,
  wordmarkPhase,
  wordmarkTrail,
} from "./wordmarkPainter";
import type { WorldIntroFrame } from "./worldDirector";

const intro = (timeMs: number, skip = 0): WorldIntroFrame => ({
  active: true,
  mode: "cold",
  timeMs,
  sweep: 0,
  fall: 0,
  skip,
});

const palette = buildWordmarkPalette({
  light: false,
  ink: { r: 239, g: 237, b: 233, a: 1 },
  warm: { r: 197, g: 166, b: 139, a: 1 },
  cold: { r: 168, g: 175, b: 206, a: 1 },
  terrain: { r: 236, g: 231, b: 218, a: 0.12 },
});

afterEach(() => {
  vi.restoreAllMocks();
  document.body.replaceChildren();
});

describe("L-21 wordmark cells from Doto", () => {
  it("builds VOXELIGHT from the exported Doto cells on Doto's 6-cell advance", () => {
    const cells = wordmarkCells();
    expect(WORDMARK_COLUMNS).toBe(53);
    expect(WORDMARK_ROWS).toBe(8);
    expect(WORDMARK_CELL_COUNT).toBe(125);
    expect(cells).toHaveLength(125);

    const letters = [..."VOXELIGHT"];
    for (const [index, letter] of letters.entries()) {
      const expected = DOTO_GLYPHS[letter as keyof typeof DOTO_GLYPHS]
        .map(([col, row]) => `${col + index * DOTO_ADVANCE_CELLS},${row}`)
        .sort();
      const actual = cells.filter(cell => cell.letter === letter).map(cell => `${cell.col},${cell.row}`).sort();
      expect(actual).toEqual(expected);
    }
    // Doto's advance leaves one empty sidebearing column between letters.
    const occupied = new Set(cells.map(cell => cell.col));
    for (const gap of [5, 11, 17, 23, 29, 35, 41, 47]) expect(occupied.has(gap)).toBe(false);
    expect(cells.every(cell => cell.row < WORDMARK_ROWS)).toBe(true);
  });

  it("places a large matrix that fits 1440 and 1050, and paints across the whole host", () => {
    const wide = layoutWordmark(1440, 930);
    expect(wide.pitch).toBe(22);
    expect(wide.dot).toBe(14);
    expect(wide.bounds.left).toBeGreaterThanOrEqual(0);
    expect(wide.bounds.left + wide.bounds.width).toBeLessThanOrEqual(1440);
    // The dots fly between the terrain and the word, so the canvas is the host.
    expect(wide.canvas).toEqual({ left: 0, top: 0, width: 1440, height: 930 });

    const narrow = layoutWordmark(1050, 720, "static");
    expect(narrow.pitch).toBe(16);
    expect(narrow.dot).toBe(10);
    expect(narrow.bounds.left + narrow.bounds.width).toBeLessThanOrEqual(1050);
    // The static layout sits above the character and dock.
    expect(narrow.originY).toBeLessThan(layoutWordmark(1050, 720).originY);
  });
});

describe("L-21 terrain uprising timeline", () => {
  const { cells } = layoutWordmark(1440, 930);
  const ground = { hostWidth: 1440, hostHeight: 930, anchor: { x: 920, y: 640 } };

  it("starts every dot as a faint seed low in the terrain, then lifts them into the word left to right", () => {
    const atZero = evaluateWordmark(cells, { timeMs: 0 }, ground);
    expect(atZero.every(dot => dot.lit === 0 && !dot.moving)).toBe(true);
    // Seeds sit in the lower part of the frame, below the word.
    expect(atZero.every(dot => dot.y >= 930 * .6 - 1)).toBe(true);
    const seeded = evaluateWordmark(cells, { timeMs: WORDMARK_GATHER_START_MS + 1 }, ground);
    expect(seeded.every(dot => dot.alpha > 0 && dot.alpha < .3 && dot.size < dot.dot)).toBe(true);

    expect(wordmarkFront(0)).toBe(-2);
    expect(wordmarkFront(WORDMARK_GATHER_END_MS)).toBeGreaterThanOrEqual(WORDMARK_COLUMNS - 1);
    expect(wordmarkPhase(0)).toBe("gather");

    const mid = evaluateWordmark(cells, { timeMs: (WORDMARK_GATHER_START_MS + WORDMARK_GATHER_END_MS) / 2 + 100 }, ground);
    const litColumns = mid.filter(dot => dot.lit > 0).map(dot => dot.col);
    const unlitColumns = mid.filter(dot => dot.lit === 0).map(dot => dot.col);
    expect(litColumns.length).toBeGreaterThan(0);
    expect(unlitColumns.length).toBeGreaterThan(0);
    // The arrival front runs left to right.
    expect(Math.min(...litColumns)).toBeLessThan(Math.max(...unlitColumns));
    expect(mid.some(dot => dot.moving)).toBe(true);

    const formed = evaluateWordmark(cells, { timeMs: WORDMARK_GATHER_END_MS }, ground);
    expect(formed.filter(dot => dot.lit >= .999)).toHaveLength(WORDMARK_CELL_COUNT);
    formed.forEach((dot, index) => {
      expect(dot.x).toBe(cells[index].x);
      expect(dot.y).toBe(cells[index].y);
    });
  });

  it("lifts each dot along a continuous path, with no jump between frames", () => {
    let previous = evaluateWordmark(cells, { timeMs: 0 }, ground);
    // Fast (the lift leaves the ground at up to ~6 px/ms) but continuous.
    for (let t = 2; t <= WORDMARK_FADE_END_MS; t += 2) {
      const next = evaluateWordmark(cells, { timeMs: t }, ground);
      next.forEach((dot, index) => {
        const step = Math.hypot(dot.x - previous[index].x, dot.y - previous[index].y);
        expect(step, `cell ${index} at ${t}`).toBeLessThan(16);
      });
      previous = next;
    }
  });

  it("holds the lit word, then drops every dot with gravity onto the island", () => {
    expect(WORDMARK_HOLD_MS).toBeGreaterThanOrEqual(400);
    expect(wordmarkPhase(WORDMARK_GATHER_END_MS)).toBe("hold");
    expect(wordmarkPhase(WORDMARK_FALL_START_MS)).toBe("fall");
    expect(wordmarkPhase(WORDMARK_LAND_END_MS)).toBe("settle");
    expect(wordmarkPhase(WORDMARK_FADE_END_MS)).toBe("done");

    const held = evaluateWordmark(cells, { timeMs: WORDMARK_FALL_START_MS - 1 }, ground);
    expect(held.every(dot => dot.lit >= .999 && !dot.moving && dot.heat === 0)).toBe(true);

    // Gravity: the first part of the drop covers less ground than the last.
    const index = 0;
    const at = (t: number) => evaluateWordmark([cells[index]], { timeMs: t }, ground)[0];
    const fallAt = WORDMARK_FALL_START_MS + 30;
    const early = at(fallAt + 60).y - at(fallAt).y;
    const late = at(fallAt + 240).y - at(fallAt + 180).y;
    expect(late).toBeGreaterThan(early);

    const landed = evaluateWordmark(cells, { timeMs: WORDMARK_LAND_END_MS }, ground);
    expect(landed.every(dot => dot.landed)).toBe(true);
    // Every dot comes down around the island's top, flattened to the ground plane.
    for (const dot of landed) {
      expect(Math.abs(dot.x - 920)).toBeLessThanOrEqual(240);
      expect(Math.abs(dot.y - 650)).toBeLessThanOrEqual(240 * .28 + 1);
    }
    expect(landed.some(dot => dot.ringAlpha > 0)).toBe(true);
    expect(WORDMARK_FIRST_LANDING_MS).toBeLessThan(WORDMARK_LAND_END_MS);

    const cooled = evaluateWordmark(cells, { timeMs: WORDMARK_FADE_END_MS }, ground);
    expect(cooled.every(dot => dot.alpha === 0 && dot.ringAlpha === 0)).toBe(true);
  });

  it("heats falling dots toward the accent and draws streaks only while they move", () => {
    const falling = evaluateWordmark(cells, { timeMs: WORDMARK_FALL_START_MS + 200 }, ground);
    const moving = falling.filter(dot => dot.moving);
    expect(moving.length).toBeGreaterThan(0);
    expect(moving.every(dot => dot.heat > 0)).toBe(true);
    expect(wordmarkTrail(cells[0], WORDMARK_FALL_START_MS + 200, ground).length).toBeGreaterThan(0);
    expect(wordmarkTrail(cells[0], WORDMARK_FALL_START_MS - 50, ground)).toHaveLength(0);
  });

  it("fades on skip without moving the dots, and uses the instance-icon warm/cold row light", () => {
    const normal = evaluateWordmark(cells, { timeMs: 200 }, ground);
    const skipped = evaluateWordmark(cells, { timeMs: 200, skip: 0.5 }, ground);
    normal.forEach((dot, index) => {
      expect(skipped[index].x).toBe(dot.x);
      expect(skipped[index].y).toBe(dot.y);
      expect(skipped[index].alpha).toBeCloseTo(dot.alpha * 0.5, 6);
    });

    const top = palette.rows[0];
    const bottom = palette.rows[WORDMARK_ROWS - 1];
    expect(top.r - top.b).toBeGreaterThan(bottom.r - bottom.b);
  });
});

describe("L-21 wordmark painter", () => {
  function contextStub() {
    const gradient = { addColorStop: vi.fn() };
    return {
      setTransform: vi.fn(), clearRect: vi.fn(), createLinearGradient: vi.fn(() => gradient),
      fillRect: vi.fn(), save: vi.fn(), restore: vi.fn(), beginPath: vi.fn(), arc: vi.fn(), fill: vi.fn(),
      ellipse: vi.fn(), stroke: vi.fn(),
      fillStyle: "", strokeStyle: "", lineWidth: 1, globalCompositeOperation: "source-over",
    } as unknown as CanvasRenderingContext2D;
  }

  it("paints the director's visual clock without a clock of its own", () => {
    const context = contextStub();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context);
    document.documentElement.style.setProperty("--text-primary", "#efede9");
    document.documentElement.style.setProperty("--optical-warm", "#c5a68b");
    document.documentElement.style.setProperty("--optical-cold", "#a8afce");
    document.documentElement.style.setProperty("--lattice-dot-macro", "rgb(236 231 218 / .12)");
    const host = document.createElement("div");
    document.body.append(host);
    const painter = createWordmarkPainter(host, 1440, 930);
    expect(host.querySelector(".world-scene__wordmark")).not.toBeNull();

    const seed = painter.paint(intro(0));
    expect(seed).toMatchObject({ active: true, phase: "gather", cells: 125, lit: 0, landed: 0 });
    const hold = painter.paint(intro(WORDMARK_GATHER_END_MS));
    expect(hold).toMatchObject({ active: true, phase: "hold", lit: 125, visible: 125, landed: 0 });
    expect(hold.firstFullAt).toBe(WORDMARK_GATHER_END_MS);
    const fall = painter.paint(intro(WORDMARK_FALL_START_MS + 100), { x: 920, y: 640 });
    expect(fall).toMatchObject({ active: true, phase: "fall", lit: 125, landed: 0 });
    const settle = painter.paint(intro(WORDMARK_LAND_END_MS), { x: 920, y: 640 });
    expect(settle).toMatchObject({ active: true, phase: "settle", landed: 125 });
    expect(context.ellipse).toHaveBeenCalled();
    const done = painter.paint(intro(WORDMARK_FADE_END_MS));
    expect(done.phase).toBe("done");
    expect(done.visible).toBe(0);

    painter.dispose();
    expect(host.querySelector(".world-scene__wordmark")).toBeNull();
  });
});
