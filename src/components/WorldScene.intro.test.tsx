// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import type { Root } from "react-dom/client";
import type { WorldDrawMetrics } from "./world/renderer";
import { WORLD_INTRO_REPLAY_EVENT } from "./world/worldReplay";
import { MOTION } from "../design/motion";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const bridge = vi.hoisted(() => ({ create: vi.fn() }));
vi.mock("./world/renderer", () => ({ createWorldRenderer: bridge.create }));
let react: typeof import("react"), component: typeof import("./WorldScene");
let root: Root, container: HTMLDivElement, now: number, sequence: number;
let frames: Map<number, FrameRequestCallback>;
let fake: ReturnType<typeof renderer>;
let callbacks: { onLost(): void; onRestored(): void };
const inputs = { phase: "idle" as const, fraction: null, page: "home" as const, scene: "horizon" as const, material: "lattice" as const };

function renderer() {
  return {
    capabilities: { webgl2: true as const, floatTargets: true },
    material: "lattice" as const,
    melt: 0,
    press: vi.fn(),
    release: vi.fn(),
    shock: vi.fn(),
    resize: vi.fn(),
    setTier: vi.fn(),
    setPalette: vi.fn(),
    setAnchor: vi.fn(),
    setPointer: vi.fn(),
    draw: vi.fn((_frame: any, _dt: number): WorldDrawMetrics => ({ cpuMs: 1, gpuMs: 1, submitted: true, pointsSubmitted: true })),
    pollFrameComplete: vi.fn(() => true),
    prewarmSlice: vi.fn((_slice: number) => "done" as const),
    dispose: vi.fn(),
  };
}

async function render(props: Partial<Parameters<typeof component.WorldScene>[0]> = {}, strict = false) {
  const element = react.createElement(component.WorldScene, { ...inputs, ...props });
  await react.act(async () => root.render(strict ? react.createElement(react.StrictMode, null, element) : element));
}

async function frame(milliseconds = 16) {
  await react.act(async () => {
    now += milliseconds;
    for (const [id, callback] of [...frames]) if (frames.delete(id)) callback(now);
  });
}

beforeEach(async () => {
  vi.resetModules();
  vi.clearAllMocks();
  vi.useFakeTimers();
  react = await import("react");
  component = await import("./WorldScene");
  const { createRoot } = await import("react-dom/client");
  now = 1000;
  sequence = 0;
  frames = new Map();
  fake = renderer();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.set(++sequence, callback); return sequence; });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  vi.spyOn(performance, "now").mockImplementation(() => now);
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("pointer: fine"), addEventListener: vi.fn(), removeEventListener: vi.fn() }));
  bridge.create.mockImplementation((_canvas, handlers) => { callbacks = handlers; return fake; });
  Object.defineProperty(document, "hidden", { configurable: true, value: false });
  document.documentElement.dataset.theme = "dark";
  delete document.documentElement.dataset.worldIntro;
  delete document.documentElement.dataset.worldIntroStage;
  delete document.documentElement.dataset.worldIntroMode;
  delete document.documentElement.dataset.reducedMotion;
  delete document.documentElement.dataset.highContrast;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await react.act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("survives StrictMode setup, creates a 2D wordmark canvas, and plays only once across a genuine remount", async () => {
  await render({}, true);
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  expect(document.documentElement.dataset.worldIntroStage).toBe("pending");
  expect(document.documentElement.dataset.worldIntroMode).toBe("cold");

  await frame();
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  expect(container.querySelector(".world-scene__wordmark")).not.toBeNull();
  // No supplement keyframes or GPU word targets are sent to the 3D renderer.
  expect(fake.draw.mock.calls.every(([drawn]) => !drawn.introActive && !drawn.morph.toWord && !drawn.morph.fromWord)).toBe(true);

  await react.act(async () => root.unmount());
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(document.documentElement.dataset.worldIntroStage).toBeUndefined();

  const { createRoot } = await import("react-dom/client");
  root = createRoot(container);
  await render();
  await frame();
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it("follows the cold-start stage boundaries and ends one console span after the console stage paints", async () => {
  await render();
  await frame(0);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldReveal).toBe("hidden");

  await frame(MOTION.intro.worldStartMs);
  expect(document.documentElement.dataset.worldIntroStage).toBe("world");
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldReveal).toBe("reveal");

  await frame(MOTION.intro.characterStartMs - MOTION.intro.worldStartMs);
  expect(document.documentElement.dataset.worldIntroStage).toBe("character");

  await frame(MOTION.intro.consoleStartMs - MOTION.intro.characterStartMs);
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");

  // The next frame is the first one after the console stage was painted; the
  // console's reveal span (endMs - consoleStartMs) is timed from there.
  const paintFrameMs = 16;
  const consoleSpanMs = MOTION.intro.endMs - MOTION.intro.consoleStartMs;
  await frame(paintFrameMs);
  await frame(consoleSpanMs - 1);
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");

  await frame(1);
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(document.documentElement.dataset.worldIntroStage).toBeUndefined();
});

