// SPDX-License-Identifier: GPL-3.0-only
import { flushSync } from "react-dom";
import { isThemeTransitionActive } from "../../design/themeTransition";

type ViewTransitionDocument = Document & {
  startViewTransition?: (update: () => void) => { finished: Promise<void> };
};

const SHEET = "vx-detail-sheet";
const ICON = "vx-detail-icon";
const NAME = "vx-detail-name";

/** Names the sheet and its header identity so the browser pairs them across the swap. */
function nameParts(sheet: HTMLElement | null): HTMLElement[] {
  if (!sheet) return [];
  const identity = sheet.querySelector<HTMLElement>(".vx-detail-header__identity");
  const parts: Array<[HTMLElement | null | undefined, string]> = [
    [sheet, SHEET],
    [identity?.querySelector<HTMLElement>(".vx-instance-icon"), ICON],
    [identity?.querySelector<HTMLElement>("h1"), NAME],
  ];
  const named: HTMLElement[] = [];
  for (const [element, name] of parts) {
    if (!element) continue;
    element.style.setProperty("view-transition-name", name);
    named.push(element);
  }
  return named;
}

function unname(elements: HTMLElement[]): void {
  for (const element of elements) element.style.removeProperty("view-transition-name");
}

/**
 * Grows the open drawer sheet into the full instance page. The sheet's box
 * morphs to the page's box while its surface dissolves into the page, the icon
 * and name glide to the page header, and the receded list fades out. Without
 * View Transitions, outside the full tier, or during a theme wave, the update
 * applies at once.
 */
export function expandDetailWithTransition(update: () => void, enabled: boolean): void {
  const doc = document as ViewTransitionDocument;
  const drawer = document.querySelector<HTMLElement>(".vx-detail-drawer");
  if (!enabled || typeof doc.startViewTransition !== "function" || !drawer || isThemeTransitionActive()) {
    update();
    return;
  }
  const root = document.documentElement;
  let named = nameParts(drawer);
  const settle = () => {
    unname(named);
    named = [];
    delete root.dataset.detailExpand;
  };
  root.dataset.detailExpand = "running";
  try {
    const transition = doc.startViewTransition(() => {
      unname(named);
      flushSync(update);
      named = nameParts(document.querySelector<HTMLElement>(".vx-detail-page--page"));
    });
    transition.finished.then(settle, settle);
  } catch {
    settle();
    update();
  }
}
