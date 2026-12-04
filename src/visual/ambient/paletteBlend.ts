import type { AmbientPalette } from "../../design/ambientPresets";

export const AMBIENT_PALETTE_BLEND_MS = 240;

function clampUnit(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

export function parseHexRgb(hex: string): readonly [number, number, number] {
  const clean = /^#[0-9a-f]{6}$/i.test(hex.trim()) ? hex.trim() : "#0078d4";
  return [
    Number.parseInt(clean.slice(1, 3), 16),
    Number.parseInt(clean.slice(3, 5), 16),
    Number.parseInt(clean.slice(5, 7), 16),
  ];
}

export function blendHex(fromHex: string, toHex: string, t: number): string {
  const a = parseHexRgb(fromHex);
  const b = parseHexRgb(toHex);
  const channel = (i: number) =>
    Math.round(clampUnit(a[i] + (b[i] - a[i]) * t, 0, 255))
      .toString(16)
      .padStart(2, "0");
  return `#${channel(0)}${channel(1)}${channel(2)}`;
}

export function blendAmbientPalette(from: AmbientPalette, to: AmbientPalette, t: number): AmbientPalette {
  return [
    blendHex(from[0], to[0], t),
    blendHex(from[1], to[1], t),
    blendHex(from[2], to[2], t),
    blendHex(from[3], to[3], t),
  ];
}

export interface AmbientPaletteBlender {
  transitionTo: (next: AmbientPalette, nowMs: number, currentFallback: AmbientPalette) => void;
  snap: () => void;
  sample: (nowMs: number, target: AmbientPalette) => AmbientPaletteSample;
}

interface AmbientPaletteSample {
  palette: AmbientPalette;
  from: AmbientPalette | null;
  mix: number;
}

/** Tracks cross-frame RGB palette interpolation for same-theme ambient transitions. */
export function createAmbientPaletteBlender(durationMs = AMBIENT_PALETTE_BLEND_MS): AmbientPaletteBlender {
  let fromPalette: AmbientPalette | null = null;
  let toPalette: AmbientPalette | null = null;
  let startMs: number | null = null;

  const snap = () => {
    fromPalette = null;
    toPalette = null;
    startMs = null;
  };

  const sample = (nowMs: number, target: AmbientPalette): AmbientPaletteSample => {
    if (!fromPalette || !toPalette || startMs === null) {
      return { palette: target, from: null, mix: 1 };
    }
    const elapsed = Math.max(0, nowMs - startMs);
    const t = clampUnit(elapsed / durationMs, 0, 1);
    if (t >= 1) {
      snap();
      return { palette: target, from: null, mix: 1 };
    }
    return { palette: blendAmbientPalette(fromPalette, toPalette, t), from: fromPalette, mix: t };
  };

  return {
    transitionTo(next, nowMs, currentFallback) {
      fromPalette = sample(nowMs, currentFallback).palette;
      toPalette = next;
      startMs = nowMs;
    },
    snap,
    sample,
  };
}
