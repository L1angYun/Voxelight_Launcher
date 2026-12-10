// SPDX-License-Identifier: GPL-3.0-only
//
// The ambient light field renderer (DL-03). One colourless alpha sprite is
// built once; every frame tints a 128×128 scratch canvas per field with
// `source-in` and composites the four fields into one opaque canvas that was
// first filled with the world ink. Dark themes screen the light in, light
// themes multiply it in, and the reading-page veil is painted into the same
// bitmap. `.vx-ambient` therefore carries no mix-blend-mode and no separate
// compositing surface. The 450 ms OKLCH mix, painted field colours and the
// theme's peak alphas are the only inputs.

import type { AmbientPalette } from "../../design/ambientPresets";
import { COLOUR_BLEND_MS } from "../../design/colourStore";
import { isThemeTransitionActive } from "../../design/themeTransition";
import {
  mixOklab,
  mixOklch,
  parseColor,
  relativeLuminance,
  rgbToHex,
  withAlpha,
  type Rgba,
} from "../../design/color";

export const DRIFT_PERIODS_S = [38, 33, 29, 24] as const;
export const DRIFT_PHASES = [0, 1.7, 3.4, 5.1] as const;
export const BREATH_PERIODS_S = [26, 22, 30, 27] as const;
export const MAJOR_AXES_VMAX = [1.5, 1.2, 1.0, 0.9] as const;
export const ASPECT_RATIOS = [1.2, 1.32, 1.15, 1.28] as const;
/** First-frame defaults; tokens.css --ambient-peak-* carries the same values. */
export const PEAK_ALPHA = {
  dark: [0.66, 0.54, 0.46, 0.4],
  light: [0.48, 0.44, 0.4, 0.36],
} as const;
export const ANCHORS = [
  [0.22, 0.28],
  [0.78, 0.24],
  [0.72, 0.76],
  [0.28, 0.78],
] as const;
/**
 * Light fields multiply. Field 1 centred over the sky above Home's horizon
 * ridge darkened that sky more than the ridge and flattened the silhouette
 * (ui-language-spec 2.11.4, R3-4), so in light it orbits the ridge line
 * instead: its centre never rises above 38% of the viewport. tokens.css
 * --ambient-anchor-1 places the static field the same way.
 */
export const LIGHT_ANCHORS = [
  [0.22, 0.28],
  [0.78, 0.56],
  [0.72, 0.76],
  [0.28, 0.78],
] as const;
/** The y drift turns at 3/4 of the x drift rate. */
export const DRIFT_Y_RATE = 0.75;
/**
 * Seconds after which each field retraces its whole drift path: 4 x periods,
 * which are 3 y periods. A span of one drift period covers only part of it.
 */
export const DRIFT_ORBIT_PERIODS_S = [152, 132, 116, 96] as const;
/** Alpha stops of every field's radial sprite, from its centre (0) to its rim (1). */
export const SPRITE_STOPS = [
  [0, 1],
  [0.32, 0.72],
  [0.62, 0.26],
  [0.85, 0.06],
  [1, 0],
] as const;
export const ORBIT_X = [0.18, 0.2, 0.16, 0.15] as const;
export const ORBIT_Y = [0.16, 0.18, 0.21, 0.14] as const;
export const ROTATIONS = [0.28, -0.35, 0.45, -0.22] as const;
export const FPS_TIERS = [30, 20, 12, 0] as const;

/** The colourless sprite and the per-field tint scratch. */
export const AMBIENT_SPRITE_SIZE = 256;
export const AMBIENT_SCRATCH_SIZE = 128;

export type AmbientTheme = "dark" | "light";
export type AmbientFpsTier = (typeof FPS_TIERS)[number];

export interface AmbientControllerConfig {
  enabled: boolean;
  theme: AmbientTheme;
  palette: AmbientPalette;
  intensity?: number;
  highContrast?: boolean;
  reducedMotion?: boolean;
  customBackgroundActive?: boolean;
  /** The world ink the opaque canvas starts from. */
  ink?: string;
  /** The environment's own layer opacity, baked into the field alpha. */
  layerOpacity?: number;
  /** Reading pages darken the light below the window chrome. */
  reading?: boolean;
  /** The deep reading-page field palette (C5); ignored while the flag is off. */
  readingPalette?: AmbientPalette | null;
  /** The veil colour token, including its alpha (e.g. rgb(0 0 0 / .82)). */
  veilColor?: string;
  /** Where the veil starts, in viewport px (--shell-height). */
  veilStart?: number;
  /** How far the veil takes to reach full strength, in viewport px. */
  veilSpan?: number;
}

export interface AmbientFieldState {
  index: number;
  x: number;
  y: number;
  rx: number;
  ry: number;
  rotation: number;
  alpha: number;
  color: string;
}

