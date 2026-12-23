// SPDX-License-Identifier: GPL-3.0-only
//
// Daylight modulation of the ambient field (DL-03, finding C10). The old model
// stepped between four phases; this one follows the sun continuously:
//
//   s = cos(2π · (minuteOfDay − 780) / 1440)
//
// Dark-theme fields raise lightness by 0.02·s and scale chroma by 1 + 0.08·s.
// Hue only bends towards the phase colour for fields already within 60° of it,
// and never by more than 6° — a warm sunrise cannot turn the blue field yellow.
// The instance-hint pull is a separate control (DL-08c wires the switch).

import { fromOklchGamut, shortHueDelta, toOklch } from "./color";
import type { AmbientPalette } from "./ambientPresets";

export type DaylightPhase = "dawn" | "noon" | "dusk" | "night";

export const DAYLIGHT_REFRESH_MS = 10 * 60 * 1000;
/** The daylight hue pull is capped at six degrees. */
export const MAX_AMBIENT_HUE_SHIFT_DEG = 6;
/** A field only answers the daylight hue pull when it is this close to it. */
export const DAYLIGHT_HUE_REACH_DEG = 60;
export const AMBIENT_DAYLIGHT_STORAGE_KEY = "vx:ambient-daylight";
export const AMBIENT_DAYLIGHT_EVENT = "vx:ambient-daylight-change";

// The target colour of the sky is a continuous function of the minute, not a
// step at the phase boundaries: a jump would make a field inside the ±60°
// reach snap by up to 6° in one ten-minute refresh. Anchors sit at the phase
// midpoints and hands; smoothstep eases between them.
const DAYLIGHT_HUE_ANCHORS: ReadonlyArray<readonly [number, number]> = [
  [0, 255],
  [300, 255],
  [420, 45],
  [600, 45],
  [720, 225],
  [960, 225],
  [1080, 25],
  [1200, 25],
  [1320, 255],
  [1440, 255],
];

function smoothstep(t: number): number {
  const clamped = Math.min(1, Math.max(0, t));
  return clamped * clamped * (3 - 2 * clamped);
}

/** The continuous sky-target hue at a minute of the day, normalised to 0–360. */
export function daylightTargetHue(minute: number): number {
  const value = ((minute % 1440) + 1440) % 1440;
  for (let index = 1; index < DAYLIGHT_HUE_ANCHORS.length; index++) {
    const [fromMinute, fromHue] = DAYLIGHT_HUE_ANCHORS[index - 1];
    const [toMinute, toHue] = DAYLIGHT_HUE_ANCHORS[index];
    if (value <= toMinute) {
      const t = smoothstep((value - fromMinute) / Math.max(1, toMinute - fromMinute));
      return ((fromHue + shortHueDelta(fromHue, toHue) * t) % 360 + 360) % 360;
    }
  }
  return 255;
}

/** The single loader-colour table; DL-08a paints the cube glyph from it too. */
export const LOADER_COLOURS: Readonly<Record<string, string>> = {
  fabric: "#d8c29d",
  neoforge: "#e08a58",
  forge: "#6b8fb8",
  quilt: "#a678d9",
  vanilla: "#5c9e64",
  optifine: "#d39562",
};

/** Minutes since local midnight (0..1439). */
export function solarMinute(date: Date = new Date()): number {
  return date.getHours() * 60 + date.getMinutes();
}

/**
 * The continuous solar factor, +1 at 13:00 and −1 at 01:00. It changes by
 * ~0.044 per ten minutes, so the field move per refresh stays under ΔE 0.01.
 */
export function solarFactor(date: Date = new Date()): number {
  return Math.cos((2 * Math.PI * (solarMinute(date) - 780)) / 1440);
}

/** Unix seconds, from the local weather. */
export interface SunTimes { sunrise: number; sunset: number }

// Where the curves above expect the sun to rise, stand highest and set.
const CURVE_RISE = 390, CURVE_NOON = 780, CURVE_SET = 1140, DAY = 1440;

/**
 * The moment on the curves that matches `date` under the real sun: with known
 * times the day stretches or shrinks between them, so a winter evening turns to
 * dusk at five and a summer one at eight. Times that make no local day (a town
 * far away, a polar summer) leave the clock as it is.
 */
