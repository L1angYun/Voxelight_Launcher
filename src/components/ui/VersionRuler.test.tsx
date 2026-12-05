// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  extractVersionSeries,
  seriesForVersion,
  VersionRuler,
} from "./VersionRuler";

let container: HTMLDivElement;
let root: Root;

describe("VersionRuler", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("extracts version series and caps ticks cleanly", () => {
    expect(seriesForVersion("1.21.4")).toBe("1.21");
    expect(seriesForVersion("1.20")).toBe("1.20");
    expect(seriesForVersion("24w45a")).toBeNull();

    const grouped = extractVersionSeries([
      "1.21.4",
      "1.21.3",
      "1.21.2",
      "1.21.1",
      "1.21",
      "1.20.6",
      "1.20.4",
      "1.20.1",
      "1.19.4",
    ]);
    expect(grouped).toEqual([
      { series: "1.21", firstId: "1.21.4", count: 5, weight: 3 },
      { series: "1.20", firstId: "1.20.6", count: 3, weight: 2 },
      { series: "1.19", firstId: "1.19.4", count: 1, weight: 1 },
    ]);

    const many = Array.from({ length: 24 }, (_, idx) => `1.${30 - idx}`);
    expect(extractVersionSeries(many, 16)).toHaveLength(16);
  });

  it("handles pointer selection, aria-pressed state, and keyboard stepping", async () => {
    const onSelect = vi.fn();
    const series = extractVersionSeries([
      "1.21.4",
      "1.21.1",
      "1.20.6",
      "1.19.4",
    ]);

    await act(async () => {
      root.render(
        createElement(VersionRuler, {
          label: "Jump to version series",
          series,
          activeSeries: "1.21",
          onSelect,
        }),
      );
    });

    const buttons = [...container.querySelectorAll<HTMLButtonElement>("button.vx-version-ruler__tick")];
    expect(buttons).toHaveLength(3);
    expect(buttons[0].getAttribute("aria-pressed")).toBe("true");
    expect(buttons[1].getAttribute("aria-pressed")).toBe("false");
    // One toolbar stop: the selected series owns Tab, the rest are arrow targets.
    expect(buttons.map((button) => button.tabIndex)).toEqual([0, -1, -1]);
    // Beta.5 removed the weight bars: the ruler is series ticks only.
    expect(container.querySelector(".vx-version-ruler__bar")).toBeNull();
    expect(container.querySelectorAll(".vx-version-ruler__tick [aria-hidden='true']")).toHaveLength(0);

    await act(async () => {
      buttons[1].click();
    });
    expect(onSelect).toHaveBeenCalledWith(series[1]);

    buttons[0].focus();
    await act(async () => {
      buttons[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(document.activeElement).toBe(buttons[1]);
    expect(onSelect).toHaveBeenLastCalledWith(series[1]);

    await act(async () => {
      buttons[1].dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    });
    expect(document.activeElement).toBe(buttons[2]);
    expect(onSelect).toHaveBeenLastCalledWith(series[2]);
  });

  it("keeps its horizontal scrollbar visible and 42 px tall instead of hiding it", () => {
    const css = readFileSync(resolve(process.cwd(), "src/components/ui/version-ruler.css"), "utf8");
    expect(css).not.toContain("scrollbar-width: none");
    expect(css).toContain("scrollbar-width: thin");
    expect(css).toContain("block-size: calc(var(--control-sm) + var(--space-2) + var(--space-half))");
    expect(css).not.toContain(".vx-version-ruler__bar");
  });

  it("renders nothing when fewer than two series exist", async () => {
    await act(async () => {
      root.render(
        createElement(VersionRuler, {
          label: "Jump to version series",
          series: extractVersionSeries(["1.21.4", "1.21.1"]),
          activeSeries: "1.21",
          onSelect: vi.fn(),
        }),
      );
    });
    expect(container.querySelector(".vx-version-ruler")).toBeNull();
  });
});
