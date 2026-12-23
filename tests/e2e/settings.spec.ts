import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { selectValue } from "./select-helpers";
import packageJson from "../../package.json" with { type: "json" };

function mockSettings(page: Page) {
  return page.addInitScript(() => {
    let configured = false;
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const record = (result: unknown) => {
        (window as unknown as {
          __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
        }).__appearanceFixtures.calls.push({ name, args });
        return result;
      };
      if (name === "notifications_disabled") return record(true);
      if (name === "open_notification_settings") return record(null);
      if (name === "get_service_status") return record({ curseforgeConfigured: configured, microsoftConfigured: true });
      if (name === "set_service_secret") {
        configured = Boolean(args?.secret);
        return record(configured);
      }
      if (name === "detect_java") return record([{ path: "C:\\SyntheticFixture\\java.exe", version: "21.0.1", major: 21 }]);
      if (name === "choose_launcher_path") {
        if (args?.purpose === "gameDirectory") return record(["C:\\ChangedFixture"]);
        if (args?.purpose === "presetRead" || args?.purpose === "presetWrite") return record(["C:\\SyntheticFixture\\preset.json"]);
        if (args?.purpose === "background") return record(["C:\\SyntheticFixture\\background.png"]);
      }
      if (name === "set_launcher_background") {
        const bootstrap = await original("bootstrap") as { config: Record<string, unknown> };
        const next = { ...bootstrap.config, customBackground: args?.path ?? null };
        await original("save_config", { config: next });
        return record(next);
      }
      if (name === "export_launcher_config") return record(args?.path);
      if (name === "import_launcher_config") {
        const bootstrap = await original("bootstrap") as { config: Record<string, unknown> };
        const next = { ...bootstrap.config, effects: "lite", accentSource: "system" };
        const saved = await original("save_config", { config: next });
        return record({ config: saved, heapArgumentsRemoved: false });
      }
      return original(name, args);
    };
  });
}

async function calls(page: Page) {
  return page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
  }).__appearanceFixtures.calls);
}

async function openSettings(page: Page) {
  await page.goto("/?next-ui");
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置", exact: true })).toBeVisible();
}

async function persistedConfig(page: Page) {
  return page.evaluate(async () => (await (window as unknown as {
    __TAURI_INTERNALS__: { invoke: (name: string) => Promise<{ config: Record<string, unknown> }> };
  }).__TAURI_INTERNALS__.invoke("bootstrap")).config);
}

test("Settings uses the 248 px rail and the panel workspace with no save bar", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await page.goto("/?next-ui");
  await page.locator('[data-page="settings"]').click();
  await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
  // The page lands with a little depth (enter scale 1.012), so the widths are
  // read once the entrance has settled.
  const width = (selector: string) => page.locator(selector).evaluate((element) => Math.round(element.getBoundingClientRect().width));
  await expect.poll(() => width(".vx-settings-rail")).toBe(248);
  await expect.poll(() => width(".vx-settings-content.vx-panel")).toBe(944);
  await expect(page.locator(".vx-settings-sticky-save")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Save settings", exact: true })).toHaveCount(0);
  await expect(page.locator(".vx-settings-save-status")).toHaveCount(1);
  await expect(page.locator(".vx-settings-rail .vx-settings-save-status")).toHaveCount(1);
  await expect(page.locator(".vx-page-header .vx-settings-save-status")).toHaveCount(0);

  await page.setViewportSize({ width: 1050, height: 720 });
  const narrowPanel = await page.locator(".vx-settings-content.vx-panel")
    .evaluate((element) => element.getBoundingClientRect().width);
  // 730 with overlay scrollbars; a classic 15 px gutter leaves 715.
  expect(narrowPanel).toBeGreaterThanOrEqual(715);
  expect(narrowPanel).toBeLessThanOrEqual(730);
  const narrowRail = await page.locator(".vx-settings-rail").evaluate((element) => element.getBoundingClientRect().width);
  expect(Math.round(narrowRail)).toBe(248);
  await page.locator(".vx-settings-nav").getByRole("button", { name: "Appearance", exact: true }).click();
  await expect(page.getByRole("checkbox", { name: "Windows notifications" })).toBeChecked();
  await expect(page.getByRole("button", { name: "Open notification settings" })).toHaveCount(0);
});

