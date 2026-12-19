import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

// The reading column keeps 1280 up to a 1920 window. A larger window shows more
// of each page, up to 1600, instead of leaving wider empty margins beside it.
async function open(page: Page, width: number, height: number, route: "library" | "settings") {
  await page.setViewportSize({ width, height });
  await installLauncherFixture(page, { language: "zh-CN", instanceCount: 9 });
  await page.goto("/");
  await page.locator(`nav button[data-page="${route}"]`).click();
  await expect(page.locator(`[data-page-stage="${route}"]`)).toHaveCSS("opacity", "1", { timeout: 15_000 });
}

async function column(page: Page, selector: string) {
  const box = (await page.locator(selector).first().boundingBox())!;
  return { width: Math.round(box.width), centre: box.x + box.width / 2 };
}

for (const [width, height, reading, cards] of [[1920, 1080, 1280, 3], [2560, 1392, 1600, 4], [3440, 1392, 1600, 4]] as const) {
  test(`a ${width} window reads its pages in a ${reading} column`, async ({ page }) => {
    await open(page, width, height, "library");
    const library = await column(page, ".vx-library-page");
    expect(library.width).toBe(reading);
    // Centred in the window, give or take the scroll bar's reserved gutter.
    expect(Math.abs(library.centre - width / 2)).toBeLessThanOrEqual(10);
    const sheet = page.locator(".vx-instance-sheet").first();
    await expect.poll(() => sheet.evaluate((node) => getComputedStyle(node).gridTemplateColumns.split(" ").length)).toBe(cards);

    await page.locator('nav button[data-page="settings"]').click();
    await expect(page.locator('[data-page-stage="settings"]')).toHaveCSS("opacity", "1", { timeout: 15_000 });
    expect((await column(page, '[data-page-stage="settings"] .vx-page-shell')).width).toBe(reading);
  });
}
