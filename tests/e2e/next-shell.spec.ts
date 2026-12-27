import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { waitForHomeIntro } from "./helpers/navigation";

test("new home keeps launch, preparation, cancellation and the minimum viewport usable", async ({ page }) => {
  await installLauncherFixture(page, { launchDelay: 6000 });
  await page.goto("/?next-ui");
  await expect(page.locator(".vx-home__console-name")).toHaveText("合成测试世界");
  await expect(page.locator(".vx-home__console-name")).toBeInViewport();
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "启动游戏", exact: true }).click();
  await expect(page.getByText("27%", { exact: true }).first()).toBeVisible({ timeout: 8000 });
  await page.getByRole("button", { name: "取消准备", exact: true }).click();
  const calls = await page.evaluate(() => (window as unknown as { __appearanceFixtures: { calls: { name: string }[] } }).__appearanceFixtures.calls);
  expect(calls.some((call) => call.name === "cancel_download_task")).toBe(true);
  await page.setViewportSize({ width: 1050, height: 720 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  const sceneHeight = await page.locator(".vx-home").evaluate((element) => element.getBoundingClientRect().height);
  expect(sceneHeight).toBeLessThan(700);
  expect(await page.locator(".vx-home__console-name", { hasText: "合成测试世界" }).count()).toBe(1);
});

test("reduced motion is respected on initial render", async ({ page }) => {
  await installLauncherFixture(page);
  await page.addInitScript(() => {
    const original = window.matchMedia;
    window.matchMedia = (query: string) => {
      const media = original(query);
      if (query !== "(prefers-reduced-motion: reduce)") return media;
      return new Proxy(media, {
        get(target, property, receiver) {
          if (property === "matches") return true;
          const value = Reflect.get(target, property, receiver);
          return typeof value === "function" ? value.bind(target) : value;
        },
      });
    };
  });
  await page.goto("/?next-ui");
  await expect(page.locator("html")).toHaveAttribute("data-reduced-motion", "true");
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeVisible();
});

test("empty state opens the create dialog without duplicating its message", async ({ page }) => {
  await installLauncherFixture(page, { noInstances: true });
  await page.goto("/?next-ui");
  await expect(page.locator(".vx-empty")).toHaveCount(1);
  await expect(page.getByRole("heading", { name: "暂无实例", exact: true })).toHaveCount(1);
  await page.getByRole("button", { name: "创建实例", exact: true }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.getByRole("heading", { name: "创建实例", exact: true })).toBeVisible();
});

test("dock account row opens the shared popover above it, switches both owners and restores focus", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", theme: "light" });
  await page.goto("/");
  await waitForHomeIntro(page);

  const row = page.locator("[data-home-account]");
  const chip = page.locator(".vx-topbar__account");
  await expect(row).toBeVisible();
  await expect(row).toHaveAttribute("aria-label", "Launch as CyanFixture, switch account");
  await expect(chip).toHaveAttribute("aria-label", "Account: CyanFixture");

  await row.click();
  const popover = page.locator(".vx-account-popup:popover-open");
  await expect(popover).toBeVisible();
  await expect(popover.getByRole("dialog", { name: "Accounts", exact: true })).toBeVisible();

  const rowBox = (await row.boundingBox())!;
  const popoverBox = (await popover.boundingBox())!;
  // The account row is the anchor: the panel opens upward, stays above the
  // row's top edge and remains fully inside the 1050x720 viewport.
  expect(popoverBox.y + popoverBox.height).toBeLessThan(rowBox.y);
  expect(popoverBox.x).toBeGreaterThanOrEqual(0);
  expect(popoverBox.y).toBeGreaterThanOrEqual(0);
  expect(popoverBox.x + popoverBox.width).toBeLessThanOrEqual(1050);
  expect(popoverBox.y + popoverBox.height).toBeLessThanOrEqual(720);

  // Choosing another account updates the dock row and the top-bar chip in the
  // same state commit; sampling both labels at once proves they move together.
  await popover.getByRole("button", { name: /AmberFixture/ }).click();
  await expect(popover).toHaveCount(0);
  await expect(page.locator(".vx-account-popup")).toHaveCount(0);
  await expect.poll(async () => ({
    row: await row.getAttribute("aria-label"),
    chip: await chip.getAttribute("aria-label"),
  })).toEqual({
    row: "Launch as AmberFixture, switch account",
    chip: "Account: AmberFixture",
  });
  await expect(row).toContainText("AmberFixture");

  await row.click();
  await expect(page.locator(".vx-account-popup:popover-open")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".vx-account-popup:popover-open")).toHaveCount(0);
  await expect(row).toBeFocused();
  await expect(row).toHaveAttribute("aria-expanded", "false");
});
