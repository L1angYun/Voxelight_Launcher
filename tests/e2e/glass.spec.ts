import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

test("glass falls back without WebGL2 while keeping the launch action", async ({ page }) => {
  await installLauncherFixture(page);
  await page.addInitScript(() => {
    const original = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string, ...args: unknown[]) {
      if (type === "webgl2") return null;
      return original.call(this, type, ...args);
    } as typeof original;
  });
  await page.goto("/?next-ui");
  await expect(page.locator(".vx-glass-provider").first()).toHaveAttribute("data-glass-mode", "fallback");
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeVisible();
});

test("full glass holds no glass canvas and no window-sized WebGL backbuffer", async ({ page }) => {
  await installLauncherFixture(page);
  await page.goto("/?next-ui");
  const root = page.locator(".vx-glass-provider").first();
  await expect(root).toHaveAttribute("data-glass-mode", "full");
  // DL-04: the capability probe drops its off-DOM context at once, so no glass canvas exists any more.
  await expect(page.locator(".vx-glass-canvas")).toHaveCount(0);
  // The opening paints its wordmark on a 2D canvas over the whole world while
  // the word rises out of the terrain and falls back; it is released when the
  // opening ends, so the steady state below holds no extra backbuffer.
  await expect(page.locator(".world-scene__wordmark")).toHaveCount(0, { timeout: 20_000 });
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  // Memory stays bounded: only the world and ambient canvases may hold a window-sized backbuffer.
  const canvases = await page.evaluate(() => [...document.querySelectorAll<HTMLCanvasElement>("canvas")]
    .map(node => ({ cls: node.className, width: node.width, height: node.height, windowWidth: innerWidth, windowHeight: innerHeight })));
  const windowSized = canvases.filter(item => item.width >= item.windowWidth * .8 && item.height >= item.windowHeight * .8);
  expect(windowSized.filter(item => !/world-scene__canvas|vx-ambient-canvas/.test(item.cls))).toEqual([]);
});

test("glass reports context loss and restores its original quality", async ({ page }) => {
  await installLauncherFixture(page);
  await page.goto("/?next-ui");
  const root = page.locator(".vx-glass-provider").first();
  await expect(root).toHaveAttribute("data-glass-mode", "full");
  await page.evaluate(() => {
    document.querySelector(".world-scene__canvas")!.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
  });
  await expect(root).toHaveAttribute("data-glass-mode", "fallback");
  await page.evaluate(() => {
    document.querySelector(".world-scene__canvas")!.dispatchEvent(new Event("webglcontextrestored"));
  });
  await expect(root).toHaveAttribute("data-glass-mode", "full");
});
