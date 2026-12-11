// SPDX-License-Identifier: GPL-3.0-only
import { expect, type Page } from "@playwright/test";

/**
 * The home animation selector is shown: it takes the pointer and it paints.
 * Taking the pointer alone would pass for a selector that is still invisible
 * (its surface, or in full glass each layer of its lens, at opacity 0).
 */
export async function expectAnimationSelectorShown(page: Page) {
  const picker = page.locator(".vx-home-animation-selector");
  await expect(picker).toHaveCSS("pointer-events", "auto");
  await expect.poll(() => picker.evaluate(element => {
    const surface = element.querySelector(".vx-home-animation-selector__surface");
    if (!surface) return 0;
    return Math.min(...[element, surface, ...surface.children].map(node => Number(getComputedStyle(node).opacity)));
  })).toBe(1);
}
