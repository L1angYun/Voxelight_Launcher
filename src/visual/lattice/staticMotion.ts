import { useEffect, useState } from "react";

const staticQueries = ["(prefers-reduced-motion: reduce)", "(prefers-contrast: more)", "(forced-colors: active)"];
export type LatticeMotion = "full" | "lite" | "none";

function readLatticeMotion(): LatticeMotion {
  if (typeof document === "undefined") return "none";
  const { dataset } = document.documentElement;
  if (dataset.motionTier === "none" || dataset.reducedMotion === "true" || dataset.highContrast === "true" ||
    (typeof window.matchMedia === "function" && staticQueries.some(query => window.matchMedia(query).matches))) return "none";
  return dataset.effects === "lite" ? "lite" : "full";
}

export function readStaticMotion(): boolean {
  return readLatticeMotion() !== "full";
}

const listeners = new Set<() => void>();
let stopWatching: (() => void) | undefined;

export function watchLatticeMotion(update: () => void): () => void {
  listeners.add(update);
  if (!stopWatching) {
    const notify = () => listeners.forEach(listener => listener());
    const observer = new MutationObserver(notify);
    observer.observe(document.documentElement, {
      attributes: true, attributeFilter: ["data-motion-tier", "data-effects", "data-reduced-motion", "data-high-contrast"],
    });
    const media = typeof window.matchMedia === "function" ? staticQueries.map(query => window.matchMedia(query)) : [];
    media.forEach(query => query.addEventListener?.("change", notify));
    stopWatching = () => {
      observer.disconnect();
      media.forEach(query => query.removeEventListener?.("change", notify));
    };
  }
  update();
  return () => {
    listeners.delete(update);
    if (listeners.size === 0) {
      stopWatching?.();
      stopWatching = undefined;
    }
  };
}

export function useLatticeMotion(): LatticeMotion {
  const [motion, setMotion] = useState(readLatticeMotion);
  useEffect(() => watchLatticeMotion(() => setMotion(readLatticeMotion())), []);
  return motion;
}

export function useLatticeStaticMotion(): boolean {
  return useLatticeMotion() !== "full";
}

type Measurement = (rect: DOMRect, dpr: number) => void;
const measurements = new Map<Element, Measurement>();
const pending = new Set<Element>();
let observer: ResizeObserver | undefined;

function queueMeasurement(elements: Iterable<Element>) {
  const scheduled = pending.size > 0;
  for (const element of elements) if (measurements.has(element)) pending.add(element);
  if (scheduled || !pending.size) return;
  queueMicrotask(() => {
    const dpr = window.devicePixelRatio || 1;
    const sizes = [...pending].map(element => [element, element.getBoundingClientRect()] as const);
    pending.clear();
    // Finish the reads before a callback changes any backing store or SVG.
    for (const [element, rect] of sizes) measurements.get(element)?.(rect, dpr);
  });
}

const onWindowResize = () => queueMeasurement(measurements.keys());

// A window on a display of another scale keeps its CSS sizes, so no observer
// fires: a query for the current resolution stops matching then.
let resolution: MediaQueryList | undefined;
const onResolution = () => {
  watchResolution();
  onWindowResize();
};
function watchResolution() {
  resolution?.removeEventListener?.("change", onResolution);
  resolution = window.matchMedia?.(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
  resolution?.addEventListener?.("change", onResolution);
}

export function observeLatticeSize(element: Element, measure: Measurement): () => void {
  if (measurements.size === 0) {
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(entries => queueMeasurement(entries.map(entry => entry.target)));
    }
    window.addEventListener("resize", onWindowResize);
    watchResolution();
  }
  measurements.set(element, measure);
  observer?.observe(element);
  queueMeasurement([element]);
  return () => {
    observer?.unobserve(element);
    measurements.delete(element);
    pending.delete(element);
    if (measurements.size === 0) {
      observer?.disconnect();
      observer = undefined;
      window.removeEventListener("resize", onWindowResize);
      resolution?.removeEventListener?.("change", onResolution);
      resolution = undefined;
    }
  };
}
