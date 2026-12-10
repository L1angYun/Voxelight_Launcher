import { resolveAmbientPalette } from "../../design/ambient";
import { fromOklchGamut as oklchToGamutHex, toOklch as hexToOklch } from "../../design/color";
import {
  ANCHORS,
  LIGHT_ANCHORS,
  getActiveAmbientController,
  getAmbientDominantColor,
} from "../ambient/ambientController";
import type { GlassRect } from "./types";

export const RIM_COUPLING_INTERVAL_MS = 2000;

export interface AmbientFieldSample {
  color: string;
  weight: number;
}

function parseColorToHex(color: string): string | null {
  const trimmed = color.trim();
  const hexMatch = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(trimmed);
  if (hexMatch) {
    if (hexMatch[1].length === 6) return `#${hexMatch[1].toLowerCase()}`;
    return `#${hexMatch[1][0]}${hexMatch[1][0]}${hexMatch[1][1]}${hexMatch[1][1]}${hexMatch[1][2]}${hexMatch[1][2]}`.toLowerCase();
  }
  const rgbMatch = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[,\s/]+([\d.]+))?/i.exec(trimmed);
  if (rgbMatch) {
    if (rgbMatch[4] !== undefined && Number(rgbMatch[4]) <= 0) return null;
    const toByte = (v: string) =>
      Math.round(Math.min(255, Math.max(0, Number(v))))
        .toString(16)
        .padStart(2, "0");
    return `#${toByte(rgbMatch[1])}${toByte(rgbMatch[2])}${toByte(rgbMatch[3])}`;
  }
  const oklchMatch = /^oklch\(\s*([\d.]+%?)\s+([\d.]+)\s+([\d.]+)(?:deg)?/i.exec(trimmed);
  if (oklchMatch) {
    const rawL = oklchMatch[1];
    const l = rawL.endsWith("%") ? Number.parseFloat(rawL) / 100 : Number.parseFloat(rawL);
    const c = Number.parseFloat(oklchMatch[2]);
    const h = Number.parseFloat(oklchMatch[3]);
    if (Number.isFinite(l) && Number.isFinite(c) && Number.isFinite(h)) {
      return oklchToGamutHex(l, c, h);
    }
  }
  return null;
}

function resolveWeightedOklch(
  ambient: string | readonly AmbientFieldSample[] | null,
): { hue: number; strongestChroma: number } | null {
  if (!ambient) return null;
  const samples: readonly AmbientFieldSample[] =
    typeof ambient === "string" ? [{ color: ambient, weight: 1 }] : ambient;
  if (samples.length === 0) return null;

  let strongestWeight = -1;
  let strongestChroma = 0;
  let strongestHue = 0;
  let sumCos = 0;
  let sumSin = 0;
  let validCount = 0;

  for (const sample of samples) {
    if (!(sample.weight > 0)) continue;
    const hex = parseColorToHex(sample.color);
    if (!hex) continue;
    const oklch = hexToOklch(hex);
    validCount += 1;
    if (sample.weight > strongestWeight) {
      strongestWeight = sample.weight;
      strongestChroma = oklch.c;
      strongestHue = oklch.h;
    }
    const rad = (oklch.h * Math.PI) / 180;
    const chromaWeight = sample.weight * Math.max(0.001, oklch.c);
    sumCos += chromaWeight * Math.cos(rad);
    sumSin += chromaWeight * Math.sin(rad);
  }

  if (validCount === 0) return null;
  const hue =
    Math.hypot(sumCos, sumSin) > 1e-6
      ? (Math.atan2(sumSin, sumCos) * 180) / Math.PI
      : strongestHue;
  return { hue, strongestChroma };
}

/**
 * Compute OKLCH rim tint from ambient color(s):
 * circular-weighted hue from active fields, strongest field's chroma,
 * dark L = 0.93 / light L = 0.97, C = min(0.05, 0.5 * field C).
 */
export function computeRimTint(
  ambient: string | readonly AmbientFieldSample[] | null,
  theme: "dark" | "light",
): string | null {
  const resolved = resolveWeightedOklch(ambient);
  if (!resolved) return null;
  const targetL = theme === "light" ? 0.97 : 0.93;
  const targetC = Math.min(0.05, 0.5 * resolved.strongestChroma);
  return oklchToGamutHex(targetL, targetC, resolved.hue);
}

/**
 * Compute light-mode top-left highlight: oklch(from ambient 0.72 calc(c * 1.4) h).
 */
export function computeLightHighlightTint(
  ambient: string | readonly AmbientFieldSample[] | null,
): string | null {
  const resolved = resolveWeightedOklch(ambient);
  if (!resolved) return null;
  return oklchToGamutHex(0.72, resolved.strongestChroma * 1.4, resolved.hue);
}

