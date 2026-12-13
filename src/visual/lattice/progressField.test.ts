import { afterEach, describe, expect, it, vi } from "vitest";
import { filledColumns, LatticeProgressField, progressGrid, type ProgressContext } from "./progressField";

const palette = { gas: "gas", lit: "lit" };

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
    // Two rows at most: both land inside the solid bar that takes them in.
    expect(progressGrid(300, 32, dpr)).toMatchObject({ rows: 2, pitchDp });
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

  it("only drifts while the total is unknown", () => {
    const field = build(0.5);
    field.setDrifting();
    run(field, 1);
    expect(field.targetColumns).toBe(0);
    expect(field.solidCount).toBe(0);
    expect(field.step(1 / 60)).toBe(true);
  });

  it("builds and dissolves whole columns as progress changes", () => {
    const field = build(0);
    expect(field.dotCount).toBe(100);
    field.setTarget(0.5);
    run(field, 5);
    expect(field.solidCount).toBe(50);
    expect(field.lockedCount).toBe(50);
    field.setTarget(0.25);
    run(field, 3);
    expect(field.solidCount).toBe(24);
    expect(field.lockedCount).toBe(24);
  });

  it("freezes in place when paused and uses no more animation frames until resumed", () => {
    const field = build(0);
    field.setTarget(0.5);
    expect(field.step(1 / 60)).toBe(true);
    const locked = field.lockedCount;
    field.setPaused(true);
    expect(field.lockedCount).toBe(locked);
    expect(field.step(1 / 60)).toBe(false);
    field.setPaused(false);
    expect(field.step(1 / 60)).toBe(true);
  });

  it("leaves the done share to the bar: drifting dots at 34%, then dots flying into it", () => {
    const field = build(0.5, 1.5);
    const { context, fills } = recorder();
    field.draw(context, palette);
    expect(fills.map(fill => [fill.colour, fill.alpha])).toEqual([["gas", 0.34]]);
    field.setTarget(0.9);
    let converged = false;
    for (let frame = 0; frame < 150; frame += 1) {
      field.step(1 / 60);
      field.draw(context, palette);
      expect(fills.length).toBeLessThanOrEqual(2);
      converged ||= fills.some(fill => fill.colour === "lit" && fill.path.arcs.length > 0);
    }
    expect(converged).toBe(true);
    // Dots that arrived are under the bar and no longer drawn.
    run(field, 4);
    field.draw(context, palette);
    expect(fills.map(fill => fill.colour)).toEqual(["gas"]);
    expect(context.globalAlpha).toBe(1);
  });
});