export interface AmbientRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface AmbientController {
  attachCanvas(canvas: HTMLCanvasElement | null): void;
  updateConfig(nextConfig: Partial<AmbientControllerConfig>): void;
  resize(vw: number, vh: number): void;
  setPaused(paused: boolean): void;
  start(): void;
  stop(): void;
  drawAt(nowMs: number): boolean;
  getBusyness(rect: AmbientRect): number;
  sampleDominantColor(rect: AmbientRect): string | null;
  getFps(): AmbientFpsTier;
  getTheme(): AmbientTheme;
  getReadingLevel(): number;
  sampleBackdropLuminances(rect: AmbientRect): number[];
  dispose(): void;
}

const DEFAULT_INTENSITY = 0.6;
const LAYER_OPACITY: Record<AmbientTheme, number> = { dark: 0.9, light: 0.85 };
const SLOW_FRAME_THRESHOLD_MS = 2;
const SLOW_FRAME_CONSECUTIVE_LIMIT = 5;
const INK: Record<AmbientTheme, string> = { dark: "#07080b", light: "#f3f1eb" };
const VEIL_SPAN = 128;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

// ---------------------------------------------------------------------------
// One colourless sprite, built once per session.

let sprite: HTMLCanvasElement | null = null;
let spriteBuilds = 0;

/** How many times the colourless field sprite has been built (mount -> mount). */
export function getAmbientSpriteBuildCount(): number {
  return spriteBuilds;
}

/** Test helper: forget the cached sprite. */
export function resetAmbientSpriteForTests(): void {
  sprite = null;
  spriteBuilds = 0;
}

function buildAmbientSprite(): HTMLCanvasElement | null {
  if (typeof document === "undefined") return null;
  const canvas = document.createElement("canvas");
  canvas.width = AMBIENT_SPRITE_SIZE;
  canvas.height = AMBIENT_SPRITE_SIZE;
  const context = canvas.getContext("2d");
  if (!context) return null;
  const half = AMBIENT_SPRITE_SIZE / 2;
  const gradient = context.createRadialGradient(half, half, 0, half, half, half);
  for (const [offset, alpha] of SPRITE_STOPS) gradient.addColorStop(offset, `rgba(255, 255, 255, ${alpha})`);
  context.fillStyle = gradient;
  context.fillRect(0, 0, AMBIENT_SPRITE_SIZE, AMBIENT_SPRITE_SIZE);
  spriteBuilds += 1;
  return canvas;
}

function ambientSprite(): HTMLCanvasElement | null {
  if (!sprite) sprite = buildAmbientSprite();
  return sprite;
}

function createScratch(): HTMLCanvasElement | null {
  if (typeof document === "undefined") return null;
  const canvas = document.createElement("canvas");
  canvas.width = AMBIENT_SCRATCH_SIZE;
  canvas.height = AMBIENT_SCRATCH_SIZE;
  return canvas;
}

// ---------------------------------------------------------------------------

export function readPeakAlphas(
  theme: AmbientTheme,
): readonly [number, number, number, number] {
  const defaults = PEAK_ALPHA[theme];
  if (typeof document === "undefined") {
    return defaults;
  }
  if (isThemeTransitionActive()) {
    const inline = document.documentElement.style;
    const resolved = defaults.map((fallback, index) => {
      const raw = inline.getPropertyValue(`--ambient-peak-${index}`).trim();
      if (!raw) return fallback;
      const parsed = Number.parseFloat(raw);
      return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : fallback;
    });
    return [resolved[0], resolved[1], resolved[2], resolved[3]];
  }
  if (typeof getComputedStyle !== "function") {
    return defaults;
  }
  if (document.documentElement.dataset.theme !== theme) return defaults;
  const style = getComputedStyle(document.documentElement);
  const resolved = defaults.map((fallback, index) => {
    const raw = style.getPropertyValue(`--ambient-peak-${index}`).trim();
    if (!raw) return fallback;
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : fallback;
  });
  return [resolved[0], resolved[1], resolved[2], resolved[3]];
}

/**
 * Compute downscaled ambient canvas backing dimensions (DPR = 1).
 */
export function computeAmbientCanvasSize(
  viewportWidth: number,
  viewportHeight: number,
): { width: number; height: number } {
  const width = Math.max(240, Math.min(480, Math.round(viewportWidth / 6)));
  const height = Math.max(
    135,
    Math.min(270, Math.round(width * (viewportHeight / Math.max(1, viewportWidth)))),
  );
  return { width, height };
}

/**
 * Compute analytical ambient light-field transforms and opacities at a given timestamp.
 */
