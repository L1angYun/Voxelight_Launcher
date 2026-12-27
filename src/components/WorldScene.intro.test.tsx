// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import type { Root } from "react-dom/client";
import type { WorldDrawMetrics } from "./world/renderer";
import { WORLD_INTRO_REPLAY_EVENT } from "./world/worldReplay";
import { INTRO_FINISH_MS } from "./world/worldDirector";
import { CONSOLE_REVEAL_SETTLE_MS, INTRO_WAKE_START_MS } from "./world/introTimeline";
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
    capabilities: { webgl2: true as const, floatTargets: true, hardware: true },
    material: "lattice" as const,
    melt: 0,
    press: vi.fn(),
    release: vi.fn(),
    shock: vi.fn(),
    resize: vi.fn(),
    setTier: vi.fn(),
    setPalette: vi.fn(),
    setAnchor: vi.fn(),
    setIslandSeat: vi.fn(),
    setQuietBand: vi.fn(),
    islandTop: null as { x: number; y: number } | null,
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

/** Advanced the director's visual clock in real 60 Hz frames, never one leap. */
async function advance(milliseconds: number) {
  let remaining = milliseconds;
  while (remaining > 0) {
    const step = Math.min(16, remaining);
    await frame(step);
    remaining -= step;
  }
}

interface FinishSample {
  time: number;
  phase: string;
  lit: number;
  landed: number;
  visible: number;
  intro: string;
  stage: string;
  reveal: string;
}

/** Advances both the real clock and the finish timer, one 60 Hz frame at a time. */
async function advanceFinish(milliseconds: number): Promise<FinishSample[]> {
  const samples: FinishSample[] = [];
  let remaining = milliseconds;
  while (remaining > 0) {
    const step = Math.min(16, remaining);
    await react.act(async () => {
      now += step;
      for (const [id, callback] of [...frames]) if (frames.delete(id)) callback(now);
      vi.advanceTimersByTime(step);
    });
    const scene = container.querySelector<HTMLElement>(".world-scene")!;
    samples.push({
      time: Number(scene.dataset.worldWordmarkTime ?? 0),
      phase: scene.dataset.worldWordmarkPhase ?? "off",
      lit: Number(scene.dataset.worldWordmarkLit ?? 0),
      landed: Number(scene.dataset.worldWordmarkLanded ?? 0),
      visible: Number(scene.dataset.worldWordmarkVisible ?? 0),
      intro: document.documentElement.dataset.worldIntro ?? "off",
      stage: document.documentElement.dataset.worldIntroStage ?? "off",
      reveal: scene.dataset.worldReveal ?? "hidden",
    });
    remaining -= step;
  }
  return samples;
}

function expectSeveralFrames(samples: FinishSample[], fromMs: number) {
  const visible = samples.filter((sample) => sample.time > fromMs);
  expect(visible.length).toBeGreaterThanOrEqual(8);
  for (let index = 1; index < visible.length; index++) {
    expect(visible[index].time).toBeGreaterThanOrEqual(visible[index - 1].time);
  }
  expect(new Set(visible.map((sample) => sample.phase)).size).toBeGreaterThan(1);
  expect(visible.some((sample) => sample.landed > 0)).toBe(true);
}

