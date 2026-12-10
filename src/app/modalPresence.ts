import { useSyncExternalStore } from "react";
import { MOTION } from "../design/motion";

const dialogs = new Map<HTMLElement, (() => void) | null>();
const listeners = new Set<() => void>();

export const modalPresence = {
  getSnapshot: () => dialogs.size,
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  },
};

export function useModalPresence() {
  return useSyncExternalStore(modalPresence.subscribe, modalPresence.getSnapshot, () => 0);
}

function publish() {
  for (const listener of listeners) listener();
}

/** CSS owns the exit. This also works when no transitionend is dispatched. */
function overlayExitMs(element: HTMLElement, fallback = MOTION.duration.exit * 1000): number {
  const duration = getComputedStyle(element).getPropertyValue("--duration-exit").trim();
  return duration ? Number.parseFloat(duration) * (duration.endsWith("ms") ? 1 : 1000) : fallback;
}

/** Keep visual ownership through the CSS exit, with a timer for hosts without transitions. */
export function afterOverlayExit(element: HTMLElement, onExit: () => void, fallback?: number): () => void {
  const duration = overlayExitMs(element, fallback);
  if (!duration) {
    onExit();
    return () => {};
  }
  const transition = element.getAnimations?.().find(item =>
    "transitionProperty" in item && item.transitionProperty === "opacity");
  let waiting = true;
  const done = () => {
    if (!waiting) return;
    waiting = false;
    onExit();
  };
  if (transition) {
    void transition.finished.then(done, done);
    return () => { waiting = false; };
  }
  const timer = setTimeout(done, duration);
  return () => { clearTimeout(timer); };
}

export function setOverlayPresence(element: HTMLElement, open: boolean, unmounting = false) {
  const pending = dialogs.get(element);
  if (open) {
    if (pending != null) pending();
    dialogs.set(element, null);
    if (pending === undefined) publish();
    return;
  }
  if (pending === undefined) return;
  // Unmounting removes the visual exit. An already scheduled native close
  // event must leave the first close's deadline in place.
  if (pending !== null && !unmounting) return;
  if (pending !== null) pending();
  const release = () => {
    if (dialogs.delete(element)) publish();
  };
  if (unmounting) {
    release();
    return;
  }
  const cancel = afterOverlayExit(element, release);
  if (dialogs.has(element)) dialogs.set(element, cancel);
}

export function setDialogPresence(dialog: HTMLDialogElement, open: boolean, unmounting = false) {
  setOverlayPresence(dialog, open, unmounting);
}
