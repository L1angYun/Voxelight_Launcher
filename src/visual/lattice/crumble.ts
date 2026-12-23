// SPDX-License-Identifier: GPL-3.0-only
import { MOTION, motionDuration, type MotionTier } from "../../design/motion";
import { seededRandom } from "./dots";
import "./crumble.css";

/** One pixel of a removed row, in CSS pixels. */
export const CRUMBLE_CELL = 3;
/** A long batch breaks its first rows in view; the others fade before they close up. */
const MAX_ROWS = 12;
const MAX_PIECES = 2400;
/** The row fades out over this distance behind the light. */
const EDGE = 30;
/** Fainter samples are the soft edges of letters. */
const MIN_INK = 34;

export interface Ink { width: number; height: number; data: ArrayLike<number> }

interface Piece { x: number; y: number; vx: number; vy: number; at: number; life: number; size: number; colour: string }

/**
 * Turns the inked samples of a row into pieces. Each leaves when the light
 * passes it, from the row's start to its end. A crowded row gives up samples
 * evenly rather than losing one side.
 */
export function breakIntoPieces(ink: Ink, origin: { x: number; y: number }, startMs: number, budget: number, random: () => number): Piece[] {
  const cells: number[] = [];
  for (let cell = 0; cell < ink.width * ink.height; cell += 1) if (ink.data[cell * 4 + 3] > MIN_INK) cells.push(cell);
  const share = Math.min(1, budget / Math.max(1, cells.length));
  return cells.filter(() => share === 1 || random() < share).map(cell => {
    const column = cell % ink.width, row = Math.floor(cell / ink.width), at = cell * 4;
    return {
      x: origin.x + (column + .5) * CRUMBLE_CELL,
      y: origin.y + (row + .5) * CRUMBLE_CELL,
      vx: -(16 + random() * 92), vy: -(24 + random() * 96),
      at: startMs + MOTION.crumble.waveMs * (column + .5) / ink.width + random() * 50,
      life: MOTION.crumble.pieceMs * (.62 + random() * .38),
      size: CRUMBLE_CELL + (random() < .16 ? 1.5 : 0),
      colour: `rgb(${ink.data[at]} ${ink.data[at + 1]} ${ink.data[at + 2]} / ${Math.min(1, ink.data[at + 3] / 255 + .18).toFixed(2)})`,
    };
  });
}

function drawIcon(ctx: CanvasRenderingContext2D, svg: SVGSVGElement, box: DOMRect) {
  const style = getComputedStyle(svg);
  if (style.stroke === "none") return;
  ctx.strokeStyle = style.stroke;
  ctx.lineWidth = Number.parseFloat(style.strokeWidth) || 2;
  for (const shape of svg.querySelectorAll<SVGPathElement>("path")) {
    const matrix = shape.getScreenCTM();
    if (!matrix) continue;
    ctx.save();
    ctx.transform(matrix.a, matrix.b, matrix.c, matrix.d, matrix.e - box.left, matrix.f - box.top);
    ctx.stroke(new Path2D(shape.getAttribute("d") ?? ""));
    ctx.restore();
  }
}

/** The row's own ink, one sample per piece: its icon, words and controls in their colours. */
function sampleInk(row: HTMLElement, box: DOMRect): Ink | null {
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.ceil(box.width / CRUMBLE_CELL));
  canvas.height = Math.max(1, Math.ceil(box.height / CRUMBLE_CELL));
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  ctx.scale(1 / CRUMBLE_CELL, 1 / CRUMBLE_CELL);
  for (const node of row.querySelectorAll<HTMLElement | SVGSVGElement>("*")) {
    const rect = node.getBoundingClientRect();
    if (!rect.width || !rect.height || node.closest(".sr-only")
      || !node.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const x = rect.left - box.left, y = rect.top - box.top;
    if (node instanceof HTMLImageElement) {
      if (node.complete && node.naturalWidth) ctx.drawImage(node, x, y, rect.width, rect.height);
      continue;
    }
    if (node instanceof SVGSVGElement) drawIcon(ctx, node, box);
    if (!(node instanceof HTMLElement)) continue;
    const style = getComputedStyle(node);
    ctx.fillStyle = style.backgroundColor;
    ctx.beginPath();
    ctx.roundRect(x, y, rect.width, rect.height, Math.min(rect.height / 2, Number.parseFloat(style.borderTopLeftRadius) || 0));
    ctx.fill();
    for (const child of node.childNodes) {
      const text = child.nodeType === Node.TEXT_NODE ? child.textContent?.trim() : "";
      if (!text) continue;
      const range = document.createRange();
      range.selectNodeContents(child);
      const line = range.getClientRects()[0];
      if (!line) continue;
      ctx.save();
      ctx.beginPath();
      ctx.rect(x, y, rect.width, rect.height);
      ctx.clip();
      ctx.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
      ctx.textBaseline = "middle";
      ctx.fillStyle = style.color;
      ctx.fillText(text, line.left - box.left, line.top - box.top + line.height / 2);
      ctx.restore();
    }
  }
  try { return ctx.getImageData(0, 0, canvas.width, canvas.height); } catch { return null; }
}

