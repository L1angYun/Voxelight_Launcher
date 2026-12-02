import { describe, expect, it, vi } from "vitest";
import {
  applySkinLighting,
  SKIN_LIGHTING_ORDER,
  SKIN_LIGHTING_PRESETS,
  type LightRigTarget,
} from "./lightingPresets";

describe("skin lighting presets", () => {
  it("defines celadon, glaze, and hearth rigs in canonical order", () => {
    expect(SKIN_LIGHTING_ORDER).toEqual(["celadon", "glaze", "hearth"]);
    for (const key of SKIN_LIGHTING_ORDER) {
      const spec = SKIN_LIGHTING_PRESETS[key];
      expect(spec.ambientIntensity).toBeGreaterThan(0);
      expect(spec.keyIntensity).toBeGreaterThan(0);
    }
  });

  it("updates viewer globalLight and cameraLight and triggers one render", () => {
    const setGlobal = vi.fn();
    const setCamera = vi.fn();
    const render = vi.fn();
    const viewer: LightRigTarget = {
      disposed: false,
      globalLight: { intensity: 1, color: { setHex: setGlobal } },
      cameraLight: { intensity: 1, color: { setHex: setCamera } },
      render,
    };

    expect(applySkinLighting(viewer, "hearth")).toBe(true);
    expect(setGlobal).toHaveBeenCalledWith(SKIN_LIGHTING_PRESETS.hearth.ambientHex);
    expect(setCamera).toHaveBeenCalledWith(SKIN_LIGHTING_PRESETS.hearth.keyHex);
    expect(viewer.globalLight?.intensity).toBe(SKIN_LIGHTING_PRESETS.hearth.ambientIntensity);
    expect(viewer.cameraLight?.intensity).toBe(SKIN_LIGHTING_PRESETS.hearth.keyIntensity);
    expect(render).toHaveBeenCalledTimes(1);
  });

  it("no-ops safely when viewer is missing or disposed", () => {
    const render = vi.fn();
    expect(applySkinLighting(null, "celadon")).toBe(false);
    expect(applySkinLighting({ disposed: true, render }, "glaze")).toBe(false);
    expect(render).not.toHaveBeenCalled();
  });
});
