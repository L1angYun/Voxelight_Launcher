// SPDX-License-Identifier: GPL-3.0-only
/**
 * What the glass sees over a background photo. The contrast solver tints the
 * top bar (and other glass) against the worst backdrop under it; without the
 * photo's own light it could only lean on a heavy scrim band, which hid the
 * photo behind the bar. This measures the photo as it is shown (cover-fitted,
 * dimmed and under the scrim bands of home-background.css) into the 32×18
 * luminance grid the ambient controller reads.
 */

import { fromOklchGamut, relativeLuminance, rgbToHex, toOklch } from "../design/color";

/** Scrim strengths (ink alpha). The background element writes them as CSS
 *  variables, so home-background.css paints exactly what the grid assumes. */
export const BACKDROP_SCRIM = {
  /** At the window's top edge, behind the top bar. */
  top: 0.36,
  /** At the bottom of the top bar; the band then fades out over --space-7. */
  shell: 0.18,
  /** Behind Home's launch side: at 0%, 38% and 66% of the width, clear at 88%. */
  left: [0.72, 0.44, 0.14] as const,
} as const;

/** Stop positions of the left band in home-background.css (fractions of the width). */
export const LEFT_SCRIM_STOPS = [0, 0.38, 0.66, 0.88] as const;

export const BACKDROP_GRID_COLUMNS = 32;
export const BACKDROP_GRID_ROWS = 18;
/** Samples per grid cell along each axis; a cell keeps its brightest sample. */
const SUBSAMPLES = 4;

export interface BackdropScrim {
  ink: readonly [number, number, number];
  /** 0..1, the user's dim setting. */
  dim: number;
  top: number;
  shell: number;
  left: readonly [number, number, number];
  shellHeight: number;
  fade: number;
  viewportHeight: number;
  saturation?: number;
}

export function scrimStyle(): Record<string, string> {
  return {
    "--background-scrim-top": String(BACKDROP_SCRIM.top),
    "--background-scrim-shell": String(BACKDROP_SCRIM.shell),
    "--background-scrim-left-0": String(BACKDROP_SCRIM.left[0]),
    "--background-scrim-left-1": String(BACKDROP_SCRIM.left[1]),
    "--background-scrim-left-2": String(BACKDROP_SCRIM.left[2]),
  };
}

const LINEAR = Array.from({ length: 256 }, (_, value) => {
  const channel = value / 255;
  return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
});

function linearByte(value: number): number {
  const byte = Math.max(0, Math.min(255, value));
  const low = Math.floor(byte);
  const high = Math.min(255, low + 1);
  return LINEAR[low] + (LINEAR[high] - LINEAR[low]) * (byte - low);
}

function leftAlpha(fraction: number, left: readonly [number, number, number]): number {
  const values = [left[0], left[1], left[2], 0];
  if (fraction >= LEFT_SCRIM_STOPS[3]) return 0;
  for (let index = 1; index < LEFT_SCRIM_STOPS.length; index++) {
    if (fraction <= LEFT_SCRIM_STOPS[index]) {
      const from = LEFT_SCRIM_STOPS[index - 1];
      const t = (fraction - from) / (LEFT_SCRIM_STOPS[index] - from);
      return values[index - 1] + (values[index] - values[index - 1]) * t;
    }
  }
  return 0;
}

function topAlpha(y: number, scrim: BackdropScrim): number {
  if (y <= scrim.shellHeight) return scrim.top + (scrim.shell - scrim.top) * (y / Math.max(1, scrim.shellHeight));
  if (y >= scrim.shellHeight + scrim.fade) return 0;
  return scrim.shell * (1 - (y - scrim.shellHeight) / Math.max(1, scrim.fade));
}

export interface CompositeBackdrop {
  grid: Float32Array;
  /** Mean colour under the top bar (rows above --shell-height), as shown. */
  barColor: [number, number, number];
  /** Panel tint percentage over the measured photo, including its dim layer. */
  panelFrost: number;
}

