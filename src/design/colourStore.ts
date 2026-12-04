// SPDX-License-Identifier: GPL-3.0-only
//
// One colour event (DL-03). The AppearanceProvider is the single writer: it
// publishes the six-role accent scale, the ambient field, the theme and the
// reading variant. Canvas painters, the world palette and (later packages) the
// lattice, glass and world scene read this store instead of parsing
// `getComputedStyle(...).getPropertyValue("--accent")` every frame.
//
// The store also owns the 450 ms mixer. Every consumer samples the same blend
// clock, so the button fill, the focus ring, the ambient fields and the world
// palette land on the same frame. Interpolation is OKLCH with the short hue
// arc: a red-to-green accent change never passes through grey.

import { useSyncExternalStore } from "react";
import { buildAccentScale, type AccentContrastMode, type AccentScale } from "./accent";
import { deriveAmbientPalette, deriveReadingPalette } from "./ambient";
import type { AmbientPalette } from "./ambientPresets";
import { DEFAULT_ACCENT, mixOklch, normalizeHex } from "./color";

export type ColourTheme = "dark" | "light";
export const COLOUR_BLEND_MS = 450;
/** Forced colours resolve to the system palette, not to the chosen accent. */
const FORCED_SCALE: AccentScale = {
  base: "Highlight",
  hover: "Highlight",
  active: "Highlight",
  foreground: "CanvasText",
  ink: "CanvasText",
  indicator: "Highlight",
};
const FORCED_PALETTE: AmbientPalette = ["Canvas", "Canvas", "Canvas", "Canvas"];

export interface ColourSnapshot {
  readonly scale: AccentScale;
  readonly ambientPalette: AmbientPalette;
  readonly readingPalette: AmbientPalette;
  readonly theme: ColourTheme;
  readonly forcedColors: boolean;
  readonly contrast: AccentContrastMode;
  /** The worst composited ambient colour the focus ring sits on. */
  readonly ambientBackdrop: string | null;
  readonly blendStartedAt: number;
  /** False until the AppearanceProvider has published; the layer's prop is a fallback. */
  readonly published: boolean;
  readonly revision: number;
}

export interface ColourSample {
  readonly scale: AccentScale;
  readonly ambientPalette: AmbientPalette;
  readonly readingPalette: AmbientPalette;
  readonly theme: ColourTheme;
  readonly forcedColors: boolean;
  /** 0..1 through the 450 ms transition; 1 when settled. */
  readonly mix: number;
}

const INITIAL_PALETTE = deriveAmbientPalette(DEFAULT_ACCENT, "dark");

let snapshot: ColourSnapshot = {
  scale: buildAccentScale(DEFAULT_ACCENT, "dark"),
  ambientPalette: INITIAL_PALETTE,
  readingPalette: deriveReadingPalette(INITIAL_PALETTE, "dark"),
  theme: "dark",
  forcedColors: false,
  contrast: "normal",
  ambientBackdrop: null,
  blendStartedAt: 0,
  published: false,
  revision: 0,
};

let blendFrom: {
  scale: AccentScale;
  ambientPalette: AmbientPalette;
  readingPalette: AmbientPalette;
} | null = null;

const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of [...listeners]) listener();
}

