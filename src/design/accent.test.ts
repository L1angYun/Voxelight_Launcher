import { describe, expect, it } from "vitest";
import { buildAccentScale, capsuleAccentShares, contrast, DEFAULT_ACCENT, scaleHueFor } from "./accent";
import { ACCENT_PRESETS } from "./accentPresets";
import { deriveAmbientPalette } from "./ambient";
import { shortHueDelta, toOklch } from "./color";
import { ambientPeakComposite, focusRingBackdrop } from "../visual/ambient/ambientController";

const lightSurfaces = ["#f3f1eb", "#fcfaf6", "#ffffff"];
const darkSurfaces = ["#07080b", "#0e1013", "#131417", "#22252b", "#2f3033"];
const COLOURS = [...ACCENT_PRESETS.map((preset) => preset.hex), DEFAULT_ACCENT, "#ef8e9e"];
const HALO = { dark: "rgb(7 8 11 / .85)", light: "rgb(255 255 255 / .9)" } as const;

function accentTokens(scale: ReturnType<typeof buildAccentScale>) {
  return Object.keys(scale).sort();
}

describe("accent color roles", () => {
  it("gives a dark launch label enough accent to stand on, and leaves the rest as drawn", () => {
    // White labels and the light theme keep the two drawn mixes.
    expect(capsuleAccentShares(buildAccentScale(DEFAULT_ACCENT, "dark"), "dark")).toEqual([58, 74]);
    expect(capsuleAccentShares(undefined, "dark")).toEqual([58, 74]);
    expect(capsuleAccentShares(buildAccentScale("#1ba784", "light"), "light")).toEqual([80, 92]);

    for (const colour of ["#1ba784", "#ef8e9e", "#fff4a3", "#92ffff"]) {
      const scale = buildAccentScale(colour, "dark");
      expect(scale.foreground, colour).not.toBe("#ffffff");
      const [top, bottom] = capsuleAccentShares(scale, "dark");
      expect(bottom).toBeGreaterThanOrEqual(top);
      const channel = (hex: string, at: number) => parseInt(hex.slice(at, at + 2), 16);
      const over = [1, 3, 5].map((at) => Math.round(0.97 * (channel("#07080b", at)
        + (channel(scale.base, at) - channel("#07080b", at)) * top / 100)).toString(16).padStart(2, "0"));
      expect(contrast(scale.foreground, `#${over.join("")}`), colour).toBeGreaterThanOrEqual(4.5);
    }
  });

  it.each([DEFAULT_ACCENT, "#ffffff", "#fff4a3", "#92ffff"])("keeps %s indicators readable against every light surface", (color) => {
    const scale = buildAccentScale(color, "light");
    expect(scale.indicator).toMatch(/^#[0-9a-f]{6}$/);
    // Revision 7 uses complete edge medians, rather than individual foreground pixels.
    for (const surface of [...lightSurfaces, "#dbd9d3"])
      expect(contrast(scale.indicator, surface)).toBeGreaterThanOrEqual(3);
    // Against black, contrast is strictly increasing with relative luminance.
    expect(contrast(scale.indicator, "#000000")).toBeGreaterThanOrEqual(contrast(scale.ink, "#000000"));
  });

  it("guards dark indicators against every dark reading surface", () => {
    for (const color of ["#000000", "#123456", "#0078d4", "#8b2671", "#ff0000"]) {
      const scale = buildAccentScale(color, "dark");
      expect(scale.indicator).toMatch(/^#[0-9a-f]{6}$/);
      for (const surface of darkSurfaces)
        expect(contrast(scale.indicator, surface), `${color} indicator on ${surface}`).toBeGreaterThanOrEqual(3);
    }
  });

  it("uses Windows' default blue when an accent cannot be parsed", () => {
    expect(DEFAULT_ACCENT).toBe("#0078d4");
    // The fallback input is Windows' blue; the published fill may be nudged a
    // step darker so white text keeps FILL_TEXT_MINIMUM after compositing.
    for (const theme of ["dark", "light"] as const) {
      const scale = buildAccentScale("not-a-color", theme);
      expect(scale.base).toBe(buildAccentScale(DEFAULT_ACCENT, theme).base);
      expect(contrast(scale.base, scale.foreground)).toBeGreaterThanOrEqual(4.6);
    }
  });

  it("keeps the exact chosen colour for presets that already carry their foreground", () => {
    for (const preset of ACCENT_PRESETS) {
      for (const theme of ["light", "dark"] as const)
        expect(buildAccentScale(preset.hex, theme).base, `${preset.id} ${theme}`).toBe(preset.hex);
    }
  });

  it("gives accent text its own readable ink without changing the chosen signal colour", () => {
    for (const theme of ["dark", "light"] as const) {
      const surfaces = theme === "light" ? lightSurfaces : darkSurfaces;
      for (const color of ["#000000", "#ffffff", DEFAULT_ACCENT, "#ff0000", "#0000ff", "#00ff80"]) {
        const scale = buildAccentScale(color, theme);
        expect(scale.ink).toMatch(/^#[0-9a-f]{6}$/);
        for (const surface of surfaces) expect(contrast(scale.ink, surface)).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("uses relative luminance for contrast", () => {
    expect(contrast("#000000", "#ffffff")).toBe(21);
    expect(contrast("#ffffff", "#ffffff")).toBe(1);
  });

  it("guards the primary fill and its hover against the chosen foreground", () => {
    // #767676-ish fills fail both #ffffff and #101418, so the fill itself must move.
    const colors = ["#000000", "#ffffff", "#ff7fb5", DEFAULT_ACCENT, "#123456", "#00ff80", "#777777", "#8a8a8a"];
    for (const theme of ["dark", "light"] as const) {
      for (const color of colors) {
        const scale = buildAccentScale(color, theme);
        expect(scale.foreground === "#ffffff" || scale.foreground === "#101418").toBe(true);
        for (const role of ["base", "hover", "active"] as const) {
          expect(contrast(scale[role], scale.foreground), `${color} ${role} (${theme})`).toBeGreaterThanOrEqual(4.6);
          expect(scale[role]).toMatch(/^#[0-9a-f]{6}$/);
        }
      }
    }
  });

  it("no longer hard-codes derived soft and border colours", () => {
    const scale = buildAccentScale(DEFAULT_ACCENT, "dark");
    expect(scale).not.toHaveProperty("soft");
    expect(scale).not.toHaveProperty("border");
    // tokens.css owns these now, derived from --accent and --accent-indicator.
    expect(accentTokens(scale)).toEqual(["active", "base", "foreground", "hover", "indicator", "ink"]);
  });

  it("keeps every traditional Chinese preset readable in both themes", () => {
    expect(ACCENT_PRESETS).toHaveLength(11);
    for (const preset of ACCENT_PRESETS) {
      for (const theme of ["light", "dark"] as const) {
        const scale = buildAccentScale(preset.hex, theme);
        expect(scale.base).toBe(preset.hex);
        const surfaces = theme === "light" ? lightSurfaces : darkSurfaces;
        for (const surface of surfaces) {
          expect(contrast(scale.ink, surface), `${preset.id} ink on ${surface} (${theme})`).toBeGreaterThanOrEqual(4.5);
        }
        for (const role of ["base", "hover", "active"] as const)
          expect(contrast(scale[role], scale.foreground), `${preset.id} ${role} (${theme})`).toBeGreaterThanOrEqual(4.6);
        if (theme === "light") {
          for (const surface of [...surfaces, "#dbd9d3"]) {
            expect(contrast(scale.indicator, surface), `${preset.id} indicator on ${surface}`).toBeGreaterThanOrEqual(3);
          }
        } else {
          for (const surface of surfaces)
            expect(contrast(scale.indicator, surface), `${preset.id} indicator on ${surface}`).toBeGreaterThanOrEqual(3);
        }
      }
    }
  });
});

describe("DL-03 accent scale", () => {
  it("moves ink and indicator lightness only: the hue stays within 2° (yellow rule excepted)", () => {
    for (const color of COLOURS) {
      const base = toOklch(color);
      for (const theme of ["dark", "light"] as const) {
        const scale = buildAccentScale(color, theme);
        for (const role of ["ink", "indicator"] as const) {
          const delta = Math.abs(shortHueDelta(base.h, toOklch(scale[role]).h));
          if (base.h >= 70 && base.h <= 110) continue;
          expect(delta, `${color} ${theme} ${role}`).toBeLessThanOrEqual(2);
        }
      }
    }
  });

  it("turns a dark yellow-green towards 62° by at most 15°", () => {
    const yellow = toOklch("#feba07");
    expect(scaleHueFor(yellow, 0.5)).toBeCloseTo(yellow.h - 15, 6);
    expect(scaleHueFor(yellow, 0.8)).toBe(yellow.h);
    expect(scaleHueFor(toOklch("#0078d4"), 0.5)).toBe(toOklch("#0078d4").h);
  });

  it("raises the high-contrast tier to ink 7:1 and indicator 4.5:1", () => {
    for (const color of COLOURS) {
      for (const theme of ["dark", "light"] as const) {
        const scale = buildAccentScale(color, theme, { contrast: "more" });
        const surface = theme === "dark" ? "#22252b" : "#ffffff";
        expect(contrast(scale.ink, surface), `${color} ${theme} ink`).toBeGreaterThanOrEqual(7);
        expect(contrast(scale.indicator, surface), `${color} ${theme} indicator`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("keeps the outer focus ring at 3:1 over the brightest ambient composite", () => {
    for (const theme of ["dark", "light"] as const) {
      for (const intensity of [0.6, 1]) {
        for (const color of COLOURS) {
          const palette = deriveAmbientPalette(color, theme);
          const peak = ambientPeakComposite(palette, theme, intensity);
          const backdrop = focusRingBackdrop(peak, HALO[theme]);
          const scale = buildAccentScale(color, theme, { ambientBackdrop: backdrop });
          expect(contrast(scale.indicator, backdrop), `${color} ${theme} ${intensity}`).toBeGreaterThanOrEqual(3);
          // On a calm reading surface the accent keeps its own hue.
          expect(scale.indicator).toMatch(/^#[0-9a-f]{6}$/);
        }
      }
    }
  });

  it("builds 13 scales in a small part of the time a fresh colour costs", () => {
    // Warm the palette and luminance caches the way a mount does.
    for (const color of COLOURS) buildAccentScale(color, "dark");
    // Best of five, so a busy machine (parallel suites, a GPU job) cannot fail a
    // budget the code meets; one slow run is noise, five are not.
    const best = (work: () => void) => {
      let elapsed = Infinity;
      for (let run = 0; run < 5; run += 1) {
        const start = performance.now();
        work();
        elapsed = Math.min(elapsed, performance.now() - start);
      }
      return elapsed;
    };
    const scales = best(() => {
      for (const color of COLOURS) buildAccentScale(color, "dark");
    });
    // The yardstick is this machine's own speed: 400 colours seen for the first
    // time, which no cache holds. A shared CI runner is several times slower
    // than a desktop, so a fixed number of milliseconds fails there while the
    // code is fine. The scales take about 2 yardsticks with the luminance cache
    // and 6.5 to 9 without it.
    let seed = 0;
    const yardstick = best(() => {
      for (let index = 0; index < 400; index += 1) {
        seed = (seed + 7919) % 0x1000000;
        toOklch(`#${seed.toString(16).padStart(6, "0")}`);
      }
    });
    expect(scales / yardstick).toBeLessThan(4.5);
  });

  it("resolves the accent from the shared colour module's fallback", () => {
    expect(buildAccentScale("#0088ffff", "dark").base).toBe(buildAccentScale("#0088ff", "dark").base);
  });
});
