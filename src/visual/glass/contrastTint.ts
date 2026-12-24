import { contrast } from "../../design/accent";
import { clamp as clampUnit, normalizeHex } from "../../design/color";
import { getAmbientBusyness } from "../ambient/ambientController";
import type { GlassLevelSpec } from "./levels";
import type { GlassRect } from "./types";

export const GLASS_CONTRAST_MINIMUM = 4.5;
export const LENS_BUSY_BLUR_PX = "3px";
export const LENS_BUSY_TINT_THRESHOLD = 0.45;

export interface BackdropLuminanceRange {
  minLuminance: number;
  maxLuminance: number;
  worstDarkHex?: string;
  worstLightHex?: string;
  customBackgroundActive?: boolean;
  calm?: boolean;
}

export type BackdropLuminanceProvider = (rect: GlassRect) => BackdropLuminanceRange | null;

let backdropProvider: BackdropLuminanceProvider | null = null;

/**
 * The app registers the colour pipeline's getBackdropLuminanceRange here (AppProviders).
 */
export function setBackdropLuminanceProvider(provider: BackdropLuminanceProvider | null): void {
  backdropProvider = provider;
}

export function getBackdropLuminanceProvider(): BackdropLuminanceProvider | null {
  return backdropProvider;
}

function srgbChannelFromLuminance(targetLuminance: number): string {
  const lum = clampUnit(targetLuminance);
  const srgb = lum <= 0.0031308 ? lum * 12.92 : 1.055 * lum ** (1 / 2.4) - 0.055;
  const byte = Math.round(clampUnit(srgb) * 255)
    .toString(16)
    .padStart(2, "0");
  return `#${byte}${byte}${byte}`;
}

/** What the browser paints: it lays a translucent layer over its backdrop in
 *  plain sRGB. A perceptual mix came out darker than the screen under dark
 *  glass, so text over a bright photo was solved to 4.5:1 and shown below 4:1. */
function mixHexOverBackdrop(backdropHex: string, tintHex: string, alpha: number): string {
  const a = clampUnit(alpha);
  const under = normalizeHex(backdropHex);
  const over = normalizeHex(tintHex);
  return `#${[1, 3, 5].map((at) => {
    const low = Number.parseInt(under.slice(at, at + 2), 16);
    const high = Number.parseInt(over.slice(at, at + 2), 16);
    return Math.round(low + (high - low) * a).toString(16).padStart(2, "0");
  }).join("")}`;
}

function solveMinimalAlpha(
  textHex: string,
  tintHex: string,
  worstBackdropHex: string,
  baseAlpha: number,
  capAlpha: number,
): number {
  const lowColor = mixHexOverBackdrop(worstBackdropHex, tintHex, baseAlpha);
  if (contrast(textHex, lowColor) >= GLASS_CONTRAST_MINIMUM) {
    return baseAlpha;
  }
  const highColor = mixHexOverBackdrop(worstBackdropHex, tintHex, capAlpha);
  if (contrast(textHex, highColor) < GLASS_CONTRAST_MINIMUM) {
    return capAlpha;
  }
  let lo = baseAlpha;
  let hi = capAlpha;
  for (let i = 0; i < 16; i += 1) {
    const mid = (lo + hi) * 0.5;
    const mixed = mixHexOverBackdrop(worstBackdropHex, tintHex, mid);
    if (contrast(textHex, mixed) >= GLASS_CONTRAST_MINIMUM) {
      hi = mid;
    } else {
      lo = mid;
    }
  }
  return hi;
}

export interface SolveSurfaceTintInput {
  level: GlassLevelSpec;
  theme: "dark" | "light";
  rect: GlassRect;
  tintHex?: string;
  textHex?: string;
  customBackgroundActive?: boolean;
  provider?: BackdropLuminanceProvider | null;
  /** The surface paints `--vx-glass-tint × tintScale` (the top bar's light
   *  material is 0.72). The solver works on the painted alpha and returns
   *  the value to write, so the contrast floor holds after the scale. */
  tintScale?: number;
}

export interface SolvedSurfaceTint {
  alpha: number;
  blurOverride: string | null;
  usedProvider: boolean;
}

