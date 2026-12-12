// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({ show: vi.fn(async () => {}), setFocus: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => native }));
vi.mock("./launcher", () => ({ desktop: true }));

import { resetWindowRevealForTest, revealLauncherWindow } from "./window";

beforeEach(() => {
  resetWindowRevealForTest();
  native.show.mockReset().mockResolvedValue(undefined);
  native.setFocus.mockReset().mockResolvedValue(undefined);
});

it("tries again after the first attempt to show the window failed", async () => {
  native.show.mockRejectedValueOnce(new Error("busy"));
  expect(await revealLauncherWindow()).toBe(false);
  expect(await revealLauncherWindow()).toBe(true);
  expect(await revealLauncherWindow()).toBe(false);
  expect(native.show).toHaveBeenCalledTimes(2);
});

it("shares one attempt between callers, and a refused focus still counts as shown", async () => {
  native.setFocus.mockRejectedValueOnce(new Error("another app is in front"));
  expect(await Promise.all([revealLauncherWindow(), revealLauncherWindow()])).toEqual([true, true]);
  expect(await revealLauncherWindow()).toBe(false);
  expect(native.show).toHaveBeenCalledTimes(1);
});
