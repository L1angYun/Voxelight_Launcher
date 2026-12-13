// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { buildAccentScale } from "../../design/accent";
import { getColourSnapshot, publishColourState, resetColourStoreForTests } from "../../design/colourStore";
import { LatticeProgress } from "./LatticeProgress";
import { LatticeProgressField } from "./progressField";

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
  it.each(["effects", "reducedMotion", "highContrast"] as const)("draws only the bar, without a canvas, when %s requests static motion", async (mode) => {
    document.documentElement.dataset[mode] = mode === "effects" ? "lite" : "true";
    await act(async () => root.render(progress()));
    const bar = container.querySelector<HTMLElement>('[role="progressbar"]')!;
    expect(bar.getAttribute("aria-valuenow")).toBe("50");
    expect(bar.style.getPropertyValue("--vx-progress")).toBe("0.5");
    expect(bar.querySelector(".vx-lattice-progress__fill")).not.toBeNull();
    expect(container.querySelector("canvas, svg")).toBeNull();
    expect(frames.size).toBe(0);
  });

  // Rows of small dots read as a dashed line, so the done share is always a solid bar.
  it.each(["full", "lite"])("draws compact progress as a solid bar, never a row of dots (%s)", async effects => {
    document.documentElement.dataset.effects = effects;
    await act(async () => root.render(progress("active", "compact")));
    expect(container.querySelector("svg, canvas, rect")).toBeNull();
    const bar = container.querySelector<HTMLElement>('.vx-lattice-progress-host[data-compact] > .vx-lattice-progress[role="progressbar"]')!;
    expect(bar.getAttribute("aria-valuenow")).toBe("50");
    expect(bar.getAttribute("aria-valuetext")).toBe("50%");
    expect(bar.dataset.percent).toBe("50");
    expect(bar.style.getPropertyValue("--vx-progress")).toBe("0.5");
    expect(bar.querySelectorAll(".vx-lattice-progress__fill")).toHaveLength(1);
    expect(frames.size).toBe(0);
  });

  it("marks a compact bar without a known total so it never shows a made-up share", async () => {
    await act(async () => root.render(createElement(LatticeProgress, { completed: 0, total: 0, status: "unknown", label: "Installing", variant: "compact" })));
    const bar = container.querySelector<HTMLElement>(".vx-lattice-progress")!;
    expect(bar.dataset.determinate).toBe("false");
    expect(bar.hasAttribute("aria-valuenow")).toBe(false);
    expect(bar.style.getPropertyValue("--vx-progress")).toBe("0");
  });

  it("never announces a share while the last step has no known end", async () => {
    await act(async () => root.render(createElement(LatticeProgress, { completed: 100, total: 100, status: "unknown", label: "Preparing the update" })));
    const bar = container.querySelector<HTMLElement>(".vx-lattice-progress")!;
    expect(bar.dataset.determinate).toBe("false");
    for (const name of ["aria-valuenow", "aria-valuemin", "aria-valuemax", "data-percent"]) expect(bar.hasAttribute(name), name).toBe(false);
    expect(bar.getAttribute("aria-valuetext")).toBe("Preparing the update");
  });

  it("stops drawing while its slot is collapsed and starts again when it opens", async () => {
    await act(async () => root.render(progress()));
    expect(frames.size).toBe(1);
    width = 0;
    await act(async () => window.dispatchEvent(new Event("resize")));
    expect(frames.size).toBe(0);
    await act(async () => { window.dispatchEvent(new Event("blur")); window.dispatchEvent(new Event("focus")); });
    expect(frames.size).toBe(0);
    width = 320;
    await act(async () => window.dispatchEvent(new Event("resize")));
    expect(frames.size).toBe(1);
  });

  it("repaints at the new resolution when only the display scale changes", async () => {
    let changed: (() => void) | undefined;
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: false,
      addEventListener: (_: string, listener: () => void) => { if (query.startsWith("(resolution")) changed = listener; },
      removeEventListener: () => {},
    }));
    await act(async () => root.render(progress()));
    expect(container.querySelector("canvas")!.width).toBe(400);
    vi.stubGlobal("devicePixelRatio", 1.5);
    await act(async () => changed?.());
    expect(container.querySelector("canvas")!.width).toBe(480);
  });

  it("follows an accent that changes while the dots fly", async () => {
    const draw = vi.spyOn(LatticeProgressField.prototype, "draw");
    await act(async () => root.render(progress()));
    const scale = buildAccentScale("#c42b1c", "dark");
    const { ambientPalette, theme } = getColourSnapshot();
    await act(async () => publishColourState({ scale, ambientPalette, theme, now: 0 }));
    const [id, next] = frames.entries().next().value!;
    frames.delete(id);
    next(16);
    expect(draw.mock.lastCall![1].lit).toBe(scale.indicator);
    resetColourStoreForTests();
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

  it.each(["paused", "error"] as const)("stops the shared frame when each field becomes %s, and fades the dots on the same bar", async status => {
    await act(async () => root.render(progress()));
    expect(frames.size).toBe(1);
    const bar = container.querySelector('[role="progressbar"]'), field = container.querySelector<HTMLElement>("canvas")!;
    expect(field.getAttribute("aria-hidden")).toBe("true");
    // The bar paints over the dots: what reaches it disappears into it.
    expect(field.nextElementSibling).toBe(bar);
    expect(field.dataset.visible).toBe("true");
    await act(async () => root.render(progress(status)));
    expect(frames.size).toBe(0);
    expect(container.querySelector('[role="progressbar"]')).toBe(bar);
    expect(container.querySelector("canvas")).toBe(field);
    expect(field.dataset.visible).toBe("false");
  });

  it("gives a row that never animates no canvas, and keeps one that did", async () => {
    const row = (animated: boolean) => createElement(LatticeProgress, { completed: 50, total: 100, label: "Row", animated });
    await act(async () => root.render(row(false)));
    expect(container.querySelector("canvas")).toBeNull();
    await act(async () => root.render(row(true)));
    expect(container.querySelector("canvas")).not.toBeNull();
    await act(async () => root.render(row(false)));
    expect(container.querySelector<HTMLElement>("canvas")!.dataset.visible).toBe("false");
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

});
