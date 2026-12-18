// @vitest-environment jsdom
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GlassProvider, GlassSurface, prewarmGlassMap, useGlassTint } from "./GlassSystem";
import { glintTargetAngle } from "./jelly";
import {
  clearCurvatureMapCache,
  requestCurvatureMap,
} from "./refractionImage";
import {
  probeGlassCapability,
  resetGlassCapabilityCache,
  resolveGlassMode,
  subscribeGlassCapability,
} from "./capability";

describe("glass capability probing", () => {
  beforeEach(() => {
    resetGlassCapabilityCache();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    resetGlassCapabilityCache();
  });

  it("resolves static fallback, lite and full modes cleanly", () => {
    expect(resolveGlassMode({ webgl2: false, effects: "full" })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "full", reducedTransparency: true })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "full", highContrast: true })).toBe("fallback");
    expect(resolveGlassMode({ webgl2: true, effects: "lite" })).toBe("lite");
    expect(resolveGlassMode({ webgl2: true, effects: "full" })).toBe("full");
  });

  it("uses one-shot probeGlassCapability with loseContext and notifies onModeChange", async () => {
    const loseContext = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      getExtension: () => ({ loseContext }),
    } as never);
    const mode = await probeGlassCapability("full");
    expect(mode).toBe("full");
    expect(loseContext).toHaveBeenCalledTimes(1);

    const changes: string[] = [];
    const sub = subscribeGlassCapability({
      effects: "full",
      onModeChange: (next) => changes.push(next),
    });
    expect(changes).toEqual(["full"]);
    sub.update({ effects: "lite" });
    expect(changes).toEqual(["full", "lite"]);
    sub.dispose();
  });
});

