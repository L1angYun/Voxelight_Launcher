// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { LABEL_LENS_MAGNIFICATION, labelLensOffset } from "./labelLens";

describe("top bar label lens", () => {
  it("magnifies the core about 1.14x by pulling samples toward the centre", () => {
    const offset = labelLensOffset(70, 22, 100, 44);
    // A point 20px right of centre samples 20/1.14 px from it.
    expect(70 + offset.x - 50).toBeCloseTo(20 / LABEL_LENS_MAGNIFICATION, 6);
    expect(offset.y).toBeCloseTo(0, 6);
  });

  it("leaves the rim and everything outside it where it is", () => {
    expect(labelLensOffset(0.2, 22, 100, 44).x).toBeCloseTo(0, 1);
    expect(labelLensOffset(-5, 22, 100, 44)).toEqual({ x: 0, y: 0 });
    expect(labelLensOffset(50, 60, 100, 44)).toEqual({ x: 0, y: 0 });
  });
});
