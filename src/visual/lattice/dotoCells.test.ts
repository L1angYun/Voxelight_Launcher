import { describe, expect, it } from "vitest";
import {
  DOTO_ADVANCE_CELLS,
  DOTO_GLYPHS,
  DOTO_GRID_HEIGHT,
  DOTO_GRID_WIDTH,
} from "./dotoCells";

const REQUIRED = [
  "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
  "%", ".", ":", "/", "-", " ",
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ",
];

const TABLE = DOTO_GLYPHS as Readonly<Record<string, readonly (readonly [number, number])[]>>;

describe("Doto cell table", () => {
  it("keeps Doto's 5-column grid and the eight rows the readout block reserves", () => {
    expect(DOTO_GRID_WIDTH).toBe(5);
    // matrix-digits.css fixes the readout block to eight cells; the table keeps
    // the descender row (period, colon and Q) so the SVG and the block agree.
    expect(DOTO_GRID_HEIGHT).toBe(8);
    expect(DOTO_ADVANCE_CELLS).toBe(6);
  });

  it("matches the plan's lit-cell counts for the readout figures", () => {
    expect(DOTO_GLYPHS["0"]).toHaveLength(12);
    expect(DOTO_GLYPHS["5"]).toHaveLength(18);
  });

  it("covers every glyph the readouts can draw", () => {
    for (const char of REQUIRED) expect(TABLE).toHaveProperty(char);
    expect(TABLE[" "]).toEqual([]);
    for (const char of REQUIRED.filter(char => char !== " ")) {
      expect(TABLE[char].length, char).toBeGreaterThan(0);
    }
  });

  it("keeps every lit cell inside the grid, unique and integral", () => {
    for (const [char, cells] of Object.entries(DOTO_GLYPHS)) {
      const seen = new Set<string>();
      for (const [column, row] of cells) {
        expect(Number.isInteger(column), `${char} column`).toBe(true);
        expect(Number.isInteger(row), `${char} row`).toBe(true);
        expect(column, `${char} column`).toBeGreaterThanOrEqual(0);
        expect(column, `${char} column`).toBeLessThan(DOTO_GRID_WIDTH);
        expect(row, `${char} row`).toBeGreaterThanOrEqual(0);
        expect(row, `${char} row`).toBeLessThan(DOTO_GRID_HEIGHT);
        const key = `${column},${row}`;
        expect(seen.has(key), `${char} repeats cell ${key}`).toBe(false);
        seen.add(key);
      }
    }
  });

  it("keeps the cap glyphs inside the 5x7 cap matrix", () => {
    // Only the three punctuation/letter glyphs that reach below the baseline
    // may use the extra row; everything the readouts use for figures stays in
    // the 7-row cap box the design plan specifies.
    const descenders = new Set([".", ":", "Q"]);
    for (const [char, cells] of Object.entries(DOTO_GLYPHS)) {
      if (descenders.has(char)) continue;
      for (const [, row] of cells) expect(row, char).toBeLessThan(7);
    }
  });
});
