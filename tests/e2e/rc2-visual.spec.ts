// SPDX-License-Identifier: GPL-3.0-only
// The visual defects the 0.7.0-rc.2 review found, checked in a real browser: a
// unit test cannot see a clipped word or a row that a scroll timeline hides.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type FixtureOptions = NonNullable<Parameters<typeof installLauncherFixture>[1]>;

async function open(page: Page, options: FixtureOptions, size = { width: 1050, height: 720 }, before?: () => void) {
  await page.setViewportSize(size);
  await installLauncherFixture(page, { language: "en-US", ...options });
  if (before) await page.addInitScript(before);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 20_000 });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}
const go = (page: Page, name: string) => page.locator(`.vx-floating-nav__item[data-page="${name}"]`).click();
const clipped = (locator: Locator) => locator.evaluateAll((items) => items
  .filter((item) => item.scrollWidth > item.clientWidth + 1).map((item) => item.textContent));

test("a filtered command palette shows its matches", async ({ page }) => {
  await open(page, { theme: "dark" });
  await page.locator(".vx-topbar__search").click();
  const palette = page.locator("dialog.vx-command-palette[open]");
  await palette.locator(".vx-command-palette__input").fill("Settings");
  const match = palette.locator(".vx-command-palette__item").first();
  await expect(match).toContainText("Settings");
  // The list's scroll timeline settles a frame after the rows do.
  const opacity = await match.evaluate((item) => new Promise<number>((resolve) => {
    setTimeout(() => requestAnimationFrame(() => resolve(Number(getComputedStyle(item).opacity))), 400);
  }));
  expect(opacity).toBe(1);
});

test("the account chip keeps its face without motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await open(page, { theme: "dark" });
  const box = await page.locator(".vx-topbar__avatar .player-avatar > *").first().boundingBox();
  expect(box?.width).toBeGreaterThanOrEqual(16);
  expect(box?.height).toBeGreaterThanOrEqual(16);
});

test("a notification stands clear of Home's hotbar in a narrow window", async ({ page }) => {
  await open(page, { theme: "light", instanceCount: 3 }, undefined, () => {
    const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (name, args) => name === "check_launcher_update"
      ? { currentVersion: "0.7.0-rc.1", latestVersion: "0.8.0", status: "newer", source: "github", installerSize: null, notes: "Release notes",
        releaseUrl: "https://github.com/L1angYun/Voxelight_Launcher/releases/tag/v0.8.0" }
      : invoke(name, args);
  });
  const toast = page.locator(".vx-toast");
  await expect(toast).toBeVisible({ timeout: 8000 });
  const hotbar = page.locator('.vx-home-hotbar[data-visible="true"]');
  await expect(hotbar).toBeVisible();
  await expect.poll(async () => {
    const [above, below] = [await toast.boundingBox(), await hotbar.boundingBox()];
    return above!.y + above!.height <= below!.y;
  }).toBe(true);
});

test("the library list shows each loader in full", async ({ page }) => {
  await open(page, { theme: "dark", instances: [
    { id: "fixture-world", name: "Aurora Trail", loader: "fabric", loaderVersion: "0.16.9" },
    { id: "fixture-world-002", name: "Clockwork", loader: "neoforge", loaderVersion: "21.1.72" },
    { id: "fixture-world-003", name: "Field Studio", loader: "fabric", loaderVersion: "0.16.9", issue: "metadataInvalid" },
  ] }, { width: 1440, height: 930 });
  await go(page, "library");
  await page.getByRole("button", { name: "List view" }).or(page.getByRole("radio", { name: "List view" })).first().click();
  const loaders = page.locator(".vx-instance-card--list .vx-instance-card__loader");
  await expect(loaders.first()).toBeVisible();
  expect(await clipped(loaders)).toEqual([]);
  // A problem says what it is instead of leaving a lone mark.
  await expect(page.locator(".vx-instance-card--list .vx-instance-card__status-label").first()).toBeVisible();
});

test("no dots lie behind a reading page's text", async ({ page }) => {
  await open(page, { theme: "dark", effects: "lite" }, { width: 1440, height: 930 });
  const scene = page.locator(".vx-app-body > .world-scene");
  await expect(scene).toHaveAttribute("data-world-tier", "css");
  const middle = () => scene.evaluate((host) => Number(getComputedStyle(host, "::before").getPropertyValue("--world-dot-middle")));
  expect(await middle()).toBe(1);
  await go(page, "discover");
  await expect.poll(middle).toBe(0);
});

test("Discover keeps its filters on screen when the search fails", async ({ page }) => {
  await open(page, { theme: "dark", searchFailure: "modrinth" }, { width: 1440, height: 930 });
  await go(page, "discover");
  await expect(page.locator(".vx-discover-results .vx-discover-error")).toBeVisible();
  const rail = await page.locator(".vx-discover-rail").boundingBox();
  expect(rail!.y + rail!.height).toBeLessThanOrEqual(930);
});

