import { expect, test } from "@playwright/test";
import { fixtureInstanceIcon, installLauncherFixture } from "./fixtures";

const libraryButton = 'nav button[data-page="library"]';
const openCard = (id: string) => `.vx-instance-card[data-instance-id="${id}"] .vx-instance-card__select`;

test("library opens instance details and preserves launch and management flows", async ({ page }) => {
  const iconPath = "C:\\SyntheticFixture\\world\\icon.png";
  await installLauncherFixture(page, { instances: [{ iconPath }], instanceIcons: { [iconPath]: fixtureInstanceIcon }, launchDelay: 6000 });
  await page.goto("/");
  await page.getByRole("button", { name: "游戏库", exact: true }).click();
  await expect(page.getByRole("heading", { name: "游戏库", exact: true })).toBeVisible();
  const card = page.locator('[data-instance-id="fixture-world"]');
  await expect(card).toBeVisible();
  await expect(card.locator(".vx-instance-icon-image")).toHaveJSProperty("naturalWidth", 1);
  await card.locator("[data-launch]").click();
  await expect(page.getByText("37%", { exact: true }).first()).toBeVisible({ timeout: 8000 });
  await page.getByRole("button", { name: "取消准备", exact: true }).click();
  await card.locator(".vx-instance-card__select").click();
  await expect(page.getByRole("heading", { name: "合成测试世界", exact: true })).toBeVisible();
  await expect(page.locator(".vx-detail-header .vx-instance-icon-image")).toHaveAttribute("src", fixtureInstanceIcon);
  await expect(page.locator(".vx-detail-header .vx-instance-icon-image")).toHaveJSProperty("naturalWidth", 1);
  await page.getByRole("tab", { name: "内容", exact: true }).click();
  await expect(page.getByText("此分类暂无资源", { exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "世界", exact: true }).click();
  await expect(page.getByText("此实例暂无世界", { exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "日志", exact: true }).click();
  await page.getByRole("button", { name: "分析最近错误", exact: true }).click();
  await expect(page.getByRole("heading", { name: "还没有日志", exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "设置", exact: true }).click();
  await expect(page.getByLabel("实例名称", { exact: true })).toHaveValue("合成测试世界");
  await page.setViewportSize({ width: 1050, height: 720 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test("browser Back restores the drawer entry until unsaved settings are discarded", async ({ page }) => {
  await installLauncherFixture(page, { instanceCount: 2, effects: "full" });
  await page.goto("/");
  await page.locator(libraryButton).click();
  const opener = page.locator(openCard("fixture-world"));
  await opener.click();
  const drawer = page.locator(".vx-detail-drawer");
  await drawer.locator('[role="tab"][data-tab="settings"]').click();
  const category = drawer.locator("#instance-category");
  await category.fill("dirty-category");
  const entry = await page.evaluate(() => history.state);
  expect(entry.vxDrawerSession).toBeTruthy();

  const confirmation = page.locator("dialog.vx-confirm-dialog[open]");
  await page.goBack();
  await expect(confirmation).toHaveCount(1);
  expect(await page.evaluate(() => history.state)).toEqual(entry);
  await page.goBack();
  await expect(confirmation).toHaveCount(1);
  expect(await page.evaluate(() => history.state)).toEqual(entry);
  await confirmation.locator("[data-confirm-cancel]").click();
  await expect(category).toHaveValue("dirty-category");

  await page.goBack();
  await expect(confirmation).toBeVisible();
  await confirmation.locator("[data-confirm-accept]").click();
  await expect(drawer).toHaveCount(0);
  await expect(opener).toBeFocused();
  await expect.poll(() => page.evaluate(() => history.state?.vxDrawerSession ?? null)).toBeNull();
});

test("a covered grid card has a single visible cue and navigation lets the drawer finish exiting", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { instanceCount: 4, effects: "full" });
  await page.goto("/");
  await page.locator(libraryButton).click();
  await page.locator(openCard("fixture-world")).click();
  const drawer = page.locator(".vx-detail-drawer");
  const title = drawer.locator("h1");
  await expect(title).toBeFocused();
  await page.keyboard.press("ArrowDown");
  const currentCard = page.locator(".vx-instance-card[data-drawer-current]");
  await expect(currentCard).toHaveAttribute("data-instance-id", "fixture-world-002");
  const cue = page.locator(".vx-detail-drawer__cue");
  await expect(cue).toBeVisible();
  await expect(cue.locator("span").first()).toHaveText(await title.innerText());
  await expect(page.locator(".vx-library-stage .vx-lattice-frame[data-selected=true]").first()).toHaveCSS("visibility", "hidden");
  await drawer.evaluate(element => Promise.all(element.getAnimations().map(animation => animation.finished)));
  const [cueBox, drawerBox, cardBox] = await Promise.all([cue.boundingBox(), drawer.boundingBox(), currentCard.boundingBox()]);
  expect(cueBox!.x + cueBox!.width).toBeLessThan(drawerBox!.x);
  expect(cardBox!.x).toBeGreaterThan(drawerBox!.x);

  await drawer.evaluate(element => {
    const evidence = document.createElement("output");
    evidence.hidden = true;
    evidence.id = "drawer-exit-probe";
    document.body.append(evidence);
    element.addEventListener("transitionend", (event) => {
      if (event.target === element && (event as TransitionEvent).propertyName === "transform") {
        evidence.value = String(window.innerWidth - element.getBoundingClientRect().left);
      }
    });
  });
  await page.locator('nav button[data-page="home"]').click();
  await expect(drawer).toHaveCount(0);
  await expect(page.locator(".vx-home")).toBeVisible();
  const lastVisibleWidth = await page.locator("#drawer-exit-probe").evaluate((element: HTMLOutputElement) => element.value);
  expect(lastVisibleWidth).not.toBe("");
  expect(Number(lastVisibleWidth)).toBeLessThanOrEqual(1);
});

for (const mode of ["lite", "reduced motion", "high contrast", "forced colors"] as const) {
  test(`${mode} opens the drawer immediately with the real identity`, async ({ page }) => {
    if (mode === "reduced motion") await page.emulateMedia({ reducedMotion: "reduce" });
    if (mode === "forced colors") await page.emulateMedia({ forcedColors: "active" });
    if (mode === "high contrast") {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-contrast", value: "more" }] });
    }
    await installLauncherFixture(page, { effects: mode === "lite" ? "lite" : "full" });
    await page.goto("/");
    await page.locator(libraryButton).click();
    await page.locator(openCard("fixture-world")).click();
    const layer = page.locator(".vx-detail-drawer-layer");
    const drawer = layer.locator(".vx-detail-drawer");
    await expect(layer).toHaveAttribute("data-motion-tier", mode === "lite" ? "fade" : "none");
    await expect(drawer.locator("h1")).toBeFocused();
    expect(await drawer.evaluate(element => ({
      ghost: Boolean(document.querySelector(".vx-drawer-identity-flight")),
      header: getComputedStyle(element.querySelector(".vx-detail-header__identity")!).opacity,
      drawerAnimation: element.getAnimations().length,
    }))).toEqual({ ghost: false, header: "1", drawerAnimation: 0 });
  });
}