/** The height at which a list comes into view: below its scroller's top and whatever sticks there. */
function visibleFrom(list: HTMLElement | null): number {
  let top = 0;
  for (let node = list; node; node = node.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(node).overflowY)) return Math.max(top, node.getBoundingClientRect().top);
    for (let before = node.previousElementSibling; before; before = before.previousElementSibling) {
      if (getComputedStyle(before).position === "sticky") top = Math.max(top, before.getBoundingClientRect().bottom);
    }
  }
  return top;
}

/** Columns of lattice dots: the light that takes the row apart. */
function drawLight(ctx: CanvasRenderingContext2D, box: DOMRect, wave: number, dpr: number) {
  const x = box.left + box.width * wave;
  const strength = Math.min(1, Math.sin(Math.PI * wave) * 1.8);
  [1, .6, .32, .14].forEach((share, column) => {
    const size = (column ? 4 : 5) / 2;
    for (let y = box.top + 5; y < box.bottom - 3; y += 6) {
      const middle = 1 - Math.abs((y - box.top) / box.height - .5) * 1.7;
      ctx.globalAlpha = Math.max(0, strength * middle * share);
      ctx.fillRect(Math.round((x - column * 6) * dpr) / dpr, Math.round(y * dpr) / dpr, size, size);
    }
  });
}

/**
 * Removed rows fall apart into their own pixels behind a light that runs along
 * them, and what stands below closes up. The rows must still be in the
 * document; `onClosed` runs once their places are gone, while the last pieces
 * still fall. The returned function puts the rows back as they were, because a
 * file that returned under the same name takes over its old row. Until the
 * places are gone it also stops the effect.
 */
