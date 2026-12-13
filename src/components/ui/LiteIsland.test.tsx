// SPDX-License-Identifier: GPL-3.0-only
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { LiteIsland } from "./LiteIsland";

describe("LiteIsland", () => {
  it("draws the same island every time, back rows first, hidden from assistive tech", () => {
    const markup = renderToStaticMarkup(<LiteIsland />);
    expect(renderToStaticMarkup(<LiteIsland />)).toBe(markup);
    expect(markup).toContain('aria-hidden="true"');
    expect(markup).not.toMatch(/NaN|undefined/);
    const heights = [...markup.matchAll(/vx-lite-island-side" d="M[\d.]+ ([\d.]+)/g)].map((match) => Number(match[1]));
    expect(heights).toHaveLength(11);
    expect(heights[10]).toBeGreaterThan(heights[0]);
  });
});
