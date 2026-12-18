// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PlayerObject } from "skinview3d";
import { CharacterCanvas, disposeWarmCharacterViewer, resetCharacterStillCache } from "./CharacterCanvas";
import { GAIT_STOP_MS, GaitAnimation } from "./gait";

const { loadSkin, loadCape, viewers, MockViewer, viewerBackend } = vi.hoisted(() => {
  const loadSkin = vi.fn();
  const loadCape = vi.fn();
  const viewers: MockViewer[] = [];
  const viewerBackend = {
    createPlayer: null as unknown as () => import("skinview3d").PlayerObject,
    createClock: null as unknown as () => import("three").Clock,
  };
  class MockViewer {
    disposed = false;
    _disposed = false;
    _renderPaused = true;
    _animation: import("skinview3d").PlayerAnimation | null = null;
    animationID: number | null = null;
    declare renderPaused: boolean;
    autoRotate = false;
    declare animation: import("skinview3d").PlayerAnimation | null;
    declare draw: () => void;
    playerObject: import("skinview3d").PlayerObject;
    clock: import("three").Clock;
    scene = { traverse: vi.fn() };
    controls = {
      enablePan: false,
      enableDamping: false,
      enableRotate: true,
      enableZoom: true,
      minDistance: 30,
      maxDistance: 140,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      update: vi.fn(),
    };
    playerWrapper = { rotation: { x: 0, y: 0, set: vi.fn() }, visible: true };
    camera = { position: { length: () => 60, multiplyScalar: vi.fn() } };
    composer = { dispose: vi.fn() };
    fxaaPass = { material: { dispose: vi.fn() } };
    renderer = { forceContextLoss: vi.fn(), getContext: () => ({ isContextLost: () => false }) };
    constructor(public options: unknown) {
      this.playerObject = viewerBackend.createPlayer();
      this.clock = viewerBackend.createClock();
      viewers.push(this);
    }
    setSize = vi.fn();
    render = vi.fn();
    dispose = vi.fn(() => {
      this.disposed = true;
      this._disposed = true;
      // The real SkinViewer cancels its pending draw loop here. Mirroring that
      // keeps a viewer unmounted inside a test from leaving a stray frame in
      // the queue of the next mount (the frame-partition test remounts).
      if (this.animationID !== null) {
        window.cancelAnimationFrame(this.animationID);
        this.animationID = null;
      }
    });
    resetCameraPose = vi.fn();
  }
  return { loadSkin, loadCape, viewers, MockViewer, viewerBackend };
});
let rejectNextSkin = false;
let rejectNextCape = false;

vi.mock("skinview3d", async (importOriginal) => {
  const upstream = await importOriginal<typeof import("skinview3d")>();
  const { Clock } = await import("three");
  viewerBackend.createPlayer = () => new upstream.PlayerObject();
  viewerBackend.createClock = () => new Clock();
  // Keep upstream time, pause, and pose reset behavior real; replace only WebGL.
  for (const property of ["animation", "renderPaused", "draw"]) {
    Object.defineProperty(MockViewer.prototype, property, Object.getOwnPropertyDescriptor(upstream.SkinViewer.prototype, property)!);
  }
  return { ...upstream, SkinViewer: MockViewer };
});

vi.mock("../../components/skinTexture", () => ({
  SkinTextureLoader: class {
    load = loadSkin;
    cancel = vi.fn();
    dispose = vi.fn();
  },
  CapeTextureLoader: class {
    load = loadCape;
    cancel = vi.fn();
    dispose = vi.fn();
  },
}));

let root: Root;
let container: HTMLDivElement;
let intersectionCallback: IntersectionObserverCallback | undefined;
let pageHidden = false;
let reducedMotion = false;
let frameTime = 0;
let nextFrameId = 0;
const scheduledFrames = new Map<number, FrameRequestCallback>();

function advanceFrame(milliseconds: number) {
  frameTime += milliseconds;
  const next = scheduledFrames.entries().next().value;
  if (!next) throw new Error("No scheduled character frame");
  scheduledFrames.delete(next[0]);
  next[1](frameTime);
}

async function render(props: Parameters<typeof CharacterCanvas>[0]) {
  await act(async () => {
    root.render(createElement(CharacterCanvas, props));
  });
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  disposeWarmCharacterViewer();
  resetCharacterStillCache();
  viewers.length = 0;
  rejectNextSkin = false;
  rejectNextCape = false;
  pageHidden = false;
  reducedMotion = false;
  frameTime = 0;
  nextFrameId = 0;
  scheduledFrames.clear();
  vi.spyOn(performance, "now").mockImplementation(() => frameTime);
  vi.stubGlobal("requestAnimationFrame", vi.fn((callback: FrameRequestCallback) => {
    const id = ++nextFrameId;
    scheduledFrames.set(id, callback);
    return id;
  }));
  vi.stubGlobal("cancelAnimationFrame", vi.fn((id: number) => scheduledFrames.delete(id)));
  vi.spyOn(document, "hidden", "get").mockImplementation(() => pageHidden);
  loadSkin.mockReset();
  loadCape.mockReset();
  loadSkin.mockImplementation(async () => {
    if (rejectNextSkin) throw new Error("damaged skin");
    return true;
  });
  loadCape.mockImplementation(async () => {
    if (rejectNextCape) throw new Error("damaged cape");
    return true;
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn(() => ({ matches: reducedMotion, addEventListener: vi.fn(), removeEventListener: vi.fn(), addListener: vi.fn(), removeListener: vi.fn() })),
  });
  intersectionCallback = undefined;
  Object.defineProperty(globalThis, "IntersectionObserver", {
    configurable: true,
    value: class {
      constructor(callback: IntersectionObserverCallback) {
        intersectionCallback = callback;
      }
      observe = vi.fn();
      disconnect = vi.fn();
    },
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  disposeWarmCharacterViewer();
  container.remove();
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function pointer(type: string, clientX: number, pointerId = 1) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX, button: 0 });
  Object.defineProperties(event, { pointerId: { value: pointerId }, isPrimary: { value: true } });
  return event;
}

function drag(canvas: HTMLCanvasElement, from: number, to: number, stepPx = 5) {
  canvas.dispatchEvent(pointer("pointerdown", from));
  for (let x = from + Math.sign(to - from) * stepPx; Math.sign(to - from) * (to - x) >= 0; x += Math.sign(to - from) * stepPx) {
    frameTime += 16;
    canvas.dispatchEvent(pointer("pointermove", x));
  }
}

