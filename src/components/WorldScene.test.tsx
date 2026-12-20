// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorldScene } from "./WorldScene";
import { useWorldPaused } from "./world/worldAvailability";
import type { WorldDrawMetrics } from "./world/renderer";
import { buildAccentScale } from "../design/accent";
import { deriveAmbientPalette } from "../design/ambient";
import { publishColourState, resetColourStoreForTests } from "../design/colourStore";
import { getWorldCapability, resetWorldCapabilityForTests } from "./world/worldCapability";
import { MOTION } from "../design/motion";

const bridge = vi.hoisted(() => ({ create: vi.fn() }));
vi.mock("./world/renderer", () => ({ createWorldRenderer: bridge.create }));
let root: Root, container: HTMLDivElement, now: number, sequence: number;
let frames: Map<number, FrameRequestCallback>;
let fake: ReturnType<typeof renderer>;
let callbacks: { onLost(): void; onRestored(): void };
let hidden = false;
const media = new Map<string, { matches: boolean; listeners: Set<() => void> }>();
const inputs = { phase: "idle" as const, fraction: null, page: "home" as const, scene: "horizon" as const, material: "lattice" as const };
function renderer() {
  return { capabilities: { webgl2: true as const, floatTargets: true, hardware: true }, material: "solid" as const,
    melt: 0, frontMax: 165, press: vi.fn(), release: vi.fn(), shock: vi.fn(),
    resize: vi.fn(), setTier: vi.fn(), setPalette: vi.fn(), setAnchor: vi.fn(), setIslandSeat: vi.fn(), setQuietBand: vi.fn(),
    islandTop: null as { x: number; y: number } | null, setPointer: vi.fn(),
    draw: vi.fn((_frame: any, _dt: number): WorldDrawMetrics => ({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true })),
    pollFrameComplete: vi.fn(() => true), prewarmSlice: vi.fn((_slice: number) => "done" as const), dispose: vi.fn() };
}
async function render(props: Partial<Parameters<typeof WorldScene>[0]> = {}) {
  await act(async () => root.render(createElement(WorldScene, { ...inputs, ...props })));
}
async function advance(milliseconds = 1000, fps = 60) {
  await act(async () => {
    for (let index = 0; index < Math.ceil(milliseconds * fps / 1000); index++) {
      now += 1000 / fps;
      for (const [id, callback] of [...frames]) if (frames.delete(id)) callback(now);
    }
  });
}
const scene = () => container.querySelector<HTMLElement>(".world-scene")!;
beforeEach(() => {
  vi.clearAllMocks(); now = 1000; sequence = 0; frames = new Map(); hidden = false; media.clear();
  resetColourStoreForTests(); resetWorldCapabilityForTests();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.set(++sequence, callback); return sequence; });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  vi.spyOn(performance, "now").mockImplementation(() => now);
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  vi.stubGlobal("matchMedia", (query: string) => {
    let state = media.get(query);
    if (!state) { state = { matches: query.includes("pointer: fine"), listeners: new Set() }; media.set(query, state); }
    return { get matches() { return state!.matches; }, addEventListener: (_: string, callback: () => void) => state!.listeners.add(callback), removeEventListener: (_: string, callback: () => void) => state!.listeners.delete(callback) };
  });
  fake = renderer(); bridge.create.mockImplementation((_canvas, handlers) => { callbacks = handlers; return fake; });
  document.documentElement.dataset.theme = "dark";
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount()); container.remove();
  document.documentElement.removeAttribute("data-theme"); document.documentElement.style.cssText = "";
  resetColourStoreForTests(); resetWorldCapabilityForTests();
  vi.restoreAllMocks(); vi.unstubAllGlobals();
});
it("falls back to CSS without WebGL2 and keeps one inert canvas", async () => {
  bridge.create.mockReturnValue(null); await render();
  expect(scene().dataset.worldTier).toBe("css"); expect(scene().getAttribute("aria-hidden")).toBe("true");
  expect(scene().querySelectorAll(".world-scene__canvas")).toHaveLength(1); expect(frames.size).toBe(0);
});
it("unloads the 3D WebGL renderer in Lite mode and recreates it lazily when returning to Full", async () => {
  await render({ effects: "lite" });
  expect(bridge.create).not.toHaveBeenCalled();
  expect(scene().dataset.worldTier).toBe("css");
  expect(scene().dataset.worldScene).toBe("unavailable");
  expect(frames.size).toBe(0);
  await render({ effects: "full" });
  expect(bridge.create).toHaveBeenCalledTimes(1);
  expect(scene().dataset.worldTier).toBe("animated");
  const firstCanvas = scene().querySelector("canvas");
  await render({ effects: "lite" });
  expect(fake.dispose).toHaveBeenCalledTimes(1);
  expect(scene().dataset.worldTier).toBe("css");
  expect(scene().querySelector("canvas")).not.toBe(firstCanvas);
  expect(frames.size).toBe(0);
  const recreated = renderer();
  bridge.create.mockImplementation((_canvas, handlers) => { callbacks = handlers; return recreated; });
  await render({ effects: "full" });
  expect(bridge.create).toHaveBeenCalledTimes(2);
  expect(scene().dataset.worldTier).toBe("animated");
});
it("static tier draws exactly one frame and schedules no animation", async () => {
  await render({ reducedMotion: true }); expect(scene().dataset.worldTier).toBe("static");
  expect(fake.draw).toHaveBeenCalledTimes(1); expect(frames.size).toBe(0);
  await advance(); expect(fake.draw).toHaveBeenCalledTimes(1);
});
it("static settled targets never query completion or schedule an observation frame", async () => {
  await render({ reducedMotion: true, phase: "running" });
  expect(fake.draw).toHaveBeenCalledTimes(1);
  expect(fake.draw.mock.calls[0][0].settled).toBe(true);
  expect(fake.pollFrameComplete).not.toHaveBeenCalled();
  expect(scene().dataset.worldSettled).toBe("false");
  expect(frames.size).toBe(0);
  await advance(1000);
  expect(fake.pollFrameComplete).not.toHaveBeenCalled();
  expect(fake.draw).toHaveBeenCalledTimes(1);
});
it("uses the initial anchor fallback before any measurable character exists", async () => {
  await render({ reducedMotion: true });
  expect(fake.setAnchor).toHaveBeenLastCalledWith([.62, -.66]);
  const anchor = document.createElement("div"); anchor.dataset.worldAnchor = "";
  anchor.getBoundingClientRect = () => new DOMRect(300, 100, 0, 0);
  document.body.append(anchor);
  try {
    await act(async () => window.dispatchEvent(new Event("vx:world-anchor")));
    expect(fake.setAnchor).toHaveBeenLastCalledWith([.62, -.66]);
  } finally { anchor.remove(); }
});
it("measures the island seat separately and publishes its projected top", async () => {
  const seat = document.createElement("span"); seat.dataset.islandSeat = "";
  seat.getBoundingClientRect = () => new DOMRect(300, 400, 2, 2);
  document.body.append(seat);
  const events: { x: number; y: number }[] = [];
  const listener = (event: Event) => events.push((event as CustomEvent<{ x: number; y: number }>).detail);
  window.addEventListener("vx:island-top", listener);
  try {
    fake.islandTop = { x: 120, y: 240 };
    await render({ reducedMotion: true });
    // The seat is measured in the world host's NDC, not the character's feet.
    const seatNdc = fake.setIslandSeat.mock.calls.at(-1)?.[0] as [number, number];
    expect(seatNdc[0]).toBeCloseTo((301 / 1024) * 2 - 1, 6);
    expect(seatNdc[1]).toBeCloseTo(1 - (402 / 768) * 2, 6);
    expect(scene().dataset.worldIslandTopX).toBe("120.00");
    expect(scene().dataset.worldIslandTopY).toBe("240.00");
    expect(scene().dataset.worldIslandTopSource).toBe("renderer");
    expect(events.at(-1)).toEqual({ x: 120, y: 240 });
    // Lite has no renderer; the seat is still the published point.
    await render({ reducedMotion: true, effects: "lite" });
    expect(scene().dataset.worldIslandTopSource).toBe("seat");
    expect(scene().dataset.worldIslandTopX).toBe("301.00");
    expect(scene().dataset.worldIslandTopY).toBe("402.00");
  } finally {
    window.removeEventListener("vx:island-top", listener);
    seat.remove();
  }
});
it("submits one still after a pause opens, then draws nothing until it resumes", async () => {
  await render({ page: "content" }); await advance(100);
  fake.draw.mockClear();
  await render({ page: "content", paused: true });
  expect(frames.size).toBe(1);
  await advance(20);
  expect(fake.draw).toHaveBeenCalledTimes(1);
  expect(scene().dataset.paused).toBe("true");
  const framesAfterPause = Number(scene().dataset.worldFrames);
  await advance(500);
  expect(fake.draw).toHaveBeenCalledTimes(1);
  expect(Number(scene().dataset.worldFrames)).toBe(framesAfterPause);
  expect(frames.size).toBe(0);
  await render({ page: "content", paused: false });
  await advance(100);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(1);
  expect(scene().dataset.paused).toBe("false");
});
it("updates phase and progress through the fast path and draws the first transition frame on rAF", async () => {
  // Consume the cold intro and return to a settled Home before measuring the launch.
  await render({ page: "content" }); await advance(100);
  await render(); await advance(100);
  fake.draw.mockClear(); fake.resize.mockClear(); fake.setPalette.mockClear(); fake.setTier.mockClear();
  await render({ phase: "preparing", fraction: 0 });
  // No palette read, no layout measurement and no synchronous WebGL frame in the commit.
  expect(fake.draw).not.toHaveBeenCalled();
  expect(fake.resize).not.toHaveBeenCalled();
  expect(fake.setPalette).not.toHaveBeenCalled();
  expect(fake.setTier).not.toHaveBeenCalled();
  expect(frames.size).toBe(1);
  // Advance exactly one 60 Hz callback; asking for 1/60*1000 ms makes the helper's ceil
  // arithmetic run two.
  await advance(16);
  expect(fake.draw).toHaveBeenCalledTimes(1);
  // t0 plants nothing: no crystallised disk appears before the grow envelope starts.
  expect(fake.draw.mock.calls[0][0]).toMatchObject({ front: 0, cry: 0 });
  fake.draw.mockClear();
  await render({ phase: "preparing", fraction: .5 });
  expect(fake.draw).not.toHaveBeenCalled();
  await advance(1000);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(0);
  expect(fake.draw.mock.calls.at(-1)![0].front).toBeGreaterThan(30);
});

