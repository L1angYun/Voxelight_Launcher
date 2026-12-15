import { afterEach, describe, expect, it, vi } from "vitest";
import { filledColumns, LatticeProgressField, MergeProgressField, mergeTints, progressGrid, type ProgressContext } from "./progressField";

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

const fast = 64 * 1024 * 1024;

function mergeField(rate?: number, motion: "full" | "lite" = "full", random = () => 0.5) {
  const field = new MergeProgressField(random);
  field.resize(480, 32);
  field.setTarget(0.25, "active", motion, rate);
  return field;
}

function advance(field: MergeProgressField, frames: number) {
  for (let i = 0; i < frames; i++) field.step(1 / 60);
}

function mergeRecorder() {
  const marks: { x: number; y: number; r: number; colour: string; alpha: number }[] = [];
  const ends: { x: number; y: number }[] = [];
  const context = {
    globalAlpha: 1, fillStyle: "", beginPath() {}, fill() {},
    clearRect() { marks.length = ends.length = 0; },
    arc(x: number, y: number, r: number) {
      marks.push({ x, y, r, colour: this.fillStyle, alpha: this.globalAlpha });
    },
    lineTo(x: number, y: number) { ends.push({ x, y }); },
  };
  return { context, marks, ends };
}

describe("merge progress", () => {
  it("spawns more at higher rates and brings the first mote home sooner", () => {
    const slow = mergeField(1024 * 1024), quick = mergeField(fast);
    advance(slow, 45);
    advance(quick, 45);
    expect(slow.dotCount).toBeGreaterThan(0);
    expect(quick.dotCount).toBeGreaterThan(slow.dotCount);
    advance(slow, 60);
    advance(quick, 60);
    expect(slow.flash).toBe(0);
    expect(quick.flash).toBeGreaterThan(0);
  });

  it("uses progress velocity without a rate sample and rests when reports stop", () => {
    const field = mergeField();
    expect(field.step(1 / 60)).toBe(false);
    field.setTarget(0.28, "active", "full");
    advance(field, 45);
    expect(field.dotCount).toBeGreaterThan(0);
    advance(field, 500);
    expect(field.dotCount).toBe(0);
    expect(field.flash).toBe(0);
    expect(field.step(1 / 60)).toBe(false);
  });

  it("distinguishes a slow network from an explicitly idle one", () => {
    const slow = mergeField(16 * 1024), idle = mergeField(0);
    advance(slow, 60);
    advance(idle, 60);
    expect(slow.dotCount).toBeGreaterThan(0);
    expect(idle.dotCount).toBe(0);
    expect(idle.step(1 / 60)).toBe(false);
  });

  it.each([1, 1.25, 2])("keeps accelerating motes and their tails ahead of the moving head at DPR %s", dpr => {
    const field = mergeField(fast, "full", () => 0.999);
    field.resize(480, 20, dpr);
    const { context, marks, ends } = mergeRecorder();
    const distances: number[] = [];
    let threads = 0;
    for (let frame = 0; frame < 180; frame++) {
      if (frame === 60) field.setTarget(0.95, "active", "full", fast);
      field.step(1 / 60);
      field.draw(context, palette);
      const head = field.head * 480;
      if (frame < 60 && marks.length) distances.push(marks[0].x / dpr - head);
      for (const point of [...marks, ...ends]) {
        expect(point.x / dpr).toBeGreaterThanOrEqual(head);
        expect(point.x / dpr).toBeLessThanOrEqual(Math.min(480, head + 150));
        expect(Math.abs(point.y / dpr - 10)).toBeLessThanOrEqual(10);
      }
      threads += ends.length;
    }
    expect(threads).toBeGreaterThan(0);
    expect(distances[0]).toBeGreaterThan(149);
    expect(distances[20] - distances[40]).toBeGreaterThan(distances[0] - distances[20]);
    expect(context.globalAlpha).toBe(1);
  });

  it("tints the grey to the published accent and keeps light-theme threads subdued", () => {
    const field = mergeField(fast);
    const { context, marks, ends } = mergeRecorder();
    const gas = "#5c6065", lit = "#0078d4", tints = mergeTints(gas, lit);
    advance(field, 65);
    field.draw(context, { gas, lit, tints, light: true });
    expect(marks.some(m => m.colour === gas)).toBe(true);
    expect(marks.some(m => m.colour !== gas && m.colour !== lit)).toBe(true);
    expect(marks[0].colour).toBe(lit);
    expect(marks[0].alpha).toBeLessThan(0.77);
    expect(ends.length).toBeGreaterThan(0);
  });

  it("recycles the last mote on arrival, flashes, then settles at 100%", () => {
    const field = mergeField(fast);
    advance(field, 10);
    expect(field.dotCount).toBe(1);
    expect(field.flash).toBe(0);
    field.setTarget(1, "done", "full", fast);
    advance(field, 30);
    expect(field.dotCount).toBe(0);
    expect(field.flash).toBeGreaterThan(0);
    advance(field, 120);
    expect(field.head).toBe(1);
    expect(field.flash).toBe(0);
    expect(field.step(1 / 60)).toBe(false);
  });

  it.each([
    [0.25, "paused", "full"], [0.25, "error", "full"], [0.25, "active", "none"],
    [0.25, "unknown", "full"], [null, "active", "full"],
  ] as const)("stops at %s with status %s and motion %s", (fraction, status, motion) => {
    const field = mergeField(fast);
    advance(field, 120);
    expect(field.dotCount).toBeGreaterThan(0);
    field.setTarget(fraction, status, motion, fast);
    advance(field, 120);
    expect(field.dotCount).toBe(0);
    expect(field.flash).toBe(0);
    expect(field.step(1 / 60)).toBe(false);
  });

  it("caps the pool at 22 and limits lite to seven round marks, including a live tier change", () => {
    const field = mergeField(1e12, "full", () => 0.999);
    const { context, marks, ends } = mergeRecorder();
    let peak = 0;
    for (let i = 0; i < 240; i++) {
      field.step(1 / 60);
      peak = Math.max(peak, field.dotCount);
    }
    expect(peak).toBe(22);
    field.setTarget(0.25, "active", "lite", 1e12);
    expect(field.dotCount).toBe(7);
    for (let i = 0; i < 240; i++) {
      field.step(1 / 60);
      field.draw(context, palette);
      expect(marks.length).toBeLessThanOrEqual(7);
      expect(ends).toHaveLength(0);
    }
    expect(field.dotCount).toBeGreaterThan(0);
  });

  it("eases monotonically through late samples, clamps at one and permits a real reset", () => {
    const field = mergeField();
    field.setTarget(0.75, "active", "full");
    advance(field, 15);
    expect(field.head).toBeCloseTo(0.25 + 0.5 * (1 - Math.exp(-1)));
    field.setTarget(0.3, "active", "full");
    for (let i = 0; i < 240; i++) {
      const before = field.head;
      if (i === 120) field.setTarget(1.5, "active", "full");
      field.step(1 / 60);
      expect(field.head).toBeGreaterThanOrEqual(before);
      expect(field.head).toBeLessThanOrEqual(i < 120 ? 0.75 : 1);
    }
    expect(field.head).toBe(1);
    field.setTarget(0.99, "active", "full");
    advance(field, 15);
    expect(field.head).toBe(1);
    field.setTarget(0, "active", "full");
    expect(field.head).toBe(0);
    expect(field.dotCount).toBe(0);
  });
});
