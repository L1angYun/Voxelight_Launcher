import { describe, expect, it } from "vitest";
import { ACCENT_PRESETS } from "./accentPresets";
import { AMBIENT_PRESETS } from "./ambientPresets";
import {
  READING_CHROMA_CEILING,
  READING_DEEP_VEIL,
  READING_FIELD_LIGHTNESS,
  READING_PALETTE_DEEP,
  buildDeepReadingPalette,
  deriveAmbientPalette,
  deriveReadingPalette,
  readingVeilScale,
  resolveAmbientPalette,
} from "./ambient";
import { deltaEOk, fromOklchGamut, maxChromaInGamut, shortHueDelta, toOklch } from "./color";

const HEX_COLOR_RE = /^#[0-9a-f]{6}$/;

/**
 * The Windows accent probe: twelve hues at four Windows-11-like tones. The
 * point is coverage of the hue wheel and the yellow-green band, not specific
 * OS builds.
 */
const WINDOWS_ACCENT_GRID = Array.from({ length: 12 }, (_, index) => {
  const hue = index * 30;
  return [
    fromOklchGamut(0.42, 0.12, hue),
    fromOklchGamut(0.52, 0.16, hue),
    fromOklchGamut(0.62, 0.12, hue),
    fromOklchGamut(0.72, 0.1, hue),
  ];
}).flat();

describe("ambient presets (golden data)", () => {
  it("aligns 1:1 with all 11 accent preset IDs", () => {
    const accentIds = ACCENT_PRESETS.map((preset) => preset.id).sort();
    const ambientIds = Object.keys(AMBIENT_PRESETS).sort();
    expect(ambientIds).toHaveLength(11);
    expect(ambientIds).toEqual(accentIds);
  });

  it("provides 4 valid #rrggbb colors for both dark and light themes on every preset", () => {
    for (const [id, palettes] of Object.entries(AMBIENT_PRESETS)) {
      for (const theme of ["dark", "light"] as const) {
        expect(palettes[theme], `${id}.${theme}`).toHaveLength(4);
        for (const color of palettes[theme]) expect(color, `${id}.${theme}`).toMatch(HEX_COLOR_RE);
      }
    }
  });
});

describe("deriveAmbientPalette (C1 fit)", () => {
  it("reproduces every hand-tuned preset within OKLab ΔE 0.05, field for field", () => {
    for (const preset of ACCENT_PRESETS) {
      for (const theme of ["dark", "light"] as const) {
        const derived = deriveAmbientPalette(preset.hex, theme);
        const golden = AMBIENT_PRESETS[preset.id][theme];
        expect(derived).toHaveLength(4);
        derived.forEach((color, field) => {
          expect(deltaEOk(color, golden[field]), `${preset.id} ${theme} field ${field} (${color} vs ${golden[field]})`)
            .toBeLessThanOrEqual(0.05);
        });
      }
    }
  });

  it("follows the field roles: main, −31°, +30° and the pinned complement", () => {
    const accent = toOklch("#1661ab");
    const palette = deriveAmbientPalette("#1661ab", "dark").map(toOklch);
    // dianqing is the one golden preset the fit orders A, B, D, C.
    expect(Math.abs(shortHueDelta(accent.h, palette[0].h))).toBeLessThan(6);
    expect(Math.abs(shortHueDelta(accent.h, palette[1].h))).toBeGreaterThan(20);
    expect(Math.abs(shortHueDelta(accent.h, palette[2].h))).toBeGreaterThan(120);
    // The cool accent pins a warm complement inside the 48–68° band.
    expect(palette[2].h).toBeGreaterThanOrEqual(48);
    expect(palette[2].h).toBeLessThanOrEqual(68);
    expect(palette[3].h).toBeGreaterThan(250);
  });

  it("pins warm accents to a cool complement inside 205–245°", () => {
    const palette = deriveAmbientPalette("#ed5126", "dark").map(toOklch);
    const complement = palette.find((color) => color.h >= 205 && color.h <= 245);
    expect(complement, JSON.stringify(palette)).toBeDefined();
  });

  it("never leaves a muddy 70–115° field below L 0.62 unless the accent itself is there", () => {
    for (const accent of WINDOWS_ACCENT_GRID) {
      const accentOklch = toOklch(accent);
      if (accentOklch.h >= 70 && accentOklch.h <= 115) continue;
      for (const theme of ["dark", "light"] as const) {
        for (const field of deriveAmbientPalette(accent, theme)) {
          const oklch = toOklch(field);
          const muddy = oklch.h >= 70 && oklch.h <= 115 && oklch.l < 0.62;
          expect(muddy, `${accent} ${theme} ${field} h${oklch.h.toFixed(1)} L${oklch.l.toFixed(2)}`).toBe(false);
        }
      }
    }
  });

  it("gives pink #ef8e9e no field between 70° and 180°", () => {
    for (const theme of ["dark", "light"] as const) {
      for (const field of deriveAmbientPalette("#ef8e9e", theme)) {
        const hue = toOklch(field).h;
        expect(hue > 70 && hue < 180, `${theme} ${field} h${hue.toFixed(1)}`).toBe(false);
      }
    }
  });

  it("derives valid 4-color palettes for neutral inputs", () => {
    for (const neutral of ["#808080", "#000000", "#ffffff"]) {
      for (const theme of ["dark", "light"] as const) {
        const palette = deriveAmbientPalette(neutral, theme);
        expect(palette).toHaveLength(4);
        for (const color of palette) expect(color).toMatch(HEX_COLOR_RE);
      }
    }
  });

  it("falls back to DEFAULT_ACCENT (#0078d4) for invalid hex inputs", () => {
    expect(deriveAmbientPalette("not-a-color", "dark")).toEqual(deriveAmbientPalette("#0078d4", "dark"));
    expect(deriveAmbientPalette("", "light")).toEqual(deriveAmbientPalette("#0078d4", "light"));
  });

  it("normalises missing or unknown themes to dark without throwing", () => {
    const expected = deriveAmbientPalette("#0078d4", "dark");
    expect(deriveAmbientPalette("#0078d4", undefined as unknown as "dark")).toEqual(expected);
    expect(deriveAmbientPalette("#0078d4", "sepia" as unknown as "dark")).toEqual(expected);
    expect(deriveAmbientPalette("#808080", undefined as unknown as "dark")).toEqual(
      deriveAmbientPalette("#808080", "dark"),
    );
  });
});

