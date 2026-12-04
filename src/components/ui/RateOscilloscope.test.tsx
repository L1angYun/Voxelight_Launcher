// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import {
  RateOscilloscope,
  SCOPE_COLUMNS,
  SCOPE_HEIGHT,
  SCOPE_ROWS,
  SCOPE_WIDTH,
  computeScopeColumns,
} from "./RateOscilloscope";

describe("computeScopeColumns", () => {
  it("returns zeroed columns and no peak when samples are empty or non-positive", () => {
    expect(computeScopeColumns([], 4, 4)).toEqual({
      levels: [0, 0, 0, 0],
      peakCol: -1,
      peakRow: -1,
    });
    expect(computeScopeColumns([0, -10], 4, 4)).toEqual({
      levels: [0, 0, 0, 0],
      peakCol: -1,
      peakRow: -1,
    });
  });

  it("right-aligns recent samples across four rows and finds the highest peak", () => {
    const result = computeScopeColumns(
      [512 * 1024, 2 * 1024 * 1024, 1024 * 1024],
      4,
      4,
    );
    expect(result.levels).toEqual([0, 1, 4, 2]);
    expect(result.peakCol).toBe(2);
    expect(result.peakRow).toBe(3);
  });

  it("caps a sample at the top row and keeps a baseline dot for tiny rates", () => {
    expect(computeScopeColumns([8 * 1024 * 1024, 512], 2, 4)).toEqual({
      levels: [4, 1],
      peakCol: 0,
      peakRow: 3,
    });
  });
});

function render(rate: number, animated?: boolean) {
  const markup = renderToStaticMarkup(<RateOscilloscope rate={rate} animated={animated} />);
  const document = new DOMParser().parseFromString(markup, "image/svg+xml");
  const svg = document.querySelector("svg");
  if (!svg) throw new Error("missing oscilloscope svg");
  return svg;
}

describe("RateOscilloscope", () => {
  it("renders one masked dot pattern and sixteen bars inside a 96x18 viewBox", () => {
    const svg = render(2 * 1024 * 1024);
    expect(svg.getAttribute("width")).toBe(String(SCOPE_WIDTH));
    expect(svg.getAttribute("height")).toBe(String(SCOPE_HEIGHT));
    expect(svg.getAttribute("viewBox")).toBe(`0 0 ${SCOPE_WIDTH} ${SCOPE_HEIGHT}`);
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    expect(svg.getAttribute("focusable")).toBe("false");
    expect(svg.querySelectorAll("mask")).toHaveLength(1);
    expect(svg.querySelectorAll("pattern")).toHaveLength(1);
    expect(svg.querySelector("pattern")?.getAttribute("width")).toBe("6");
    expect(svg.querySelector("pattern")?.getAttribute("height")).toBe("4.5");
    expect(svg.querySelectorAll(".vx-rate-oscilloscope__bar")).toHaveLength(SCOPE_COLUMNS);
    expect(svg.querySelector(".vx-rate-oscilloscope__peak")).not.toBeNull();
  });

  it("keeps the whole SVG at twenty rects or fewer", () => {
    const svg = render(2 * 1024 * 1024);
    expect(svg.querySelectorAll("rect").length).toBeLessThanOrEqual(20);
  });

  it("shows four lit rows for the newest peak sample", () => {
    const svg = render(2 * 1024 * 1024);
    const bars = [...svg.querySelectorAll(".vx-rate-oscilloscope__bar")];
    expect(bars.map(bar => bar.getAttribute("data-level"))).toEqual([
      ...Array<string>(SCOPE_COLUMNS - 1).fill("0"),
      String(SCOPE_ROWS),
    ]);
    const peak = svg.querySelector(".vx-rate-oscilloscope__peak");
    expect(peak?.getAttribute("data-column")).toBe(String(SCOPE_COLUMNS - 1));
    expect(peak?.getAttribute("data-row")).toBe(String(SCOPE_ROWS - 1));
  });

  it("does not read the clock during render", () => {
    const now = vi.spyOn(Date, "now");
    render(1024);
    expect(now).not.toHaveBeenCalled();
    now.mockRestore();
  });
});
