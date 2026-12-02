// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LogMinimap, bucketLogLevels } from "./LogMinimap";

describe("bucketLogLevels", () => {
  it("returns empty array when no lines exist", () => {
    expect(bucketLogLevels([])).toEqual([]);
  });

  it("preserves highest severity (error > warn > info > other) per bucket", () => {
    const result = bucketLogLevels(["info", "error", "debug", "warn", "info", "other"], 2);
    expect(result).toEqual(["error", "warn"]);
  });

  it("caps bucket count to input length when lines are fewer than bucketCount", () => {
    expect(bucketLogLevels(["info", "warn", "error"], 48)).toEqual(["info", "warn", "error"]);
  });
});

describe("LogMinimap", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("renders aria-hidden cells and invokes onJump on pointer interaction", () => {
    const onJump = vi.fn();
    act(() => {
      root.render(createElement(LogMinimap, {
        levels: ["info", "warn", "error", "debug"],
        scrollFraction: 0.2,
        viewportFraction: 0.5,
        onJump,
      }));
    });

    const minimap = container.querySelector<HTMLElement>(".vx-log-minimap")!;
    expect(minimap.getAttribute("aria-hidden")).toBe("true");
    expect(container.querySelectorAll(".vx-log-minimap__cell")).toHaveLength(4);
    expect(minimap.style.getPropertyValue("--vx-minimap-height")).toBe("50.00%");

    minimap.getBoundingClientRect = () => ({
      left: 0,
      top: 100,
      width: 16,
      height: 200,
      right: 16,
      bottom: 300,
      x: 0,
      y: 100,
      toJSON: () => ({}),
    });

    act(() => {
      minimap.dispatchEvent(new PointerEvent("pointerdown", { clientY: 200, bubbles: true }));
    });
    expect(onJump).toHaveBeenCalledWith(0.5);
  });
});
