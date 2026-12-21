import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

const samples = [
  { language: "zh-CN", theme: "dark", effects: "full", width: 1440, height: 930 },
  { language: "ru-RU", theme: "light", effects: "lite", width: 1050, height: 720 },
  { language: "en-US", theme: "light", effects: "full", width: 1680, height: 1000 },
  { language: "es-ES", theme: "dark", effects: "lite", width: 1050, height: 720 },
  { language: "ja-JP", theme: "light", effects: "full", width: 1050, height: 720 },
  { language: "ko-KR", theme: "dark", effects: "lite", width: 1050, height: 720 },
  { language: "zh-TW", theme: "dark", effects: "full", width: 1050, height: 720 },
] as const;

async function openAurora(page: Page, sample: typeof samples[number]) {
  const { language, theme, effects, width, height } = sample;
  await page.setViewportSize({ width, height });
  if (language === "es-ES") await page.emulateMedia({ reducedMotion: "reduce" });
  await page.route("**/*", route => ["localhost", "127.0.0.1"].includes(new URL(route.request().url()).hostname)
    ? route.continue() : route.abort());
  await installLauncherFixture(page, {
    language, theme, effects, firstInstanceName: "Aurora", instanceLoader: "fabric", playHistory: true,
  });
  await page.addInitScript(() => {
    const bridge = (window as unknown as { __TAURI_INTERNALS__: {
      invoke(name: string, args?: Record<string, unknown>): Promise<unknown>;
    } }).__TAURI_INTERNALS__;
    const original = bridge.invoke;
    const requests: string[] = [];
    Object.assign(window, { auroraBackups: requests });
    bridge.invoke = async (name, args) => {
      if (name === "list_instance_backups") {
        requests.push(name);
        const backups = ["12:19:36", "12:18:27", "08:04:15"].map((time, index) => ({
          id: "aurora-" + index, instanceId: "fixture-world", versionId: "fabric-loader-0.16.9-1.21.1",
          loaderSwitch: index === 1,
          size: (184 - index * 7) * 1024 * 1024, createdAt: "2026-10-25T" + time + "Z", path: "Aurora-" + index + ".zip",
        }));
        return { backups, warnings: [], recovery: null };
      }
      if (["backup_instance", "restore_instance_backup", "recover_instance_restore"].includes(name)) {
        requests.push(name);
        throw new Error("Unexpected Aurora write");
      }
      return original(name, args);
    };
  });
  await page.goto("/");
  await page.locator('nav button[data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  await page.locator(".vx-instance-card__select").first().click();
  await expect(page.locator(".vx-modpack__line")).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  await page.locator(".vx-detail-drawer").evaluate(el => Promise.all(el.getAnimations().map(anim => anim.finished)));
  await page.mouse.move(1, 1);
}

const requests = (page: Page) => page.evaluate(() => (window as unknown as { auroraBackups: string[] }).auroraBackups);

test.use({ timezoneId: "UTC" });

for (const sample of samples) {
  test("Aurora overview " + sample.language, async ({ page }, info) => {
    await openAurora(page, sample);
    const overview = page.locator(".vx-overview");
    const actions = overview.locator(".vx-overview__operations .vx-action-row");
    const open = actions.locator('button[aria-haspopup="dialog"]').first();
    await expect(overview.locator(".vx-preflight__item")).toHaveCount(4);
    await expect(overview.locator(".vx-facts dt")).toHaveCount(5);
    await expect(actions.locator(".vx-button--secondary")).toHaveCount(4);
    await expect(overview.locator(".vx-modpack__line span")).toHaveText(/\S/);
    await expect(open).toBeInViewport({ ratio: 1 });
    await expect(overview.locator(".vx-overview__preflight")).toBeInViewport({ ratio: 1 });
    await expect(overview.locator(".vx-overview__facts")).toBeInViewport({ ratio: 1 });
    const overflow = await overview.evaluate(node => [...node.querySelectorAll<HTMLElement>(
      ".vx-preflight__detail, .vx-button__label, .vx-action-row, .vx-modpack__line, .vx-facts dd",
    )].filter(el => el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1).map(el => el.className));
    expect(overflow).toEqual([]);
    expect(await requests(page)).toEqual([]);
    await page.waitForTimeout(450);
    await page.screenshot({ path: info.outputPath("after-" + sample.language + ".png") });
    await open.click();
    const dialog = page.locator(".vx-detail-backup-dialog[open]");
    const chooser = dialog.getByRole("combobox");
    await expect(chooser).toBeVisible();
    await expect(dialog.locator(".vx-dialog__footer button").last()).toBeDisabled();
    await expect(dialog).toBeInViewport({ ratio: 1 });
    expect(await requests(page)).toEqual(["list_instance_backups"]);
    if (sample.language === "ru-RU") {
      await chooser.click();
      await expect(page.locator('[data-value="aurora-0"]')).toBeVisible();
      await page.waitForTimeout(300);
      await page.screenshot({ path: info.outputPath("backups-ru.png") });
    }
    if (sample.language === "en-US") {
      await dialog.locator("[data-dialog-close]").click();
      await page.locator(".vx-detail-header__actions .lucide-maximize-2").click();
      await expect(page.locator(".vx-detail-page--page .vx-overview__operations")).toBeVisible();
      await page.waitForTimeout(500);
      await page.screenshot({ path: info.outputPath("page.png") });
      expect(await requests(page)).toEqual(["list_instance_backups"]);
    }
  });
}

test("Aurora restores only after an explicit choice and confirmation", async ({ page }, info) => {
  await openAurora(page, samples[0]);
  await page.getByRole("button", { name: "备份与恢复", exact: true }).click();
  const dialog = page.locator(".vx-detail-backup-dialog[open]");
  const chooser = dialog.getByRole("combobox", { name: "选择要恢复的备份" });
  const restore = dialog.getByRole("button", { name: "恢复备份", exact: true });
  await expect(restore).toBeDisabled();
  await chooser.click();
  await expect(page.locator('[data-value="aurora-0"]')).toContainText("12:19:36");
  const second = page.locator('[data-value="aurora-1"]');
  await expect(second).toContainText("12:18:27");
  await expect(second).toContainText("更换加载器前自动备份");
  await expect(page.locator('[data-value="aurora-0"]')).not.toContainText("更换加载器前自动备份");
  await expect(second).toContainText(/177\s*MiB/);
  await page.waitForTimeout(300);
  await page.screenshot({ path: info.outputPath("after-backups.png") });
  await second.click();
  await expect(chooser).toContainText(/177\s*MiB/);
  await expect(restore).toBeEnabled();
  expect(await requests(page)).toEqual(["list_instance_backups"]);
  await restore.click();
  const confirmation = page.locator("dialog[open]").filter({ has: page.locator("[data-confirm-cancel]") });
  await expect(confirmation).toContainText("Aurora");
  await expect(confirmation).toContainText("12:18:27");
  await expect(confirmation).toContainText(/177\s*MiB/);
  await expect(confirmation.locator("[data-confirm-cancel]")).toBeFocused();
  await page.waitForTimeout(300);
  await page.screenshot({ path: info.outputPath("confirm.png") });
  await page.keyboard.press("Enter");
  await expect(confirmation).toHaveCount(0);
  await dialog.locator("[data-dialog-close]").click();
  await page.locator(".vx-detail-manage").click();
  await page.locator(".vx-menu__item").filter({ hasText: "备份与恢复" }).click();
  await expect(chooser).toBeVisible();
  await expect(restore).toBeDisabled();
  expect(await requests(page)).toEqual(["list_instance_backups", "list_instance_backups"]);
});
