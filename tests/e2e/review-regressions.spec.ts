import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

test("keyboard palette navigation reveals the active option and preserves scenic focus", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US", effects: "full", worldMaterial: "solid", instanceCount: 18 });
  await page.goto("/");
  const launch = page.locator("[data-launch-primary]");
  await launch.focus();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.keyboard.press("Control+p");
  const palette = page.locator(".vx-command-palette");
  const input = palette.getByRole("combobox");
  await expect(input).toBeFocused();
  const activeOptionVisible = () => input.evaluate(element => {
    const active = document.getElementById(element.getAttribute("aria-activedescendant") ?? "");
    const list = active?.parentElement;
    if (!active || !list) return false;
    const row = active.getBoundingClientRect();
    const viewport = list.getBoundingClientRect();
    return row.top >= viewport.top && row.bottom <= viewport.bottom;
  });
  for (const key of ["End", "Home", "ArrowUp", "ArrowDown"]) {
    await page.keyboard.press(key);
    await expect.poll(activeOptionVisible).toBe(true);
  }
  await input.fill("zzzzz-no-command");
  await expect(input).toHaveAttribute("aria-expanded", "false");
  await expect(input).not.toHaveAttribute("aria-controls", /.+/);
  await input.fill("Scenic view");
  await page.keyboard.press("Enter");
  const exit = page.getByRole("button", { name: "Press Esc or click anywhere to return" });
  await expect(exit).toBeFocused();
  for (const selector of [".vx-window-chrome", ".vx-app-main", ".vx-skip-link"]) {
    await expect(page.locator(selector)).toHaveAttribute("inert", "");
  }

  await page.keyboard.press("Control+p");
  await expect(input).toBeFocused();
  await page.keyboard.type("two words");
  await expect(input).toHaveValue("two words");
  await page.keyboard.press("Control+p");
  await expect(exit).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(launch).toBeFocused();

  await page.locator('[data-page="library"]').click();
  await page.getByRole("searchbox", { name: "Search instances" }).focus();
  await page.keyboard.press("Control+p");
  await expect(input).toBeFocused();
});

test("a palette instance selection follows the Settings leave decision", async ({ page }) => {
  await installLauncherFixture(page, {
    language: "en-US", effects: "lite", settingsOperationLocked: true,
    instances: [{ name: "Original instance" }, { name: "Replacement instance" }],
  });
  await page.goto("/");
  // L-03: Home's picker shows the version/loader line, and its accessible name
  // carries the current instance (the bar anchor is hidden on Home).
  const picker = page.locator("[data-home-picker]");
  await expect(picker).toHaveAttribute("aria-label", /^Original instance,/);

  async function dirtySettings() {
    await page.locator('[data-page="settings"]').click();
    await page.getByRole("textbox", { name: "Microsoft application Client ID" }).fill("fixture-draft");
    // The whole-config write is locked, so blurring the field leaves a failed
    // auto-save in the rail that the leave guard intercepts.
    await page.keyboard.press("Tab");
    const failure = page.locator(".vx-settings-rail .vx-settings-save-status");
    await expect(failure).toHaveAttribute("data-state", "error");
    await expect(failure.locator(".vx-settings-save-status__label")).toHaveText("Not saved");
    await expect(failure.locator(".vx-settings-save-status__detail"))
      .toContainText("Couldn't save this change");
    await expect(failure.getByRole("button", { name: "Retry", exact: true })).toBeVisible();
    // The failed save keeps the user's draft in the field.
    await expect(page.getByRole("textbox", { name: "Microsoft application Client ID" })).toHaveValue("fixture-draft");
  }

  async function chooseReplacement() {
    await page.keyboard.press("Control+p");
    await page.locator(".vx-command-palette__input").fill("Replacement instance");
    await page.keyboard.press("Enter");
    return page.getByRole("dialog", { name: "Unsaved changes" });
  }

  await dirtySettings();
  await (await chooseReplacement()).getByRole("button", { name: "Stay" }).click();
  await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
  await page.locator('[data-page="home"]').click();
  await page.getByRole("dialog", { name: "Unsaved changes" }).getByRole("button", { name: "Discard" }).click();
  await expect(picker).toHaveAttribute("aria-label", /^Original instance,/);

  await dirtySettings();
  await (await chooseReplacement()).getByRole("button", { name: "Discard" }).click();
  await expect(picker).toHaveAttribute("aria-label", /^Replacement instance,/);
});

test("a tour opened from scenic mode owns the keyboard and focus", async ({ page }) => {
  await installLauncherFixture(page, {
    language: "en-US",
    effects: "full",
    worldMaterial: "solid",
  });
  await page.goto("/");
  await page.locator("[data-launch-primary]").focus();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");

  await page.keyboard.press("Control+p");
  const input = page.locator(".vx-command-palette").getByRole("combobox");
  await expect(input).toBeFocused();
  await input.fill("Scenic view");
  await page.keyboard.press("Enter");
  const scenicExit = page.getByRole("button", { name: "Press Esc or click anywhere to return" });
  await expect(scenicExit).toBeFocused();

  // Open the welcome setup from Shortcut Help while scenic mode is active.
  await page.keyboard.press("F1");
  const help = page.locator("dialog.vx-shortcuts-dialog");
  await expect(help).toBeVisible();
  const showTour = help.getByRole("button", { name: "Open welcome setup" });
  await expect(showTour).toBeEnabled();
  await showTour.focus();
  await page.keyboard.press("Enter");

  const tour = page.locator(".vx-tour__card");
  await expect(tour).toBeVisible();
  // The scenic overlay must be gone before the tour can receive key presses.
  await expect(page.locator(".vx-scenic-overlay")).toHaveCount(0);
  await expect(page.locator(".vx-window-chrome")).not.toHaveAttribute("inert", "");
  // The setup itself locks the page it covers.
  await expect(page.locator(".vx-app-main")).toHaveAttribute("inert", "");

  // From the focused tour heading, Shift+Tab reaches Skip; Enter operates it.
  await expect(tour.locator(".vx-tour__heading")).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  const skip = tour.getByRole("button", { name: "Skip" });
  await expect(skip).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(tour).toHaveCount(0);
  await expect(page.locator(".vx-app-main")).not.toHaveAttribute("inert", "");
  await expect(page.getByRole("main")).toBeFocused();
});