// --surface-panel, and --surface-overlay for the menus and sheets painted with it.
const DEFAULT_TINT = { dark: "#0e1013", light: "#ffffff" } as const;
const OVERLAY_TINT = { dark: "#22252b", light: "#ffffff" } as const;
// MENU_TINT "dense" (app/lookMaterial): menus and popovers start here instead
// of their level's clearest tint. Read from the root at solve time so an A/B
// can switch it without a rebuild.
const DENSE_MENU_BASE = { dark: 0.66, light: 0.68 } as const;
function denseMenus(): boolean {
  return typeof document !== "undefined" && document.documentElement.dataset.menuTint === "dense";
}
// LIGHT_SCRIM "ink" darkens what a light sheet refracts. Starting denser keeps
// the sheet light, and its controls at 3:1 with their keyboard focus ring.
const INK_SCRIM_SHEET_BASE = 0.68;
function startingTint(level: GlassLevelSpec, theme: "dark" | "light"): number {
  const clear = level.tint[theme][0];
  if (level.name === "menu" && denseMenus()) return Math.max(clear, DENSE_MENU_BASE[theme]);
  if (level.name === "sheet" && theme === "light"
    && typeof document !== "undefined" && document.documentElement.dataset.lightScrim === "ink")
    return Math.max(clear, INK_SCRIM_SHEET_BASE);
  return clear;
}
const DEFAULT_PRIMARY_TEXT = { dark: "#efede9", light: "#202328" } as const;
// The bar, menus and sheets also carry secondary text, the weaker of the two.
const DEFAULT_SECONDARY_TEXT = { dark: "#b6b4b0", light: "#484c52" } as const;

export function hasVisibleCustomBackground(): boolean {
  return (
    typeof document !== "undefined" &&
    Boolean(document.querySelector('.vx-app-background[data-visible="true"]'))
  );
}

export function solveSurfaceTint({
  level,
  theme,
  rect,
  tintHex,
  textHex,
  customBackgroundActive,
  provider = backdropProvider,
  tintScale = 1,
}: SolveSurfaceTintInput): SolvedSurfaceTint {
  const scale = Number.isFinite(tintScale) ? Math.min(1, Math.max(0.05, tintScale)) : 1;
  const levelMax = level.tint[theme][1];
  const levelBase = startingTint(level, theme);
  // Painted alphas: the calm look scales with the material; the cap does not.
  const baseAlpha = levelBase * scale;
  const maxAlpha = levelMax * scale;
  const capAlpha = Math.max(levelMax, level.contrastCap);
  const overlay = level.name === "menu" || level.name === "sheet";
  const resolvedTint = normalizeHex(tintHex ?? (overlay ? OVERLAY_TINT : DEFAULT_TINT)[theme]);
  const resolvedText = normalizeHex(
    textHex ?? (level.name === "bar" || overlay ? DEFAULT_SECONDARY_TEXT : DEFAULT_PRIMARY_TEXT)[theme],
  );
  const domCustomBg =
    customBackgroundActive === undefined ? hasVisibleCustomBackground() : false;
  const range = provider?.(rect) ?? null;
  const customBg = Boolean(customBackgroundActive || range?.customBackgroundActive || domCustomBg);

  let alpha = baseAlpha;
  let usedProvider = false;

  if (range) {
    usedProvider = true;
    if (!range.calm || customBg) {
      const darkCandidate = normalizeHex(
        range.worstDarkHex ?? srgbChannelFromLuminance(range.minLuminance),
      );
      const lightCandidate = normalizeHex(
        range.worstLightHex ?? srgbChannelFromLuminance(range.maxLuminance),
      );
      const alphaForDark = solveMinimalAlpha(
        resolvedText,
        resolvedTint,
        darkCandidate,
        baseAlpha,
        capAlpha,
      );
      const alphaForLight = solveMinimalAlpha(
        resolvedText,
        resolvedTint,
        lightCandidate,
        baseAlpha,
        capAlpha,
      );
      alpha = Math.max(alphaForDark, alphaForLight);
    }
  } else {
    // Fallback when no backdrop source is registered (tests, or before the app mounts):
    // use current fixed tint ranges scaled by ambient busyness, and solve
    // conservatively against full-range custom backgrounds so >= 4.5:1 holds.
    const busy = getAmbientBusyness({
      left: rect.x,
      top: rect.y,
      width: rect.width,
      height: rect.height,
    });
    alpha = baseAlpha + (maxAlpha - baseAlpha) * busy;
    if (customBg) {
      const worstBg = theme === "dark" ? "#ffffff" : "#000000";
      alpha = Math.max(
        alpha,
        solveMinimalAlpha(resolvedText, resolvedTint, worstBg, baseAlpha, capAlpha),
      );
    }
  }

  alpha = Math.max(baseAlpha, Math.min(capAlpha, alpha));
  const blurOverride =
    level.name === "lens" && (customBg || alpha > LENS_BUSY_TINT_THRESHOLD)
      ? LENS_BUSY_BLUR_PX
      : null;

  return { alpha: alpha / scale, blurOverride, usedProvider };
}
