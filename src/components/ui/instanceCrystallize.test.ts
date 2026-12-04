import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { describe, expect, it } from "vitest";

const sheet = parse(readFileSync("src/components/ui/instance-crystallize.css", "utf8"), { from: "instance-crystallize.css" });

describe("instance crystallize stylesheet", () => {
  it("times the cube with its own slow duration instead of the theme wave", () => {
    const animations: string[] = [];
    sheet.walkDecls("animation", declaration => {
      if (declaration.value.startsWith("vx-cube-face") || declaration.value.startsWith("vx-cube-dots")) animations.push(declaration.value);
    });
    expect(animations).toHaveLength(4);
    for (const value of animations) expect(value).toContain("var(--duration-slow)");
    sheet.walkDecls(declaration => { expect(declaration.value).not.toContain("--duration-theme-wave"); });
  });

  it("keeps the calm tiers off through real attributes, not the never-set data-motion=static", () => {
    const selectors: string[] = [];
    sheet.walkRules(rule => { selectors.push(...rule.selectors); });
    expect(selectors.some(selector => selector.includes('[data-motion="static"]'))).toBe(false);
    expect(selectors.some(selector => selector.startsWith('[data-reduced-motion="true"]'))).toBe(true);
  });
});
