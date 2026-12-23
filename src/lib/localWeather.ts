// SPDX-License-Identifier: GPL-3.0-only
//
// The weather outside the player's window. Nothing is asked for until the
// player follows the local weather, and nothing after they pick another one.
import { useEffect, useSyncExternalStore } from "react";
import { WORLD_WEATHERS, type WorldWeather } from "../components/world/types";
import { normalizeError } from "./errors";
import { command } from "./launcher";

export interface WeatherPlace { name: string; latitude: number; longitude: number }
export interface FoundPlace extends WeatherPlace { region: string }
export interface LocalWeather {
  kind: WorldWeather;
  /** Degrees Celsius. */
  temperature: number;
  /** Kilometres per hour. */
  wind: number;
  day: boolean;
  /** Unix seconds, like every time here. */
  sunrise: number | null;
  sunset: number | null;
  /** The time zone of the place. */
  zone: string | null;
  /** Rain or snow that starts or ends within two hours. */
  change: { starts: boolean; kind: WorldWeather; at: number } | null;
}
export interface LocalWeatherState {
  weather: LocalWeather | null;
  /** When that answer came, in milliseconds. */
  at: number;
  /** Why there is no newer one. */
  error: string | null;
  loading: boolean;
}

const STORAGE_KEY = "vx:local-weather";
const MINUTE = 60_000;
const REFRESH_MS = 20 * MINUTE;
const RETRY_MS = 5 * MINUTE;
/** Older than this, the last answer says nothing about now. */
const KEPT_MS = 3 * 60 * MINUTE;
/** A choice the player corrects right away asks for nothing, least of all where they are. */
const SETTLE_MS = 500;

const nothing: LocalWeatherState = { weather: null, at: 0, error: null, loading: false };
let state = nothing;
const listeners = new Set<() => void>();
function publish(next: LocalWeatherState) {
  state = next;
  listeners.forEach(listener => listener());
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function useLocalWeather(): LocalWeatherState {
  return useSyncExternalStore(subscribe, () => state, () => nothing);
}

type Kept = { place: string; at: number; weather: LocalWeather };
function readKept(place: string): Kept | null {
  try {
    const kept = JSON.parse(globalThis.localStorage.getItem(STORAGE_KEY) ?? "null") as Kept | null;
    const age = Date.now() - (kept?.at ?? 0);
    return kept && WORLD_WEATHERS.includes(kept.weather.kind) && kept.place === place && age >= 0 && age < KEPT_MS ? kept : null;
  } catch {
    return null;
  }
}
function keep(kept: Kept) {
  try {
    globalThis.localStorage.setItem(STORAGE_KEY, JSON.stringify(kept));
  } catch { /* The weather is asked for again next time. */ }
}

/** What an answer still says about now: rain that was to end by now is no news. */
function still(weather: LocalWeather | null, at: number) {
  if (!weather || Date.now() - at >= KEPT_MS) return null;
  return weather.change && weather.change.at * 1000 <= Date.now() ? { ...weather, change: null } : weather;
}

type Position = Pick<WeatherPlace, "latitude" | "longitude">;
let locating: Promise<Position> | null = null;
/** Windows may be asking the player; it asks once, however often the choice changes meanwhile. */
function locate() {
  return locating ??= command<Position>("weather_position").finally(() => { locating = null; });
}

/** Keeps the weather of a place current while the window can be seen. Without a place, Windows says where this is. */
export function followLocalWeather(place: WeatherPlace | null): () => void {
  const name = place ? `${place.latitude},${place.longitude}` : "";
  const kept = readKept(name);
  let answered = kept?.at ?? 0;
  let due = Math.max(kept ? kept.at + REFRESH_MS : 0, Date.now() + SETTLE_MS);
  let asked = 0, asking = false, stopped = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function check() {
    clearTimeout(timer);
    if (stopped || asking || document.hidden) return;
    const wait = due - Date.now();
    if (wait > 0) {
      timer = setTimeout(() => void check(), wait);
      return;
    }
    asking = true;
    asked = Date.now();
    publish({ ...state, weather: still(state.weather, answered), loading: true });
    try {
      const { latitude, longitude } = place ?? await locate();
      if (stopped) return;
      if (document.hidden) {
        due = 0;
        publish({ ...state, loading: false });
        return;
      }
      const weather = await command<LocalWeather>("local_weather", { latitude, longitude });
      if (stopped) return;
      answered = Date.now();
      due = answered + REFRESH_MS;
      // Look again once the announced rain or snow has started or ended.
      if (weather.change) due = Math.min(due, Math.max(answered, weather.change.at * 1000) + MINUTE);
      keep({ place: name, at: answered, weather });
      publish({ weather, at: answered, error: null, loading: false });
    } catch (cause) {
      if (stopped) return;
      due = Date.now() + RETRY_MS;
      publish({ weather: still(state.weather, answered), at: answered, error: normalizeError(cause).code, loading: false });
    } finally {
      asking = false;
    }
    void check();
  }
  // Back from Windows' settings or from a lost connection, a failure is worth another try.
  function returned() {
    if (state.error && Date.now() - asked > MINUTE / 4) due = 0;
    void check();
  }

  publish({ ...nothing, weather: still(kept?.weather ?? null, answered), at: answered });
  document.addEventListener("visibilitychange", returned);
  window.addEventListener("focus", returned);
  void check();
  return () => {
    stopped = true;
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", returned);
    window.removeEventListener("focus", returned);
    publish(nothing);
  };
}

export function useFollowLocalWeather(follow: boolean, place: WeatherPlace | null | undefined) {
  const { name, latitude, longitude } = place ?? {};
  useEffect(() => {
    if (!follow) return;
    return followLocalWeather(latitude === undefined || longitude === undefined ? null : { name: name ?? "", latitude, longitude });
  }, [follow, name, latitude, longitude]);
}

const FAHRENHEIT = /-(?:US|LR|BS|BZ|KY|PW|FM|MH)$/;
/** English Windows is used everywhere, so the clock has to agree that this is a Fahrenheit country. */
function fahrenheit() {
  return FAHRENHEIT.test(globalThis.navigator?.language ?? "")
    && /^(?:America|Pacific|US|Africa\/Monrovia)/.test(Intl.DateTimeFormat().resolvedOptions().timeZone ?? "");
}
export function temperatureText(celsius: number, imperial = fahrenheit()) {
  return `${Math.round(imperial ? celsius * 1.8 + 32 : celsius) || 0}°`;
}

/** How hard the wind blows in the world: a gale is all of it. */
export function windStrength(kilometresPerHour: number) {
  return Math.min(1, Math.max(0, kilometresPerHour) / 62);
}
