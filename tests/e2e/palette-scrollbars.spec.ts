import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

// At 150% display scale with scroll bars shown, as on the owner's PC. Only a
// real scale (not the emulated deviceScaleFactor) snaps a 1px border to one
// device pixel, as WebView2 does on a 150% screen. Headless Chromium hides
// scroll bars unless told not to.

async function openPaletteFromSearch(page: Page) {
  await page.locator(".vx-topbar__search").click();
  const dialog = page.locator("dialog.vx-command-palette[open]");
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveCSS("transform", "none");
  return { dialog, input: dialog.locator(".vx-command-palette__input") };
}

test.use({
  launchOptions: {
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--force-device-scale-factor=1.5"],
    ignoreDefaultArgs: ["--hide-scrollbars"],
  },
});

// The window where it showed (1024 by 768 at 150%), the owner's window, a small one and a large one.
for (const [width, height] of [[1024, 768], [1333, 862], [800, 600], [1440, 930]] as const) {
test(`the palette list never grows a sideways scroll bar under the selected row at ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height });
  await installLauncherFixture(page, { language: "en-US" });
  await page.goto("/");
  const { dialog, input } = await openPaletteFromSearch(page);
  const list = dialog.locator(".vx-command-palette__list");
  const rows = await dialog.locator(".vx-command-palette__item").count();
  expect(rows).toBeGreaterThan(6);
  // The list scrolls up and down, so a vertical bar is expected; this proves
  // bars are drawn at all in this browser.
  expect(await list.evaluate((element: HTMLElement) => element.offsetWidth - element.clientWidth)).toBeGreaterThan(0);

  // The highlight glides from row to row. At 150% the row's 1px border snaps
  // to a fraction and the highlight's -1px inset sticks out by a third of a
  // pixel; Chromium then draws a horizontal bar under the list, though
  // scrollWidth rounds the sliver away. No row may bring that bar.
  for (let step = 0; step < rows; step += 1) {
    const sideways = await list.evaluate((element: HTMLElement) => element.offsetHeight - element.clientHeight);
    expect(sideways, `row ${step}`).toBe(0);
    await input.press("ArrowDown");
  }
});
}
