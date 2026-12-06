// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";

export type IntroStage = "off" | "pending" | "word" | "world" | "character" | "console" | "skip";

export interface GlyphCell {
  col: number;
  row: number;
  x: number;
  y: number;
}

export interface WordmarkLayout {
  originX: number;
  originY: number;
  columns: number;
  rows: number;
  cells: readonly GlyphCell[];
  bounds: { left: number; top: number; width: number; height: number };
}

export interface WordmarkDotState {
  col: number;
  row: number;
  x: number;
  y: number;
  size: number;
  radius: number;
  alpha: number;
  inkMix: number;
  accentMix: number;
  glow: number;
}

const GLYPHS: Record<string, { width: number; rows: readonly string[] }> = {
  V: { width: 5, rows: ["10001", "10001", "10001", "01010", "01010", "00100", "00100"] },
  O: { width: 5, rows: ["01110", "10001", "10001", "10001", "10001", "10001", "01110"] },
  X: { width: 5, rows: ["10001", "10001", "01010", "00100", "01010", "10001", "10001"] },
  E: { width: 5, rows: ["11111", "10000", "10000", "11110", "10000", "10000", "11111"] },
  L: { width: 5, rows: ["10000", "10000", "10000", "10000", "10000", "10000", "11111"] },
  I: { width: 3, rows: ["111", "010", "010", "010", "010", "010", "111"] },
  G: { width: 5, rows: ["01110", "10001", "10000", "10111", "10001", "10001", "01111"] },
  H: { width: 5, rows: ["10001", "10001", "10001", "11111", "10001", "10001", "10001"] },
  T: { width: 5, rows: ["11111", "00100", "00100", "00100", "00100", "00100", "00100"] },
};

const WORD = "VOXELIGHT";
const ROWS = 7;
const BACKDROP_PITCH_PX = 22;
const WORDMARK_MARGIN_PX = 8;

const TEMPLATE_CELLS: readonly { col: number; row: number }[] = (() => {
  const list: { col: number; row: number }[] = [];
  let cursor = 0;
  for (let index = 0; index < WORD.length; index++) {
    const glyph = GLYPHS[WORD[index]];
    for (let row = 0; row < ROWS; row++) {
      const line = glyph.rows[row];
      for (let col = 0; col < glyph.width; col++) {
        if (line[col] === "1") list.push({ col: cursor + col, row });
      }
    }
    cursor += glyph.width + (index < WORD.length - 1 ? 1 : 0);
  }
  return list;
})();

export const WORDMARK_COLUMNS = 51;
export const WORDMARK_ROWS = ROWS;
export const WORDMARK_CELL_COUNT = TEMPLATE_CELLS.length;

function clamp(value: number, min = 0, max = 1): number {
  return Math.min(max, Math.max(min, value));
}

function cubicBezier(p1x: number, p1y: number, p2x: number, p2y: number, x: number): number {
  if (x <= 0) return 0;
  if (x >= 1) return 1;
  const sampleX = (u: number) => 3 * (1 - u) * (1 - u) * u * p1x + 3 * (1 - u) * u * u * p2x + u * u * u;
  const sampleY = (u: number) => 3 * (1 - u) * (1 - u) * u * p1y + 3 * (1 - u) * u * u * p2y + u * u * u;
  let lo = 0;
  let hi = 1;
  let mid = x;
  for (let i = 0; i < 16; i++) {
    mid = (lo + hi) * 0.5;
    const est = sampleX(mid);
    if (Math.abs(est - x) < 1e-6) break;
    if (est < x) lo = mid;
    else hi = mid;
  }
  return sampleY(mid);
}

const easeForm = (t: number) => cubicBezier(0.22, 1, 0.36, 1, t);
const easeSweep = (t: number) => cubicBezier(MOTION.easeInOut[0], MOTION.easeInOut[1], MOTION.easeInOut[2], MOTION.easeInOut[3], t);
const easeLeave = (t: number) => cubicBezier(MOTION.easeExit[0], MOTION.easeExit[1], MOTION.easeExit[2], MOTION.easeExit[3], t);

export function layoutWordmark(hostWidth: number, hostHeight: number): WordmarkLayout {
  const pitch = MOTION.intro.pitchPx;
  const dot = MOTION.intro.dotPx;
  const halfDot = dot * 0.5;
  const halfBackdrop = BACKDROP_PITCH_PX * 0.5;
  const desiredOriginX = hostWidth * 0.5 - ((WORDMARK_COLUMNS - 1) * 0.5) * pitch;
  const desiredOriginY = hostHeight * 0.4 - ((WORDMARK_ROWS - 1) * 0.5) * pitch;
  const originX = halfBackdrop + BACKDROP_PITCH_PX * Math.round((desiredOriginX - halfBackdrop) / BACKDROP_PITCH_PX);
  const originY = halfBackdrop + BACKDROP_PITCH_PX * Math.round((desiredOriginY - halfBackdrop) / BACKDROP_PITCH_PX);
  const cells = TEMPLATE_CELLS.map(({ col, row }) => ({
    col,
    row,
    x: originX + col * pitch,
    y: originY + row * pitch,
  }));
  const width = (WORDMARK_COLUMNS - 1) * pitch + dot;
  const height = (WORDMARK_ROWS - 1) * pitch + dot;
  return {
    originX,
    originY,
    columns: WORDMARK_COLUMNS,
    rows: WORDMARK_ROWS,
    cells,
    bounds: {
      left: originX - halfDot - WORDMARK_MARGIN_PX,
      top: originY - halfDot - WORDMARK_MARGIN_PX,
      width: width + WORDMARK_MARGIN_PX * 2,
      height: height + WORDMARK_MARGIN_PX * 2,
    },
  };
}

