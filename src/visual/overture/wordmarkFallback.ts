// SPDX-License-Identifier: GPL-3.0-only
//
// L-21 calm tiers: Lite, reduced motion and high contrast may not carry the
// swept WebGL/2D wordmark (Lite has no canvas, and reduced motion/high contrast
// take the static scene). They still open with the same Doto wordmark, fully
// lit and static, then fade it out over the world. This path is DOM + CSS only:
// no canvas, no WebGL and no animation frame of its own.
import {
  layoutWordmark,
  readWordmarkPalette,
  WORDMARK_CELL_COUNT,
  type WordmarkPalette,
} from "../../components/world/wordmarkPainter";
import "./wordmark.css";

export type WordmarkFallbackPhase = "static" | "leaving" | "done";

export interface WordmarkFallbackOptions {
  highContrast: boolean;
  theme?: "dark" | "light";
  /** Test seam and the shared palette for callers that already read it. */
  palette?: WordmarkPalette;
  holdMs?: number;
  fadeMs?: number;
  onPhase?: (phase: WordmarkFallbackPhase) => void;
  /** Fired after a task turn, so StrictMode's synchronous setup/cleanup can replay it. */
  onCommitted?: () => void;
}

export interface WordmarkFallback {
  readonly element: HTMLElement;
  start(): void;
  /** A click or key skips the calm wordmark exactly like the swept intro. */
  skip(): void;
  resize(hostWidth: number, hostHeight: number): void;
  dispose(): void;
}

// A static lit beat of the same order as the swept wordmark's 420 ms hold; the
// calm wordmark is mounted under .vx-app-main, so world-only captures compare
// the terrain without it.
const DEFAULT_HOLD_MS = 900;
const DEFAULT_FADE_MS = 280;

export function createWordmarkFallback(
  host: HTMLElement,
  hostWidth: number,
  hostHeight: number,
  options: WordmarkFallbackOptions,
): WordmarkFallback {
  let layout = layoutWordmark(hostWidth, hostHeight, "static");
  let palette = options.palette ?? readWordmarkPalette(options.theme);
  let started = false;
  let disposed = false;
  let holdTimer: ReturnType<typeof setTimeout> | null = null;
  let commitTimer: ReturnType<typeof setTimeout> | null = null;
  let removeTimer: ReturnType<typeof setTimeout> | null = null;

  const element = document.createElement("div");
  element.className = "vx-wordmark-fallback";
  element.setAttribute("aria-hidden", "true");
  element.dataset.phase = "static";
  element.dataset.tone = options.highContrast ? "text" : "lit";
  element.dataset.lit = String(WORDMARK_CELL_COUNT);

  function dotColour(row: number): string {
    if (options.highContrast) {
      const ink = palette.ink;
      return `rgba(${ink.r}, ${ink.g}, ${ink.b}, 1)`;
    }
    const colour = palette.rows[row] ?? palette.ink;
    return `rgba(${colour.r}, ${colour.g}, ${colour.b}, .96)`;
  }

  function renderDots() {
    element.replaceChildren();
    for (const cell of layout.cells) {
      const dot = document.createElement("i");
      dot.className = "vx-wordmark-fallback__dot";
      dot.dataset.row = String(cell.row);
      dot.dataset.tone = options.highContrast ? "text" : "lit";
      dot.style.left = `${cell.x - layout.dot * 0.5}px`;
      dot.style.top = `${cell.y - layout.dot * 0.5}px`;
      dot.style.width = `${layout.dot}px`;
      dot.style.height = `${layout.dot}px`;
      dot.style.backgroundColor = dotColour(cell.row);
      element.append(dot);
    }
  }

  renderDots();
  host.append(element);

  function clearTimers() {
    if (holdTimer !== null) { clearTimeout(holdTimer); holdTimer = null; }
    if (commitTimer !== null) { clearTimeout(commitTimer); commitTimer = null; }
    if (removeTimer !== null) { clearTimeout(removeTimer); removeTimer = null; }
  }

  function destroy() {
    if (disposed) return;
    disposed = true;
    clearTimers();
    element.remove();
  }

  function setPhase(phase: WordmarkFallbackPhase) {
    if (disposed) return;
    element.dataset.phase = phase;
    options.onPhase?.(phase);
  }

  function finish() {
    setPhase("done");
    destroy();
  }

  function leave() {
    if (disposed || element.dataset.leaving === "true") return;
    if (holdTimer !== null) { clearTimeout(holdTimer); holdTimer = null; }
    element.dataset.leaving = "true";
    setPhase("leaving");
    removeTimer = setTimeout(finish, options.fadeMs ?? DEFAULT_FADE_MS);
  }

  return {
    element,
    start() {
      if (started || disposed) return;
      started = true;
      commitTimer = setTimeout(() => {
        commitTimer = null;
        if (disposed) return;
        options.onCommitted?.();
      }, 0);
      holdTimer = setTimeout(leave, options.holdMs ?? DEFAULT_HOLD_MS);
    },
    skip() {
      if (!started) return;
      leave();
    },
    resize(nextWidth, nextHeight) {
      if (disposed) return;
      layout = layoutWordmark(nextWidth, nextHeight, "static");
      palette = options.palette ?? readWordmarkPalette(options.theme);
      renderDots();
    },
    dispose() {
      destroy();
    },
  };
}
