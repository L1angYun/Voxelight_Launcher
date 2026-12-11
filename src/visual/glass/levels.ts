import type { GlassDeprecatedVariant, GlassFilterTier, GlassLevelName, GlassVariant } from "./types";

export interface GlassLevelSpec {
  readonly name: GlassLevelName;
  readonly elevation: "E2" | "E3" | "E4" | "E4+";
  readonly tint: {
    readonly dark: readonly [number, number];
    readonly light: readonly [number, number];
  };
  readonly contrastCap: number;
  readonly blur: string;
  readonly shadow: string;
  readonly radius: string;
  readonly radiusFallbackPx: number;
  readonly padding: string | null;
  readonly edgeWidthPx: number;
  readonly dispersion: number;
  readonly filterTier: GlassFilterTier;
  readonly isControl: boolean;
}

/** Small lenses (<= 40,000 CSS px^2) keep the 3-channel RGB dispersion chain. */
export const SMALL_LENS_MAX_AREA_PX2 = 40000;

/**
 * Base lens material. scripts/generate-glass-levels.mjs writes refraction,
 * frost and dispersion into glass.css as --vx-lens-*; the curvature maps read
 * the same object, so CSS and the maps never drift apart.
 */
export const lensMaterial = {
  refraction: 0.9,
  frost: 0.24,
  dispersion: 1.15,
  elasticity: 0.7,
} as const;

/**
 * The top bar lens refracts the destination labels under it while it is
 * pressed, dragged or travelling: the middle magnifies, a rim band half the
 * lens edge width squeezes, and the lens's own frost softens what it bends.
 * At rest the strength is 0 and the labels render exactly as without the lens.
 */
export const labelLensMagnification = 1.14;

/** The lens frost is a blur of frost × this many CSS px (lens.blur below). */
export const LENS_FROST_BLUR_PX = 1.875;

export const lens: GlassLevelSpec = {
  name: "lens",
  elevation: "E2",
  tint: {
    dark: [0.18, 0.28],
    light: [0.20, 0.30],
  },
  contrastCap: 0.72,
  blur: "calc(var(--vx-lens-frost) * 1.875px)",
  shadow: "none",
  radius: "var(--radius-pill)",
  radiusFallbackPx: 999,
  padding: null,
  edgeWidthPx: 20,
  dispersion: 1.15,
  filterTier: "rgb",
  isControl: true,
};

export const bar: GlassLevelSpec = {
  name: "bar",
  elevation: "E3",
  tint: {
    dark: [0.30, 0.55],
    light: [0.40, 0.62],
  },
  contrastCap: 0.72,
  blur: "var(--glass-blur-bar)",
  shadow: "var(--shadow-3)",
  radius: "var(--radius-md)",
  radiusFallbackPx: 12,
  padding: null,
  edgeWidthPx: 20,
  dispersion: 0,
  filterTier: "none",
  isControl: false,
};

export const menu: GlassLevelSpec = {
  name: "menu",
  elevation: "E4",
  tint: {
    dark: [0.48, 0.68],
    light: [0.50, 0.70],
  },
  contrastCap: 0.85,
  blur: "var(--glass-blur-frosted)",
  shadow: "var(--shadow-4)",
  radius: "var(--radius-lg)",
  radiusFallbackPx: 16,
  padding: "var(--space-2)",
  edgeWidthPx: 28,
  dispersion: 0,
  filterTier: "single",
  isControl: false,
};

export const sheet: GlassLevelSpec = {
  name: "sheet",
  elevation: "E4+",
  tint: {
    dark: [0.56, 0.78],
    light: [0.58, 0.80],
  },
  contrastCap: 0.88,
  blur: "var(--glass-blur-frosted)",
  shadow: "var(--shadow-5)",
  radius: "var(--radius-lg)",
  radiusFallbackPx: 16,
  padding: null,
  edgeWidthPx: 28,
  dispersion: 0,
  filterTier: "single",
  isControl: false,
};

export const GLASS_LEVELS: Readonly<Record<GlassLevelName, GlassLevelSpec>> = {
  lens,
  bar,
  menu,
  sheet,
};

/** Deprecated legacy variant aliases kept for one release cycle. */
export const DEPRECATED_VARIANT_ALIASES: Readonly<Record<GlassDeprecatedVariant, GlassLevelName>> = {
  control: "lens",
  nav: "lens",
  toast: "bar",
  dialog: "menu",
};

export function resolveGlassLevelName(variant: GlassVariant): GlassLevelName {
  if (variant in GLASS_LEVELS) return variant as GlassLevelName;
  return DEPRECATED_VARIANT_ALIASES[variant as GlassDeprecatedVariant];
}

export function resolveGlassLevel(variant: GlassVariant): GlassLevelSpec {
  return GLASS_LEVELS[resolveGlassLevelName(variant)];
}
