// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Locator, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

// Every control that opens a list or a panel shares one chevron. Closed, it
// points to the side its panel opens on; open, it has turned to point back.
// The expectation comes from where each panel really opens, not from a list.

async function pointsUp(chevron: Locator): Promise<boolean> {
  return chevron.evaluate(element => {
    const matrix = new DOMMatrix(getComputedStyle(element).transform);
    return Math.round(Math.atan2(matrix.b, matrix.a) * 180 / Math.PI) === 180;
  });
}

/** Waits for the finite animations on an element and inside it to finish. */
async function settled(target: Locator) {
  await target.evaluate(element => Promise.all(element.getAnimations({ subtree: true })
    .filter(animation => Number.isFinite(Number(animation.effect?.getComputedTiming().endTime)))
    .map(animation => animation.finished.catch(() => undefined))));
}

async function checkDisclosure(page: Page, trigger: Locator, open: (trigger: Locator) => Promise<void>) {
  const chevron = trigger.locator(".vx-disclosure-chevron");
  await expect(chevron).toHaveCount(1);
  await settled(chevron);
  const closedUp = await pointsUp(chevron);
  await open(trigger);
  await expect(trigger).toHaveAttribute("aria-expanded", "true");
  const popup = page.locator(".vx-anchored-popup:popover-open");
  await expect(popup).toHaveCount(1);
  await settled(popup);
  const panel = (await popup.boundingBox())!;
  const control = (await trigger.boundingBox())!;
  const opensAbove = panel.y + panel.height <= control.y + 1;
  const opensBelow = panel.y >= control.y + control.height - 1;
  expect(opensAbove || opensBelow).toBe(true);
  expect(closedUp, "closed, the chevron points where the panel opens").toBe(opensAbove);
  await expect.poll(() => pointsUp(chevron), { message: "open, the chevron points back" }).toBe(!opensAbove);
  await page.keyboard.press("Escape");
  await expect(trigger).toHaveAttribute("aria-expanded", "false");
  await expect.poll(() => pointsUp(chevron)).toBe(opensAbove);
}

test.beforeEach(async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US", theme: "light", instanceCount: 3 });
  await page.goto("/");
  await expect(page.locator(".vx-home")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
});

test("the Home dock's pickers open upward and their chevrons say so", async ({ page }) => {
  const click = (trigger: Locator) => trigger.click();
  await checkDisclosure(page, page.locator("[data-home-picker]"), click);
  await checkDisclosure(page, page.locator("[data-home-account]"), click);
});

test("the top bar instance and the Library selects open downward", async ({ page }) => {
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  const click = (trigger: Locator) => trigger.click();
  await checkDisclosure(page, page.locator(".vx-topbar__instance"), click);
  await checkDisclosure(page, page.locator('[data-page-stage="library"] .vx-select__button').first(), click);
});
