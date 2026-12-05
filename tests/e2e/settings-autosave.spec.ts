import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type RecordedCall = { name: string; args?: Record<string, unknown> };

async function calls(page: Page): Promise<RecordedCall[]> {
  return page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: RecordedCall[] };
  }).__appearanceFixtures.calls);
}

async function saveCalls(page: Page): Promise<RecordedCall[]> {
  return (await calls(page)).filter((call) => call.name === "save_config" || call.name === "save_appearance_config");
}

async function persistedConfig(page: Page) {
  return page.evaluate(async () => (await (window as unknown as {
    __TAURI_INTERNALS__: { invoke: (name: string) => Promise<{ config: Record<string, unknown> }> };
  }).__TAURI_INTERNALS__.invoke("bootstrap")).config);
}

async function openSettings(page: Page) {
  await page.goto("/?next-ui");
  await page.locator('[data-page="settings"]').click();
  await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
}

async function goSection(page: Page, name: string) {
  await page.locator(".vx-settings-nav").getByRole("button", { name, exact: true }).click();
}

const status = (page: Page) => page.locator(".vx-settings-save-status__label");
const statusDetail = (page: Page) => page.locator(".vx-settings-save-status__detail");

/** Add after installLauncherFixture so this runs after the fixture's own init script. */
async function instrument(page: Page) {
  await page.addInitScript(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      if (name === "set_service_secret") {
        const host = window as unknown as { __secretCalls?: Array<Record<string, unknown> | undefined> };
        (host.__secretCalls ??= []).push(args);
        return Boolean(args?.secret);
      }
      if ((window as unknown as { __settingsOffline?: boolean }).__settingsOffline && name === "save_config") {
        throw { code: "config.busy", params: {} };
      }
      return original(name, args);
    };
    const start = document.startViewTransition?.bind(document);
    (window as unknown as { __settingsWaveCount: number }).__settingsWaveCount = 0;
    if (start) {
      document.startViewTransition = (callback: () => void) => {
        (window as unknown as { __settingsWaveCount: number }).__settingsWaveCount += 1;
        return start(callback);
      };
    }
  });
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    (window as unknown as { __settingsOffline?: boolean }).__settingsOffline = false;
  });
});

test("ordinary fields save themselves and text fields wait for blur", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  await openSettings(page);
  await expect(page.locator(".vx-settings-rail .vx-settings-save-status")).toHaveCount(1);
  await expect(page.locator(".vx-page-header .vx-settings-save-status")).toHaveCount(0);
  await expect(page.locator(".vx-settings-sticky-save")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Save settings", exact: true })).toHaveCount(0);

  await goSection(page, "Game");
  const width = page.getByRole("spinbutton", { name: "Game window width", exact: true });
  const before = (await saveCalls(page)).length;
  await width.fill("1600");
  await page.waitForTimeout(450);
  expect((await saveCalls(page)).length).toBe(before);
  await page.keyboard.press("Tab");
  await expect(status(page)).toHaveText("Saved", { timeout: 700 });
  await expect.poll(async () => (await persistedConfig(page)).screenWidth).toBe(1600);

  await page.getByRole("checkbox", { name: "Version isolation", exact: true }).uncheck();
  await expect(status(page)).toHaveText("Saved", { timeout: 700 });
  await expect.poll(async () => (await persistedConfig(page)).versionIsolation).toBe(false);
});

test("an invalid number stays in the field with an error and is not saved", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  await openSettings(page);
  await goSection(page, "Game");
  const width = page.getByRole("spinbutton", { name: "Game window width", exact: true });
  const before = (await saveCalls(page)).length;
  await width.fill("99999");
  await page.keyboard.press("Tab");
  await expect(status(page)).toHaveText("Not saved");
  await expect(statusDetail(page)).toContainText("between 320 and 16384");
  const errorLine = page.locator(".vx-field__error");
  await expect(errorLine).toContainText("between 320 and 16384");
  await expect(page.locator(".vx-settings-notices")).toHaveCount(0);
  await expect(width).toHaveAttribute("aria-invalid", "true");
  await expect(width).toHaveAttribute("aria-describedby", /vx-settings-field-error/);
  await expect(width).toHaveValue("99999");
  expect((await saveCalls(page)).length).toBe(before);

  await width.fill("1600");
  await page.keyboard.press("Tab");
  await expect(status(page)).toHaveText("Saved", { timeout: 700 });
  await expect(width).not.toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(".vx-field__error")).toHaveCount(0);
  await expect.poll(async () => (await persistedConfig(page)).screenWidth).toBe(1600);
});

