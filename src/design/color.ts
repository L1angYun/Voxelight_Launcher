// SPDX-License-Identifier: GPL-3.0-only
//
// The launcher's single colour module (DL-03). Every hex parser, OKLab matrix,
// gamut mapping, WCAG contrast and OKLCH/OKLab mix in the app comes from here;
// Canvas painters, the accent scale, the ambient field, the world palette and
// the tests all share these functions.
//
// Conventions:
// - sRGB channels are 0..255 (integers when they leave this module), alpha 0..1.
// - OKLCH hue is degrees 0..360; chroma is 0..~0.37 for sRGB.
// - `fromOklchGamut` keeps L and h fixed and binary-searches chroma (12 steps),
//   so a colour never changes hue when it is brought back into sRGB.
// - `deltaEOk` is the Euclidean distance in OKLab; 0.02 is roughly a just
//   noticeable difference on a large flat patch, 0.05 is a clearly visible one.

export interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

export interface Oklab {
  l: number;
  a: number;
  b: number;
}

export interface Oklch {
  l: number;
  c: number;
  h: number;
}

/**
 * Windows' own default system accent. Voxelight has no brand accent: when the
 * native system accent cannot be read (preview, tests, non-Windows builds),
 * this is the fallback and the initial value of the custom colour picker.
 */
export const DEFAULT_ACCENT = "#0078d4";

/** Gamut bisection steps: 12 halvings resolve chroma to ~1/4096 of the range. */
export const GAMUT_BISECTION_STEPS = 12;

export function clamp(value: number, min = 0, max = 1): number {
  return Math.min(max, Math.max(min, value));
}

function clampByte(value: number): number {
  return Math.round(clamp(value, 0, 255));
}

function linearize(value: number): number {
  const channel = clamp(value / 255);
  return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
}

function delinearize(value: number): number {
  const channel = clamp(value);
  return channel <= 0.0031308 ? channel * 12.92 : 1.055 * channel ** (1 / 2.4) - 0.055;
}

function channelFromToken(token: string): number {
  const value = Number.parseFloat(token);
  if (!Number.isFinite(value)) return 0;
  return token.trim().endsWith("%") ? (value / 100) * 255 : value;
}

function alphaFromToken(token: string | undefined): number {
  if (token === undefined) return 1;
  const value = Number.parseFloat(token);
  if (!Number.isFinite(value)) return 1;
  return clamp(token.trim().endsWith("%") ? value / 100 : value);
}

/**
 * Parse `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(...)` and `rgba(...)`
 * (comma or space separated, optional `/ alpha`, percent channels). Anything
 * else resolves to the Windows fallback so a caller never renders `NaN`.
 */