/** The compressed finish is still running near its end and is over after it. */
async function advanceFullFinish(): Promise<FinishSample[]> {
  const samples = await advanceFinish(INTRO_FINISH_MS - 32);
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  const rest = await advanceFinish(64);
  samples.push(...rest);
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  return samples;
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
  delete document.documentElement.dataset.homeWarm;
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
  // The wordmark runs on the director's visual clock and sends no old GPU morph
  // targets; the only new frame data is the intro clock the 2D painter reads.
  expect(fake.draw.mock.calls.every(([drawn]) => !drawn.morph.toWord && !drawn.morph.fromWord)).toBe(true);
  expect(fake.draw.mock.calls.some(([drawn]) => drawn.introActive)).toBe(true);
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmark).toBe("on");
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkPhase).toBe("gather");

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
  const scene = () => container.querySelector<HTMLElement>(".world-scene")!;
  const lastDrawn = () => fake.draw.mock.calls[fake.draw.mock.calls.length - 1][0];
  const gatherEnd = MOTION.intro.restMs + MOTION.intro.gatherStaggerMs + MOTION.intro.gatherDotMs;

  // advanceFinish moves the timers too, so the Home anchor's bounded wait can
  // let the dim world in as it would on a real start.
  await advanceFinish(MOTION.intro.restMs + 100);
  expect(scene().dataset.worldWordmarkPhase).toBe("gather");
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  // The start-up probes must be ready while the dots still gather: the first
  // fall frame may not be the one that pays for the renderer, character canvas
  // or dock first frame.
  expect(scene().dataset.worldStartup).toBe("ready");
  expect(scene().dataset.worldStartupBeforeFall).toBe("true");
  // The camera starts pushed back, and holds there until the word breaks.
  expect(lastDrawn().introDolly).toBeCloseTo(MOTION.intro.dolly, 6);

  await advanceFinish(gatherEnd + 32 - (MOTION.intro.restMs + 100));
  expect(scene().dataset.worldWordmarkPhase).toBe("hold");
  expect(scene().dataset.worldWordmarkLit).toBe("125");
  // The dim world is already in the shot behind the lit word.
  expect(scene().dataset.worldReveal).toBe("reveal");

  await advanceFinish(MOTION.intro.leaveStartMs - gatherEnd - 32);
  // The word breaks and the world stage starts on the same visual frame.
  expect(document.documentElement.dataset.worldIntroStage).toBe("world");
  expect(scene().dataset.worldWordmarkPhase).toBe("fall");
  expect(scene().dataset.worldReveal).toBe("reveal");
  expect(lastDrawn().ring).toBe(0);

  // The first landing sends the glowing ring out from the island and wakes the world.
  await advanceFinish(INTRO_WAKE_START_MS + 48 - MOTION.intro.leaveStartMs);
  expect(lastDrawn().ring).toBeGreaterThan(0);
  expect(lastDrawn().ringGlow).toBe(1);
  expect(lastDrawn().introDolly).toBeLessThan(MOTION.intro.dolly);
  expect(scene().dataset.worldReveal).toBe("shown");

  await advanceFinish(MOTION.intro.characterStartMs - INTRO_WAKE_START_MS - 48);
  expect(document.documentElement.dataset.worldIntroStage).toBe("character");
  // The reveal surfaces keep their compositor hint while the fade is running.
  expect(document.documentElement.dataset.homeWarm).toBe("true");

  await advanceFinish(MOTION.intro.consoleStartMs - MOTION.intro.characterStartMs);
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");
  // The console boundary must not release the hint: the dock rise and the
  // character fade are still in flight.
  expect(document.documentElement.dataset.homeWarm).toBe("true");
  expect(scene().dataset.worldWordmarkLanded).toBe("125");

  // The next frame is the first one after the console stage was painted; the
  // console's reveal span (endMs - consoleStartMs) plus the compositor settle
  // frames is timed from there. Real 60 Hz frames keep the camera's visual
  // clock in step, so this is the normal ending, not the compressed one.
  const paintFrameMs = 16;
  const consoleSpanMs = MOTION.intro.endMs - MOTION.intro.consoleStartMs + CONSOLE_REVEAL_SETTLE_MS;
  await frame(paintFrameMs);
  await advance(consoleSpanMs - 1);
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");

  await frame(1);
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(document.documentElement.dataset.worldIntroStage).toBeUndefined();
  expect(document.documentElement.dataset.homeWarm).toBeUndefined();
  // The camera has come to rest on the Home framing.
  expect(lastDrawn().introDolly).toBe(0);
  await advance(400);
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it("holds the visual clock at the startup gate for a bounded time, then plays the fall in order", async () => {
  // A renderer that never completes a frame keeps the start-up probe warming,
  // so the director holds the wordmark's visual clock at the gate.
  const gate = MOTION.intro.leaveStartMs - 1;
  fake.draw.mockReturnValue({ cpuMs: 1, gpuMs: null, submitted: false, pointsSubmitted: false });
  await render();
  await frame(0);
  const scene = () => container.querySelector<HTMLElement>(".world-scene")!;
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");

  // Reach the gate one millisecond before the director sees it, then cross it:
  // the visual clock stops there while the wall clock keeps running.
  await advance(gate - 3);
  await frame(3);
  await frame(1);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  expect(scene().dataset.worldStartup).not.toBe("ready");
  expect(Number(scene().dataset.worldWordmarkTime)).toBe(gate);

  // While held, nothing moves on: the word stays lit and the stage stays "word".
  await advance(300);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  expect(Number(scene().dataset.worldWordmarkTime)).toBe(gate);
  expect(scene().dataset.worldWordmarkPhase).toBe("hold");

  // The hold is bounded: the shot proceeds (reported as degraded) and plays the
  // fall in real frames, then the stages in order, all before the deadline.
  const phases: string[] = [];
  const stages: string[] = [];
  let consoleAt: number | null = null;
  for (let step = 0; step < 80; step++) {
    await frame(16);
    phases.push(scene().dataset.worldWordmarkPhase ?? "off");
    stages.push(document.documentElement.dataset.worldIntroStage ?? "off");
    if (consoleAt === null && stages[stages.length - 1] === "console") consoleAt = now - 1000;
  }
  expect(scene().dataset.worldStartupDegraded).toBe("true");
  expect(phases.filter(phase => phase === "fall").length).toBeGreaterThanOrEqual(8);
  const order = ["word", "world", "character", "console"];
  const seen = stages.filter((stage, index) => stage !== stages[index - 1]);
  expect(seen.slice(0, 4)).toEqual(order);
  expect(consoleAt).not.toBeNull();
  expect(consoleAt!).toBeLessThan(MOTION.intro.deadlineMs);
});

