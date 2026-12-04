// SPDX-License-Identifier: GPL-3.0-only
//
// The ambient light field (DL-03, finding C1). The four field colours are
// derived from the accent with the rule the eleven hand-tuned traditional
// palettes follow:
//
//   field A  accent hue
//   field B  the -31° analogue
//   field C  the +30° analogue
//   field D  the complementary band: warm accents pin a cool complement into
//            205–245°, cool accents pin a warm complement into 48–68°
//
// The starting curves from the plan (dark L [.62,.57,.60,.52], C caps
// [.14,.12,.10,.085]; light L [.80,.79,.82,.79], C caps
// [.095,.085,.07,.06]) were fitted by least squares against the 22 golden
// palettes in `ambientPresets.ts`; the constants below are that fit (~0.03
// max OKLab ΔE, see `ambient.test.ts`). The field order is the order the
// nearest hand-tuned accent uses, so the golden palettes reproduce field for
// field instead of as an unordered set. Runtime never reads AMBIENT_PRESETS:
// it is only the golden data of the tests.
//
// C5 sits behind `READING_PALETTE_DEEP`: the same hues at reading-page
// lightness and maximum chroma. It is off by default so the owner can compare.

import {
  DEFAULT_ACCENT,
  fromOklchGamut,
  maxChromaInGamut,
  normalizeHex,
  shortHueDelta,
  toOklch,
} from "./color";
import type { AmbientPalette } from "./ambientPresets";

/** One exported switch for the owner's C5 A/B; the plan fixes the default off. */
export const READING_PALETTE_DEEP = false;
/** Reading-page field lightness range (C5). */
export const READING_FIELD_LIGHTNESS = [0.46, 0.44, 0.45, 0.43] as const;
/** The reading-page chroma ceiling (C5); gamut maximum is the other bound. */
export const READING_CHROMA_CEILING = 0.18;
/**
 * The reading veil when the deep palette is on. The deep fields are dimmer, so
 * a lighter veil keeps the page's brightest point at today's level and still
 * at least four levels under the reading card.
 */
export const READING_DEEP_VEIL = 0.78;

export type AmbientFieldOrder = "A" | "B" | "C" | "D";
type AmbientRole = AmbientFieldOrder | "F";

interface RoleModel {
  /** [1, cos h, sin h, cos 2h, sin 2h, accent L, accent C] */
  lightness: readonly number[];
  /** Same basis as `lightness`. */
  chroma: readonly number[];
  /** [1, cos h, sin h, cos 2h, sin 2h] hue offset from the accent, degrees. */
  hue: readonly number[];
}

interface ThemeModel {
  A: RoleModel;
  B: RoleModel;
  C: RoleModel;
  D: RoleModel;
}

