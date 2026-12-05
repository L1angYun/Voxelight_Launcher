// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { DOTO_ADVANCE_CELLS, DOTO_GLYPHS } from "../../visual/lattice/dotoCells";
import {
  WORDMARK_CELL_COUNT,
  WORDMARK_COLUMNS,
  WORDMARK_FADE_END_MS,
  WORDMARK_FALL_END_MS,
  WORDMARK_FALL_START_MS,
  WORDMARK_HOLD_MS,
  WORDMARK_ROWS,
  WORDMARK_SWEEP_END_MS,
  WORDMARK_SWEEP_START_MS,
  buildWordmarkPalette,
  createWordmarkPainter,
  evaluateWordmark,
  layoutWordmark,
  wordmarkCells,
  wordmarkFront,
  wordmarkPhase,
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

  it("places a large matrix that fits 1440 and 1050, with every landing cell on the 22 px world lattice", () => {
    const wide = layoutWordmark(1440, 930);
    expect(wide.pitch).toBe(22);
    expect(wide.dot).toBe(14);
    expect(wide.bounds.left).toBeGreaterThanOrEqual(0);
    expect(wide.bounds.left + wide.bounds.width).toBeLessThanOrEqual(1440);

    const narrow = layoutWordmark(1050, 720, "static");
    expect(narrow.pitch).toBe(16);
    expect(narrow.dot).toBe(10);
    expect(narrow.bounds.left + narrow.bounds.width).toBeLessThanOrEqual(1050);
    // The static layout sits above the character and dock.
    expect(narrow.originY).toBeLessThan(layoutWordmark(1050, 720).originY);

    for (const layout of [wide, narrow]) {
      for (const cell of layout.cells) {
        expect((cell.landingX - 11) % 22).toBe(0);
        expect(cell.landingY).toBeGreaterThanOrEqual(Math.round(layout.hostHeight * 0.47));
        expect(cell.landingY).toBeLessThanOrEqual(Math.round(layout.hostHeight * 0.82));
      }
    }
  });
});

describe("L-21 light-sweep timeline", () => {
  it("keeps dim dots on the first visual frame and lights them left to right", () => {
    const { cells } = layoutWordmark(1440, 930);
    const atZero = evaluateWordmark(cells, { timeMs: 0 });
    expect(atZero.every(dot => dot.lit === 0 && dot.alpha > 0.3)).toBe(true);
    expect(atZero.every(dot => dot.size > 8)).toBe(true);

    expect(wordmarkFront(0)).toBe(-2);
    expect(wordmarkFront(WORDMARK_SWEEP_START_MS)).toBe(-2);
    expect(wordmarkFront(WORDMARK_SWEEP_END_MS)).toBe(WORDMARK_COLUMNS + 1);

    const atStart = evaluateWordmark(cells, { timeMs: WORDMARK_SWEEP_START_MS });
    expect(atStart.every(dot => dot.lit === 0)).toBe(true);
    const mid = evaluateWordmark(cells, { timeMs: (WORDMARK_SWEEP_START_MS + WORDMARK_SWEEP_END_MS) / 2 });
    const litColumns = mid.filter(dot => dot.lit > 0).map(dot => dot.col);
    expect(litColumns.length).toBeGreaterThan(0);
    expect(Math.max(...litColumns)).toBeLessThan(WORDMARK_COLUMNS - 2);
    const atEnd = evaluateWordmark(cells, { timeMs: WORDMARK_SWEEP_END_MS });
    expect(atEnd.every(dot => dot.lit >= 0.999)).toBe(true);
    expect(atEnd.filter(dot => dot.lit >= 0.999)).toHaveLength(WORDMARK_CELL_COUNT);
  });

  it("holds the fully lit word for 420 ms, then lands every cell on its own lattice target", () => {
    expect(WORDMARK_HOLD_MS).toBe(420);
    expect(WORDMARK_HOLD_MS).toBeGreaterThanOrEqual(400);
    expect(wordmarkPhase(WORDMARK_SWEEP_END_MS)).toBe("hold");
    expect(wordmarkPhase(WORDMARK_FALL_START_MS)).toBe("fall");

    const { cells } = layoutWordmark(1440, 930);
    const held = evaluateWordmark(cells, { timeMs: WORDMARK_FALL_START_MS - 1 });
    expect(held.every(dot => dot.lit >= 0.999 && dot.fall === 0)).toBe(true);

    const landed = evaluateWordmark(cells, { timeMs: WORDMARK_FALL_END_MS });
    expect(landed.every(dot => dot.landed)).toBe(true);
    landed.forEach((dot, index) => {
      expect(dot.x).toBe(cells[index].landingX);
      expect(dot.y).toBe(cells[index].landingY);
      expect(dot.size).toBeLessThan(4);
    });
    // Nothing vanished where it stood: every dot is at its landing target, not at its word cell.
    expect(landed.some((dot, index) => dot.x !== cells[index].x || dot.y !== cells[index].y)).toBe(true);

    const cooled = evaluateWordmark(cells, { timeMs: WORDMARK_FADE_END_MS });
    expect(WORDMARK_FADE_END_MS).toBe(WORDMARK_FALL_END_MS + 400);
    expect(cooled.every(dot => dot.alpha === 0)).toBe(true);
  });

  it("fades on skip without moving the word, and uses the instance-icon warm/cold row light", () => {
    const { cells } = layoutWordmark(1440, 930);
    const normal = evaluateWordmark(cells, { timeMs: 200 });
    const skipped = evaluateWordmark(cells, { timeMs: 200, skip: 0.5 });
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
      fillStyle: "", globalCompositeOperation: "source-over",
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

    const dim = painter.paint(intro(0));
    expect(dim).toMatchObject({ active: true, phase: "dim", cells: 125, lit: 0, visible: 125, landed: 0 });
    const hold = painter.paint(intro(WORDMARK_SWEEP_END_MS));
    expect(hold).toMatchObject({ active: true, phase: "hold", lit: 125, landed: 0 });
    expect(hold.firstFullAt).toBe(WORDMARK_SWEEP_END_MS);
    const fall = painter.paint(intro(WORDMARK_FALL_END_MS));
    expect(fall).toMatchObject({ active: true, phase: "fall", lit: 125, landed: 125 });
    const done = painter.paint(intro(WORDMARK_FALL_END_MS + 400));
    expect(done.phase).toBe("done");
    expect(done.visible).toBe(0);

    painter.dispose();
    expect(host.querySelector(".world-scene__wordmark")).toBeNull();
  });
});