test("a failed save keeps the draft, offers Retry and blocks leaving until it succeeds", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  await openSettings(page);
  await goSection(page, "Game");
  const width = page.getByRole("spinbutton", { name: "Game window width", exact: true });
  await page.evaluate(() => { (window as unknown as { __settingsOffline?: boolean }).__settingsOffline = true; });
  await width.fill("1700");
  await page.keyboard.press("Tab");

  const failureDetail = statusDetail(page);
  const retry = page.locator(".vx-settings-rail .vx-settings-save-status").getByRole("button", { name: "Retry", exact: true });
  await expect(failureDetail).toContainText("Couldn't save this change");
  await expect(status(page)).toHaveText("Not saved");
  await expect(page.locator(".vx-settings-notices")).toHaveCount(0);
  await expect(retry).toBeVisible();
  await expect(width).toHaveValue("1700");
  expect(await persistedConfig(page)).toMatchObject({ screenWidth: 1280 });

  // Switching sections keeps the draft and the rail failure.
  await goSection(page, "Appearance");
  await expect(failureDetail).toContainText("Couldn't save this change");
  await page.locator('[data-page="library"]').click();
  const leave = page.locator("dialog[open]");
  await expect(leave).toBeVisible();
  await expect(leave).toContainText("Unsaved changes");
  await leave.getByRole("button", { name: "Stay", exact: true }).click();
  await expect(leave).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();

  await page.evaluate(() => { (window as unknown as { __settingsOffline?: boolean }).__settingsOffline = false; });
  await goSection(page, "Game");
  await expect(width).toHaveValue("1700");
  await retry.click();
  await expect(status(page)).toHaveText("Saved", { timeout: 700 });
  await expect(failureDetail).toHaveCount(0);
  await expect.poll(async () => (await persistedConfig(page)).screenWidth).toBe(1700);

  await page.locator('[data-page="library"]').click();
  await expect(page.getByRole("heading", { name: "Library", exact: true })).toBeVisible();
});

test("credentials still use an explicit Save key and never ride the auto-save", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  await openSettings(page);
  const before = (await saveCalls(page)).length;
  await page.getByLabel("CurseForge API Key", { exact: true }).fill("fixture-secret");
  await page.waitForTimeout(450);
  expect((await saveCalls(page)).length).toBe(before);
  await page.getByRole("button", { name: "Save key", exact: true }).click();
  await expect.poll(async () => page.evaluate(() => ((window as unknown as {
    __secretCalls?: Array<{ secret?: string } | undefined>;
  }).__secretCalls ?? []).some((args) => args?.secret === "fixture-secret"))).toBe(true);
  expect((await saveCalls(page)).length).toBe(before);
  await expect(page.getByRole("button", { name: "Clear saved key", exact: true })).toBeVisible();
});

test("the theme wave runs on a real light to dark change and never on an accent change", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  await openSettings(page);
  await goSection(page, "Appearance");
  const waveCount = () => page.evaluate(() => (window as unknown as { __settingsWaveCount: number }).__settingsWaveCount);
  const before = await waveCount();
  await page.getByRole("radio", { name: "Indigo", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-accent-source", "custom");
  expect(await waveCount()).toBe(before);

  const theme = page.getByRole("combobox", { name: "Theme", exact: true });
  await theme.click();
  await page.getByRole("option", { name: "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect.poll(waveCount).toBeGreaterThan(before);
});

test("Game points at Library and never lists game folders", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  await openSettings(page);
  await goSection(page, "Game");
  await expect(page.getByText(/Game folders are managed in Library/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Open Library", exact: true })).toBeVisible();
  await expect(page.locator(".vx-game-folders")).toHaveCount(0);
  await expect(page.getByLabel("Folder label", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Found on this PC", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Instances with overrides", { exact: true })).toBeVisible();
});
