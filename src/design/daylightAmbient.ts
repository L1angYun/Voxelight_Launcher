import type { AmbientPalette } from "./ambientPresets";
import { clampUnit, hexToOklch, oklchToGamutHex } from "./oklch";

export type DaylightPhase = "dawn" | "noon" | "dusk" | "night";

export const DAYLIGHT_REFRESH_MS = 10 * 60 * 1000;
export const MAX_AMBIENT_HUE_SHIFT_DEG = 18;
export const AMBIENT_DAYLIGHT_STORAGE_KEY = "vx:ambient-daylight";
export const AMBIENT_DAYLIGHT_EVENT = "vx:ambient-daylight-change";

const DAYLIGHT_TARGET_HUE: Record<DaylightPhase, number> = {
  dawn: 45,
  noon: 225,
  dusk: 25,
  night: 255,
};

const DARK_LIGHTNESS_NUDGE: Record<DaylightPhase, number> = {
  dawn: 0.015,
  noon: 0.02,
  dusk: 0,
  night: -0.025,
};

const LOADER_HUE_SEED: Record<string, string> = {
  fabric: "#d8c29d",
  neoforge: "#e08a58",
  forge: "#6b8fb8",
  quilt: "#a678d9",
  vanilla: "#5c9e64",
};

function shortestHueDelta(fromDeg: number, toDeg: number): number {
  return ((((toDeg - fromDeg) % 360) + 540) % 360) - 180;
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
  return LOADER_HUE_SEED[key] ?? null;
}

export function modulateAmbientPalette(
  base: AmbientPalette,
  options: {
    theme: "dark" | "light";
    daylight?: DaylightPhase | null;
    instanceHintHex?: string | null;
  },
): AmbientPalette {
  const { theme, daylight = null, instanceHintHex = null } = options;
  if (!daylight && !instanceHintHex) return base;

  const instanceHue = instanceHintHex ? hexToOklch(instanceHintHex).h : null;
  const shifted = base.map((hex) => {
    const color = hexToOklch(hex);
    let deltaH = 0;
    if (daylight) {
      const phaseDelta = shortestHueDelta(color.h, DAYLIGHT_TARGET_HUE[daylight]);
      deltaH += clampUnit(phaseDelta * 0.18, -10, 10);
    }
    if (instanceHue !== null) {
      const instDelta = shortestHueDelta(color.h, instanceHue);
      deltaH += clampUnit(instDelta * 0.16, -8, 8);
    }
    deltaH = clampUnit(deltaH, -MAX_AMBIENT_HUE_SHIFT_DEG, MAX_AMBIENT_HUE_SHIFT_DEG);

    if (theme === "light") {
      // Preserve light surface lightness floor so horizon/reading contrast stays intact.
      const chroma = clampUnit(color.c, 0.03, 0.1);
      return oklchToGamutHex(color.l, chroma, color.h + deltaH);
    }

    const lNudge = daylight ? DARK_LIGHTNESS_NUDGE[daylight] : 0;
    const lightness = clampUnit(color.l + lNudge, 0.46, 0.68);
    const chroma = clampUnit(color.c, 0.04, 0.15);
    return oklchToGamutHex(lightness, chroma, color.h + deltaH);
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
