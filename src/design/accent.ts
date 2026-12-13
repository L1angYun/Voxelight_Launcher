// SPDX-License-Identifier: GPL-3.0-only
//
// The accent scale (DL-03). One chosen colour becomes the six roles the design
// system paints with. Everything is OKLCH: lightness moves, hue stays put (the
// one exception is the yellow rule below) and the gamut mapping lives in
// `color.ts`. The contrast searches are 12-step bisections, not 1% walks.

import {
  clamp,
  contrast,
  DEFAULT_ACCENT,
  fromOklchGamut,
  normalizeHex,
  parseColor,
  rgbToHex,
  shortHueDelta,
  toOklch,
  type Oklch,
} from "./color";

export { DEFAULT_ACCENT, contrast } from "./color";

export interface AccentScale {
  base: string;
  hover: string;
  active: string;
  foreground: string;
  ink: string;
  indicator: string;
}

export type AccentContrastMode = "normal" | "more";

export interface BuildAccentScaleOptions {
  /** `more` is the high-contrast tier: ink 7:1, indicator 4.5:1. */
  contrast?: AccentContrastMode;
  /**
   * The worst composited colour the indicator ring is drawn over (ambient
   * light, optionally with the focus halo on top). The indicator is raised in
   * lightness only when the accent itself cannot hold 3:1 there.
   */
  ambientBackdrop?: string | readonly string[] | null;
}

/** Text on the solid accent gets a small margin over 4.5:1: composited fills
 * (glass, anti-aliasing) render a step lighter than the token, and the Windows
 * blue fallback #0078d4 sits at only 4.53:1 against white. */
export const FILL_TEXT_MINIMUM = 4.6;

// Calibrated against the R9 reading surfaces: E0/E1/E1+ and the composite of
// controls sitting on the E4 overlay (dark) or the light reading plane.
const DARK_SURFACES = ["#07080b", "#0e1013", "#131417", "#232528", "#2f3033"];
const LIGHT_SURFACES = ["#f3f1eb", "#fcfaf6", "#ffffff"];
// At the corrected edge coordinates, the darkest of 576 adjacent medians is
// (223,221.5,215.5). Subtract four per channel and round down to an 8-bit color.
const LIGHT_INDICATOR_COMPOSITE_REFERENCE = "#dbd9d3";

const SEARCH_STEPS = 12;
const NORMAL_INK_TARGET = 4.5;
const NORMAL_INDICATOR_TARGET = 3;
const MORE_INK_TARGET = 7;
const MORE_INDICATOR_TARGET = 4.5;
/** Dark-theme high-contrast worst surface (the overlay); light uses white. */
const MORE_DARK_SURFACE = "#232528";
const MORE_LIGHT_SURFACE = "#ffffff";

interface Search {
  surfaces: readonly string[];
  minimum: number;
  /** +1 raises lightness, -1 lowers it. */
  direction: 1 | -1;
}

/**
 * The one explicit hue rule in the scale: a yellow-green accent that must
 * render darker than L 0.62 looks muddy, so it turns up to 15° towards 62°.
 */
export function scaleHueFor(oklch: Oklch, lightness: number): number {
  if (oklch.h >= 70 && oklch.h <= 110 && lightness < 0.62) {
    return oklch.h + clamp(shortHueDelta(oklch.h, 62), -15, 15);
  }
  return oklch.h;
}

function candidate(oklch: Oklch, lightness: number): string {
  return fromOklchGamut(lightness, oklch.c, scaleHueFor(oklch, lightness));
}

function meets(color: string, surfaces: readonly string[], minimum: number): boolean {
  return surfaces.every((surface) => contrast(color, surface) >= minimum);
}

/**
 * Move lightness the shortest distance that satisfies every surface, or snap
 * to the theme endpoint (white/black) when even that cannot.
 */
function nearestReadable(base: Oklch, search: Search): string {
  // The chosen colour itself is never hue-shifted; the yellow rule only applies
  // once a role has to be rendered darker than L 0.62.
  const asIs = fromOklchGamut(base.l, base.c, base.h);
  if (meets(asIs, search.surfaces, search.minimum)) return asIs;
  const endpoint = search.direction > 0 ? 1 : 0;
  if (!meets(candidate(base, endpoint), search.surfaces, search.minimum)) {
    return search.direction > 0 ? "#ffffff" : "#000000";
  }
  let failing = base.l;
  let passing = endpoint;
  for (let step = 0; step < SEARCH_STEPS; step++) {
    const middle = (failing + passing) / 2;
    if (meets(candidate(base, middle), search.surfaces, search.minimum)) passing = middle;
    else failing = middle;
  }
  return candidate(base, passing);
}

