import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";
import { bracketPoints, contourPoints, devicePitch, LATTICE_CONTOUR_OUTSET_PX, LATTICE_POINT_BUDGET, paintSquares, snapCenter } from "./grammar";

afterEach(() => vi.unstubAllGlobals());

describe("lattice grammar", () => {
  it("rounds pitch to whole device pixels", () => {
    expect(devicePitch(22, 1.25)).toBe(22.4);
    expect(devicePitch(6, 1.25)).toBe(6.4);
    expect(devicePitch(6, 1.5)).toBe(6);
  });

  it("places even centers on pixel boundaries and odd centers on half pixels", () => {
    expect(snapCenter(10.1, 2, 1.5)).toBe(10);
    expect(snapCenter(10.1, 3, 1.5) * 1.5).toBeCloseTo(15.5);
    expect(snapCenter(-0.1, 3, 1)).toBe(-0.5);
  });

  it("fills each nonempty square color bucket once", () => {
    const rect = vi.fn();
    vi.stubGlobal("Path2D", class { rect = rect; });
    const ctx = { fillStyle: "", fill: vi.fn() };
    paintSquares(ctx, [2, 8], [3, 9], 2, 2, "red");
    paintSquares(ctx, [3.5], [4.5], 1, 3, "blue");
    paintSquares(ctx, [], [], 0, 2, "white");
    expect(ctx.fill).toHaveBeenCalledTimes(2);
    expect(rect.mock.calls).toEqual([[1, 2, 2, 2], [7, 8, 2, 2], [2, 3, 3, 3]]);
    expect(ctx.fillStyle).toBe("blue");
  });

  it("keeps the canvas and CSS contour outsets in sync", () => {
    const css = readFileSync(new URL("../../design/tokens.css", import.meta.url), "utf8");
    expect(css).toContain(`--lattice-outset: ${LATTICE_CONTOUR_OUTSET_PX}px;`);
  });

  it.each([[32, 32, 8], [300, 56, 18], [600, 400, 24]])(
    "evenly distributes the available points over the %i x %i contour",
    (w, h, r) => {
      const perimeter = 2 * (w + h - 4 * r) + 2 * Math.PI * r;
      const points = contourPoints(w, h, r, 6);
      expect(points).toHaveLength(Math.min(LATTICE_POINT_BUDGET, Math.round(perimeter / 6)));
      const spacing = perimeter / points.length;
      for (const [i, { x, y }] of points.entries()) {
        const dx = x - Math.min(w - r, Math.max(r, x));
        const dy = y - Math.min(h - r, Math.max(r, y));
        expect(Math.hypot(dx, dy)).toBeCloseTo(r, 7);
        const next = points[(i + 1) % points.length];
        const chord = Math.hypot(x - next.x, y - next.y);
        expect(chord).toBeLessThanOrEqual(spacing + 0.00001);
        if (spacing < 7) expect(chord).toBeGreaterThan(5.5);
      }
    },
  );

  it("uses the signature to shift the first point along the same contour", () => {
    expect(contourPoints(100, 80, 10, 6, "alpha")).not.toEqual(contourPoints(100, 80, 10, 6, "beta"));
  });
});

describe("corner brackets", () => {
  it.each([[406, 246, 19], [806, 38, 3], [38, 38, 19], [120, 40, 23]])(
    "frames a %i x %i outline at its four corners and leaves the sides open",
    (w, h, r) => {
      const points = bracketPoints(w, h, r, 6);
      expect(points.length % 4).toBe(0);
      expect(points.length).toBeLessThanOrEqual(LATTICE_POINT_BUDGET);
      const per = points.length / 4;
      const brackets = [0, 1, 2, 3].map(k => points.slice(k * per, (k + 1) * per));
      // Each bracket sits in its own quadrant: top-left, top-right, bottom-right, bottom-left.
      const quadrants = brackets.map(b => {
        const cx = b.reduce((sum, p) => sum + p.x, 0) / b.length, cy = b.reduce((sum, p) => sum + p.y, 0) / b.length;
        return [cx < w / 2, cy < h / 2];
      });
      expect(quadrants).toEqual([[true, true], [false, true], [false, false], [true, false]]);
      // Every point lies on the outline's box edge band, never inside it.
      for (const p of points) expect(Math.min(p.x, w - p.x, p.y, h - p.y)).toBeLessThan(r + 1);
      // No dot sits at the middle of a long side: the sides stay open.
      if (w > 200) expect(points.some(p => Math.abs(p.x - w / 2) < w * .2)).toBe(false);
    });
});