describe("CharacterCanvas", () => {
  it("turns with a sideways drag and eases back to the resting angle on release, without a jump", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", paused: true, spin: true, headPointer: { x: 1, y: 0 }, label: "Preview" });
    const viewer = viewers[0];
    const canvas = container.querySelector("canvas")!;
    expect(container.querySelector(".vx-character-canvas")?.getAttribute("data-character-spin")).toBe("true");
    expect(viewer.playerWrapper.rotation.y).toBeCloseTo(-0.28, 9);

    drag(canvas, 100, 200);
    expect(canvas.dataset.spin).toBe("dragging");
    const turned = viewer.playerWrapper.rotation.y;
    expect(turned).toBeCloseTo(-0.28 + 100 * .011, 6);
    // A paused viewer draws each turned frame on request.
    expect(viewer.render).toHaveBeenCalled();
    // The pointer is turning the body, so the head stops following it.
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.y).toBe(0);

    frameTime += 16;
    canvas.dispatchEvent(pointer("pointerup", 200));
    expect(canvas.dataset.spin).toBe("returning");
    let previous = turned;
    let frames = 0;
    while (canvas.dataset.spin === "returning" && frames < 240) {
      advanceFrame(16);
      frames += 1;
      const yaw = viewer.playerWrapper.rotation.y;
      expect(Math.abs(yaw - previous)).toBeLessThan(.12);
      previous = yaw;
    }
    expect(canvas.dataset.spin).toBe("idle");
    expect(viewer.playerWrapper.rotation.y).toBeCloseTo(-0.28, 9);
    expect(frames).toBeLessThan(120);
    // At rest the head follows the pointer again.
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.y).toBeGreaterThan(0);
  });

  it("returns a full turn the short way round and picks a new drag up mid-return", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", paused: true, spin: true, label: "Preview" });
    const viewer = viewers[0];
    const canvas = container.querySelector("canvas")!;
    // About 330 degrees to the right is 30 degrees short of a full turn.
    drag(canvas, 0, 525);
    frameTime += 200;
    canvas.dispatchEvent(pointer("pointerup", 525));
    advanceFrame(16);
    const first = viewer.playerWrapper.rotation.y;
    expect(Math.abs(first - -0.28)).toBeLessThan(.6);
    advanceFrame(16);
    const second = viewer.playerWrapper.rotation.y;
    // Still easing, with no jump between the two frames.
    expect(Math.abs(second - first)).toBeLessThan(.12);
    expect(second).not.toBeCloseTo(-0.28, 3);

    canvas.dispatchEvent(pointer("pointerdown", 300));
    expect(canvas.dataset.spin).toBe("dragging");
    expect(viewer.playerWrapper.rotation.y).toBe(second);
    frameTime += 16;
    canvas.dispatchEvent(pointer("pointermove", 310));
    expect(viewer.playerWrapper.rotation.y).toBeCloseTo(second + 10 * .011, 6);
  });

  it("lets go and eases home when the spin is switched off mid-drag", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", paused: true, spin: true, label: "Preview" });
    const viewer = viewers[0];
    const canvas = container.querySelector("canvas")!;
    drag(canvas, 100, 160);
    await render({ skinUrl: "skin.png", animation: "idle", paused: true, spin: false, label: "Preview" });
    expect(canvas.dataset.spin).toBe("returning");
    for (let i = 0; i < 120 && canvas.dataset.spin === "returning"; i += 1) advanceFrame(16);
    expect(viewer.playerWrapper.rotation.y).toBeCloseTo(-0.28, 9);
    // Off means presses no longer turn it.
    canvas.dispatchEvent(pointer("pointerdown", 100));
    canvas.dispatchEvent(pointer("pointermove", 180));
    expect(viewer.playerWrapper.rotation.y).toBeCloseTo(-0.28, 9);
    expect(container.querySelector(".vx-character-canvas")?.getAttribute("data-character-spin")).toBe("false");
  });

  it("leaves the orbit-controlled workshop viewer and unrequested views alone", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", paused: true, interactive: true, spin: true, label: "Preview" });
    const canvas = container.querySelector("canvas")!;
    expect(container.querySelector(".vx-character-canvas")?.getAttribute("data-character-spin")).toBe("false");
    drag(canvas, 100, 200);
    expect(canvas.dataset.spin).toBe("idle");
    expect(viewers[0].playerWrapper.rotation.y).toBeCloseTo(-0.28, 9);
  });
  it("reports an immediate constructor failure once and waits for explicit retry", async () => {
    const construct = vi.spyOn(viewerBackend, "createPlayer").mockImplementation(() => { throw new Error("WebGL unavailable"); });
    const onError = vi.fn();
    const props = { skinUrl: "skin.png", deferMs: 0, label: "Preview", onError };
    await render(props);
    expect(construct).toHaveBeenCalledOnce();
    expect(onError).toHaveBeenCalledExactlyOnceWith("renderer.unavailable");
    expect(container.querySelector("canvas")).toBeNull();

    await render({ ...props, skinUrl: "replacement.png" });
    expect(construct).toHaveBeenCalledOnce();
    expect(onError).toHaveBeenCalledOnce();

    construct.mockRestore();
    await act(async () => container.querySelector<HTMLButtonElement>("[data-character-retry]")!.click());
    expect(viewers).toHaveLength(1);
    expect(loadSkin).toHaveBeenCalledExactlyOnceWith("replacement.png", "auto");
    expect(container.querySelector('[data-character-state="ready"]')).not.toBeNull();
  });

  it("defers the WebGL viewer and resource loads until its requested creation delay", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await render({ skinUrl: "skin.png", capeUrl: "cape.png", deferMs: 280, label: "Preview" });
    expect(viewers).toHaveLength(0);
    expect(loadSkin).not.toHaveBeenCalled();
    expect(container.querySelector("canvas")).toBeNull();
    expect(container.querySelector('[data-character-state="loading"]')).not.toBeNull();
    await act(async () => vi.advanceTimersByTime(279));
    expect(viewers).toHaveLength(0);
    await act(async () => vi.advanceTimersByTime(1));
    expect(viewers).toHaveLength(1);
    expect(loadSkin).toHaveBeenCalledExactlyOnceWith("skin.png", "auto");
    expect(loadCape).toHaveBeenCalledWith("cape.png", "cape");
    expect(container.querySelector('[data-character-state="ready"]')).not.toBeNull();
  });

  it("cancels pending creation when its canvas is removed", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await render({ skinUrl: "skin.png", deferMs: 280, label: "Preview" });
    await act(async () => vi.advanceTimersByTime(100));
    await act(async () => root.render(null));
    await act(async () => vi.advanceTimersByTime(1000));
    expect(viewers).toHaveLength(0);
    expect(loadSkin).not.toHaveBeenCalled();
  });

  it.each(["skin", "cape"] as const)("restarts only the pending delay when its %s URL changes", async (resource) => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const props = { skinUrl: "old-skin.png", capeUrl: "old-cape.png", deferMs: 280, interactive: true, label: "Preview" };
    await render(props);
    await act(async () => vi.advanceTimersByTime(200));
    const next = { ...props, ...(resource === "skin" ? { skinUrl: "new-skin.png" } : { capeUrl: "new-cape.png" }) };
    await render(next);
    await act(async () => vi.advanceTimersByTime(279));
    expect(viewers).toHaveLength(0);
    await act(async () => vi.advanceTimersByTime(1));
    expect(viewers).toHaveLength(1);
    expect(loadSkin).toHaveBeenCalledExactlyOnceWith(next.skinUrl, "auto");
    expect(loadCape).toHaveBeenCalledWith(next.capeUrl, "cape");
    const viewer = viewers[0];
    await render({ ...next, skinUrl: "later-skin.png", capeUrl: "later-cape.png" });
    expect(viewers).toHaveLength(1);
    expect(viewer.disposed).toBe(false);
    expect(loadSkin).toHaveBeenLastCalledWith("later-skin.png", "auto");
    expect(loadCape).toHaveBeenLastCalledWith("later-cape.png", "cape");
  });

  it("cleans StrictMode's first timer and creates one deferred interactive viewer", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await act(async () => root.render(createElement(StrictMode, null,
      createElement(CharacterCanvas, { skinUrl: "skin.png", deferMs: 280, interactive: true, label: "Preview" }))));
    expect(viewers).toHaveLength(0);
    await act(async () => vi.advanceTimersByTime(280));
    expect(viewers).toHaveLength(1);
    expect(loadSkin).toHaveBeenCalledExactlyOnceWith("skin.png", "auto");
    expect(container.querySelector("canvas")!.tabIndex).toBe(0);
    expect(viewers[0].autoRotate).toBe(true);
    await act(async () => root.render(null));
    expect(viewers[0].disposed).toBe(true);
    expect(container.querySelector("canvas")).toBeNull();
  });

  it("sprints with Minecraft's grounded limbs, the head forward and no bounce or lean", async () => {
    await render({ skinUrl: "skin.png", animation: "run", headPointer: { x: 1, y: 1 }, label: "Preview" });
    const viewer = viewers[0];
    const stride = viewer.animation!;
    const player = viewer.playerObject;
    expect(stride).toBeInstanceOf(GaitAnimation);
    let reach = 0;
    for (let frame = 0; frame < 120; frame += 1) {
      stride.update(player, 1 / 60);
      reach = Math.max(reach, Math.abs(player.skin.leftLeg.rotation.x));
      expect(player.skin.rightLeg.rotation.x).toBeCloseTo(-player.skin.leftLeg.rotation.x, 12);
      expect(player.position.length()).toBe(0);
      expect(player.rotation.x).toBe(0);
      expect(player.rotation.z).toBe(0);
      expect(player.skin.body.rotation.x).toBe(0);
      expect(player.skin.head.rotation.x).toBe(0);
      expect(player.skin.head.rotation.y).toBe(0);
    }
    expect(reach).toBeGreaterThan(.8);
    await render({ skinUrl: "skin.png", animation: "run", headPointer: { x: -1, y: -1 }, label: "Preview" });
    stride.update(player, 0);
    expect(player.rotation.x).toBe(0);
    expect(player.skin.head.rotation.x).toBe(0);
    expect(player.skin.head.rotation.y).toBe(0);
  });

  it("starts a sprint out of idle and stops it again with no joint jump", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", label: "Preview" });
    const viewer = viewers[0];
    const player = viewer.playerObject;
    for (let frame = 0; frame < 60; frame += 1) viewer.animation!.update(player, 1 / 60);
    const frames: { leg: number; armX: number; armZ: number; cape: number }[] = [];
    const sample = () => frames.push({
      leg: player.skin.leftLeg.rotation.x,
      armX: player.skin.leftArm.rotation.x,
      armZ: player.skin.leftArm.rotation.z,
      cape: player.cape.rotation.x,
    });
    sample();
    await render({ skinUrl: "skin.png", animation: "run", label: "Preview" });
    sample();
    for (let frame = 0; frame < 120; frame += 1) { viewer.animation!.update(player, 1 / 60); sample(); }
    const started = frames.length;
    await render({ skinUrl: "skin.png", animation: "idle", label: "Preview" });
    sample();
    for (let frame = 0; frame < 90; frame += 1) { viewer.animation!.update(player, 1 / 60); sample(); }

    // Stride and cadence grow together: the first frames out of standing barely
    // move, and the cape eases into its lift and out of it.
    expect(Math.abs(frames[4].leg)).toBeLessThan(.05);
    expect(Math.abs(frames[2].cape - frames[1].cape)).toBeLessThan(.008);
    const capeStep = (i: number) => frames[i].cape - frames[i - 1].cape;
    // frames[started] is the switch itself, drawn where the last frame was.
    expect(Math.abs(capeStep(started + 1) - capeStep(started - 1))).toBeLessThan(.012);
    // The steady stride's own fastest frame-to-frame change bounds every frame,
    // through the start, the stride, the stop and the hand-over to idle.
    let steady = 0;
    let steadyCape = 0;
    // Two full strides of the steady sprint.
    for (let i = started - 60; i < started; i += 1) {
      steady = Math.max(steady, Math.abs(frames[i].leg - frames[i - 1].leg));
      steadyCape = Math.max(steadyCape, Math.abs(frames[i].cape - frames[i - 1].cape));
    }
    for (let i = 1; i < frames.length; i += 1) {
      expect(Math.abs(frames[i].leg - frames[i - 1].leg)).toBeLessThanOrEqual(steady * 1.02);
      expect(Math.abs(frames[i].armX - frames[i - 1].armX)).toBeLessThanOrEqual(steady * 1.02);
      expect(Math.abs(frames[i].armZ - frames[i - 1].armZ)).toBeLessThan(.012);
      // The cape lifts and falls at about the speed it flutters in the stride, never in a snap.
      expect(Math.abs(frames[i].cape - frames[i - 1].cape)).toBeLessThanOrEqual(steadyCape * 1.4);
    }
    expect(Math.abs(frames.at(-1)!.leg)).toBeLessThan(.001);
  });

  it("follows the pace changes on screen: no pause at the start, and a restart mid-stop keeps its stride", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", label: "Preview" });
    const viewer = viewers[0];
    const player = viewer.playerObject;
    for (let frame = 0; frame < 60; frame += 1) viewer.animation!.update(player, 1 / 60);
    await render({ skinUrl: "skin.png", animation: "run", label: "Preview" });
    const start: number[] = [];
    for (let frame = 0; frame < 9; frame += 1) { viewer.animation!.update(player, 1 / 60); start.push(player.skin.leftLeg.rotation.x); }
    // A third of a tick in, the first step is under way at the gait's own pace,
    // not held back by the cross-fade from idle.
    const bare = new GaitAnimation((viewer.animation as GaitAnimation).gait);
    const reference = new PlayerObject();
    bare.progress = 8 / 60;
    bare.update(reference, 0);
    expect(Math.abs(start[8] - reference.skin.leftLeg.rotation.x)).toBeLessThan(.02);
    for (let frame = 0; frame < 111; frame += 1) viewer.animation!.update(player, 1 / 60);

    let steady = 0;
    let previous = player.skin.leftLeg.rotation.x;
    for (let frame = 0; frame < 30; frame += 1) {
      viewer.animation!.update(player, 1 / 60);
      steady = Math.max(steady, Math.abs(player.skin.leftLeg.rotation.x - previous));
      previous = player.skin.leftLeg.rotation.x;
    }
    await render({ skinUrl: "skin.png", animation: "idle", label: "Preview" });
    for (let frame = 0; frame < 9; frame += 1) {
      viewer.animation!.update(player, 1 / 60);
      previous = player.skin.leftLeg.rotation.x;
    }
    const legs: number[] = [previous];
    await render({ skinUrl: "skin.png", animation: "run", label: "Preview" });
    // The sprint picks up again from the stride still winding down, not from a standstill.
    expect((viewer.animation as GaitAnimation).gait.sample(0).amount).toBeGreaterThan(.3);
    legs.push(player.skin.leftLeg.rotation.x);
    for (let frame = 0; frame < 60; frame += 1) { viewer.animation!.update(player, 1 / 60); legs.push(player.skin.leftLeg.rotation.x); }
    for (let i = 1; i < legs.length; i += 1) expect(Math.abs(legs[i] - legs[i - 1])).toBeLessThanOrEqual(steady * 1.02);
  });

  it("applies walking pointer tracking smoothly toward the pointer on both axes", async () => {
    await render({ skinUrl: "skin.png", animation: "walk", headPointer: { x: 0.3, y: 0.5 }, label: "Preview" });
    const viewer = viewers[0];
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBeGreaterThan(0);
    expect(viewer.playerObject.skin.head.rotation.x).toBeLessThan(0.175);
    expect(viewer.playerObject.skin.head.rotation.y).toBeGreaterThan(0);
    expect(viewer.playerObject.skin.head.rotation.y).toBeLessThan(0.165);
    for (let i = 0; i < 60; i += 1) viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBeCloseTo(0.175, 3);
    expect(viewer.playerObject.skin.head.rotation.y).toBeCloseTo(0.165, 3);
  });

  it("eases the head back to rest on pointer leave and window blur without snapping on return", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", headPointer: { x: 2, y: -2 }, label: "Preview" });
    const viewer = viewers[0];
    for (let i = 0; i < 90; i += 1) viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBeCloseTo(-0.35, 3);
    expect(viewer.playerObject.skin.head.rotation.y).toBeCloseTo(0.55, 3);

    // Leaving eases back smoothly rather than snapping straight to 0.
    await render({ skinUrl: "skin.png", animation: "idle", headPointer: null, label: "Preview" });
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    const leavingX = viewer.playerObject.skin.head.rotation.x;
    const leavingY = viewer.playerObject.skin.head.rotation.y;
    expect(leavingX).toBeGreaterThan(-0.35);
    expect(leavingX).toBeLessThan(-0.2);
    expect(leavingY).toBeLessThan(0.55);
    expect(leavingY).toBeGreaterThan(0.35);

    // Returning mid-ease does not snap directly to the new target.
    await render({ skinUrl: "skin.png", animation: "idle", headPointer: { x: -1, y: 1 }, label: "Preview" });
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(Math.abs(viewer.playerObject.skin.head.rotation.x - leavingX)).toBeLessThan(0.2);
    expect(Math.abs(viewer.playerObject.skin.head.rotation.y - leavingY)).toBeLessThan(0.3);

    for (let i = 0; i < 90; i += 1) viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBeCloseTo(0.35, 3);
    expect(viewer.playerObject.skin.head.rotation.y).toBeCloseTo(-0.55, 3);

    // Losing window focus eases the head back to rest even before pointer leave fires.
    await act(async () => window.dispatchEvent(new Event("blur")));
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBeLessThan(0.35);
    expect(viewer.playerObject.skin.head.rotation.x).toBeGreaterThan(0.2);
    for (let i = 0; i < 120; i += 1) viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBe(0);
    expect(viewer.playerObject.skin.head.rotation.y).toBe(0);

    // Returning with a fresh pointer resumes smoothly from rest without snapping.
    await render({ skinUrl: "skin.png", animation: "idle", headPointer: { x: 1, y: 1 }, label: "Preview" });
    viewer.animation!.update(viewer.playerObject, 1 / 60);
    expect(viewer.playerObject.skin.head.rotation.x).toBeGreaterThan(0);
    expect(viewer.playerObject.skin.head.rotation.x).toBeLessThan(0.15);
    expect(viewer.playerObject.skin.head.rotation.y).toBeGreaterThan(0);
    expect(viewer.playerObject.skin.head.rotation.y).toBeLessThan(0.2);
  });

  it("samples a grounded neutral frame when the running mode is selected while paused", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", paused: true, label: "Preview" });
    await render({ skinUrl: "skin.png", animation: "run", paused: true, label: "Preview" });
    const viewer = viewers[0];
    expect(viewer.playerObject.position.length()).toBe(0);
    expect(viewer.playerObject.skin.leftLeg.rotation.x).toBeCloseTo(0);
    expect(viewer.playerObject.rotation.x).toBe(0);
    expect(viewer.playerObject.skin.head.rotation.x).toBe(0);
    expect(viewer.animation!.progress).toBe(0);
    expect(scheduledFrames.size).toBe(0);
  });

  it("cross-fades the captured pose into the new animation on a mode change", async () => {
    await render({ skinUrl: "skin.png", animation: "walk", headPointer: { x: 1, y: 1 }, label: "Preview" });
    const viewer = viewers[0];
    const player = viewer.playerObject;
    for (let frame = 0; frame < 30; frame += 1) viewer.animation!.update(player, 1 / 60);
    const captured = {
      leg: player.skin.leftLeg.rotation.x,
      headY: player.skin.head.rotation.y,
    };
    expect(Math.abs(captured.leg)).toBeGreaterThan(.05);
    expect(captured.headY).toBeGreaterThan(.4);

    await render({ skinUrl: "skin.png", animation: "run", headPointer: { x: 1, y: 1 }, label: "Preview" });
    // The switch frame keeps the live skeleton instead of resetting it.
    expect(player.skin.leftLeg.rotation.x).toBeCloseTo(captured.leg, 6);
    expect(player.skin.head.rotation.y).toBeCloseTo(captured.headY, 6);

    // The sprint picks the walk's stride up where it is: the legs keep moving
    // the way they were, never faster than the steady sprint moves them.
    let previous = captured.leg;
    let fastest = 0;
    const steps: number[] = [];
    for (let frame = 0; frame < 120; frame += 1) {
      viewer.animation!.update(player, 1 / 60);
      steps.push(Math.abs(player.skin.leftLeg.rotation.x - previous));
      previous = player.skin.leftLeg.rotation.x;
      if (frame >= 90) fastest = Math.max(fastest, steps.at(-1)!);
    }
    for (const step of steps) expect(step).toBeLessThanOrEqual(fastest * 1.02);
    expect(player.skin.rightLeg.rotation.x).toBeCloseTo(-player.skin.leftLeg.rotation.x, 6);
    expect(player.skin.head.rotation.x).toBeCloseTo(0, 6);
    expect(player.skin.head.rotation.y).toBeCloseTo(0, 6);
  });

  it("cross-fades idle into walk at launch start", async () => {
    await render({ skinUrl: "skin.png", animation: "idle", headPointer: { x: 1, y: -1 }, label: "Preview" });
    const viewer = viewers[0];
    const player = viewer.playerObject;
    for (let frame = 0; frame < 90; frame += 1) viewer.animation!.update(player, 1 / 60);
    const tracked = { x: player.skin.head.rotation.x, y: player.skin.head.rotation.y };
    expect(tracked.x).toBeCloseTo(-.35, 2);
    expect(tracked.y).toBeCloseTo(.55, 2);

    await render({ skinUrl: "skin.png", animation: "walk", headPointer: { x: 1, y: -1 }, label: "Preview" });
    expect(player.skin.head.rotation.x).toBeCloseTo(tracked.x, 6);
    expect(player.skin.head.rotation.y).toBeCloseTo(tracked.y, 6);
    for (let frame = 0; frame < 15; frame += 1) viewer.animation!.update(player, 1 / 60);
    // The walk keeps tracking the same pointer through the blend.
    expect(player.skin.head.rotation.y).toBeGreaterThan(.4);
  });

  it("winds a walk down to idle before pausing at rest", async () => {
    await render({ skinUrl: "skin.png", animation: "walk", label: "Preview" });
    const viewer = viewers[0];
    const player = viewer.playerObject;
    let walkingStep = 0;
    for (let frame = 0; frame < 90; frame += 1) {
      const before = player.skin.leftLeg.rotation.x;
      viewer.animation!.update(player, 1 / 60);
      if (frame >= 60) walkingStep = Math.max(walkingStep, Math.abs(player.skin.leftLeg.rotation.x - before));
    }
    const walkingPose = player.skin.leftLeg.rotation.x;
    expect(Math.abs(walkingPose)).toBeGreaterThan(.05);

    await render({ skinUrl: "skin.png", animation: "idle", paused: true, label: "Preview" });
    // The app requested pause, but the wind-down is still on screen.
    expect(viewer.renderPaused).toBe(false);
    expect(player.skin.leftLeg.rotation.x).toBeCloseTo(walkingPose, 6);
    const frames = Math.ceil(GAIT_STOP_MS / (1000 / 60));
    let previous = walkingPose;
    for (let frame = 0; frame < frames - 1; frame += 1) {
      viewer.animation!.update(player, 1 / 60);
      // The legs ease to a stop: no frame moves them more than the walk itself does.
      expect(Math.abs(player.skin.leftLeg.rotation.x - previous)).toBeLessThanOrEqual(walkingStep * 1.02);
      previous = player.skin.leftLeg.rotation.x;
    }
    expect(viewer.renderPaused).toBe(false);
    await act(async () => {
      viewer.animation!.update(player, 1 / 60);
      await Promise.resolve();
    });
    expect(viewer.renderPaused).toBe(true);
    expect(player.skin.leftLeg.rotation.x).toBeCloseTo(0, 6);
    expect(scheduledFrames.size).toBe(0);
  });

  it("eases into rest without a snap across a stalled frame and pauses only once settled", async () => {
    await render({ skinUrl: "skin.png", animation: "walk", label: "Preview" });
    const viewer = viewers[0];
    const player = viewer.playerObject;
    let walkingStep = 0;
    for (let frame = 0; frame < 90; frame += 1) {
      const before = player.skin.leftLeg.rotation.x;
      viewer.animation!.update(player, 1 / 60);
      if (frame >= 60) walkingStep = Math.max(walkingStep, Math.abs(player.skin.leftLeg.rotation.x - before));
    }
    const walkingPose = player.skin.leftLeg.rotation.x;
    expect(Math.abs(walkingPose)).toBeGreaterThan(.05);

    await render({ skinUrl: "skin.png", animation: "idle", paused: true, label: "Preview" });
    expect(viewer.renderPaused).toBe(false);
    let previous = player.skin.leftLeg.rotation.x;
    expect(previous).toBeCloseTo(walkingPose, 6);
    // A frame stall right as rest begins must not skip the checkpoints of the
    // wind-down and land on the neutral idle pose in one frame.
    await act(async () => {
      viewer.animation!.update(player, 1);
    });
    expect(Math.abs(player.skin.leftLeg.rotation.x - previous)).toBeLessThanOrEqual(walkingStep * 1.02);
    expect(viewer.renderPaused).toBe(false);
    previous = player.skin.leftLeg.rotation.x;
    for (let frame = 0; frame < 180 && !viewer.renderPaused; frame += 1) {
      await act(async () => {
        viewer.animation!.update(player, 1 / 60);
      });
      expect(Math.abs(player.skin.leftLeg.rotation.x - previous)).toBeLessThanOrEqual(walkingStep * 1.02);
      previous = player.skin.leftLeg.rotation.x;
    }
    expect(viewer.renderPaused).toBe(true);
    expect(player.skin.leftLeg.rotation.x).toBeCloseTo(0, 6);
    expect(player.skin.rightLeg.rotation.x).toBeCloseTo(0, 6);
    expect(scheduledFrames.size).toBe(0);
  });

  it("keeps the same grounded pose across different frame partitions at equal elapsed time", async () => {
    const samples: { progress: number; leftLeg: number; rightLeg: number; leftArm: number; rightArm: number }[] = [];
    for (const intervals of [[150], [25, 25, 50, 50]]) {
      act(() => root.unmount());
      container.remove();
      container = document.createElement("div");
      document.body.append(container);
      root = createRoot(container);
      await render({ skinUrl: "skin.png", animation: "run", label: "Preview" });
      const viewer = viewers.at(-1)!;
      advanceFrame(0);
      for (const interval of intervals) advanceFrame(interval);
      // Upstream evaluates the pose before adding delta; sample the resulting progress.
      advanceFrame(0);
      samples.push({
        progress: viewer.animation!.progress,
        leftLeg: viewer.playerObject.skin.leftLeg.rotation.x,
        rightLeg: viewer.playerObject.skin.rightLeg.rotation.x,
        leftArm: viewer.playerObject.skin.leftArm.rotation.x,
        rightArm: viewer.playerObject.skin.rightArm.rotation.x,
      });
    }
    // Equal elapsed time lands on the same progress and the same pose,
    // whatever the frame partition: the gait runs on game ticks, not frames.
    for (const sample of samples) {
      expect(sample.progress).toBeCloseTo(.15, 6);
      expect(Math.abs(sample.leftLeg)).toBeGreaterThan(.01);
      expect(sample.rightLeg).toBeCloseTo(-sample.leftLeg, 6);
    }
    expect(samples[1].leftLeg).toBeCloseTo(samples[0].leftLeg, 9);
    expect(samples[1].leftArm).toBeCloseTo(samples[0].leftArm, 9);
    expect(samples[1].rightArm).toBeCloseTo(samples[0].rightArm, 9);
  });

  it.each(["pause", "reduced motion"])("keeps the head still when pointer events arrive during %s", async (reason) => {
    reducedMotion = reason === "reduced motion";
    const props = { skinUrl: "skin.png", animation: "idle" as const, paused: reason === "pause", label: "Preview" };
    await render({ ...props, headPointer: null });
    const head = viewers[0].playerObject.skin.head;
    const pitch = head.rotation.x;
    const yaw = head.rotation.y;
    await render({ ...props, headPointer: { x: 1, y: -1 } });
    expect(head.rotation.x).toBe(pitch);
    expect(head.rotation.y).toBe(yaw);
    expect(scheduledFrames.size).toBe(0);
  });

  it("uses elapsed seconds and discards paused wall time without restarting the running stride", async () => {
    await render({ skinUrl: "skin.png", animation: "run", label: "Preview" });
    const viewer = viewers[0];
    const stride = viewer.animation!;
    advanceFrame(0);
    advanceFrame(100);
    advanceFrame(50);
    const played = stride.progress;
    expect(played).toBeCloseTo(.15);

    await render({ skinUrl: "skin.png", animation: "run", paused: true, label: "Preview" });
    expect(scheduledFrames.size).toBe(0);
    frameTime += 10_000;
    await render({ skinUrl: "skin.png", animation: "run", paused: false, label: "Preview" });
    advanceFrame(0);
    expect(viewer.animation).toBe(stride);
    expect(stride.progress).toBeCloseTo(played, 6);
    advanceFrame(100);
    expect(stride.progress).toBeCloseTo(.25);
  });

  it("clears running joint offsets when repeatedly switching to walking and idle", async () => {
    for (let repeat = 0; repeat < 3; repeat += 1) {
      await render({ skinUrl: "skin.png", animation: "run", label: "Preview" });
      const viewer = viewers[0];
      // From the second repeat on, the previous mode is idle. Let the 220 ms
      // idle -> run pose blend land before sampling: sampling mid-blend would
      // carry a residual idle head pitch into the run pose, and the next mode
      // switch would legitimately hold that captured pose instead of neutral.
      viewer.animation!.update(viewer.playerObject, .24);
      viewer.animation!.update(viewer.playerObject, 0.1);
      viewer.animation!.update(viewer.playerObject, 0);
      const runPose = viewer.playerObject.skin.leftLeg.rotation.x;
      expect(Math.abs(runPose)).toBeGreaterThan(.1);
      await render({ skinUrl: "skin.png", animation: "walk", label: "Preview" });
      expect(viewer.animation).toBeInstanceOf(GaitAnimation);
      expect(viewer.animation!.progress).toBe(0);
      // A mode switch starts from the pose on screen instead of snapping the
      // skeleton to neutral.
      expect(viewer.playerObject.skin.leftLeg.rotation.x).toBeCloseTo(runPose, 6);
      expect(viewer.playerObject.position.length()).toBe(0);
      expect(viewer.playerObject.rotation.x).toBe(0);
      expect(viewer.playerObject.rotation.z).toBe(0);
      expect(viewer.playerObject.skin.head.rotation.x).toBe(0);
      // Let the walk blend land, then the wind-down returns to neutral.
      for (let frame = 0; frame < 20; frame += 1) viewer.animation!.update(viewer.playerObject, 1 / 60);
      await render({ skinUrl: "skin.png", animation: "idle", label: "Preview" });
      for (let frame = 0; frame * (1000 / 60) <= GAIT_STOP_MS; frame += 1) viewer.animation!.update(viewer.playerObject, 1 / 60);
      expect(viewer.playerObject.skin.leftLeg.rotation.x).toBeCloseTo(0, 6);
      expect(viewer.playerObject.skin.rightLeg.rotation.x).toBeCloseTo(0, 6);
      expect(viewer.playerObject.position.length()).toBe(0);
    }
  });

  it.each(["walk", "run"] as const)("resumes %s from its current stride after an overture pause", async (animation) => {
    await render({ skinUrl: "skin.png", animation, label: "Preview" });
    const viewer = viewers[0];
    const stride = viewer.animation!;
    const player = new PlayerObject();
    expect(stride).toBeInstanceOf(GaitAnimation);
    expect(viewer.renderPaused).toBe(false);
    stride.update(player, 0.125);
    const legRotation = player.skin.leftLeg.rotation.x;

    await render({ skinUrl: "skin.png", animation, paused: true, label: "Preview" });
    expect(viewer.renderPaused).toBe(true);
    expect(viewer.animation).toBe(stride);
    expect(viewer.animation?.progress).toBeCloseTo(0.125);

    await render({ skinUrl: "skin.png", animation, paused: false, label: "Preview" });
    expect(viewer.renderPaused).toBe(false);
    expect(viewer.animation).toBe(stride);
    viewer.animation!.update(player, 0.125);
    expect(viewer.animation?.progress).toBeCloseTo(0.25);
    expect(player.skin.leftLeg.rotation.x).not.toBe(legRotation);
  });

  it("preserves a walking stride across document and viewport visibility changes", async () => {
    await render({ skinUrl: "skin.png", animation: "walk", label: "Preview" });
    const viewer = viewers[0];
    const stride = viewer.animation!;
    stride.update(new PlayerObject(), 0.125);

    pageHidden = true;
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    expect(viewer.renderPaused).toBe(true);
    expect(viewer.animation).toBe(stride);
    expect(viewer.animation?.progress).toBe(0.125);

    pageHidden = false;
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    expect(viewer.renderPaused).toBe(false);
    await act(async () => intersectionCallback?.([{ isIntersecting: false } as IntersectionObserverEntry], {} as IntersectionObserver));
    expect(viewer.renderPaused).toBe(true);
    expect(viewer.animation).toBe(stride);
    await act(async () => intersectionCallback?.([{ isIntersecting: true } as IntersectionObserverEntry], {} as IntersectionObserver));
    expect(viewer.renderPaused).toBe(false);
    expect(viewer.animation).toBe(stride);
    expect(viewer.animation?.progress).toBe(0.125);
  });

  it.each(["walk", "run"] as const)("keeps requested %s static with reduced motion", async (animation) => {
    reducedMotion = true;
    await render({ skinUrl: "skin.png", animation, interactive: true, autoRotate: true, label: "Preview" });
    expect(viewers[0].animation).toBeNull();
    expect(viewers[0].autoRotate).toBe(false);
    expect(viewers[0].renderPaused).toBe(true);
  });

  it("loads the selected skin and cape with accessible manual controls", async () => {
    await render({ skinUrl: "skin.png", capeUrl: "cape.png", model: "slim", interactive: true, label: "Account skin" });
    expect(loadSkin).toHaveBeenCalledWith("skin.png", "slim");
    expect(loadCape).toHaveBeenCalledWith("cape.png", "cape");
    const canvas = container.querySelector("canvas")!;
    expect(canvas.getAttribute("aria-label")).toBe("Account skin");
    expect(canvas.tabIndex).toBe(0);
    expect(viewers[0].autoRotate).toBe(true);
  });

  it("pauses rendering and reports damaged resources with a retry path", async () => {
    const onError = vi.fn();
    rejectNextSkin = true;
    await render({ skinUrl: "broken.png", paused: true, label: "Preview", onError });
    expect(onError).toHaveBeenCalledWith("damaged skin");
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    rejectNextSkin = false;
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-character-retry]')!.click();
    });
    expect(loadSkin).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(viewers.at(-1)?.renderPaused).toBe(true);
  });

  it("pauses offscreen rendering and resumes without changing preferences", async () => {
    await render({ skinUrl: "skin.png", interactive: true, autoRotate: true, animation: "walk", label: "Preview" });
    const viewer = viewers[0];
    expect(viewer.renderPaused).toBe(false);
    await act(async () => intersectionCallback?.([{ isIntersecting: false } as IntersectionObserverEntry], {} as IntersectionObserver));
    expect(viewer.renderPaused).toBe(true);
    expect(viewer.autoRotate).toBe(true);
    await act(async () => intersectionCallback?.([{ isIntersecting: true } as IntersectionObserverEntry], {} as IntersectionObserver));
    expect(viewer.renderPaused).toBe(false);
    expect(viewer.autoRotate).toBe(true);
  });

  it("clears a valid skin and cape when a later resource fails", async () => {
    await render({ skinUrl: "valid-skin.png", capeUrl: "valid-cape.png", label: "Preview" });
    const viewer = viewers[0];
    expect(viewer.playerWrapper.visible).toBe(true);

    rejectNextSkin = true;
    rejectNextCape = true;
    await render({ skinUrl: "broken-skin.png", capeUrl: "broken-cape.png", label: "Preview" });

    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(viewer.playerWrapper.visible).toBe(false);
    expect(loadCape).toHaveBeenCalledWith(null, "cape");
  });

  describe("freeze (Lite / reduced motion)", () => {
    // `drawImage` counts captured stills; the 32x32 blank check samples
    // through its own context so those counts stay one per capture.
    const drawImage = vi.fn();
    const sampleDraw = vi.fn();
    const painted = () => ({ data: new Uint8ClampedArray(32 * 32 * 4).fill(255) }) as ImageData;
    const blank = () => ({ data: new Uint8ClampedArray(32 * 32 * 4) }) as ImageData;
    const getImageData = vi.fn(painted);
    beforeEach(() => {
      drawImage.mockClear();
      sampleDraw.mockClear();
      getImageData.mockReset();
      getImageData.mockImplementation(painted);
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement, type: string) {
        if (type !== "2d") return null;
        if (this.width === 32 && this.height === 32) return { drawImage: sampleDraw, getImageData } as unknown as CanvasRenderingContext2D;
        return { drawImage } as unknown as CanvasRenderingContext2D;
      } as typeof HTMLCanvasElement.prototype.getContext);
    });
    const settle = async () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve(); });
    const host = () => container.querySelector<HTMLElement>(".vx-character-canvas")!;
    const mountCanvases = () => [...container.querySelectorAll<HTMLCanvasElement>(".vx-character-canvas__mount canvas")];
    const runFrames = async () => act(async () => {
      for (let i = 0; i < 10 && scheduledFrames.size; i++) advanceFrame(16);
      for (let i = 0; i < 6; i++) await Promise.resolve();
    });

    it("does not freeze when the skin load resolves without applying the skin", async () => {
      loadSkin.mockImplementation(async () => false);
      await render({ skinUrl: "skin.png", label: "Preview", freeze: true, paused: true });
      await settle();
      const viewer = viewers[0];
      expect(drawImage).not.toHaveBeenCalled();
      expect(host().dataset.characterFrozen).toBe("false");
      expect(viewer.disposed).toBe(false);
      expect(viewer.renderer.forceContextLoss).not.toHaveBeenCalled();
      expect(mountCanvases().some(canvas => canvas.dataset.characterStill)).toBe(false);
    });

    it("keeps the paused live viewer when every capture comes back blank", async () => {
      getImageData.mockImplementation(blank);
      await render({ skinUrl: "skin.png", label: "Preview", freeze: true, paused: true });
      await settle();
      await runFrames();
      const viewer = viewers[0];
      // The first capture and three retries on later frames, then it stops.
      expect(drawImage).toHaveBeenCalledTimes(4);
      expect(getImageData).toHaveBeenCalledTimes(4);
      expect(scheduledFrames.size).toBe(0);
      expect(host().dataset.characterFrozen).toBe("false");
      expect(viewer.disposed).toBe(false);
      expect(viewer.renderer.forceContextLoss).not.toHaveBeenCalled();
      expect(viewer.renderPaused).toBe(true);
      expect(mountCanvases()).toHaveLength(1);
      expect(mountCanvases()[0].dataset.characterStill).toBeUndefined();
    });

    it("freezes on a later frame once the capture shows the character", async () => {
      getImageData.mockImplementationOnce(blank);
      await render({ skinUrl: "skin.png", label: "Preview", freeze: true, paused: true });
      await settle();
      expect(host().dataset.characterFrozen).toBe("false");
      expect(viewers[0].disposed).toBe(false);
      await runFrames();
      expect(drawImage).toHaveBeenCalledTimes(2);
      expect(host().dataset.characterFrozen).toBe("true");
      expect(viewers[0].disposed).toBe(true);
      expect(mountCanvases()[0].dataset.characterStill).toBe("true");
    });

    it("still captures when a model change hides and re-applies the skin in one batch", async () => {
      // The Lite home case: the account model resolves (slim -> classic) right
      // as the first skin applies, and the second load finishes before React
      // renders again, so "not ready" and "ready" arrive together.
      let applyFirst: (applied: boolean) => void = () => {};
      loadSkin.mockImplementationOnce(() => new Promise<boolean>((resolve) => { applyFirst = resolve; }));
      await render({ skinUrl: "skin.png", model: "slim", label: "Preview", freeze: true, paused: true });
      await settle();
      expect(host().dataset.characterFrozen).toBe("false");
      // Outside act, React renders on its scheduler as in the app, so the
      // second load resolves before the render that follows the skin effect.
      const environment = globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean };
      environment.IS_REACT_ACT_ENVIRONMENT = false;
      try {
        applyFirst(true);
        root.render(createElement(CharacterCanvas, { skinUrl: "skin.png", model: "classic", label: "Preview", freeze: true, paused: true }));
        for (let i = 0; i < 10; i++) await new Promise((resolve) => setTimeout(resolve, 5));
      } finally {
        environment.IS_REACT_ACT_ENVIRONMENT = true;
      }
      expect(loadSkin).toHaveBeenLastCalledWith("skin.png", "classic");
      expect(drawImage).toHaveBeenCalledTimes(1);
      expect(host().dataset.characterFrozen).toBe("true");
      expect(mountCanvases()[0].dataset.stillKey).toContain("classic");
    });

    it("does not capture a rebuilt viewer before its new skin is applied", async () => {
      await render({ skinUrl: "first.png", label: "Preview", freeze: true, paused: true });
      await settle();
      expect(host().dataset.characterFrozen).toBe("true");
      let applySecond: (applied: boolean) => void = () => {};
      loadSkin.mockImplementation(() => new Promise<boolean>((resolve) => { applySecond = resolve; }));
      await render({ skinUrl: "second.png", label: "Preview", freeze: true, paused: true });
      await settle();
      expect(viewers).toHaveLength(2);
      expect(drawImage).toHaveBeenCalledTimes(1);
      expect(host().dataset.characterFrozen).toBe("false");
      expect(viewers[1].disposed).toBe(false);
      await act(async () => applySecond(true));
      await settle();
      expect(drawImage).toHaveBeenCalledTimes(2);
      expect(host().dataset.characterFrozen).toBe("true");
      expect(mountCanvases()[0].dataset.stillKey).toContain("second.png");
    });

    it("keeps one loaded frame as a 2D still and releases the WebGL viewer", async () => {
      await render({ skinUrl: "skin.png", capeUrl: "cape.png", label: "Preview", freeze: true, paused: true });
      await settle();
      const viewer = viewers[0];
      expect(drawImage).toHaveBeenCalledTimes(1);
      expect(viewer.renderer.forceContextLoss).toHaveBeenCalled();
      expect(viewer.disposed).toBe(true);
      expect(host().dataset.characterFrozen).toBe("true");
      expect(host().dataset.characterState).toBe("ready");
      const canvases = mountCanvases();
      expect(canvases).toHaveLength(1);
      expect(canvases[0].dataset.characterStill).toBe("true");
      expect(canvases[0].getAttribute("role")).toBe("img");
      expect(canvases[0].getAttribute("aria-label")).toBe("Preview");
      expect(viewers).toHaveLength(1);
    });

    it("rebuilds a live viewer when freezing no longer applies", async () => {
      await render({ skinUrl: "skin.png", label: "Preview", freeze: true, paused: true });
      await settle();
      expect(viewers[0].disposed).toBe(true);
      await render({ skinUrl: "skin.png", label: "Preview", freeze: false });
      await settle();
      expect(viewers).toHaveLength(2);
      expect(viewers[1].disposed).toBe(false);
      expect(host().dataset.characterFrozen).toBe("false");
      expect(mountCanvases().some(canvas => canvas.dataset.characterStill)).toBe(false);
    });

    it("recaptures when the shown skin changes while frozen", async () => {
      await render({ skinUrl: "first.png", label: "Preview", freeze: true, paused: true });
      await settle();
      await render({ skinUrl: "second.png", label: "Preview", freeze: true, paused: true });
      await settle();
      expect(viewers).toHaveLength(2);
      expect(viewers[1].disposed).toBe(true);
      expect(loadSkin).toHaveBeenLastCalledWith("second.png", expect.anything());
      expect(drawImage).toHaveBeenCalledTimes(2);
      const canvases = mountCanvases();
      expect(canvases).toHaveLength(1);
      expect(canvases[0].dataset.stillKey).toContain("second.png");
    });

    it("does not freeze a viewer that is not asked to", async () => {
      await render({ skinUrl: "skin.png", label: "Preview", paused: true });
      await settle();
      expect(drawImage).not.toHaveBeenCalled();
      expect(viewers[0].disposed).toBe(false);
      expect(host().dataset.characterFrozen).toBe("false");
    });
  });

  describe("keepWarm pool", () => {
    it("parks and reuses the warm WebGL viewer across unmount/remount without reloading unchanged skins", async () => {
      await render({ skinUrl: "warm.png", label: "Home Preview", keepWarm: true });
      expect(viewers).toHaveLength(1);
      expect(loadSkin).toHaveBeenCalledTimes(1);
      const firstViewer = viewers[0];
      const firstCanvas = container.querySelector("canvas")!;

      await act(async () => root.render(null));
      expect(firstViewer.disposed).toBe(false);
      expect(firstViewer.renderer.forceContextLoss).not.toHaveBeenCalled();

      await render({ skinUrl: "warm.png", label: "Home Preview", keepWarm: true });
      expect(viewers).toHaveLength(1);
      expect(loadSkin).toHaveBeenCalledTimes(1);
      expect(container.querySelector("canvas")).toBe(firstCanvas);
    });

    it("evicts and disposes the warm viewer when freeze becomes true", async () => {
      await render({ skinUrl: "warm.png", label: "Home Preview", keepWarm: true });
      const firstViewer = viewers[0];
      await act(async () => root.render(null));
      expect(firstViewer.disposed).toBe(false);

      await render({ skinUrl: "warm.png", label: "Home Preview", keepWarm: true, freeze: true });
      expect(firstViewer.disposed).toBe(true);
      expect(firstViewer.renderer.forceContextLoss).toHaveBeenCalled();
      expect(viewers).toHaveLength(2);
    });

    it("disposes a parked warm viewer on webglcontextlost and rebuilds cleanly on next mount", async () => {
      await render({ skinUrl: "warm.png", label: "Home Preview", keepWarm: true });
      const firstViewer = viewers[0];
      const firstCanvas = container.querySelector("canvas")!;

      await act(async () => root.render(null));
      expect(firstViewer.disposed).toBe(false);

      firstCanvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
      expect(firstViewer.disposed).toBe(true);
      expect(firstViewer.renderer.forceContextLoss).toHaveBeenCalled();

      await render({ skinUrl: "warm.png", label: "Home Preview", keepWarm: true });
      expect(viewers).toHaveLength(2);
      expect(viewers[1].disposed).toBe(false);
    });
  });
});
