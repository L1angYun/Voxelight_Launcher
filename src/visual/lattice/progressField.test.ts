import { afterEach, describe, expect, it, vi } from "vitest";
import { filledColumns, LatticeProgressField, progressGrid, scanContains, type ProgressContext } from "./progressField";

const palette = { gas: "gas", solid: "solid", flash: "flash" };

afterEach(() => vi.unstubAllGlobals());

function recorder() {
  class Path {
    rects: number[][] = [];
    arcs: number[][] = [];
    rect(...args: number[]) { this.rects.push(args); }
    moveTo() {}
    arc(...args: number[]) { this.arcs.push(args); }
  }
  vi.stubGlobal("Path2D", Path);
  const fills: { path: Path; alpha: number; colour: string }[] = [];
  const context: ProgressContext = {
    fillStyle: "", globalAlpha: 1, clearRect() { fills.length = 0; },
    fill(path?: unknown) { fills.push({ path: path as Path, alpha: this.globalAlpha, colour: String(this.fillStyle) }); },
  };
  return { context, fills };
}

function build(fraction: number, dpr = 1) {
  const field = new LatticeProgressField(3);
  field.resize(300, 32, dpr);
  field.setTarget(fraction);
  field.settle();
  return field;
}

function run(field: LatticeProgressField, seconds: number) {
  for (let frame = 0; frame < seconds * 60; frame += 1) field.step(1 / 60);
}

describe("progress point field", () => {
  it.each([[1, 6], [1.25, 8], [1.5, 9], [2, 12]])("uses 6 CSS px snapped pitch at DPR %s", (dpr, pitchDp) => {
    expect(progressGrid(300, 20, dpr)).toMatchObject({ rows: 2, pitchDp });
    expect(progressGrid(300, 32, dpr)).toMatchObject({ rows: 3, pitchDp });
    expect(progressGrid(300, 20, dpr, true).rows).toBe(1);
  });

  it("fits whole columns, leaving at most one pixel of asymmetry at the edges", () => {
    const grid = progressGrid(300, 32, 1.25);
    expect(grid.columns).toBe(46);
    const distanceBetweenCenters = (grid.columns - 1) * grid.pitchDp;
    expect(Math.abs(grid.x - (375 - grid.x - distanceBetweenCenters))).toBeLessThanOrEqual(1);
  });

  it("builds a column only when its whole share is done", () => {
    expect(filledColumns(0, 40)).toBe(0);
    expect(filledColumns(1, 40)).toBe(40);
    expect(filledColumns(0.5, 42)).toBe(21);
    expect(filledColumns(0.999, 40)).toBe(39);
    expect(filledColumns(2, 40)).toBe(40);
    expect(filledColumns(-1, 40)).toBe(0);
    expect(filledColumns(Number.NaN, 40)).toBe(0);
  });

  it("sweeps a band across the columns while the total is unknown", () => {
    const lit = (seconds: number) =>
      Array.from({ length: 40 }, (_, column) => scanContains(column, 40, seconds)).filter(Boolean).length;
    expect(lit(0)).toBe(0);
    expect(lit(1.5556)).toBeGreaterThan(5);
    expect(lit(1.5556)).toBeLessThan(14);
    const field = build(0.5);
    field.setScanning();
    field.settle();
    expect(field.targetColumns).toBe(0);
    run(field, 1);
    expect(field.solidCount).toBeGreaterThan(0);
  });

  it("builds and dissolves whole columns as progress changes", () => {
    const field = build(0);
    expect(field.dotCount).toBe(150);
    field.setTarget(0.5);
    run(field, 5);
    expect(field.solidCount).toBe(75);
    expect(field.lockedCount).toBe(75);
    field.setTarget(0.25);
    run(field, 3);
    expect(field.solidCount).toBe(36);
    expect(field.lockedCount).toBe(36);
  });

  it("settles when paused and uses no more animation frames until resumed", () => {
    const field = build(0);
    field.setTarget(0.5);
    expect(field.step(1 / 60)).toBe(true);
    field.setPaused(true);
    expect(field.lockedCount).toBe(75);
    expect(field.step(1 / 60)).toBe(false);
    field.setPaused(false);
    expect(field.step(1 / 60)).toBe(true);
  });

  it("draws gas at 34% and integer squares with up to three fills while locking", () => {
    const field = build(0.5, 1.5);
    const { context, fills } = recorder();
    field.draw(context, palette);
    expect(fills.map(fill => [fill.colour, fill.alpha])).toEqual([["gas", 0.34], ["solid", 1]]);
    expect(fills[1].path.rects).toHaveLength(75);
    expect(fills[1].path.rects.every(([x, y, w, h]) => Number.isInteger(x) && Number.isInteger(y) && w === 3 && h === 3)).toBe(true);
    field.setTarget(0.9);
    let flashed = false, converged = false;
    for (let frame = 0; frame < 150; frame += 1) {
      field.step(1 / 60);
      field.draw(context, palette);
      expect(fills.length).toBeLessThanOrEqual(3);
      flashed ||= fills.some(fill => fill.colour === "flash" && fill.path.rects.length > 0);
      converged ||= fills.some(fill => fill.colour === "solid" && fill.path.arcs.length > 0);
    }
    expect(flashed).toBe(true);
    expect(converged).toBe(true);
    expect(context.globalAlpha).toBe(1);
  });
});