export function parseColor(value: string | null | undefined): Rgba {
  const fallback: Rgba = { r: 0, g: 120, b: 212, a: 1 };
  if (typeof value !== "string") return fallback;
  const text = value.trim();
  if (text.toLowerCase() === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
  const hex = /^#([0-9a-f]{3,8})$/i.exec(text);
  if (hex) {
    const digits = hex[1];
    if (digits.length === 3 || digits.length === 4) {
      const expanded = digits.split("").map((digit) => digit + digit).join("");
      return expandHex(expanded);
    }
    if (digits.length === 6 || digits.length === 8) return expandHex(digits);
    return fallback;
  }
  const functional = /^rgba?\((.*)\)$/i.exec(text);
  if (!functional) return fallback;
  const body = functional[1].replace(/\s*\/\s*/g, " / ");
  const [channelsPart, alphaPart] = body.split("/");
  const channels = channelsPart.trim().split(/[\s,]+/).filter(Boolean);
  if (channels.length < 3) return fallback;
  return {
    r: clampByte(channelFromToken(channels[0])),
    g: clampByte(channelFromToken(channels[1])),
    b: clampByte(channelFromToken(channels[2])),
    a: alphaFromToken(alphaPart?.trim() || channels[3]),
  };
}

function expandHex(digits: string): Rgba {
  if (!/^[0-9a-f]+$/i.test(digits)) return { r: 0, g: 120, b: 212, a: 1 };
  return {
    r: Number.parseInt(digits.slice(0, 2), 16),
    g: Number.parseInt(digits.slice(2, 4), 16),
    b: Number.parseInt(digits.slice(4, 6), 16),
    a: digits.length === 8 ? Number.parseInt(digits.slice(6, 8), 16) / 255 : 1,
  };
}

/** `#rrggbb`, or the fallback accent for invalid input. Alpha is dropped. */
export function normalizeHex(value: string | null | undefined): string {
  const { r, g, b } = parseColor(value);
  return rgbToHex(r, g, b);
}

export function rgbToHex(r: number, g: number, b: number): string {
  return `#${clampByte(r).toString(16).padStart(2, "0")}${clampByte(g).toString(16).padStart(2, "0")}${clampByte(b)
    .toString(16)
    .padStart(2, "0")}`;
}

/** `rgb(r g b / a)` for inline Canvas or CSS values; alpha is clamped. */
export function withAlpha(color: string, alpha: number): string {
  const { r, g, b } = parseColor(color);
  const rounded = Math.round(clamp(alpha) * 1000) / 1000;
  return `rgba(${r} ${g} ${b} / ${rounded})`;
}

// The accent scale checks a handful of fixed surfaces many times per rebuild;
// caching their luminance keeps a full 13-colour, two-theme rebuild under a
// millisecond. The cache is bounded and keyed by the literal colour text.
const luminanceCache = new Map<string, number>();
const LUMINANCE_CACHE_LIMIT = 512;

function computeRelativeLuminance(color: string): number {
  const { r, g, b } = parseColor(color);
  return 0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b);
}

/** Relative luminance per WCAG 2.x, 0..1. */
export function relativeLuminance(color: string): number {
  const key = typeof color === "string" ? color.trim().toLowerCase() : "";
  const cached = luminanceCache.get(key);
  if (cached !== undefined) return cached;
  const value = computeRelativeLuminance(color);
  if (luminanceCache.size >= LUMINANCE_CACHE_LIMIT) luminanceCache.clear();
  luminanceCache.set(key, value);
  return value;
}

/** WCAG contrast ratio, 1..21. */
export function contrast(first: string, second: string): number {
  const light = Math.max(relativeLuminance(first), relativeLuminance(second));
  const dark = Math.min(relativeLuminance(first), relativeLuminance(second));
  return (light + 0.05) / (dark + 0.05);
}

export function toOklab(color: string): Oklab {
  const { r, g, b } = parseColor(color);
  const red = linearize(r);
  const green = linearize(g);
  const blue = linearize(b);
  const l = Math.cbrt(0.4122214708 * red + 0.5363325363 * green + 0.0514459929 * blue);
  const m = Math.cbrt(0.2119034982 * red + 0.6806995451 * green + 0.1073969566 * blue);
  const s = Math.cbrt(0.0883024619 * red + 0.2817188376 * green + 0.6299787005 * blue);
  return {
    l: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    a: 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    b: 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  };
}

export function toOklch(color: string): Oklch {
  const { l, a, b } = toOklab(color);
  return {
    l,
    c: Math.hypot(a, b),
    h: ((Math.atan2(b, a) * 180) / Math.PI + 360) % 360,
  };
}

function oklabToLinearRgb({ l, a, b }: Oklab): readonly [number, number, number] {
  const lRoot = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const mRoot = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const sRoot = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    4.0767416621 * lRoot - 3.3077115913 * mRoot + 0.2309699292 * sRoot,
    -1.2684380046 * lRoot + 2.6097574011 * mRoot - 0.3413193965 * sRoot,
    -0.0041960863 * lRoot - 0.7034186147 * mRoot + 1.707614701 * sRoot,
  ];
}

function inLinearSrgbGamut([r, g, b]: readonly [number, number, number]): boolean {
  return r >= -1e-7 && r <= 1 + 1e-7 && g >= -1e-7 && g <= 1 + 1e-7 && b >= -1e-7 && b <= 1 + 1e-7;
}