/**
 * Luminance grid of a cover-fitted viewport image (RGBA, `width × height`)
 * under the dim and the scrim bands, composited in sRGB as CSS paints them.
 * Each cell keeps its brightest sample, so a bright patch is not averaged away.
 */
export function compositeBackdropGrid(
  pixels: ArrayLike<number>, width: number, height: number, scrim: BackdropScrim,
): Float32Array {
  return compositeBackdrop(pixels, width, height, scrim).grid;
}

function saturatedByte(channel: number, luma: number, saturation: number) {
  return Math.max(0, Math.min(255, luma + (channel - luma) * saturation));
}

export function compositeBackdrop(
  pixels: ArrayLike<number>, width: number, height: number, scrim: BackdropScrim,
): CompositeBackdrop {
  const grid = new Float32Array(BACKDROP_GRID_COLUMNS * BACKDROP_GRID_ROWS);
  const bar = [0, 0, 0];
  let barSamples = 0;
  const light = scrim.ink[1] > 127;
  const saturation = scrim.saturation ?? 1;
  let darkest = 255, brightest = 0;
  const [inkR, inkG, inkB] = scrim.ink;
  const dim = Math.max(0, Math.min(1, scrim.dim));
  for (let y = 0; y < height; y++) {
    const fy = (y + 0.5) / height;
    const underBar = fy * scrim.viewportHeight < scrim.shellHeight;
    const top = topAlpha(fy * scrim.viewportHeight, scrim);
    const row = Math.min(BACKDROP_GRID_ROWS - 1, Math.floor(fy * BACKDROP_GRID_ROWS));
    for (let x = 0; x < width; x++) {
      const fx = (x + 0.5) / width;
      const left = leftAlpha(fx, scrim.left);
      const index = (y * width + x) * 4;
      let r = pixels[index];
      let g = pixels[index + 1];
      let b = pixels[index + 2];
      // Bottom to top: the dim, the left band, then the top band.
      for (const alpha of [dim, left, top]) {
        r += (inkR - r) * alpha;
        g += (inkG - g) * alpha;
        b += (inkB - b) * alpha;
      }
      // Use the same samples as the bar. On light sheets protect the darkest
      // patch, on dark sheets the brightest, even when a photo is mostly calm.
      const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
      if (light) {
        darkest = Math.min(darkest, 0.2126 * saturatedByte(r, luma, saturation)
          + 0.7152 * saturatedByte(g, luma, saturation) + 0.0722 * saturatedByte(b, luma, saturation));
      } else {
        brightest = Math.max(brightest, saturatedByte(Math.max(r, g, b), luma, saturation));
      }
      if (underBar) {
        bar[0] += r;
        bar[1] += g;
        bar[2] += b;
        barSamples += 1;
      }
      const luminance = 0.2126 * linearByte(r) + 0.7152 * linearByte(g) + 0.0722 * linearByte(b);
      const cell = row * BACKDROP_GRID_COLUMNS + Math.min(BACKDROP_GRID_COLUMNS - 1, Math.floor(fx * BACKDROP_GRID_COLUMNS));
      if (luminance > grid[cell]) grid[cell] = luminance;
    }
  }
  const samples = Math.max(1, barSamples);
  // At the current tertiary ink steps, keep the light surface at or above 225
  // sRGB and the dark below 40 before the inner sheen. Round towards more
  // tint. A dark or bright outlier can still require the full photo fallback.
  const coverage = light ? (225 - darkest) / Math.max(1, 250 - darkest)
    : (brightest - 40) / Math.max(1, brightest - 16);
  const panelFrost = Math.min(90, Math.max(52, Math.ceil(coverage * 100)));
  return { grid, barColor: [bar[0] / samples, bar[1] / samples, bar[2] / samples], panelFrost };
}

/** The dark glass tint the contrast solver assumes (--surface-panel, dark). */
export const NEUTRAL_DARK_TINT = "#0e1013";