test("appearance and language preview immediately and auto-save without a save action", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await mockSettings(page);
  await page.goto("/?next-ui");
  await page.locator('[data-page="settings"]').click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.locator(".vx-settings-nav").getByRole("button", { name: "Appearance", exact: true }).click();
  const notifications = page.getByRole("checkbox", { name: "Windows notifications" });
  await expect(notifications).toBeChecked();
  await page.getByRole("button", { name: "Open notification settings" }).click();
  expect((await calls(page)).some(call => call.name === "open_notification_settings")).toBe(true);
  await notifications.uncheck();
  // A Windows switch does not matter once the launcher sends nothing.
  await expect(page.getByRole("button", { name: "Open notification settings" })).toHaveCount(0);
  const effects = page.getByRole("combobox", { name: "Effects level", exact: true });
  await effects.click();
  await expect(page.getByRole("listbox", { name: "Effects level", exact: true }).getByRole("option")).toHaveCount(2);
  await effects.press("Escape");
  await selectValue(page, "Effects level", "lite");
  await expect(page.locator("html")).toHaveAttribute("data-effects", "lite");
  const followSystem = page.getByRole("radio", { name: "Follow system", exact: true });
  await expect(followSystem).toHaveAttribute("aria-checked", "true");
  await followSystem.click();
  await expect(page.locator("html")).toHaveAttribute("data-accent-source", "system");
  await expect(page.locator('[data-settings-target="appearance-accent-color"]')).toHaveCount(0);
  await page.getByRole("radio", { name: "Custom", exact: true }).click();
  await expect(page.locator('[data-settings-target="appearance-accent-color"]')).toHaveCount(1);
  await page.getByRole("radio", { name: "Indigo", exact: true }).click();
  await expect(page.locator('[data-settings-target="appearance-accent-color"]')).toHaveCount(0);
  await selectValue(page, "Theme", "light");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await selectValue(page, "Language", "zh-CN");
  await expect(page.getByRole("heading", { name: "设置", exact: true })).toBeVisible();
  // The language switch itself is the last change, so the status already speaks zh-CN.
  await expect(page.locator(".vx-settings-save-status__label")).toHaveText(/保存中|已保存/);
  await expect(page.locator(".vx-settings-save-status__label")).toHaveText("已保存", { timeout: 700 });
  await expect.poll(async () => (await persistedConfig(page))).toMatchObject({
    notificationsEnabled: false,
    effects: "lite",
    theme: "light",
    language: "zh-CN",
  });
  const saves = (await calls(page)).filter((call) => call.name === "save_config" || call.name === "save_appearance_config");
  expect(saves.length).toBeGreaterThan(0);
  expect(saves.every((call) => call.name === "save_appearance_config")).toBe(true);
  expect(saves.every((call) => !("soundEnabled" in ((call.args?.patch as Record<string, unknown>) ?? {})))).toBe(true);
});

