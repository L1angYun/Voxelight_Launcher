// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture, modSupportFixture } from "./fixtures";

const support = (page: Page) => page.locator(".vx-mod-support");
const rows = (page: Page) => support(page).locator(".vx-mod-support__row[data-game-version]");
const row = (page: Page, version: string) => support(page).locator('.vx-mod-support__row[data-game-version="' + version + '"]');
const search = (page: Page) => page.locator(".vx-discover-search-form").getByRole("searchbox");
const target = (page: Page) => page.getByRole("combobox", { name: "安装到", exact: true });
const match = (page: Page) => page.locator(".vx-discover-match input");
const filter = (page: Page, name: string) => page.locator(".vx-discover-rail").getByRole("combobox", { name, exact: true });
const firstPage = { source: "modrinth", projectId: "sodium", offset: 0 };

function activity(page: Page) {
  return page.evaluate(() => {
    const { calls } = (window as unknown as {
      __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
    }).__appearanceFixtures;
    return {
      support: calls.filter(c => c.name === "get_mod_support").map(c => c.args),
      details: calls.filter(c => c.name.endsWith("_project_details")).map(c => c.name),
      searches: calls.filter(c => c.name === "search_modrinth" || c.name === "search_curseforge")
        .map(({ name, args }) => ({ name, query: args?.query, offset: args?.offset,
          gameVersion: args?.gameVersion ?? "", loader: args?.loader ?? "" })),
      installs: calls.filter(c => ["resolve_resource_targets", "reserve_resource_task", "create_instance_for_resource",
        "install_resource", "install_curseforge_resource"].includes(c.name)).map(c => c.name),
    };
  });
}

async function open(page: Page, withInstance: boolean, searchDelayMs = 0) {
  await installLauncherFixture(page, { ...modSupportFixture, instanceLoader: "fabric", searchDelayMs,
    noInstances: !withInstance, versionDirectoryCount: withInstance ? 1 : 0 });
  await page.goto("/");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  // Both searches return Sodium. While the old results leave, their visible
  // buttons can still be enabled but the grid is inert and cannot take focus.
  const card = page.locator('.vx-project-grid[aria-busy="false"]:not([inert]) [data-project-id="sodium"]');
  await expect(card).toBeVisible();
  await search(page).fill("sodium");
  await expect.poll(async () => (await activity(page)).searches.at(-1)).toEqual({
    name: "search_modrinth", query: "sodium", offset: 0,
    gameVersion: withInstance ? "1.21.1" : "", loader: withInstance ? "fabric" : "",
  });
  await expect(target(page)).toContainText(withInstance ? "合成测试世界" : "安装时再选");
  await expect(card.locator('[data-mod-support="card"]')).toBeVisible();
  await expect(card.locator('[data-mod-support="card"]')).toBeEnabled();
  expect((await activity(page)).support).toEqual([]);
  return card;
}

async function expectSearch(page: Page, previous: number, gameVersion: string, loader: string) {
  await expect(support(page)).toBeHidden();
  await expect(page.locator(".vx-project-details")).toBeHidden();
  await expect.poll(async () => (await activity(page)).searches.slice(previous)).toEqual([
    { name: "search_modrinth", query: "sodium", offset: 0, gameVersion, loader },
  ]);
  await expect(search(page)).toHaveValue("sodium");
  await expect(match(page)).not.toBeChecked();
  await expect(filter(page, "游戏版本")).toContainText(gameVersion || "任意游戏版本");
  await expect(filter(page, "加载器")).toHaveText(loader || "任意加载器", { ignoreCase: true });
}

async function expectNoInstall(page: Page) {
  expect((await activity(page)).installs).toEqual([]);
  await expect(page.locator(".vx-discover-results")).not.toHaveAttribute("data-has-queue", "true");
  await expect(page.locator(".vx-queue-dock")).toHaveCount(0);
}

