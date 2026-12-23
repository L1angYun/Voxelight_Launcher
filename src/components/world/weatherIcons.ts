// SPDX-License-Identifier: GPL-3.0-only
import { Cloud, Cloudy, CloudFog, CloudHail, CloudLightning, CloudMoon, CloudRain, CloudRainWind, CloudSnow, Moon, Snowflake, Sun } from "lucide-react";
import type { WorldWeather } from "./types";

const day = {
  clear: Sun, clouds: Cloud, overcast: Cloudy, fog: CloudFog, rain: CloudRain, downpour: CloudRainWind,
  storm: CloudLightning, sleet: CloudHail, snow: CloudSnow, blizzard: Snowflake,
} satisfies Record<WorldWeather, typeof Sun>;

export function weatherIcon(kind: WorldWeather, night = false) {
  if (night && kind === "clear") return Moon;
  return night && kind === "clouds" ? CloudMoon : day[kind];
}
