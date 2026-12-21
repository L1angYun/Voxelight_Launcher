// SPDX-License-Identifier: GPL-3.0-only
import { expect, it } from "vitest";
import { Weather } from "./weather";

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
