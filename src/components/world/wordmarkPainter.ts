// SPDX-License-Identifier: GPL-3.0-only
//
// Cold-start wordmark: VOXELIGHT is built from Doto's own 5x7+1 cells and
// painted as one dot per cell. It is not a font render: every lit cell maps to
// one Doto cell, the same matrix the instance icons use. The dots belong to the
// world: they lift out of the dim terrain and fly up into the word, lighting as
// they land; the lit word holds; then each dot drops back down with gravity
// into the ground around the character's island, where it flashes and rings
// out as the world wakes. Moving dots trail a short streak of their own path.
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
  /** The word's own box (the light band is clipped to it). */
  readonly bounds: { readonly left: number; readonly top: number; readonly width: number; readonly height: number };
  /** The painted area: the whole host, since the dots fly between the word and the ground. */
  readonly canvas: { readonly left: number; readonly top: number; readonly width: number; readonly height: number };
}

/** A Doto cell with its screen position at rest. */
export interface WordmarkPlacedCell extends WordmarkCell {
  readonly x: number;
  readonly y: number;
  readonly dot: number;
}

export interface WordmarkClock {
  /** Visual-clock milliseconds since the intro began. */
  readonly timeMs: number;
  /** User skip progress, 0..1. */
  readonly skip?: number;
}

/** Where the dots come from and return to, in host pixels. */
export interface WordmarkGround {
  readonly hostWidth: number;
  readonly hostHeight: number;
  /** The island's projected top centre; the fall lands around it. */
  readonly anchor?: { readonly x: number; readonly y: number } | null;
}

export interface WordmarkCellState extends WordmarkPlacedCell {
  readonly size: number;
  readonly alpha: number;
  /** 0 (unlit) to 1 (fully lit); cells under the light band are partial. */
  readonly lit: number;
  /** Arrival flash and light-band weight at this cell, 0..1. */
  readonly band: number;
  /** Blue heat of a falling or freshly landed cell, 0..1. */
  readonly heat: number;
  /** The cell is moving (lifting or falling) and draws a streak. */
  readonly moving: boolean;
  /** The cell is back on the ground. */
  readonly landed: boolean;
  /** Landing ring: radius in px and alpha (0 when there is none). */
  readonly ringRadius: number;
  readonly ringAlpha: number;
}

export type WordmarkPhase = "gather" | "hold" | "fall" | "settle" | "done";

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

const I = MOTION.intro;
/** Per-cell timing jitter, so neither the lift nor the fall reads as a rigid wipe. */
const JITTER_MS = 24;
export const WORDMARK_GATHER_START_MS = I.restMs;
/** Every dot has landed in the word by now. */
export const WORDMARK_GATHER_END_MS = I.restMs + I.gatherStaggerMs + JITTER_MS + I.gatherDotMs;
export const WORDMARK_FALL_START_MS = I.leaveStartMs;
/** The fully formed, lit word holds at least this long before it breaks. */
export const WORDMARK_HOLD_MS = WORDMARK_FALL_START_MS - WORDMARK_GATHER_END_MS;
export const WORDMARK_FIRST_LANDING_MS = I.leaveStartMs + I.leaveDotMs;
export const WORDMARK_LAND_END_MS = I.leaveStartMs + I.leaveStaggerMs + JITTER_MS + I.leaveDotMs;
/** A landed dot flashes, rings out and cools into the ground over this span. */
const LAND_FADE_MS = 320;
const LAND_RING_MS = 300;
/** The last moment any cell is visible. */
export const WORDMARK_FADE_END_MS = WORDMARK_LAND_END_MS + LAND_FADE_MS;
const SEED_ALPHA = 0.26;
const FLIGHT_ALPHA = 0.72;
const FULL_ALPHA = 0.96;
const FLASH_MS = 130;
/** Streak samples behind a moving dot, one per this many ms of its own path. */
export const WORDMARK_TRAIL_STEPS = 4;
const TRAIL_STEP_MS = 13;

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));