it("keeps the static tier's immediate frame when only the phase changes", async () => {
  await render({ reducedMotion: true });
  fake.draw.mockClear();
  await render({ reducedMotion: true, phase: "preparing", fraction: 0 });
  expect(fake.draw).toHaveBeenCalledTimes(1);
  expect(fake.draw.mock.calls[0][0]).toMatchObject({ front: 30, cry: 30, ringAmp: 1 });
  expect(frames.size).toBe(0);
});

it("wakes a paused world for a phase change and re-pauses only after the transition lands", async () => {
  await render({ phase: "running" }); await advance(5000);
  expect(scene().dataset.worldSettled).toBe("true");
  await render({ phase: "running", paused: true });
  expect(frames.size).toBe(1);
  await advance(20);
  expect(frames.size).toBe(0);
  fake.draw.mockClear();
  await render({ phase: "idle", paused: true });
  expect(frames.size).toBeGreaterThan(0);
  await advance(600);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(0);
  expect(scene().dataset.worldActive).toBe("true");
  expect(Number(scene().dataset.worldFront)).toBeGreaterThan(0);
  await advance(3100);
  expect(scene().dataset.worldActive).toBe("false");
  expect(frames.size).toBe(0);
  expect(scene().dataset.paused).toBe("true");
});

it("keeps a focused running world moving after its calm transition lands", async () => {
  await render({ page: "content" }); await advance(100);
  await render({ page: "home" }); await advance(100);
  fake.draw.mockClear();
  await render({ phase: "running" }); await advance(5000);
  expect(scene().dataset.worldSettled).toBe("true");
  expect(scene().dataset.worldActive).toBe("true");
  expect(scene().dataset.paused).toBe("false");
  const frames = Number(scene().dataset.worldFrames);
  const draws = fake.draw.mock.calls.length;
  await advance(1000);
  expect(Number(scene().dataset.worldFrames)).toBeGreaterThan(frames);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(draws + 10);
});

it("may stop a running world when the window is unfocused or hidden and resumes when watched", async () => {
  await render(); await render({ phase: "running" }); await advance(4000);
  const runningDraws = fake.draw.mock.calls.length;
  await act(async () => { window.dispatchEvent(new Event("blur")); });
  expect(scene().dataset.paused).toBe("true");
  expect(frames.size).toBe(0);
  await advance(1000);
  expect(fake.draw.mock.calls.length).toBe(runningDraws);
  await act(async () => { window.dispatchEvent(new Event("focus")); });
  expect(scene().dataset.paused).toBe("false");
  await advance(200);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(runningDraws);
  const afterFocus = fake.draw.mock.calls.length;
  await act(async () => { hidden = true; document.dispatchEvent(new Event("visibilitychange")); });
  expect(scene().dataset.paused).toBe("true");
  await advance(500);
  expect(fake.draw.mock.calls.length).toBe(afterFocus);
  await act(async () => { hidden = false; document.dispatchEvent(new Event("visibilitychange")); });
  await advance(200);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(afterFocus);
});

it("glides the running pace down and back up instead of snapping", async () => {
  await render({ page: "content" }); await advance(100);
  await render({ page: "home" }); await advance(100);
  expect(fake.draw.mock.calls.at(-1)![0].timeScale).toBeCloseTo(1, 2);
  await render({ phase: "running" });
  await advance(250);
  const slowing = fake.draw.mock.calls.at(-1)![0].timeScale;
  expect(slowing).toBeLessThan(1);
  expect(slowing).toBeGreaterThan(.12);
  await advance(4000);
  expect(fake.draw.mock.calls.at(-1)![0].timeScale).toBeCloseTo(.12, 3);
  await render({ phase: "idle" });
  await advance(250);
  const speeding = fake.draw.mock.calls.at(-1)![0].timeScale;
  expect(speeding).toBeGreaterThan(.12);
  expect(speeding).toBeLessThan(1);
  await advance(4000);
  expect(fake.draw.mock.calls.at(-1)![0].timeScale).toBeCloseTo(1, 2);
});