export function computeFieldStates(
  timeMs: number,
  viewportWidth: number,
  viewportHeight: number,
  config: AmbientControllerConfig,
  peakAlphas?: readonly [number, number, number, number],
): AmbientFieldState[] {
  const count = viewportWidth < 1200 ? 3 : 4;
  const t = timeMs / 1000;
  const vmax = Math.max(1, viewportWidth, viewportHeight);
  const intensity = clamp(config.intensity ?? DEFAULT_INTENSITY, 0, 1);
  const theme = config.theme;
  const peaks = peakAlphas ?? PEAK_ALPHA[theme];
  const alphaFloor = theme === "dark" ? 0.72 : 0.78;
  const alphaSpan = 1 - alphaFloor;
  const anchors = theme === "light" ? LIGHT_ANCHORS : ANCHORS;
  const fields: AmbientFieldState[] = [];

  for (let i = 0; i < count; i++) {
    const phase = DRIFT_PHASES[i];
    const driftTheta = (2 * Math.PI * t) / DRIFT_PERIODS_S[i] + phase;
    const xNorm = anchors[i][0] + ORBIT_X[i] * Math.sin(driftTheta);
    const yNorm = anchors[i][1] + ORBIT_Y[i] * Math.cos(driftTheta * DRIFT_Y_RATE + phase * 0.5);

    const breathTheta = (2 * Math.PI * t) / BREATH_PERIODS_S[i] + phase * 0.7;
    const breathNorm = 0.5 + 0.5 * Math.cos(breathTheta);
    const radiusScale = 1 + 0.06 * (2 * breathNorm - 1);
    const alphaMod = alphaFloor + alphaSpan * breathNorm;

    const rx = 0.5 * MAJOR_AXES_VMAX[i] * vmax * radiusScale;
    const ry = rx / ASPECT_RATIOS[i];

    fields.push({
      index: i,
      x: xNorm * viewportWidth,
      y: yNorm * viewportHeight,
      rx,
      ry,
      rotation: ROTATIONS[i],
      alpha: clamp(peaks[i] * alphaMod * intensity, 0, 0.78),
      color: config.palette[i],
    });
  }

  return fields;
}

/** A four-stop OKLCH palette blend sampled from the shared 450 ms clock. */
interface PaletteBlend {
  palette: AmbientPalette;
  from: AmbientPalette | null;
  mix: number;
  startedAt: number;
}

function createPaletteBlend(): {
  transition: (next: AmbientPalette, now: number, current: AmbientPalette) => void;
  snap: () => void;
  sample: (now: number, target: AmbientPalette) => PaletteBlend;
} {
  let from: AmbientPalette | null = null;
  let target: AmbientPalette | null = null;
  let startedAt = 0;
  const snap = () => {
    from = null;
    target = null;
    startedAt = 0;
  };
  const sample = (now: number, current: AmbientPalette): PaletteBlend => {
    if (!from || !target) return { palette: current, from: null, mix: 1, startedAt };
    const mix = clamp((now - startedAt) / COLOUR_BLEND_MS, 0, 1);
    if (mix >= 1) {
      snap();
      return { palette: current, from: null, mix: 1, startedAt };
    }
    return {
      palette: [
        mixOklch(from[0], target[0], mix),
        mixOklch(from[1], target[1], mix),
        mixOklch(from[2], target[2], mix),
        mixOklch(from[3], target[3], mix),
      ],
      from,
      mix,
      startedAt,
    };
  };
  return {
    transition(next, now, current) {
      from = sample(now, current).palette;
      target = next;
      startedAt = now;
    },
    snap,
    sample,
  };
}

function tintScratch(
  scratch: HTMLCanvasElement,
  color: string,
): void {
  const context = scratch.getContext("2d");
  if (!context) return;
  const source = ambientSprite();
  if (!source) return;
  context.globalCompositeOperation = "copy";
  context.drawImage(source, 0, 0, AMBIENT_SCRATCH_SIZE, AMBIENT_SCRATCH_SIZE);
  context.globalCompositeOperation = "source-in";
  context.fillStyle = color;
  context.fillRect(0, 0, AMBIENT_SCRATCH_SIZE, AMBIENT_SCRATCH_SIZE);
  context.globalCompositeOperation = "source-over";
}

// ---------------------------------------------------------------------------
// The analytical backdrop, for the focus-ring contrast guard (DL-04 will use
// the luminance range below for its glass contrast solver).

function screenBlend(base: number, source: number): number {
  return base + source * (1 - base);
}

function multiplyBlend(base: number, source: number): number {
  return base * source;
}

function compositeColor(
  ink: string,
  layers: ReadonlyArray<{ color: string; alpha: number }>,
  theme: AmbientTheme,
): Rgba {
  const base = parseColor(ink);
  let r = base.r / 255;
  let g = base.g / 255;
  let b = base.b / 255;
  for (const layer of layers) {
    if (layer.alpha <= 0) continue;
    const source = parseColor(layer.color);
    const sr = source.r / 255;
    const sg = source.g / 255;
    const sb = source.b / 255;
    if (theme === "dark") {
      r = screenBlend(r, sr * layer.alpha);
      g = screenBlend(g, sg * layer.alpha);
      b = screenBlend(b, sb * layer.alpha);
    } else {
      r = multiplyBlend(r, 1 - layer.alpha + sr * layer.alpha);
      g = multiplyBlend(g, 1 - layer.alpha + sg * layer.alpha);
      b = multiplyBlend(b, 1 - layer.alpha + sb * layer.alpha);
    }
  }
  return { r: r * 255, g: g * 255, b: b * 255, a: 1 };
}

