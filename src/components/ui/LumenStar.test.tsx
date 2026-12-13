// SPDX-License-Identifier: GPL-3.0-only
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { LumenStar } from "./LumenStar";

describe("LumenStar", () => {
  it("lights the star from its middle outwards", () => {
    const steps = [...renderToStaticMarkup(<LumenStar />).matchAll(/--vx-star-step:(\d)/g)].map((match) => Number(match[1]));
    expect(steps).toHaveLength(33);
    expect(steps.filter((step) => step === 0)).toHaveLength(1);
    expect(Math.max(...steps)).toBe(4);
  });
});
