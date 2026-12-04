// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import * as live from "./liveOptics";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("live shared lens field", () => {
  it("drives scale, affine feImage stretch, clip-path on __optic and contour without per-frame PNG encoding", () => {
    vi.useFakeTimers();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
      putImageData() {},
    } as never);
    let serial = 0;
    const toDataURL = vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(() => `data:image/png;base64,${++serial}`);
    const callbacks: BlobCallback[] = [];
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((callback) => {
      callbacks.push(callback);
    });
    vi.stubGlobal("URL", { createObjectURL: () => "blob:settled-curvature", revokeObjectURL: vi.fn() });

    const surface = document.createElement("div");
    surface.innerHTML = `<div class="vx-glass-surface__optic"></div><svg><feImage data-vx-curvature href="rest" x="0" y="0" width="96" height="44"/><feDisplacementMap data-vx-channel="0"/><feDisplacementMap data-vx-channel="1"/><feDisplacementMap data-vx-channel="2"/><path data-vx-contour/><linearGradient data-vx-reflection/></svg>`;
    document.body.append(surface);
    const optic = surface.querySelector<HTMLElement>(".vx-glass-surface__optic")!;
    const feImage = surface.querySelector("feImage")!;
    const shape = { width: 96, height: 44, radius: 22, inset: 3 };

    live.syncSurfaceOptics(surface, shape);
    const restingClip = optic.style.clipPath;
    const restingImage = feImage.getAttribute("href");
    const restingScale = surface.querySelector('[data-vx-channel="1"]')!.getAttribute("scale");
    expect(toDataURL).toHaveBeenCalledTimes(1);
    expect(surface.style.clipPath).toBe("");

    // Active pose updates attributes immediately with ZERO PNG encoding.
    const pose = { bendX: 6, bendY: -2, pressure: 0.8, energy: 0.2, stretch: 0.15, heading: 0.2 };
    live.syncSurfaceOptics(surface, shape, pose);
    expect(optic.style.clipPath).not.toBe(restingClip);
    expect(surface.style.clipPath).toBe("");
    expect(feImage.getAttribute("href")).toBe(restingImage);
    expect(Number(feImage.getAttribute("width"))).not.toBe(96);
    expect(surface.querySelector('[data-vx-channel="1"]')!.getAttribute("scale")).not.toBe(restingScale);
    expect(callbacks).toHaveLength(0);
    expect(toDataURL).toHaveBeenCalledTimes(1);

    // Identical pose is a no-op.
    const epoch = surface.dataset.lensOpticsEpoch;
    live.syncSurfaceOptics(surface, shape, pose);
    expect(surface.dataset.lensOpticsEpoch).toBe(epoch);

    // Settling for 120ms at a non-resting pose triggers ONE async rebuild.
    vi.advanceTimersByTime(120);
    expect(callbacks).toHaveLength(1);
    callbacks[0](new Blob(["png"]));
    expect(feImage.getAttribute("href")).toBe("blob:settled-curvature");

    // Returning to rest restores resting map and clears __optic clip-path on reset.
    live.syncSurfaceOptics(surface, shape);
    expect(optic.style.clipPath).toBe(restingClip);
    expect(feImage.getAttribute("href")).toBe(restingImage);

    live.resetSurfaceOptics(surface);
    expect(optic.style.clipPath).toBe("");
    surface.remove();
  });

  it("cancels pending 120ms settle rebuild when returning to rest or resetting", () => {
    vi.useFakeTimers();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
      putImageData() {},
    } as never);
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,initial");
    const callbacks: BlobCallback[] = [];
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((callback) => {
      callbacks.push(callback);
    });
    const createObjectURL = vi.fn(() => "blob:late");
    vi.stubGlobal("URL", { createObjectURL, revokeObjectURL: vi.fn() });

    const surface = document.createElement("div");
    surface.innerHTML = `<div class="vx-glass-surface__optic"></div><svg><feImage data-vx-curvature href="static"/><path data-vx-contour/></svg>`;
    const shape = { width: 48, height: 44, radius: 20 };

    live.syncSurfaceOptics(surface, shape, { bendX: 4, bendY: 1, pressure: 0.4, energy: 0.1 });
    live.resetSurfaceOptics(surface);
    vi.advanceTimersByTime(200);
    expect(callbacks).toHaveLength(0);
    expect(createObjectURL).not.toHaveBeenCalled();
  });

  it("does not set clip-path on static surfaces without __optic at rest", () => {
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
      putImageData() {},
    } as never);
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,rest");

    const surface = document.createElement("div");
    surface.innerHTML = '<svg><feImage data-vx-curvature href=""/><path data-vx-contour/></svg>';
    live.syncSurfaceOptics(surface, { width: 316, height: 268, radius: 20, inset: 0, singlePass: true });
    expect(surface.style.clipPath).toBe("");
    expect(surface.querySelector("feImage")!.getAttribute("href")).toBe("data:image/png;base64,rest");
  });
});