function samplePoints(rect: AmbientRect): ReadonlyArray<readonly [number, number]> {
  const cx = rect.left + rect.width * 0.5;
  const cy = rect.top + rect.height * 0.5;
  if (rect.width <= 0 || rect.height <= 0) {
    return [[cx, cy], [cx, cy], [cx, cy], [cx, cy], [cx, cy]];
  }
  const x1 = rect.left + rect.width * 0.15;
  const x2 = rect.left + rect.width * 0.85;
  const y1 = rect.top + rect.height * 0.15;
  const y2 = rect.top + rect.height * 0.85;
  return [
    [cx, cy],
    [x1, y1],
    [x2, y1],
    [x1, y2],
    [x2, y2],
  ];
}

function fieldCoverage(field: AmbientFieldState, px: number, py: number): number {
  const dx = px - field.x;
  const dy = py - field.y;
  const cos = Math.cos(-field.rotation);
  const sin = Math.sin(-field.rotation);
  const lx = (dx * cos - dy * sin) / Math.max(1, field.rx);
  const ly = (dx * sin + dy * cos) / Math.max(1, field.ry);
  return clamp(field.alpha * Math.exp(-2.2 * (lx * lx + ly * ly)), 0, 1);
}

function compositeAt(
  theme: AmbientTheme,
  ink: string,
  fields: readonly AmbientFieldState[],
  px: number,
  py: number,
): { color: string; luminance: number } {
  const layers = fields.map((field) => ({
    color: field.color,
    alpha: fieldCoverage(field, px, py),
  }));
  const rgba = compositeColor(ink, layers, theme);
  const color = rgbToHex(rgba.r, rgba.g, rgba.b);
  return { color, luminance: relativeLuminance(color) };
}

/**
 * The brightest composite the light produces at full breath, at the field
 * anchors. The focus ring is painted over the halo on top of this colour, so
 * the accent scale gets the halo-composited value from the layer.
 */
export function ambientPeakComposite(
  palette: AmbientPalette,
  theme: AmbientTheme,
  intensity: number,
  layerOpacity = LAYER_OPACITY[theme],
): string {
  const width = 1440;
  const height = 900;
  const anchors = theme === "light" ? LIGHT_ANCHORS : ANCHORS;
  const fields: AmbientFieldState[] = [0, 1, 2, 3].map((index) => {
    const rx = 0.5 * MAJOR_AXES_VMAX[index] * width * 1.06;
    return {
      index,
      x: anchors[index][0] * width,
      y: anchors[index][1] * height,
      rx,
      ry: rx / ASPECT_RATIOS[index],
      rotation: ROTATIONS[index],
      alpha: clamp(PEAK_ALPHA[theme][index] * clamp(intensity, 0, 1) * layerOpacity, 0, 0.78),
      color: palette[index],
    };
  });
  let brightest = { color: theme === "light" ? "#f3f1eb" : "#07080b", luminance: -1 };
  for (const [ax, ay] of anchors) {
    const sample = compositeAt(theme, INK[theme], fields, ax * width, ay * height);
    if (sample.luminance > brightest.luminance) brightest = sample;
  }
  return brightest.color;
}

/** The halo painted under the ring: 85% ink covers most of the ambient. */
export function focusRingBackdrop(composite: string, haloColor: string): string {
  const halo = parseColor(haloColor);
  return mixOklab(composite, rgbToHex(halo.r, halo.g, halo.b), clamp(halo.a, 0, 1));
}

// A conservative luminance band for the theme's world canvas. The world is a
// WebGL canvas, so DL-04's solver gets a measured stationary LUT rather than a
// guessed pixel value; 0 is the top of the viewport.
const WORLD_BAND_LUMINANCE: Record<AmbientTheme, readonly number[]> = {
  dark: [0.006, 0.006, 0.005, 0.005, 0.004, 0.004, 0.003, 0.003],
  light: [0.96, 0.95, 0.94, 0.92, 0.9, 0.88, 0.86, 0.84],
};
/** Optional 32×18 luminance grid of the user's custom background. */
let customBackdropGrid: Float32Array | null = null;
const GRID_COLUMNS = 32;
const GRID_ROWS = 18;

export function registerCustomBackdropGrid(grid: Float32Array | null): void {
  customBackdropGrid = grid && grid.length === GRID_COLUMNS * GRID_ROWS ? grid : null;
}

