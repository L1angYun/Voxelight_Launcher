// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  getCachedGlassWebgl2Support,
  probeGlassCapability,
  resetGlassCapabilityCache,
  resolveGlassMode,
  setWorldCapabilitySource,
  subscribeGlassCapability,
} from "./renderer";

describe("glass capability probing", () => {
  beforeEach(() => {
    resetGlassCapabilityCache();
    setWorldCapabilitySource(null);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    setWorldCapabilitySource(null);
    resetGlassCapabilityCache();
    document.body.innerHTML = "";
  });

  it("resolves fallback, lite and full modes cleanly", () => {
    expect(resolveGlassMode({ webgl2: false, effects: "full" })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "full", contextLost: true })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "full", reducedTransparency: true })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "full", highContrast: true })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "lite" })).toBe("lite");
    expect(resolveGlassMode({ webgl2: true, effects: "full" })).toBe("full");
  });

  it("probes WebGL2 once with failIfMajorPerformanceCaveat and immediately loses the probe context", async () => {
    const loseContext = vi.fn();
    const getExtension = vi.fn(() => ({ loseContext }));
    const getContext = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      getExtension,
    } as never);

    const first = await probeGlassCapability("full");
    expect(first).toBe("full");
    expect(getContext).toHaveBeenCalledTimes(1);
    expect(getContext).toHaveBeenCalledWith("webgl2", { failIfMajorPerformanceCaveat: true });
    expect(getExtension).toHaveBeenCalledWith("WEBGL_lose_context");
    expect(loseContext).toHaveBeenCalledTimes(1);
    expect(getCachedGlassWebgl2Support()).toBe(true);

    // Subsequent calls reuse the cached capability without creating another context.
    expect(await probeGlassCapability("full")).toBe("full");
    expect(getContext).toHaveBeenCalledTimes(1);
  });

  it("skips probing entirely in lite and fallback modes", async () => {
    const getContext = vi.spyOn(HTMLCanvasElement.prototype, "getContext");
    expect(await probeGlassCapability("lite")).toBe("lite");
    expect(await probeGlassCapability("full", { highContrast: true })).toBe("fallback");
    expect(await probeGlassCapability("full", { reducedTransparency: true })).toBe("fallback");
    expect(getContext).not.toHaveBeenCalled();
  });

  it("falls back when the world canvas loses its WebGL context and restores when recovered", async () => {
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      getExtension: () => ({ loseContext: vi.fn() }),
    } as never);

    const worldCanvas = document.createElement("canvas");
    worldCanvas.className = "world-scene__canvas";
    document.body.append(worldCanvas);

    const modes: string[] = [];
    const sub = subscribeGlassCapability({
      effects: "full",
      onModeChange: (mode) => modes.push(mode),
    });

    await Promise.resolve();
    expect(modes).toEqual(["full"]);

    worldCanvas.dispatchEvent(new Event("webglcontextlost"));
    expect(modes).toEqual(["full", "fallback"]);

    worldCanvas.dispatchEvent(new Event("webglcontextrestored"));
    expect(modes).toEqual(["full", "fallback", "full"]);

    sub.dispose();
  });

  it("restores on a world-canvas restore even when the late capability store still reports the loss", async () => {
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      getExtension: () => ({ loseContext: vi.fn() }),
    } as never);

    const worldCanvas = document.createElement("canvas");
    worldCanvas.className = "world-scene__canvas";
    document.body.append(worldCanvas);

    const modes: string[] = [];
    // The document restore can arrive before the capability store has published
    // its recovery; the newer document signal restores the glass, and a later
    // store transition still has the final word.
    const sub = subscribeGlassCapability({
      effects: "full",
      onModeChange: (mode) => modes.push(mode),
    });
    await Promise.resolve();
    expect(modes).toEqual(["full"]);

    worldCanvas.dispatchEvent(new Event("webglcontextlost"));
    expect(modes).toEqual(["full", "fallback"]);

    // The late store already reports the loss while the document restore is
    // the newer signal for the same transition.
    setWorldCapabilitySource({ isContextLost: () => true });
    worldCanvas.dispatchEvent(new Event("webglcontextrestored"));
    expect(modes).toEqual(["full", "fallback", "full"]);
    sub.dispose();
  });
});