function linearRgbToHex(linear: readonly [number, number, number]): string {
  return rgbToHex(
    delinearize(linear[0]) * 255,
    delinearize(linear[1]) * 255,
    delinearize(linear[2]) * 255,
  );
}

function oklchToLinearRgb(l: number, c: number, h: number): readonly [number, number, number] {
  const angle = (h * Math.PI) / 180;
  return oklabToLinearRgb({ l, a: c * Math.cos(angle), b: c * Math.sin(angle) });
}

/**
 * The largest chroma sRGB can show at this lightness and hue. Binary search is
 * the same 12 steps used by the gamut mapping, so both answer consistently.
 */
export function maxChromaInGamut(l: number, h: number): number {
  if (!(l > 0) || l >= 1) return 0;
  let low = 0;
  let high = 0.4;
  for (let step = 0; step < GAMUT_BISECTION_STEPS; step++) {
    const mid = (low + high) / 2;
    if (inLinearSrgbGamut(oklchToLinearRgb(l, mid, h))) low = mid;
    else high = mid;
  }
  return low;
}

/**
 * OKLCH to hex with fixed L and h: in-gamut colours pass through, out-of-gamut
 * colours binary-search their chroma (12 steps) instead of clipping channels,
 * which would shift the hue.
 */
export function fromOklchGamut(l: number, c: number, h: number): string {
  const lightness = clamp(l, 0, 1);
  const chroma = Math.max(0, c);
  const hue = ((h % 360) + 360) % 360;
  const direct = oklchToLinearRgb(lightness, chroma, hue);
  if (inLinearSrgbGamut(direct)) return linearRgbToHex(direct);
  let low = 0;
  let high = chroma;
  for (let step = 0; step < GAMUT_BISECTION_STEPS; step++) {
    const mid = (low + high) / 2;
    if (inLinearSrgbGamut(oklchToLinearRgb(lightness, mid, hue))) low = mid;
    else high = mid;
  }
  return linearRgbToHex(oklchToLinearRgb(lightness, low, hue));
}

export function fromOklch(color: Oklch): string {
  return fromOklchGamut(color.l, color.c, color.h);
}

/** Shortest signed hue delta from `from` to `to`, in (-180, 180]. */
export function shortHueDelta(from: number, to: number): number {
  return ((((to - from) % 360) + 540) % 360) - 180;
}

export function mixOklab(first: string, second: string, t: number): string {
  if (t <= 0) return normalizeHex(first);
  if (t >= 1) return normalizeHex(second);
  const a = toOklab(first);
  const b = toOklab(second);
  const mixed: Oklab = {
    l: a.l + (b.l - a.l) * t,
    a: a.a + (b.a - a.a) * t,
    b: a.b + (b.b - a.b) * t,
  };
  const linear = oklabToLinearRgb(mixed);
  if (inLinearSrgbGamut(linear)) return linearRgbToHex(linear);
  // Preserve the interpolated L and hue, bisect the chroma back into sRGB.
  const hue = ((Math.atan2(mixed.b, mixed.a) * 180) / Math.PI + 360) % 360;
  return fromOklchGamut(mixed.l, Math.hypot(mixed.a, mixed.b), hue);
}

/** OKLCH interpolation: L and C linearly, hue along the short arc. */
export function mixOklch(first: string, second: string, t: number): string {
  if (t <= 0) return normalizeHex(first);
  if (t >= 1) return normalizeHex(second);
  const a = toOklch(first);
  const b = toOklch(second);
  const hue = a.h + shortHueDelta(a.h, b.h) * t;
  return fromOklchGamut(a.l + (b.l - a.l) * t, a.c + (b.c - a.c) * t, hue);
}

/** Euclidean OKLab distance; the ambient fit and its golden tests use this. */
export function deltaEOk(first: string, second: string): number {
  const a = toOklab(first);
  const b = toOklab(second);
  return Math.hypot(a.l - b.l, a.a - b.a, a.b - b.b);
}
