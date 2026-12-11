// SPDX-License-Identifier: GPL-3.0-only
/**
 * The top bar's slider is glass over the navigation labels, but the labels
 * are painted above it, so its backdrop-filter can never bend them. While the
 * slider is pressed, dragged or travelling, the label row instead runs through
 * an SVG displacement filter that magnifies whatever sits under the slider
 * (about 1.14×) and squeezes it back to rest across the rim. At rest the
 * filter is off and the labels are exactly as drawn.
 */

export const LABEL_LENS_MAGNIFICATION = 1.14;
/** Share of the lens height over which the magnified core eases back to rest. */
const RIM_SHARE = 0.34;

export interface LabelLensMap {
  url: string;
  /** feDisplacementMap scale at full strength. */
  scale: number;
  width: number;
  height: number;
}

const cache = new Map<string, LabelLensMap | null>();
let noCanvas = false;

function smoothstep(value: number): number {
  const t = Math.max(0, Math.min(1, value));
  return t * t * (3 - 2 * t);
}

/** Signed distance to a pill of this size, negative inside. */
function pillDistance(x: number, y: number, width: number, height: number): number {
  const radius = Math.min(width, height) / 2;
  const qx = Math.abs(x - width / 2) - width / 2 + radius;
  const qy = Math.abs(y - height / 2) - height / 2 + radius;
  return Math.min(Math.max(qx, qy), 0) + Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) - radius;
}

/** The lens's pull toward its centre at (x, y), in CSS px. */
export function labelLensOffset(x: number, y: number, width: number, height: number): { x: number; y: number } {
  const distance = pillDistance(x, y, width, height);
  if (distance >= 0) return { x: 0, y: 0 };
  const pull = (1 - 1 / LABEL_LENS_MAGNIFICATION) * smoothstep(-distance / (Math.min(width, height) * RIM_SHARE));
  return { x: (width / 2 - x) * pull, y: (height / 2 - y) * pull };
}

/** Encode the lens as a displacement map image; null without a 2D canvas. */
export function labelLensMap(width: number, height: number): LabelLensMap | null {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  const key = `${w}x${h}`;
  if (cache.has(key)) return cache.get(key) ?? null;
  if (noCanvas) return null;
  let result: LabelLensMap | null = null;
  const canvas = typeof document === "undefined" ? null : document.createElement("canvas");
  const context = canvas?.getContext?.("2d") ?? null;
  // Probe once: without a 2D canvas (jsdom) every size would ask again.
  if (!context) noCanvas = true;
  if (canvas && context) {
    canvas.width = w;
    canvas.height = h;
    const image = context.createImageData(w, h);
    const scale = Math.ceil((1 - 1 / LABEL_LENS_MAGNIFICATION) * Math.max(w, h) * 1.1);
    for (let row = 0; row < h; row += 1) {
      for (let column = 0; column < w; column += 1) {
        const offset = labelLensOffset(column + 0.5, row + 0.5, w, h);
        const at = (row * w + column) * 4;
        image.data[at] = Math.round((0.5 + offset.x / scale) * 255);
        image.data[at + 1] = Math.round((0.5 + offset.y / scale) * 255);
        image.data[at + 2] = 128;
        image.data[at + 3] = 255;
      }
    }
    context.putImageData(image, 0, 0);
    result = { url: canvas.toDataURL("image/png"), scale, width: w, height: h };
  }
  if (cache.size > 16) cache.delete(cache.keys().next().value!);
  cache.set(key, result);
  return result;
}
