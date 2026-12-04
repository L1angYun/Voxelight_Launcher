// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import { parseColor } from "../../design/color";
import { getColourSample } from "../../design/colourStore";
import { evaluateWordmark, layoutWordmark, wordmarkActiveAt, type WordmarkLayout } from "./introTimeline";

interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

function mixChannel(a: number, b: number, t: number): number {
  return Math.round(a + (b - a) * t);
}

/**
 * The wordmark's ink and lattice colours are theme tokens; they are read once
 * per theme instead of every frame. The accent comes from the colour store's
 * 450 ms OKLCH mixer, so the intro wordmark lands on the same frame as the
 * button fill and the sky.
 */
let tokenCache: { theme: string; latticeDot: Rgba; ink: Rgba } | null = null;

function readWordmarkTokens(): { dark: boolean; latticeDot: Rgba; ink: Rgba } {
  const theme = document.documentElement.dataset.theme === "light" ? "light" : "dark";
  const dark = theme !== "light";
  if (tokenCache?.theme === theme) return { dark, ...tokenCache };
  const style = getComputedStyle(document.documentElement);
  const latticeDot = parseColor(
    style.getPropertyValue("--lattice-dot").trim()
      || style.getPropertyValue("--lattice-dot-macro").trim()
      || (dark ? "rgb(236 231 218 / .12)" : "rgb(36 37 34 / .12)"),
  );
  const ink = parseColor(
    style.getPropertyValue("--text-primary").trim()
      || (dark ? "#efede9" : "#202328"),
  );
  tokenCache = { theme, latticeDot, ink };
  return { dark, latticeDot, ink };
}

function readWordmarkPalette(nowMs: number) {
  const tokens = readWordmarkTokens();
  const accent = parseColor(getColourSample(nowMs).scale.base);
  return { ...tokens, accent };
}

function drawRoundedRect(
  context: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
) {
  const r = Math.min(radius, width * 0.5, height * 0.5);
  context.beginPath();
  if (typeof context.roundRect === "function") {
    context.roundRect(x, y, width, height, r);
    return;
  }
  context.moveTo(x + r, y);
  context.lineTo(x + width - r, y);
  context.quadraticCurveTo(x + width, y, x + width, y + r);
  context.lineTo(x + width, y + height - r);
  context.quadraticCurveTo(x + width, y + height, x + width - r, y + height);
  context.lineTo(x + r, y + height);
  context.quadraticCurveTo(x, y + height, x, y + height - r);
  context.lineTo(x, y + r);
  context.quadraticCurveTo(x, y, x + r, y);
  context.closePath();
}

export interface WordmarkPainter {
  paintAt(tMs: number, skipElapsedMs?: number): boolean;
  resize(hostWidth: number, hostHeight: number): void;
  start(t0Ms: number): void;
  beginSkip(nowMs: number): void;
  dispose(): void;
}

export function createWordmarkPainter(host: HTMLElement, hostWidth: number, hostHeight: number): WordmarkPainter {
  const canvas = document.createElement("canvas");
  canvas.className = "world-scene__wordmark";
  canvas.setAttribute("aria-hidden", "true");
  host.append(canvas);

  let layout: WordmarkLayout = layoutWordmark(hostWidth, hostHeight);
  let dpr = Math.max(1, window.devicePixelRatio || 1);
  let canvasLeft = 0;
  let canvasTop = 0;
  let raf: number | null = null;
  let startTime: number | null = null;
  let skipStart: number | null = null;
  let disposed = false;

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

  function paintAt(tMs: number, skipElapsedMs?: number): boolean {
    if (disposed) return false;
    const context = canvas.getContext("2d");
    if (!context) return false;
    const active = wordmarkActiveAt(tMs, skipElapsedMs);
    context.setTransform(1, 0, 0, 1, 0, 0);
    context.clearRect(0, 0, canvas.width, canvas.height);
    if (!active) return false;

    const palette = readWordmarkPalette(performance.now());
    const dots = evaluateWordmark(layout.cells, tMs, skipElapsedMs);
    const oddHoldPx = Math.round(MOTION.intro.dotPx * dpr) % 2 === 1;
    const snapCenter = (cssCoord: number) => oddHoldPx
      ? Math.round(cssCoord * dpr - 0.5) + 0.5
      : Math.round(cssCoord * dpr);

    for (const dot of dots) {
      if (dot.alpha <= 0.001) continue;
      const baseR = mixChannel(palette.latticeDot.r, palette.ink.r, dot.inkMix);
      const baseG = mixChannel(palette.latticeDot.g, palette.ink.g, dot.inkMix);
      const baseB = mixChannel(palette.latticeDot.b, palette.ink.b, dot.inkMix);
      const r = mixChannel(baseR, palette.accent.r, dot.accentMix);
      const g = mixChannel(baseG, palette.accent.g, dot.accentMix);
      const b = mixChannel(baseB, palette.accent.b, dot.accentMix);

      const cx = snapCenter(dot.x - canvasLeft);
      const cy = snapCenter(dot.y - canvasTop);
      const sizePx = dot.size * dpr;
      const radiusPx = dot.radius * dpr;

      context.save();
      context.fillStyle = `rgba(${r}, ${g}, ${b}, ${dot.alpha.toFixed(4)})`;
      if (palette.dark && dot.glow > 0.001) {
        context.shadowBlur = 6 * dpr;
        context.shadowColor = `rgba(${palette.accent.r}, ${palette.accent.g}, ${palette.accent.b}, ${(0.4 * dot.glow).toFixed(4)})`;
      }
      drawRoundedRect(context, cx - sizePx * 0.5, cy - sizePx * 0.5, sizePx, sizePx, radiusPx);
      context.fill();
      context.restore();
    }
    return true;
  }

  function stopLoop() {
    if (raf !== null) {
      cancelAnimationFrame(raf);
      raf = null;
    }
  }

  function dispose() {
    if (disposed) return;
    disposed = true;
    stopLoop();
    canvas.width = 0;
    canvas.height = 0;
    canvas.remove();
  }

  function step(now: number) {
    raf = null;
    if (disposed || startTime === null) return;
    const elapsed = Math.max(0, now - startTime);
    const skipElapsed = skipStart !== null ? Math.max(0, now - skipStart) : undefined;
    if (!paintAt(elapsed, skipElapsed)) {
      dispose();
      return;
    }
    raf = requestAnimationFrame(step);
  }

  function start(t0Ms: number) {
    if (disposed) return;
    startTime = t0Ms;
    skipStart = null;
    paintAt(0);
    if (raf === null) raf = requestAnimationFrame(step);
  }

  function beginSkip(nowMs: number) {
    if (disposed) return;
    if (startTime === null) {
      dispose();
      return;
    }
    skipStart ??= nowMs;
    const elapsed = Math.max(0, nowMs - startTime);
    if (!paintAt(elapsed, 0)) {
      dispose();
      return;
    }
    if (raf === null) raf = requestAnimationFrame(step);
  }

  function resize(nextWidth: number, nextHeight: number) {
    if (disposed) return;
    layout = layoutWordmark(nextWidth, nextHeight);
    syncCanvasSize();
  }

  return { paintAt, resize, start, beginSkip, dispose };
}
