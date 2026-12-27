import { expect, type Page } from "@playwright/test";

export type LayerPage = "downloads" | "accounts";

export async function openLayerPage(page: Page, id: LayerPage) {
  await page.locator("#main-content").focus();
  await page.keyboard.press(id === "downloads" ? "Control+6" : "Control+7");
  await expect(page.locator(`[data-layer="${id}"]`)).toHaveAttribute("aria-current", "page");
}

/** Bootstrap and renderer setup precede the first draw. Give the intro its
 * own assertion from that point, including the motion-free path to off. */
export async function waitForHomeIntro(page: Page) {
  await expect(page.locator('html[data-world-intro]:not([data-world-intro-stage="pending"])')).toBeAttached();
  // A locator's last polling interval can miss the final painted frame
  // even when it arrives inside the five-second assertion window.
  await page.waitForFunction(() => document.documentElement.dataset.worldIntro === "off", null, { timeout: 5_000 });
}
