// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AmbientPalette } from "./ambientPresets";
import {
  AMBIENT_DAYLIGHT_STORAGE_KEY,
  MAX_AMBIENT_HUE_SHIFT_DEG,
  instanceLoaderHueSeed,
  modulateAmbientPalette,
  readAmbientDaylightEnabled,
  resolveDaylightPhase,
  writeAmbientDaylightEnabled,
} from "./daylightAmbient";
import { hexToOklch } from "./oklch";

function angularDiff(a: number, b: number): number {
  return Math.abs((((b - a) % 360) + 540) % 360 - 180);
}

function createMemoryStorage(): Storage {
  const store = new Map<string, string>();
  return {
    get length() {
      return store.size;
    },
    clear() {
      store.clear();
    },
    getItem(key: string) {
      return store.has(key) ? store.get(key)! : null;
    },
    key(index: number) {
      return Array.from(store.keys())[index] ?? null;
    },
    removeItem(key: string) {
      store.delete(key);
    },
    setItem(key: string, value: string) {
      store.set(key, String(value));
    },
  };
}

describe("daylightAmbient", () => {
  const samplePalette: AmbientPalette = ["#2b59c3", "#4e79d8", "#7d68c8", "#35789f"];
  const lightPalette: AmbientPalette = ["#b8cde8", "#c2d4e9", "#d2c8e8", "#b4d4dc"];

  beforeEach(() => {
    vi.stubGlobal("localStorage", createMemoryStorage());
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("maps local hours to dawn, noon, dusk, and night phases", () => {
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 4, 59))).toBe("night");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 5, 0))).toBe("dawn");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 9, 59))).toBe("dawn");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 10, 0))).toBe("noon");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 15, 59))).toBe("noon");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 16, 0))).toBe("dusk");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 19, 59))).toBe("dusk");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 20, 0))).toBe("night");
    expect(resolveDaylightPhase(new Date(2026, 0, 1, 0, 0))).toBe("night");
  });

  it("returns base palette unchanged when both daylight and instance hint are absent", () => {
    expect(modulateAmbientPalette(samplePalette, { theme: "dark" })).toBe(samplePalette);
  });

  it("clamps hue shift within 18 degrees across extreme opposing targets", () => {
    const modulated = modulateAmbientPalette(samplePalette, {
      theme: "dark",
      daylight: "dusk",
      instanceHintHex: "#e08a58",
    });

    modulated.forEach((hex, index) => {
      const before = hexToOklch(samplePalette[index]);
      const after = hexToOklch(hex);
      expect(angularDiff(before.h, after.h)).toBeLessThanOrEqual(MAX_AMBIENT_HUE_SHIFT_DEG + 1);
    });
  });

  it("preserves light theme lightness without darkening", () => {
    const modulated = modulateAmbientPalette(lightPalette, {
      theme: "light",
      daylight: "night",
      instanceHintHex: instanceLoaderHueSeed("forge"),
    });

    modulated.forEach((hex, index) => {
      const before = hexToOklch(lightPalette[index]);
      const after = hexToOklch(hex);
      expect(Math.abs(after.l - before.l)).toBeLessThanOrEqual(0.015);
    });
  });

  it("maps known mod loaders and persists daylight preference safely", () => {
    expect(instanceLoaderHueSeed("Fabric")).toBe("#d8c29d");
    expect(instanceLoaderHueSeed("NeoForge")).toBe("#e08a58");
    expect(instanceLoaderHueSeed("unknown")).toBeNull();

    expect(readAmbientDaylightEnabled()).toBe(false);
    writeAmbientDaylightEnabled(true);
    expect(window.localStorage.getItem(AMBIENT_DAYLIGHT_STORAGE_KEY)).toBe("1");
    expect(readAmbientDaylightEnabled()).toBe(true);
    writeAmbientDaylightEnabled(false);
    expect(readAmbientDaylightEnabled()).toBe(false);
  });
});
