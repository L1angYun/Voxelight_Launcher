// SPDX-License-Identifier: GPL-3.0-only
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
