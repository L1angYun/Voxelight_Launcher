// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type QuickWindow = Window & {
  __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
  reads: string[];
  launches: Record<string, unknown>[];
  releaseRead?: () => void;
};

async function setup(page: Page, mode: "normal" | "slow" | "server" | "failure" = "normal") {
  await installLauncherFixture(page, {
    language: "zh-CN", effects: "full", manualLaunchCompletion: mode !== "server",
    launchDelay: 160, launchProgress: [.4],
    instances: [{ id: "aurora", name: "Aurora" }, { id: "aurora-2", name: "Aurora II" }],
  });
  await page.addInitScript(mode => {
    const w = window as unknown as QuickWindow;
    const api = w.__TAURI_INTERNALS__;
    const original = api.invoke;
    w.reads = [];
    w.launches = [];
    api.invoke = async (name, args) => {
      if (name === "list_servers") return [
        { index: 0, name: "Aurora Online", address: "private.example.invalid", hideAddress: true, snapshot: "one" },
      ];
      if (name === "list_quick_play_worlds") {
        w.reads.push(String(args?.instanceId));
        if (mode === "slow" && args?.instanceId === "aurora") {
          await new Promise<void>(resolve => { w.releaseRead = resolve; });
        }
        if (mode === "failure" && w.reads.length === 1) throw { code: "internal.unexpected" };
        if (args?.instanceId === "aurora-2" || mode === "failure") return [];
        return Array.from({ length: 5 }, (_, i) => ({
          folderName: `Aurora Save ${i}`, name: `Aurora Lake ${i}`, lastPlayed: Date.now() - (i + 1) * 60_000,
          snapshot: `revision-${i}`, versionName: "1.21.1", iconDataUrl: "https://example.invalid/private.png",
        }));
      }
      if (name === "launch_game") w.launches.push(args!);
      return original(name, args);
    };
  }, mode);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const trigger = page.getByRole("button", { name: "快速游玩" });
  const menu = page.getByRole("dialog", { name: "快速游玩" });
  return { trigger, menu };
}

for (const reduced of [false, true]) {
  test(`Aurora previews and launches the selected world with ${reduced ? "reduced" : "full"} motion`, async ({ page }) => {
    await page.setViewportSize(reduced ? { width: 1024, height: 640 } : { width: 1920, height: 1080 });
    if (reduced) await page.emulateMedia({ reducedMotion: "reduce" });
    const { trigger, menu } = await setup(page);
    expect(await page.evaluate(() => (window as unknown as QuickWindow).reads)).toEqual([]);
    const primary = page.locator("[data-launch-primary]");
    await trigger.focus();
    await trigger.press("Enter");
    await expect(menu.getByRole("button")).toHaveCount(5);
    await expect(menu.locator("img")).toHaveCount(0);
    await page.keyboard.press("Tab");
    await expect(menu.getByRole("button").first()).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(trigger).toBeFocused();
    await trigger.click();
    const row = menu.getByRole("button", { name: /Aurora Lake 4/ });
    await expect(row).toBeVisible();
    await expect(primary).toBeVisible();
    const flights = await row.evaluate(el => {
      el.focus();
      return document.querySelector(".vx-quick-play__frame")!.getAnimations({ subtree: true })
        .filter(a => a.effect instanceof KeyframeEffect && a.effect.getKeyframes().some(f => f.transform)).length;
    });
    expect(flights).toBe(reduced ? 0 : 1);
    await expect(menu.locator(".vx-quick-play__caption strong").first()).toHaveText("Aurora Lake 4");
    await expect(row).toBeInViewport({ ratio: 0.98 });
    await row.press("Enter");
    await expect(page.locator('[aria-current="step"]')).toHaveAttribute("data-launch-step", "files");
    const launches = await page.evaluate(() => (window as unknown as QuickWindow).launches);
    expect(launches).toEqual([expect.objectContaining({
      versionId: "1.21.1", instanceId: "aurora", worldFolder: "Aurora Save 4", worldSnapshot: "revision-4",
    })]);
    expect(launches[0]).not.toHaveProperty("serverAddress");
    await expect(menu).not.toBeVisible();
    await page.locator('[data-launch-action="preparing"][aria-disabled="false"]').click();
    await expect(trigger).toBeVisible();
  });
}

test("Aurora launches the previewed world when switching from keyboard to pointer and back", async ({ page }) => {
  const { trigger, menu } = await setup(page);
  await trigger.click();
  await menu.getByRole("button").first().focus();
  await menu.getByRole("button", { name: /Aurora Lake 1/ }).hover();
  await expect(menu.locator(".vx-quick-play__caption strong").first()).toHaveText("Aurora Lake 1");
  await page.keyboard.press("Enter");
  await expect.poll(() => page.evaluate(() => (window as unknown as QuickWindow).launches)).toEqual([
    expect.objectContaining({ instanceId: "aurora", worldFolder: "Aurora Save 1", worldSnapshot: "revision-1" }),
  ]);
});

test("Aurora ignores a late world list after changing instances", async ({ page }) => {
  const { trigger, menu } = await setup(page, "slow");
  await trigger.click();
  await expect.poll(() => page.evaluate(() => (window as unknown as QuickWindow).reads)).toEqual(["aurora"]);
  await page.keyboard.press("Escape");
  const second = page.locator('.vx-home-hotbar__slot[data-instance-id="aurora-2"]');
  await second.click();
  await expect(second).toHaveAttribute("data-current", "true");
  await trigger.click();
  await expect(menu).toContainText("还没有最近游玩的记录");
  await page.evaluate(() => (window as unknown as QuickWindow).releaseRead!());
  await expect(menu).toContainText("Aurora II");
  await expect(menu.getByRole("button")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.locator("[data-launch-primary]").click();
  await expect.poll(() => page.evaluate(() => (window as unknown as QuickWindow).launches.length)).toBe(1);
  const [target] = await page.evaluate(() => (window as unknown as QuickWindow).launches);
  expect(target.instanceId).toBe("aurora-2");
  expect(target).not.toHaveProperty("worldFolder");
});

test("Aurora retries a failed read without launching anything", async ({ page }) => {
  const { trigger, menu } = await setup(page, "failure");
  await trigger.click();
  await menu.getByRole("button", { name: "重试" }).click();
  await expect(menu).toContainText("还没有最近游玩的记录");
  expect(await page.evaluate(() => (window as unknown as QuickWindow).launches)).toEqual([]);
});

test("Aurora reopens a saved server after restart without showing its hidden address", async ({ page }) => {
  const { trigger, menu } = await setup(page, "server");
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "联机", exact: true }).click();
  await page.getByRole("button", { name: "加入", exact: true }).first().click();
  await expect.poll(() => page.evaluate(() => localStorage.getItem("vx:quick-play:servers"))).toBeTruthy();
  expect(await page.evaluate(() => localStorage.getItem("vx:quick-play:servers"))).not.toContain("private.example.invalid");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await trigger.click();
  await expect(menu.getByRole("button").first()).toContainText("Aurora Online");
  expect(await menu.innerHTML()).not.toContain("private.example.invalid");
  await menu.getByRole("button", { name: /Aurora Online/ }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as QuickWindow).launches)).toEqual([
    expect.objectContaining({ serverAddress: "private.example.invalid", instanceId: "aurora" }),
  ]);
});
