// SPDX-License-Identifier: GPL-3.0-only
import type { Page } from "@playwright/test";
import { decodePng } from "./glass-pixel-probe.mjs";

export interface ContrastTarget {
  name: string;
  selector: string;
  minimum: number;
  optional?: boolean;
  nominalDuringIntro?: boolean;
}
export interface UnanalyzedContrastRegion {
  name: string;
  text: string;
  selector: string;
  minimum: number;
  foreground: [number, number, number, number];
  paintOpacity: number;
  paintVisible: boolean;
  nominalOnly: boolean;
  elementIndex: number;
  elementBounds: { x: number; y: number; width: number; height: number };
  bounds: { x: number; y: number; width: number; height: number }[];
}
export interface ContrastRegion extends UnanalyzedContrastRegion {
  contrast: number;
  worstPixel: { x: number; y: number; rgb: number[] };
  sampledPixels: number;
}
export type WorldContrastState = Record<string, string | number | undefined>;
export interface TextContrastMetadata {
  regions: UnanalyzedContrastRegion[];
  before: WorldContrastState;
  scrim: string;
  viewport: { width: number; height: number };
  epochMs: number;
}
export interface WorldContrastReport {
  before: WorldContrastState;
  after: WorldContrastState;
  scrim: string;
  regions: ContrastRegion[];
  frameEvidence?: Record<string, unknown>;
}

function luminance(rgb: readonly number[]) {
  const channels = rgb.map(value => {
    const s = value / 255;
    return s <= .04045 ? s / 12.92 : ((s + .055) / 1.055) ** 2.4;
  });
  return channels[0] * .2126 + channels[1] * .7152 + channels[2] * .0722;
}

/** Standalone browser function: safe to pass directly to evaluate or serialize. */
export function collectTextContrastMetadata(targets: ContrastTarget[]): TextContrastMetadata {
  const scene = document.querySelector<HTMLElement>(".vx-global-scene")!;
  const introStage = document.documentElement.dataset.worldIntroStage;
  // The staged cold intro keeps the Home console hidden until its last stage;
  // from `console` on, every measured target has to be really painted.
  const introHidden = document.documentElement.dataset.worldIntro === "on" &&
    ["pending", "word", "world", "character"].includes(introStage ?? "");
  const canvas = document.createElement("canvas"); canvas.width = canvas.height = 1;
  const context = canvas.getContext("2d", { willReadFrequently: true })!;
  const regions = targets.flatMap(target => {
    const elements = [...document.querySelectorAll<HTMLElement>(target.selector)];
    if (!elements.length && !target.optional) throw new Error(`Missing contrast target: ${target.name}`);
    return elements.map((element, elementIndex) => {
      const style = getComputedStyle(element), box = element.getBoundingClientRect();
      context.clearRect(0, 0, 1, 1); context.fillStyle = style.color; context.fillRect(0, 0, 1, 1);
      const rgba = context.getImageData(0, 0, 1, 1).data;
      let paintOpacity = 1;
      for (let ancestor: HTMLElement | null = element; ancestor; ancestor = ancestor.parentElement)
        paintOpacity *= Number(getComputedStyle(ancestor).opacity);
      const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT), bounds = [];
      while (walker.nextNode()) {
        const node = walker.currentNode;
        if (!node.textContent?.trim()) continue;
        const range = document.createRange(); range.selectNodeContents(node);
        for (const rect of range.getClientRects()) {
          const left = Math.max(0, rect.left, box.left), top = Math.max(0, rect.top, box.top);
          const right = Math.min(innerWidth, rect.right, box.right), bottom = Math.min(innerHeight, rect.bottom, box.bottom);
          if (right > left && bottom > top) bounds.push({ x: left, y: top, width: right - left, height: bottom - top });
        }
      }
      if (!bounds.length || !rgba[3]) throw new Error(`No visible glyph area or nominal color: ${target.name}`);
      return { name: target.name, text: element.textContent?.trim() ?? "", selector: target.selector, minimum: target.minimum,
        foreground: [rgba[0], rgba[1], rgba[2], rgba[3] / 255] as [number, number, number, number], paintOpacity,
        paintVisible: element.checkVisibility({ opacityProperty: true, visibilityProperty: true }),
        nominalOnly: Boolean(target.nominalDuringIntro && introHidden), bounds,
        elementIndex, elementBounds: { x: box.x, y: box.y, width: box.width, height: box.height } };
    });
  });
  const now = performance.now(), epochMs = performance.timeOrigin + now;
  return {
    regions,
    before: { theme: document.documentElement.dataset.theme, intro: document.documentElement.dataset.worldIntro,
      stage: document.documentElement.dataset.worldIntroStage, phase: scene.dataset.worldPhase,
      front: scene.dataset.worldFront, frames: scene.dataset.worldFrames, tier: scene.dataset.worldTier,
      material: scene.dataset.worldMaterial, now, epochMs },
    scrim: (() => {
      const scrimBg = getComputedStyle(document.querySelector(".vx-home")!, "::before").backgroundImage;
      if (scrimBg && scrimBg !== "none") return scrimBg;
      const canvas = document.querySelector<HTMLElement>(".world-scene__canvas");
      const mask = canvas ? (getComputedStyle(canvas).maskImage || getComputedStyle(canvas).webkitMaskImage) : "";
      return mask || "none";
    })(),
    viewport: { width: innerWidth, height: innerHeight }, epochMs,
  };
}

