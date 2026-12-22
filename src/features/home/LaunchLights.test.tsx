// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { launchCue } from "../../components/world/launchStage";
import { MOTION } from "../../design/motion";
import { LaunchLights } from "./LaunchLights";

const play = vi.hoisted(() => ({ sound: vi.fn(), stop: vi.fn() }));
vi.mock("../../lib/sounds", () => ({ playSound: (...args: unknown[]) => { play.sound(...args); return play.stop; } }));
const launcher = vi.hoisted(() => ({ value: {} as Record<string, unknown> }));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher.value }));

const { travelMs } = MOTION.stage;
const starting = { preparing: true, preparingInstanceId: "aurora", progress: { stage: "starting", completed: 1, total: 1 }, running: [] };
let root: Root, container: HTMLDivElement;
const render = (value: Record<string, unknown>, requested = true) => {
  launcher.value = value;
  return act(async () => root.render(<LaunchLights instanceId="aurora" requested={requested} />));
};
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  // jsdom has no SVG geometry; without it the light simply has no route.
  Object.assign(SVGElement.prototype, { getScreenCTM: () => null });
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers(); vi.restoreAllMocks(); vi.clearAllMocks();
});

it("sounds the gate on its first block and fades it when the launch is called off", async () => {
  await render({ running: [] });
  expect(play.sound).not.toHaveBeenCalled();
  await render(starting);
  expect(launchCue()?.moment).toBe("gate");
  expect(play.sound.mock.calls).toEqual([["gate-open", { delayMs: travelMs }]]);
  await render({ running: [] }, false);
  expect(launchCue()?.moment).toBe("cancel");
  expect(play.stop).toHaveBeenCalledOnce();
  await act(async () => vi.runAllTimers());
  expect(launchCue()).toBeNull();
});

it("sounds the campfire once for a clean exit and stays silent in the background", async () => {
  await render({ running: [] }, false);
  const lastCleanExit = { gameId: "one", instanceId: "aurora" };
  await render({ running: [], lastCleanExit }, false);
  await render({ running: [], lastCleanExit }, false);
  expect(play.sound.mock.calls).toEqual([["return"]]);
  vi.mocked(document.hasFocus).mockReturnValue(false);
  await render({ running: [], lastCleanExit: { gameId: "two", instanceId: "aurora" } }, false);
  expect(play.sound).toHaveBeenCalledOnce();
});