it("ends by the 2400 ms real-time deadline even without another animation frame", async () => {
  await render();
  await frame(0);
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  await react.act(async () => {
    now += MOTION.intro.deadlineMs;
    vi.advanceTimersByTime(MOTION.intro.deadlineMs);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it("drops a pending cold start if t0 is not reached within 800 ms", async () => {
  await render({ homeCommitted: false });
  expect(document.documentElement.dataset.worldIntroStage).toBe("pending");
  await react.act(async () => {
    now += MOTION.intro.pendingLimitMs;
    vi.advanceTimersByTime(MOTION.intro.pendingLimitMs);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(document.documentElement.dataset.worldIntroStage).toBeUndefined();
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it("skips on pointerdown and on non-modifier keydown while ignoring modifier keys and replay buttons", async () => {
  await render();
  await frame(0);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");

  // Modifier keys do not skip.
  await react.act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Shift", bubbles: true }));
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");

  // Replay button does not skip.
  const replayBtn = document.createElement("button");
  replayBtn.setAttribute("data-world-intro-replay", "");
  container.append(replayBtn);
  await react.act(async () => {
    replayBtn.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");

  // Non-modifier key triggers skip -> off over 180 ms.
  await react.act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("skip");
  await react.act(async () => {
    now += MOTION.intro.skipMs;
    vi.advanceTimersByTime(MOTION.intro.skipMs);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
});

it("skips on a blank pointerdown without delaying or consuming control clicks", async () => {
  await render();
  await frame(0);
  const button = document.createElement("button");
  const clicked = vi.fn();
  button.addEventListener("click", clicked);
  container.append(button);
  await react.act(async () => {
    button.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    button.click();
  });
  expect(clicked).toHaveBeenCalledOnce();
  expect(document.documentElement.dataset.worldIntroStage).toBe("skip");
  await react.act(async () => {
    now += MOTION.intro.skipMs;
    vi.advanceTimersByTime(MOTION.intro.skipMs);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
});

it("replays in mode='replay' without changing into cold mode", async () => {
  await render({ page: "content" });
  await frame();
  expect(document.documentElement.dataset.worldIntro).toBe("off");

  await react.act(async () => {
    window.dispatchEvent(new Event(WORLD_INTRO_REPLAY_EVENT));
  });
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  expect(document.documentElement.dataset.worldIntroMode).toBe("replay");
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  expect(container.querySelector(".world-scene__wordmark")).not.toBeNull();

  await react.act(async () => {
    now += MOTION.intro.deadlineMs;
    vi.advanceTimersByTime(MOTION.intro.deadlineMs);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(document.documentElement.dataset.worldIntroMode).toBeUndefined();
});

it.each([
  { effects: "lite" as const },
  { reducedMotion: true },
  { page: "content" as const },
  { material: "solid" as const },
  { paused: true },
])("marks %o ineligible for the cold intro", async (props) => {
  await render(props);
  await frame();
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it("ends immediately when the renderer is unavailable or solid-only", async () => {
  bridge.create.mockReturnValue(null);
  await render();
  expect(document.documentElement.dataset.worldIntro).toBe("off");

  vi.resetModules();
  component = await import("./WorldScene");
  fake = renderer();
  fake.capabilities.floatTargets = false;
  bridge.create.mockImplementation((_canvas, handlers) => { callbacks = handlers; return fake; });
  await render();
  expect(document.documentElement.dataset.worldIntro).toBe("off");
});
it("queues the idle shader prewarm only once the cold intro is over", async () => {
  const request = vi.fn((_callback: IdleRequestCallback, _options?: IdleRequestOptions) => 1);
  vi.stubGlobal("requestIdleCallback", request);
  vi.stubGlobal("cancelIdleCallback", vi.fn());
  await render();
  await frame(0);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  await frame(MOTION.intro.worldStartMs);
  await frame(16);
  expect(document.documentElement.dataset.worldIntroStage).toBe("world");
  // Home frames were accepted during the wordmark and the reveal, but no idle
  // slice may compete with them.
  expect(fake.draw).toHaveBeenCalled();
  expect(request).not.toHaveBeenCalled();
  await react.act(async () => {
    now += MOTION.intro.deadlineMs;
    vi.advanceTimersByTime(MOTION.intro.deadlineMs);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(request).toHaveBeenCalledTimes(1);
  await frame();
  expect(request).toHaveBeenCalledTimes(1);
});