it("passes starting into the world and breathes the charge without remounting", async () => {
  await render({ phase: "preparing", fraction: 1 }); await advance(5000);
  expect(fake.draw.mock.calls.at(-1)![0].front).toBeCloseTo(165, 0);
  fake.draw.mockClear();
  await render({ phase: "preparing", fraction: 1, starting: true });
  await advance(300);
  const frame = fake.draw.mock.calls.at(-1)![0];
  expect(frame.charge).toBeLessThan(.9);
  expect(frame.charge).toBeGreaterThan(.55);
  expect(frame.front).toBeCloseTo(165, 0);
  expect(bridge.create).toHaveBeenCalledTimes(1);
});

it("publishes its paused state so the replay controls can hide, and clears it on unmount", async () => {
  let paused: boolean | undefined;
  function Probe() { paused = useWorldPaused(); return null; }
  const show = (props: Partial<Parameters<typeof WorldScene>[0]>) =>
    act(async () => root.render(createElement("div", null, createElement(WorldScene, { ...inputs, ...props }), createElement(Probe))));
  await show({ paused: true }); expect(paused).toBe(true);
  await show({ paused: false }); expect(paused).toBe(false);
  await show({ paused: true }); expect(paused).toBe(true);
  await act(async () => root.render(createElement(Probe))); expect(paused).toBe(false);
});
it("disposes its renderer and cancels all pending frames on unmount", async () => {
  await render(); await act(async () => root.render(null));
  expect(fake.dispose).toHaveBeenCalledTimes(1); expect(frames.size).toBe(0);
  for (const value of media.values()) expect(value.listeners.size).toBe(0);
});
it("reads the palette from the colour store without recreating the context", async () => {
  await render({ page: "content" }); const first = fake.setPalette.mock.calls.at(-1)![0];
  const scale = buildAccentScale("#cc3366", "light");
  await act(async () => {
    document.documentElement.dataset.theme = "light";
    publishColourState({ scale, ambientPalette: deriveAmbientPalette("#cc3366", "light"), theme: "light" });
  });
  await advance(520);
  const next = fake.setPalette.mock.calls.at(-1)![0];
  expect(next.light).toBe(true); expect(next.accent).toEqual([.8, .2, .4]);
  expect(first.light).toBe(false); expect(bridge.create).toHaveBeenCalledTimes(1);
});

it("rebuilds the palette from the store target when the accent changes", async () => {
  await render({ page: "content" });
  const first = fake.setPalette.mock.calls.at(-1)![0].accent;
  const scale = buildAccentScale("#cc3366", "dark");
  await act(async () => {
    publishColourState({ scale, ambientPalette: deriveAmbientPalette("#cc3366", "dark"), theme: "dark" });
  });
  await advance(520);
  const next = fake.setPalette.mock.calls.at(-1)![0].accent;
  expect(next).toEqual([.8, .2, .4]);
  expect(next).not.toEqual(first);
  expect(bridge.create).toHaveBeenCalledTimes(1);
});
it("publishes the measured page header as the shader and CSS calm band", async () => {
  const header = document.createElement("header");
  header.className = "vx-page-header";
  header.getBoundingClientRect = () => new DOMRect(112, 106, 1216, 66);
  document.body.append(header);
  try {
    await render({ page: "content", station: "library", reducedMotion: true });
    expect(fake.setQuietBand).toHaveBeenLastCalledWith({ x: 112, y: 106, width: 1216, height: 66 });
    expect(scene().style.getPropertyValue("--world-quiet-band-end")).toBe("188.0px");
    expect(scene().dataset.worldStation).toBe("library");
  } finally { header.remove(); }
});

it("publishes the world capability for the glass probe and tracks context loss", async () => {
  await render();
  expect(getWorldCapability()).toMatchObject({ webgl2: true, hardware: true, floatTargets: true, contextLost: false, rendererAvailable: true });
  await act(async () => callbacks.onLost());
  expect(getWorldCapability()).toMatchObject({ webgl2: true, contextLost: true, rendererAvailable: false });
  await act(async () => callbacks.onRestored());
  expect(getWorldCapability()).toMatchObject({ contextLost: false, rendererAvailable: true });
  expect(scene().dataset.worldContextLost).toBe("false");
});

it("defers a page change's first WebGL frame to the next animation frame", async () => {
  await render({ page: "content" }); await advance(100);
  fake.draw.mockClear();
  // The page commit measures anchors for the Home character but must not carry
  // a full-scene draw; the frame loop owns the first frame.
  await render({ page: "home" });
  expect(fake.draw).not.toHaveBeenCalled();
  await advance(16);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(0);
});

