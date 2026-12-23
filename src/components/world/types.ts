// SPDX-License-Identifier: GPL-3.0-only
export type WorldSceneId = "horizon" | "massif";
/** Every weather the Home world can show, from fair to foul. */
export const WORLD_WEATHERS = ["clear", "clouds", "overcast", "fog", "rain", "downpour", "storm", "sleet", "snow", "blizzard"] as const;
export type WorldWeather = typeof WORLD_WEATHERS[number];
export type WorldMaterial = "lattice" | "solid";
export type WorldPhase = "idle" | "preparing" | "running";
export type WorldPage = "home" | "content";

export type RGB = readonly [number, number, number];
export interface WorldPalette {
  ink: RGB;
  point: RGB;
  accent: RGB;
  haze: RGB;
  ambient?: RGB;
  warm?: RGB;
  cold?: RGB;
  light: boolean;
}

export interface WorldStatus {
  phase: WorldPhase;
  /** Null means the launcher has not supplied a usable total. */
  fraction: number | null;
}