export function sunDate(date: Date = new Date(), sun?: SunTimes | null): Date {
  if (!sun) return date;
  const rise = solarMinute(new Date(sun.sunrise * 1000)), set = solarMinute(new Date(sun.sunset * 1000));
  if (set - rise < 180 || set - rise > DAY - 180) return date;
  const noon = (rise + set) / 2;
  const now = solarMinute(date), minute = now < rise ? now + DAY : now;
  const span = (from: number, to: number, curveFrom: number, curveTo: number) =>
    curveFrom + (minute - from) / (to - from) * (curveTo - curveFrom);
  const placed = minute < noon ? span(rise, noon, CURVE_RISE, CURVE_NOON)
    : minute < set ? span(noon, set, CURVE_NOON, CURVE_SET) : span(set, rise + DAY, CURVE_SET, CURVE_RISE + DAY);
  const at = new Date(date);
  at.setHours(0, Math.round(placed) % DAY, 0, 0);
  return at;
}

export function resolveDaylightPhase(date: Date = new Date()): DaylightPhase {
  const hour = date.getHours();
  if (hour >= 5 && hour < 10) return "dawn";
  if (hour >= 10 && hour < 16) return "noon";
  if (hour >= 16 && hour < 20) return "dusk";
  return "night";
}

export function instanceLoaderHueSeed(loader?: string | null): string | null {
  if (!loader) return null;
  const key = loader.trim().toLowerCase();
  return LOADER_COLOURS[key] ?? null;
}

/**
 * Apply the continuous sun curve and the optional instance hue hint to the
 * base field. `at` is injectable so the tests can walk a whole day.
 */
export function modulateAmbientPalette(
  base: AmbientPalette,
  options: {
    theme: "dark" | "light";
    daylight?: DaylightPhase | null;
    instanceHintHex?: string | null;
    at?: Date | null;
  },
): AmbientPalette {
  const { theme, daylight = null, instanceHintHex = null, at = null } = options;
  if (!daylight && !instanceHintHex) return base;

  const sun = daylight ? solarFactor(at ?? new Date()) : 0;
  const daylightHue = daylight ? daylightTargetHue(solarMinute(at ?? new Date())) : null;
  const instanceHue = instanceHintHex ? toOklch(instanceHintHex).h : null;

  const shifted = base.map((hex) => {
    const { l, c, h } = toOklch(hex);
    let deltaHue = 0;
    if (daylightHue !== null) {
      const delta = shortHueDelta(h, daylightHue);
      const reach = Math.abs(delta);
      // Fade the pull over the whole 60° reach instead of cutting it at the
      // edge: the target moves ~15° per refresh, and a narrow fade would make
      // the field snap by the full pull when it leaves the band.
      const reachWeight = reach >= DAYLIGHT_HUE_REACH_DEG
        ? 0
        : (1 - (reach / DAYLIGHT_HUE_REACH_DEG) ** 2) ** 2;
      deltaHue += Math.max(-MAX_AMBIENT_HUE_SHIFT_DEG, Math.min(MAX_AMBIENT_HUE_SHIFT_DEG, delta * 0.18)) * reachWeight;
    }
    if (instanceHue !== null) {
      deltaHue += Math.max(-8, Math.min(8, shortHueDelta(h, instanceHue) * 0.16));
    }
    const lightness = theme === "dark" ? Math.min(0.72, Math.max(0.42, l + 0.02 * sun)) : l;
    const chroma = Math.min(0.2, Math.max(0, c * (1 + 0.08 * sun)));
    return fromOklchGamut(lightness, chroma, h + deltaHue);
  });

  return [shifted[0], shifted[1], shifted[2], shifted[3]];
}

function getStorage(): Storage | null {
  try {
    if (typeof window !== "undefined" && typeof window.localStorage?.getItem === "function") {
      return window.localStorage;
    }
    if (typeof localStorage !== "undefined" && typeof localStorage?.getItem === "function") {
      return localStorage;
    }
  } catch {
    return null;
  }
  return null;
}

export function readAmbientDaylightEnabled(): boolean {
  try {
    return getStorage()?.getItem(AMBIENT_DAYLIGHT_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeAmbientDaylightEnabled(enabled: boolean): void {
  try {
    const storage = getStorage();
    if (storage) {
      if (enabled) storage.setItem(AMBIENT_DAYLIGHT_STORAGE_KEY, "1");
      else storage.removeItem(AMBIENT_DAYLIGHT_STORAGE_KEY);
    }
  } catch {
    // Ignore storage quota or private-mode restrictions.
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(AMBIENT_DAYLIGHT_EVENT));
  }
}