/**
 * A dark glass tint that carries the photo's hue under the bar: the neutral
 * tint's lightness with the photo's hue and a little of its chroma, never
 * brighter than the neutral tint, so the solved contrast still holds.
 */
export function photoBarTint(color: readonly [number, number, number], neutral = NEUTRAL_DARK_TINT): string {
  const photo = toOklch(rgbToHex(Math.round(color[0]), Math.round(color[1]), Math.round(color[2])));
  const base = toOklch(neutral);
  const chroma = Math.min(photo.c * 1.2, 0.06);
  if (chroma < 0.004) return neutral;
  const ceiling = relativeLuminance(neutral);
  let lightness = base.l;
  let tint = fromOklchGamut(lightness, chroma, photo.h);
  for (let step = 0; step < 12 && relativeLuminance(tint) > ceiling; step++) {
    lightness -= 0.004;
    tint = fromOklchGamut(lightness, chroma, photo.h);
  }
  return tint;
}

export function parseInk(value: string): [number, number, number] | null {
  const text = value.trim();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(text);
  if (hex) {
    const digits = hex[1].length === 3 ? [...hex[1]].map(digit => digit + digit).join("") : hex[1];
    return [0, 2, 4].map(offset => Number.parseInt(digits.slice(offset, offset + 2), 16)) as [number, number, number];
  }
  const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/i.exec(text);
  return rgb ? [Number(rgb[1]), Number(rgb[2]), Number(rgb[3])] : null;
}

function pixelsOf(value: string, fallback: number): number {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

/**
 * Measures the shown photo for the background element `host`: the luminance
 * grid for the contrast solver and the colour under the top bar. Returns null
 * where there is no 2D canvas to read (tests) or the photo has no size.
 */
export function measureBackdrop(
  host: HTMLElement, image: HTMLImageElement, blurPx: number, dim: number,
): CompositeBackdrop | null {
  if (typeof OffscreenCanvas === "undefined" || typeof getComputedStyle === "undefined") return null;
  const imageWidth = image.naturalWidth;
  const imageHeight = image.naturalHeight;
  const viewportWidth = window.innerWidth;
  const viewportHeight = window.innerHeight;
  if (!imageWidth || !imageHeight || !viewportWidth || !viewportHeight) return null;
  const style = getComputedStyle(host);
  const ink = parseInk(style.getPropertyValue("--world-ink"));
  if (!ink) return null;
  const width = BACKDROP_GRID_COLUMNS * SUBSAMPLES;
  const height = BACKDROP_GRID_ROWS * SUBSAMPLES;
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return null;
  context.fillStyle = `rgb(${ink.join(",")})`;
  context.fillRect(0, 0, width, height);
  // background-size: cover, centred, then scaled about the centre for the blur.
  const scale = Math.max(viewportWidth / imageWidth, viewportHeight / imageHeight) * (1 + blurPx / 400);
  const drawnWidth = imageWidth * scale;
  const drawnHeight = imageHeight * scale;
  const kx = width / viewportWidth;
  const ky = height / viewportHeight;
  context.imageSmoothingEnabled = true;
  context.imageSmoothingQuality = "high";
  try {
    context.drawImage(
      image,
      ((viewportWidth - drawnWidth) / 2) * kx,
      ((viewportHeight - drawnHeight) / 2) * ky,
      drawnWidth * kx,
      drawnHeight * ky,
    );
    const { data } = context.getImageData(0, 0, width, height);
    return compositeBackdrop(data, width, height, {
      ink,
      dim,
      saturation: pixelsOf(style.getPropertyValue("--glass-saturate"), 1),
      top: BACKDROP_SCRIM.top,
      shell: BACKDROP_SCRIM.shell,
      left: BACKDROP_SCRIM.left,
      shellHeight: pixelsOf(style.getPropertyValue("--shell-height"), 82),
      fade: pixelsOf(style.getPropertyValue("--space-7"), 48),
      viewportHeight,
    });
  } catch {
    return null;
  }
}
