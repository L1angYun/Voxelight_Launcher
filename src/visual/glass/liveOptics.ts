import {
  lensBoundaryPath,
  lensChromaticScales,
  lensFoldRoom,
  lensSingleScale,
  type CurvatureGeometry,
} from "./geometry";
import { createLiveCurvatureMaps, curvatureMapImage } from "./refractionImage";
import type { GlassOptics } from "./types";

const SETTLE_REBUILD_DELAY_MS = 120;

const previousPoseKey = new WeakMap<HTMLElement, string>();
const previousShape = new WeakMap<HTMLElement, CurvatureGeometry>();
const encoders = new WeakMap<HTMLElement, ReturnType<typeof createLiveCurvatureMaps>>();
const settleTimers = new WeakMap<HTMLElement, ReturnType<typeof setTimeout>>();
const restingImages = new WeakMap<HTMLElement, string>();

const rounded = (value: number, step: number) => Math.round(value / step) * step;

function clipTarget(element: HTMLElement): HTMLElement | null {
  return element.querySelector<HTMLElement>(":scope > .vx-glass-surface__optic");
}

function clearSettleTimer(element: HTMLElement): void {
  const timer = settleTimers.get(element);
  if (timer !== undefined) {
    clearTimeout(timer);
    settleTimers.delete(element);
  }
}

function isRestingPose(optics: GlassOptics): boolean {
  return (
    Math.abs(optics.bendX) < 0.05 &&
    Math.abs(optics.bendY) < 0.05 &&
    Math.abs(optics.pressure) < 0.01 &&
    Math.abs(optics.stretch ?? 0) < 0.01
  );
}

function applyAffineStretch(
  image: SVGFEImageElement,
  shape: CurvatureGeometry,
  stretch: number,
  heading: number,
): void {
  const clamped = Math.max(-0.2, Math.min(0.34, stretch));
  const along = 1 + clamped;
  const across = 1 / along;
  const mean = (along + across) / 2;
  const spread = (along - across) / 2;
  const sx = mean + spread * Math.cos(2 * heading);
  const sy = mean - spread * Math.cos(2 * heading);
  const width = shape.width * sx;
  const height = shape.height * sy;
  const x = (shape.width - width) / 2;
  const y = (shape.height - height) / 2;
  image.setAttribute("x", x.toFixed(2));
  image.setAttribute("y", y.toFixed(2));
  image.setAttribute("width", width.toFixed(2));
  image.setAttribute("height", height.toFixed(2));
}

export function resetSurfaceOptics(element: HTMLElement): void {
  clearSettleTimer(element);
  encoders.get(element)?.dispose();
  encoders.delete(element);
  previousPoseKey.delete(element);
  previousShape.delete(element);
  restingImages.delete(element);
  const optic = clipTarget(element);
  if (optic) optic.style.removeProperty("clip-path");
  element.style.removeProperty("clip-path");
  element.style.removeProperty("--vx-lens-pressure");
}

function applyOpticalAttributes(
  element: HTMLElement,
  liveShape: CurvatureGeometry,
  href: string | null,
): void {
  const image = element.querySelector<SVGFEImageElement>("feImage[data-vx-curvature]");
  if (!image) return;
  const optics = liveShape.optics ?? { bendX: 0, bendY: 0, pressure: 0, energy: 0, stretch: 0, heading: 0 };
  if (href !== null && image.getAttribute("href") !== href) {
    image.setAttribute("href", href);
  }
  applyAffineStretch(image, liveShape, optics.stretch ?? 0, optics.heading ?? 0);

  const optic = clipTarget(element);
  const path = lensBoundaryPath(liveShape);
  if (optic) {
    optic.style.clipPath = `path("${path}")`;
    if (element.style.clipPath) element.style.removeProperty("clip-path");
  } else if (Math.abs(optics.bendX) >= 0.05 || Math.abs(optics.bendY) >= 0.05) {
    element.style.clipPath = `path("${path}")`;
  } else if (element.style.clipPath) {
    element.style.removeProperty("clip-path");
  }

  for (const contour of element.querySelectorAll<SVGPathElement>("[data-vx-contour]")) {
    const offset = Number(contour.dataset.vxNormalOffset ?? 0);
    contour.setAttribute("d", offset !== 0 ? lensBoundaryPath(liveShape, offset) : path);
  }

  const channels = element.querySelectorAll<SVGFEDisplacementMapElement>("[data-vx-channel]");
  const room = lensFoldRoom(optics.pressure, optics.stretch ?? 0);
  if (channels.length === 1) {
    const scale = lensSingleScale(optics.pressure, optics.stretch ?? 0, liveShape.refraction) * room;
    channels[0].setAttribute("scale", scale.toFixed(3));
  } else if (channels.length > 1) {
    const scales = lensChromaticScales(
      optics.pressure,
      optics.stretch ?? 0,
      liveShape.refraction,
      liveShape.dispersion,
    );
    channels.forEach((channel) => {
      const idx = Number(channel.dataset.vxChannel);
      const val = (scales[idx] ?? scales[1]) * room;
      channel.setAttribute("scale", val.toFixed(3));
    });
  }

  const reflection = element.querySelector<SVGLinearGradientElement>("[data-vx-reflection]");
  reflection?.setAttribute("x1", `${12 + optics.bendX * 2}%`);
  reflection?.setAttribute("y1", `${-8 + optics.bendY * 2}%`);
  reflection?.setAttribute("x2", `${88 - optics.bendX}%`);
  reflection?.setAttribute("y2", "108%");

  element.style.setProperty("--vx-lens-pressure", optics.pressure.toFixed(3));
  element.dataset.lensOpticsEpoch = String(Number(element.dataset.lensOpticsEpoch ?? 0) + 1);
}