function bandRange(top: number, bottom: number, viewportHeight: number, theme: AmbientTheme): number[] {
  const bands = WORLD_BAND_LUMINANCE[theme];
  const start = clamp(top / Math.max(1, viewportHeight), 0, 1) * (bands.length - 1);
  const end = clamp(bottom / Math.max(1, viewportHeight), 0, 1) * (bands.length - 1);
  const values: number[] = [];
  for (let index = Math.floor(start); index <= Math.ceil(end); index++) {
    values.push(bands[clamp(index, 0, bands.length - 1)]);
  }
  return values;
}

function gridRange(rect: AmbientRect, viewportWidth: number, viewportHeight: number): number[] {
  const grid = customBackdropGrid;
  if (!grid) return [];
  const columnStart = clamp(Math.floor((rect.left / Math.max(1, viewportWidth)) * GRID_COLUMNS), 0, GRID_COLUMNS - 1);
  const columnEnd = clamp(Math.ceil(((rect.left + rect.width) / Math.max(1, viewportWidth)) * GRID_COLUMNS), 0, GRID_COLUMNS);
  const rowStart = clamp(Math.floor((rect.top / Math.max(1, viewportHeight)) * GRID_ROWS), 0, GRID_ROWS - 1);
  const rowEnd = clamp(Math.ceil(((rect.top + rect.height) / Math.max(1, viewportHeight)) * GRID_ROWS), 0, GRID_ROWS);
  const values: number[] = [];
  for (let row = rowStart; row <= rowEnd; row++) {
    for (let column = columnStart; column <= columnEnd; column++) {
      values.push(grid[row * GRID_COLUMNS + column]);
    }
  }
  return values;
}

/**
 * Backdrop luminance range for a rectangle: the ambient composite at five
 * samples, the theme world band LUT and the registered custom-background grid.
 * DL-04's glass contrast solver uses the worst (max) value.
 */
export function getBackdropLuminanceRange(rect: AmbientRect): { min: number; max: number } {
  const controller = activeAmbientController;
  const theme = controller?.getTheme() ?? "dark";
  const width = typeof window !== "undefined" ? window.innerWidth : 1440;
  const height = typeof window !== "undefined" ? window.innerHeight : 900;
  const values: number[] = [...bandRange(rect.top, rect.top + rect.height, height, theme), ...gridRange(rect, width, height)];
  if (controller) values.push(...controller.sampleBackdropLuminances(rect));
  else values.push(relativeLuminance(INK[theme]));
  if (values.length === 0) values.push(relativeLuminance(INK[theme]));
  return { min: Math.min(...values), max: Math.max(...values) };
}

// ---------------------------------------------------------------------------

