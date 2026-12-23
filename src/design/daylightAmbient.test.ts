// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AmbientPalette } from "./ambientPresets";
import {
  AMBIENT_DAYLIGHT_STORAGE_KEY,
  DAYLIGHT_HUE_REACH_DEG,
  LOADER_COLOURS,
  MAX_AMBIENT_HUE_SHIFT_DEG,
  daylightTargetHue,
  instanceLoaderHueSeed,
  modulateAmbientPalette,
  readAmbientDaylightEnabled,
  resolveDaylightPhase,
  solarFactor,
  solarMinute,
  sunDate,
  writeAmbientDaylightEnabled,
} from "./daylightAmbient";
import { deriveAmbientPalette } from "./ambient";
import { deltaEOk, shortHueDelta, toOklch } from "./color";

function angularDiff(a: number, b: number): number {
  return Math.abs(shortHueDelta(a, b));
}

/** The smallest arc that contains all four field hues. */
function hueSpread(palette: AmbientPalette): number {
  const hues = palette.map((color) => toOklch(color).h).sort((a, b) => a - b);
  let largestGap = hues[0] + 360 - hues[hues.length - 1];
  for (let index = 1; index < hues.length; index++) largestGap = Math.max(largestGap, hues[index] - hues[index - 1]);
  return 360 - largestGap;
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

describe("the real sun", () => {
  const at = (hour: number, minute = 0) => new Date(2026, 11, 23, hour, minute);
  const winter = { sunrise: at(6, 49).getTime() / 1000, sunset: at(16, 56).getTime() / 1000 };

  it("leaves the clock alone without the times or when they make no local day", () => {
    const noon = at(12);
    expect(sunDate(noon)).toBe(noon);
    expect(sunDate(noon, null)).toBe(noon);
    // A town on the other side of the world, and a midsummer night in the north.
    expect(sunDate(noon, { sunrise: winter.sunset, sunset: winter.sunrise })).toBe(noon);
    expect(sunDate(noon, { sunrise: at(0, 10).getTime() / 1000, sunset: at(23, 50).getTime() / 1000 })).toBe(noon);
  });

  it("puts sunrise, midday and sunset where the curve has them", () => {
    expect(solarMinute(sunDate(at(6, 49), winter))).toBe(390);
    expect(solarMinute(sunDate(at(11, 52), winter))).toBeCloseTo(780, -1);
    expect(solarMinute(sunDate(at(16, 56), winter))).toBe(1140);
    expect(resolveDaylightPhase(at(18, 30))).toBe("dusk");
    expect(resolveDaylightPhase(sunDate(at(18, 30), winter))).toBe("night");
  });

  it("runs through the whole day without a jump or a step back", () => {
    let last = solarMinute(sunDate(at(0), winter));
    let moved = 0;
    for (let minute = 1; minute <= 1440; minute++) {
      const now = solarMinute(sunDate(at(0, minute), winter));
      const step = (now - last + 1440) % 1440;
      expect(step).toBeLessThanOrEqual(3);
      moved += step;
      last = now;
    }
    expect(moved).toBe(1440);
  });
});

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

  it("follows the continuous sun curve: +1 at 13:00, −1 at 01:00", () => {
    expect(solarMinute(new Date(2026, 0, 1, 13, 0))).toBe(780);
    expect(solarFactor(new Date(2026, 0, 1, 13, 0))).toBeCloseTo(1, 6);
    expect(solarFactor(new Date(2026, 0, 1, 1, 0))).toBeCloseTo(-1, 6);
    expect(solarFactor(new Date(2026, 0, 1, 0, 0))).toBeGreaterThan(-1);
    expect(solarFactor(new Date(2026, 0, 1, 6, 0))).toBeLessThan(0);
    // A ten-minute refresh moves the factor by at most 2π·10/1440.
    let largest = 0;
    for (let minute = 0; minute < 1440; minute += 10) {
      const from = solarFactor(new Date(2026, 0, 1, Math.floor(minute / 60), minute % 60));
      const nextMinute = (minute + 10) % 1440;
      const to = solarFactor(new Date(2026, 0, 1, Math.floor(nextMinute / 60), nextMinute % 60));
      largest = Math.max(largest, Math.abs(to - from));
    }
    expect(largest).toBeLessThanOrEqual((2 * Math.PI * 10) / 1440 + 1e-9);
  });

  it("moves the sky-target hue continuously across phase boundaries", () => {
    let largestStep = 0;
    for (let minute = 0; minute < 1440; minute += 10) {
      const next = (minute + 10) % 1440;
      const step = angularDiff(daylightTargetHue(minute), daylightTargetHue(next));
      largestStep = Math.max(largestStep, step);
      const target = daylightTargetHue(minute);
      expect(target).toBeGreaterThanOrEqual(0);
      expect(target).toBeLessThan(360);
    }
    expect(largestStep).toBeLessThan(30);
  });

  it("returns base palette unchanged when both daylight and instance hint are absent", () => {
    expect(modulateAmbientPalette(samplePalette, { theme: "dark" })).toBe(samplePalette);
  });

  it("clamps the daylight hue pull to 6 degrees and leaves fields outside the 60° reach alone", () => {
    const at = new Date(2026, 0, 1, 13, 0);
    const modulated = modulateAmbientPalette(samplePalette, {
      theme: "dark",
      daylight: "noon",
      at,
    });

    modulated.forEach((hex, index) => {
      const before = toOklch(samplePalette[index]);
      const after = toOklch(hex);
      expect(angularDiff(before.h, after.h)).toBeLessThanOrEqual(MAX_AMBIENT_HUE_SHIFT_DEG);
    });

    // A field more than the reach away from the 13:00 target keeps its hue.
    const target = daylightTargetHue(solarMinute(at));
    modulated.forEach((hex, index) => {
      const before = toOklch(samplePalette[index]);
      if (angularDiff(before.h, target) <= DAYLIGHT_HUE_REACH_DEG) return;
      expect(angularDiff(before.h, toOklch(hex).h), `field ${index}`).toBeLessThan(1.5);
    });
  });

  it("raises dark lightness and chroma with the sun without touching the light theme's lightness", () => {
    const noon = new Date(2026, 0, 1, 13, 0);
    const night = new Date(2026, 0, 1, 1, 0);
    const noonDark = modulateAmbientPalette(samplePalette, { theme: "dark", daylight: "noon", at: noon });
    const nightDark = modulateAmbientPalette(samplePalette, { theme: "dark", daylight: "night", at: night });
    noonDark.forEach((hex, index) => {
      const before = toOklch(samplePalette[index]);
      const after = toOklch(hex);
      // The curve adds at most 0.02 L; 8-bit rounding adds < 0.001.
      expect(after.l - before.l).toBeLessThanOrEqual(0.021);
      expect(after.c).toBeGreaterThanOrEqual(before.c * 0.999);
    });
    nightDark.forEach((hex, index) => {
      expect(toOklch(hex).l).toBeLessThan(toOklch(noonDark[index]).l);
    });

    const noonLight = modulateAmbientPalette(lightPalette, { theme: "light", daylight: "noon", at: noon });
    noonLight.forEach((hex, index) => {
      const before = toOklch(lightPalette[index]);
      expect(Math.abs(toOklch(hex).l - before.l)).toBeLessThanOrEqual(0.002);
    });
  });

  it("keeps every field within ΔE 0.01 per ten-minute refresh over a whole day, and the hue spread ≥ 90%", () => {
    for (const accent of ["#1661ab", "#ed5126", "#b7d07a"]) {
      for (const theme of ["dark", "light"] as const) {
        const base = deriveAmbientPalette(accent, theme);
        const spread = hueSpread(base);
        let previous: AmbientPalette | null = null;
        for (let minute = 0; minute < 1440; minute += 10) {
          const at = new Date(2026, 0, 1, Math.floor(minute / 60), minute % 60);
          const palette = modulateAmbientPalette(base, {
            theme,
            daylight: resolveDaylightPhase(at),
            at,
          });
          expect(hueSpread(palette), `${accent} ${theme} ${minute}`).toBeGreaterThanOrEqual(spread * 0.9);
          if (previous) {
            palette.forEach((hex, index) => {
              expect(deltaEOk(previous![index], hex), `${accent} ${theme} ${minute} field ${index}`)
                .toBeLessThanOrEqual(0.01);
            });
          }
          previous = palette;
        }
      }
    }
  });

  it("maps known mod loaders (including OptiFine) and persists daylight preference safely", () => {
    expect(instanceLoaderHueSeed("Fabric")).toBe("#d8c29d");
    expect(instanceLoaderHueSeed("NeoForge")).toBe("#e08a58");
    expect(instanceLoaderHueSeed("OptiFine")).toBe(LOADER_COLOURS.optifine);
    expect(instanceLoaderHueSeed("unknown")).toBeNull();

    expect(readAmbientDaylightEnabled()).toBe(false);
    writeAmbientDaylightEnabled(true);
    expect(window.localStorage.getItem(AMBIENT_DAYLIGHT_STORAGE_KEY)).toBe("1");
    expect(readAmbientDaylightEnabled()).toBe(true);
    writeAmbientDaylightEnabled(false);
    expect(readAmbientDaylightEnabled()).toBe(false);
  });
});