test("game, Java and download fields save themselves across section switches", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await mockSettings(page);
  await page.goto("/?next-ui");
  await page.locator('[data-page="settings"]').click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "Game", exact: true }).click();
  await page.getByRole("checkbox", { name: "Version isolation", exact: true }).uncheck();
  await page.getByRole("spinbutton", { name: "Game window width", exact: true }).fill("1600");
  await page.getByRole("spinbutton", { name: "Game window height", exact: true }).fill("900");
  await page.keyboard.press("Tab");
  await page.locator(".vx-settings-nav").getByRole("button", { name: "Java", exact: true }).click();
  await page.getByRole("button", { name: "Detect Java", exact: true }).click();
  await page.getByRole("option", { name: /Java 21/ }).click();
  await page.getByRole("button", { name: "Manual memory", exact: true }).click();
  await page.getByRole("spinbutton", { name: "Maximum memory (MB)", exact: true }).fill("8192");
  await page.getByRole("textbox", { name: "JVM arguments", exact: true }).fill("-XX:+UseG1GC");
  await page.getByRole("checkbox", { name: "Prepare Java automatically", exact: true }).uncheck();
  await page.keyboard.press("Tab");
  await page.locator(".vx-settings-nav").getByRole("button", { name: "Downloads", exact: true }).click();
  await expect(page.locator(".vx-settings-group h3").first()).toHaveText("Source and speed");
  await selectValue(page, "Download source", "bmclapi");
  await page.getByRole("spinbutton", { name: "Download concurrency", exact: true }).fill("8");
  await page.getByRole("spinbutton", { name: "Download limit (KiB/s)", exact: true }).fill("1024");
  await page.keyboard.press("Tab");
  await expect(page.locator(".vx-settings-save-status__label")).toHaveText("Saved", { timeout: 700 });
  await expect.poll(async () => (await persistedConfig(page))).toMatchObject({
    versionIsolation: false,
    screenWidth: 1600,
    screenHeight: 900,
    javaPath: "C:\\SyntheticFixture\\java.exe",
    maxMemoryMb: 8192,
    jvmArguments: "-XX:+UseG1GC",
    javaAutoDownload: false,
    downloadSource: "bmclapi",
    downloadConcurrency: 8,
    downloadLimitKib: 1024,
  });
});

test("a failed auto-save keeps the draft, shows the rail failure and retries after the operation lock clears", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US", settingsOperationLocked: true });
  await mockSettings(page);
  await page.goto("/?next-ui");
  await page.locator('[data-page="settings"]').click();
  const sections = page.locator(".vx-settings-nav");
  const width = page.getByRole("spinbutton", { name: "Game window width", exact: true });

  await sections.getByRole("button", { name: "Game", exact: true }).click();
  await width.fill("1600");
  await page.keyboard.press("Tab");
  const failureDetail = page.locator(".vx-settings-save-status__detail");
  const retry = page.locator(".vx-settings-rail .vx-settings-save-status").getByRole("button", { name: "Retry", exact: true });
  await expect(failureDetail).toContainText("Couldn't save this change");
  await expect(page.locator(".vx-settings-notices")).toHaveCount(0);
  await expect(page.locator(".vx-settings-save-status__label")).toHaveText("Not saved");
  expect(await persistedConfig(page)).toMatchObject({ screenWidth: 1280 });

  // Appearance saves through its own command and still succeeds while the
  // whole-config write is locked.
  await sections.getByRole("button", { name: "Appearance", exact: true }).click();
  await selectValue(page, "Theme", "light");
  await expect.poll(async () => (await persistedConfig(page))).toMatchObject({ theme: "light", screenWidth: 1280 });

  await page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { releaseSettingsOperation: () => void };
  }).__appearanceFixtures.releaseSettingsOperation());
  await sections.getByRole("button", { name: "Game", exact: true }).click();
  await expect(width).toHaveValue("1600");
  await expect(failureDetail).toContainText("Couldn't save this change");
  await retry.click();
  await expect(page.locator(".vx-settings-save-status__label")).toHaveText("Saved", { timeout: 700 });
  await expect(failureDetail).toHaveCount(0);
  await expect.poll(async () => (await persistedConfig(page))).toMatchObject({ theme: "light", screenWidth: 1600 });
});

test("service secrets, presets and background stay in their owning groups", async ({ page }) => {
  await installLauncherFixture(page);
  await mockSettings(page);
  await openSettings(page);
  await page.getByLabel("CurseForge API Key", { exact: true }).fill("fixture-secret");
  await page.getByRole("button", { name: "保存密钥", exact: true }).click();
  await expect(page.getByRole("button", { name: "清除已保存的密钥", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "导出设置预设", exact: true }).click();
  await page.getByRole("button", { name: "导入设置预设", exact: true }).click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
  // The background now covers every page (spec §2.11.4), so its picker no longer says "home".
  await page.getByRole("button", { name: "选择背景图片", exact: true }).click();
  await page.getByRole("button", { name: "恢复默认背景", exact: true }).click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "关于", exact: true }).click();
  await expect(page.getByText(packageJson.version, { exact: true })).toBeVisible();
  await expect(page.getByLabel("CurseForge API Key", { exact: true })).toHaveCount(0);
  const recorded = await calls(page);
  expect(recorded.some((call) => call.name === "set_service_secret" && call.args?.secret === "fixture-secret")).toBe(true);
  expect(recorded.some((call) => call.name === "export_launcher_config" && !("secret" in (call.args ?? {})))).toBe(true);
  expect(recorded.some((call) => call.name === "import_launcher_config")).toBe(true);
  expect(recorded.some((call) => call.name === "set_launcher_background" && call.args?.path === "C:\\SyntheticFixture\\background.png")).toBe(true);
  expect(recorded.some((call) => call.name === "set_launcher_background" && call.args?.path === null)).toBe(true);
});

