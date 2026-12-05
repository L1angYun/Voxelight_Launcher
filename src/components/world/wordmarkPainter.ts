// SPDX-License-Identifier: GPL-3.0-only
//
// L-21 cold-start wordmark: VOXELIGHT is built from Doto's own 5x7+1 cells and
// painted as one dot per cell. It is not a font render: every lit cell maps to
// one Doto cell, so the sweep, the fall and the landing all act on the same
// matrix the instance icons use.
//
// The painter owns no clock. `worldDirector` advances the intro on the same
// capped visual clock as the rest of the world (a stall freezes the wordmark
// instead of fast-forwarding it), and every frame is painted from that state.
import { MOTION } from "../../design/motion";
import { mixOklch, parseColor, rgbToHex, type Rgba } from "../../design/color";
import { DOTO_ADVANCE_CELLS, DOTO_GLYPHS, DOTO_GRID_HEIGHT } from "../../visual/lattice/dotoCells";
import type { WorldIntroFrame } from "./worldDirector";

const WORDMARK_TEXT = "VOXELIGHT";

/** One Doto cell of the wordmark. `col` is on the shared 6-cell monospace advance. */
export interface WordmarkCell {
  readonly col: number;
  readonly row: number;
  readonly letter: string;
}

export interface WordmarkLayout {
  readonly hostWidth: number;
  readonly hostHeight: number;
  readonly pitch: number;
  readonly dot: number;
  readonly originX: number;
  readonly originY: number;
  readonly columns: number;
  readonly rows: number;
  readonly cells: readonly WordmarkPlacedCell[];
  readonly bounds: { readonly left: number; readonly top: number; readonly width: number; readonly height: number };
}

/** A Doto cell with its screen position and the terrain lattice cell it lands on. */
export interface WordmarkPlacedCell extends WordmarkCell {
  readonly x: number;
  readonly y: number;
  readonly dot: number;
  readonly landingX: number;
  readonly landingY: number;
  readonly fallPhase: number;
}

export interface WordmarkClock {
  /** Visual-clock milliseconds since the intro began. */
  readonly timeMs: number;
  /** User skip progress, 0..1. */
  readonly skip?: number;
}

export interface WordmarkCellState extends WordmarkPlacedCell {
  readonly size: number;
  readonly alpha: number;
  /** 0 (unlit) to 1 (fully lit); cells under the light band are partial. */
  readonly lit: number;
  /** Light-band weight at this cell, 0..1. */
  readonly band: number;
  /** Fall progress, 0..1. */
  readonly fall: number;
  readonly landed: boolean;
}

export type WordmarkPhase = "dim" | "sweep" | "hold" | "fall" | "done";

export interface WordmarkStats {
  readonly active: boolean;
  readonly phase: WordmarkPhase;
  readonly cells: number;
  readonly lit: number;
  readonly visible: number;
  readonly landed: number;
  readonly front: number;
  readonly timeMs: number;
  readonly firstFullAt: number | null;
}

export const WORDMARK_COLUMNS = WORDMARK_TEXT.length * DOTO_ADVANCE_CELLS - 1;
export const WORDMARK_ROWS = DOTO_GRID_HEIGHT;

/** The wordmark's visible lattice pitch is twice the world's 11 px fine pitch. */
const MIN_PITCH_PX = 12;
const MAX_PITCH_PX = MOTION.intro.pitchPx * 2;

/** 100 ms of dim unlit dots before the band enters from the left; the light then
 *  takes the existing intro sweep span (380 ms) and leaves a 420 ms lit hold. */
export const WORDMARK_SWEEP_START_MS = MOTION.intro.restMs + 40;
export const WORDMARK_SWEEP_END_MS = WORDMARK_SWEEP_START_MS + MOTION.intro.sweepMs;
export const WORDMARK_FALL_START_MS = MOTION.intro.leaveStartMs;
export const WORDMARK_FALL_END_MS = MOTION.intro.leaveStartMs + MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs;
export const WORDMARK_HOLD_MS = WORDMARK_FALL_START_MS - WORDMARK_SWEEP_END_MS;
/** The dots cool on the terrain for a moment before the fully revealed world owns the frame. */
export const WORDMARK_FADE_START_MS = WORDMARK_FALL_END_MS + 80;
export const WORDMARK_FADE_MS = 320;
/** Last moment a cell is still pickable at all; also the target of a deadline finish. */
export const WORDMARK_FADE_END_MS = WORDMARK_FADE_START_MS + WORDMARK_FADE_MS;
const DIM_ALPHA = 0.32;
const FULL_ALPHA = 0.96;
const LAND_ALPHA = 0.55;
const LANDING_LATTICE_PX = 22;
const LANDING_DOT_PX = 2.5;

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));