// Least-squares fit (ridge 0.01) over the eleven chromatic golden palettes in
// both themes. ACCENT_PRESETS' hues are the knots; see AMBIENT_FIELD_ORDER.
const FITTED: Record<"dark" | "light", ThemeModel> = {
  dark: {
    A: {
      lightness: [0.477012, -0.00808, -0.002801, -0.005532, 0.004733, 0.203326, 0.068316],
      chroma: [0.140744, 0.007621, 0.00784, -0.001633, 0.002214, -0.044495, 0.079197],
      hue: [-3.26855, -1.32856, 2.49905, 1.12178, 1.52636],
    },
    B: {
      lightness: [0.421603, -0.010639, -0.00334, 0.004045, -0.010863, 0.206004, 0.129864],
      chroma: [0.066632, 0.019592, -0.008351, 0.000177, 0.001139, 0.052868, 0.021752],
      hue: [-35.95895, -1.34214, 4.26569, 2.52403, 7.91278],
    },
    C: {
      lightness: [0.491598, 0.020353, 0.031625, 0.028159, 0.012084, 0.114039, 0.027751],
      chroma: [0.115846, -0.000332, 0.009526, 0.002151, 0.000628, -0.037829, 0.013483],
      hue: [28.67332, -1.47733, 0.58994, 1.57245, 1.5559],
    },
    D: {
      lightness: [0.499452, -0.023297, -0.037537, 0.006253, 0.003085, 0.060601, 0.056019],
      chroma: [0.077103, 0.002393, 0.002753, -0.004454, 0.002554, -0.011527, 0.038662],
      hue: [2.79278, 2.75577, -15.45171, -184.66745, -84.44517],
    },
  },
  light: {
    A: {
      lightness: [0.64539, -0.001506, -0.015487, -0.003503, -0.009353, 0.227661, 0.077277],
      chroma: [0.092057, 0.001082, 0.004618, -0.000965, 0.003784, -0.020414, 0.047155],
      hue: [-3.30962, -1.49565, 2.35365, 0.95773, 1.68661],
    },
    B: {
      lightness: [0.667809, -0.020003, -0.026711, -0.00407, -0.015614, 0.189302, 0.115944],
      chroma: [0.058262, 0.010261, -0.004622, -0.001129, 0.001035, 0.023309, 0.022303],
      hue: [-36.04755, -1.29059, 4.26571, 2.44977, 7.68951],
    },
    C: {
      lightness: [0.674648, 0.019528, -0.000407, 0.006092, -0.005528, 0.17256, 0.1187],
      chroma: [0.079531, -0.002111, 0.006546, 0.003798, 0.002047, -0.018607, 0.006124],
      hue: [28.62479, -1.67136, 0.80177, 1.6825, 1.39817],
    },
    D: {
      lightness: [0.694719, -0.008402, -0.03963, 0.008877, -0.004301, 0.147286, 0.114168],
      chroma: [0.057536, 0.003647, -0.000517, -0.003531, 0.00029, -0.003888, 0.014256],
      hue: [2.34084, 3.19031, -15.75628, -185.19971, -84.20447],
    },
  },
};

/**
 * The field order fitted from the golden accents, sorted by accent hue. The
 * nearest knot decides the order of A/B/C/D; at a knot it is exactly the
 * hand-tuned order. Hues come from `toOklch` of `ACCENT_PRESETS`.
 */
const AMBIENT_FIELD_ORDER: ReadonlyArray<{ readonly hue: number; readonly order: string }> = [
  { hue: 18.81, order: "ABCD" }, // haitanghong
  { hue: 35.58, order: "ACBD" }, // zhuhong
  { hue: 81.77, order: "ABCD" }, // hupohuang
  { hue: 122.2, order: "ACBD" }, // luweilv
  { hue: 170.18, order: "ACBD" }, // zhulv
  { hue: 212.69, order: "ABCD" }, // kongquelan
  { hue: 218.99, order: "ABCD" }, // biqing
  { hue: 252.82, order: "ABDC" }, // dianqing
  { hue: 340.05, order: "ABCD" }, // qinglian
  { hue: 357.62, order: "ABCD" }, // meiguihong
];

/** Kept as the neutral branch's hand-tuned curves (yanyuhui, C < 0.05). */
const NEUTRAL_CURVES = {
  dark: {
    A: [0.58, 0.05],
    F: [0.55, 0.045],
    B: [0.6, 0.045],
    D: [0.52, 0.04],
  },
  light: {
    A: [0.81, 0.04],
    F: [0.8, 0.039],
    B: [0.83, 0.035],
    D: [0.79, 0.035],
  },
} as const;

const NEUTRAL_ORDER = ["A", "F", "B", "D"] as const;

const CHROMA_CAPS: Record<"dark" | "light", Record<string, number>> = {
  dark: { A: 0.14, B: 0.12, C: 0.1, D: 0.085, F: 0.05 },
  light: { A: 0.095, B: 0.085, C: 0.07, D: 0.06, F: 0.04 },
};

