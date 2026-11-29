import { describe, expect, it } from "vitest";
import { computeSwatchTones } from "./swatchTones";

describe("computeSwatchTones", () => {
  it("produces valid distinct highlight, base, and ground bands for dark and light themes", () => {
    const dark = computeSwatchTones("#2563eb", "dark");
    const light = computeSwatchTones("#2563eb", "light");
    for (const band of [dark.highlight, dark.base, dark.ground, light.highlight, light.base, light.ground]) {
      expect(band).toMatch(/^#[0-9a-f]{6}$/);
    }
    expect(dark.base).toBe("#2563eb");
    expect(dark.highlight).not.toBe(dark.base);
    expect(dark.ground).not.toBe(dark.base);
    expect(light.ground).not.toBe(dark.ground);
  });
});
