// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LatticePlaceholder } from "./LatticePlaceholder";

let container: HTMLDivElement;
let root: Root;

function renderPlaceholder(active: boolean, rows?: number) {
  act(() => {
    root.render(createElement(LatticePlaceholder, { active, rows }));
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
    expect(el.querySelectorAll(".vx-lattice-placeholder__item")).toHaveLength(8);

    // Finish loading 50 ms after becoming visible: must still stay for remaining 250 ms.
    act(() => vi.advanceTimersByTime(50));
    renderPlaceholder(false, 12);
    expect(container.querySelector(".vx-lattice-placeholder")).not.toBeNull();

    act(() => vi.advanceTimersByTime(249));
    expect(container.querySelector(".vx-lattice-placeholder")).not.toBeNull();

    act(() => vi.advanceTimersByTime(1));
    expect(container.querySelector(".vx-lattice-placeholder")).toBeNull();
  });
});
