// SPDX-License-Identifier: GPL-3.0-only
import { parseColor, type Rgba } from "../../design/color";
import { getColourSample, type ColourSample } from "../../design/colourStore";
import type { RGB, WorldPalette } from "./types";

export const WORLD_PALETTE_BLEND_SECONDS = 0.24;

function mixRgb(a: RGB, b: RGB, t: number): RGB {
  return [
    a[0] + (b[0] - a[0]) * t,
    a[1] + (b[1] - a[1]) * t,
    a[2] + (b[2] - a[2]) * t,
  ];
}

export interface WorldPaletteBlender {
  setTarget: (next: WorldPalette, canBlend: boolean) => void;
  advance: (dtSec: number, animated: boolean) => WorldPalette;
  snap: (target: WorldPalette) => WorldPalette;
  current: () => WorldPalette;
}

/** Manages cross-frame same-theme WebGL2 world palette interpolation. */
export function createWorldPaletteBlender(
  initial: WorldPalette,
  defaultWarm: RGB,
  defaultCold: RGB,
  durationSec = WORLD_PALETTE_BLEND_SECONDS,
): WorldPaletteBlender {
  let target: WorldPalette = initial;
  let rendered: WorldPalette = initial;
  let from: WorldPalette | null = null;
  let progress = 1;

  const snap = (next: WorldPalette): WorldPalette => {
    target = next;
    from = null;
    progress = 1;
    rendered = next;
    return rendered;
  };

  return {
    setTarget(next, canBlend) {
      if (canBlend && next.light === target.light) {
        from = rendered;
        progress = 0;
        target = next;
      } else {
        snap(next);
      }
    },
    advance(dtSec, animated) {
      if (!from || !animated || dtSec <= 0) {
        return snap(target);
      }
      progress = Math.min(1, progress + dtSec / durationSec);
      if (progress >= 1) {
        return snap(target);
      }
      rendered = {
        ink: mixRgb(from.ink, target.ink, progress),
        point: mixRgb(from.point, target.point, progress),
        accent: mixRgb(from.accent, target.accent, progress),
        haze: mixRgb(from.haze, target.haze, progress),
        ambient: mixRgb(from.ambient ?? from.haze, target.ambient ?? target.haze, progress),
        warm: mixRgb(from.warm ?? defaultWarm, target.warm ?? defaultWarm, progress),
        cold: mixRgb(from.cold ?? defaultCold, target.cold ?? defaultCold, progress),
        light: target.light,
      };
      return rendered;
    },
    snap,
    current() {
      return rendered;
    },
  };
}

function rgb01(color: string): RGB {
  const { r, g, b }: Rgba = parseColor(color);
  return [r / 255, g / 255, b / 255];
}

/** The theme's non-ambient world colours, supplied by the world scene once. */
export interface WorldTokens {
  ink: RGB;
  point: RGB;
  warm: RGB;
  cold: RGB;
}

/** The dark theme's haze band; the light theme uses the paper ink. */
const DARK_HAZE: RGB = [0.25, 0.27, 0.32];

/**
 * DL-10 switches the world palette from computed CSS to this store sample.
 * It reads the same 450 ms OKLCH mix as the buttons, the ambient canvas and
 * the glass rim, so a theme or accent change lands everywhere on one frame.
 */
export function worldPaletteFromColourSample(
  sample: ColourSample,
  tokens: WorldTokens,
): WorldPalette {
  const light = sample.theme === "light";
  return {
    light,
    ink: tokens.ink,
    point: tokens.point,
    accent: rgb01(sample.scale.base),
    haze: light ? tokens.ink : DARK_HAZE,
    ambient: rgb01(sample.ambientPalette[0]),
    warm: tokens.warm,
    cold: tokens.cold,
  };
}

/** Convenience for the world scene: sample the store at `nowMs`. */
export function readWorldPaletteFromStore(
  tokens: WorldTokens,
  nowMs?: number,
): WorldPalette {
  return worldPaletteFromColourSample(getColourSample(nowMs), tokens);
}