export function evaluateDot(cell: GlyphCell, tMs: number, skipElapsedMs?: number): WordmarkDotState {
  const {
    restMs, dotMs, formStaggerMs, sweepStartMs, sweepMs,
    leaveStartMs, leaveDotMs, leaveStaggerMs,
    dotPx, restDotPx, inkAlpha, accentRest,
  } = MOTION.intro;

  const s = (cell.col + 0.5 * cell.row) / 53;
  const formStart = restMs + formStaggerMs * s;
  const formEnd = formStart + dotMs;
  const leaveStart = leaveStartMs + leaveStaggerMs * s;
  const leaveEnd = leaveStart + leaveDotMs;

  let size: number = restDotPx;
  let radius: number = restDotPx * 0.5;
  let alpha = 0;
  let inkMix = 0;
  let accentMix = 0;
  let glow = 0;

  if (tMs >= restMs && tMs < leaveStart) {
    if (tMs < formEnd) {
      const u = easeForm(clamp((tMs - formStart) / dotMs));
      size = restDotPx + (dotPx - restDotPx) * u;
      radius = (size * 0.5) + (1 - size * 0.5) * u;
      alpha = inkAlpha * u;
      inkMix = u;
    } else {
      size = dotPx;
      radius = 1;
      alpha = inkAlpha;
      inkMix = 1;
    }
  } else if (tMs >= leaveStart && tMs <= leaveEnd) {
    const u = easeLeave(clamp((tMs - leaveStart) / leaveDotMs));
    size = dotPx + (restDotPx - dotPx) * u;
    radius = 1 + (size * 0.5 - 1) * u;
    inkMix = 1 - u;
    const rawLeaveProgress = clamp((tMs - leaveStart) / leaveDotMs);
    const fadeOut = rawLeaveProgress <= 0.75 ? 0 : (rawLeaveProgress - 0.75) / 0.25;
    alpha = inkAlpha * (1 - fadeOut);
  }

  if (tMs >= sweepStartMs && tMs <= leaveEnd) {
    const sweepT = clamp((tMs - sweepStartMs) / sweepMs);
    const center = -6 + (57 - -6) * easeSweep(sweepT);
    const w = tMs < leaveStart ? Math.exp(-(((cell.col - center) / 2.5) ** 2)) : 0;
    const passed = clamp((center - cell.col) / 3);
    const holdAccent = Math.max(w, accentRest * passed);
    accentMix = tMs < leaveStart ? holdAccent : holdAccent * inkMix;
    glow = w;
  }

  if (skipElapsedMs !== undefined) {
    const skipFade = 1 - easeLeave(clamp(skipElapsedMs / MOTION.intro.skipMs));
    alpha *= skipFade;
    glow *= skipFade;
  }

  return {
    col: cell.col,
    row: cell.row,
    x: cell.x,
    y: cell.y,
    size,
    radius,
    alpha,
    inkMix,
    accentMix,
    glow,
  };
}

export function evaluateWordmark(cells: readonly GlyphCell[], tMs: number, skipElapsedMs?: number): WordmarkDotState[] {
  return cells.map((cell) => evaluateDot(cell, tMs, skipElapsedMs));
}

/**
 * The console reveal (the 300 ms dock rise and the character fade) starts on the
 * first paint after the `console` stage publishes. The launch flag may only turn
 * off once those surfaces are fully opaque, so the stage holds for the reveal
 * span plus three compositor frames at 60 Hz. Until then a fully painted console
 * can be sampled (the Home contrast harness and a real user see the same state).
 */
export const CONSOLE_REVEAL_SETTLE_MS = 48;

export function introStageAt(tMs: number, coldConsolePaintAtMs: number = MOTION.intro.consoleStartMs): Exclude<IntroStage, "pending" | "skip"> {
  if (tMs < MOTION.intro.worldStartMs) return "word";
  if (tMs < MOTION.intro.characterStartMs) return "world";
  if (tMs < MOTION.intro.consoleStartMs) return "character";
  const consoleDurationMs = MOTION.intro.endMs - MOTION.intro.consoleStartMs + CONSOLE_REVEAL_SETTLE_MS;
  if (tMs < Math.min(coldConsolePaintAtMs + consoleDurationMs, MOTION.intro.deadlineMs)) return "console";
  return "off";
}

export function wordmarkActiveAt(tMs: number, skipElapsedMs?: number): boolean {
  if (skipElapsedMs !== undefined) return skipElapsedMs < MOTION.intro.skipMs;
  return tMs <= MOTION.intro.leaveStartMs + MOTION.intro.leaveStaggerMs + MOTION.intro.leaveDotMs;
}

/**
 * The Home reveal surfaces stay warm for every stage that is still revealing:
 * pending/word/world keep them painted behind the wordmark, and the console,
 * skip and their tails are where the 240-300 ms ramps actually run. The hint
 * may only be released once the intro flag is off, never at an intermediate
 * stage boundary.
 */
export function introKeepsHomeWarm(stage: IntroStage): boolean {
  return stage !== "off";
}
