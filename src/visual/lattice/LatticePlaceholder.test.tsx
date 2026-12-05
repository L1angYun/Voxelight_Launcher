// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LatticePlaceholder } from "./LatticePlaceholder";

let container: HTMLDivElement;
let root: Root;

function renderPlaceholder(active: boolean, rows?: number, variant: "media" | "row" = "media") {
  act(() => {
    root.render(createElement(LatticePlaceholder, { active, rows, variant }));
  });
}

describe("LatticePlaceholder", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("suppresses flashes for brief loads shorter than 150 ms", () => {
    renderPlaceholder(true);
    expect(container.querySelector(".vx-lattice-placeholder")).toBeNull();

    act(() => vi.advanceTimersByTime(100));
    expect(container.querySelector(".vx-lattice-placeholder")).toBeNull();

    renderPlaceholder(false);
    act(() => vi.advanceTimersByTime(500));
    expect(container.querySelector(".vx-lattice-placeholder")).toBeNull();
  });

  it("renders clamped rows after 150 ms and holds for at least 300 ms before hiding", () => {
    renderPlaceholder(true, 12);
    act(() => vi.advanceTimersByTime(149));
    expect(container.querySelector(".vx-lattice-placeholder")).toBeNull();

    act(() => vi.advanceTimersByTime(1));
    const el = container.querySelector(".vx-lattice-placeholder")!;
    expect(el).not.toBeNull();
    expect(el.getAttribute("aria-hidden")).toBe("true");
    const items = [...el.querySelectorAll<HTMLElement>(".vx-lattice-placeholder__item")];
    expect(items).toHaveLength(8);
    expect(items.map(item => item.style.getPropertyValue("--i"))).toEqual(["0", "1", "2", "3", "4", "5", "6", "7"]);
    // Each media row carries 7 blocks, and every block carries the local 4 px dot field
    // and its sweep copy. The placeholder deliberately does not borrow a grammar pitch.
    expect(el.querySelectorAll(".vx-lattice-placeholder__block")).toHaveLength(56);
    expect(el.querySelectorAll(".vx-lattice-placeholder__dots")).toHaveLength(56);
    expect(el.querySelectorAll(".vx-lattice-placeholder__sweep")).toHaveLength(56);
    expect(el.querySelectorAll(".vx-dot-field")).toHaveLength(112);
    expect(el.querySelectorAll(".vx-dot-field[data-pitch]")).toHaveLength(0);

    // Finish loading 50 ms after becoming visible: must still stay for remaining 250 ms.
    act(() => vi.advanceTimersByTime(50));
    renderPlaceholder(false, 12);
    expect(container.querySelector(".vx-lattice-placeholder")).not.toBeNull();

    act(() => vi.advanceTimersByTime(249));
    expect(container.querySelector(".vx-lattice-placeholder")).not.toBeNull();

    act(() => vi.advanceTimersByTime(1));
    expect(container.querySelector(".vx-lattice-placeholder")).toBeNull();
  });

  it("builds a media row from an icon, a title, two description bars and three chips", () => {
    renderPlaceholder(true, 2);
    act(() => vi.advanceTimersByTime(150));

    const el = container.querySelector(".vx-lattice-placeholder")!;
    expect(el.getAttribute("data-variant")).toBe("media");
    const items = [...el.querySelectorAll<HTMLElement>(".vx-lattice-placeholder__item")];
    expect(items).toHaveLength(2);
    for (const item of items) {
      expect(item.querySelectorAll(".vx-lattice-placeholder__icon")).toHaveLength(1);
      expect(item.querySelectorAll(".vx-lattice-placeholder__title")).toHaveLength(1);
      expect(item.querySelectorAll(".vx-lattice-placeholder__line")).toHaveLength(2);
      expect(item.querySelectorAll(".vx-lattice-placeholder__chip")).toHaveLength(3);
      expect(item.querySelectorAll(".vx-lattice-placeholder__block")).toHaveLength(7);
    }
  });

  it("builds a row variant from a title and two text bars without an icon or chips", () => {
    renderPlaceholder(true, 3, "row");
    act(() => vi.advanceTimersByTime(150));

    const el = container.querySelector(".vx-lattice-placeholder")!;
    expect(el.getAttribute("data-variant")).toBe("row");
    const items = [...el.querySelectorAll<HTMLElement>(".vx-lattice-placeholder__item")];
    expect(items).toHaveLength(3);
    for (const item of items) {
      expect(item.querySelectorAll(".vx-lattice-placeholder__icon")).toHaveLength(0);
      expect(item.querySelectorAll(".vx-lattice-placeholder__title")).toHaveLength(1);
      expect(item.querySelectorAll(".vx-lattice-placeholder__line")).toHaveLength(2);
      expect(item.querySelectorAll(".vx-lattice-placeholder__chip")).toHaveLength(0);
      expect(item.querySelectorAll(".vx-lattice-placeholder__block")).toHaveLength(3);
    }
  });
});