function easeInOut(t: number): number {
  const u = clamp01(t);
  return u * u * (3 - 2 * u);
}

function hash01(a: number, b: number): number {
  let h = Math.imul(a + 374761393, 668265263) ^ Math.imul(b + 2246822519, 2246822519);
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
}

function clampBetween(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

const DOTO_WORDMARK: readonly WordmarkCell[] = (() => {
  const cells: WordmarkCell[] = [];
  let cursor = 0;
  for (const letter of WORDMARK_TEXT) {
    const glyph = DOTO_GLYPHS[letter as keyof typeof DOTO_GLYPHS];
    for (const [col, row] of glyph) cells.push({ col: cursor + col, row, letter });
    cursor += DOTO_ADVANCE_CELLS;
  }
  return Object.freeze(cells);
})();

export const WORDMARK_CELL_COUNT = DOTO_WORDMARK.length;

export function wordmarkCells(): readonly WordmarkCell[] {
  return DOTO_WORDMARK;
}

/**
 * Places the Doto matrix on the stage and gives every cell a deterministic
 * terrain-lattice landing target, so no cell ever vanishes where it stood.
 * `static` is the calm-tier layout: the same matrix, higher in the open sky,
 * where it never collides with the character or the dock.
 */
export function layoutWordmark(
  hostWidth: number,
  hostHeight: number,
  variant: "full" | "static" = "full",
): WordmarkLayout {
  const safeWidth = Math.max(320, Math.round(Number.isFinite(hostWidth) && hostWidth > 0 ? hostWidth : 1440));
  const safeHeight = Math.max(240, Math.round(Number.isFinite(hostHeight) && hostHeight > 0 ? hostHeight : 930));
  const desiredPitch = Math.floor((safeWidth * 0.84) / (WORDMARK_COLUMNS - 1 + 0.64));
  const pitch = clampBetween(desiredPitch, MIN_PITCH_PX, MAX_PITCH_PX);
  const dot = Math.max(8, Math.round(pitch * 0.64));
  const totalWidth = (WORDMARK_COLUMNS - 1) * pitch + dot;
  const totalHeight = (WORDMARK_ROWS - 1) * pitch + dot;
  const left = Math.round((safeWidth - totalWidth) * 0.5);
  const verticalCenter = Math.round(safeHeight * (variant === "static" ? 0.18 : 0.34));
  const originX = Math.round(left + dot * 0.5);
  const originY = Math.round(verticalCenter - ((WORDMARK_ROWS - 1) * pitch) * 0.5);
  const cells: WordmarkPlacedCell[] = DOTO_WORDMARK.map((cell) => {
    const x = originX + cell.col * pitch;
    const y = originY + cell.row * pitch;
    const spread = (hash01(cell.col, cell.row) * 2 - 1) * safeWidth * 0.13;
    const landingX = clampBetween(
      11 + Math.round((x + spread - 11) / LANDING_LATTICE_PX) * LANDING_LATTICE_PX,
      11,
      safeWidth - 11,
    );
    const landingY = clampBetween(
      11 + Math.round((safeHeight * (0.56 + 0.2 * hash01(cell.col + 13, cell.row + 29)) - 11) / LANDING_LATTICE_PX) * LANDING_LATTICE_PX,
      Math.round(safeHeight * 0.47),
      Math.round(safeHeight * 0.82),
    );
    return {
      ...cell,
      x,
      y,
      dot,
      landingX,
      landingY,
      fallPhase: (cell.col + cell.row * 0.5) / ((WORDMARK_COLUMNS - 1) + (WORDMARK_ROWS - 1) * 0.5),
    };
  });
  const margin = Math.round(pitch * 0.9) + 8;
  return {
    hostWidth: safeWidth,
    hostHeight: safeHeight,
    pitch,
    dot,
    originX,
    originY,
    columns: WORDMARK_COLUMNS,
    rows: WORDMARK_ROWS,
    cells,
    bounds: {
      left: originX - dot * 0.5 - margin,
      top: originY - dot * 0.5 - margin,
      width: totalWidth + margin * 2,
      height: totalHeight + margin * 2,
    },
  };
}

/** The light front, in Doto columns; it enters from outside the left edge. */
export function wordmarkFront(timeMs: number): number {
  const t = clamp01((timeMs - WORDMARK_SWEEP_START_MS) / Math.max(1, WORDMARK_SWEEP_END_MS - WORDMARK_SWEEP_START_MS));
  return -2 + (WORDMARK_COLUMNS + 3) * easeInOut(t);
}

export function wordmarkPhase(timeMs: number): WordmarkPhase {
  if (timeMs < WORDMARK_SWEEP_START_MS) return "dim";
  if (timeMs < WORDMARK_SWEEP_END_MS) return "sweep";
  if (timeMs < WORDMARK_FALL_START_MS) return "hold";
  if (timeMs < WORDMARK_FADE_START_MS) return "fall";
  return "done";
}

/**
 * One cell of the light sweep:
 * - dim, full-size cell before the band arrives,
 * - warm at the top rows and cold at the bottom rows once lit (the instance
 *   icon key light), with a hot leading edge,
 * - a gravity-led fall to its own terrain-lattice cell, then a short cool-down.
 * The function is pure and reads only the supplied visual clock.
 */
export function evaluateWordmark(cells: readonly WordmarkPlacedCell[], clock: WordmarkClock): WordmarkCellState[] {
  const t = Math.max(0, Number.isFinite(clock.timeMs) ? clock.timeMs : 0);
  const skip = clamp01(clock.skip ?? 0);
  const front = wordmarkFront(t);
  const fades = clamp01((t - WORDMARK_FADE_START_MS) / WORDMARK_FADE_MS);
  const fade = 1 - fades * fades * (3 - 2 * fades);
  const skipFade = 1 - skip;
  return cells.map((cell) => {
    const lit = clamp01((front - cell.col) / 1.4);
    // The leading band dissolves over 120 ms after the sweep ends, so the held
    // word is evenly lit instead of keeping a hot right edge.
    const bandFade = 1 - clamp01((t - WORDMARK_SWEEP_END_MS) / 120);
    const band = t >= WORDMARK_SWEEP_START_MS && t < WORDMARK_FALL_START_MS
      ? Math.exp(-(((cell.col - front) / 2.2) ** 2)) * bandFade
      : 0;
    const fallStart = WORDMARK_FALL_START_MS + MOTION.intro.leaveStaggerMs * cell.fallPhase;
    const fall = clamp01((t - fallStart) / Math.max(1, MOTION.intro.leaveDotMs));
    const move = easeInOut(fall);
    const drop = fall * fall;
    const x = cell.x + (cell.landingX - cell.x) * move;
    const y = cell.y + (cell.landingY - cell.y) * drop;
    const cellSize = cell.dot + (LANDING_DOT_PX - cell.dot) * move;
    const litAlpha = DIM_ALPHA + (FULL_ALPHA - DIM_ALPHA) * lit;
    const alpha = litAlpha + (LAND_ALPHA - litAlpha) * move;
    return {
      ...cell,
      x,
      y,
      size: cellSize,
      alpha: alpha * fade * skipFade,
      lit,
      band,
      fall,
      landed: fall >= 1 - 1e-9,
    };
  });
}

export function evaluatePlacedWordmark(layout: WordmarkLayout, clock: WordmarkClock): WordmarkCellState[] {
  return evaluateWordmark(layout.cells, clock);
}

export interface WordmarkPalette {
  readonly light: boolean;
  readonly ink: Rgba;
  readonly warm: Rgba;
  readonly cold: Rgba;
  readonly terrain: Rgba;
  readonly dim: Rgba;
  readonly rows: readonly Rgba[];
  readonly hot: Rgba;
}

function mixRgba(first: Rgba, second: Rgba, amount: number): Rgba {
  const t = clamp01(amount);
  return {
    r: Math.round(first.r + (second.r - first.r) * t),
    g: Math.round(first.g + (second.g - first.g) * t),
    b: Math.round(first.b + (second.b - first.b) * t),
    a: first.a + (second.a - first.a) * t,
  };
}

/**
 * The lit cells use the instance icons' key light: a neutral ink mixed toward
 * `--optical-warm` at the cap top and `--optical-cold` on the baseline. Doto's
 * rows are the lighting rows, so the whole wordmark reads as one lit object.
 */
export function buildWordmarkPalette(input: {
  light: boolean;
  ink: Rgba;
  warm: Rgba;
  cold: Rgba;
  terrain: Rgba;
}): WordmarkPalette {
  const inkHex = rgbToHex(input.ink.r, input.ink.g, input.ink.b);
  const warmHex = rgbToHex(input.warm.r, input.warm.g, input.warm.b);
  const coldHex = rgbToHex(input.cold.r, input.cold.g, input.cold.b);
  const terrainHex = rgbToHex(input.terrain.r, input.terrain.g, input.terrain.b);
  const warmLitHex = mixOklch(inkHex, warmHex, 0.52);
  const coldLitHex = mixOklch(inkHex, coldHex, 0.52);
  const rows = Array.from({ length: WORDMARK_ROWS }, (_, row) => {
    const top = 1 - row / (WORDMARK_ROWS - 1);
    return parseColor(mixOklch(coldLitHex, warmLitHex, top));
  });
  return {
    light: input.light,
    ink: input.ink,
    warm: input.warm,
    cold: input.cold,
    terrain: input.terrain,
    dim: parseColor(mixOklch(inkHex, terrainHex, 0.42)),
    rows,
    hot: parseColor(input.light ? mixOklch(warmLitHex, inkHex, 0.35) : mixOklch(warmLitHex, inkHex, 0.28)),
  };
}

/** Final ink of one cell for its state (alpha is carried separately). */
export function wordmarkCellColour(palette: WordmarkPalette, state: WordmarkCellState): Rgba {
  let colour = mixRgba(palette.dim, palette.rows[state.row] ?? palette.ink, state.lit);
  if (state.band > 0.01) colour = mixRgba(colour, palette.hot, state.band * (palette.light ? 0.45 : 0.6));
  if (state.fall > 0) colour = mixRgba(colour, palette.terrain, state.fall * 0.55);
  return colour;
}

let tokenCache: { theme: string; palette: WordmarkPalette } | null = null;

export function readWordmarkPalette(theme?: string): WordmarkPalette {
  const resolved = theme ?? (document.documentElement.dataset.theme === "light" ? "light" : "dark");
  const light = resolved === "light";
  if (tokenCache?.theme === resolved) return tokenCache.palette;
  const style = getComputedStyle(document.documentElement);
  const ink = parseColor(
    style.getPropertyValue("--text-primary").trim() || (light ? "#202328" : "#efede9"),
  );
  const warm = parseColor(
    style.getPropertyValue("--optical-warm").trim() || (light ? "#9a7153" : "#c5a68b"),
  );
  const cold = parseColor(
    style.getPropertyValue("--optical-cold").trim() || (light ? "#606e9b" : "#a8afce"),
  );
  const terrain = parseColor(
    style.getPropertyValue("--lattice-dot-macro").trim()
      || style.getPropertyValue("--lattice-dot").trim()
      || (light ? "rgb(36 37 34 / .12)" : "rgb(236 231 218 / .12)"),
  );
  const palette = buildWordmarkPalette({ light, ink, warm, cold, terrain });
  tokenCache = { theme: resolved, palette };
  return palette;
}

function stats(active: boolean, phase: WordmarkPhase, timeMs: number, cells: number, lit: number,
  visible: number, landed: number, front: number, firstFullAt: number | null): WordmarkStats {
  return { active, phase, cells, lit, visible, landed, front, timeMs, firstFullAt };
}

export interface WordmarkPainter {
  paint(intro: WorldIntroFrame): WordmarkStats;
  resize(hostWidth: number, hostHeight: number): void;
  dispose(): void;
}

export function createWordmarkPainter(host: HTMLElement, hostWidth: number, hostHeight: number): WordmarkPainter {
  const canvas = document.createElement("canvas");
  canvas.className = "world-scene__wordmark";
  canvas.setAttribute("aria-hidden", "true");
  host.append(canvas);

  let layout = layoutWordmark(hostWidth, hostHeight);
  let dpr = Math.max(1, window.devicePixelRatio || 1);
  let canvasLeft = 0;
  let canvasTop = 0;
  let disposed = false;
  let firstFullAt: number | null = null;

  function syncCanvasSize() {
    dpr = Math.max(1, window.devicePixelRatio || 1);
    canvasLeft = Math.round(layout.bounds.left * dpr) / dpr;
    canvasTop = Math.round(layout.bounds.top * dpr) / dpr;
    const pixelWidth = Math.max(1, Math.round(layout.bounds.width * dpr));
    const pixelHeight = Math.max(1, Math.round(layout.bounds.height * dpr));
    if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
    if (canvas.height !== pixelHeight) canvas.height = pixelHeight;
    canvas.style.left = `${canvasLeft}px`;
    canvas.style.top = `${canvasTop}px`;
    canvas.style.width = `${pixelWidth / dpr}px`;
    canvas.style.height = `${pixelHeight / dpr}px`;
  }

  syncCanvasSize();

  function paint(intro: WorldIntroFrame): WordmarkStats {
    if (disposed) return stats(false, "done", intro.timeMs, WORDMARK_CELL_COUNT, 0, 0, 0, 0, firstFullAt);
    const context = canvas.getContext("2d");
    if (context) {
      context.setTransform(1, 0, 0, 1, 0, 0);
      context.clearRect(0, 0, canvas.width, canvas.height);
    }
    if (!intro.active) {
      return stats(false, "done", intro.timeMs, WORDMARK_CELL_COUNT, 0, 0, 0, wordmarkFront(intro.timeMs), firstFullAt);
    }

    const dots = evaluatePlacedWordmark(layout, { timeMs: intro.timeMs, skip: intro.skip });
    const phase = wordmarkPhase(intro.timeMs);
    const front = wordmarkFront(intro.timeMs);
    const lit = dots.reduce((count, dot) => count + (dot.lit >= 0.999 ? 1 : 0), 0);
    const visible = dots.reduce((count, dot) => count + (dot.alpha > 0.004 ? 1 : 0), 0);
    const landed = dots.reduce((count, dot) => count + (dot.landed ? 1 : 0), 0);
    if (lit >= WORDMARK_CELL_COUNT && firstFullAt === null) firstFullAt = Math.round(intro.timeMs);
    // jsdom has no 2D backing store; the DOM element and its state still exist,
    // so the intro tests can read the same stats a real browser would paint.
    if (!context) return stats(true, phase, intro.timeMs, WORDMARK_CELL_COUNT, lit, visible, landed, front, firstFullAt);
    const palette = readWordmarkPalette();

    // The light band itself: a narrow warm field in front of the lit cells,
    // clipped to the wordmark box so the page never gains another gradient.
    const bandFade = 1 - clamp01((intro.timeMs - WORDMARK_SWEEP_END_MS) / 120);
    if (intro.timeMs >= WORDMARK_SWEEP_START_MS && intro.timeMs < WORDMARK_FALL_START_MS && intro.skip < 1 && bandFade > 0) {
      const frontDevice = (layout.originX + front * layout.pitch - canvasLeft) * dpr;
      const left = Math.max(0, frontDevice - layout.pitch * 7 * dpr);
      const right = Math.min(layout.bounds.width * dpr, frontDevice + layout.pitch * 3 * dpr);
      const top = (layout.bounds.top + 6 - canvasTop) * dpr;
      const height = (layout.bounds.height - 12) * dpr;
      if (right > left && height > 0) {
        const gradient = context.createLinearGradient(left, 0, right, 0);
        const glow = Math.round((palette.light ? 0.08 : 0.14) * bandFade * 1000) / 1000;
        const colour = `rgba(${palette.warm.r}, ${palette.warm.g}, ${palette.warm.b}, `;
        gradient.addColorStop(0, `${colour}0)`);
        gradient.addColorStop(0.72, `${colour}${glow})`);
        gradient.addColorStop(1, `${colour}0)`);
        context.save();
        context.globalCompositeOperation = palette.light ? "source-over" : "lighter";
        context.fillStyle = gradient;
        context.fillRect(left, top, right - left, height);
        context.restore();
      }
    }

    for (const dot of dots) {
      if (dot.alpha <= 0.004) continue;
      const ink = wordmarkCellColour(palette, dot);
      const sizePx = Math.max(1, Math.round(dot.size * dpr));
      const cx = Math.round((dot.x - canvasLeft) * dpr);
      const cy = Math.round((dot.y - canvasTop) * dpr);
      if (!palette.light && dot.band > 0.02) {
        context.fillStyle = `rgba(${palette.hot.r}, ${palette.hot.g}, ${palette.hot.b}, ${(0.09 * dot.band * dot.alpha).toFixed(4)})`;
        context.beginPath();
        context.arc(cx, cy, Math.max(1, sizePx * 1.45), 0, Math.PI * 2);
        context.fill();
      }
      context.fillStyle = `rgba(${ink.r}, ${ink.g}, ${ink.b}, ${dot.alpha.toFixed(4)})`;
      context.beginPath();
      context.arc(cx, cy, sizePx * 0.5, 0, Math.PI * 2);
      context.fill();
    }
    return stats(true, phase, intro.timeMs, WORDMARK_CELL_COUNT, lit, visible, landed, front, firstFullAt);
  }

  return {
    paint,
    resize(nextWidth, nextHeight) {
      if (disposed) return;
      layout = layoutWordmark(nextWidth, nextHeight);
      syncCanvasSize();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      canvas.width = 0;
      canvas.height = 0;
      canvas.remove();
    },
  };
}