/** The complementary band means of the fit; both stay inside the plan's bands. */
const COMPLEMENT_PIN = { warm: 224.3, cool: 59.9 } as const;
const COMPLEMENT_NEUTRAL = { warm: 210, cool: 56 } as const;
/** The neutral branch's far field, fitted from yanyuhui. */
const NEUTRAL_FAR_OFFSET = 162.3;
const NEUTRAL_ANALOGUE_OFFSET = -33.2;
const NEUTRAL_MAIN_OFFSET = -2.5;

const MUD_MIN = 70;
const MUD_MAX = 115;
const MUD_LIGHTNESS = 0.62;
const MUD_EXITS = [60, 125] as const;

const SECTOR_WARM_MIN = 320;
const SECTOR_WARM_MAX = 130;

function isWarmHue(hue: number): boolean {
  return hue <= SECTOR_WARM_MAX || hue >= SECTOR_WARM_MIN;
}

function angleBasis(hue: number): readonly number[] {
  const radians = (hue * Math.PI) / 180;
  return [
    1,
    Math.cos(radians),
    Math.sin(radians),
    Math.cos(2 * radians),
    Math.sin(2 * radians),
  ];
}

function accentBasis(hue: number, lightness: number, chroma: number): readonly number[] {
  return [...angleBasis(hue), lightness, chroma];
}

function dot(coefficients: readonly number[], basis: readonly number[]): number {
  let total = 0;
  for (let index = 0; index < coefficients.length && index < basis.length; index++) {
    total += coefficients[index] * basis[index];
  }
  return total;
}

function nearestOrder(hue: number): string {
  let best = AMBIENT_FIELD_ORDER[0];
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const knot of AMBIENT_FIELD_ORDER) {
    const distance = Math.abs(shortHueDelta(hue, knot.hue));
    if (distance < bestDistance) {
      bestDistance = distance;
      best = knot;
    }
  }
  return best.order;
}

function complementHue(accentHue: number, neutral: boolean): number {
  const warm = isWarmHue(accentHue);
  if (neutral) return warm ? COMPLEMENT_NEUTRAL.warm : COMPLEMENT_NEUTRAL.cool;
  return warm ? COMPLEMENT_PIN.warm : COMPLEMENT_PIN.cool;
}

function roleHue(role: AmbientRole, accentHue: number, model: ThemeModel, neutral: boolean): number {
  if (role === "D") return complementHue(accentHue, neutral);
  if (neutral) {
    if (role === "F") return accentHue + NEUTRAL_FAR_OFFSET;
    if (role === "B") return accentHue + NEUTRAL_ANALOGUE_OFFSET;
    return accentHue + NEUTRAL_MAIN_OFFSET;
  }
  const hueModel = role === "F" ? model.C : model[role];
  return accentHue + dot(hueModel.hue, angleBasis(accentHue));
}

/**
 * The mud-colour guard: while the accent itself is not yellow-green, no
 * neighbouring field may fall into the 70–115° mud band below L 0.62. Such a
 * field is moved to the nearest clear exit of the band.
 */
function applyMudGuard(palette: AmbientPalette, accentHue: number): AmbientPalette {
  if (accentHue >= MUD_MIN && accentHue <= MUD_MAX) return palette;
  const guarded = palette.map((color) => {
    const { l, c, h } = toOklch(color);
    if (h < MUD_MIN || h > MUD_MAX || l >= MUD_LIGHTNESS) return color;
    const exit = Math.abs(shortHueDelta(h, MUD_EXITS[0])) <= Math.abs(shortHueDelta(h, MUD_EXITS[1]))
      ? MUD_EXITS[0]
      : MUD_EXITS[1];
    return fromOklchGamut(l, c, exit);
  });
  return [guarded[0], guarded[1], guarded[2], guarded[3]];
}