function easeInOut(t: number): number {
  const u = clamp01(t);
  return u * u * (3 - 2 * u);
}

function easeOutCubic(t: number): number {
  return 1 - (1 - clamp01(t)) ** 3;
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
 * Places the Doto matrix on the stage. `static` is the calm-tier layout: the
 * same matrix, higher in the open sky, where it never collides with the
 * character or the dock.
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
  const cells: WordmarkPlacedCell[] = DOTO_WORDMARK.map((cell) => ({
    ...cell,
    x: originX + cell.col * pitch,
    y: originY + cell.row * pitch,
    dot,
  }));
  const margin = Math.round(pitch * 0.9) + 8;
  const boxTop = originY - dot * 0.5 - margin;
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
      top: boxTop,
      width: totalWidth + margin * 2,
      height: totalHeight + margin * 2,
    },
    canvas: { left: 0, top: 0, width: safeWidth, height: safeHeight },
  };
}

/** The arrival front, in Doto columns: the column whose dots are landing in the word now. */
export function wordmarkFront(timeMs: number): number {
  const t = (timeMs - I.restMs - I.gatherDotMs - JITTER_MS * 0.5) / Math.max(1, I.gatherStaggerMs);
  return Math.min(WORDMARK_COLUMNS + 2, Math.max(-2, t * (WORDMARK_COLUMNS - 1)));
}

export function wordmarkPhase(timeMs: number): WordmarkPhase {
  if (timeMs < WORDMARK_GATHER_END_MS) return "gather";
  if (timeMs < WORDMARK_FALL_START_MS) return "hold";
  if (timeMs < WORDMARK_LAND_END_MS) return "fall";
  if (timeMs < WORDMARK_FADE_END_MS) return "settle";
  return "done";
}

interface CellPath {
  readonly seedX: number; readonly seedY: number;
  readonly landX: number; readonly landY: number;
  readonly liftAt: number; readonly fallAt: number;
  readonly bulge: number; readonly arc: number; readonly drift: number;
}

/** Where one cell starts in the terrain, where it lands, and when it moves. */
function cellPath(cell: WordmarkPlacedCell, ground: WordmarkGround): CellPath {
  const width = Math.max(1, ground.hostWidth), height = Math.max(1, ground.hostHeight);
  const h1 = hash01(cell.col, cell.row), h2 = hash01(cell.col + 13, cell.row + 29);
  const h3 = hash01(cell.col + 71, cell.row + 7), h4 = hash01(cell.col + 5, cell.row + 101);
  const span = cell.col / Math.max(1, WORDMARK_COLUMNS - 1);
  const anchor = ground.anchor && Number.isFinite(ground.anchor.x) && Number.isFinite(ground.anchor.y)
    ? ground.anchor : { x: width * 0.64, y: height * 0.7 };
  const spread = clampBetween(width * 0.15, 90, 240);
  const angle = h3 * Math.PI * 2;
  const radius = spread * (0.18 + 0.82 * Math.sqrt(h4));
  return {
    seedX: clampBetween(cell.x + (h1 - 0.5) * width * 0.18, width * 0.04, width * 0.96),
    seedY: height * (0.6 + 0.3 * h2),
    landX: anchor.x + Math.cos(angle) * radius,
    landY: anchor.y + 10 + Math.sin(angle) * radius * 0.28,
    liftAt: I.restMs + I.gatherStaggerMs * span + JITTER_MS * h1,
    fallAt: I.leaveStartMs + I.leaveStaggerMs * span + JITTER_MS * h2,
    bulge: (h3 - 0.5) * 120,
    arc: 24 + 36 * h4,
    drift: (h1 - 0.5) * 48,
  };
}

