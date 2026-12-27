import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { waitForHomeIntro } from "./helpers/navigation";

test("floating navigation labels and native window actions remain visible at both desktop sizes", async ({ page }) => {
  await installLauncherFixture(page);
  await page.goto("/");
  await expect(page.locator("[data-layer]")).toHaveCount(2);
  for (const width of [1050, 1440]) {
    await page.setViewportSize({ width, height: width === 1050 ? 720 : 930 });
    for (const id of ["home", "library", "discover", "multiplayer", "settings"]) {
      const item = page.locator(`button[data-page="${id}"]`);
      await expect(item).toBeVisible();
      await expect(item.locator(".vx-floating-nav__label")).toBeVisible();
    }
    for (const label of ["最小化", "最大化", "关闭窗口"]) {
      const control = page.locator(".vx-window-chrome__controls").getByRole("button", { name: label, exact: true });
      await expect(control).toBeVisible();
      const bounds = await control.boundingBox();
      expect(bounds!.x).toBeGreaterThanOrEqual(0);
      expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(width);
    }
    await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeInViewport();
  }
});

test("the last page asked for wins, even before the one before it has appeared", async ({ page }) => {
  await installLauncherFixture(page);
  await page.goto("/");
  await waitForHomeIntro(page);
  // The second click comes before the first page has been drawn at all.
  const ask = (...pages: string[]) => page.evaluate(async (pages) => {
    for (const id of pages) {
      document.querySelector<HTMLElement>(`button[data-page="${id}"]`)!.click();
      for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
    }
  }, pages);
  const stage = page.locator("[data-page-stage]");
  await ask("settings", "home");
  await page.waitForTimeout(1500);
  await expect(stage).toHaveCount(1);
  await expect(stage).toHaveAttribute("data-page-stage", "home");
  await ask("library", "settings");
  await expect(page.locator('[data-page-stage="settings"]')).toHaveCSS("opacity", "1");
  await expect(stage).toHaveCount(1);
});

test("reduced motion keeps a usable scene and launch action across page changes", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await installLauncherFixture(page);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-reduced-motion", "true");
  await page.locator('button[data-page="settings"]').click();
  await page.locator('button[data-page="home"]').click();
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeVisible();
  const moving = await page.locator(".vx-home").evaluate((root) => root.getAnimations({ subtree: true })
    .filter((animation) => animation.playState === "running" && animation.effect?.getTiming().iterations === Infinity).length);
  expect(moving).toBe(0);
});