it("moves the camera to a new page station without disturbing the particle field", async () => {
  await render({ page: "content", station: "library" }); await advance(300);
  const before = scene().dataset.worldCamera;
  expect(scene().dataset.worldStation).toBe("library");
  await render({ page: "content", station: "downloads" });
  expect(scene().dataset.worldStation).toBe("downloads");
  await advance(2600);
  expect(scene().dataset.worldCamera).not.toBe(before);
  expect(scene().dataset.worldMorph).toBe("0.00");
  expect(scene().dataset.worldActive).toBe("false");
});
it("switches accessibility policy to a static frame without remounting", async () => {
  await render(); await advance(100); const query = media.get("(prefers-reduced-motion: reduce)")!;
  await act(async () => { query.matches = true; query.listeners.forEach(callback => callback()); });
  expect(scene().dataset.worldTier).toBe("static"); expect(frames.size).toBe(0);
  const count = fake.draw.mock.calls.length; await advance(500); expect(fake.draw).toHaveBeenCalledTimes(count);
});
it("stops on hidden documents and continues without a sleep-time jump", async () => {
  await render(); await advance(100);
  await act(async () => { hidden = true; document.dispatchEvent(new Event("visibilitychange")); });
  expect(frames.size).toBe(0); const count = fake.draw.mock.calls.length; now += 30000;
  await act(async () => { hidden = false; document.dispatchEvent(new Event("visibilitychange")); });
  await advance(50); expect(fake.draw.mock.calls.length).toBeGreaterThan(count);
  expect(fake.draw.mock.calls.at(-1)![1]).toBeLessThanOrEqual(.05);
});
it("uses CSS during context loss and resumes only after restoration", async () => {
  await render(); await act(async () => callbacks.onLost());
  expect(scene().dataset.worldTier).toBe("css"); expect(frames.size).toBe(0);
  await act(async () => callbacks.onRestored());
  expect(scene().dataset.worldTier).toBe("animated"); expect(frames.size).toBeGreaterThan(0);
  expect(bridge.create).toHaveBeenCalledTimes(1);
});
it("updates page composition and phase on the existing renderer", async () => {
  await render(); await render({ page: "content", scene: "massif", phase: "preparing", fraction: .5 });
  await advance(3000); const frame = fake.draw.mock.calls.at(-1)![0];
  expect(frame.front).toBeCloseTo(97.5, 0); expect(frame.profile).toBeGreaterThan(.99);
  expect(scene().dataset.worldPhase).toBe("preparing"); expect(bridge.create).toHaveBeenCalledTimes(1);
});
it("reports the scene from accepted draws instead of an unsubmitted requested scene", async () => {
  await render({ reducedMotion: true });
  expect(scene().dataset.worldScene).toBe("horizon");
  fake.draw.mockReturnValue({ cpuMs: 0, gpuMs: null, submitted: false, pointsSubmitted: false });
  await render({ reducedMotion: true, scene: "massif" });
  expect(fake.draw.mock.calls.at(-1)![0].profile).toBe(1);
  expect(scene().dataset.worldScene).toBe("horizon");
  fake.draw.mockReturnValue({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true });
  await render({ reducedMotion: true, scene: "massif", phase: "preparing" });
  expect(scene().dataset.worldScene).toBe("massif");
  await act(async () => callbacks.onLost());
  expect(scene().dataset.worldScene).toBe("unavailable");
});
it("marks an in-flight scene morph separately from either settled terrain", async () => {
  await render({ scene: "horizon" });
  await render({ scene: "massif" });
  await advance(100);
  const profile = fake.draw.mock.calls.at(-1)![0].profile;
  expect(profile).toBeGreaterThan(0); expect(profile).toBeLessThan(1);
  expect(scene().dataset.worldScene).toBe("transition");
  await advance(7000);
  expect(scene().dataset.worldScene).toBe("massif");
});
it("downgrades after two real seconds even when physical simulation dt is capped", async () => {
  fake.draw.mockReturnValue({ cpuMs: 20, gpuMs: 20, submitted: true, pointsSubmitted: true });
  await render(); await advance(2100, 10);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(1.5);
});
it("snaps static scene, page and running targets without adding animation frames", async () => {
  await render({ reducedMotion: true });
  await render({ reducedMotion: true, scene: "massif", page: "content" });
  expect(fake.draw.mock.calls.at(-1)![0]).toMatchObject({ profile: 1, exposure: .42, eye: [-22, 46, 66], runDim: .5 });
  await render({ reducedMotion: true, scene: "massif", phase: "running" });
  expect(fake.draw.mock.calls.at(-1)![0]).toMatchObject({ front: 165, exposure: .3, runDim: .3, settled: true });
  expect(frames.size).toBe(0);
});
it("uses observed RAF cadence for submission fallback when GPU timing is unavailable", async () => {
  fake.draw.mockReturnValue({ cpuMs: 0, gpuMs: null, submitted: true, pointsSubmitted: true });
  await render(); await advance(2200, 10);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
});
it("starts and ends the world camera orbit when only the scenic prop changes", async () => {
  await render({ material: "solid" });
  await advance(1500);
  const idleEye = [...fake.draw.mock.calls.at(-1)![0].eye];
  await render({ material: "solid", scenic: true });
  await advance(1500);
  expect(fake.draw.mock.calls.at(-1)![0].eye[0]).not.toBeCloseTo(idleEye[0], 2);
  await render({ material: "solid", scenic: false });
  await advance(3500);
  expect(fake.draw.mock.calls.at(-1)![0].eye[0]).toBeCloseTo(idleEye[0], 2);
  expect(bridge.create).toHaveBeenCalledTimes(1);
});
it("keeps full quality when scenic submissions are intentionally throttled without GPU timings", async () => {
  await render({ material: "solid", scenic: true });
  await advance(9000, 60);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(100);
  expect(fake.draw.mock.calls.length).toBeLessThan(300);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
  await render({ material: "solid", scenic: false });
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
});
it("downgrades from completed submission gaps when fences skip fast callbacks without GPU timings", async () => {
  let attempts = 0;
  fake.draw.mockImplementation(() => ({ cpuMs: 0, gpuMs: null, submitted: attempts++ % 6 === 0, pointsSubmitted: false }));
  await render({ page: "content" });
  await advance(1980, 100);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
  await advance(120, 100);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
  await advance(2200, 100);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(1.5);
  expect(scene().dataset.worldBudgetSource).toBe("submission");
});
it("keeps 60Hz submission fallback at full quality through one skipped presentation every 90 frames", async () => {
  fake.draw.mockReturnValue({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true });
  await render({ page: "content" });
  await act(async () => {
    for (let index = 0; index < 600; index++) {
      now += 1000 / 60 * (index > 0 && index % 90 === 0 ? 2 : 1);
      for (const [id, callback] of [...frames]) if (frames.delete(id)) callback(now);
    }
  });
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
});
it("keeps steady 50Hz submission fallback at full quality for ten seconds", async () => {
  fake.draw.mockReturnValue({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true });
  await render({ page: "content" }); await advance(10000, 50);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
});
it("prefers actual GPU timings and does not treat sleep as a blocked submission", async () => {
  let attempts = 0;
  fake.draw.mockImplementation(() => {
    const submitted = attempts++ % 6 === 0;
    return { cpuMs: 0, gpuMs: submitted ? 2 : null, submitted, pointsSubmitted: submitted };
  });
  await render({ page: "content" }); await advance(4200, 100);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
  fake.draw.mockReturnValue({ cpuMs: 0, gpuMs: null, submitted: true, pointsSubmitted: true });
  await act(async () => { hidden = true; document.dispatchEvent(new Event("visibilitychange")); });
  now += 30000;
  await act(async () => { hidden = false; document.dispatchEvent(new Event("visibilitychange")); });
  await advance(500, 100);
  expect(fake.setTier.mock.calls.at(-1)![0].dprCap).toBe(2);
});
it("renders every available full-policy RAF callback without an idle frame cap", async () => {
  await render();
  const count = fake.draw.mock.calls.length;
  await advance(100, 120);
  expect(fake.draw.mock.calls.length - count).toBe(12);
  expect(fake.pollFrameComplete).not.toHaveBeenCalled();
});
it("reports a settled running world while its frames keep moving", async () => {
  await render();
  await render({ phase: "running" }); await advance(5000);
  expect(fake.draw.mock.calls.at(-1)![0].settled).toBe(true);
  expect(scene().dataset.worldSettled).toBe("true");
  const count = fake.draw.mock.calls.length;
  await advance(700);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(count);
  expect(scene().dataset.worldSettled).toBe("true");
});
it("does not poll completion while paused or create a static completion loop", async () => {
  await render(); fake.pollFrameComplete.mockReturnValue(false);
  await render({ phase: "running" }); await advance(5000);
  await render({ phase: "running", paused: true });
  const polls = fake.pollFrameComplete.mock.calls.length;
  await advance(700);
  expect(fake.pollFrameComplete).toHaveBeenCalledTimes(polls); expect(frames.size).toBe(0);
  await render({ phase: "running", reducedMotion: true });
  const draws = fake.draw.mock.calls.length;
  await advance(700);
  expect(fake.draw).toHaveBeenCalledTimes(draws); expect(frames.size).toBe(0);
  expect(scene().dataset.worldSettled).toBe("false");
});
it("counts only actual submissions while skipped callbacks advance the attempt clock", async () => {
  await render(); const count = scene().dataset.worldFrames;
  fake.draw.mockClear(); fake.draw.mockReturnValue({ cpuMs: 0, gpuMs: null, submitted: false, pointsSubmitted: false });
  await advance(200, 100);
  expect(fake.draw).toHaveBeenCalledTimes(20);
  expect(scene().dataset.worldFrames).toBe(count);
  for (const [, dt] of fake.draw.mock.calls) expect(dt).toBeCloseTo(.01, 6);
  fake.draw.mockReturnValue({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true });
  await advance(10, 100);
  expect(Number(scene().dataset.worldFrames)).toBe(Number(count) + 1);
});
it("keeps attempting running frames while a draw is backpressured", async () => {
  await render(); const count = Number(scene().dataset.worldFrames);
  fake.draw.mockReturnValue({ cpuMs: 0, gpuMs: null, submitted: false, pointsSubmitted: false });
  await render({ phase: "running" }); await advance(5000);
  expect(fake.draw.mock.calls.at(-1)![0].settled).toBe(true);
  expect(Number(scene().dataset.worldFrames)).toBe(count);
  const attempts = fake.draw.mock.calls.length;
  await advance(100);
  expect(fake.draw.mock.calls.length).toBeGreaterThan(attempts);
  expect(Number(scene().dataset.worldFrames)).toBe(count);
  fake.draw.mockReturnValue({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true });
  await advance(20);
  expect(Number(scene().dataset.worldFrames)).toBeGreaterThan(count);
  expect(frames.size).toBeGreaterThan(0);
});
it("does not poll a backpressured frame while paused or hidden", async () => {
  await render();
  fake.draw.mockReturnValue({ cpuMs: 0, gpuMs: null, submitted: false, pointsSubmitted: false });
  await advance(50); await render({ paused: true });
  expect(frames.size).toBe(1);
  const count = fake.draw.mock.calls.length; await advance(200);
  // One still attempt serves the pause; a rejected submission is not retried
  // behind the modal.
  expect(fake.draw.mock.calls.length).toBe(count + 1);
  expect(frames.size).toBe(0);
  await render();
  await act(async () => { hidden = true; document.dispatchEvent(new Event("visibilitychange")); });
  expect(frames.size).toBe(0);
});
async function pointer(type: string, target: Element, init: Partial<MouseEventInit> = {}) {
  await act(async () => {
    const event = new MouseEvent(type, { clientX: 500, clientY: 400, bubbles: true, button: 0, ...init });
    Object.assign(event, { pointerId: 1, pointerType: "mouse" }); target.dispatchEvent(event);
  });
}
function target(markup = "<div></div>") { container.insertAdjacentHTML("beforeend", markup); return container.lastElementChild!; }
it("presses blank home space and turns a short release into one shock", async () => {
  await render(); const blank = target();
  await pointer("pointerdown", blank); expect(fake.press).toHaveBeenCalledTimes(1);
  now += 100; await pointer("pointerup", blank);
  expect(fake.release).toHaveBeenCalled(); expect(fake.shock).toHaveBeenCalledTimes(1);
});
it("does not shock after a hold, drag or a rapid press with residual melt", async () => {
  await render(); const blank = target();
  await pointer("pointerdown", blank); now += 500; await pointer("pointerup", blank);
  expect(fake.shock).not.toHaveBeenCalled();
  await pointer("pointerdown", blank); await pointer("pointermove", blank, { clientX: 550 }); now += 100;
  await pointer("pointerup", blank, { clientX: 550 }); expect(fake.shock).not.toHaveBeenCalled();
  fake.melt = .7; await pointer("pointerdown", blank); now += 50; await pointer("pointerup", blank);
  expect(fake.shock).not.toHaveBeenCalled(); expect(fake.release).toHaveBeenCalled();
});
it("leaves controls, readable copy and drag regions outside the press field", async () => {
  await render();
  for (const markup of ['<button>Launch</button>', '<p>Readable text<span></span></p>', '<div data-tauri-drag-region></div>', '<article data-visual-owner="lattice"></article>']) {
    await pointer("pointerdown", target(markup));
  }
  expect(fake.press).not.toHaveBeenCalled();
});
it("only presses on home, and disabling motion releases an existing hold", async () => {
  await render({ page: "content" }); await pointer("pointerdown", target()); expect(fake.press).not.toHaveBeenCalled();
  await render(); await pointer("pointerdown", target()); expect(fake.press).toHaveBeenCalledTimes(1);
  await render({ effects: "lite" }); expect(fake.release).toHaveBeenCalled();
  fake.press.mockClear(); await pointer("pointerdown", target()); expect(fake.press).not.toHaveBeenCalled();
});
it("releases a hold on pointer cancellation and blur without adding a shock", async () => {
  await render(); const blank = target(); await pointer("pointerdown", blank); await pointer("pointercancel", blank);
  expect(fake.release).toHaveBeenCalled(); fake.release.mockClear();
  await pointer("pointerdown", blank); window.dispatchEvent(new Event("blur"));
  expect(fake.release).toHaveBeenCalled(); expect(fake.shock).not.toHaveBeenCalled();
});
it("reports solid material when float targets are unavailable without overwriting the request", async () => {
  fake.capabilities.floatTargets = false; await render();
  expect(scene().dataset.worldMaterial).toBe("solid");
  expect(fake.draw.mock.calls.at(-1)![0].lat).toBe(0);
});
it("measures the character anchor and retains its last NDC while another page is mounted", async () => {
  const anchor = document.createElement("div"); anchor.dataset.worldAnchor = "";
  anchor.getBoundingClientRect = () => new DOMRect(300, 100, 200, 400);
  document.body.append(anchor);
  try {
    await render();
    expect(fake.setAnchor.mock.calls.at(-1)![0][0]).toBeCloseTo(-.21875);
    expect(fake.setAnchor.mock.calls.at(-1)![0][1]).toBeCloseTo(-.3020833333);
    anchor.getBoundingClientRect = () => new DOMRect(600, 50, 100, 500);
    await act(async () => window.dispatchEvent(new Event("resize")));
    expect(fake.setAnchor.mock.calls.at(-1)![0][0]).toBeCloseTo(.26953125);
    expect(fake.setAnchor.mock.calls.at(-1)![0][1]).toBeCloseTo(-.4322916667);
    anchor.remove(); await render({ page: "content" });
    expect(fake.setAnchor.mock.calls.at(-1)![0][0]).toBeCloseTo(.26953125);
    expect(fake.setAnchor.mock.calls.at(-1)![0][1]).toBeCloseTo(-.4322916667);
  } finally { anchor.remove(); }
});
it("remeasures a newly committed anchor and paints one static frame on its layout event", async () => {
  await render({ reducedMotion: true });
  const anchor = document.createElement("div"); anchor.dataset.worldAnchor = "";
  anchor.getBoundingClientRect = () => new DOMRect(300, 100, 200, 400);
  document.body.append(anchor);
  try {
    const draws = fake.draw.mock.calls.length;
    await act(async () => window.dispatchEvent(new Event("vx:world-anchor")));
    expect(fake.setAnchor.mock.calls.at(-1)![0][0]).toBeCloseTo(-.21875);
    expect(fake.draw.mock.calls.length).toBe(draws + 1);
  } finally { anchor.remove(); }
});
it("observes a replacement home anchor even when its geometry matches the prior node", async () => {
  const observed = new Set<Element>();
  vi.stubGlobal("ResizeObserver", class {
    observe(element: Element) { observed.add(element); }
    unobserve(element: Element) { observed.delete(element); }
    disconnect() { observed.clear(); }
  });
  const first = document.createElement("div"); first.dataset.worldAnchor = "";
  first.getBoundingClientRect = () => new DOMRect(300, 100, 200, 400);
  document.body.append(first);
  await render({ reducedMotion: true });
  const replacement = first.cloneNode() as HTMLElement;
  replacement.getBoundingClientRect = first.getBoundingClientRect;
  first.remove(); document.body.append(replacement);
  try {
    await act(async () => window.dispatchEvent(new Event("vx:world-anchor")));
    expect(observed.has(replacement)).toBe(true);
    expect(observed.has(first)).toBe(false);
  } finally { first.remove(); replacement.remove(); }
});
it("publishes the actual rounded crystal frontier and returns to zero after cancel", async () => {
  await render({ phase: "preparing", fraction: .37 }); await advance(3000);
  expect(scene().dataset.worldFront).toBe("80");
  await render(); await advance(3000);
  expect(scene().dataset.worldFront).toBe("0");
});
it("shocks once from the character anchor on a new preparation, without replay on progress", async () => {
  await render();
  await render({ phase: "preparing", fraction: 0 });
  expect(fake.shock).toHaveBeenCalledExactlyOnceWith(fake.setAnchor.mock.calls.at(-1)![0]);
  await render({ phase: "preparing", fraction: .6 });
  expect(fake.shock).toHaveBeenCalledTimes(1);
});
it("does not create a launch shock for initial preparation or a static scene", async () => {
  await render({ phase: "preparing", fraction: .3 });
  expect(fake.shock).not.toHaveBeenCalled();
  await render({ reducedMotion: true });
  await render({ reducedMotion: true, phase: "preparing", fraction: 0 });
  expect(fake.shock).not.toHaveBeenCalled();
});