it("keeps the warm probe on through the hold after a long main-thread stall", async () => {
  // A renderer that never submits a frame keeps the probe warming. A long stall
  // at the start moves the wall clock far ahead; the capped visual clock still
  // plays the shot in order, and the probe still reports the held word's frames.
  fake.draw.mockReturnValue({ cpuMs: 1, gpuMs: null, submitted: false, pointsSubmitted: false });
  await render();
  await frame(0);
  const scene = () => container.querySelector<HTMLElement>(".world-scene")!;
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  await react.act(async () => { now += MOTION.intro.consoleStartMs - 4; });
  await frame(16);
  // The stall moved the visual clock one capped step, not 1.5 s.
  expect(Number(scene().dataset.worldWordmarkTime)).toBeLessThanOrEqual(1000 / 30 + 1);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  let sampled = false;
  for (let step = 0; step < 120 && !sampled; step++) {
    await frame(16);
    sampled = scene().dataset.worldWordmarkPhase === "hold";
  }
  expect(sampled, "the held wordmark is observed after the stall").toBe(true);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  expect(scene().dataset.worldStartupWarm).toBe("on");
});

it("gives Aurora the full intro deadline when the first frame timestamp predates startup", async () => {
  await render();
  await react.act(async () => {
    const timestamp = now;
    // The browser timestamps the frame before the startup work that
    // runs ahead of this callback. The wordmark has not been drawn yet.
    now += 1500;
    for (const [id, callback] of [...frames]) if (frames.delete(id)) callback(timestamp);
  });
  const samples = await advanceFinish(950);
  expect(samples.at(-1)?.phase).toBe("hold");
  expect(samples.at(-1)?.stage).toBe("word");
  expect(samples.at(-1)?.lit).toBe(125);
});