export function subscribeColourState(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getColourSnapshot(): ColourSnapshot {
  return snapshot;
}

function resolveForced(forcedColors: boolean, scale: AccentScale, ambientPalette: AmbientPalette): {
  scale: AccentScale;
  ambientPalette: AmbientPalette;
} {
  if (!forcedColors) return { scale, ambientPalette };
  return { scale: FORCED_SCALE, ambientPalette: FORCED_PALETTE };
}

export interface PublishColourOptions {
  scale: AccentScale;
  ambientPalette: AmbientPalette;
  readingPalette?: AmbientPalette | null;
  theme: ColourTheme;
  forcedColors?: boolean;
  contrast?: AccentContrastMode;
  ambientBackdrop?: string | null;
  now?: number;
}

/**
 * Publish the resolved appearance. A same-theme repaint starts the 450 ms
 * OKLCH mix; a theme flip, a forced-colours change or the first publish snaps.
 */
export function publishColourState(options: PublishColourOptions): void {
  const now = typeof options.now === "number" ? options.now : performance.now();
  const forcedColors = Boolean(options.forcedColors);
  const resolved = resolveForced(forcedColors, options.scale, options.ambientPalette);
  const readingPalette = forcedColors
    ? resolved.ambientPalette
    : options.readingPalette ?? deriveReadingPalette(resolved.ambientPalette, options.theme);
  const previous = snapshot;
  const changed = !previous.published
    || previous.theme !== options.theme
    || previous.forcedColors !== forcedColors
    || previous.scale.base !== resolved.scale.base
    || previous.scale.ink !== resolved.scale.ink
    || previous.scale.indicator !== resolved.scale.indicator
    || previous.ambientPalette.join("|") !== resolved.ambientPalette.join("|");
  if (!changed) {
    snapshot = {
      ...previous,
      ambientBackdrop: options.ambientBackdrop ?? previous.ambientBackdrop,
      contrast: options.contrast ?? previous.contrast,
    };
    return;
  }
  const canBlend = previous.published && previous.theme === options.theme && !forcedColors && !previous.forcedColors;
  const displayed = canBlend ? sampleAt(now) : null;
  blendFrom = canBlend
    ? {
      scale: displayed?.scale ?? previous.scale,
      ambientPalette: displayed?.ambientPalette ?? previous.ambientPalette,
      readingPalette: displayed?.readingPalette ?? previous.readingPalette,
    }
    : null;
  snapshot = {
    scale: resolved.scale,
    ambientPalette: resolved.ambientPalette,
    readingPalette,
    theme: options.theme,
    forcedColors,
    contrast: options.contrast ?? previous.contrast,
    ambientBackdrop: options.ambientBackdrop ?? previous.ambientBackdrop,
    blendStartedAt: canBlend ? now : 0,
    published: true,
    revision: previous.revision + 1,
  };
  emit();
}

/**
 * The ambient layer measures the brightest composited field (with the focus
 * halo on top, because that is what the ring is painted over) and writes it
 * here. The provider includes it in the next scale, so the indicator is only
 * raised when the backdrop actually needs it.
 */
export function setAmbientBackdrop(color: string | null): void {
  const next = color ? normalizeHex(color) : null;
  if (snapshot.ambientBackdrop === next) return;
  snapshot = { ...snapshot, ambientBackdrop: next, revision: snapshot.revision + 1 };
  emit();
}

function mixScale(from: AccentScale, to: AccentScale, t: number): AccentScale {
  if (t <= 0) return from;
  if (t >= 1) return to;
  return {
    base: mixOklch(from.base, to.base, t),
    hover: mixOklch(from.hover, to.hover, t),
    active: mixOklch(from.active, to.active, t),
    foreground: mixOklch(from.foreground, to.foreground, t),
    ink: mixOklch(from.ink, to.ink, t),
    indicator: mixOklch(from.indicator, to.indicator, t),
  };
}

function mixPalette(from: AmbientPalette, to: AmbientPalette, t: number): AmbientPalette {
  if (t <= 0) return from;
  if (t >= 1) return to;
  return [
    mixOklch(from[0], to[0], t),
    mixOklch(from[1], to[1], t),
    mixOklch(from[2], to[2], t),
    mixOklch(from[3], to[3], t),
  ];
}

function sampleAt(now: number): ColourSample {
  const base: Omit<ColourSample, "scale" | "ambientPalette" | "readingPalette" | "mix"> = {
    theme: snapshot.theme,
    forcedColors: snapshot.forcedColors,
  };
  if (!blendFrom) {
    return {
      ...base,
      scale: snapshot.scale,
      ambientPalette: snapshot.ambientPalette,
      readingPalette: snapshot.readingPalette,
      mix: 1,
    };
  }
  const elapsed = Math.max(0, now - snapshot.blendStartedAt);
  const t = Math.min(1, elapsed / COLOUR_BLEND_MS);
  if (t >= 1) {
    blendFrom = null;
    return {
      ...base,
      scale: snapshot.scale,
      ambientPalette: snapshot.ambientPalette,
      readingPalette: snapshot.readingPalette,
      mix: 1,
    };
  }
  const from = blendFrom;
  return {
    ...base,
    scale: mixScale(from.scale, snapshot.scale, t),
    ambientPalette: mixPalette(from.ambientPalette, snapshot.ambientPalette, t),
    readingPalette: mixPalette(from.readingPalette, snapshot.readingPalette, t),
    mix: t,
  };
}

/** The one blend clock every canvas painter samples. */
export function getColourSample(nowMs: number = typeof performance !== "undefined" ? performance.now() : 0): ColourSample {
  return sampleAt(nowMs);
}

/** Test helper: restore the pre-provider state without touching listeners. */
export function resetColourStoreForTests(): void {
  snapshot = {
    scale: buildAccentScale(DEFAULT_ACCENT, "dark"),
    ambientPalette: INITIAL_PALETTE,
    readingPalette: deriveReadingPalette(INITIAL_PALETTE, "dark"),
    theme: "dark",
    forcedColors: false,
    contrast: "normal",
    ambientBackdrop: null,
    blendStartedAt: 0,
    published: false,
    revision: 0,
  };
  blendFrom = null;
  emit();
}

/** React binding for components that paint from the store. */
export function useColourSnapshot(): ColourSnapshot {
  return useSyncExternalStore(subscribeColourState, getColourSnapshot, getColourSnapshot);
}
