// @vitest-environment jsdom
import { StrictMode, act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AmbientPalette } from "../../design/ambientPresets";
import { deriveAmbientPalette } from "../../design/ambient";
import { buildAccentScale } from "../../design/accent";
import { relativeLuminance } from "../../design/color";
import { getColourSnapshot, publishColourState, resetColourStoreForTests } from "../../design/colourStore";
import {
  AMBIENT_SPRITE_SIZE,
  DRIFT_ORBIT_PERIODS_S,
  DRIFT_PERIODS_S,
  DRIFT_Y_RATE,
  PEAK_ALPHA,
  ambientPeakComposite,
  computeAmbientCanvasSize,
  computeFieldStates,
  createAmbientController,
  focusRingBackdrop,
  getAmbientBusyness,
  getAmbientDominantColor,
  getAmbientSpriteBuildCount,
  getBackdropLuminanceRange,
  registerCustomBackdropGrid,
  resetAmbientSpriteForTests,
  setActiveAmbientController,
  subscribeAmbientState,
} from "./ambientController";
import { AmbientLayer, AmbientOverlay } from "./AmbientLayer";

const PALETTE: AmbientPalette = ["#149ac2", "#6969be", "#90502b", "#8c5895"];
const LIGHT_PALETTE: AmbientPalette = ["#3585c9", "#027c91", "#7a5aa8", "#a0603a"];

function createMockCanvasContext() {
  const context = {
    globalCompositeOperation: "source-over",
    globalAlpha: 1,
    fillStyle: "",
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    translate: vi.fn(),
    rotate: vi.fn(),
    scale: vi.fn(),
    drawImage: vi.fn(),
    createRadialGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
    createLinearGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
  };
  return context;
}

/** Field draws are the ones that stretch the 128px scratch over a 2×2 unit box. */
function isFieldDraw(call: unknown[]) {
  return call.length === 5 && call[1] === -1 && call[2] === -1;
}

function fieldAlphas(context: ReturnType<typeof createMockCanvasContext>): number[] {
  const alphas: number[] = [];
  context.drawImage.mockImplementation((...args: unknown[]) => {
    if (isFieldDraw(args)) alphas.push(context.globalAlpha);
  });
  return alphas;
}

function fieldDrawCount(context: ReturnType<typeof createMockCanvasContext>): number {
  return context.drawImage.mock.calls.filter((call) => isFieldDraw(call as unknown[])).length;
}

function fieldTranslates(context: ReturnType<typeof createMockCanvasContext>) {
  return context.translate.mock.calls.map((call) => [...call]);
}

/** Field 0's alpha at `timeMs` for the given peaks (1440x900, intensity 0.6). */
function fieldZeroAlpha(timeMs: number, theme: "dark" | "light", peaks: readonly [number, number, number, number]) {
  return computeFieldStates(timeMs, 1440, 900, { enabled: true, theme, palette: PALETTE, intensity: 0.6 }, peaks)[0].alpha;
}

function withPeak0(peaks: readonly [number, number, number, number], value: number): readonly [number, number, number, number] {
  return [value, peaks[1], peaks[2], peaks[3]];
}

function driveToFrozenTier(ctrl: ReturnType<typeof createAmbientController>, clock: { now: number }) {
  for (let frame = 0; frame < 15; frame++) {
    clock.now += 100;
    ctrl.drawAt(clock.now);
  }
}