/**
 * Updates optical DOM attributes from spring poses without encoding PNGs per frame.
 * Press drives feDisplacementMap scale; heading+stretch drive feImage affine bounds;
 * bend updates contour clip-path and reflection vectors. Only if a spring remains
 * settled at a non-resting pose for 120ms is one async curvature map rebuild triggered.
 */
export function syncSurfaceOptics(
  element: HTMLElement,
  shape: CurvatureGeometry,
  input?: GlassOptics,
  precomputedRestingHref?: string | null,
): void {
  const feImage = element.querySelector<SVGFEImageElement>("feImage[data-vx-curvature]");
  if (!feImage) return;

  const optics: GlassOptics = {
    bendX: rounded(input?.bendX ?? 0, 0.12),
    bendY: rounded(input?.bendY ?? 0, 0.12),
    pressure: rounded(input?.pressure ?? 0, 0.015),
    energy: rounded(input?.energy ?? 0, 0.02),
    stretch: rounded(input?.stretch ?? 0, 0.012),
    heading: rounded(input?.heading ?? 0, 0.04),
  };
  const liveShape: CurvatureGeometry = { ...shape, optics };
  const key = JSON.stringify(liveShape);
  const prevShape = previousShape.get(element);
  const sizeChanged =
    !prevShape ||
    prevShape.width !== shape.width ||
    prevShape.height !== shape.height ||
    prevShape.radius !== shape.radius ||
    prevShape.inset !== shape.inset ||
    prevShape.singlePass !== shape.singlePass;

  const resting = !input || isRestingPose(optics);
  let restingHref = precomputedRestingHref ?? restingImages.get(element) ?? feImage.getAttribute("href");
  if (!precomputedRestingHref && (sizeChanged || !restingHref)) {
    const restShape: CurvatureGeometry = { ...shape, optics: undefined };
    restingHref = curvatureMapImage(restShape);
    if (restingHref) restingImages.set(element, restingHref);
  } else if (precomputedRestingHref) {
    restingImages.set(element, precomputedRestingHref);
  }

  if (resting) {
    clearSettleTimer(element);
    if (encoders.has(element)) {
      encoders.get(element)!.dispose();
      encoders.delete(element);
      previousPoseKey.delete(element);
    }
    if (!sizeChanged && previousPoseKey.get(element) === key && feImage.getAttribute("href") === restingHref) {
      return;
    }
    if (!restingHref) return;
    applyOpticalAttributes(element, liveShape, restingHref);
    previousPoseKey.set(element, key);
    previousShape.set(element, liveShape);
    return;
  }

  // Active non-resting pose: update scale, affine feImage, clip-path and reflection immediately, zero encoding.
  // The same pose again (a press held still) keeps the pending rebuild, or the
  // one already made for it, instead of pushing it back by another 120ms.
  if (previousPoseKey.get(element) === key && !sizeChanged) return;
  applyOpticalAttributes(element, liveShape, sizeChanged ? restingHref : null);
  previousPoseKey.set(element, key);
  previousShape.set(element, liveShape);

  // Only rebuild the curvature map once after 120ms if the spring settles at a non-resting pose.
  clearSettleTimer(element);
  const timer = setTimeout(() => {
    settleTimers.delete(element);
    if (!element.isConnected) return;
    let encoder = encoders.get(element);
    if (!encoder) {
      const current = createLiveCurvatureMaps((source, readyShape) => {
        if (encoders.get(element) !== current || !element.isConnected) return;
        const img = element.querySelector<SVGFEImageElement>("feImage[data-vx-curvature]");
        if (img && img.getAttribute("href") !== source) {
          img.setAttribute("href", source);
        }
        previousShape.set(element, readyShape);
      });
      encoder = current;
      encoders.set(element, current);
    }
    encoder.update(liveShape);
  }, SETTLE_REBUILD_DELAY_MS);
  settleTimers.set(element, timer);
}