/** The cell's screen position at `t` on its lift-word-fall path. */
function cellPosition(cell: WordmarkPlacedCell, path: CellPath, t: number): { x: number; y: number } {
  if (t < path.liftAt) return { x: path.seedX, y: path.seedY };
  if (t < path.liftAt + I.gatherDotMs) {
    // Ease out of the ground and into the word, on a sideways arc that lands at rest.
    const e = easeOutCubic((t - path.liftAt) / I.gatherDotMs);
    const swing = Math.sin(Math.PI * e);
    return {
      x: path.seedX + (cell.x - path.seedX) * e + path.bulge * swing,
      y: path.seedY + (cell.y - path.seedY) * e - path.arc * swing,
    };
  }
  if (t < path.fallAt) return { x: cell.x, y: cell.y };
  if (t < path.fallAt + I.leaveDotMs) {
    // Gravity: the drop starts at rest and accelerates into the ground.
    const u = (t - path.fallAt) / I.leaveDotMs;
    const e = u * u;
    return {
      x: cell.x + (path.landX - cell.x) * e + path.drift * Math.sin(Math.PI * u),
      y: cell.y + (path.landY - cell.y) * e,
    };
  }
  return { x: path.landX, y: path.landY };
}

/**
 * One cell of the shot, as a pure function of the visual clock:
 * - a faint seed glinting in the dim terrain,
 * - the lift: it fades up as it leaves the ground and flies into its place in
 *   the word, landing at rest with a short hot flash (the arrival front sweeps
 *   the word left to right, warm on the cap rows and cold on the baseline),
 * - the lit hold,
 * - the fall: it drops with gravity, heating toward the accent blue, and
 * - the landing: a flash and a ring on the ground, then it cools away.
 */
export function evaluateWordmark(
  cells: readonly WordmarkPlacedCell[],
  clock: WordmarkClock,
  ground: WordmarkGround = { hostWidth: 1440, hostHeight: 930 },
): WordmarkCellState[] {
  const t = Math.max(0, Number.isFinite(clock.timeMs) ? clock.timeMs : 0);
  const skipFade = 1 - clamp01(clock.skip ?? 0);
  return cells.map((cell) => {
    const path = cellPath(cell, ground);
    const { x, y } = cellPosition(cell, path, t);
    const arrivedAt = path.liftAt + I.gatherDotMs;
    const landedAt = path.fallAt + I.leaveDotMs;
    let alpha: number;
    let size = cell.dot;
    let lit = 0;
    let band = 0;
    let heat = 0;
    let moving = false;
    let landed = false;
    let ringRadius = 0;
    let ringAlpha = 0;
    if (t < path.liftAt) {
      alpha = SEED_ALPHA * clamp01(t / 220);
      size = cell.dot * 0.42;
    } else if (t < arrivedAt) {
      const u = (t - path.liftAt) / I.gatherDotMs;
      moving = true;
      alpha = SEED_ALPHA + (FLIGHT_ALPHA - SEED_ALPHA) * easeInOut(u / 0.4);
      size = cell.dot * (0.42 + 0.58 * easeOutCubic(u));
    } else if (t < landedAt) {
      lit = 1;
      const flash = Math.exp(-(t - arrivedAt) / FLASH_MS);
      band = flash;
      alpha = FULL_ALPHA;
      size = cell.dot * (1 + 0.32 * flash);
      if (t >= path.fallAt) {
        const u = (t - path.fallAt) / I.leaveDotMs;
        moving = true;
        heat = u;
        size = cell.dot * (1 - 0.3 * u);
      }
    } else {
      const k = (t - landedAt) / LAND_FADE_MS;
      landed = true;
      lit = 1;
      heat = 1 - clamp01(k);
      band = Math.exp(-(t - landedAt) / 90);
      alpha = FULL_ALPHA * (1 - easeOutCubic(k));
      size = cell.dot * (0.7 - 0.3 * clamp01(k)) * (1 + 0.5 * band);
      const r = clamp01((t - landedAt) / LAND_RING_MS);
      ringRadius = cell.dot * (0.6 + 3.4 * easeOutCubic(r));
      ringAlpha = r < 1 ? 0.6 * (1 - r) * (1 - r) : 0;
    }
    return {
      ...cell,
      x,
      y,
      size,
      alpha: alpha * skipFade,
      lit,
      band,
      heat,
      moving,
      landed,
      ringRadius,
      ringAlpha: ringAlpha * skipFade,
    };
  });
}

