import { flushSync } from "react-dom";

export interface ThemeWaveOrigin {
  x: number;
  y: number;
}

const WAVE_QUANTUM_PX = 8;

/**
 * Runs a manual light/dark change wrapped in an 8 px quantized radial View Transition
 * when supported and permitted by effect/accessibility preferences. A change that leaves
 * the resolved theme as it was skips the wave; accent colours cross-fade on their own.
 */
export function runThemeWaveTransition({
  apply,
  origin,
  enabled,
}: {
  apply: () => void;
  origin?: ThemeWaveOrigin;
  enabled: boolean;
}): void {
  if (!enabled || typeof document === "undefined" || typeof document.startViewTransition !== "function") {
    apply();
    return;
  }
  const root = document.documentElement;
  // An open menu (the theme picker itself) would be captured in the old-state snapshot and
  // drawn over the first wave frame; close every open popover before the snapshot.
  for (const element of document.querySelectorAll<HTMLElement>("[popover]")) {
    try {
      if (element.matches(":popover-open")) element.hidePopover();
    } catch {
      /* jsdom or an older engine without popovers */
    }
  }
  const themeBefore = root.dataset.theme;
  const vw = Math.max(1, window.innerWidth || 1280);
  const vh = Math.max(1, window.innerHeight || 720);
  const rawX = origin && Number.isFinite(origin.x) ? origin.x : vw / 2;
  const rawY = origin && Number.isFinite(origin.y) ? origin.y : vh / 2;
  const x = Math.round(rawX / WAVE_QUANTUM_PX) * WAVE_QUANTUM_PX;
  const y = Math.round(rawY / WAVE_QUANTUM_PX) * WAVE_QUANTUM_PX;
  const maxRadius = Math.ceil(Math.hypot(Math.max(x, vw - x), Math.max(y, vh - y)) / WAVE_QUANTUM_PX) * WAVE_QUANTUM_PX;
  root.style.setProperty("--vx-theme-wave-x", `${x}px`);
  root.style.setProperty("--vx-theme-wave-y", `${y}px`);
  root.style.setProperty("--vx-theme-wave-r", `${maxRadius}px`);
  const vt = document.startViewTransition(() => {
    flushSync(apply);
  });
  void Promise.resolve(vt?.updateCallbackDone)
    .then(() => {
      if (root.dataset.theme === themeBefore) vt?.skipTransition?.();
    })
    .catch(() => {});
  void Promise.resolve(vt?.finished)
    .catch(() => {})
    .finally(() => {
      root.style.removeProperty("--vx-theme-wave-x");
      root.style.removeProperty("--vx-theme-wave-y");
      root.style.removeProperty("--vx-theme-wave-r");
    });
}