describe("ambientController", () => {
  beforeEach(() => {
    resetAmbientSpriteForTests();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    resetAmbientSpriteForTests();
  });

  it("computes clamped canvas dimensions at DPR=1", () => {
    expect(computeAmbientCanvasSize(1440, 900)).toEqual({ width: 240, height: 150 });
    expect(computeAmbientCanvasSize(800, 600)).toEqual({ width: 240, height: 180 });
    expect(computeAmbientCanvasSize(3840, 2160)).toEqual({ width: 480, height: 270 });
    expect(computeAmbientCanvasSize(1920, 400)).toEqual({ width: 320, height: 135 });
  });

  it("uses 3 fields below 1200px and 4 fields at >= 1200px", () => {
    const config = { enabled: true, theme: "dark" as const, palette: PALETTE, intensity: 0.6 };
    expect(computeFieldStates(1000, 1199, 800, config)).toHaveLength(3);
    expect(computeFieldStates(1000, 1200, 800, config)).toHaveLength(4);
  });

  it("retraces each field's whole drift path after its orbit period, not after one drift period", () => {
    for (const theme of ["dark", "light"] as const) {
      const config = { enabled: true, theme, palette: PALETTE, intensity: 0.6 };
      const at = (seconds: number) => computeFieldStates(seconds * 1000, 1440, 900, config);
      DRIFT_ORBIT_PERIODS_S.forEach((orbit, index) => {
        expect(DRIFT_Y_RATE).toBe(0.75);
        expect(orbit, `field ${index}`).toBe(4 * DRIFT_PERIODS_S[index]);
        for (const start of [0, 7.3, 61.9]) {
          const [from, to] = [at(start)[index], at(start + orbit)[index]];
          expect(to.x, `${theme} field ${index} x after ${orbit} s`).toBeCloseTo(from.x, 6);
          expect(to.y, `${theme} field ${index} y after ${orbit} s`).toBeCloseTo(from.y, 6);
        }
        for (let turns = 1; turns < orbit / DRIFT_PERIODS_S[index]; turns++) {
          const offsets = [0, 7.3, 61.9].map(start => Math.abs(at(start + turns * DRIFT_PERIODS_S[index])[index].y - at(start)[index].y));
          expect(Math.max(...offsets), `${theme} field ${index} after ${turns} drift periods`).toBeGreaterThan(1);
        }
      });
    }
  });

  it("continues field drift from the frozen frame across pause and resume, even after repeated pauses", () => {
    let now = 1000;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });

    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const canvas = document.createElement("canvas");

    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
    });
    ctrl.attachCanvas(canvas);
    ctrl.start();

    expect(callbacks.size).toBe(1);
    const [firstId, firstCb] = [...callbacks.entries()][0];
    callbacks.delete(firstId);
    now = 1050;
    firstCb(now);
    expect(fieldTranslates(mockCtx)).toHaveLength(4);

    // syncController calls setPaused(true) on every render; a repeated pause
    // must not move the freeze point.
    ctrl.setPaused(true);
    now = 2050;
    ctrl.setPaused(true);
    expect(callbacks.size).toBe(0);

    // An eight-second game pause. The first scheduled frame still reads the
    // frozen 1050 ms (a no-op), and the next one continues from 2050 ms rather
    // than relocating the fields at the wall clock.
    now = 9050;
    ctrl.setPaused(false);
    expect(callbacks.size).toBe(1);
    const [resumeId, resumeCb] = [...callbacks.entries()][0];
    callbacks.delete(resumeId);
    mockCtx.translate.mockClear();
    resumeCb(now);
    expect(fieldTranslates(mockCtx)).toHaveLength(0);

    now = 10050;
    const [nextId, nextCb] = [...callbacks.entries()][0];
    callbacks.delete(nextId);
    nextCb(now);
    const expected = computeFieldStates(2050, 1440, 900, {
      enabled: true, theme: "dark", palette: PALETTE, intensity: 0.6,
    }).map((field) => [field.x / 6, field.y / 6]);
    const drawn = fieldTranslates(mockCtx);
    expect(drawn).toHaveLength(expected.length);
    drawn.forEach(([x, y], index) => {
      expect(x).toBeCloseTo(expected[index][0], 6);
      expect(y).toBeCloseTo(expected[index][1], 6);
    });
    ctrl.dispose();
  });

  it("freezes the field clock across stop() and start() and resumes on the frozen time", () => {
    let now = 1000;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
    });
    ctrl.attachCanvas(document.createElement("canvas"));
    ctrl.start();
    const [firstId, firstCb] = [...callbacks.entries()][0];
    callbacks.delete(firstId);
    firstCb(now);

    now = 1050;
    const [preStopId, preStopCb] = [...callbacks.entries()][0];
    callbacks.delete(preStopId);
    preStopCb(now);
    ctrl.stop();
    expect(callbacks.size).toBe(0);
    now = 9050;
    ctrl.start();
    expect(callbacks.size).toBe(1);
    const [resumeId, resumeCb] = [...callbacks.entries()][0];
    callbacks.delete(resumeId);
    mockCtx.translate.mockClear();
    resumeCb(now);
    // resume happens at the frozen 1050 ms, so the first frame is a no-op.
    expect(fieldTranslates(mockCtx)).toHaveLength(0);

    now = 9100;
    const [nextId, nextCb] = [...callbacks.entries()][0];
    callbacks.delete(nextId);
    nextCb(now);
    const expected = computeFieldStates(1100, 1440, 900, {
      enabled: true, theme: "dark", palette: PALETTE, intensity: 0.6,
    }).map((field) => [field.x / 6, field.y / 6]);
    const drawn = fieldTranslates(mockCtx);
    expect(drawn).toHaveLength(expected.length);
    drawn.forEach(([x, y], index) => {
      expect(x).toBeCloseTo(expected[index][0], 6);
      expect(y).toBeCloseTo(expected[index][1], 6);
    });
    ctrl.dispose();
  });

  it("keeps the reading veil on the frozen clock after a long pause", () => {
    let now = 1000;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
      reading: false,
    });
    ctrl.attachCanvas(document.createElement("canvas"));
    ctrl.start();
    const [firstId, firstCb] = [...callbacks.entries()][0];
    callbacks.delete(firstId);
    firstCb(now);
    ctrl.updateConfig({ reading: true });
    expect(ctrl.getReadingLevel()).toBe(0);

    ctrl.setPaused(true);
    now = 9000;
    ctrl.setPaused(false);
    const [resumeId, resumeCb] = [...callbacks.entries()][0];
    callbacks.delete(resumeId);
    resumeCb(now);
    expect(ctrl.getReadingLevel()).toBe(0);

    now = 9050;
    const [nextId, nextCb] = [...callbacks.entries()][0];
    callbacks.delete(nextId);
    nextCb(now);
    // 50 ms after the frozen frame, not 8 s after it.
    expect(ctrl.getReadingLevel()).toBeCloseTo(50 / 450, 3);
    ctrl.dispose();
  });

  it("samples busyness on the frozen clock when no frame has landed yet", () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const rect = { left: 260, top: 200, width: 140, height: 100 };
    const reference = createAmbientController({
      enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900,
    });
    reference.drawAt(4000);
    const expected = reference.getBusyness(rect);
    const expectedLuminances = reference.sampleBackdropLuminances(rect);
    reference.dispose();

    const ctrl = createAmbientController({
      enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900,
    });
    now = 4000;
    ctrl.setPaused(true);
    now = 9000;
    ctrl.setPaused(false);
    ctrl.start();
    // The fallback field state is 4000 ms, the frozen time, not 9000 ms.
    expect(ctrl.getBusyness(rect)).toBeCloseTo(expected, 6);
    const luminances = ctrl.sampleBackdropLuminances(rect);
    expect(luminances).toHaveLength(expectedLuminances.length);
    luminances.forEach((value, index) => expect(value).toBeCloseTo(expectedLuminances[index], 9));
    ctrl.dispose();
  });

  it("samples the dominant colour on the frozen clock when no frame has landed yet", () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const rect = { left: 260, top: 200, width: 140, height: 100 };
    const reference = createAmbientController({
      enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900,
    });
    reference.drawAt(4000);
    const expected = reference.sampleDominantColor(rect);
    reference.dispose();

    const ctrl = createAmbientController({
      enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900,
    });
    now = 4000;
    ctrl.setPaused(true);
    now = 9000;
    ctrl.setPaused(false);
    ctrl.start();
    expect(ctrl.sampleDominantColor(rect)).toBe(expected);
    ctrl.dispose();
  });

  it("keeps the glass backdrop sampler on the frozen field state across a pause", () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const rect = { left: 260, top: 200, width: 140, height: 100 };
    const ctrl = createAmbientController({
      enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900,
    });
    try {
      ctrl.drawAt(4000);
      setActiveAmbientController(ctrl);
      const before = getBackdropLuminanceRange(rect);
      now = 4000;
      ctrl.setPaused(true);
      now = 65_000;
      ctrl.setPaused(false);
      ctrl.start();
      // The glass solver reads the same field samples during the whole pause;
      // only the composited CSS opacity fades above it.
      expect(getBackdropLuminanceRange(rect)).toEqual(before);
    } finally {
      setActiveAmbientController(null);
      ctrl.dispose();
    }
  });

  it("downgrades FPS 30 -> 20 -> 12 -> 0 after 5 consecutive >2ms frames and skips within fps interval", () => {
    let perfNow = 0;
    let frameCost = 3;
    let inFrame = false;
    vi.spyOn(performance, "now").mockImplementation(() => {
      if (!inFrame) {
        inFrame = true;
        return perfNow;
      }
      inFrame = false;
      return perfNow + frameCost;
    });

    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
    });

    expect(ctrl.getFps()).toBe(30);
    expect(ctrl.drawAt(100)).toBe(true);
    expect(ctrl.drawAt(110)).toBe(false);

    for (let i = 1; i <= 4; i++) {
      perfNow = 100 + i * 40;
      expect(ctrl.drawAt(perfNow)).toBe(true);
    }
    expect(ctrl.getFps()).toBe(20);

    for (let i = 1; i <= 5; i++) {
      perfNow += 60;
      expect(ctrl.drawAt(perfNow)).toBe(true);
    }
    expect(ctrl.getFps()).toBe(12);

    for (let i = 1; i <= 5; i++) {
      perfNow += 90;
      expect(ctrl.drawAt(perfNow)).toBe(true);
    }
    expect(ctrl.getFps()).toBe(0);
    expect(ctrl.drawAt(perfNow + 200)).toBe(false);
    ctrl.dispose();
  });

  it("bakes one opaque canvas from a single colourless sprite and caches the per-field tint", () => {
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const canvas = document.createElement("canvas");
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
      ink: "#07080b",
      layerOpacity: 0.9,
    });
    try {
      ctrl.attachCanvas(canvas);
      ctrl.drawAt(0);
      expect(AMBIENT_SPRITE_SIZE).toBe(256);
      expect(getAmbientSpriteBuildCount()).toBe(1);
      // Ink fill first: opaque canvas (width × height at DPR 1).
      expect(mockCtx.fillRect.mock.calls.some(([x, y, w, h]) => x === 0 && y === 0 && w === 240 && h === 150)).toBe(true);
      expect(fieldTranslates(mockCtx)).toHaveLength(4);
      // first frame: four sprite→scratch draws and four distinct field scratches.
      expect(fieldDrawCount(mockCtx)).toBe(4);
      const firstFrameScratches = new Set(
        mockCtx.drawImage.mock.calls.filter((call) => isFieldDraw(call as unknown[])).map((call) => call[0]),
      );
      expect(firstFrameScratches.size).toBe(4);
      const spriteDraws = mockCtx.drawImage.mock.calls.filter((call) => call[1] === 0 && call[2] === 0).length;
      expect(spriteDraws).toBe(4);

      mockCtx.drawImage.mockClear();
      ctrl.drawAt(1000);
      // Same palette, same frame time base: each field reuses its own scratch
      // canvas, so no sprite→scratch draws happen and all 4 scratches stay distinct.
      expect(mockCtx.drawImage.mock.calls.filter((call) => call[1] === 0 && call[2] === 0)).toHaveLength(0);
      expect(fieldDrawCount(mockCtx)).toBe(4);
      const secondFrameScratches = new Set(
        mockCtx.drawImage.mock.calls.filter((call) => isFieldDraw(call as unknown[])).map((call) => call[0]),
      );
      expect(secondFrameScratches.size).toBe(4);
      expect(getAmbientSpriteBuildCount()).toBe(1);
    } finally {
      ctrl.dispose();
    }

    // A second controller reuses the session sprite: mount-time builds stay 1.
    const other = createAmbientController({ enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900 });
    other.attachCanvas(document.createElement("canvas"));
    other.drawAt(0);
    expect(getAmbientSpriteBuildCount()).toBe(1);
    other.dispose();
  });

  it("multiplies each field alpha by the layer opacity so the canvas itself can stay opaque", () => {
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const alphas = fieldAlphas(mockCtx);
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
      layerOpacity: 0.9,
    });
    try {
      ctrl.attachCanvas(document.createElement("canvas"));
      ctrl.drawAt(0);
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(0, "dark", PEAK_ALPHA.dark) * 0.9, 6);
    } finally {
      ctrl.dispose();
    }
  });

  it("uses the requested theme's peaks until <html> carries that theme, and its tokens after", () => {
    const root = document.documentElement;
    const mockCtx = createMockCanvasContext();
    const alphas = fieldAlphas(mockCtx);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    root.removeAttribute("data-theme");
    root.style.setProperty("--ambient-peak-0", String(PEAK_ALPHA.dark[0]));
    try {
      const ctrl = createAmbientController({
        enabled: true,
        theme: "light",
        palette: PALETTE,
        intensity: 0.6,
        viewportWidth: 1440,
        viewportHeight: 900,
      });
      ctrl.attachCanvas(document.createElement("canvas"));
      ctrl.drawAt(0);
      // Light theme bakes tokens.css's --ambient-opacity: 0.85 into field alphas (C11).
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(0, "light", PEAK_ALPHA.light) * 0.85, 6);

      root.dataset.theme = "light";
      root.style.setProperty("--ambient-peak-0", String(PEAK_ALPHA.light[0]));
      ctrl.updateConfig({ theme: "dark" });
      alphas.length = 0;
      ctrl.drawAt(1000);
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(1000, "dark", PEAK_ALPHA.dark) * 0.9, 6);

      root.dataset.theme = "dark";
      root.style.setProperty("--ambient-peak-0", "0.3");
      ctrl.updateConfig({});
      alphas.length = 0;
      ctrl.drawAt(2000);
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(2000, "dark", withPeak0(PEAK_ALPHA.dark, 0.3)) * 0.9, 6);
      ctrl.dispose();
    } finally {
      root.removeAttribute("data-theme");
      root.style.removeProperty("--ambient-peak-0");
    }
  });

  it("repaints a still frame after the adaptive tier stopped the loop, without restarting it", () => {
    const clock = { now: 0 };
    let inFrame = false;
    vi.spyOn(performance, "now").mockImplementation(() => {
      inFrame = !inFrame;
      return inFrame ? clock.now : clock.now + 5;
    });
    const scheduled = vi.fn(() => 1);
    vi.stubGlobal("requestAnimationFrame", scheduled);
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const mockCtx = createMockCanvasContext();
    const alphas = fieldAlphas(mockCtx);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const canvas = document.createElement("canvas");
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      intensity: 0.6,
      viewportWidth: 1440,
      viewportHeight: 900,
    });
    ctrl.attachCanvas(canvas);
    driveToFrozenTier(ctrl, clock);
    expect(ctrl.getFps()).toBe(0);
    const frozenAt = clock.now;

    mockCtx.drawImage.mockClear();
    ctrl.resize(1920, 1080);
    expect(canvas.width).toBe(320);
    expect(fieldDrawCount(mockCtx)).toBeGreaterThan(0);

    ctrl.resize(1440, 900);
    mockCtx.drawImage.mockClear();
    alphas.length = 0;
    ctrl.updateConfig({ theme: "light", palette: LIGHT_PALETTE });
    expect(fieldDrawCount(mockCtx)).toBeGreaterThan(0);
    // Light theme bakes --ambient-opacity: 0.85 into field alphas (C11).
    expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(frozenAt, "light", PEAK_ALPHA.light) * 0.85, 6);

    mockCtx.drawImage.mockClear();
    ctrl.attachCanvas(document.createElement("canvas"));
    expect(fieldDrawCount(mockCtx)).toBeGreaterThan(0);

    scheduled.mockClear();
    ctrl.setPaused(false);
    ctrl.start();
    expect(scheduled).not.toHaveBeenCalled();
    expect(ctrl.drawAt(clock.now + 500)).toBe(false);

    mockCtx.drawImage.mockClear();
    ctrl.updateConfig({ reducedMotion: true, intensity: 0.8 });
    ctrl.updateConfig({ reducedMotion: false, enabled: false });
    ctrl.updateConfig({ enabled: true, highContrast: true });
    expect(mockCtx.drawImage).not.toHaveBeenCalled();
    ctrl.dispose();
  });

  it("computes bounded spatial getBusyness with custom background boost and zero when disabled", () => {
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      intensity: 0.8,
      viewportWidth: 1440,
      viewportHeight: 900,
    });
    ctrl.drawAt(0);

    const nearAnchor = ctrl.getBusyness({ left: 260, top: 200, width: 140, height: 100 });
    const farCorner = ctrl.getBusyness({ left: 1300, top: 820, width: 80, height: 60 });
    expect(nearAnchor).toBeGreaterThan(0);
    expect(nearAnchor).toBeLessThanOrEqual(0.85);
    expect(farCorner).toBeLessThan(nearAnchor);

    ctrl.updateConfig({ customBackgroundActive: true });
    const boosted = ctrl.getBusyness({ left: 260, top: 200, width: 140, height: 100 });
    expect(boosted).toBeCloseTo(Math.min(1, nearAnchor + 0.2), 5);

    ctrl.updateConfig({ enabled: false, customBackgroundActive: false });
    expect(ctrl.getBusyness({ left: 260, top: 200, width: 140, height: 100 })).toBe(0);

    ctrl.updateConfig({ enabled: true, highContrast: true });
    expect(ctrl.getBusyness({ left: 260, top: 200, width: 140, height: 100 })).toBe(0);
    ctrl.dispose();
  });

  it("blends same-theme palette changes over the shared 450 ms OKLCH clock and snaps on a theme flip", () => {
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", () => ++nextRafId);
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const canvas = document.createElement("canvas");
    const startPalette: AmbientPalette = ["#000000", "#000000", "#000000", "#000000"];
    const endPalette: AmbientPalette = ["#f0f0f0", "#f0f0f0", "#f0f0f0", "#f0f0f0"];
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: startPalette,
      intensity: 0.6,
      viewportWidth: 1440,
      viewportHeight: 900,
    });
    try {
      ctrl.attachCanvas(canvas);
      ctrl.start();
      ctrl.drawAt(1000);
      ctrl.updateConfig({ palette: endPalette });
      ctrl.drawAt(1120);
      const early = ctrl.sampleDominantColor({ left: 260, top: 200, width: 140, height: 100 })!;
      expect(early).not.toBe("#000000");
      expect(early).not.toBe("#f0f0f0");

      ctrl.drawAt(1670);
      expect(ctrl.sampleDominantColor({ left: 260, top: 200, width: 140, height: 100 })).toBe("#f0f0f0");

      ctrl.updateConfig({ theme: "light", palette: startPalette });
      ctrl.drawAt(1700);
      expect(ctrl.sampleDominantColor({ left: 260, top: 200, width: 140, height: 100 })).toBe("#000000");
    } finally {
      ctrl.dispose();
    }
  });

  it("fades the reading veil in over the 450 ms mix and paints it into the canvas", () => {
    const stops: Array<[number, string]> = [];
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const mockCtx = createMockCanvasContext();
    mockCtx.createLinearGradient.mockImplementation(() => ({
      addColorStop: vi.fn((offset: number, color: string) => {
        stops.push([offset, color]);
      }),
    }));
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const ctrl = createAmbientController({
      enabled: true,
      theme: "dark",
      palette: PALETTE,
      viewportWidth: 1440,
      viewportHeight: 900,
      reading: false,
      veilColor: "rgb(0 0 0 / .82)",
      veilStart: 82,
    });
    try {
      ctrl.attachCanvas(document.createElement("canvas"));
      ctrl.start();
      ctrl.drawAt(1000);
      expect(mockCtx.createLinearGradient).not.toHaveBeenCalled();
      ctrl.updateConfig({ reading: true });
      ctrl.drawAt(1225);
      expect(ctrl.getReadingLevel()).toBeCloseTo(0.5, 2);
      expect(mockCtx.createLinearGradient).toHaveBeenCalled();
      expect(stops.slice(-2)).toEqual([
        [0, "rgba(7 8 11 / 0)"],
        [1, "rgba(7 8 11 / 0.41)"],
      ]);
      ctrl.drawAt(1500);
      expect(ctrl.getReadingLevel()).toBe(1);
      expect(stops.slice(-2)).toEqual([
        [0, "rgba(7 8 11 / 0)"],
        [1, "rgba(7 8 11 / 0.82)"],
      ]);
    } finally {
      ctrl.dispose();
    }
  });
});