/** Streak samples for a moving cell: its own earlier positions, newest first. */
export function wordmarkTrail(cell: WordmarkPlacedCell, timeMs: number, ground: WordmarkGround): Array<{ x: number; y: number }> {
  const path = cellPath(cell, ground);
  const samples: Array<{ x: number; y: number }> = [];
  for (let step = 1; step <= WORDMARK_TRAIL_STEPS; step++) {
    const at = timeMs - step * TRAIL_STEP_MS;
    const lifting = at >= path.liftAt && at < path.liftAt + I.gatherDotMs;
    const falling = at >= path.fallAt && at < path.fallAt + I.leaveDotMs;
    if (!lifting && !falling) break;
    samples.push(cellPosition(cell, path, at));
  }
  return samples;
}

export function evaluatePlacedWordmark(
  layout: WordmarkLayout,
  clock: WordmarkClock,
  anchor: { x: number; y: number } | null = null,
): WordmarkCellState[] {
  return evaluateWordmark(layout.cells, clock, { hostWidth: layout.hostWidth, hostHeight: layout.hostHeight, anchor });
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
  /** The world's accent: the heat of a falling dot and its landing ring. */
  readonly accent: Rgba;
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
  accent?: Rgba;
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
    accent: input.accent ?? (input.light ? { r: 0, g: 120, b: 212, a: 1 } : { r: 57, g: 154, b: 249, a: 1 }),
  };
}

/** Final ink of one cell for its state (alpha is carried separately). */
export function wordmarkCellColour(palette: WordmarkPalette, state: WordmarkCellState): Rgba {
  let colour = mixRgba(palette.dim, palette.rows[state.row] ?? palette.ink, state.lit);
  if (state.heat > 0.01) colour = mixRgba(colour, palette.accent, state.heat * 0.7);
  if (state.band > 0.01) colour = mixRgba(colour, state.heat > 0.01 ? palette.ink : palette.hot, state.band * (palette.light ? 0.45 : 0.6));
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
  const accentRaw = style.getPropertyValue("--accent").trim();
  const accent = parseColor(light ? (accentRaw || "#0078d4") : mixOklch(accentRaw && accentRaw.startsWith("#") ? accentRaw : "#0078d4", "#ffffff", 0.22));
  const palette = buildWordmarkPalette({ light, ink, warm, cold, terrain, accent });
  tokenCache = { theme: resolved, palette };
  return palette;
}

function stats(active: boolean, phase: WordmarkPhase, timeMs: number, cells: number, lit: number,
  visible: number, landed: number, front: number, firstFullAt: number | null): WordmarkStats {
  return { active, phase, cells, lit, visible, landed, front, timeMs, firstFullAt };
}

