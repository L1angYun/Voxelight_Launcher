// @vitest-environment jsdom
import { act, createElement, type MutableRefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { computeTrailDots, LensTrail } from "./LensTrail";

let container: HTMLDivElement;
let root: Root;

function buttonAt(left: number, top = 12, width = 80, height = 36): HTMLButtonElement {
  const button = document.createElement("button");
  Object.defineProperty(button, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      left,
      top,
      right: left + width,
      bottom: top + height,
      width,
      height,
      x: left,
      y: top,
      toJSON() {
        return this;
      },
    }),
  });
  return button;
}

describe("LensTrail", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("quantizes trail coordinates to 6px grid and caps count cleanly", () => {
    expect(computeTrailDots({ x: 10, y: 10 }, { x: 20, y: 10 })).toEqual([]);
    const dots = computeTrailDots({ x: 40, y: 30 }, { x: 480, y: 30 });
    expect(dots.length).toBeGreaterThanOrEqual(3);
    expect(dots.length).toBeLessThanOrEqual(12);
    for (const dot of dots) {
      expect(dot.x % 6).toBe(0);
      expect(dot.y % 6).toBe(0);
    }
  });

  it("fires only on jumps > 1 item, enforces cooldown, and cleans up", async () => {
    vi.useFakeTimers();
    const map = new Map<string, HTMLButtonElement>([
      ["home", buttonAt(40)],
      ["library", buttonAt(140)],
      ["discover", buttonAt(240)],
      ["downloads", buttonAt(420)],
    ]);
    const itemRefs = { current: map } as MutableRefObject<Map<string, HTMLButtonElement>>;
    const orderedIds = ["home", "library", "discover", "downloads"];

    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "home", orderedIds, itemRefs, enabled: true }));
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();

    // Adjacent 1-step navigation should not emit a trail.
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "library", orderedIds, itemRefs, enabled: true }));
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();

    // Multi-item jump emits trail dots.
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "downloads", orderedIds, itemRefs, enabled: true }));
    });
    const firstBurst = container.querySelectorAll(".vx-lens-trail__dot").length;
    expect(firstBurst).toBeGreaterThan(0);

    // Immediate jump back within cooldown does not replace/re-burst before expiry + cooldown.
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "home", orderedIds, itemRefs, enabled: true }));
    });
    expect(container.querySelectorAll(".vx-lens-trail__dot")).toHaveLength(firstBurst);

    await act(async () => {
      vi.advanceTimersByTime(420);
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();
  });

  it("renders nothing when disabled", async () => {
    const map = new Map<string, HTMLButtonElement>([
      ["home", buttonAt(40)],
      ["downloads", buttonAt(420)],
    ]);
    const itemRefs = { current: map } as MutableRefObject<Map<string, HTMLButtonElement>>;
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "home", orderedIds: ["home", "library", "downloads"], itemRefs, enabled: false }));
    });
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "downloads", orderedIds: ["home", "library", "downloads"], itemRefs, enabled: false }));
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();
  });
});