test("resource and world writes keep every command scoped to its selected instance", async ({ page }) => {
  await installLauncherFixture(page, {
    instances: [
      { id: "fixture-world", name: "合成测试世界", versionId: "1.21.1", gameDirectory: "C:\\SyntheticFixture\\world" },
      { id: "fixture-second", name: "第二实例", versionId: "1.20.1", gameDirectory: "C:\\SyntheticFixture\\world-2" },
    ],
  });
  await page.addInitScript(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    const fixture = (window as unknown as {
      __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
    }).__appearanceFixtures;
    internals.invoke = async (name, args) => {
      const record = <T,>(value: T): T => {
        fixture.calls.push({ name, args });
        return value;
      };
      if (name === "choose_launcher_path" && args?.purpose === "worldRead") {
        return record(["C:\\SyntheticFixture\\world.zip"]);
      }
      if (name === "import_world") return record({ name: "ImportedFixture" });
      if (name === "toggle_resource" && args?.fileName === "fixture.zip") return record({
        name: "Synthetic pack", fileName: "fixture.zip.disabled", enabled: false, size: 1000,
        path: "C:\\SyntheticFixture\\fixture.zip.disabled",
      });
      if (name === "list_local_resources") return [{ name: "Synthetic pack", fileName: "fixture.zip", enabled: true, size: 1000, path: "C:\\SyntheticFixture\\fixture.zip" }];
      return original(name, args);
    };
  });
  await page.goto("/");
  await page.locator('[data-page="library"]').click();
  await page.locator('[data-instance-id="fixture-world"] .vx-instance-card__select').click();

  async function write() {
    await page.getByRole("tab", { name: "内容", exact: true }).click();
    // The fixture answers every resource kind, so narrow to the resource-pack
    // row before toggling; the command must still carry that kind and instance.
    await page.getByRole("combobox", { name: "资源类型" }).click();
    await page.getByRole("option", { name: /资源包/ }).click();
    // The outgoing rows stay mounted until the filter transition ends.
    const pack = page.locator(".vx-resource-row").filter({ hasText: "fixture.zip" });
    await expect(pack).toHaveCount(1);
    await pack.getByRole("switch", { name: "启用 Synthetic pack", exact: true }).click();
    await page.getByRole("tab", { name: "世界", exact: true }).click();
    // L-06 imports a world through its name dialog, so open it and confirm the
    // import; the command is issued by the dialog's primary action.
    await page.locator(".vx-worlds__toolbar").getByRole("button", { name: "导入世界", exact: true }).click();
    const importWorld = page.locator("dialog[open]");
    await expect(importWorld).toBeVisible();
    await importWorld.getByRole("button", { name: "导入世界", exact: true }).click();
    await expect(page.locator("dialog[open]")).toHaveCount(0);
  }
  async function calls() {
    return page.evaluate(() => (window as unknown as {
      __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
    }).__appearanceFixtures.calls);
  }

  await write();
  // L-06's drawer header closes with the shared Close action; the window
  // controls carry the same label, so scope to the drawer header.
  await page.locator(".vx-detail-header").getByRole("button", { name: "关闭", exact: true }).click();
  await page.locator('[data-instance-id="fixture-second"] .vx-instance-card__select').click();
  await write();

  const recorded = await calls();
  // Every content/world command carries the selected instance; no ambient
  // version context may leak into a second drill.
  expect(recorded.filter((call) => call.name === "toggle_resource").map((call) => call.args)).toEqual([
    { versionId: "1.21.1", instanceId: "fixture-world", resourceType: "resourcepack", fileName: "fixture.zip", requestId: expect.any(String) },
    { versionId: "1.20.1", instanceId: "fixture-second", resourceType: "resourcepack", fileName: "fixture.zip", requestId: expect.any(String) },
  ]);
  expect(recorded.filter((call) => call.name === "import_world").map((call) => call.args)).toEqual([
    // Each import carries its own request id, so a replayed call runs once.
    { versionId: "1.21.1", instanceId: "fixture-world", path: "C:\\SyntheticFixture\\world.zip", name: undefined, requestId: expect.any(String) },
    { versionId: "1.20.1", instanceId: "fixture-second", path: "C:\\SyntheticFixture\\world.zip", name: undefined, requestId: expect.any(String) },
  ]);
  await expect(page.getByRole("heading", { name: "第二实例", exact: true })).toBeVisible();
  await expect(page.locator(".vx-detail-header__meta")).toContainText("1.20.1");
  await expect(page.getByRole("heading", { name: "合成测试世界", exact: true })).toHaveCount(0);
});
