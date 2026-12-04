// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CardGlow } from "./CardGlow";

let container: HTMLDivElement;
let root: Root;

function dispatchPointer(
  target: EventTarget,
  type: "pointermove" | "pointerleave",
  init: { clientX?: number; clientY?: number; pointerType?: string } = {},
) {
  const PointerCtor = typeof PointerEvent !== "undefined" ? PointerEvent : MouseEvent;
  const event = new PointerCtor(type, {
    bubbles: true,
    clientX: init.clientX ?? 0,
    clientY: init.clientY ?? 0,
  });
  if (init.pointerType !== undefined) {
    Object.defineProperty(event, "pointerType", { value: init.pointerType });
  }
  target.dispatchEvent(event);
}

describe("CardGlow", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    container.getBoundingClientRect = () => ({
      left: 100,
      top: 50,
      right: 340,
      bottom: 210,
      width: 240,
      height: 160,
      x: 100,
      y: 50,
      toJSON: () => ({}),
    });
    document.body.append(container);
    root = createRoot(container);
    delete document.documentElement.dataset.effects;
    delete document.documentElement.dataset.motion;
    delete document.documentElement.dataset.reducedMotion;
    delete document.documentElement.dataset.highContrast;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      cb(0);
      return 1;
    });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    delete document.documentElement.dataset.effects;
    delete document.documentElement.dataset.motion;
    delete document.documentElement.dataset.reducedMotion;
    delete document.documentElement.dataset.highContrast;
    vi.unstubAllGlobals();
  });

  it("writes pointer coordinates strictly onto .vx-card-glow and clears on pointerleave", async () => {
    await act(async () => {
      root.render(createElement(CardGlow));
    });
    const glow = container.querySelector<HTMLElement>(".vx-card-glow")!;
    expect(glow).not.toBeNull();
    expect(glow.getAttribute("aria-hidden")).toBe("true");
    expect(glow.dataset.active).toBe("false");

    await act(async () => {
      dispatchPointer(container, "pointermove", { clientX: 164, clientY: 92, pointerType: "mouse" });
    });

    expect(glow.dataset.active).toBe("true");
    expect(glow.style.getPropertyValue("--vx-card-glow-x")).toBe("64px");
    expect(glow.style.getPropertyValue("--vx-card-glow-y")).toBe("42px");
    expect(container.style.getPropertyValue("--vx-card-glow-x")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--vx-card-glow-x")).toBe("");

    await act(async () => {
      dispatchPointer(container, "pointerleave");
    });
    expect(glow.dataset.active).toBe("false");
  });

  it("skips updates in lite, static, reduced-motion, high-contrast, and touch modes", async () => {
    await act(async () => {
      root.render(createElement(CardGlow));
    });
    const glow = container.querySelector<HTMLElement>(".vx-card-glow")!;

    for (const [key, value] of [
      ["effects", "lite"],
      ["motion", "static"],
      ["reducedMotion", "true"],
      ["highContrast", "true"],
    ] as const) {
      await act(async () => { document.documentElement.dataset[key] = value; });
      await act(async () => {
        dispatchPointer(container, "pointermove", { clientX: 140, clientY: 80, pointerType: "mouse" });
      });
      expect(glow.dataset.active).toBe("false");
      delete document.documentElement.dataset[key];
    }

    await act(async () => {
      dispatchPointer(container, "pointermove", { clientX: 140, clientY: 80, pointerType: "touch" });
    });
    expect(glow.dataset.active).toBe("false");
  });

  it("does no pointer work in Lite and resumes when Full returns", async () => {
    const rootDataset = document.documentElement.dataset;
    rootDataset.effects = "lite";
    await act(async () => root.render(createElement(CardGlow)));

    const glow = container.querySelector<HTMLElement>(".vx-card-glow")!;
    const geometry = vi.spyOn(container, "getBoundingClientRect");
    const observer = new MutationObserver(() => {});
    observer.observe(glow, { attributes: true });
    try {
      dispatchPointer(container, "pointermove", { clientX: 140, clientY: 80, pointerType: "mouse" });
      dispatchPointer(container, "pointerleave");
      expect(geometry).not.toHaveBeenCalled();
      expect(observer.takeRecords()).toEqual([]);

      await act(async () => { rootDataset.effects = "full"; });
      dispatchPointer(container, "pointermove", { clientX: 140, clientY: 80, pointerType: "mouse" });
      expect(glow.style.getPropertyValue("--vx-card-glow-x")).toBe("40px");

      await act(async () => { rootDataset.effects = "lite"; });
      expect(glow.dataset.active).toBe("false");
    } finally {
      observer.disconnect();
      geometry.mockRestore();
    }
  });
});
