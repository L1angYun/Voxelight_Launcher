// SPDX-License-Identifier: GPL-3.0-only
import { useLayoutEffect, type RefObject } from "react";

/** True when no control has the focus: the one that had it is gone or disabled. */
export function focusIsLost(): boolean {
  return !document.activeElement || document.activeElement === document.body;
}

/**
 * A control that is disabled while its own action runs loses the keyboard
 * focus for good. This gives it back once the control works again, unless the
 * user went elsewhere in the meantime.
 */
export function useHeldFocus(ref: RefObject<HTMLElement | null>, disabled: boolean) {
  useLayoutEffect(() => {
    const control = ref.current;
    if (!disabled || !control || document.activeElement !== control) return;
    let held = true;
    const release = () => { held = false; };
    // The browser drops the focus of a disabled control without an event here.
    document.addEventListener("focusin", release);
    document.addEventListener("pointerdown", release);
    return () => {
      document.removeEventListener("focusin", release);
      document.removeEventListener("pointerdown", release);
      if (held && control.isConnected && !control.matches(":disabled") && (focusIsLost() || document.activeElement === control)) {
        control.focus({ preventScroll: true });
      }
    };
  }, [disabled, ref]);
}
