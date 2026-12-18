import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

// Every icon-only control in the window bar keeps its icon in the middle of
// its own surface (an empty label beside the icon used to push it aside).
test("the window bar's icon controls centre their icons", async ({ page }) => {
  await installLauncherFixture(page, { language: "zh-CN", assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" } });
  await page.goto("/");
  await expect(page.locator(".vx-topbar__lumen")).toBeVisible({ timeout: 30_000 });
  await page.waitForTimeout(800);
  const offsets = await page.locator(".vx-topbar .vx-button").evaluateAll((buttons) => buttons
    .filter((button) => !button.querySelector(".vx-button__label")?.textContent?.trim())
    .map((button) => {
      const icon = button.querySelector(".vx-button__icon svg, .vx-button__icon img");
      if (!icon) return null;
      const outer = button.getBoundingClientRect();
      const inner = icon.getBoundingClientRect();
      return {
        name: button.getAttribute("aria-label") ?? button.className,
        dx: Math.round((inner.x + inner.width / 2 - (outer.x + outer.width / 2)) * 10) / 10,
        dy: Math.round((inner.y + inner.height / 2 - (outer.y + outer.height / 2)) * 10) / 10,
      };
    }).filter(Boolean));
  expect(offsets.length).toBeGreaterThan(0);
  for (const offset of offsets) {
    expect(Math.abs(offset!.dx), offset!.name).toBeLessThanOrEqual(0.5);
    expect(Math.abs(offset!.dy), offset!.name).toBeLessThanOrEqual(0.5);
  }
});
