import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  DEFAULT_ACCENT,
  contrast,
  deltaEOk,
  fromOklchGamut,
  maxChromaInGamut,
  mixOklab,
  mixOklch,
  normalizeHex,
  parseColor,
  relativeLuminance,
  shortHueDelta,
  toOklch,
  withAlpha,
} from "./color";

const HEX = /^#[0-9a-f]{6}$/;

describe("parseColor", () => {
  it("parses every hex form and the rgb() forms computed styles return", () => {
    expect(parseColor("#0af")).toEqual({ r: 0, g: 170, b: 255, a: 1 });
    expect(parseColor("#0078d4")).toEqual({ r: 0, g: 120, b: 212, a: 1 });
    expect(parseColor("#0078d480").a).toBeCloseTo(128 / 255, 6);
    expect(parseColor("rgb(0, 120, 212)")).toEqual({ r: 0, g: 120, b: 212, a: 1 });
    expect(parseColor("rgb(0 120 212 / .5)")).toMatchObject({ r: 0, g: 120, b: 212, a: 0.5 });
    expect(parseColor("rgba(0, 120, 212, 0.25)")).toMatchObject({ a: 0.25 });
    expect(parseColor("rgb(0% 50% 100%)")).toMatchObject({ r: 0, g: 128, b: 255 });
  });

  it("resolves anything it cannot parse to the Windows default blue", () => {
    for (const value of ["", "not-a-color", "oklch(0.5 0.1 20)", null, undefined])
      expect(normalizeHex(value)).toBe(DEFAULT_ACCENT);
    expect(parseColor("transparent")).toEqual({ r: 0, g: 0, b: 0, a: 0 });
    expect(normalizeHex("transparent")).toBe("#000000");
  });

  it("writes rgba() with a clamped alpha for Canvas and CSS", () => {
    expect(withAlpha("#0078d4", 0.62)).toBe("rgba(0 120 212 / 0.62)");
    expect(withAlpha("#0078d4", 2)).toBe("rgba(0 120 212 / 1)");
  });
});

describe("OKLCH and gamut mapping", () => {
  it("round-trips sRGB colours through OKLCH and the 12-step chroma bisection", () => {
    for (const color of ["#0078d4", "#feba07", "#ef8e9e", "#685e48", "#000000", "#ffffff", "#1ba784"]) {
      const { l, c, h } = toOklch(color);
      expect(deltaEOk(color, fromOklchGamut(l, c, h)), color).toBeLessThan(0.003);
    }
  });

  it("keeps L and h when an out-of-gamut chroma is mapped back", () => {
    const mapped = fromOklchGamut(0.55, 0.4, 30);
    expect(mapped).toMatch(HEX);
    const oklch = toOklch(mapped);
    expect(oklch.l).toBeCloseTo(0.55, 2);
    expect(Math.abs(shortHueDelta(30, oklch.h))).toBeLessThan(1.5);
    expect(oklch.c).toBeLessThan(0.4);
    expect(oklch.c).toBeCloseTo(maxChromaInGamut(0.55, 30), 2);
  });

  it("reports zero max chroma at the black and white endpoints", () => {
    expect(maxChromaInGamut(0, 120)).toBe(0);
    expect(maxChromaInGamut(1, 120)).toBe(0);
    expect(maxChromaInGamut(0.5, 120)).toBeGreaterThan(0.1);
  });

  it("uses the WCAG relative luminance for contrast", () => {
    expect(relativeLuminance("#000000")).toBe(0);
    expect(relativeLuminance("#ffffff")).toBeCloseTo(1, 6);
    expect(contrast("#000000", "#ffffff")).toBe(21);
    expect(contrast("#0078d4", "#ffffff")).toBeGreaterThan(4.5);
    expect(contrast("#0078d4", "#0078d4")).toBe(1);
  });
});

describe("mixing", () => {
  it("returns exact endpoints", () => {
    expect(mixOklch("#1661ab", "#ed5126", 0)).toBe("#1661ab");
    expect(mixOklch("#1661ab", "#ed5126", 1)).toBe("#ed5126");
    expect(mixOklab("#1661ab", "#ed5126", 0)).toBe("#1661ab");
    expect(mixOklab("#1661ab", "#ed5126", 1)).toBe("#ed5126");
  });

  it("takes the short hue arc, so a red-to-magenta mix stays near red rather than turning green", () => {
    const mid = toOklch(mixOklch("#f03752", "#d2357d", 0.5));
    // haitanghong h≈18.8 and meiguihong h≈357.6; the short arc crosses 0.
    expect(mid.h < 25 || mid.h > 350).toBe(true);
    expect(shortHueDelta(350, 10)).toBe(20);
    expect(shortHueDelta(10, 350)).toBe(-20);
  });

  it("keeps the midpoint chroma at least 80% of the smaller endpoint for every preset pair", () => {
    const pairs = [
      ["#1661ab", "#ed5126"],
      ["#0eb0c9", "#feba07"],
      ["#1ba784", "#8b2671"],
      ["#f03752", "#5cb3cc"],
      ["#685e48", "#b7d07a"],
      ["#d2357d", "#1661ab"],
    ] as const;
    for (const [first, second] of pairs) {
      const a = toOklch(first);
      const b = toOklch(second);
      const mid = toOklch(mixOklch(first, second, 0.5));
      expect(mid.c, `${first}->${second}`).toBeGreaterThanOrEqual(0.8 * Math.min(a.c, b.c));
      // OKLab Cartesian mixing is used for tints (halo, rim), where the hue
      // path may cut through the axis; it must still return an in-gamut colour.
      expect(mixOklab(first, second, 0.5)).toMatch(HEX);
    }
  });
});

describe("one colour module (DL-03)", () => {
  it("keeps exactly one OKLab matrix and one hex parser inside src/design", () => {
    const files = [
      "color.ts",
      "accent.ts",
      "ambient.ts",
      "daylightAmbient.ts",
      "colourStore.ts",
      "oklch.ts",
      "swatchTones.ts",
    ];
    let matrices = 0;
    let parsers = 0;
    for (const file of files) {
      let source = "";
      try {
        source = readFileSync(new URL(file, import.meta.url), "utf8");
      } catch {
        continue;
      }
      matrices += (source.match(/0\.4122214708/g) ?? []).length;
      parsers += (source.match(/\^#\(\[0-9a-f\]\{3,8\}\)/g) ?? []).length;
    }
    expect(matrices).toBe(1);
    expect(parsers).toBe(1);
  });
});