function crumble(rows: readonly HTMLElement[], onClosed: () => void): () => void {
  const { waveMs, pieceMs, rowStepMs, stepsMs, closeMs } = MOTION.crumble;
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d");
  if (!ctx || !rows.length || typeof rows[0].animate !== "function") {
    onClosed();
    return () => {};
  }
  const width = window.innerWidth, height = window.innerHeight, dpr = window.devicePixelRatio || 1;
  canvas.width = Math.round(width * dpr);
  canvas.height = Math.round(height * dpr);
  canvas.className = "vx-crumble";
  canvas.setAttribute("aria-hidden", "true");
  const accent = getComputedStyle(document.documentElement).getPropertyValue("--accent-ink");
  const random = seededRandom(rows.length);

  const boxes = rows.map(row => row.getBoundingClientRect());
  const top = visibleFrom(rows[0].parentElement);
  const onScreen = boxes.flatMap((box, index) => box.width > 0 && box.bottom > top && box.top < height ? [index] : []).slice(0, MAX_ROWS);
  const rowStep = Math.min(rowStepMs, stepsMs / Math.max(1, onScreen.length - 1));
  const broken = onScreen.map((index, turn) => {
    const row = rows[index], box = boxes[index], startMs = turn * rowStep;
    const ink = sampleInk(row, box);
    const opacity = getComputedStyle(row).opacity;
    return { row, box, startMs, opacity: Number(opacity), pieces: ink ? breakIntoPieces(ink, { x: box.left, y: box.top }, startMs, MAX_PIECES / onScreen.length, random) : [] };
  });
  // The places close together, once the last light is through: nothing moves under it.
  const lastWaveMs = broken.length ? (broken.length - 1) * rowStep + waveMs : 0;
  const seen = new Set(onScreen);
  const animations = rows.flatMap((row, index) => {
    const start = { height: `${boxes[index].height}px`, minHeight: `${boxes[index].height}px`, overflow: "clip" };
    const end = { height: "0px", minHeight: "0px", paddingBlock: "0px", borderBlockWidth: "0px", overflow: "clip" };
    const close = row.animate([start, end], {
      duration: closeMs, delay: lastWaveMs, easing: `cubic-bezier(${MOTION.ease.join(",")})`, fill: "both",
    });
    if (seen.has(index)) return [close];
    return [close, row.animate([{ opacity: getComputedStyle(row).opacity }, { opacity: 0 }], {
      duration: Math.min(lastWaveMs, waveMs), easing: `cubic-bezier(${MOTION.easeExit.join(",")})`, fill: "both",
    })];
  });
  const styles = broken.map(({ row }) => row.getAttribute("style"));
  for (const { row, box, opacity } of broken) {
    const length = box.width + EDGE;
    // The waiting row may still be dimmed or on its way back: hold it there.
    row.style.opacity = String(opacity);
    // Opaque from the light on; the light pushes the faded side in from the start.
    row.style.maskImage = `linear-gradient(to left, #000 ${box.width}px, transparent ${length}px)`;
    row.style.maskRepeat = "no-repeat";
    row.style.maskSize = `${length * 2}px 100%`;
    row.style.maskPosition = `${-length - EDGE}px 0`;
  }
  // Beside the page and under its notices, which the pieces must not cover.
  (document.querySelector(".vx-glass-content") ?? document.body).append(canvas);

  const startedAt = performance.now();
  let last = startedAt, frame = 0, closed = false, stopped = false, drift = 0;
  const finish = () => {
    stopped = true;
    cancelAnimationFrame(frame);
    canvas.remove();
  };
  const paint = (now: number) => {
    if (stopped) return;
    const elapsed = now - startedAt, step = Math.max(0, Math.min(.04, (now - last) / 1000));
    last = now;
    // The list can scroll or move while the pieces fall.
    if (broken.length && broken[0].row.isConnected) drift = broken[0].row.getBoundingClientRect().top - broken[0].box.top;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.save();
    ctx.beginPath();
    ctx.rect(0, top * dpr, canvas.width, canvas.height);
    ctx.clip();
    ctx.setTransform(dpr, 0, 0, dpr, 0, drift * dpr);
    for (const { row, box, startMs, opacity, pieces } of broken) {
      const wave = Math.max(0, Math.min(1, (elapsed - startMs) / waveMs));
      row.style.maskPosition = `${wave * (box.width + EDGE) - box.width - 2 * EDGE}px 0`;
      if (wave > 0 && wave < 1) {
        ctx.fillStyle = accent;
        drawLight(ctx, box, wave, dpr);
      }
      for (const piece of pieces) {
        const age = elapsed - piece.at;
        if (age < 0 || age > piece.life) continue;
        piece.vx *= 1 - 1.6 * step;
        piece.vy += 380 * step;
        piece.x += piece.vx * step;
        piece.y += piece.vy * step;
        const gone = age / piece.life, size = piece.size * (1 - gone * .55);
        ctx.globalAlpha = (1 - gone * gone) * opacity;
        ctx.fillStyle = piece.colour;
        ctx.fillRect(Math.round((piece.x - size / 2) * dpr) / dpr, Math.round((piece.y - size / 2) * dpr) / dpr, size, size);
      }
    }
    ctx.restore();
    if (!closed && elapsed >= lastWaveMs + closeMs) {
      closed = true;
      onClosed();
    }
    if (closed && elapsed > lastWaveMs + 50 + pieceMs) finish();
    else frame = requestAnimationFrame(paint);
  };
  frame = requestAnimationFrame(paint);
  return () => {
    if (!closed) finish();
    for (const animation of animations) animation.cancel();
    broken.forEach(({ row }, index) => {
      const style = styles[index];
      if (style === null) row.removeAttribute("style"); else row.setAttribute("style", style);
    });
  };
}

/**
 * Sees deleted rows off, then calls `onGone` so that they can leave the
 * document. Lite only fades them; reduced motion lets them go at once.
 */
export function dismissRows(rows: readonly HTMLElement[], tier: MotionTier, onGone: () => void): () => void {
  if (tier === "full") return crumble(rows, onGone);
  if (tier === "none" || !rows.length || typeof rows[0].animate !== "function") {
    onGone();
    return () => {};
  }
  let current = true;
  const fades = rows.map(row => row.animate([{ opacity: getComputedStyle(row).opacity }, { opacity: 0 }], {
    duration: motionDuration(tier, "content") * 1000, easing: `cubic-bezier(${MOTION.easeExit.join(",")})`, fill: "forwards",
  }));
  void Promise.allSettled(fades.map(fade => fade.finished)).then(() => { if (current) onGone(); });
  return () => {
    current = false;
    for (const fade of fades) fade.cancel();
  };
}
