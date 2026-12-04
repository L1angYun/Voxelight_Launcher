// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LatticeProgress } from "./LatticeProgress";

let root: Root;
let container: HTMLDivElement;
let frames: Map<number, FrameRequestCallback>;
let width: number;
let paint: ReturnType<typeof vi.fn>;
let frameId: number;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  frames = new Map();
  frameId = 0;
  width = 320;
  vi.stubGlobal("devicePixelRatio", 1.25);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.set(++frameId, callback); return frameId; });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  vi.stubGlobal("Path2D", class { rect() {} moveTo() {} arc() {} });
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, 0, width, 32));
  paint = vi.fn();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ fill: paint, clearRect() {} } as never);
  document.documentElement.dataset.effects = "full";
  container = document.createElement("div");
  container.className = "vx-app-body";
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  delete document.documentElement.dataset.effects;
  delete document.documentElement.dataset.reducedMotion;
  delete document.documentElement.dataset.highContrast;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const progress = (status: "active" | "paused" | "error" = "active", variant: "default" | "compact" = "default") =>
  createElement(LatticeProgress, { completed: 50, total: 100, label: "Download", status, variant });

describe("progress rendering policy", () => {
  it.each(["effects", "reducedMotion", "highContrast"] as const)("uses SVG without creating canvas when %s requests static motion", async (mode) => {
    document.documentElement.dataset[mode] = mode === "effects" ? "lite" : "true";
    await act(async () => root.render(progress()));
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("role")).toBe("progressbar");
    expect(svg.getAttribute("aria-valuenow")).toBe("50");
    expect(svg.querySelectorAll('rect[data-built="true"]')).toHaveLength(75);
    expect(svg.querySelectorAll('rect[data-built="false"]')).toHaveLength(75);
    expect(container.querySelector("canvas")).toBeNull();
    expect(frames.size).toBe(0);
  });

  it("renders compact progress as one whole-column row", async () => {
    await act(async () => root.render(progress("active", "compact")));
    expect(container.querySelectorAll('svg rect[data-built="true"]')).toHaveLength(25);
    expect(container.querySelectorAll('svg rect')).toHaveLength(50);
  });

  it("sizes from the host and batches active fields into a single frame", async () => {
    width = 320.3;
    await act(async () => root.render(createElement("div", null, ...Array.from({ length: 4 }, (_, key) =>
      createElement("div", { key }, progress())))));
    const canvases = container.querySelectorAll("canvas");
    expect(canvases).toHaveLength(4);
    expect(canvases[0].width).toBe(400);
    expect(canvases[0].style.width).toBe("320px");
    expect(frames.size).toBe(1);
    const [id, draw] = frames.entries().next().value!;
    frames.delete(id);
    draw(16);
    expect(paint).toHaveBeenCalled();
    expect(frames.size).toBe(1);
  });

  it.each(["paused", "error"] as const)("stops the shared frame when each field becomes %s", async status => {
    await act(async () => root.render(progress()));
    expect(frames.size).toBe(1);
    await act(async () => root.render(progress(status)));
    expect(frames.size).toBe(0);
  });

  it("pauses while hidden, blurred or in quiet mode and resumes afterwards", async () => {
    await act(async () => root.render(progress()));
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(frames.size).toBe(0);
    hidden.mockReturnValue(false);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(frames.size).toBe(1);
    window.dispatchEvent(new Event("blur"));
    expect(frames.size).toBe(0);
    window.dispatchEvent(new Event("focus"));
    expect(frames.size).toBe(1);
    await act(async () => { container.dataset.quietMode = "running"; });
    expect(frames.size).toBe(0);
    await act(async () => { delete container.dataset.quietMode; });
    expect(frames.size).toBe(1);
  });

  it("keeps offscreen progress accessible and defers its static geometry until entry", async () => {
    let enter!: IntersectionObserverCallback;
    vi.stubGlobal("IntersectionObserver", class {
      constructor(callback: IntersectionObserverCallback) { enter = callback; }
      observe() {}
      disconnect() {}
    });
    await act(async () => root.render(createElement(LatticeProgress, { completed: 50, total: 100, label: "Offscreen", animated: false })));
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("aria-label")).toBe("Offscreen");
    expect(svg.querySelector("rect")).toBeNull();
    await act(async () => enter([{ isIntersecting: true } as IntersectionObserverEntry], {} as IntersectionObserver));
    expect(svg.querySelector("rect")).not.toBeNull();
    expect(frames.size).toBe(0);
  });
});