export function createAmbientController(initialOptions: AmbientControllerConfig & {
  viewportWidth?: number;
  viewportHeight?: number;
}): AmbientController {
  let config: AmbientControllerConfig = {
    enabled: initialOptions.enabled,
    theme: initialOptions.theme,
    palette: [...initialOptions.palette] as AmbientPalette,
    intensity: initialOptions.intensity ?? DEFAULT_INTENSITY,
    highContrast: initialOptions.highContrast ?? false,
    reducedMotion: initialOptions.reducedMotion ?? false,
    customBackgroundActive: initialOptions.customBackgroundActive ?? false,
    ink: initialOptions.ink,
    layerOpacity: initialOptions.layerOpacity,
    reading: initialOptions.reading ?? false,
    readingPalette: initialOptions.readingPalette ?? null,
    veilColor: initialOptions.veilColor,
    veilStart: initialOptions.veilStart ?? 82,
    veilSpan: initialOptions.veilSpan ?? VEIL_SPAN,
  };
  let viewportWidth = Math.max(1, initialOptions.viewportWidth ?? 1280);
  let viewportHeight = Math.max(1, initialOptions.viewportHeight ?? 720);
  let canvas: HTMLCanvasElement | null = null;
  const scratches = new Map<number, HTMLCanvasElement>();
  const tinted = new Map<number, string>();
  let fpsTierIndex = 0;
  let slowFrameCount = 0;
  let lastDrawAt: number | null = null;
  let forceNextDraw = false;
  let lastFields: AmbientFieldState[] = [];
  let cachedPeakAlphas = readPeakAlphas(config.theme);
  let running = false;
  let paused = false;
  let disposed = false;
  let rafId: number | null = null;
  let readingLevel = config.reading ? 1 : 0;
  let readingFrom = readingLevel;
  let readingTarget = readingLevel;
  let readingStartedAt = 0;
  // Field drift and breath are functions of a clock that stops when the loop
  // stops (a running game, quiet window, modal, hidden/minimized window, or the
  // adaptive fps tier reaching 0). Every sampler reads the same offset clock so
  // resume continues from the exact frozen frame instead of relocating the sky.
  // The glass tint/rim solve from the frozen field state during the pause, so a
  // quiet fade cannot step its input; the fading opacity is composited above.
  let pausedTotal = 0;
  let pausedAt: number | null = null;
  const paletteBlend = createPaletteBlend();

  function inkFor(theme: AmbientTheme): string {
    return config.ink || INK[theme];
  }

  function syncCanvasSize(): boolean {
    if (!canvas) return false;
    const { width, height } = computeAmbientCanvasSize(viewportWidth, viewportHeight);
    let changed = false;
    if (canvas.width !== width) {
      canvas.width = width;
      changed = true;
    }
    if (canvas.height !== height) {
      canvas.height = height;
      changed = true;
    }
    return changed;
  }

  function cancelFrame() {
    if (rafId !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(rafId);
    }
    rafId = null;
  }

  function canRunLoop(): boolean {
    return (
      !disposed &&
      running &&
      !paused &&
      config.enabled &&
      !config.highContrast &&
      !config.reducedMotion &&
      FPS_TIERS[fpsTierIndex] > 0
    );
  }

  function wallNow(): number {
    return typeof performance !== "undefined" ? performance.now() : 0;
  }

  /** The monotonic clock every field, palette and reading sample shares. */
  function clockNow(): number {
    // While halted the clock stays at the freeze point; pausedTotal catches up
    // on resume, so the next frame continues from the same field state.
    return (pausedAt ?? wallNow()) - pausedTotal;
  }

  /** Record the halt edge once; syncController calls setPaused(true) repeatedly. */
  function haltClock(): void {
    if (pausedAt === null) pausedAt = wallNow();
  }

  function resumeClock(): void {
    if (pausedAt === null) return;
    pausedTotal += Math.max(0, wallNow() - pausedAt);
    pausedAt = null;
  }

  function syncPausedClock(): void {
    if (canRunLoop()) resumeClock();
    else haltClock();
  }

  function scheduleNextFrame() {
    if (!canRunLoop() || rafId !== null || typeof requestAnimationFrame !== "function") {
      return;
    }
    rafId = requestAnimationFrame(() => {
      rafId = null;
      if (!canRunLoop()) return;
      drawAt(clockNow());
      scheduleNextFrame();
    });
  }

  function advanceReading(nowMs: number): number {
    if (readingLevel === readingTarget) return readingLevel;
    const progress = clamp((nowMs - readingStartedAt) / COLOUR_BLEND_MS, 0, 1);
    readingLevel = readingFrom + (readingTarget - readingFrom) * progress;
    if (progress >= 1) {
      readingLevel = readingTarget;
      readingFrom = readingLevel;
    }
    return readingLevel;
  }

  function paint(nowMs: number) {
    const blend = paletteBlend.sample(nowMs, config.palette);
    const fields = computeFieldStates(
      nowMs,
      viewportWidth,
      viewportHeight,
      { ...config, palette: blend.palette },
      cachedPeakAlphas,
    );
    lastFields = fields;
    const level = advanceReading(nowMs);
    const readingFields = config.readingPalette;
    if (readingFields && level > 0) {
      for (const field of fields) {
        if (field.index >= readingFields.length) continue;
        field.color = level >= 1
          ? readingFields[field.index]
          : mixOklch(field.color, readingFields[field.index], level);
      }
    }
    if (!canvas) return;
    syncCanvasSize();
    const context = canvas.getContext("2d", { alpha: false });
    if (!context) return;
    const sx = canvas.width / Math.max(1, viewportWidth);
    const sy = canvas.height / Math.max(1, viewportHeight);
    const theme = config.theme;
    const layerOpacity = clamp(config.layerOpacity ?? LAYER_OPACITY[theme], 0, 1);

    // Opaque bake: the world ink first, then the light. No mix-blend-mode and
    // no per-frame clearing are needed because the fill covers every pixel.
    context.globalCompositeOperation = "source-over";
    context.globalAlpha = 1;
    context.fillStyle = inkFor(theme);
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.globalCompositeOperation = theme === "light" ? "multiply" : "screen";

    for (const field of fields) {
      let fieldScratch = scratches.get(field.index);
      if (!fieldScratch) {
        const created = createScratch();
        if (!created) break;
        fieldScratch = created;
        scratches.set(field.index, fieldScratch);
      }
      if (tinted.get(field.index) !== field.color) {
        tintScratch(fieldScratch, field.color);
        tinted.set(field.index, field.color);
      }
      const alpha = clamp(field.alpha * layerOpacity, 0, 1);
      if (alpha <= 0) continue;
      context.save();
      context.translate(field.x * sx, field.y * sy);
      context.rotate(field.rotation);
      context.scale(field.rx * sx, field.ry * sy);
      context.globalAlpha = alpha;
      context.drawImage(fieldScratch, -1, -1, 2, 2);
      context.restore();
    }

    // The reading-page veil is part of the light, so it is baked after the
    // fields. Painting the world ink over the composited fields matches the old
    // black veil inside the screen-blended layer: ink + (1 - v) * L * (1 - ink).
    if (level > 0.001 && theme === "dark") {
      const veil = parseColor(config.veilColor ?? "rgb(0 0 0 / .82)");
      const veilAlpha = clamp(veil.a * level, 0, 1);
      if (veilAlpha > 0) {
        const veilInk = inkFor(theme);
        const start = (config.veilStart ?? 82) * sy;
        const end = ((config.veilStart ?? 82) + (config.veilSpan ?? VEIL_SPAN)) * sy;
        const gradient = context.createLinearGradient(0, start, 0, Math.max(start + 1, end));
        gradient.addColorStop(0, withAlpha(veilInk, 0));
        gradient.addColorStop(1, withAlpha(veilInk, veilAlpha));
        context.globalCompositeOperation = "source-over";
        context.globalAlpha = 1;
        context.fillStyle = gradient;
        context.fillRect(0, 0, canvas.width, canvas.height);
      }
    }
    context.globalCompositeOperation = "source-over";
    context.globalAlpha = 1;
  }

  /**
   * While the loop is halted (paused for a running game or a hidden or
   * minimized window, or stopped by the adaptive tier reaching 0) the canvas
   * still shows the light. Repaint that still frame once, at the last drawn
   * time, whenever it would otherwise go blank, stretched or stale.
   */
  function renderStill() {
    if (disposed || !canvas) return;
    if (!paused && FPS_TIERS[fpsTierIndex] > 0) return;
    if (!config.enabled || config.highContrast || config.reducedMotion) return;
    paint(lastDrawAt ?? clockNow());
  }

  function drawAt(nowMs: number): boolean {
    if (disposed) return false;
    const fps = FPS_TIERS[fpsTierIndex];
    if (fps <= 0) {
      cancelFrame();
      haltClock();
      return false;
    }
    const forced = forceNextDraw;
    if (!forced && lastDrawAt !== null && nowMs >= lastDrawAt && nowMs - lastDrawAt < 1000 / fps) {
      return false;
    }

    forceNextDraw = false;
    lastDrawAt = nowMs;
    if (!config.enabled || config.highContrast) {
      lastFields = [];
      return false;
    }

    const frameStart = performance.now();
    paint(nowMs);

    const frameDuration = performance.now() - frameStart;
    if (frameDuration > SLOW_FRAME_THRESHOLD_MS) {
      slowFrameCount += 1;
      if (slowFrameCount >= SLOW_FRAME_CONSECUTIVE_LIMIT) {
        fpsTierIndex = Math.min(FPS_TIERS.length - 1, fpsTierIndex + 1);
        slowFrameCount = 0;
        if (FPS_TIERS[fpsTierIndex] === 0) {
          running = false;
          haltClock();
          cancelFrame();
        }
      }
    } else {
      slowFrameCount = 0;
    }

    return true;
  }

  function sampleBackdropLuminances(rect: AmbientRect): number[] {
    if (!config.enabled || config.highContrast) return [];
    const fields = lastFields.length > 0
      ? lastFields
      : computeFieldStates(lastDrawAt ?? clockNow(), viewportWidth, viewportHeight, config, cachedPeakAlphas);
    const theme = config.theme;
    const ink = inkFor(theme);
    return samplePoints(rect).map(([px, py]) => compositeAt(theme, ink, fields, px, py).luminance);
  }

  return {
    attachCanvas(nextCanvas) {
      const replaced = nextCanvas !== canvas;
      canvas = nextCanvas;
      tinted.clear();
      if (canvas) {
        const resized = syncCanvasSize();
        if (replaced || resized) renderStill();
      }
    },

    updateConfig(nextConfig) {
      const previousTheme = config.theme;
      const previousPalette = config.palette;
      config = {
        ...config,
        ...nextConfig,
        palette: nextConfig.palette ? ([...nextConfig.palette] as AmbientPalette) : config.palette,
      };
      cachedPeakAlphas = readPeakAlphas(config.theme);
      // A config change can halt or resume the loop (enabled, high contrast,
      // reduced motion). Settle the frozen-time offset before any sampler runs.
      syncPausedClock();
      if (nextConfig.reading !== undefined && (nextConfig.reading ? 1 : 0) !== readingTarget) {
        readingFrom = readingLevel;
        readingTarget = nextConfig.reading ? 1 : 0;
        readingStartedAt = lastDrawAt ?? clockNow();
      }
      const paletteChanged =
        Boolean(nextConfig.palette) && config.palette.join("|") !== previousPalette.join("|");
      const sameTheme = !nextConfig.theme || nextConfig.theme === previousTheme;
      if (!sameTheme) {
        forceNextDraw = true;
        lastFields = [];
      }
      const now = lastDrawAt ?? clockNow();
      if (paletteChanged && sameTheme && canRunLoop() && lastDrawAt !== null) {
        paletteBlend.transition(config.palette, now, previousPalette);
      } else if (paletteChanged || !sameTheme || !canRunLoop()) {
        paletteBlend.snap();
      }
      tinted.clear();
      if (!config.enabled || config.highContrast) {
        lastFields = [];
        cancelFrame();
      } else if (canRunLoop()) {
        scheduleNextFrame();
      } else {
        renderStill();
      }
    },

    resize(vw, vh) {
      const nextWidth = Math.max(1, vw);
      const nextHeight = Math.max(1, vh);
      const viewportChanged = nextWidth !== viewportWidth || nextHeight !== viewportHeight;
      viewportWidth = nextWidth;
      viewportHeight = nextHeight;
      const backingChanged = syncCanvasSize();
      if (backingChanged || viewportChanged) renderStill();
    },

    setPaused(nextPaused) {
      paused = nextPaused;
      syncPausedClock();
      if (paused) {
        cancelFrame();
      } else if (canRunLoop()) {
        scheduleNextFrame();
      }
    },

    start() {
      if (disposed) return;
      running = true;
      syncPausedClock();
      scheduleNextFrame();
    },

    stop() {
      running = false;
      syncPausedClock();
      cancelFrame();
    },

    drawAt,

    getBusyness(rect) {
      let base = 0;
      if (config.enabled && !config.highContrast) {
        const fields = lastFields.length > 0
          ? lastFields
          : computeFieldStates(lastDrawAt ?? clockNow(), viewportWidth, viewportHeight, config, cachedPeakAlphas);
        const points = samplePoints(rect);
        const coverages: number[] = [];
        const luminances: number[] = [];

        for (const [px, py] of points) {
          let complement = 1;
          let lumWeighted = 0;
          for (const field of fields) {
            const contribution = fieldCoverage(field, px, py);
            complement *= 1 - contribution;
            lumWeighted += contribution * relativeLuminance(field.color);
          }
          coverages.push(1 - complement);
          luminances.push(lumWeighted);
        }

        const meanCoverage = coverages.reduce((sum, value) => sum + value, 0) / coverages.length;
        const meanLum = luminances.reduce((sum, value) => sum + value, 0) / luminances.length;
        const lumVariance =
          luminances.reduce((sum, value) => sum + (value - meanLum) ** 2, 0) / luminances.length;
        base = clamp(meanCoverage * 0.75 + Math.sqrt(lumVariance) * 0.6, 0, 0.85);
      }

      const bgBoost = config.customBackgroundActive ? 0.2 : 0;
      return clamp(base + bgBoost, 0, 1);
    },

    sampleDominantColor(rect) {
      if (!config.enabled || config.highContrast) return null;
      const fields = lastFields.length > 0
        ? lastFields
        : computeFieldStates(lastDrawAt ?? clockNow(), viewportWidth, viewportHeight, config, cachedPeakAlphas);
      const points = samplePoints(rect);
      let sumR = 0;
      let sumG = 0;
      let sumB = 0;
      let totalWeight = 0;

      for (const [px, py] of points) {
        for (const field of fields) {
          const weight = fieldCoverage(field, px, py);
          if (weight <= 0.001) continue;
          const { r, g, b } = parseColor(field.color);
          sumR += r * weight;
          sumG += g * weight;
          sumB += b * weight;
          totalWeight += weight;
        }
      }

      if (totalWeight < 0.02) return null;
      const toHex = (value: number) =>
        Math.round(clamp(value / totalWeight, 0, 255))
          .toString(16)
          .padStart(2, "0");
      return `#${toHex(sumR)}${toHex(sumG)}${toHex(sumB)}`;
    },

    getFps() {
      return FPS_TIERS[fpsTierIndex];
    },

    getTheme() {
      return config.theme;
    },

    getReadingLevel() {
      return readingLevel;
    },

    sampleBackdropLuminances,

    dispose() {
      disposed = true;
      running = false;
      cancelFrame();
      canvas = null;
      scratches.clear();
      tinted.clear();
      lastFields = [];
    },
  };
}

let activeAmbientController: AmbientController | null = null;
const ambientStateListeners = new Set<() => void>();

export function setActiveAmbientController(ctrl: AmbientController | null): void {
  activeAmbientController = ctrl;
}

/** The controller of the mounted AmbientLayer, or null while none is mounted. */
export function getActiveAmbientController(): AmbientController | null {
  return activeAmbientController;
}

export function getAmbientBusyness(rect: AmbientRect): number {
  return activeAmbientController ? activeAmbientController.getBusyness(rect) : 0;
}

export function getAmbientDominantColor(rect: AmbientRect): string | null {
  return activeAmbientController ? activeAmbientController.sampleDominantColor(rect) : null;
}

export function subscribeAmbientState(listener: () => void): () => void {
  ambientStateListeners.add(listener);
  return () => {
    ambientStateListeners.delete(listener);
  };
}

export function notifyAmbientStateChanged(): void {
  for (const listener of [...ambientStateListeners]) listener();
}