export interface WordmarkPainter {
  /** `anchor`: the island's projected top centre in host pixels, where the fall lands. */
  paint(intro: WorldIntroFrame, anchor?: { x: number; y: number } | null): WordmarkStats;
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
    canvasLeft = Math.round(layout.canvas.left * dpr) / dpr;
    canvasTop = Math.round(layout.canvas.top * dpr) / dpr;
    const pixelWidth = Math.max(1, Math.round(layout.canvas.width * dpr));
    const pixelHeight = Math.max(1, Math.round(layout.canvas.height * dpr));
    if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
    if (canvas.height !== pixelHeight) canvas.height = pixelHeight;
    canvas.style.left = `${canvasLeft}px`;
    canvas.style.top = `${canvasTop}px`;
    canvas.style.width = `${pixelWidth / dpr}px`;
    canvas.style.height = `${pixelHeight / dpr}px`;
  }

  syncCanvasSize();

  function paint(intro: WorldIntroFrame, anchor: { x: number; y: number } | null = null): WordmarkStats {
    if (disposed) return stats(false, "done", intro.timeMs, WORDMARK_CELL_COUNT, 0, 0, 0, 0, firstFullAt);
    const context = canvas.getContext("2d");
    if (context) {
      context.setTransform(1, 0, 0, 1, 0, 0);
      context.clearRect(0, 0, canvas.width, canvas.height);
    }
    if (!intro.active) {
      return stats(false, "done", intro.timeMs, WORDMARK_CELL_COUNT, 0, 0, 0, wordmarkFront(intro.timeMs), firstFullAt);
    }

    const dots = evaluatePlacedWordmark(layout, { timeMs: intro.timeMs, skip: intro.skip }, anchor);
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
    const ground = { hostWidth: layout.hostWidth, hostHeight: layout.hostHeight, anchor };

    // The arrival front's light: a narrow warm field around the column that is
    // landing in the word, clipped to the word's box.
    const bandFade = 1 - clamp01((intro.timeMs - WORDMARK_GATHER_END_MS) / 120);
    if (intro.timeMs >= WORDMARK_GATHER_START_MS + I.gatherDotMs * 0.6 && bandFade > 0 && intro.skip < 1) {
      const frontDevice = (layout.originX + front * layout.pitch - canvasLeft) * dpr;
      const left = Math.max((layout.bounds.left - canvasLeft) * dpr, frontDevice - layout.pitch * 7 * dpr);
      const right = Math.min((layout.bounds.left + layout.bounds.width - canvasLeft) * dpr, frontDevice + layout.pitch * 3 * dpr);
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

    const accent = palette.accent;
    for (const dot of dots) {
      // The landing ring: one thin accent circle spreading on the ground.
      if (dot.ringAlpha > 0.004) {
        context.strokeStyle = `rgba(${accent.r}, ${accent.g}, ${accent.b}, ${dot.ringAlpha.toFixed(4)})`;
        context.lineWidth = Math.max(1, dot.dot * 0.16 * dpr);
        context.beginPath();
        context.ellipse((dot.x - canvasLeft) * dpr, (dot.y - canvasTop) * dpr,
          dot.ringRadius * dpr, dot.ringRadius * 0.42 * dpr, 0, 0, Math.PI * 2);
        context.stroke();
      }
    }
    for (const dot of dots) {
      if (dot.alpha <= 0.004) continue;
      const ink = wordmarkCellColour(palette, dot);
      const sizePx = Math.max(1, Math.round(dot.size * dpr));
      const cx = Math.round((dot.x - canvasLeft) * dpr);
      const cy = Math.round((dot.y - canvasTop) * dpr);
      if (dot.moving) {
        // A streak of the dot's own path: shrinking, fading copies behind it.
        const trail = wordmarkTrail(dot, intro.timeMs, ground);
        trail.forEach((point, index) => {
          const fade = (1 - (index + 1) / (trail.length + 1)) * 0.5;
          context.fillStyle = `rgba(${ink.r}, ${ink.g}, ${ink.b}, ${(dot.alpha * fade).toFixed(4)})`;
          context.beginPath();
          context.arc((point.x - canvasLeft) * dpr, (point.y - canvasTop) * dpr,
            Math.max(0.5, sizePx * 0.5 * (1 - 0.14 * (index + 1))), 0, Math.PI * 2);
          context.fill();
        });
      }
      const glow = Math.max(dot.band, dot.heat * 0.6);
      if (!palette.light && glow > 0.02) {
        const halo = dot.heat > dot.band ? accent : palette.hot;
        context.fillStyle = `rgba(${halo.r}, ${halo.g}, ${halo.b}, ${(0.12 * glow * dot.alpha).toFixed(4)})`;
        context.beginPath();
        context.arc(cx, cy, Math.max(1, sizePx * 1.6), 0, Math.PI * 2);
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
