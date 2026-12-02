// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { RateOscilloscope, computeScopeColumns } from "./RateOscilloscope";

describe("computeScopeColumns", () => {
  it("returns zeroed columns and no peak when samples are empty or non-positive", () => {
    expect(computeScopeColumns([], 4, 5)).toEqual({
      levels: [0, 0, 0, 0],
      peakCol: -1,
      peakRow: -1,
    });
    expect(computeScopeColumns([0, -10], 4, 5)).toEqual({
      levels: [0, 0, 0, 0],
      peakCol: -1,
      peakRow: -1,
    });
  });

  it("right-aligns recent samples and finds the highest peak column", () => {
    const result = computeScopeColumns([512 * 1024, 2 * 1024 * 1024, 1024 * 1024], 4, 5);
    expect(result.levels).toEqual([0, 1, 5, 3]);
    expect(result.peakCol).toBe(2);
    expect(result.peakRow).toBe(4);
  });
});

describe("RateOscilloscope", () => {
  it("renders a decorative 16x5 dot matrix highlighting active columns and peak", () => {
    const html = renderToStaticMarkup(<RateOscilloscope rate={512 * 1024} animated />);
    expect(html).toContain('aria-hidden="true"');
    expect(html).toContain('class="vx-rate-scope"');
    expect(html.match(/vx-rate-scope__dot/g)?.length).toBe(80);
    expect(html).toContain('data-lit="true"');
    expect(html).toContain('data-peak="true"');
  });
});
