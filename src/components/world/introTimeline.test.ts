// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { MOTION } from "../../design/motion";
import {
  CONSOLE_REVEAL_SETTLE_MS,
  WORDMARK_CELL_COUNT,
  WORDMARK_COLUMNS,
  WORDMARK_ROWS,
  evaluateDot,
  evaluateWordmark,
  introKeepsHomeWarm,
  introStageAt,
  layoutWordmark,
} from "./introTimeline";

describe("introTimeline", () => {
  it("lays out VOXELIGHT as 51 columns, 7 rows, 127 lit cells with proportional I and empty gaps", () => {
    const layout = layoutWordmark(1440, 930);
    expect(layout.columns).toBe(51);
    expect(layout.rows).toBe(7);
    expect(layout.cells).toHaveLength(127);
    expect(WORDMARK_COLUMNS).toBe(51);
    expect(WORDMARK_ROWS).toBe(7);
    expect(WORDMARK_CELL_COUNT).toBe(127);

    const occupiedCols = new Set(layout.cells.map((c) => c.col));
    // Gaps after V(0..4), O(6..10), X(12..16), E(18..22), L(24..28), I(30..32), G(34..38), H(40..44), T(46..50)
    for (const gapCol of [5, 11, 17, 23, 29, 33, 39, 45]) {
      expect(occupiedCols.has(gapCol), `gap column ${gapCol}`).toBe(false);
    }
    // Letter I occupies 3 columns (30, 31, 32)
    expect(occupiedCols.has(30)).toBe(true);
    expect(occupiedCols.has(31)).toBe(true);
    expect(occupiedCols.has(32)).toBe(true);
    expect(layout.bounds.width).toBe(554 + 16);
    expect(layout.bounds.height).toBe(70 + 16);
  });

  it("places every cell on the 11 px lattice and every even/even cell on a 22 px backdrop dot", () => {
    for (const [hostW, hostH] of [[1440, 930], [1051, 721], [1280, 720]] as const) {
      const layout = layoutWordmark(hostW, hostH);
      expect((layout.originX - 11) % 22).toBe(0);
      expect((layout.originY - 11) % 22).toBe(0);
      for (const cell of layout.cells) {
        expect(cell.x).toBe(layout.originX + cell.col * 11);
        expect(cell.y).toBe(layout.originY + cell.row * 11);
        if (cell.col % 2 === 0 && cell.row % 2 === 0) {
          expect((cell.x - 11) % 22).toBe(0);
          expect((cell.y - 11) % 22).toBe(0);
        }
      }
    }
  });

  it("keeps the Home reveal warm through every stage until the intro closes", () => {
    for (const stage of ["pending", "word", "world", "character", "console", "skip"] as const) {
      expect(introKeepsHomeWarm(stage), stage).toBe(true);
    }
    expect(introKeepsHomeWarm("off")).toBe(false);
  });

  it("derives stage boundaries from MOTION.intro", () => {
    expect(introStageAt(0)).toBe("word");
    expect(introStageAt(MOTION.intro.worldStartMs - 1)).toBe("word");
    expect(introStageAt(MOTION.intro.worldStartMs)).toBe("world");
    expect(introStageAt(MOTION.intro.characterStartMs)).toBe("character");
    expect(introStageAt(MOTION.intro.consoleStartMs)).toBe("console");
    // The launch flag stays on until the console's 300 ms rise has painted
    // fully, plus the compositor settle frames.
    expect(introStageAt(MOTION.intro.endMs)).toBe("console");
    expect(introStageAt(MOTION.intro.endMs + CONSOLE_REVEAL_SETTLE_MS)).toBe("off");
  });

  it("gives a late cold console paint its reveal time within the hard intro deadline", () => {
    const { consoleStartMs, endMs, deadlineMs } = MOTION.intro;
    const latePaint = consoleStartMs + 100;
    expect(introStageAt(endMs, latePaint)).toBe("console");
    expect(introStageAt(endMs + 100 + CONSOLE_REVEAL_SETTLE_MS, latePaint)).toBe("off");
    expect(introStageAt(deadlineMs, deadlineMs - 150)).toBe("off");
  });

  it("keeps the opening beats in order: one sweep, the word gone before the world, launch before the deadline", () => {
    const m = MOTION.intro;
    const formedAt = m.restMs + m.formStaggerMs + m.dotMs;
    const leftAt = m.leaveStartMs + m.leaveStaggerMs + m.leaveDotMs;
    expect(m.sweepStartMs).toBeLessThan(formedAt);
    expect(m.sweepStartMs + m.sweepMs).toBeLessThanOrEqual(m.leaveStartMs);
    expect(m.worldStartMs).toBeGreaterThanOrEqual(m.leaveStartMs + m.leaveStaggerMs + .75 * m.leaveDotMs);
    expect(m.worldStartMs).toBeLessThan(leftAt + m.worldMs);
    expect(m.worldStartMs).toBeLessThan(m.characterStartMs);
    expect(m.characterStartMs).toBeLessThan(m.consoleStartMs);
    expect(m.consoleStartMs).toBeLessThan(m.endMs);
    expect(m.endMs).toBeLessThan(m.deadlineMs);
  });

  it("evaluates dot lifecycle at rest, forming, sweep hold, and leaving with constant positions", () => {
    const layout = layoutWordmark(1440, 930);
    const atRest = evaluateWordmark(layout.cells, 0);
    expect(atRest.every((d) => d.alpha === 0 && d.size === MOTION.intro.restDotPx)).toBe(true);

    const atStart = evaluateWordmark(layout.cells, MOTION.intro.restMs);
    expect(atStart.every((d) => d.alpha === 0)).toBe(true);

    const formedAt = MOTION.intro.restMs + MOTION.intro.formStaggerMs + MOTION.intro.dotMs;
    const leftAt = MOTION.intro.leaveStartMs + MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs;
    const atFormed = evaluateWordmark(layout.cells, formedAt);
    expect(atFormed.every((d) => Math.abs(d.size - MOTION.intro.dotPx) < 1e-6 && d.radius === 1)).toBe(true);
    expect(atFormed.every((d) => Math.abs(d.alpha - MOTION.intro.inkAlpha) < 1e-6)).toBe(true);

    const atHoldEnd = evaluateWordmark(layout.cells, MOTION.intro.leaveStartMs);
    expect(atHoldEnd.every((d) => Math.abs(d.accentMix - MOTION.intro.accentRest) < 1e-4)).toBe(true);

    const atLeft = evaluateWordmark(layout.cells, leftAt);
    expect(atLeft.every((d) => Math.abs(d.size - MOTION.intro.restDotPx) < 1e-6 && d.alpha === 0)).toBe(true);

    // Positions never translate across time.
    for (const t of [0, MOTION.intro.restMs, 400, formedAt, MOTION.intro.sweepStartMs + 100, MOTION.intro.leaveStartMs, MOTION.intro.leaveStartMs + 150, leftAt]) {
      const frame = evaluateWordmark(layout.cells, t);
      frame.forEach((dot, idx) => {
        expect(dot.x).toBe(layout.cells[idx].x);
        expect(dot.y).toBe(layout.cells[idx].y);
      });
    }
  });

  it("grows monotonically during forming and fades cleanly on skip", () => {
    const layout = layoutWordmark(1440, 930);
    const cell = layout.cells[0];
    let prevSize = 0;
    for (let t = 150; t <= 680; t += 20) {
      const dot = evaluateDot(cell, t);
      expect(dot.size).toBeGreaterThanOrEqual(prevSize - 1e-9);
      prevSize = dot.size;
    }
    const midHold = evaluateDot(cell, 900);
    const skipMid = evaluateDot(cell, 900, MOTION.intro.skipMs * 0.5);
    const skipEnd = evaluateDot(cell, 900, MOTION.intro.skipMs);
    expect(skipMid.alpha).toBeGreaterThan(0);
    expect(skipMid.alpha).toBeLessThan(midHold.alpha);
    expect(skipEnd.alpha).toBe(0);
  });
});
