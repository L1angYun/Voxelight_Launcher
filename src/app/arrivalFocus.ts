// SPDX-License-Identifier: GPL-3.0-only

/**
 * A page transition focuses the arriving h1 after the stage has mounted. If a
 * popover opened during that transition already owns focus, the late arrival
 * focus would dismiss it through its own blur/dismiss logic. Treat the popover
 * as the owner and leave focus where the user put it.
 */
export function arrivalFocusIsOwnedByOverlay(active: Element | null = document.activeElement): boolean {
  if (!(active instanceof Element)) return false;
  // The popup is only mounted while it is open (or playing its exit), so any
  // focus inside it belongs to the menu and must not be taken by the page.
  if (active.closest(".vx-anchored-popup")) return true;
  const popover = active.closest("[popover]");
  if (!popover) return false;
  try {
    return popover.matches(":popover-open");
  } catch {
    // jsdom and older engines do not implement `:popover-open`.
    return false;
  }
}

/** Focus the new page's h1 (or its main landmark), unless a popover owns focus. */
export function focusPageArrival(stage: HTMLElement | null, restoreFocus: HTMLElement | null): void {
  if (arrivalFocusIsOwnedByOverlay()) return;
  if (restoreFocus?.isConnected && !restoreFocus.closest("[inert]")) {
    restoreFocus.focus({ preventScroll: true });
    if (document.activeElement === restoreFocus) return;
  }
  const main = stage?.closest("main");
  const title = stage?.querySelector<HTMLElement>("h1");
  if (title && !title.hasAttribute("tabindex")) title.tabIndex = -1;
  const target = title ?? main;
  target?.focus({ preventScroll: true });
}