it("keeps camera continuity and never jumps scalars or restarts intro on preview option changes", async () => {
  await render({ scene: "horizon", material: "lattice" });
  await advance(100);
  const beforeEye = [...fake.draw.mock.calls.at(-1)![0].eye];
  const beforeAt = [...fake.draw.mock.calls.at(-1)![0].at];

  // Simulate an elapsed idle gap before toggling material in the preview.
  now += 800;
  await render({ scene: "horizon", material: "solid" });
  const materialSwitch = fake.draw.mock.calls.at(-1)![0];
  expect(materialSwitch.eye).toEqual(beforeEye);
  expect(materialSwitch.at).toEqual(beforeAt);
  expect(materialSwitch.lat).toBe(1);
  expect(materialSwitch.morph.transit).toBe(0);
  expect(materialSwitch.introActive).toBe(false);
  expect(document.documentElement.dataset.worldIntro).toBe("off");
  expect(bridge.create).toHaveBeenCalledTimes(1);

  await advance(100);
  const midMaterial = fake.draw.mock.calls.at(-1)![0];
  expect(midMaterial.eye).toEqual(beforeEye);
  expect(midMaterial.lat).toBeLessThan(1);
  expect(midMaterial.lat).toBeGreaterThan(0);

  // Switching scene after another idle gap starts from the current camera without a jump.
  now += 800;
  await render({ scene: "massif", material: "solid" });
  const sceneSwitch = fake.draw.mock.calls.at(-1)![0];
  expect(sceneSwitch.eye).toEqual(beforeEye);
  expect(sceneSwitch.at).toEqual(beforeAt);
  expect(sceneSwitch.profile).toBe(0);
  expect(sceneSwitch.morph.transit).toBe(0);
  expect(sceneSwitch.introActive).toBe(false);
  expect(bridge.create).toHaveBeenCalledTimes(1);
});