describe("ambient backdrop helpers", () => {
  it("finds the brightest field composite and the halo-composited ring backdrop", () => {
    const dark = deriveAmbientPalette("#0078d4", "dark");
    const light = deriveAmbientPalette("#0078d4", "light");
    const darkPeak = ambientPeakComposite(dark, "dark", 1);
    const lightPeak = ambientPeakComposite(light, "light", 1);
    expect(darkPeak).toMatch(/^#[0-9a-f]{6}$/);
    expect(relativeLuminance(lightPeak)).toBeGreaterThan(relativeLuminance(darkPeak));
    const halo = focusRingBackdrop(darkPeak, "rgb(7 8 11 / .85)");
    expect(halo).toMatch(/^#[0-9a-f]{6}$/);
    expect(relativeLuminance(halo)).toBeLessThan(relativeLuminance(darkPeak));
  });

  it("reports a backdrop luminance range from the ambient field, the world bands and a custom grid", () => {
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const ctrl = createAmbientController({ enabled: true, theme: "dark", palette: PALETTE, viewportWidth: 1440, viewportHeight: 900 });
    try {
      setActiveAmbientController(ctrl);
      ctrl.drawAt(0);
      const range = getBackdropLuminanceRange({ left: 100, top: 100, width: 300, height: 200 });
      expect(range.min).toBeLessThanOrEqual(range.max);
      expect(range.max).toBeGreaterThan(0);
      registerCustomBackdropGrid(new Float32Array(32 * 18).fill(1));
      expect(getBackdropLuminanceRange({ left: 100, top: 100, width: 300, height: 200 }).max).toBe(1);
      // A menu can reach the window's last row and column, or past them.
      for (const [width, height] of [[window.innerWidth - 100, window.innerHeight - 100], [window.innerWidth, window.innerHeight]]) {
        const edge = getBackdropLuminanceRange({ left: 100, top: 100, width, height });
        expect(edge.max).toBe(1);
        expect(edge.min).toBeLessThanOrEqual(1);
      }
      registerCustomBackdropGrid(null);
    } finally {
      setActiveAmbientController(null);
      ctrl.dispose();
    }
  });
});

describe("AmbientLayer and AmbientOverlay", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(
      createMockCanvasContext() as unknown as CanvasRenderingContext2D,
    );
    resetColourStoreForTests();
    resetAmbientSpriteForTests();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    resetColourStoreForTests();
  });

  it("renders 1 canvas in Full mode, 0 canvases in Lite/reducedMotion, and null when disabled/highContrast", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeAmbientState(listener);

    act(() =>
      root.render(
        createElement(AmbientLayer, {
          enabled: true,
          theme: "dark",
          palette: PALETTE,
          effects: "full",
          reducedMotion: false,
          highContrast: false,
        }),
      ),
    );
    expect(container.querySelectorAll("canvas")).toHaveLength(1);
    expect(container.querySelector("[data-ambient-mode='canvas']")).not.toBeNull();
    expect(getAmbientBusyness({ left: 200, top: 200, width: 120, height: 80 })).toBeGreaterThan(0);
    expect(listener).toHaveBeenCalled();

    act(() =>
      root.render(
        createElement(AmbientLayer, {
          enabled: true,
          theme: "light",
          palette: PALETTE,
          effects: "lite",
          reducedMotion: false,
          highContrast: false,
        }),
      ),
    );
    expect(container.querySelectorAll("canvas")).toHaveLength(0);
    expect(container.querySelector("[data-ambient-mode='static']")).not.toBeNull();
    expect(container.querySelector(".vx-ambient__static")).not.toBeNull();

    act(() =>
      root.render(
        createElement(AmbientLayer, {
          enabled: true,
          theme: "dark",
          palette: PALETTE,
          effects: "full",
          reducedMotion: true,
          highContrast: false,
        }),
      ),
    );
    expect(container.querySelectorAll("canvas")).toHaveLength(0);
    expect(container.querySelector("[data-ambient-mode='static']")).not.toBeNull();

    act(() =>
      root.render(
        createElement(AmbientLayer, { enabled: false, theme: "dark", palette: PALETTE, effects: "full" }),
      ),
    );
    expect(container.innerHTML).toBe("");
    expect(getAmbientBusyness({ left: 200, top: 200, width: 120, height: 80 })).toBe(0);

    act(() =>
      root.render(
        createElement(AmbientLayer, {
          enabled: true,
          theme: "dark",
          palette: PALETTE,
          effects: "full",
          highContrast: true,
        }),
      ),
    );
    expect(container.innerHTML).toBe("");
    unsubscribe();
  });

  it("re-reads the peak tokens when <html> receives the theme after the layer mounted", async () => {
    const htmlRoot = document.documentElement;
    const callbacks: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      callbacks.push(callback);
      return callbacks.length;
    });
    const mockCtx = createMockCanvasContext();
    const alphas = fieldAlphas(mockCtx);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    vi.spyOn(window, "innerWidth", "get").mockReturnValue(1440);
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(900);
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    htmlRoot.removeAttribute("data-theme");
    htmlRoot.style.setProperty("--ambient-peak-0", String(PEAK_ALPHA.dark[0]));
    try {
      act(() => root.render(createElement(AmbientLayer, { enabled: true, theme: "light", palette: PALETTE, effects: "full" })));
      callbacks.shift()?.(now);
      // Light theme bakes tokens.css's --ambient-opacity: 0.85 into field alphas (C11).
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(0, "light", PEAK_ALPHA.light) * 0.85, 6);

      htmlRoot.style.setProperty("--ambient-peak-0", "0.3");
      await act(async () => {
        htmlRoot.dataset.theme = "light";
        await Promise.resolve();
      });
      alphas.length = 0;
      now = 1000;
      callbacks.shift()?.(now);
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(1000, "light", withPeak0(PEAK_ALPHA.light, 0.3)) * 0.85, 6);
    } finally {
      htmlRoot.removeAttribute("data-theme");
      htmlRoot.style.removeProperty("--ambient-peak-0");
    }
  });

  it("draws the store's field over a stale palette prop (one colour event)", () => {
    const callbacks: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      callbacks.push(cb);
      return callbacks.length;
    });
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    vi.spyOn(window, "innerWidth", "get").mockReturnValue(1440);
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(900);
    const red: AmbientPalette = ["#ff0000", "#ff0000", "#ff0000", "#ff0000"];
    act(() => {
      publishColourState({
        scale: buildAccentScale("#ff0000", "dark"),
        ambientPalette: red,
        theme: "dark",
        now: 0,
      });
      root.render(
        createElement(AmbientLayer, {
          enabled: true,
          theme: "dark",
          palette: PALETTE,
          effects: "full",
        }),
      );
    });
    act(() => callbacks.shift()?.(0));
    const dominant = getAmbientDominantColor({ left: 260, top: 200, width: 140, height: 100 })!;
    const redChannel = Number.parseInt(dominant.slice(1, 3), 16);
    const blueChannel = Number.parseInt(dominant.slice(5, 7), 16);
    expect(redChannel).toBeGreaterThan(blueChannel);
    expect(dominant).not.toBe("#149ac2");
  });

  it("publishes the measured ambient backdrop and clears it on unmount", () => {
    act(() =>
      root.render(
        createElement(AmbientLayer, { enabled: true, theme: "dark", palette: PALETTE, effects: "full" }),
      ),
    );
    expect(getColourSnapshot().ambientBackdrop).toMatch(/^#[0-9a-f]{6}$/);
    act(() => root.render(createElement("div")));
    expect(getColourSnapshot().ambientBackdrop).toBeNull();
  });

  it("renders AmbientOverlay only when visible and not highContrast", () => {
    act(() =>
      root.render(createElement(AmbientOverlay, { visible: true, theme: "dark", palette: PALETTE })),
    );
    const overlay = container.querySelector<HTMLElement>("[data-ambient-overlay]");
    expect(overlay).not.toBeNull();
    expect(overlay?.dataset.ambientTheme).toBe("dark");
    expect(overlay?.getAttribute("aria-hidden")).toBe("true");

    act(() =>
      root.render(createElement(AmbientOverlay, { visible: false, theme: "dark", palette: PALETTE })),
    );
    expect(container.innerHTML).toBe("");

    act(() =>
      root.render(createElement(AmbientOverlay, { visible: true, theme: "dark", palette: PALETTE, highContrast: true })),
    );
    expect(container.innerHTML).toBe("");
  });

  it("shifts field positions and alphas over 10s and reads --ambient-peak tokens", () => {
    const config = { enabled: true, theme: "light" as const, palette: PALETTE, intensity: 0.6 };
    const atStart = computeFieldStates(0, 1440, 900, config);
    const after10s = computeFieldStates(10_000, 1440, 900, config);
    const movedDistance = Math.hypot(after10s[0].x - atStart[0].x, after10s[0].y - atStart[0].y);
    expect(movedDistance).toBeGreaterThan(20);
    expect(after10s[0].alpha).not.toBeCloseTo(atStart[0].alpha, 3);

    const rootStyle = document.documentElement.style;
    rootStyle.setProperty("--ambient-peak-0", "0.52");
    document.documentElement.dataset.theme = "light";
    try {
      const mockCtx = createMockCanvasContext();
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
      const alphas = fieldAlphas(mockCtx);
      const canvas = document.createElement("canvas");
      const ctrl = createAmbientController({
        enabled: true,
        theme: "light",
        palette: PALETTE,
        intensity: 0.6,
        viewportWidth: 1440,
        viewportHeight: 900,
      });
      ctrl.attachCanvas(canvas);
      ctrl.drawAt(0);
      // Light theme bakes tokens.css's --ambient-opacity: 0.85 into field alphas (C11).
      expect(alphas[0]).toBeCloseTo(fieldZeroAlpha(0, "light", withPeak0(PEAK_ALPHA.light, 0.52)) * 0.85, 6);
      ctrl.dispose();
    } finally {
      rootStyle.removeProperty("--ambient-peak-0");
      document.documentElement.removeAttribute("data-theme");
    }
  });

  it("keeps an active attached controller after React StrictMode remount", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });

    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);

    act(() =>
      root.render(
        createElement(
          StrictMode,
          null,
          createElement(AmbientLayer, { enabled: true, theme: "light", palette: PALETTE, effects: "full" }),
        ),
      ),
    );

    expect(getAmbientBusyness({ left: 200, top: 200, width: 120, height: 80 })).toBeGreaterThan(0);
    expect(callbacks.size).toBe(1);
    const [rafId, rafCb] = [...callbacks.entries()][0];
    callbacks.delete(rafId);
    rafCb(performance.now());
    expect(fieldDrawCount(mockCtx)).toBeGreaterThan(0);
    expect(() => window.dispatchEvent(new Event("resize"))).not.toThrow();

    act(() => root.render(createElement(StrictMode, null)));
    expect(getAmbientBusyness({ left: 200, top: 200, width: 120, height: 80 })).toBe(0);
  });

  it("freezes on its last frame while a game runs and resumes afterwards", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const layer = (gameRunning: boolean) =>
      createElement(AmbientLayer, { enabled: true, theme: "dark", palette: PALETTE, effects: "full", gameRunning });

    act(() => root.render(layer(false)));
    expect(callbacks.size).toBe(1);
    const [firstId, firstFrame] = [...callbacks.entries()][0];
    callbacks.delete(firstId);
    firstFrame(performance.now());
    expect(fieldDrawCount(mockCtx)).toBeGreaterThan(0);
    expect(callbacks.size).toBe(1);

    const draws = fieldDrawCount(mockCtx);
    act(() => root.render(layer(true)));
    expect(callbacks.size).toBe(0);
    expect(fieldDrawCount(mockCtx)).toBe(draws);
    expect(container.querySelectorAll("canvas.vx-ambient-canvas")).toHaveLength(1);

    act(() => root.render(layer(false)));
    expect(callbacks.size).toBe(1);
  });

  it("resumes the ambient field from the frozen frame rather than the wall clock", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });
    vi.spyOn(window, "innerWidth", "get").mockReturnValue(1440);
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(900);
    let now = 5000;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const layer = (gameRunning: boolean) =>
      createElement(AmbientLayer, { enabled: true, theme: "dark", palette: PALETTE, effects: "full", gameRunning });
    const config = { enabled: true, theme: "dark" as const, palette: PALETTE, intensity: 0.6 };

    act(() => root.render(layer(false)));
    expect(callbacks.size).toBe(1);
    const [firstId, firstFrame] = [...callbacks.entries()][0];
    callbacks.delete(firstId);
    firstFrame(now);
    expect(fieldTranslates(mockCtx)).toHaveLength(4);

    act(() => root.render(layer(true)));
    expect(callbacks.size).toBe(0);
    now = 65_000;
    act(() => root.render(layer(false)));
    expect(callbacks.size).toBe(1);
    const [resumeId, resumeFrame] = [...callbacks.entries()][0];
    callbacks.delete(resumeId);
    mockCtx.translate.mockClear();
    resumeFrame(now);
    // The resume reads the frozen 5000 ms frame, so this frame is a no-op.
    expect(fieldTranslates(mockCtx)).toHaveLength(0);

    now = 65_050;
    const [nextId, nextFrame] = [...callbacks.entries()][0];
    callbacks.delete(nextId);
    nextFrame(now);
    const expected = computeFieldStates(5050, 1440, 900, config)
      .map((field) => [field.x / 6, field.y / 6]);
    const drawn = fieldTranslates(mockCtx);
    expect(drawn).toHaveLength(expected.length);
    drawn.forEach(([x, y], index) => {
      expect(x).toBeCloseTo(expected[index][0], 6);
      expect(y).toBeCloseTo(expected[index][1], 6);
    });
  });

  it("redraws its frozen frame at the new size, at the last drawn time, when the window resizes while a game runs", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextRafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++nextRafId;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });
    const mockCtx = createMockCanvasContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const viewport = { width: 1440, height: 900 };
    vi.spyOn(window, "innerWidth", "get").mockImplementation(() => viewport.width);
    vi.spyOn(window, "innerHeight", "get").mockImplementation(() => viewport.height);
    let now = 5000;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const layer = (gameRunning: boolean) =>
      createElement(AmbientLayer, { enabled: true, theme: "dark", palette: PALETTE, effects: "full", gameRunning });
    const config = { enabled: true, theme: "dark" as const, palette: PALETTE, intensity: 0.6 };
    const centres = (timeMs: number, backing: { width: number; height: number }) =>
      computeFieldStates(timeMs, viewport.width, viewport.height, config).map((field) => [
        field.x * (backing.width / viewport.width),
        field.y * (backing.height / viewport.height),
      ]);
    const drawnCentres = () => fieldTranslates(mockCtx);
    const expectFrame = (timeMs: number, backing: { width: number; height: number }) => {
      const expected = centres(timeMs, backing);
      const drawn = drawnCentres();
      expect(drawn).toHaveLength(expected.length);
      drawn.forEach(([x, y], index) => {
        expect(x).toBeCloseTo(expected[index][0], 6);
        expect(y).toBeCloseTo(expected[index][1], 6);
      });
    };
    const clearDraws = () => {
      mockCtx.translate.mockClear();
      mockCtx.drawImage.mockClear();
    };

    act(() => root.render(layer(false)));
    const canvas = container.querySelector<HTMLCanvasElement>("canvas.vx-ambient-canvas")!;
    const [firstId, firstFrame] = [...callbacks.entries()][0];
    callbacks.delete(firstId);
    clearDraws();
    firstFrame(now);
    expectFrame(5000, { width: 240, height: 150 });

    act(() => root.render(layer(true)));
    expect(callbacks.size).toBe(0);
    now = 65_000;

    clearDraws();
    viewport.width = 1400;
    viewport.height = 875;
    act(() => window.dispatchEvent(new Event("resize")));
    expect([canvas.width, canvas.height]).toEqual([240, 150]);
    expectFrame(5000, { width: 240, height: 150 });

    clearDraws();
    viewport.width = 1920;
    viewport.height = 1080;
    act(() => window.dispatchEvent(new Event("resize")));
    expect([canvas.width, canvas.height]).toEqual([320, 180]);
    expectFrame(5000, { width: 320, height: 180 });

    clearDraws();
    act(() => window.dispatchEvent(new Event("resize")));
    expect(fieldDrawCount(mockCtx)).toBe(0);
    expect(callbacks.size).toBe(0);

    act(() => root.render(layer(false)));
    expect(callbacks.size).toBe(1);
  });
});