it("starts a compressed finish at the 2400 ms deadline and ends it without another animation frame", async () => {
  await render();
  await frame(0);
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  await react.act(async () => {
    now += MOTION.intro.deadlineMs;
    vi.advanceTimersByTime(MOTION.intro.deadlineMs);
  });
  // The deadline reveals the console but never swaps the shot: the wordmark is
  // still mounted while the compressed finish plays.
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");
  expect(container.querySelector(".world-scene__wordmark")).not.toBeNull();
  await react.act(async () => {
    vi.advanceTimersByTime(INTRO_FINISH_MS + 34);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it("plays a compressed fall from a mid-hold deadline over the fixed span", async () => {
  await render();
  await frame(0);
  await advance(700);
  const scene = container.querySelector<HTMLElement>(".world-scene")!;
  expect(scene.dataset.worldWordmarkPhase).toBe("hold");
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");

  await react.act(async () => {
    now += MOTION.intro.deadlineMs;
    vi.advanceTimersByTime(MOTION.intro.deadlineMs);
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");
  expect(scene.dataset.worldReveal).toBe("reveal");
  expect(scene.dataset.worldWordmarkPhase).toBe("hold");

  const samples = await advanceFullFinish();
  expectSeveralFrames(samples, 700);
  expect(samples.some((sample) => sample.phase === "fall")).toBe(true);
  expect(samples.filter((sample) => sample.intro === "on").length).toBeGreaterThan(8);
  expect(scene.dataset.worldWordmarkVisible).toBe("0");
});

it("finishes a mid-gather wordmark before the deadline fall instead of popping it", async () => {
  await render();
  await frame(0);
  await advance(450);
  const scene = container.querySelector<HTMLElement>(".world-scene")!;
  expect(scene.dataset.worldWordmarkPhase).toBe("gather");
  const litAtDeadline = Number(scene.dataset.worldWordmarkLit);
  expect(litAtDeadline).toBeGreaterThan(0);
  expect(litAtDeadline).toBeLessThan(125);

  await react.act(async () => {
    now += MOTION.intro.deadlineMs;
    vi.advanceTimersByTime(MOTION.intro.deadlineMs);
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");

  const samples = await advanceFullFinish();
  expectSeveralFrames(samples, 450);
  expect(samples.some((sample) => sample.phase === "gather")).toBe(true);
  // The compressed fall still gets real frames of its own.
  expect(samples.filter((sample) => sample.phase === "fall").length).toBeGreaterThanOrEqual(8);
  const lit = samples.map((sample) => sample.lit).filter((value) => value > 0);
  for (let index = 1; index < lit.length; index++) expect(lit[index]).toBeGreaterThanOrEqual(lit[index - 1]);
  expect(Math.max(...samples.map((sample) => sample.lit))).toBe(125);
  // Every cell lands instead of disappearing where it stood.
  expect(samples.some((sample) => sample.landed === 125)).toBe(true);
});

it("skips from the hold into the same compressed fall, never a one-frame swap", async () => {
  await render();
  await frame(0);
  await advance(700);
  const scene = container.querySelector<HTMLElement>(".world-scene")!;
  expect(scene.dataset.worldWordmarkPhase).toBe("hold");
  await react.act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("skip");
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  expect(scene.dataset.worldWordmarkPhase).toBe("hold");

  const samples = await advanceFullFinish();
  expectSeveralFrames(samples, 700);
  expect(samples.some((sample) => sample.phase === "fall")).toBe(true);
  expect(samples.filter((sample) => sample.intro === "on").length).toBeGreaterThan(8);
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

  // Non-modifier key triggers the compressed finish, not a one-frame swap.
  await react.act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(document.documentElement.dataset.worldIntroStage).toBe("skip");
  const samples = await advanceFinish(INTRO_FINISH_MS + 48);
  expectSeveralFrames(samples, 0);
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
  const samples = await advanceFinish(INTRO_FINISH_MS + 48);
  expectSeveralFrames(samples, 0);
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
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");
  await advanceFinish(INTRO_FINISH_MS + 48);
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(document.documentElement.dataset.worldIntroMode).toBeUndefined();
});

it.each([
  { effects: "lite" as const },
  { reducedMotion: true },
  { page: "content" as const },
  { material: "solid" as const },
  { customBackground: true },
])("marks %o ineligible for the cold intro", async (props) => {
  await render(props);
  await frame();
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
});

it.each([
  { label: "Lite", props: { effects: "lite" as const } },
  { label: "reduced motion", props: { reducedMotion: true } },
])("$label shows the static Doto wordmark and never a second canvas", async ({ props }) => {
  await render(props);
  await frame();
  const fallback = container.querySelector<HTMLElement>(".vx-wordmark-fallback");
  expect(fallback).not.toBeNull();
  expect(container.querySelector(".world-scene__wordmark")).toBeNull();
  expect(fallback!.dataset.tone).toBe("lit");
  expect(fallback!.querySelectorAll(".vx-wordmark-fallback__dot")).toHaveLength(125);
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkMode).toBe("static");
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkPhase).toBe("static");
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkLit).toBe("125");
  expect(document.documentElement.dataset.worldIntro).toBe("off");

  await react.act(async () => {
    now += 1200;
    vi.advanceTimersByTime(1200);
  });
  expect(container.querySelector(".vx-wordmark-fallback")).toBeNull();
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmark).toBe("off");
});

it("keeps the Lite static wordmark through a palette event and lets it leave on its own clock", async () => {
  const store = await import("../design/colourStore");
  await render({ effects: "lite" });
  await frame();
  const scene = () => container.querySelector<HTMLElement>(".world-scene")!;
  const wordmark = () => container.querySelector<HTMLElement>(".vx-wordmark-fallback");
  expect(scene().dataset.worldWordmarkPhase).toBe("static");
  expect(wordmark()).not.toBeNull();

  // The appearance provider publishes palette/ambient changes in the first
  // second after mount; a Lite update must not tear the calm wordmark down and
  // publish "done" one frame after it appeared.
  await react.act(async () => { store.setAmbientBackdrop("#8899aa"); });
  await frame();
  expect(wordmark()?.dataset.phase).toBe("static");
  expect(scene().dataset.worldWordmark).toBe("on");
  expect(scene().dataset.worldWordmarkPhase).toBe("static");
  expect(scene().dataset.worldWordmarkLit).toBe("125");

  // Its own hold and fade still own the ending (900 + 280 ms).
  await react.act(async () => {
    now += 1200;
    vi.advanceTimersByTime(1200);
  });
  expect(wordmark()).toBeNull();
  expect(scene().dataset.worldWordmark).toBe("off");
  expect(scene().dataset.worldWordmarkPhase).toBe("done");
  await react.act(async () => { store.resetColourStoreForTests(); });
});

it("high contrast uses the text-colour wordmark and no sweep", async () => {
  document.documentElement.dataset.highContrast = "true";
  await render();
  await frame();
  const fallback = container.querySelector<HTMLElement>(".vx-wordmark-fallback");
  expect(fallback).not.toBeNull();
  expect(fallback!.dataset.tone).toBe("text");
  expect(container.querySelectorAll(".vx-wordmark-fallback__dot[data-tone='text']")).toHaveLength(125);
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkTone).toBe("text");
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkFront).toBeUndefined();
  delete document.documentElement.dataset.highContrast;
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
it("keeps the intro on its clock when a modal pauses the world", async () => {
  await render();
  await frame();
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  const before = container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkTime ?? "0";
  await render({ paused: true });
  await advance(240);
  const after = Number(container.querySelector<HTMLElement>(".world-scene")?.dataset.worldWordmarkTime ?? 0);
  expect(after).toBeGreaterThan(Number(before));
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  // The world renders while the shot is in flight; only after it lands does
  // the paused still apply.
  expect(container.querySelector<HTMLElement>(".world-scene")?.dataset.paused).toBe("false");
});
it("queues the idle shader prewarm only once the cold intro is over", async () => {
  const request = vi.fn((_callback: IdleRequestCallback, _options?: IdleRequestOptions) => 1);
  vi.stubGlobal("requestIdleCallback", request);
  vi.stubGlobal("cancelIdleCallback", vi.fn());
  await render();
  await frame(0);
  expect(document.documentElement.dataset.worldIntroStage).toBe("word");
  await advance(MOTION.intro.worldStartMs);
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
  expect(document.documentElement.dataset.worldIntro).toBe("on");
  expect(document.documentElement.dataset.worldIntroStage).toBe("console");
  expect(request).not.toHaveBeenCalled();
  await react.act(async () => {
    vi.advanceTimersByTime(INTRO_FINISH_MS + 34);
  });
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(request).toHaveBeenCalledTimes(1);
  await frame();
  expect(request).toHaveBeenCalledTimes(1);
});