it("disables pointer picking and hover highlight on non-home pages and restores it on home", async () => {
  await render({ page: "home" });
  const blank = target();
  await pointer("pointermove", blank, { clientX: 400, clientY: 300 });
  expect(fake.setPointer).toHaveBeenLastCalledWith(expect.any(Array));

  // Leaving home immediately clears the pointer and ignores further moves.
  fake.setPointer.mockClear();
  await render({ page: "content" });
  expect(fake.setPointer).toHaveBeenCalledWith(null);
  fake.setPointer.mockClear();
  await pointer("pointermove", blank, { clientX: 520, clientY: 360 });
  expect(fake.setPointer).not.toHaveBeenCalled();

  // Paused / hidden scenes also keep pointer picking disabled.
  await render({ page: "home", paused: true });
  await pointer("pointermove", blank, { clientX: 520, clientY: 360 });
  expect(fake.setPointer).not.toHaveBeenCalled();

  // Returning to visible home restores hover picking immediately.
  await render({ page: "home", paused: false });
  await pointer("pointermove", blank, { clientX: 520, clientY: 360 });
  expect(fake.setPointer).toHaveBeenLastCalledWith(expect.any(Array));
});

it("clears the floor hover target when a game starts so the highlight fades out", async () => {
  await render({ page: "home" });
  const blank = target();
  await pointer("pointermove", blank, { clientX: 900, clientY: 250 });
  expect(fake.setPointer).toHaveBeenLastCalledWith(expect.any(Array));
  fake.setPointer.mockClear();
  await render({ page: "home", phase: "preparing", fraction: .2 });
  expect(fake.setPointer).toHaveBeenCalledWith(null);
  fake.setPointer.mockClear();
  await render({ page: "home", phase: "running" });
  expect(fake.setPointer).toHaveBeenCalledWith(null);
});

it("cross-fades reduced-motion launch updates instead of cutting between static frames", async () => {
  const context = { drawImage: vi.fn(), clearRect: vi.fn(), globalAlpha: 1, globalCompositeOperation: "copy" };
  const getContext = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement, kind: string) {
    return kind === "2d" ? context as unknown as CanvasRenderingContext2D : null;
  } as typeof HTMLCanvasElement.prototype.getContext);
  const animations: Array<{ onfinish: (() => void) | null; cancel: ReturnType<typeof vi.fn> }> = [];
  const animate = vi.fn((_keyframes: Keyframe[] | PropertyIndexedKeyframes | null, _options?: number | KeyframeAnimationOptions) => {
    const animation = { onfinish: null as (() => void) | null, cancel: vi.fn() };
    animations.push(animation);
    return animation as unknown as Animation;
  });
  const proto = HTMLCanvasElement.prototype as unknown as { animate?: typeof animate };
  const hadAnimate = typeof proto.animate === "function";
  const previousAnimate = proto.animate;
  proto.animate = animate;
  try {
    await render({ reducedMotion: true, phase: "preparing", fraction: 0 });
    const canvas = scene().querySelector("canvas.world-scene__canvas") as HTMLCanvasElement;
    canvas.width = 64;
    canvas.height = 36;
    await render({ reducedMotion: true, phase: "preparing", fraction: .5 });
    await render({ reducedMotion: true, phase: "preparing", fraction: 1, starting: true });
    expect(animate).toHaveBeenCalled();
    const overlay = scene().querySelector(".world-scene__crossfade");
    expect(overlay).not.toBeNull();
    const options = animate.mock.calls.at(-1)![1] as KeyframeAnimationOptions;
    expect(options.duration).toBe(MOTION.duration.slow * 1000);
    await act(async () => { animations.at(-1)!.onfinish?.(); });
    expect(scene().querySelector(".world-scene__crossfade")).toBeNull();
    const calls = animate.mock.calls.length;
    await render({ reducedMotion: true, scene: "massif" });
    expect(animate.mock.calls.length).toBe(calls + 1);
    expect(scene().querySelector(".world-scene__crossfade")).not.toBeNull();
  } finally {
    if (hadAnimate) proto.animate = previousAnimate;
    else delete proto.animate;
    getContext.mockRestore();
  }
});

async function withCrossfadeProbe(run: (animate: ReturnType<typeof vi.fn>) => Promise<void>) {
  const context = { drawImage: vi.fn(), clearRect: vi.fn(), globalAlpha: 1, globalCompositeOperation: "copy" };
  const getContext = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement, kind: string) {
    return kind === "2d" ? context as unknown as CanvasRenderingContext2D : null;
  } as typeof HTMLCanvasElement.prototype.getContext);
  const animate = vi.fn(() => ({ onfinish: null, cancel: vi.fn() }) as unknown as Animation);
  const proto = HTMLCanvasElement.prototype as unknown as { animate?: typeof animate };
  const hadAnimate = typeof proto.animate === "function";
  const previousAnimate = proto.animate;
  proto.animate = animate;
  try { await run(animate); } finally {
    if (hadAnimate) proto.animate = previousAnimate;
    else delete proto.animate;
    getContext.mockRestore();
  }
}

