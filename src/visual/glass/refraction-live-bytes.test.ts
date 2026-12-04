// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { createHash } from "node:crypto";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createCurvatureMap } from "./geometry";
import { resetSurfaceOptics, syncSurfaceOptics } from "./liveOptics";
import baseline from "./__fixtures__/curvature-6921a83-live.json";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("resting-map live optics and deterministic C1 curvature hashes", () => {
  for (const entry of baseline.cases) {
    const { shape, restingMapSha256, dl04Maps } = entry;
    it(`encodes only the resting map during active motion at ${shape.width}x${shape.height}`, () => {
      const resting = createCurvatureMap(shape);
      expect([resting.width, resting.height]).toEqual([shape.width, shape.height]);
      expect(createHash("sha256").update(resting.data).digest("hex")).toBe(restingMapSha256);

      const checksums = baseline.poses.map((optics) => {
        const map = createCurvatureMap({ ...shape, optics });
        expect([map.width, map.height]).toEqual([shape.width, shape.height]);
        return createHash("sha256").update(map.data).digest("hex");
      });
      expect(checksums).toEqual(dl04Maps);
    });
  }

  it("keeps the resting map across all 16 motion poses with zero PNG encodings until settled at rest", () => {
    vi.useFakeTimers();
    let syncEncodes = 0;
    let asyncEncodes = 0;
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
      putImageData() {},
    } as never);
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(() => {
      syncEncodes += 1;
      return `data:image/png;base64,rest-${syncEncodes}`;
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((cb) => {
      asyncEncodes += 1;
      cb(new Blob(["png"]));
    });
    vi.stubGlobal("URL", { createObjectURL: () => "blob:settled", revokeObjectURL: vi.fn() });

    const surface = document.createElement("div");
    surface.innerHTML = `<div class="vx-glass-surface__optic"></div><svg><feImage data-vx-curvature href=""/><feDisplacementMap data-vx-channel="0"/><feDisplacementMap data-vx-channel="1"/><feDisplacementMap data-vx-channel="2"/><path data-vx-contour/><linearGradient data-vx-reflection/></svg>`;
    const shape = baseline.cases[0].shape;

    syncSurfaceOptics(surface, shape);
    expect(syncEncodes).toBe(1);
    expect(asyncEncodes).toBe(0);

    for (const pose of baseline.poses.slice(1)) {
      syncSurfaceOptics(surface, shape, pose);
      vi.advanceTimersByTime(16);
    }
    expect(syncEncodes).toBe(1);
    expect(asyncEncodes).toBe(0);

    // Returning to rest cancels any settle rebuild and keeps zero live encodes.
    syncSurfaceOptics(surface, shape);
    vi.advanceTimersByTime(200);
    expect(syncEncodes).toBe(1);
    expect(asyncEncodes).toBe(0);

    resetSurfaceOptics(surface);
  });
});
