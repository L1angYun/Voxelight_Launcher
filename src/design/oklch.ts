import { DEFAULT_ACCENT } from "./accent";

export interface Oklch {
  l: number;
  c: number;
  h: number;
}

const GAMUT_CLIP_STEP = 0.004;

export function clampUnit(value: number, min = 0, max = 1): number {
  return Math.min(max, Math.max(min, value));
}

export function normalizeHex(value?: string | null): string {
  if (typeof value !== "string") return DEFAULT_ACCENT;
  const input = value.trim().toLowerCase();
  if (/^#[0-9a-f]{6}$/.test(input)) return input;
  if (/^#[0-9a-f]{3}$/.test(input)) {
    return `#${input[1]}${input[1]}${input[2]}${input[2]}${input[3]}${input[3]}`;
  }
  return DEFAULT_ACCENT;
}

function channels(hex: string): number[] {
  return [1, 3, 5].map((start) => Number.parseInt(hex.slice(start, start + 2), 16) / 255);
}

function linearize(value: number): number {
  return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function delinearize(value: number): number {
  const clamped = clampUnit(value);
  return clamped <= 0.0031308 ? clamped * 12.92 : 1.055 * clamped ** (1 / 2.4) - 0.055;
}

export function hexToOklch(hex: string): Oklch {
  const [r, g, b] = channels(normalizeHex(hex)).map(linearize);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
  const bValue = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  return {
    l: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    c: Math.hypot(a, bValue),
    h: (Math.atan2(bValue, a) * 180) / Math.PI,
  };
}

export function oklchToLinearRgb({ l, c, h }: Oklch): readonly [number, number, number] {
  const angle = (h * Math.PI) / 180;
  const a = c * Math.cos(angle);
  const b = c * Math.sin(angle);
  const lRoot = l + 0.3963377774 * a + 0.2158037573 * b;
  const mRoot = l - 0.1055613458 * a - 0.0638541728 * b;
  const sRoot = l - 0.0894841775 * a - 1.291485548 * b;
  const l3 = lRoot ** 3;
  const m3 = mRoot ** 3;
  const s3 = sRoot ** 3;
  return [
    4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
    -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
    -0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3,
  ];
}

export function inLinearSrgbGamut([r, g, b]: readonly [number, number, number]): boolean {
  return r >= 0 && r <= 1 && g >= 0 && g <= 1 && b >= 0 && b <= 1;
}

export function linearRgbToHex(linear: readonly [number, number, number]): string {
  return `#${linear
    .map((channel) => Math.round(delinearize(channel) * 255).toString(16).padStart(2, "0"))
    .join("")}`;
}

export function oklchToGamutHex(l: number, initialC: number, h: number): string {
  let chroma = Math.max(0, initialC);
  let linear = oklchToLinearRgb({ l, c: chroma, h });
  while (chroma > 0 && !inLinearSrgbGamut(linear)) {
    chroma = Math.max(0, chroma - GAMUT_CLIP_STEP);
    linear = oklchToLinearRgb({ l, c: chroma, h });
  }
  return linearRgbToHex(linear);
}
