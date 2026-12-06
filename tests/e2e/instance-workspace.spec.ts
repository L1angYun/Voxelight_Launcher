import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

async function openFirstInstance(page: import("@playwright/test").Page) {
  await page.locator('nav button[data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  await page.locator(".vx-instance-card__select").first().click();
  const drawer = page.locator(".vx-detail-drawer");
  await expect(drawer).toBeVisible();
  await drawer.evaluate((element) => Promise.all(element.getAnimations().map((animation) => animation.finished)));
}

test("instance drawer keeps the beta.5 geometry and one horizontal tab band", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 2, localResources: [{ fileName: "alpha.zip" }] });
  await page.goto("/");
  await openFirstInstance(page);

  const drawer = await page.locator(".vx-detail-drawer").boundingBox();
  expect(Math.abs(drawer!.width - 1037)).toBeLessThanOrEqual(2);
  expect(Math.abs(drawer!.y - 82)).toBeLessThanOrEqual(1);

  const tabs = page.locator(".vx-instance-tabstrip");
  expect(await tabs.getAttribute("class")).toContain("vx-detail-context");
  expect(Math.abs((await tabs.boundingBox())!.height - 44)).toBeLessThanOrEqual(1);
  expect(Math.abs((await tabs.boundingBox())!.y - 170)).toBeLessThanOrEqual(1);
  await expect(tabs.locator('[role="tablist"]')).toHaveAttribute("aria-orientation", "horizontal");
  await expect(tabs.locator('[role="tab"]')).toHaveCount(5);

  // The folder fact names the containing game folder, and a plain instance is
  // one 32 px "not managed" line rather than a Modpack update section.
  await expect(page.locator(".vx-facts > div").filter({ hasText: "Game folder" }).locator(".vx-detail-link"))
    .toHaveText("SyntheticFixture");
  await expect(page.locator(".vx-modpack__line")).toHaveText("Not managed by a modpack.");
  await expect(page.locator(".vx-modpack .vx-section-heading")).toHaveCount(0);

  const content = page.locator(".vx-detail-workspace");
  expect(Math.abs((await content.boundingBox())!.width - 989)).toBeLessThanOrEqual(2);
  await expect(page.locator(".vx-detail-header .vx-button--primary")).toHaveCount(1);

  await page.locator('[role="tab"][data-tab="content"]').click();
  await expect(page.locator(".vx-fluid-tray")).toHaveCount(0);
  await expect(page.locator(".vx-content-toolbar")).toBeVisible();
  const toolbar = await page.locator(".vx-content-toolbar").boundingBox();
  expect(toolbar!.height).toBeLessThanOrEqual(48);
  await page.locator('.vx-content-row input[type="checkbox"]').first().check();
  await expect(page.locator(".vx-fluid-tray")).toBeVisible();
});

test("instance settings use one column and one left edge at 1440", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1 });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="settings"]').click();
  const form = page.locator(".vx-settings-form");
  await expect(form).toBeVisible();

  const geometry = await form.evaluate((form) => {
    const group = form.querySelector<HTMLElement>(".vx-settings-group")!;
    const x = (node: Element | null) => node?.getBoundingClientRect().x ?? -1;
    return {
      columns: getComputedStyle(group).gridTemplateColumns.split(" ").filter(Boolean).length,
      formX: form.getBoundingClientRect().x,
      headingX: x(group.querySelector("h2")),
      fieldLabelX: x(group.querySelector(".vx-field > label")),
      fieldControlX: x(group.querySelector(".vx-field input")),
      rowLabelX: x(group.querySelector(".vx-settings-group__label")),
      rowControlX: x(group.querySelector(".vx-settings-group__row > :last-child")),
    };
  });
  expect(geometry.columns).toBe(1);
  expect(Math.abs(geometry.headingX - geometry.formX)).toBeLessThanOrEqual(1);
  for (const key of ["fieldLabelX", "fieldControlX", "rowLabelX", "rowControlX"] as const)
    expect(Math.abs(geometry[key] - geometry.headingX), key).toBeLessThanOrEqual(1);

  const headings = await form.locator(".vx-settings-group__heading > h2").evaluateAll(nodes => nodes.map(node => {
    const style = getComputedStyle(node);
    return { size: style.fontSize, weight: style.fontWeight, lineHeight: style.lineHeight };
  }));
  expect(headings.length).toBeGreaterThan(0);
  for (const heading of headings) expect(heading).toEqual({ size: "16px", weight: "600", lineHeight: "24px" });
});