export function glyphHidingStyle(targets: ContrastTarget[]): string {
  const selectors = targets.flatMap(target => target.selector.split(",").flatMap(selector => [selector, `${selector} *`])).join(",");
  // Only glyph paint changes: box layout, local scrim, surfaces, backdrop filters,
  // canvas pixels and the real launcher state keep their ordinary behavior.
  return `${selectors} {
    -webkit-text-fill-color: transparent !important; text-shadow: none !important; text-decoration-color: transparent !important; }`;
}

/**
 * True when some target slid between two observations as one rigid piece: its
 * box and every glyph box moved by the same offset at the same size. That is the
 * scene moving (the preview source follows the island while the camera settles
 * in the console stage), not a reflow, so a frame between the observations has
 * no single known glyph position and cannot be sampled. A reflow is not rigid
 * and still fails in validateContrastLayout.
 */
export function targetsSlidRigidly(beforeMetadata: TextContrastMetadata, afterMetadata: TextContrastMetadata): boolean {
  if (beforeMetadata.regions.length !== afterMetadata.regions.length) return false;
  let moved = false;
  for (const [index, before] of beforeMetadata.regions.entries()) {
    const after = afterMetadata.regions[index];
    if (before.selector !== after.selector || before.elementIndex !== after.elementIndex || before.bounds.length !== after.bounds.length) return false;
    const dx = after.elementBounds.x - before.elementBounds.x, dy = after.elementBounds.y - before.elementBounds.y;
    const same = (a: number, b: number) => Math.abs(a - b) <= .05;
    const rigid = (from: TextContrastMetadata["regions"][number]["elementBounds"], to: typeof from) =>
      same(to.x - from.x, dx) && same(to.y - from.y, dy) && same(to.width, from.width) && same(to.height, from.height);
    if (!rigid(before.elementBounds, after.elementBounds)) return false;
    if (!before.bounds.every((bound, boundIndex) => rigid(bound, after.bounds[boundIndex]))) return false;
    if (!same(dx, 0) || !same(dy, 0)) moved = true;
  }
  return moved;
}

/**
 * The targets that kept their box and glyphs across a bracket, on both sides,
 * or null when none did. A frame between two observations knows where these
 * glyphs are even while another target slides.
 */
