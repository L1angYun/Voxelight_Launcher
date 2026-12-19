// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

test("with text selected, only a right-click on that text keeps the browser's menu", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [{ name: "Aurora", loader: "fabric" }] });
  await page.goto("/");
  await page.locator('nav button[data-page="library"]').click();
  const name = page.locator(".vx-instance-card__name", { hasText: "Aurora" });
  await expect(name).toBeVisible({ timeout: 15000 });
  const box = await page.evaluate(() => {
    const label = document.querySelector<HTMLElement>(".vx-instance-card__name")!;
    const range = document.createRange();
    range.selectNodeContents(label);
    const selection = document.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    // The guard sits on the document; a window listener hears what it decided.
    const heard: { kept: boolean; selected: boolean }[] = [];
    window.addEventListener("contextmenu", (event) => {
      heard.push({ kept: !event.defaultPrevented, selected: !document.getSelection()!.isCollapsed });
    });
    Object.assign(window, { heard });
    const rect = range.getBoundingClientRect();
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  });
  const heard = () => page.evaluate(() => (window as unknown as { heard: { kept: boolean; selected: boolean }[] }).heard);

  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2, { button: "right" });
  // The workspace around the card, still holding the selection.
  const blank = await page.evaluate(() => {
    const workspace = document.querySelector<HTMLElement>(".vx-library-workspace")!.getBoundingClientRect();
    return { x: workspace.right - 24, y: workspace.bottom - 24 };
  });
  await page.mouse.click(blank.x, blank.y, { button: "right" });

  await expect.poll(heard).toHaveLength(2);
  const [onText, beside] = await heard();
  expect(onText, "on the selected text: Copy stays").toEqual({ kept: true, selected: true });
  expect(beside.selected, "the selection was still there beside it").toBe(true);
  expect(beside.kept, "beside it: no Back, Refresh, Save as or Print").toBe(false);
});