function backdropList(value: BuildAccentScaleOptions["ambientBackdrop"]): string[] {
  if (!value) return [];
  const values = typeof value === "string" ? [value] : value;
  return values.filter((entry): entry is string => typeof entry === "string" && entry.trim().length > 0);
}

export function buildAccentScale(
  color: string,
  theme: "dark" | "light",
  options: BuildAccentScaleOptions = {},
): AccentScale {
  const base = normalizeHex(color);
  const oklch = toOklch(base);
  const more = options.contrast === "more";
  const dark = theme === "dark";
  const backdrop = backdropList(options.ambientBackdrop);

  // Pick the foreground from the user's exact colour first; only then guard the
  // fills, so ink and indicator stay derived from the original chroma.
  const foreground = contrast("#101418", base) >= contrast("#ffffff", base) ? "#101418" : "#ffffff";
  const fillSearch: Search = {
    surfaces: [foreground],
    minimum: FILL_TEXT_MINIMUM,
    direction: foreground === "#ffffff" ? -1 : 1,
  };
  const hoverOklch = { ...oklch, l: clamp(oklch.l + (dark ? 0.06 : -0.04)) };
  const activeOklch = { ...oklch, l: clamp(oklch.l + (dark ? -0.06 : -0.1)) };
  const fill = nearestReadable(oklch, fillSearch);
  const hover = nearestReadable(hoverOklch, fillSearch);
  const active = nearestReadable(activeOklch, fillSearch);

  const inkSurfaces = dark
    ? more
      ? [...DARK_SURFACES, MORE_DARK_SURFACE]
      : DARK_SURFACES
    : more
      ? [...LIGHT_SURFACES, MORE_LIGHT_SURFACE]
      : LIGHT_SURFACES;
  const ink = nearestReadable(oklch, {
    surfaces: inkSurfaces,
    minimum: more ? MORE_INK_TARGET : NORMAL_INK_TARGET,
    direction: dark ? 1 : -1,
  });

  // The ring is drawn outside the control, so it is checked against the reading
  // surfaces, the light-theme edge median and the ambient backdrop the layer
  // measured. It only moves when one of them cannot hold the target.
  const indicatorSurfaces = dark
    ? [...DARK_SURFACES, ...backdrop]
    : [...LIGHT_SURFACES, LIGHT_INDICATOR_COMPOSITE_REFERENCE, ...(more ? [MORE_LIGHT_SURFACE] : []), ...backdrop];
  const indicator = nearestReadable(oklch, {
    surfaces: indicatorSurfaces,
    minimum: more ? MORE_INDICATOR_TARGET : NORMAL_INDICATOR_TARGET,
    direction: dark ? 1 : -1,
  });

  return { base: fill, hover, active, foreground, ink, indicator };
}

/** The darkest ground under the launch capsule, and the tone of its pressed fill. */
const CAPSULE_GROUND = "#07080b";
const CAPSULE_PRESSED = 0.97;

/**
 * How much of the accent the launch capsule's glass carries, in percent, at its
 * top and bottom. The dark dock shows through and darkens the fill: that helps a
 * white label, while a dark one needs more of the accent to stay readable.
 */
export function capsuleAccentShares(scale: AccentScale | undefined, theme: "dark" | "light"): [number, number] {
  if (theme === "light") return [80, 92];
  let top = 58;
  if (scale && scale.foreground !== "#ffffff") {
    const accent = parseColor(scale.base);
    const ground = parseColor(CAPSULE_GROUND);
    const pressed = (share: number) => {
      const mix = (over: number, under: number) => CAPSULE_PRESSED * (under + (over - under) * share / 100);
      return rgbToHex(mix(accent.r, ground.r), mix(accent.g, ground.g), mix(accent.b, ground.b));
    };
    while (top < 100 && contrast(scale.foreground, pressed(top)) < FILL_TEXT_MINIMUM) top += 2;
  }
  return [top, Math.max(74, Math.min(100, top + 8))];
}