it("cross-fades a reduced-motion still when the colours change", async () => {
  await withCrossfadeProbe(async (animate) => {
    await render({ reducedMotion: true, page: "content" });
    const canvas = scene().querySelector("canvas.world-scene__canvas") as HTMLCanvasElement;
    canvas.width = 64; canvas.height = 36;
    // A second still keeps a picture to fade from.
    await render({ reducedMotion: true, page: "content", scene: "massif" });
    await advance(100);
    const calls = animate.mock.calls.length;
    await act(async () => {
      publishColourState({ scale: buildAccentScale("#cc3366", "dark"), ambientPalette: deriveAmbientPalette("#cc3366", "dark"), theme: "dark" });
    });
    await advance(100);
    expect(fake.setPalette.mock.calls.at(-1)![0].accent).toEqual([.8, .2, .4]);
    expect(animate.mock.calls.length, "the new colours cut in").toBe(calls + 1);
    expect(scene().querySelector(".world-scene__crossfade")).not.toBeNull();
    // A theme change publishes its colours a step before the page's theme follows:
    // the still changes, and fades, once the new theme is drawn.
    const beforeTheme = animate.mock.calls.length;
    await act(async () => {
      publishColourState({ scale: buildAccentScale("#cc3366", "light"), ambientPalette: deriveAmbientPalette("#cc3366", "light"), theme: "light" });
    });
    await advance(100);
    expect(fake.setPalette.mock.calls.at(-1)![0].light).toBe(false);
    await act(async () => { document.documentElement.dataset.theme = "light"; });
    await advance(100);
    expect(fake.setPalette.mock.calls.at(-1)![0].light).toBe(true);
    expect(animate.mock.calls.length, "the new theme cut in").toBe(beforeTheme + 1);
  });
});

it("never cross-fades from a still left over from before the world moved again", async () => {
  await withCrossfadeProbe(async (animate) => {
    await render({ reducedMotion: true, page: "home" });
    const canvas = scene().querySelector("canvas.world-scene__canvas") as HTMLCanvasElement;
    canvas.width = 64; canvas.height = 36;
    // Two more stills: the first keeps a picture, the second fades from it.
    await render({ reducedMotion: true, page: "home", scene: "massif" });
    await advance(100);
    await render({ reducedMotion: true, page: "home", scene: "horizon" });
    await advance(100);
    const stills = animate.mock.calls.length;
    expect(stills).toBe(1);
    // Motion comes back, the page changes, and motion is reduced again.
    await render({ reducedMotion: false, page: "home" });
    await advance(100);
    await render({ reducedMotion: false, page: "content" });
    await advance(600);
    const calls = animate.mock.calls.length;
    await render({ reducedMotion: true, page: "content" });
    await advance(100);
    expect(scene().dataset.worldTier).toBe("static");
    expect(animate.mock.calls.length, "the old Home still was faded in over the page").toBe(calls);
  });
});

it("keeps the Home canvas data-world-reveal='hidden' until an anchored frame is submitted", async () => {
  await render({ reducedMotion: true, page: "home" });
  expect(scene().dataset.worldReveal).toBe("hidden");

  const anchor = document.createElement("div");
  anchor.dataset.worldAnchor = "";
  anchor.getBoundingClientRect = () => new DOMRect(600, 400, 4, 4);
  document.body.append(anchor);
  try {
    await act(async () => window.dispatchEvent(new Event("vx:world-anchor")));
    expect(scene().dataset.worldReveal).toBe("shown");
  } finally {
    anchor.remove();
  }
});

it("gates world hover to blank world outside [data-no-world-hover] zones and clears on blur or pointerout", async () => {
  await render({ page: "home" });
  const noHover = document.createElement("div");
  noHover.setAttribute("data-no-world-hover", "");
  const consoleBox = document.createElement("div");
  consoleBox.className = "vx-home__stage";
  consoleBox.setAttribute("data-no-world-hover", "");
  const toastBox = document.createElement("div");
  toastBox.className = "vx-toast-host";
  toastBox.setAttribute("data-no-world-hover", "");
  const recentBox = document.createElement("div");
  recentBox.className = "vx-home__recent";
  recentBox.setAttribute("data-no-world-hover", "");
  const charCol = document.createElement("div");
  charCol.className = "vx-home__char-col";
  charCol.setAttribute("data-no-world-hover", "");
  noHover.append(consoleBox, toastBox, recentBox, charCol);
  document.body.append(noHover);

  try {
    for (const el of [consoleBox, toastBox, recentBox, charCol]) {
      fake.setPointer.mockClear();
      await act(async () => el.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 300, clientY: 300, pointerType: "mouse" })));
      expect(fake.setPointer).toHaveBeenLastCalledWith(null);
    }

    fake.setPointer.mockClear();
    await act(async () => target().dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 900, clientY: 250, pointerType: "mouse" })));
    expect(fake.setPointer).toHaveBeenLastCalledWith(expect.any(Array));

    fake.setPointer.mockClear();
    await act(async () => window.dispatchEvent(new MouseEvent("pointerout", { bubbles: true, relatedTarget: null })));
    expect(fake.setPointer).toHaveBeenCalledWith(null);

    await act(async () => target().dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 900, clientY: 250, pointerType: "mouse" })));
    fake.setPointer.mockClear();
    await act(async () => window.dispatchEvent(new FocusEvent("blur")));
    expect(fake.setPointer).toHaveBeenCalledWith(null);
    await act(async () => window.dispatchEvent(new Event("focus")));

    // Suppress hover for 1000 ms after returning from preparing/running to idle.
    await render({ page: "home", phase: "preparing", fraction: .2 });
    await render({ page: "home", phase: "idle", fraction: null });
    fake.setPointer.mockClear();
    await act(async () => target().dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 900, clientY: 250, pointerType: "mouse" })));
    expect(fake.setPointer).toHaveBeenLastCalledWith(null);
    now += 1050;
    await act(async () => target().dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 900, clientY: 250, pointerType: "mouse" })));
    expect(fake.setPointer).toHaveBeenLastCalledWith(expect.any(Array));
  } finally {
    noHover.remove();
  }
});
function idleCallbacks() {
  const pending = new Map<number, IdleRequestCallback>();
  let handles = 0;
  const request = vi.fn((callback: IdleRequestCallback, _options?: IdleRequestOptions) => { pending.set(++handles, callback); return handles; });
  const cancel = vi.fn((handle: number) => { pending.delete(handle); });
  vi.stubGlobal("requestIdleCallback", request);
  vi.stubGlobal("cancelIdleCallback", cancel);
  const flush = (deadline: IdleDeadline = { didTimeout: false, timeRemaining: () => 10 }) => {
    for (const [handle, callback] of [...pending]) if (pending.delete(handle)) callback(deadline);
  };
  return { pending, request, cancel, flush };
}
it("queues one idle shader prewarm on the renderer after the first submitted Home frame", async () => {
  const idle = idleCallbacks();
  // Start on a content page so the cold intro is consumed in any test order.
  await render({ page: "content" }); await advance(100);
  expect(fake.draw).toHaveBeenCalled();
  expect(idle.request).not.toHaveBeenCalled();
  await render(); await advance(500);
  expect(idle.request).toHaveBeenCalledTimes(1);
  expect(idle.request.mock.calls[0][1]).toEqual({ timeout: 500 });
  expect(fake.prewarmSlice).not.toHaveBeenCalled();
  await act(async () => idle.flush());
  expect(fake.prewarmSlice).toHaveBeenCalledTimes(1);
  expect(fake.prewarmSlice).toHaveBeenCalledWith(0);
  // The renderer answered done: no further idle work and no second schedule.
  expect(idle.pending.size).toBe(0);
  await render({ page: "content" }); await render(); await advance(200);
  expect(idle.request).toHaveBeenCalledTimes(1);
});
it("cancels a queued prewarm on unmount", async () => {
  const idle = idleCallbacks();
  // A page change owns its first Home frame on the next animation frame.
  await render({ page: "content" }); await render(); await advance(16);
  expect(idle.request).toHaveBeenCalledTimes(1);
  await act(async () => root.render(null));
  expect(idle.cancel).toHaveBeenCalledTimes(1);
  expect(idle.pending.size).toBe(0);
  expect(fake.prewarmSlice).not.toHaveBeenCalled();
});
it("cancels a queued prewarm on context loss and queues a fresh one after restoration", async () => {
  const idle = idleCallbacks();
  await render({ page: "content" }); await render(); await advance(16);
  expect(idle.request).toHaveBeenCalledTimes(1);
  await act(async () => callbacks.onLost());
  expect(idle.cancel).toHaveBeenCalledTimes(1);
  expect(idle.pending.size).toBe(0);
  await act(async () => callbacks.onRestored());
  // The prewarm cue is the first accepted frame, and a restored commit now
  // defers that frame to the next rAF (measuring and submitting inside the
  // restoration callback is the stall the deferred path exists to avoid).
  await advance(16);
  expect(idle.request).toHaveBeenCalledTimes(2);
  expect(fake.prewarmSlice).not.toHaveBeenCalled();
});
it("never queues a prewarm for the static tier, Lite or high contrast", async () => {
  const idle = idleCallbacks();
  await render({ page: "content" });
  await render({ reducedMotion: true }); await advance(200);
  expect(scene().dataset.worldTier).toBe("static");
  await render({ effects: "lite" }); await advance(200);
  expect(scene().dataset.worldTier).toBe("css");
  document.documentElement.dataset.highContrast = "true";
  try {
    await render(); await advance(200);
    expect(scene().dataset.worldTier).toBe("static");
  } finally { delete document.documentElement.dataset.highContrast; }
  expect(idle.request).not.toHaveBeenCalled();
  expect(fake.prewarmSlice).not.toHaveBeenCalled();
});

