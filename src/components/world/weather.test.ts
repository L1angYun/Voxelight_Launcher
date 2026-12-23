// SPDX-License-Identifier: GPL-3.0-only
import { expect, it } from "vitest";
import { WORLD_WEATHERS, type WorldWeather } from "./types";
import { Weather } from "./weather";

const FRAME = 1 / 60;
function run(weather: Weather, mode: WorldWeather, seconds: number, wind = 0) {
  for (let i = 0; i < Math.round(seconds / FRAME); i++) weather.step(mode, FRAME, true, wind);
}

it("Aurora crossfades the two kinds of precipitation and stops completely on clear", () => {
  const weather = new Weather();
  for (let i = 0; i < 60; i++) weather.step("rain", 1/60, true);
  expect(weather.rain).toBe(1);
  weather.step("snow", 1/60, true);
  expect(weather.rain).toBeGreaterThan(0);
  expect(weather.snow).toBeGreaterThan(0);
  expect(weather.snow + weather.rain).toBeCloseTo(1);
  for (let i = 0; i < 60; i++) weather.step("clear", 1/60, true);
  expect(weather.rain + weather.snow + weather.cloud).toBe(0);
  const stopped = weather.time;
  weather.step("clear", 1, true);
  expect(weather.time).toBe(stopped);
});

it("Aurora never advances on a still frame or catches up the time spent asleep", () => {
  const weather = new Weather();
  weather.step("snow", 3, true);
  expect(weather.time).toBe(.05);
  weather.step("snow", 1, false);
  expect(weather.snow + weather.cloud).toBe(0);
  expect(weather.time).toBe(.05);
});

it("Aurora reverses a moving weather front without resetting the wind or particle clock", () => {
  const weather = new Weather();
  for (let i = 0; i < 60; i++) weather.step("rain", 1/60, true);
  const time = weather.time;
  const drift = weather.drift;
  for (let i = 0; i < 23; i++) weather.step("snow", 1/60, true);
  const frost = weather.frost;
  expect(frost).toBeGreaterThan(.35);
  expect(frost).toBeLessThan(.5);
  expect(weather.fall).toBe(1);
  weather.step("rain", 0, true);
  expect(weather.frost).toBe(frost);
  weather.step("rain", 1/60, true);
  expect(weather.frost).toBeLessThan(frost);
  expect(weather.time - time).toBeCloseTo(24/60);
  expect(weather.drift - drift).toBeGreaterThan(1);
  const held = weather.frost;
  weather.step("clouds", 1/60, true);
  expect(weather.frost).toBe(held);
  expect(weather.rain + weather.snow).toBeCloseTo(weather.fall);
  expect(weather.fall).toBeLessThan(1);
  for (let i = 0; i < 60; i++) weather.step("clear", 1/60, true);
  const still = weather.drift;
  weather.step("clear", .05, true);
  expect(weather.drift).toBe(still);
  weather.step("snow", .04, true);
  expect(weather.rain).toBe(0);
  expect(weather.snow).toBeGreaterThan(0);
});

it("Aurora reaches every weather from every other one without a jump", () => {
  const fronts = ["cloud", "fall", "frost", "sleet", "heavy", "grey", "mist", "wind"] as const;
  for (const from of WORLD_WEATHERS) for (const to of WORLD_WEATHERS) {
    const weather = new Weather();
    run(weather, from, 2);
    let before = fronts.map(name => weather[name]);
    for (let i = 0; i < 120; i++) {
      const falling = weather.fall > 0;
      weather.step(to, FRAME, true);
      const now = fronts.map(name => weather[name]);
      // Only while nothing falls may the kind of precipitation be set at once.
      if (falling) now.forEach((value, n) => expect(Math.abs(value - before[n]), `${from} to ${to}: ${fronts[n]}`).toBeLessThan(.05));
      before = now;
    }
    const settled = new Weather();
    run(settled, to, 2);
    expect([weather.cloud, weather.rain, weather.snow, weather.grey, weather.mist], `${from} to ${to}`)
      .toEqual([settled.cloud, settled.rain, settled.snow, settled.grey, settled.mist]);
  }
});

it("Aurora lets rain and snow fall together in sleet, and keeps the snow that already falls", () => {
  const weather = new Weather();
  run(weather, "snow", 1);
  for (let i = 0; i < 60; i++) {
    weather.step("sleet", FRAME, true);
    expect(weather.snow).toBe(1);
  }
  expect(weather.rain).toBe(1);
  // From rain through sleet to snow, the snow only ever grows.
  const thaw = new Weather();
  run(thaw, "rain", 1);
  let snow = 0;
  for (let i = 0; i < 240; i++) {
    thaw.step(i < 120 ? "sleet" : "snow", FRAME, true);
    expect(thaw.snow).toBeGreaterThanOrEqual(snow);
    snow = thaw.snow;
  }
  expect([thaw.rain, thaw.snow]).toEqual([0, 1]);
  const heavy = new Weather();
  run(heavy, "downpour", 1);
  heavy.step("clouds", FRAME, true);
  expect(heavy.heavy).toBe(1);
});

it("Aurora calms down in sleet that cut a turn from rain to snow short", () => {
  const weather = new Weather();
  run(weather, "rain", 1);
  while (weather.frost < .4) weather.step("snow", FRAME, true);
  run(weather, "sleet", 4);
  const drift = weather.drift;
  run(weather, "sleet", 1);
  expect(weather.drift - drift).toBeCloseTo(1, 1);
  expect([weather.rain, weather.snow]).toEqual([1, 1]);
});

it("Aurora shows clouds for a weather it does not know", () => {
  const weather = new Weather();
  run(weather, "meteors" as never, 2);
  expect([weather.cloud, weather.fall]).toEqual([1, 0]);
});

it("Aurora's lightning swells and fades, and never flickers", () => {
  const weather = new Weather();
  run(weather, "rain", 20);
  expect(weather.flash).toBe(0);
  const starts: number[] = [];
  let before = 0, brightest = 0;
  for (let i = 0; i < 120 * 60; i++) {
    const strike = weather.strike;
    weather.step("storm", FRAME, true);
    if (weather.strike !== strike) starts.push(i * FRAME);
    expect(Math.abs(weather.flash - before)).toBeLessThan(.3);
    before = weather.flash;
    brightest = Math.max(brightest, before);
  }
  expect(brightest).toBeGreaterThan(.8);
  expect(brightest).toBeLessThanOrEqual(1);
  expect(starts.length).toBeGreaterThan(8);
  starts.slice(1).forEach((at, n) => expect(at - starts[n]).toBeGreaterThan(4));
  run(weather, "clear", 2);
  expect(weather.flash).toBe(0);
});

it("Aurora feels the wind outside, and a storm brings its own", () => {
  const calm = new Weather(), windy = new Weather(), storm = new Weather();
  run(calm, "rain", 3);
  run(windy, "rain", 3, .8);
  run(storm, "storm", 3);
  expect(calm.wind).toBe(0);
  expect(windy.wind).toBeCloseTo(.8);
  expect(windy.drift).toBeGreaterThan(calm.drift * 1.3);
  expect(windy.time).toBeCloseTo(calm.time);
  expect(storm.wind).toBeGreaterThan(.3);
});
