import { flushSync } from "react-dom";

export interface ThemeWaveOrigin {
  x: number;
  y: number;
}

export type ResolvedTheme = "light" | "dark";

const WAVE_QUANTUM_PX = 8;

let themeTransitionDepth = 0;
const settledListeners = new Set<() => void>();

export function isThemeTransitionActive(): boolean {
  return themeTransitionDepth > 0;
}

export function onThemeTransitionSettled(listener: () => void): () => void {
  if (themeTransitionDepth === 0) {
    listener();
    return () => {};
  }
  settledListeners.add(listener);
  return () => {
    settledListeners.delete(listener);
  };
}

function flushSettledListeners(): void {
  if (settledListeners.size === 0) return;
  const listeners = [...settledListeners];
  settledListeners.clear();
  for (const listener of listeners) listener();
}

/**
 * Runs a manual light/dark change wrapped in an 8 px quantized radial View Transition
 * when supported and permitted by effect/accessibility preferences. A change that leaves
 * the resolved theme as it was skips the wave entirely (no snapshot, no frame);
 * accent colours cross-fade on their own. Callers that cannot name the resolved
 * target may omit `nextTheme`; the transition is then skipped after the update if
 * the theme did not change.
 */
export function runThemeWaveTransition({
  apply,
  origin,
  enabled,
  nextTheme,
}: {
  apply: () => void;
  origin?: ThemeWaveOrigin;
  enabled: boolean;
  nextTheme?: ResolvedTheme;
}): void {
  if (typeof document === "undefined") {
    apply();
    return;
  }
  const root = document.documentElement;
  const themeBefore = root.dataset.theme;
  // No real light↔dark change: apply directly, without creating a view
  // transition. This is what keeps "follow system → explicit dark" (already
  // dark) and accent-only edits wave-free.
  if (nextTheme !== undefined && nextTheme === themeBefore) {
    apply();
    return;
  }
  if (!enabled || typeof document.startViewTransition !== "function") {
    apply();
    return;
  }
  // An open menu (the theme picker itself) would be captured in the old-state snapshot and
  // drawn over the first wave frame; close every open popover before the snapshot.
  for (const element of document.querySelectorAll<HTMLElement>("[popover]")) {
    try {
      if (element.matches(":popover-open")) element.hidePopover();
    } catch {
      /* jsdom or an older engine without popovers */
    }
  }
  const vw = Math.max(1, window.innerWidth || 1280);
  const vh = Math.max(1, window.innerHeight || 720);
  const rawX = origin && Number.isFinite(origin.x) ? origin.x : vw / 2;
  const rawY = origin && Number.isFinite(origin.y) ? origin.y : vh / 2;
  const x = Math.round(rawX / WAVE_QUANTUM_PX) * WAVE_QUANTUM_PX;
  const y = Math.round(rawY / WAVE_QUANTUM_PX) * WAVE_QUANTUM_PX;
  const maxRadius = Math.ceil(Math.hypot(Math.max(x, vw - x), Math.max(y, vh - y)) / WAVE_QUANTUM_PX) * WAVE_QUANTUM_PX;
  themeTransitionDepth += 1;
  root.dataset.themeSwitching = "true";
  root.style.setProperty("--vx-theme-wave-x", `${x}px`);
  root.style.setProperty("--vx-theme-wave-y", `${y}px`);
  root.style.setProperty("--vx-theme-wave-r", `${maxRadius}px`);
  let vt: ViewTransition | undefined;
  let cleaned = false;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    delete root.dataset.themeSwitching;
    delete root.dataset.themeWave;
    root.style.removeProperty("--vx-theme-wave-x");
    root.style.removeProperty("--vx-theme-wave-y");
    root.style.removeProperty("--vx-theme-wave-r");
    themeTransitionDepth = Math.max(0, themeTransitionDepth - 1);
    if (themeTransitionDepth === 0) flushSettledListeners();
  };
  try {
    vt = document.startViewTransition(() => {
      flushSync(apply);
    });
  } catch (error) {
    cleanup();
    throw error;
  }
  let settled = false;
  // The snapshot capture can take hundreds of milliseconds under load. The
  // new root is masked until the transition is ready; only then arm the wave,
  // so its 240 ms are all seen instead of being consumed by the capture.
  void Promise.resolve(vt?.ready)
    .then(() => {
      if (!settled && root.dataset.theme !== themeBefore) root.dataset.themeWave = "running";
    })
    .catch(() => {});
  void Promise.resolve(vt?.updateCallbackDone)
    .then(() => {
      if (root.dataset.theme === themeBefore) vt?.skipTransition?.();
    })
    .catch(() => {});
  void Promise.resolve(vt?.finished)
    .catch(() => {})
    .finally(() => {
      settled = true;
      cleanup();
    });
}