it("Aurora routes directional picks to solid and lattice and cancels before the next draw", async () => {
  const { requestWorldGlyph, interruptWorldGlyph } = await import("./world/glyphConstellation");
  await render({ material: "solid" });
  await act(async () => requestWorldGlyph("forge", 1));
  await advance(120);
  expect(fake.draw.mock.calls.at(-1)![0]).toMatchObject({
    terrainFlip: { family: "forge", direction: 1 }, glyph: { active: false },
  });
  await advance(800);
  expect(fake.draw.mock.calls.at(-1)![0]).toMatchObject({ terrainFlip: null, glyph: { active: false } });

  await render();
  await act(async () => {
    requestWorldGlyph("fabric", 1);
    interruptWorldGlyph();
  });
  await advance(800);
  expect(fake.draw.mock.calls.at(-1)![0]).toMatchObject({ terrainFlip: null, glyph: { active: false } });
  await act(async () => requestWorldGlyph("quilt", -1));
  await advance(100);
  expect(fake.draw.mock.calls.at(-1)![0].terrainFlip).toMatchObject({ direction: -1 });
  expect(scene().dataset.worldGlyph).toBe("idle");
  await advance(700);
  expect(scene().dataset.worldGlyph).toBe("gather");
  expect(fake.draw.mock.calls.at(-1)![0].glyph.family).toBe("quilt");
  expect(bridge.create).toHaveBeenCalledTimes(1);
});

it("Aurora suppresses terrain switches on wallpaper, paused and static surfaces without replaying them", async () => {
  const { requestWorldGlyph } = await import("./world/glyphConstellation");
  await render({ material: "solid" });
  await act(async () => requestWorldGlyph("fabric", 1));
  await advance(100);
  expect(fake.draw.mock.calls.at(-1)![0].terrainFlip).not.toBeNull();
  fake.draw.mockClear();
  for (const props of [
    { customBackground: true }, { paused: true }, { reducedMotion: true }, { scenic: true }, { page: "content" },
  ] as const) {
    await render(props);
    await act(async () => requestWorldGlyph("forge", -1));
    await advance(100);
    await render();
    await advance(100);
  }
  expect(fake.draw.mock.calls.every(([frame]) => frame.terrainFlip === null && !frame.glyph.active)).toBe(true);
});

it("triggers, interrupts, and skips the world glyph constellation according to tier and interactions", async () => {
  const { requestWorldGlyph } = await import("./world/glyphConstellation");
  await render({ page: "home", material: "lattice", effects: "full" });
  expect(scene().dataset.worldGlyph).toBe("idle");

  // Triggers in animated full lattice mode on Home.
  await act(async () => requestWorldGlyph("fabric"));
  await advance(100);
  expect(scene().dataset.worldGlyph).toBe("gather");
  expect(fake.draw.mock.calls.at(-1)![0].glyph.family).toBe("fabric");
  expect(document.documentElement.dataset.worldIntro).toBe("off");

  // Pointer interaction interrupts immediately and settles back to idle.
  await pointer("pointerdown", target());
  await advance(50);
  expect(scene().dataset.worldGlyph).toBe("interrupt");
  await advance(400);
  expect(scene().dataset.worldGlyph).toBe("idle");

  // Cooldown suppresses immediate retrigger, then allows after >= 2500 ms.
  now += 2600;
  await act(async () => requestWorldGlyph("neoforge"));
  await advance(50);
  expect(scene().dataset.worldGlyph).toBe("gather");

  // Frame-budget exhaustion at lowest animated tier pauses the constellation. The glyph
  // runs on the visual clock, so 4.2 s of 10 fps wall time is only 1.4 s of glyph life:
  // it is still holding while the budget steps the tier down twice.
  fake.draw.mockReturnValue({ cpuMs: 25, gpuMs: 25, submitted: true, pointsSubmitted: true });
  await advance(4200, 10);
  expect(scene().dataset.worldGlyph).toBe("hold");
  // The third 2 s overrun window exhausts the lowest tier and interrupts the glyph. The
  // interrupt still lands inside the constellation's own 2.6 s visual life, so idle here
  // is the pause, not the natural end.
  await advance(3200, 10);
  expect(scene().dataset.worldGlyph).toBe("idle");
  fake.draw.mockReturnValue({ cpuMs: 2, gpuMs: null, submitted: true, pointsSubmitted: true });
  now += 3000;
  await act(async () => requestWorldGlyph("forge"));
  // The exhausted tier stays paused, so the next request never reaches the world.
  await advance(50);
  expect(scene().dataset.worldGlyph).toBe("idle");

  // Static/solid/lite modes ignore glyph triggers.
  await render({ reducedMotion: true });
  await act(async () => requestWorldGlyph("vanilla"));
  expect(scene().dataset.worldGlyph).toBe("idle");
});