test("keyboard browsing shows versions outside the instance and Escape preserves the search", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  // Keep the first result on screen while the next response is pending.
  const card = await open(page, true, 750);
  const trigger = card.locator('[data-mod-support="card"]');
  await expect(trigger).toHaveAccessibleName("查看 Sodium 支持的游戏版本");
  await expect(trigger).toBeInViewport({ ratio: 1 });
  await expect(match(page)).toBeChecked();
  const before = await activity(page);
  await trigger.focus();
  await expect(trigger).toBeFocused();
  await page.keyboard.press("Enter");
  const dialog = support(page);
  await expect(dialog).toBeVisible();
  await expect(rows(page)).toHaveCount(3);
  await expect(row(page, "1.21.1")).toContainText("Fabric");
  await expect(row(page, "1.21.1")).toContainText("Quilt");
  await expect(row(page, "1.20.4")).toContainText("Forge");
  await expect(row(page, "1.20.4")).not.toContainText("Fabric");
  await expect(row(page, "24w14a")).toContainText("未标注加载器");
  await expect(dialog).toBeInViewport({ ratio: 1 });
  expect(await dialog.evaluate(el => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
  const input = dialog.getByRole("searchbox", { name: "搜索游戏版本" });
  const loader = dialog.getByRole("combobox", { name: "加载器" });
  await loader.focus();
  await expect(loader).toBeFocused();
  await page.keyboard.press("Control+f");
  await expect(input).toBeFocused();
  await input.hover();
  const anchor = (await input.boundingBox())!;
  await input.fill("1000.2");
  await expect(rows(page)).toHaveCount(0);
  await expect(dialog).toContainText("已加载的版本中没有匹配项");
  expect(Math.abs((await input.boundingBox())!.y - anchor.y)).toBeLessThanOrEqual(1);
  await input.fill("1.20");
  await expect(rows(page)).toHaveCount(1);
  // Searching a shorter list must not move the field out from under the pointer.
  await expect(input).toBeFocused();
  expect(Math.abs((await input.boundingBox())!.y - anchor.y)).toBeLessThanOrEqual(1);
  const apply = row(page, "1.20.4").locator("[data-apply-version]");
  await expect(apply).toBeVisible();
  await apply.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(trigger).toBeFocused();
  await expect(target(page)).toContainText("合成测试世界");
  await expect(match(page)).toBeChecked();
  await expect(filter(page, "游戏版本")).toContainText("1.21.1");
  await expect(filter(page, "加载器")).toContainText("Fabric");
  await expect(search(page)).toHaveValue("sodium");
  expect(await activity(page)).toEqual({ ...before, support: [firstPage] });
  const rail = page.locator(".vx-discover-rail");
  const browse = rail.locator("[data-mod-browse-all]");
  const clear = rail.getByRole("button", { name: "清除筛选", exact: true });
  await expect(browse).toHaveAccessibleName("浏览所有版本");
  await expect(clear).toHaveCount(0);
  await browse.press("Enter");
  await expect(match(page)).toBeFocused();
  await expect(browse).toHaveCount(0);
  await expect(clear).toBeDisabled();
  await expectSearch(page, before.searches.length, "", "");
  await expect(target(page)).toContainText("合成测试世界");
  await expectNoInstall(page);
});

test("the details dialog applies one explicit version and loader without changing the install target", async ({ page }) => {
  const card = await open(page, true);
  await card.getByRole("button", { name: "查看详情", exact: true }).click();
  const drawer = page.getByRole("dialog", { name: "Sodium", exact: true });
  await expect(drawer).toBeVisible();
  const before = await activity(page);
  expect(before.support).toEqual([]);
  await drawer.locator('[data-mod-support="details"]').click();
  const dialog = support(page);
  await expect(rows(page)).toHaveCount(3);
  await dialog.getByRole("combobox", { name: "加载器" }).click();
  await page.getByRole("option", { name: "Forge", exact: true }).click();
  await expect(rows(page)).toHaveCount(1);
  expect((await activity(page)).searches).toEqual(before.searches);
  await row(page, "1.20.4").locator("[data-apply-version]").click();
  await expectSearch(page, before.searches.length, "1.20.4", "forge");
  await expect(target(page)).toContainText("合成测试世界");
  expect((await activity(page)).support).toEqual([firstPage]);
  await expectNoInstall(page);
});

test("without a target, apply a snapshot alone and page through another source's declared versions", async ({ page }) => {
  const card = await open(page, false);
  await expect(match(page)).toBeDisabled();
  const before = await activity(page);
  await card.locator('[data-mod-support="card"]').click();
  await row(page, "24w14a").locator("[data-apply-version]").click();
  await expectSearch(page, before.searches.length, "24w14a", "");
  await expect(target(page)).toContainText("安装时再选");
  await expectNoInstall(page);

  // Both sources use the same title. The second card has no version preview.
  await page.getByRole("button", { name: "CurseForge", exact: true }).click();
  const other = page.locator('[data-project-id="900001"] [data-mod-support="card"]');
  await expect(other).toBeVisible();
  const switched = await activity(page);
  expect(switched.searches.at(-1)?.name).toBe("search_curseforge");
  expect(switched.support).toEqual([firstPage]);
  await other.click();
  const cf = { source: "curseforge", projectId: "900001", offset: 0 };
  const more = support(page).locator("[data-support-more]");
  await expect(more).toBeVisible();
  await expect(more).toHaveAccessibleName("加载更多版本信息");
  await expect(rows(page)).toHaveCount(2);
  await expect(row(page, "24w14a")).toHaveCount(0);
  await expect(row(page, "1.21.1")).not.toContainText("Quilt");
  expect((await activity(page)).support).toEqual([firstPage, cf]);
  await more.click();
  await expect(row(page, "1.19.2")).toContainText("Forge");
  await expect(rows(page)).toHaveCount(3);
  await expect(row(page, "1.21.1")).toContainText("Fabric");
  await expect(row(page, "1.21.1")).toContainText("NeoForge");
  await expect(more).toBeHidden();
  await page.keyboard.press("Escape");
  await expect(support(page)).toBeHidden();
  await expect(target(page)).toContainText("安装时再选");
  expect(await activity(page)).toEqual({ ...switched, support: [firstPage, cf, { ...cf, offset: 50 }] });
  await expectNoInstall(page);
});