describe("glass provider surfaces", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    resetGlassCapabilityCache();
    clearCurvatureMapCache();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((type: string) => {
      if (type === "webgl2") {
        return { getExtension: () => ({ loseContext: vi.fn() }) } as never;
      }
      return {
        createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
        putImageData() {},
      } as never;
    });
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    clearCurvatureMapCache();
    resetGlassCapabilityCache();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("renders zero .vx-glass-canvas elements in Full mode", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0, y: 0, top: 0, left: 0, right: 200, bottom: 48, width: 200, height: 48, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "lens", id: "lens-1" }, "Navigation"),
        ),
      );
      await Promise.resolve();
    });

    expect(container.querySelectorAll("canvas.vx-glass-canvas")).toHaveLength(0);
    expect(container.querySelectorAll("canvas")).toHaveLength(0);
    expect(container.querySelector(".vx-glass-provider")?.getAttribute("data-glass-mode")).toBe("full");
  });

  it("uses inset:0 for static surfaces and .vx-glass-surface__optic (w+6, h+6) for dynamic surfaces", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 120 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 44 });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0, y: 0, top: 0, left: 0, right: 120, bottom: 44, width: 120, height: 44, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "lens", id: "static-lens" }, "Folder"),
          createElement(
            "div",
            { className: "vx-jelly-control" },
            createElement(GlassSurface, { variant: "lens", id: "dynamic-lens" }, "Nav"),
          ),
        ),
      );
      await Promise.resolve();
    });

    const surfaces = Array.from(container.querySelectorAll<HTMLElement>(".vx-glass-surface"));
    expect(surfaces).toHaveLength(2);
    const [staticEl, dynamicEl] = surfaces;

    expect(staticEl.getAttribute("data-glass-dynamic")).toBe("false");
    expect(staticEl.querySelector(".vx-glass-surface__optic")).toBeNull();
    expect(staticEl.querySelector("filter")?.getAttribute("width")).toBe("120");
    expect(staticEl.querySelector("filter")?.getAttribute("height")).toBe("44");
    expect(staticEl.querySelector("svg.vx-lens-reflection")?.getAttribute("viewBox")).toBe("-1 -1 122 46");
    expect(staticEl.querySelector("svg.vx-lens-reflection")?.getAttribute("preserveAspectRatio")).toBe("none");

    expect(dynamicEl.getAttribute("data-glass-dynamic")).toBe("true");
    expect(dynamicEl.querySelector(".vx-glass-surface__optic")).not.toBeNull();
    expect(dynamicEl.querySelector("filter")?.getAttribute("width")).toBe("126");
    expect(dynamicEl.querySelector("filter")?.getAttribute("height")).toBe("50");
    expect(dynamicEl.querySelector("svg.vx-lens-reflection")?.getAttribute("viewBox")).toBe("-1 -1 128 52");
  });

  it("uses 3-channel RGB on small lenses and 2-primitive single-pass + static prism lines on E4 menus", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 316 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 268 });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0, y: 0, top: 0, left: 0, right: 316, bottom: 268, width: 316, height: 268, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    let pendingBlob!: (blob: Blob) => void;
    vi.stubGlobal("OffscreenCanvas", class {
      constructor(readonly width: number, readonly height: number) {}
      getContext() {
        return {
          createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
          putImageData() {},
        };
      }
      convertToBlob() {
        return new Promise<Blob>((resolve) => {
          pendingBlob = resolve;
        });
      }
    });
    vi.stubGlobal("URL", {
      createObjectURL: () => "blob:menu-map",
      revokeObjectURL: vi.fn(),
    });

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "menu", id: "menu-e4" }, "Menu"),
        ),
      );
      await Promise.resolve();
    });

    const menuEl = container.querySelector<HTMLElement>(".vx-glass-surface--menu")!;
    // Before Worker/OffscreenCanvas map finishes decoding, refraction is "none".
    expect(menuEl.getAttribute("data-glass-refraction")).toBe("none");

    await act(async () => {
      pendingBlob(new Blob(["png"]));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(menuEl.getAttribute("data-glass-refraction")).toBe("curvature");
    const filter = menuEl.querySelector("filter")!;
    expect(filter.children).toHaveLength(2);
    expect(filter.querySelectorAll("feImage")).toHaveLength(1);
    expect(filter.querySelectorAll("feDisplacementMap")).toHaveLength(1);
    expect(menuEl.querySelectorAll("[data-vx-prism]")).toHaveLength(2);
    expect(menuEl.querySelector("[data-vx-boundary]")).toBeNull();
  });

  it("keeps 3-channel RGB on small lenses (<= 40,000 px^2) and removes live optics in fallback", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 100 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 44 });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0, y: 0, top: 0, left: 0, right: 100, bottom: 44, width: 100, height: 44, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    const view = (reducedTransparency: boolean) =>
      createElement(
        GlassProvider,
        { reducedTransparency },
        createElement(
          "div",
          { className: "vx-jelly-control" },
          createElement(GlassSurface, { variant: "lens", id: "pref-switch" }, "Launch"),
        ),
      );

    await act(async () => {
      root.render(view(false));
      await Promise.resolve();
    });
    const surface = container.querySelector<HTMLElement>(".vx-glass-surface")!;
    const optic = surface.querySelector<HTMLElement>(".vx-glass-surface__optic")!;
    expect(optic.style.clipPath).not.toBe("");
    expect(surface.querySelectorAll("feDisplacementMap")).toHaveLength(3);

    await act(async () => {
      root.render(view(true));
      await Promise.resolve();
    });
    expect(surface.querySelector("feDisplacementMap")).toBeNull();

    await act(async () => {
      root.render(view(false));
      await Promise.resolve();
    });
    expect(surface.querySelectorAll("feDisplacementMap")).toHaveLength(3);
  });

  // A jelly control clips its reflection to the lens, so only the inner half
  // of a boundary drawn on the edge showed. A still control is not clipped:
  // the same line showed whole, twice as heavy, which made a small round
  // control (Home's folder button) a dark ring. A thinner line drawn inside
  // instead read lighter than the jelly's clipped one, below the 2.5:1 the
  // light selector's edge keeps. The boundary clips itself to the lens, so a
  // still control shows exactly what a jelly control does.
  it("clips a control's boundary to its lens, whether or not its optic is clipped", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 48 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 48 });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0, y: 0, top: 0, left: 0, right: 48, bottom: 48, width: 48, height: 48, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(createElement(GlassProvider, null, createElement(GlassSurface, { variant: "control", id: "folder" }, "Open")));
      await Promise.resolve();
    });
    const surface = container.querySelector<HTMLElement>(".vx-glass-surface")!;
    expect(surface.getAttribute("data-glass-refraction")).toBe("curvature");
    expect(surface.querySelector(".vx-glass-surface__optic")).toBeNull();
    const boundary = surface.querySelector<SVGPathElement>("[data-vx-boundary]")!;
    const edge = surface.querySelector<SVGPathElement>("[data-vx-glint='crisp']")!;
    expect(boundary.getAttribute("stroke-width")).toBe("2");
    expect(boundary.dataset.vxNormalOffset).toBeUndefined();
    expect(boundary.getAttribute("d")).toBe(edge.getAttribute("d"));
    const clip = boundary.getAttribute("clip-path")?.match(/^url\(#(.+)\)$/)?.[1];
    const lens = clip ? surface.querySelector<SVGClipPathElement>(`clipPath[id="${clip}"]`) : null;
    expect(lens, boundary.outerHTML).not.toBeNull();
    // The clip follows the live contour with the line it clips.
    const outline = lens!.querySelector<SVGPathElement>("path[data-vx-contour]")!;
    expect(outline.getAttribute("d")).toBe(edge.getAttribute("d"));
    expect(outline.dataset.vxNormalOffset).toBeUndefined();
  });

  // Clipping a jelly control's line a second time trims its edge pixels twice
  // over, and the light selector's edge fell below 2.5:1.
  it("leaves a jelly control's boundary to the clip of its optic", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 100 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 44 });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 0, y: 0, top: 0, left: 0, right: 100, bottom: 44, width: 100, height: 44, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(createElement(GlassProvider, null, createElement("div", { className: "vx-jelly-control" },
        createElement(GlassSurface, { variant: "control", id: "picker" }, "Pick"))));
      await Promise.resolve();
    });
    const surface = container.querySelector<HTMLElement>(".vx-glass-surface")!;
    const optic = surface.querySelector<HTMLElement>(".vx-glass-surface__optic")!;
    expect(optic.style.clipPath).not.toBe("");
    const boundary = optic.querySelector<SVGPathElement>("[data-vx-boundary]")!;
    const edge = optic.querySelector<SVGPathElement>("[data-vx-glint='crisp']")!;
    expect(boundary.getAttribute("stroke-width")).toBe("2");
    expect(boundary.getAttribute("d")).toBe(edge.getAttribute("d"));
    expect(boundary.getAttribute("clip-path")).toBeNull();
    expect(surface.querySelector("clipPath")).toBeNull();
  });

  it("does not allocate curvature maps when lite/fallback rendering is active", async () => {
    const encode = vi.spyOn(HTMLCanvasElement.prototype, "toDataURL");
    for (const preferences of [{ effects: "lite" as const }, { reducedTransparency: true }, { highContrast: true }]) {
      await act(async () => {
        root.render(
          createElement(
            GlassProvider,
            preferences,
            createElement(GlassSurface, { id: "accessible" }, "Launch"),
          ),
        );
      });
      expect(container.querySelector(".vx-glass-surface")?.getAttribute("data-glass-refraction")).toBe("none");
      expect(container.querySelector("feImage")).toBeNull();
    }
    expect(encode).not.toHaveBeenCalled();
  });

  it("does not call getComputedStyle or getBoundingClientRect on pointermove", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 200 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 48 });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      x: 100, y: 100, left: 100, top: 100, right: 300, bottom: 148, width: 200, height: 48, toJSON() {},
    });
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "lens", id: "hot-path" }, "Launch"),
        ),
      );
      await Promise.resolve();
    });

    // Let the measurements the first render schedules (frames and timers) run before the
    // spies start: under a loaded test run one of them could otherwise land inside the
    // pointer window and look like pointer-path work.
    await act(async () => {
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    const getComputedSpy = vi.spyOn(window, "getComputedStyle");
    const getRectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect");
    getComputedSpy.mockClear();
    getRectSpy.mockClear();

    const provider = container.querySelector<HTMLElement>(".vx-glass-provider")!;
    await act(async () => {
      provider.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 250, clientY: 120 }));
      provider.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 260, clientY: 125 }));
      provider.dispatchEvent(new MouseEvent("pointerleave"));
    });

    expect(getComputedSpy).not.toHaveBeenCalled();
    expect(getRectSpy).not.toHaveBeenCalled();
  });

  it("observes only registered surfaces and wrappers in poseObserver (no root subtree) and cleans up", async () => {
    const observed: Array<{ target: Node; options?: MutationObserverInit }> = [];
    const OriginalObserver = globalThis.MutationObserver;
    vi.stubGlobal(
      "MutationObserver",
      class extends OriginalObserver {
        override observe(target: Node, options?: MutationObserverInit) {
          observed.push({ target, options });
          super.observe(target, options);
        }
      },
    );

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(
            "div",
            { className: "vx-jelly-control" },
            createElement(GlassSurface, { variant: "lens", id: "pose-target" }, "Nav"),
          ),
        ),
      );
      await Promise.resolve();
    });

    const poseCalls = observed.filter((entry) => entry.options?.attributeFilter?.includes("style"));
    expect(poseCalls.length).toBeGreaterThan(0);
    for (const call of poseCalls) {
      expect(call.options?.subtree).toBeFalsy();
    }
  });

  it("supports useGlassTint('bar') without adding refraction SVG or incrementing surface count", async () => {
    function BarHost() {
      const ref = useRef<HTMLDivElement>(null);
      useGlassTint(ref, "bar");
      return createElement("div", { ref, className: "vx-bar-host" }, "Bar");
    }

    await act(async () => {
      root.render(createElement(GlassProvider, null, createElement(BarHost)));
      await Promise.resolve();
    });

    const provider = container.querySelector(".vx-glass-provider")!;
    const bar = container.querySelector<HTMLElement>(".vx-bar-host")!;
    expect(provider.getAttribute("data-glass-surface-count")).toBe("0");
    expect(Number(bar.style.getPropertyValue("--vx-glass-tint"))).toBeGreaterThanOrEqual(0.3);
    expect(bar.querySelector("svg")).toBeNull();
  });

  it("writes monotonic --vx-glass-tint across lens < bar < menu < sheet", async () => {
    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "lens", id: "t-lens" }, "Lens"),
          createElement(GlassSurface, { variant: "bar", id: "t-bar" }, "Bar"),
          createElement(GlassSurface, { variant: "menu", id: "t-menu" }, "Menu"),
          createElement(GlassSurface, { variant: "sheet", id: "t-sheet" }, "Sheet"),
        ),
      );
      await Promise.resolve();
    });

    const lensTint = Number(container.querySelector<HTMLElement>(".vx-glass-surface--lens")!.style.getPropertyValue("--vx-glass-tint"));
    const barTint = Number(container.querySelector<HTMLElement>(".vx-glass-surface--bar")!.style.getPropertyValue("--vx-glass-tint"));
    const menuTint = Number(container.querySelector<HTMLElement>(".vx-glass-surface--menu")!.style.getPropertyValue("--vx-glass-tint"));
    const sheetTint = Number(container.querySelector<HTMLElement>(".vx-glass-surface--sheet")!.style.getPropertyValue("--vx-glass-tint"));

    expect(lensTint).toBeGreaterThanOrEqual(0.18);
    expect(barTint).toBeGreaterThan(lensTint);
    expect(menuTint).toBeGreaterThan(barTint);
    expect(sheetTint).toBeGreaterThan(menuTint);
  });

  it("rotates specular glint with cached rects and prewarms maps cleanly", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 200 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 60 });
    const rect = { x: 100, y: 100, left: 100, top: 100, right: 300, bottom: 160, width: 200, height: 60, toJSON() {} };
    expect(glintTargetAngle(null, rect)).toBe(0);
    expect(glintTargetAngle({ x: 560, y: 130 }, rect)).toBe(0);
    const rightAngle = glintTargetAngle({ x: 310, y: 130 }, rect);
    // The bright end turns from the top left to face the pointer on the right.
    expect(rightAngle).toBeGreaterThan(100);
    expect(rightAngle).toBeLessThanOrEqual(180);

    const rafQueue = new Map<number, (time: number) => void>();
    let rafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: (time: number) => void) => {
      const id = ++rafId;
      rafQueue.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafQueue.delete(id);
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(rect);
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "lens", id: "glint-target" }, createElement("button", { type: "button" }, "Focus")),
        ),
      );
      await Promise.resolve();
    });

    const provider = container.querySelector<HTMLElement>(".vx-glass-provider")!;
    const surface = container.querySelector<HTMLElement>(".vx-glass-surface")!;
    const svg = surface.querySelector<SVGSVGElement>("svg.vx-lens-reflection")!;
    const gradient = svg.querySelector<SVGLinearGradientElement>("linearGradient[data-vx-reflection]")!;

    await act(async () => {
      provider.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 310, clientY: 130 }));
    });
    let now = 0;
    for (let step = 0; step < 8 && rafQueue.size > 0; step += 1) {
      const [id, cb] = [...rafQueue][0];
      rafQueue.delete(id);
      now += 16;
      await act(async () => cb(now));
    }
    expect(gradient.getAttribute("gradientTransform")).toMatch(/^rotate\(-?\d+\.\d{2} 0\.5 0\.5\)$/);
    expect(gradient.getAttribute("gradientTransform")).not.toBe("rotate(0.00 0.5 0.5)");

    const cancelPrewarm = prewarmGlassMap({ width: 316, height: 268 });
    expect(typeof cancelPrewarm).toBe("function");
    expect(typeof requestCurvatureMap).toBe("function");
    cancelPrewarm();
  });

  it("turns the glint the short way when the pointer crosses the corner opposite the rest light", async () => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 200 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 60 });
    const rect = { x: 100, y: 100, left: 100, top: 100, right: 300, bottom: 160, width: 200, height: 60, toJSON() {} };
    const rafQueue = new Map<number, (time: number) => void>();
    let rafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: (time: number) => void) => {
      const id = ++rafId;
      rafQueue.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafQueue.delete(id);
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(rect);
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,curvature");

    await act(async () => {
      root.render(
        createElement(
          GlassProvider,
          null,
          createElement(GlassSurface, { variant: "lens", id: "glint-wrap" }, createElement("button", { type: "button" }, "Focus")),
        ),
      );
      await Promise.resolve();
    });
    const provider = container.querySelector<HTMLElement>(".vx-glass-provider")!;
    const gradient = container.querySelector<SVGLinearGradientElement>("svg.vx-lens-reflection linearGradient[data-vx-reflection]")!;
    let now = 0;
    const turns: number[] = [];
    const runFrames = async (frames: number) => {
      for (let step = 0; step < frames && rafQueue.size > 0; step += 1) {
        const [id, cb] = [...rafQueue][0];
        rafQueue.delete(id);
        now += 16;
        await act(async () => cb(now));
        turns.push(Number(/rotate\((-?[\d.]+)/.exec(gradient.getAttribute("gradientTransform") ?? "")?.[1] ?? Number.NaN));
      }
    };
    const point = (x: number, y: number) => act(async () => {
      provider.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: x, clientY: y }));
    });

    // Just either side of the line from the centre through the corner opposite
    // the rest light: the light is turned almost half a circle both times.
    await point(247, 150);
    await runFrames(120);
    turns.length = 0;
    await point(244, 152);
    await runFrames(120);

    expect(turns.length).toBeGreaterThan(0);
    for (const turn of turns) {
      const facing = ((turn % 360) + 360) % 360;
      expect(Math.abs(facing - 180), String(turn)).toBeLessThan(15);
    }
  });
});
