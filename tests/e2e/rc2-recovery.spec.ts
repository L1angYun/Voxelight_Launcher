// SPDX-License-Identifier: GPL-3.0-only
// What an update or a crash leaves behind has to stay reachable: a Lumen key
// from an earlier version, and an instance whose folder is still parked.
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type Bridge = { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };

async function open(page: Page, before: () => void, theme: "light" | "dark" = "dark") {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", theme, instanceCount: 3 });
  await page.addInitScript(before);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 20_000 });
}

for (const way of ["notification", "settings"] as const) test(`a key from an earlier version is confirmed from the ${way}`, async ({ page }) => {
  await open(page, () => {
    const bridge = (window as unknown as { __TAURI_INTERNALS__: Bridge }).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let confirmed = false;
    const status = async () => {
      const current = await invoke("get_assistant_status") as Record<string, unknown>;
      return { ...current, model: "gpt-4o-mini", apiKeyUnconfirmed: !confirmed, apiKeyConfigured: confirmed,
        apiKeyEndpoint: confirmed ? "https://api.openai.com" : null, ready: confirmed };
    };
    bridge.invoke = async (name, args) => {
      if (name === "confirm_assistant_api_key") confirmed = true;
      return name === "get_assistant_status" || name === "confirm_assistant_api_key" ? status() : invoke(name, args);
    };
  });
  const toast = page.locator(".vx-toast");
  await expect(toast).toContainText("Lumen is off until you confirm its saved API key");
  await expect(page.locator(".vx-topbar__lumen")).toHaveCount(0);
  if (way === "notification") await toast.getByRole("button", { name: "Settings" }).click();
  else {
    await page.locator('.vx-floating-nav__item[data-page="settings"]').click();
    await page.locator(".vx-rail-nav").getByRole("button", { name: "Lumen & MCP" }).click();
  }
  const notice = page.locator(".vx-notice", { hasText: "was saved by an earlier version" });
  await expect(notice).toContainText("https://api.openai.com");
  // What the notification pointed at is on screen; it must not cover it.
  await expect(toast).toHaveCount(0);
  await notice.getByRole("button", { name: "Use it for this address" }).click();
  await expect(notice).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Open Lumen (Ctrl+Shift+K)" })).toBeVisible();
});

test("an interrupted modpack update is recovered from the library", async ({ page }) => {
  await open(page, () => {
    const bridge = (window as unknown as { __TAURI_INTERNALS__: Bridge }).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let interrupted = [{ instanceId: "parked", name: "Aurora Trail", kind: "packUpdate", missing: true }];
    bridge.invoke = async (name, args) => {
      if (name === "list_interrupted_instances") return interrupted;
      if (name === "recover_instance_restore") { interrupted = []; return { preservedDirectory: null, previousBackup: null }; }
      return invoke(name, args);
    };
  });
  await page.locator('.vx-floating-nav__item[data-page="library"]').click();
  const notice = page.locator(".vx-library-interrupted__item");
  await expect(notice).toContainText('The modpack update of "Aurora Trail" was interrupted.');
  await notice.getByRole("button", { name: "Recover" }).click();
  await page.locator("dialog.vx-confirm-dialog[open]").getByRole("button", { name: "Confirm" }).click();
  await expect(notice).toHaveCount(0);
  await expect(page.locator(".vx-toast")).toContainText("The interrupted modpack update was undone");
});
