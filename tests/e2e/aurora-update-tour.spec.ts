// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type TourProfile = { tourCompleted: boolean; tourVersion?: string };

async function tourProfile(page: Page): Promise<TourProfile> {
  return page.evaluate(async () => {
    const ipc = (window as unknown as { __TAURI_INTERNALS__: { invoke(name: string): Promise<TourProfile> } }).__TAURI_INTERNALS__;
    const { tourCompleted, tourVersion } = await ipc.invoke("get_config");
    return { tourCompleted, tourVersion };
  });
}

async function writes(page: Page) {
  return page.evaluate(() => (window as unknown as { __appearanceFixtures: { calls: { name: string }[] } })
    .__appearanceFixtures.calls.map(({ name }) => name)
    .filter(name => ["save_appearance_config", "save_config", "set_tour_completed"].includes(name)));
}

for (const [language, tier, title] of [
  ["zh-CN", "full", "Voxelight 0.8 新功能"],
  ["en-US", "fade", "What’s new in Voxelight 0.8"],
  ["zh-TW", "none", "Voxelight 0.8 新功能"],
  ["ja-JP", "none", "Voxelight 0.8 の新機能"],
  ["ko-KR", "none", "Voxelight 0.8의 새로운 기능"],
  ["ru-RU", "none", "Что нового в Voxelight 0.8"],
  ["es-ES", "none", "Novedades de Voxelight 0.8"],
] as const) {
  test(`Aurora upgrade in ${language} with ${tier} motion`, async ({ page }, info) => {
    await page.setViewportSize({ width: 1050, height: 720 });
    await page.emulateMedia({ reducedMotion: tier === "none" ? "reduce" : "no-preference" });
    await installLauncherFixture(page, {
      language, effects: tier === "fade" ? "lite" : "full", theme: tier === "fade" ? "light" : "dark",
      tourCompleted: true, settingsOperationLocked: true,
    });
    await page.goto("/");
    const card = page.getByRole("dialog", { name: title });
    await expect(card).toBeVisible({ timeout: 15000 });
    await expect(card).toHaveAttribute("data-tour-total", "2");
    await expect(card).toHaveAttribute("data-motion-tier", tier);
    await expect(card.getByRole("heading")).toBeFocused();
    await expect(card.getByRole("listitem").filter({ has: page.locator(".vx-oobe__map-title") })).toHaveCount(3);
    expect(await tourProfile(page)).toEqual({ tourCompleted: true, tourVersion: "0.8" });
    const next = card.locator(".vx-tour__actions button").last();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const height = await card.evaluate(element => element.clientHeight);
    for (const step of [1, 2]) {
      await expect(card).toHaveAttribute("data-tour-step", String(step));
      await expect(card.locator(".vx-tour__head button").last()).toBeEnabled();
      await expect(card).not.toContainText("shell:tour");
      await expect(next).toBeInViewport({ ratio: 1 });
      await expect.poll(() => card.locator(".vx-tour__scroll").evaluate(element =>
        Math.max(element.scrollHeight - element.clientHeight, element.scrollWidth - element.clientWidth))).toBe(0);
      expect(await card.evaluate(element => element.clientHeight)).toBe(height);
      if (["zh-CN", "en-US", "ru-RU"].includes(language)) {
        await page.screenshot({ path: info.outputPath(`Aurora-${language}-${step}.png`), animations: "disabled" });
      }
      if (step === 1) await next.press("Enter");
    }
    await expect(card.locator('[data-launch-step="files"]')).toBeVisible();
    await expect(card.locator("kbd")).toHaveCount(3);
    if (tier === "none") await page.keyboard.press("Escape");
    else if (tier === "fade") await card.locator(".vx-tour__head").getByRole("button", { name: "Skip" }).click();
    else await next.click();
    await expect(page.locator(".vx-tour")).toHaveCount(0);
    await expect(page.locator("main")).toBeFocused();
    expect(await writes(page)).toEqual(["set_tour_completed"]);
    expect(await tourProfile(page)).toEqual({ tourCompleted: true, tourVersion: "0.8" });
  });
}

test("Aurora waits for both a download and a game, then stays closed on the next launch", async ({ page, context }) => {
  await installLauncherFixture(page, { tourCompleted: true, tourVersion: "0.7", gameFolderDownloadActive: true, effects: "lite" });
  await page.goto("/");
  await expect(page.locator(".vx-home__stage")).toBeVisible();
  await expect(page.locator("[data-queue-state][data-has-work]")).toBeVisible();
  expect(await tourProfile(page)).toEqual({ tourCompleted: true, tourVersion: "0.7" });
  await page.evaluate(() => {
    const { emit } = (window as unknown as { __appearanceFixtures: { emit(name: string, value: unknown): void } }).__appearanceFixtures;
    emit("launcher://games", [{ gameId: "Aurora", pid: 27, versionId: "1.21.1", instanceId: "fixture-world" }]);
    emit("launcher://tasks", { revision: 1, tasks: [] });
  });
  await expect(page.locator('[data-launch-action="running"]')).toBeVisible();
  await expect(page.locator("[data-queue-state][data-has-work]")).toHaveCount(0);
  await expect(page.locator(".vx-tour")).toHaveCount(0);
  expect(await writes(page)).toEqual([]);
  await page.evaluate(() => (window as unknown as { __appearanceFixtures: { exitGame(): void } }).__appearanceFixtures.exitGame());
  const card = page.locator('[data-tour-kind="update"]');
  await expect(card).toBeVisible();
  await card.getByRole("button", { name: "跳过" }).click();
  await expect(card).toHaveCount(0);
  const profile = await tourProfile(page);
  expect(profile.tourVersion).toBe("0.8");
  const reopened = await context.newPage();
  await installLauncherFixture(reopened, { ...profile, effects: "lite" });
  await reopened.goto("/");
  await expect(reopened.locator(".vx-home__stage")).toBeVisible();
  await expect(reopened.locator(".vx-tour")).toHaveCount(0);
  expect(await writes(reopened)).toEqual([]);
});

test("Aurora yields to the startup update dialog without consuming the tour", async ({ page }) => {
  await installLauncherFixture(page, { tourCompleted: true, effects: "lite", launcherUpdate: { latestVersion: "99.0.0" } });
  await page.goto("/");
  const dialog = page.locator("dialog.vx-update-dialog");
  await expect(dialog).toBeVisible();
  await expect(page.locator(".vx-tour")).toHaveCount(0);
  expect(await writes(page)).toEqual([]);
  await dialog.getByRole("button", { name: "稍后", exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(page.locator('[data-tour-kind="update"] .vx-tour__heading')).toBeFocused();
  expect(await writes(page)).toEqual(["set_tour_completed"]);
});
