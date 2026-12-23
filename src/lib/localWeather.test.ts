// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { followLocalWeather, temperatureText, useLocalWeather, windStrength, type LocalWeather, type LocalWeatherState } from "./localWeather";

const command = vi.hoisted(() => vi.fn());
vi.mock("./launcher", () => ({ command }));

const MINUTE = 60_000;
const rain: LocalWeather = { kind: "rain", temperature: 12, wind: 14, day: true, sunrise: null, sunset: null, zone: null, change: null };
const aurora = { name: "Aurora", latitude: 31.2, longitude: 121.5 };
let shown: LocalWeatherState;
let stop: (() => void) | undefined;
let unmount: () => void;
let hidden = false;

function Probe() { shown = useLocalWeather(); return null; }
const later = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
async function follow(place: typeof aurora | null = aurora) {
  await act(async () => { stop = followLocalWeather(place); });
  await later(500);
}
const asked = (name: string) => command.mock.calls.filter(call => call[0] === name).length;

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers({ now: 1_800_000_000_000 });
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  hidden = false;
  const stored = new Map<string, string>();
  vi.stubGlobal("localStorage", { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => stored.set(key, value) });
  command.mockReset().mockResolvedValue(rain);
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Probe)));
  unmount = () => root.unmount();
});
afterEach(async () => {
  await act(async () => { stop?.(); stop = undefined; unmount(); });
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("following the local weather", () => {
  it("asks for the chosen place, again every twenty minutes, and stops with the choice", async () => {
    await follow();
    expect(command).toHaveBeenCalledExactlyOnceWith("local_weather", { latitude: 31.2, longitude: 121.5 });
    expect(shown).toEqual({ weather: rain, at: Date.now(), error: null, loading: false });
    await later(19 * MINUTE);
    expect(command).toHaveBeenCalledTimes(1);
    await later(MINUTE);
    expect(command).toHaveBeenCalledTimes(2);
    await act(async () => { stop!(); });
    expect(shown.weather).toBeNull();
    await later(60 * MINUTE);
    expect(command).toHaveBeenCalledTimes(2);
  });

  it("starts with the last answer for the same place and leaves a fresh one alone", async () => {
    await follow();
    await act(async () => { stop!(); });
    await later(5 * MINUTE);
    await follow();
    expect(shown.weather).toEqual(rain);
    expect(command).toHaveBeenCalledTimes(1);
    await act(async () => { stop!(); });
    command.mockReturnValue(new Promise(() => undefined));
    await follow({ ...aurora, latitude: 40 });
    expect(shown).toEqual({ weather: null, at: 0, error: null, loading: true });
  });

  it("keeps the last weather through failures, then admits that it is too old", async () => {
    await follow();
    command.mockRejectedValue({ code: "weather.unavailable" });
    await later(20 * MINUTE);
    expect(shown).toEqual({ weather: rain, at: Date.now() - 20 * MINUTE, error: "weather.unavailable", loading: false });
    expect(command).toHaveBeenCalledTimes(2);
    await later(5 * MINUTE);
    expect(command).toHaveBeenCalledTimes(3);
    await later(3 * 60 * MINUTE);
    expect(shown.weather).toBeNull();
  });

  it("asks nothing while the window is hidden and catches up on return", async () => {
    await follow();
    hidden = true;
    await later(60 * MINUTE);
    expect(command).toHaveBeenCalledTimes(1);
    hidden = false;
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(command).toHaveBeenCalledTimes(2);
  });

  it("tries again when the player comes back after a refused location", async () => {
    command.mockRejectedValue({ code: "weather.locationDenied" });
    await follow(null);
    expect(shown.error).toBe("weather.locationDenied");
    await later(MINUTE / 6);
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(command).toHaveBeenCalledTimes(1);
    command.mockImplementation(async (name: string) => name === "weather_position" ? { latitude: 45.8, longitude: 126.7 } : rain);
    await later(MINUTE / 6);
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(shown).toMatchObject({ weather: rain, error: null, loading: false });
    expect(command).toHaveBeenLastCalledWith("local_weather", { latitude: 45.8, longitude: 126.7 });
  });

  it("looks again once the announced rain should have ended", async () => {
    command.mockResolvedValue({ ...rain, change: { starts: false, kind: "rain", at: Date.now() / 1000 + 600 } });
    await follow();
    await later(10 * MINUTE);
    expect(command).toHaveBeenCalledTimes(1);
    command.mockRejectedValue({ code: "weather.unavailable" });
    await later(MINUTE);
    expect(command).toHaveBeenCalledTimes(2);
    expect(shown.weather).toEqual(rain);
  });

  it("asks for nothing when the choice is corrected right away", async () => {
    await act(async () => { stop = followLocalWeather(null); });
    await later(400);
    await act(async () => { stop!(); });
    await later(MINUTE);
    expect(command).not.toHaveBeenCalled();
  });

  it("sends no position once the player chose another weather or hid the window while Windows was asking", async () => {
    let answer!: (position: object) => void;
    command.mockImplementation((name: string) => name === "weather_position" ? new Promise(done => { answer = done; }) : Promise.resolve(rain));
    await follow(null);
    await act(async () => { stop!(); });
    await follow(null);
    expect(asked("weather_position")).toBe(1);
    hidden = true;
    await act(async () => answer({ latitude: 45.8, longitude: 126.7 }));
    expect(asked("local_weather")).toBe(0);
    hidden = false;
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    await act(async () => answer({ latitude: 45.8, longitude: 126.7 }));
    expect(asked("local_weather")).toBe(1);
    expect(shown.weather).toEqual(rain);
  });

  it("leaves out a kept answer it cannot show", async () => {
    localStorage.setItem("vx:local-weather", JSON.stringify({ place: "31.2,121.5", at: Date.now(), weather: { ...rain, kind: "meteors" } }));
    await act(async () => { stop = followLocalWeather(aurora); });
    expect(shown.weather).toBeNull();
  });
});

it("writes whole degrees in the unit of the country", () => {
  expect(temperatureText(11.6, false)).toBe("12°");
  expect(temperatureText(-0.4, false)).toBe("0°");
  expect(temperatureText(-7.5, false)).toBe("-7°");
  expect(temperatureText(20, true)).toBe("68°");
});

it("maps the wind to the strength the world shows", () => {
  expect([windStrength(-3), windStrength(31), windStrength(200)]).toEqual([0, .5, 1]);
});