export function stationaryTargets(beforeMetadata: TextContrastMetadata, afterMetadata: TextContrastMetadata):
  { before: TextContrastMetadata; after: TextContrastMetadata } | null {
  const same = (a: TextContrastMetadata["regions"][number]["elementBounds"], b: typeof a) =>
    (["x", "y", "width", "height"] as const).every(key => Math.abs(a[key] - b[key]) <= .05);
  const kept = beforeMetadata.regions.flatMap((before, index) => {
    const after = afterMetadata.regions[index];
    return same(before.elementBounds, after.elementBounds) && before.bounds.length === after.bounds.length &&
      before.bounds.every((bound, boundIndex) => same(bound, after.bounds[boundIndex])) ? [index] : [];
  });
  if (!kept.length) return null;
  return {
    before: { ...beforeMetadata, regions: kept.map(index => beforeMetadata.regions[index]) },
    after: { ...afterMetadata, regions: kept.map(index => afterMetadata.regions[index]) },
  };
}

export function validateContrastLayout(beforeMetadata: TextContrastMetadata, afterMetadata: TextContrastMetadata): void {
  if (beforeMetadata.viewport.width !== afterMetadata.viewport.width || beforeMetadata.viewport.height !== afterMetadata.viewport.height)
    throw new Error("Contrast viewport changed while glyph paint was hidden");
  if (beforeMetadata.regions.length !== afterMetadata.regions.length)
    throw new Error("Contrast target set changed while glyph paint was hidden");
  for (const [index, before] of beforeMetadata.regions.entries()) {
    const after = afterMetadata.regions[index];
    if (before.selector !== after.selector || before.elementIndex !== after.elementIndex || before.name !== after.name)
      throw new Error(`Contrast target changed: ${before.name}`);
    for (const key of ["x", "y", "width", "height"] as const)
      if (Math.abs(before.elementBounds[key] - after.elementBounds[key]) > .05)
        throw new Error(`Glyph hiding changed ${before.name} layout`);
    if (before.bounds.length !== after.bounds.length) throw new Error(`Glyph hiding changed ${before.name} glyph layout`);
    for (const [boundIndex, bound] of before.bounds.entries())
      for (const key of ["x", "y", "width", "height"] as const)
        if (Math.abs(bound[key] - after.bounds[boundIndex][key]) > .05)
          throw new Error(`Glyph hiding changed ${before.name} glyph layout`);
  }
}

/**
 * A state is measurable only when every target is actually painted at full
 * opacity. This is serialized into the page, so it must stay self-contained.
 */
export function isFullyPainted(metadata: TextContrastMetadata): boolean {
  return metadata.regions.length > 0 && metadata.regions.every(region => !region.nominalOnly && region.paintVisible && region.paintOpacity >= .999);
}

export function introWindowMissed(
  frames: readonly { timestampEpochMs: number }[], observations: readonly TextContrastMetadata[],
  final: TextContrastMetadata | undefined,
): boolean {
  // DOM observations and compositor swaps use independent clocks. A
  // healthy stream can skip the entire interval between painted samples.
  if (!frames.length) return false;
  if (!observations.length) return true;
  const first = observations[0].epochMs;
  const last = (final ?? observations[observations.length - 1]).epochMs;
  return !frames.some(frame => frame.timestampEpochMs >= first && frame.timestampEpochMs <= last);
}

export interface IntroBracketCandidate<Frame> {
  frame: Frame;
  before: TextContrastMetadata;
  after: TextContrastMetadata;
  kind: "console" | "trailing";
}

function paintedSignature(metadata: TextContrastMetadata): string {
  return JSON.stringify(metadata.regions.map(region => [region.name, region.text, region.foreground]));
}

/**
 * A trailing observation (the first fully painted one after the intro ended)
 * may close a bracket for a frame before it. The intro now stays on until the
 * console has fully revealed, so the painted console-stage window is a frame or
 * two long; a compositor frame between the flag turning off and that trailing
 * observation still shows the same painted console, which the signature check
 * below enforces.
 */