describe("resolveAmbientPalette", () => {
  it("uses the derivation for presets as well, so system and preset accents share one path", () => {
    const dianqing = ACCENT_PRESETS.find((preset) => preset.id === "dianqing")!;
    expect(
      resolveAmbientPalette({ accentSource: "custom", accentColor: dianqing.hex, theme: "dark" }),
    ).toEqual(deriveAmbientPalette(dianqing.hex, "dark"));
    expect(
      resolveAmbientPalette({ accentSource: "system", accentColor: "#336699", theme: "light" }),
    ).toEqual(deriveAmbientPalette("#336699", "light"));
  });
});

describe("C5 reading palette", () => {
  it("stays off by default, so the reading page keeps the day field and veil", () => {
    expect(READING_PALETTE_DEEP).toBe(false);
    const palette = deriveAmbientPalette("#1661ab", "dark");
    expect(deriveReadingPalette(palette, "dark")).toBe(palette);
    expect(readingVeilScale(false)).toBe(1);
    expect(readingVeilScale(true)).toBe(READING_DEEP_VEIL);
    expect(READING_DEEP_VEIL).toBeLessThan(0.82);
  });

  it("builds the deep variant at the same hue, reading lightness and a capped gamut chroma", () => {
    const palette = deriveAmbientPalette("#ed5126", "dark");
    const deep = buildDeepReadingPalette(palette, "dark");
    deep.forEach((color, index) => {
      const before = toOklch(palette[index]);
      const after = toOklch(color);
      expect(after.l).toBeGreaterThanOrEqual(0.42 - 0.002);
      expect(after.l).toBeLessThanOrEqual(0.46 + 0.002);
      expect(after.l).toBeCloseTo(READING_FIELD_LIGHTNESS[index], 2);
      expect(after.c).toBeLessThanOrEqual(READING_CHROMA_CEILING + 0.002);
      // C is the gamut maximum at the deep lightness, capped at 0.18: for a
      // blue at L 0.43 that maximum is lower than the day chroma.
      expect(after.c).toBeCloseTo(Math.min(maxChromaInGamut(after.l, after.h), READING_CHROMA_CEILING), 2);
      expect(Math.abs(shortHueDelta(before.h, after.h))).toBeLessThan(1.5);
    });
    // The light theme multiplies the paper; a deep field would collapse it.
    expect(buildDeepReadingPalette(palette, "light")).toBe(palette);
  });
});