test("fallback profile shows both the active directory and retained primary state", async ({ page }) => {
  await installLauncherFixture(page);
  await page.addInitScript(() => {
    const internals = (window as unknown as { __TAURI_INTERNALS__: {
      invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown>;
    } }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const result = await original(name, args);
      if (name !== "bootstrap") return result;
      return {
        ...result as Record<string, unknown>,
        storage: { activeDirectory: "C:\\SyntheticFixture\\fallback", recovery: {
          reason: "newerSchema", primaryDirectory: "C:\\SyntheticFixture\\primary",
          primaryStatePath: "C:\\SyntheticFixture\\primary\\state.json", primaryStateRetained: true,
        } },
      };
    };
  });
  await page.goto("/?next-ui");
  const warning = page.getByRole("alert").filter({ hasText: "C:\\SyntheticFixture\\fallback" });
  await expect(warning).toContainText("C:\\SyntheticFixture\\primary\\state.json");
  await expect(warning).toContainText("更新版本");
  await expect(warning).toContainText("保留");
  await page.getByRole("navigation", {name:"主导航"}).getByRole("button",{name:"设置",exact:true}).click();
  await expect(warning).toBeVisible();
});

test("the startup update dialog shows release notes and installs in place", async ({ page }) => {
  await installLauncherFixture(page, { launcherUpdate: { latestVersion: "99.0.0" } });
  await page.goto("/?next-ui");
  const dialog = page.locator("dialog.vx-update-dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("heading", { name: "Voxelight 99.0.0 已发布", exact: true })).toBeVisible();
  await expect(dialog).toContainText(`当前版本 ${packageJson.version} → 新版本 99.0.0`);
  await expect(dialog).toContainText(/安装包大小：38(\.\d)? MiB/);
  await expect(dialog).toContainText("Synthetic notes for 99.0.0");
  await expect(dialog.getByRole("button", { name: "稍后", exact: true })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "在网页中查看", exact: true })).toBeVisible();
  await expect(page.locator(".vx-toast")).toHaveCount(0);

  await dialog.getByRole("button", { name: "下载并安装", exact: true }).click();
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("progressbar")).toBeVisible();
  await expect(dialog).toContainText("安装包已校验，正在准备更新…");
  const recorded = await calls(page);
  expect(recorded.filter(({ name }) => name === "check_launcher_update")).toHaveLength(1);
  expect(recorded.find(({ name }) => name === "install_launcher_update_and_exit")?.args).toEqual({
    errorText: "更新未完成。请重新打开 Voxelight 后重试，或从发布页手动下载安装包。",
    logsText: "故障诊断日志：",
    requestId: expect.any(String),
  });
});

test("only the release notes scroll during an update download", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  const notes = "Aurora release notes.\n\n".repeat(60) + "End of notes.";
  await installLauncherFixture(page, { launcherUpdate: { latestVersion: "99.0.0", notes, pauseDownloadAt: 0.85 } });
  await page.goto("/?next-ui");
  const dialog = page.locator("dialog.vx-update-dialog");
  await dialog.getByRole("button", { name: "下载并安装", exact: true }).click();
  const status = dialog.getByRole("status").filter({ hasText: "85%" });
  const cancel = dialog.getByRole("button", { name: "取消更新" });
  await expect(status).toBeVisible();

  const region = dialog.getByRole("region", { name: "99.0.0 更新说明" });
  const body = dialog.locator(".vx-dialog__body");
  for (const size of [{ width: 1440, height: 930 }, { width: 1050, height: 720 }, { width: 1920, height: 1080 }]) {
    await page.setViewportSize(size);
    await expect.poll(() => body.evaluate(el => el.scrollHeight - el.clientHeight)).toBe(0);
    await expect(region).toBeInViewport({ ratio: 1 });
    await region.press("End");
    await expect(region.getByText("End of notes.")).toBeInViewport();
    await expect(status).toBeInViewport({ ratio: 1 });
    await expect(cancel).toBeInViewport({ ratio: 1 });
  }
});

