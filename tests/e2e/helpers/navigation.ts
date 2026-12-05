import { expect, type Page } from "@playwright/test";

export type LayerPage = "downloads" | "accounts";

export async function openLayerPage(page: Page, id: LayerPage) {
  await page.locator("#main-content").focus();
  await page.keyboard.press(id === "downloads" ? "Control+6" : "Control+7");
  await expect(page.locator(`[data-layer="${id}"]`)).toHaveAttribute("aria-current", "page");
}