test("instance drawer at 1050 keeps 760 / 728, a 2x2 preflight and a ru toolbar that fits", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "ru-RU" as unknown as "en-US", instanceCount: 2 });
  await page.goto("/");
  await openFirstInstance(page);

  const drawer = await page.locator(".vx-detail-drawer").boundingBox();
  expect(Math.abs(drawer!.width - 760)).toBeLessThanOrEqual(2);
  expect(Math.abs((await page.locator(".vx-detail-workspace").boundingBox())!.width - 728)).toBeLessThanOrEqual(2);
  // L-07 keeps the closed create dialog in the DOM with its own summary wells;
  // the Overview contract is about the drawer's two wells.
  expect(await page.locator(".vx-detail-workspace .vx-well").count()).toBe(2);
  const preflightColumns = await page.locator(".vx-preflight__list").evaluate((element) =>
    getComputedStyle(element).gridTemplateColumns.split(" ").filter(Boolean).length);
  expect(preflightColumns).toBe(2);
  expect(await page.locator(".vx-detail-workspace .vx-well .vx-panel, .vx-detail-workspace .vx-well .vx-card").count()).toBe(0);

  await page.locator('[role="tab"][data-tab="content"]').click();
  const overflow = await page.evaluate(() => {
    const documentOverflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
    const shell = [...document.querySelectorAll<HTMLElement>(".vx-page-shell, .vx-detail-page")];
    const pageOverflow = shell.map((element) => element.scrollWidth - element.clientWidth).filter((value) => value > 0);
    return { documentOverflow, pageOverflow };
  });
  expect(overflow.documentOverflow).toBeLessThanOrEqual(0);
  expect(overflow.pageOverflow).toEqual([]);
  const row = page.locator(".vx-content-row").first();
  const rowOverflow = await row.evaluate((element) => element.scrollWidth - element.clientWidth);
  expect(rowOverflow).toBeLessThanOrEqual(1);
});

test("logs keep the last line inside the well at 1050", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1, effects: "lite" });
  await page.goto("/");
  await page.evaluate(() => {
    const { __TAURI_INTERNALS__: internals } = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    };
    const original = internals.invoke;
    internals.invoke = (name, args) => name === "read_game_log"
      ? Promise.resolve({
        path: "C:\\SyntheticFixture\\logs\\latest.log",
        lines: Array.from({ length: 40 }, (_, index) => ({
          time: `12:00:${String(index).padStart(2, "0")}`,
          thread: "Render thread",
          level: index % 4 === 0 ? "error" : index % 4 === 1 ? "warn" : "info",
          message: `Fixture log line ${index + 1}`,
        })),
        truncated: false,
      })
      : original(name, args);
  });
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="logs"]').click();
  const lines = page.locator(".vx-game-log__lines");
  await expect(lines).toBeVisible();
  await lines.evaluate((element) => { element.scrollTop = element.scrollHeight; });
  const lastLineVisible = await lines.evaluate((element) => {
    const last = element.lastElementChild!.getBoundingClientRect();
    const viewport = element.getBoundingClientRect();
    return last.bottom <= viewport.bottom + 1 && last.top >= viewport.top - 1;
  });
  expect(lastLineVisible).toBe(true);
});

test("instance settings shows a save bar only while dirty", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1 });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="settings"]').click();
  const bar = page.locator(".vx-settings-savebar");
  await expect(bar).toHaveCount(0);
  const name = page.locator("#instance-name");
  const original = await name.inputValue();
  await name.fill(`${original} edited`);
  await expect(bar).toBeVisible();
  await expect(bar.getByRole("button", { name: "Save", exact: true })).toBeEnabled();
  await name.fill(original);
  await expect(bar).toHaveCount(0);
});