function neutralPalette(theme: "dark" | "light", accentHue: number): AmbientPalette {
  const curves = NEUTRAL_CURVES[theme];
  const colors = NEUTRAL_ORDER.map((role) => {
    const [l, c] = curves[role];
    const hue = role === "D"
      ? complementHue(accentHue, true)
      : role === "F"
        ? accentHue + NEUTRAL_FAR_OFFSET
        : role === "B"
          ? accentHue + NEUTRAL_ANALOGUE_OFFSET
          : accentHue + NEUTRAL_MAIN_OFFSET;
    return fromOklchGamut(l, c, hue);
  });
  return [colors[0], colors[1], colors[2], colors[3]];
}

/**
 * Derive a four-stop ambient light-field palette from an accent colour and
 * theme. Deterministic, allocation-light and safe for arbitrary input.
 */
export function deriveAmbientPalette(accentHex: string, theme: "dark" | "light"): AmbientPalette {
  const resolvedTheme: "dark" | "light" = theme === "light" ? "light" : "dark";
  const accent = toOklch(normalizeHex(accentHex));
  if (accent.c < 0.05) {
    return applyMudGuard(neutralPalette(resolvedTheme, accent.h), accent.h);
  }
  const model = FITTED[resolvedTheme];
  const order = nearestOrder(accent.h);
  const accentValues = accentBasis(accent.h, accent.l, accent.c);
  const roles: Partial<Record<AmbientRole, string>> = {};
  for (const role of ["A", "B", "C", "D"] as const) {
    const roleModel = model[role];
    const hue = roleHue(role, accent.h, model, false);
    const lightness = Math.min(0.95, Math.max(0.3, dot(roleModel.lightness, accentValues)));
    const chroma = Math.min(
      CHROMA_CAPS[resolvedTheme][role],
      Math.max(0, dot(roleModel.chroma, accentValues)),
    );
    roles[role] = fromOklchGamut(lightness, chroma, hue);
  }
  const palette = order.split("").map((role) => roles[role as AmbientFieldOrder] ?? "") as [string, string, string, string];
  const guarded = applyMudGuard(palette, accent.h);
  return guarded;
}

/**
 * Resolve the ambient palette from the accent source. The hand-tuned preset
 * table is no longer read at runtime: the derivation reproduces it, so the
 * system accent and the presets take the same path.
 */
export function resolveAmbientPalette(options: {
  accentSource?: string | null;
  accentColor?: string | null;
  theme?: "dark" | "light" | null;
}): AmbientPalette {
  const theme = options.theme === "light" ? "light" : "dark";
  return deriveAmbientPalette(options.accentColor ?? DEFAULT_ACCENT, theme);
}

/**
 * C5: the same hues at reading-page lightness, with the gamut maximum chroma
 * (capped at 0.18). Dark theme only: in the light theme the field multiplies
 * the paper, and a deep field would collapse the page under its cards, so the
 * light reading page keeps the day palette.
 */
export function buildDeepReadingPalette(
  palette: AmbientPalette,
  theme: "dark" | "light",
): AmbientPalette {
  if (theme === "light") return palette;
  const colors = palette.map((color, index) => {
    const { h } = toOklch(color);
    const lightness = READING_FIELD_LIGHTNESS[index] ?? 0.45;
    const chroma = Math.min(maxChromaInGamut(lightness, h), READING_CHROMA_CEILING);
    return fromOklchGamut(lightness, chroma, h);
  });
  return [colors[0], colors[1], colors[2], colors[3]];
}

export function deriveReadingPalette(
  palette: AmbientPalette,
  theme: "dark" | "light",
): AmbientPalette {
  if (!READING_PALETTE_DEEP) return palette;
  return buildDeepReadingPalette(palette, theme);
}

/**
 * The veil multiplier for the reading page at a given intensity. When the deep
 * palette is off this is the token's value (R2-06's calibration); when it is on
 * the dimmer deep fields need a lighter veil to keep the same page luminance.
 */
export function readingVeilScale(deep: boolean): number {
  return deep ? READING_DEEP_VEIL : 1;
}