test("the update source, channel, and the startup check save at once", async ({ page }) => {
  await installLauncherFixture(page);
  await openSettings(page);
  await page.locator(".vx-settings-nav").getByRole("button", { name: "关于", exact: true }).click();
  await expect(page.getByTestId("launcher-update-status")).toHaveText(`当前版本 ${packageJson.version} 已是最新。`);
  await page.getByLabel("启动时检查更新", { exact: true }).uncheck();
  await selectValue(page, "更新通道", "beta");
  await expect(page.getByTestId("launcher-update-status")).toHaveText("尚未检查更新。");
  await selectValue(page, "更新来源", "gitee");
  await expect(page.getByTestId("launcher-update-status")).toHaveText("尚未检查更新。");
  await expect(page.getByText(/有未保存的更改/)).toHaveCount(0);
  const persisted = await page.evaluate(async () => (await (window as unknown as {
    __TAURI_INTERNALS__: { invoke: (name: string) => Promise<{ config: Record<string, unknown> }> };
  }).__TAURI_INTERNALS__.invoke("bootstrap")).config);
  expect(persisted).toMatchObject({ checkForUpdates: false, updateSource: "gitee", updateChannel: "beta" });
  const saved = (await calls(page)).filter(({ name }) => name === "set_launcher_update_preferences").map(({ args }) => args);
  expect(saved).toEqual([
    { checkForUpdates: false, updateSource: "auto", updateChannel: "stable" },
    { checkForUpdates: false, updateSource: "auto", updateChannel: "beta" },
    { checkForUpdates: false, updateSource: "gitee", updateChannel: "beta" },
  ]);
});

test("every row of a settings page stands as far from the next", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await installLauncherFixture(page, { language: "zh-CN" });
  await page.goto("/");
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "设置", exact: true }).click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
  await expect(page.locator('[data-settings-target="appearance-background-world"]')).toBeVisible();
  // With its chip on, the daylight row is no taller than the others.
  await page.locator('[data-settings-target="appearance-ambient-daylight"] input').check();
  await expect(page.locator(".vx-settings-daylight-chip")).toBeVisible();
  const checks = await page.evaluate(() => {
    const lists = [...document.querySelectorAll(".vx-settings-background-controls, .vx-settings-group:has([data-settings-target='appearance-sound']) .vx-settings-fields")];
    const gaps = lists.flatMap((list) => {
      const rows = [...list.children].map(row => row.getBoundingClientRect()).filter(row => row.height > 0);
      const tops = [...new Set(rows.map(row => Math.round(row.top)))].sort((a, b) => a - b);
      return tops.slice(1).map((top, index) => {
        const above = rows.filter(row => Math.round(row.top) === tops[index]);
        return Math.round(top - Math.max(...above.map(row => row.bottom)));
      });
    });
    const boxes = [...document.querySelectorAll(".vx-settings-check")].map((row) => {
      const box = row.querySelector("input")!.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(row.querySelector(":scope > span")!);
      const line = range.getClientRects()[0];
      return Math.abs((box.top + box.bottom) / 2 - (line.top + line.bottom) / 2);
    });
    return { gaps, boxes };
  });
  expect(checks.gaps.length).toBeGreaterThan(5);
  expect(new Set(checks.gaps)).toEqual(new Set([24]));
  expect(checks.boxes.length).toBeGreaterThan(4);
  expect(Math.max(...checks.boxes)).toBeLessThanOrEqual(1.5);
});
