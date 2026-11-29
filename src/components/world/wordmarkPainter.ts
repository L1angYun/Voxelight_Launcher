// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import { evaluateWordmark, layoutWordmark, wordmarkActiveAt, type WordmarkLayout } from "./introTimeline";

interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

function parseCssColor(raw: string, fallback: Rgba): Rgba {
  const text = raw.trim();
  const hex = text.match(/^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i)?.[1];
  if (hex) {
    const full = hex.length === 3 ? Array.from(hex, (ch) => ch + ch).join("") : hex;
    return {
      r: parseInt(full.slice(0, 2), 16),
      g: parseInt(full.slice(2, 4), 16),
      b: parseInt(full.slice(4, 6), 16),
      a: full.length === 8 ? parseInt(full.slice(6, 8), 16) / 255 : 1,
    };
  }
  const match = text.match(/^rgba?\(\s*([\d.]+)(%)?(?:[\s,]+)([\d.]+)(%)?(?:[\s,]+)([\d.]+)(%)?(?:\s*[/,]\s*([\d.]+)(%)?)?\s*\)$/i);
  if (!match) return fallback;
  const channel = (value: string, pct?: string) => pct ? Math.round((Number(value) / 100) * 255) : Math.round(Number(value));
  const alpha = match[7] !== undefined ? Number(match[7]) / (match[8] ? 100 : 1) : 1;
  return {
    r: Math.min(255, Math.max(0, channel(match[1], match[2]))),
    g: Math.min(255, Math.max(0, channel(match[3], match[4]))),
    b: Math.min(255, Math.max(0, channel(match[5], match[6]))),
    a: Math.min(1, Math.max(0, alpha)),
  };
}

function mixChannel(a: number, b: number, t: number): number {
  return Math.round(a + (b - a) * t);
}

function readWordmarkPalette(root: HTMLElement) {
  const style = getComputedStyle(root);
  const dark = root.dataset.theme !== "light";
  const latticeDot = parseCssColor(
    style.getPropertyValue("--lattice-dot"),
    dark ? { r: 236, g: 231, b: 218, a: 0.12 } : { r: 36, g: 37, b: 34, a: 0.12 },
  );
  const ink = parseCssColor(
    style.getPropertyValue("--text-primary"),
    dark ? { r: 239, g: 237, b: 233, a: 1 } : { r: 32, g: 35, b: 40, a: 1 },
  );
  const accent = parseCssColor(
    style.getPropertyValue("--accent"),
    { r: 0, g: 120, b: 212, a: 1 },
  );
  return { dark, latticeDot, ink, accent };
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

    const palette = readWordmarkPalette(document.documentElement);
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