test("the create dialog explains itself in full", async ({ page }) => {
  await open(page, { theme: "dark" });
  await go(page, "library");
  await page.locator('[data-page-stage="library"]').getByRole("button", { name: "Create instance", exact: true }).click();
  const text = page.locator(".vx-create-dialog .vx-dialog__header p");
  await expect(text).toBeVisible();
  expect(await clipped(text)).toEqual([]);
  const [header, dialog] = [await page.locator(".vx-create-dialog .vx-dialog__header").boundingBox(), await page.locator(".vx-create-dialog").boundingBox()];
  const heading = await page.locator(".vx-create-dialog .vx-dialog__header h2").boundingBox();
  expect(heading!.y - dialog!.y).toBeGreaterThanOrEqual(8);
  expect(header!.height).toBeLessThanOrEqual(96);
});

test("arriving on a page draws no control's ring round its heading", async ({ page }) => {
  await open(page, { theme: "dark" });
  await page.keyboard.press("Control+6");
  const heading = page.locator(".vx-page-stage:not([data-exiting='true']) h1");
  await expect(heading).toBeFocused();
  expect(await heading.evaluate((item) => getComputedStyle(item).outlineStyle)).toBe("none");
});

test("the tour's theme choices stay on one line", async ({ page }) => {
  await open(page, { theme: "dark", tourCompleted: false }, { width: 1440, height: 930 });
  const options = page.locator(".vx-oobe__tiles").first().locator('[role="radio"]');
  await expect(options).toHaveCount(3);
  const tops = await options.evaluateAll((items) => items.map((item) => Math.round(item.getBoundingClientRect().top)));
  expect(new Set(tops).size).toBe(1);
});

for (const theme of ["light", "dark"] as const) test(`the setup uses the app's own controls and holds still (${theme})`, async ({ page }) => {
  await open(page, { theme, tourCompleted: false }, { width: 1440, height: 930 });
  const card = page.locator(".vx-tour__card");
  // A drop-down and a segmented switch side by side: one height, one edge.
  const look = await card.evaluate((element) => {
    const select = element.querySelector(".vx-select__surface")!, group = element.querySelector(".vx-segmented")!;
    const back = element.querySelector(".vx-tour__actions button")!;
    return { heights: [select, group].map((item) => item.getBoundingClientRect().height), select: getComputedStyle(select).borderTopColor,
      group: getComputedStyle(group).boxShadow, back: getComputedStyle(back).borderTopColor };
  });
  expect(look.heights[0]).toBeCloseTo(look.heights[1], 1);
  expect(look.group).toContain(look.select);
  expect(look.back).toBe("rgba(0, 0, 0, 0)");
  const next = card.locator(".vx-tour__actions button").last();
  // The card's own entrance has to end before its place means anything.
  await expect(card).toHaveCSS("transform", "none");
  const first = (await card.boundingBox())!, button = (await next.boundingBox())!;
  for (let step = 2; step <= 5; step += 1) {
    await next.click();
    await expect(card).toHaveAttribute("data-tour-step", String(step));
    expect(await card.boundingBox()).toEqual(first);
    const now = (await next.boundingBox())!;
    expect([now.y, now.x + now.width]).toEqual([button.y, button.x + button.width]);
    expect(await card.locator(".vx-tour__scroll").evaluate((item) => item.scrollHeight - item.clientHeight)).toBeLessThanOrEqual(0);
  }
});

test("leaving the setup frames nothing and gives the keyboard back at once", async ({ page }) => {
  await open(page, { theme: "dark", tourCompleted: false }, { width: 1440, height: 930 });
  await expect(page.locator(".vx-tour__heading")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator(".vx-tour[data-present='true']")).toHaveCount(0);
  await page.keyboard.press("Control+k");
  await expect(page.locator("dialog.vx-command-palette[open]")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  const main = page.locator("main");
  await expect(main).toBeFocused();
  expect(await main.evaluate((item) => getComputedStyle(item).outlineStyle)).toBe("none");
});

test("two-line selects, side rails and the launch checks leave room for their text", async ({ page }) => {
  await open(page, { language: "zh-CN", instanceCount: 2 }, { width: 1440, height: 930 });
  await go(page, "discover");
  const select = page.locator(".vx-discover-target .vx-select__surface");
  await expect(select.locator(".vx-select__metadata")).toBeVisible();
  const room = await select.evaluate((element) => {
    const outer = element.getBoundingClientRect(), text = element.querySelector(".vx-select__text")!.getBoundingClientRect();
    return { top: text.top - outer.top, bottom: outer.bottom - text.bottom };
  });
  expect(room.top).toBeGreaterThanOrEqual(3);
  expect(Math.abs(room.top - room.bottom)).toBeLessThanOrEqual(1);
  // In the default window the filters fit without a scrollbar.
  const rail = await page.locator(".vx-discover-rail").evaluate((element) => [element.scrollHeight, element.clientHeight]);
  expect(rail[0]).toBeLessThanOrEqual(rail[1]);

  await go(page, "multiplayer");
  const inset = await page.locator(".vx-lan-heading .vx-section-heading__title").evaluate((element) =>
    element.getBoundingClientRect().x - element.closest(".vx-rail, .vx-server-inventory")!.getBoundingClientRect().x);
  expect(inset).toBeGreaterThanOrEqual(16);

  await go(page, "library");
  await page.locator(".vx-instance-card__select").first().click();
  const labels = page.locator(".vx-detail-drawer .vx-preflight__label");
  await expect(labels).toHaveCount(4);
  for (const height of await labels.evaluateAll((items) => items.map((item) => item.getBoundingClientRect().height))) expect(height).toBeLessThanOrEqual(22);
});
