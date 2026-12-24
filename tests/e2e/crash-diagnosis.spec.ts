import { expect, test, type Page } from "@playwright/test";
import type { Diagnosis } from "../../src/features/library/types";
import { installLauncherFixture } from "./fixtures";

const iris: Diagnosis = {
  kind: "mods", topic: "mixinFailed", reviewHash: "fixture", logPath: null,
  excerpt: "[12:00:01] [main/ERROR]: Mixin apply for mod iris failed",
  finding: { cause: "mixinFailed", subject: "Iris", file: "iris-1.7.2+mc1.20.1.jar" },
};
const loader: Diagnosis = {
  kind: "mods", topic: "loaderAdvice", reviewHash: "fixture", logPath: null, excerpt: "",
  finding: { cause: "loaderAdvice", items: [
    "Replace mod 'Sodium' (sodium) 0.5.8+mc1.20.1 with version 0.5.3.",
    "Replace mod 'Lithium' (lithium) 0.12.1 with any version that is compatible with: minecraft 1.20.1",
  ] },
};

const long = "UnbrokenName".repeat(14);
const endless: Diagnosis = {
  kind: "mods", topic: "modFailed", reviewHash: "fixture", logPath: null, excerpt: "",
  finding: { cause: "modFailed", subject: long, file: `${long}.jar` },
};

async function openLogs(page: Page) {
  await page.locator('nav button[data-page="library"]').click();
  await page.locator(".vx-instance-card__select").first().click();
  await page.locator('[role="tab"][data-tab="logs"]').click();
}

test("the crash card names the cause and the first step without Lumen", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1, diagnosis: iris, launchProgress: [1], manualLaunchCompletion: true });
  await page.goto("/");
  await page.locator("[data-launch-primary]").click();
  await expect(page.locator('[data-launch-action="preparing"]')).toBeVisible();
  await page.evaluate(() => (window as unknown as { __completeFixtureLaunch(): void }).__completeFixtureLaunch());
  await expect(page.locator('[data-launch-action="running"]')).toBeVisible();
  await page.evaluate(() => (window as unknown as { __appearanceFixtures: { exitGame(code: number): void } }).__appearanceFixtures.exitGame(1));
  const card = page.locator(".vx-home__dock-notice");
  await expect(card.locator(".vx-home__crash-cause")).toHaveText("Iris is not compatible");
  await expect(card).toContainText("Update Iris and check that it supports your Minecraft version");
});

for (const [name, diagnosis, texts] of [
  ["mod", iris, ["Iris is not compatible", "File: iris-1.7.2+mc1.20.1.jar", "If it still fails, disable it"]],
  ["a long name", endless, [`${long} failed`, `File: ${long}.jar`, `Update ${long}`]],
  ["loader", loader, ["What the loader says", "Replace mod 'Sodium'", "Install, replace or remove mods"]],
] as const) {
  test(`the diagnosis window shows what the rules found: ${name}`, async ({ page }) => {
    await page.setViewportSize({ width: 960, height: 640 });
    await installLauncherFixture(page, { language: "en-US", instanceCount: 1, diagnosis });
    await page.goto("/");
    await openLogs(page);
    await page.getByRole("button", { name: "Analyze last error" }).click();
    const dialog = page.locator("dialog[open]");
    for (const text of texts) await expect(dialog).toContainText(text);
    // Long names and loader lines wrap inside the window.
    for (const part of [".vx-dialog__header", ".vx-dialog__body", ".vx-logs__diagnosis"]) {
      expect(await dialog.locator(part).evaluate(node => node.scrollWidth - node.clientWidth), part).toBeLessThanOrEqual(0);
    }
  });
}