export interface AmbientFieldContext {
  vw: number;
  vh: number;
  anchors: readonly (readonly [number, number])[];
  colors: readonly (string | null)[];
}

/**
 * Resolve ambient field palette/CSS variables ONCE per sync pass so
 * batching multiple glass surfaces never repeats DOM queries or getComputedStyle().
 */
export function createAmbientFieldContext(theme: "dark" | "light"): AmbientFieldContext | null {
  if (typeof document === "undefined") return null;
  const ambientEl = document.querySelector<HTMLElement>(".vx-ambient");
  if (!ambientEl) return null;

  const vw = Math.max(1, window.innerWidth || 1280);
  const vh = Math.max(1, window.innerHeight || 720);
  const anchors = theme === "light" ? LIGHT_ANCHORS : ANCHORS;

  if (ambientEl.dataset.ambientMode !== "canvas") {
    const style = getComputedStyle(ambientEl);
    const colors: (string | null)[] = [null, null, null, null];
    let hasAny = false;
    for (let i = 0; i < 4; i += 1) {
      const rawColor = style.getPropertyValue(`--ambient-color-${i}`).trim();
      if (!rawColor || rawColor === "transparent" || !parseColorToHex(rawColor)) continue;
      colors[i] = rawColor;
      hasAny = true;
    }
    if (hasAny) return { vw, vh, anchors, colors };
  }

  // Full mode draws the 4 ambient fields onto .vx-ambient-canvas rather than CSS variables.
  // Derive the exact 4 spatial field samples so complementary fields don't cancel to grey in RGB.
  const rootStyle = getComputedStyle(document.documentElement);
  const accentColor = rootStyle.getPropertyValue("--accent").trim();
  if (accentColor || getActiveAmbientController()) {
    const palette = resolveAmbientPalette({
      accentSource: document.documentElement.dataset.accentSource,
      accentColor: accentColor || undefined,
      theme,
    });
    return { vw, vh, anchors, colors: [palette[0], palette[1], palette[2], palette[3]] };
  }

  return null;
}

export function sampleAmbientFieldSamplesWithContext(
  rect: GlassRect,
  context: AmbientFieldContext | null,
): AmbientFieldSample[] | string | null {
  if (context) {
    const cx = (rect.x + rect.width * 0.5) / context.vw;
    const cy = (rect.y + rect.height * 0.5) / context.vh;
    const samples: AmbientFieldSample[] = [];
    for (let i = 0; i < 4; i += 1) {
      const color = context.colors[i];
      if (!color) continue;
      const dx = cx - context.anchors[i][0];
      const dy = cy - context.anchors[i][1];
      const weight = Math.exp(-3.2 * (dx * dx + dy * dy));
      samples.push({ color, weight });
    }
    if (samples.length > 0) return samples;
  }
  return getAmbientDominantColor({
    left: rect.x,
    top: rect.y,
    width: rect.width,
    height: rect.height,
  });
}

/**
 * Sample local ambient field colors and spatial weights for a surface rect,
 * preferring live CSS --ambient-color-0..3 values when available and falling
 * back to the active ambient controller dominant color.
 */
export function sampleAmbientFieldSamples(
  rect: GlassRect,
  theme: "dark" | "light",
): AmbientFieldSample[] | string | null {
  return sampleAmbientFieldSamplesWithContext(rect, createAmbientFieldContext(theme));
}

/**
 * Write --vx-lens-rim-tint (and light highlight) exclusively on svg.vx-lens-reflection,
 * leaving the .vx-glass-surface wrapper style untouched so poseObserver never triggers.
 */
export function syncSurfaceRimTint(
  surfaceElement: HTMLElement,
  tint: string | null,
  lightHighlight: string | null = null,
): void {
  const reflections = surfaceElement.querySelectorAll<SVGSVGElement>("svg.vx-lens-reflection");
  for (const reflection of reflections) {
    if (tint === null) {
      if (reflection.style.getPropertyValue("--vx-lens-rim-tint")) {
        reflection.style.removeProperty("--vx-lens-rim-tint");
      }
    } else if (reflection.style.getPropertyValue("--vx-lens-rim-tint") !== tint) {
      reflection.style.setProperty("--vx-lens-rim-tint", tint);
    }

    if (lightHighlight === null) {
      if (reflection.style.getPropertyValue("--vx-lens-light-highlight")) {
        reflection.style.removeProperty("--vx-lens-light-highlight");
      }
    } else if (reflection.style.getPropertyValue("--vx-lens-light-highlight") !== lightHighlight) {
      reflection.style.setProperty("--vx-lens-light-highlight", lightHighlight);
    }
  }
}