export function bracketIntroFrames<Frame extends { timestampEpochMs: number }>(
  frames: readonly Frame[], observations: readonly TextContrastMetadata[],
  final: TextContrastMetadata | undefined, offAt: number,
): IntroBracketCandidate<Frame>[] {
  const candidates: IntroBracketCandidate<Frame>[] = [];
  for (const frame of frames) {
    const timestamp = frame.timestampEpochMs;
    if (!Number.isFinite(timestamp)) continue;
    if (timestamp >= offAt && (!final || timestamp > final.epochMs)) continue;
    const before = observations.filter(observation => observation.epochMs <= timestamp).at(-1);
    const after = observations.find(observation => observation.epochMs >= timestamp) ?? final;
    if (!before || !after || before === after || after.epochMs < timestamp) continue;
    if (before.before.intro !== "on" || before.before.stage !== "console") continue;
    const trailing = after === final;
    if (trailing ? after.before.intro !== "off" : after.before.intro !== "on" || after.before.stage !== "console") continue;
    if (!isFullyPainted(before) || !isFullyPainted(after)) continue;
    // Color and scrim hold across every bracket, a sliding one included.
    if (before.scrim !== after.scrim || paintedSignature(before) !== paintedSignature(after))
      throw new Error("Intro text color or scrim changed across a compositor bracket");
    const kind = trailing ? "trailing" : "console";
    if (targetsSlidRigidly(before, after)) {
      // A target that slid as one piece sits somewhere between its two boxes
      // in this frame, so only the targets that stayed put are sampled.
      const still = stationaryTargets(before, after);
      if (still) candidates.push({ frame, before: still.before, after: still.after, kind });
      continue;
    }
    validateContrastLayout(before, after);
    candidates.push({ frame, before, after, kind });
  }
  return candidates;
}

/** Analyze real compositor pixels; no browser or CSS surface substitution. */
export function analyzeTextContrast(png: Buffer, measured: TextContrastMetadata, after: WorldContrastState): WorldContrastReport {
  const image = decodePng(png);
  if (image.width !== measured.viewport.width || image.height !== measured.viewport.height)
    throw new Error(`Contrast PNG dimensions ${image.width}x${image.height} do not match CSS viewport ${measured.viewport.width}x${measured.viewport.height}`);
  const regions = measured.regions.map(region => {
    let contrast = Infinity, sampledPixels = 0;
    let worstPixel = { x: 0, y: 0, rgb: [] as number[] };
    for (const box of region.bounds) for (let y = Math.floor(box.y); y < Math.ceil(box.y + box.height); y++)
      for (let x = Math.floor(box.x); x < Math.ceil(box.x + box.width); x++) {
        if (x < 0 || y < 0 || x >= image.width || y >= image.height) continue;
        const at = (y * image.width + x) * 4;
        if (image.pixels[at + 3] !== 255) throw new Error("Contrast capture must be an opaque compositor screenshot");
        const background = [...image.pixels.subarray(at, at + 3)];
        const alpha = region.foreground[3];
        const foreground = background.map((value, channel) => region.foreground[channel] * alpha + value * (1 - alpha));
        const a = luminance(background), b = luminance(foreground), ratio = (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
        sampledPixels++;
        if (ratio < contrast) { contrast = ratio; worstPixel = { x, y, rgb: background }; }
      }
    if (!sampledPixels) throw new Error(`Empty compositor sample: ${region.name}`);
    return { ...region, contrast, worstPixel, sampledPixels };
  });
  return { before: measured.before, after, scrim: measured.scrim, regions };
}

/** Sample compositor pixels beneath glyph bounds; never substitute a CSS surface color. */
export async function captureTextContrast(page: Page, targets: ContrastTarget[], path: string): Promise<WorldContrastReport> {
  const measured = await page.evaluate(collectTextContrastMetadata, targets);
  const style = await page.addStyleTag({ content: glyphHidingStyle(targets) });
  try {
    const png = await page.screenshot({ path, scale: "css" });
    const afterMetadata = await page.evaluate(collectTextContrastMetadata, targets);
    validateContrastLayout(measured, afterMetadata);
    return analyzeTextContrast(png, measured, afterMetadata.before);
  } finally { await style.evaluate(element => element.parentNode?.removeChild(element)); }
}
