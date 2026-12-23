// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { MOTION } from "../../design/motion";
import { breakIntoPieces, CRUMBLE_CELL, type Ink } from "./crumble";
import { seededRandom } from "./dots";

function ink(width: number, height: number, inked: (x: number, y: number) => boolean): Ink {
  const data = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y += 1) for (let x = 0; x < width; x += 1) {
    if (inked(x, y)) data.set([10, 120, 240, 255], (y * width + x) * 4);
  }
  return { width, height, data };
}

describe("a row that falls apart", () => {
  it("turns only what was drawn into pieces, where it was and in its colour", () => {
    const pieces = breakIntoPieces(ink(40, 10, (x, y) => x === 7 && y === 2), { x: 100, y: 50 }, 0, 1000, seededRandom(1));
    expect(pieces).toHaveLength(1);
    expect(pieces[0]).toMatchObject({ x: 100 + 7.5 * CRUMBLE_CELL, y: 50 + 2.5 * CRUMBLE_CELL, colour: "rgb(10 120 240 / 1.00)" });
    expect(breakIntoPieces(ink(40, 10, () => false), { x: 0, y: 0 }, 0, 1000, seededRandom(1))).toEqual([]);
  });

  it("lets each piece go when the light passes it, after its row's own start", () => {
    const pieces = breakIntoPieces(ink(100, 1, () => true), { x: 0, y: 0 }, 200, 1000, () => 0);
    const starts = pieces.map(piece => piece.at);
    expect(starts).toEqual([...starts].sort((left, right) => left - right));
    expect(starts[0]).toBeGreaterThanOrEqual(200);
    expect(starts[99]).toBeLessThanOrEqual(200 + MOTION.crumble.waveMs);
  });

  it("thins a crowded row evenly instead of dropping one side of it", () => {
    const pieces = breakIntoPieces(ink(200, 20, () => true), { x: 0, y: 0 }, 0, 400, seededRandom(3));
    expect(pieces.length).toBeGreaterThan(300);
    expect(pieces.length).toBeLessThan(500);
    const right = pieces.filter(piece => piece.x > 100 * CRUMBLE_CELL).length / pieces.length;
    expect(right).toBeGreaterThan(.4);
    expect(right).toBeLessThan(.6);
  });
});
