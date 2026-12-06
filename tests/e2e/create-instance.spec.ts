// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";

const libraryButton = 'nav button[data-page="library"]';

async function record(info: TestInfo, name: string, value: unknown) {
  await writeFile(info.outputPath(name), JSON.stringify(value, null, 2));
}

async function openLibrary(page: Page) {
  await page.goto("/");
  await page.locator(libraryButton).click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
}

async function openCreate(page: Page) {
  await openLibrary(page);
  await page.locator(".vx-library-commandbar__actions .vx-button--primary").click();
  const dialog = page.locator(".vx-create-dialog[open]");
  await expect(dialog).toHaveCSS("opacity", "1");
  return dialog;
}

/** The version fixture the real manifest serves; the e2e fixture ships only the latest release. */
const manifest = {
  latestRelease: "1.21.4",
  latestSnapshot: "24w14a",
  versions: [
    { id: "1.21.4", type: "release", releaseTime: "2024-12-03T10:00:00Z", url: "" },
    { id: "1.21.3", type: "release", releaseTime: "2024-10-23T10:00:00Z", url: "" },
    { id: "1.21.2", type: "release", releaseTime: "2024-10-22T10:00:00Z", url: "" },
    { id: "24w14potato", type: "snapshot", releaseTime: "2024-04-01T11:07:19+00:00", url: "" },
    { id: "24w14a", type: "snapshot", releaseTime: "2024-04-03T12:49:39+00:00", url: "" },
    { id: "25w14craftmine", type: "snapshot", releaseTime: "2025-04-01T15:50:09+00:00", url: "" },
  ],
};

/**
 * Answers list_versions with the fixture manifest and records the accepted
 * create request. On success it publishes one running instance-create task so
 * the top-bar task layer has the same row the backend would.
 */
async function instrument(page: Page) {
  await page.addInitScript((versions) => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
      __VX_EMIT__?: (event: string, payload: unknown) => void;
      __createCalls?: Array<Record<string, unknown> | undefined>;
    };
    const taskFor = (version: string) => {
      const now = new Date().toISOString();
      return {
        id: "fixture-create-task", kind: "instance-create", target: version,
        label: `Minecraft ${version}`, status: "running", stage: "download",
        completed: 1, total: 3, bytesCompleted: 0, bytesTotal: 0,
        message: "Downloading", createdAt: now, updatedAt: now,
      };
    };
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__createCalls = [];
    host.__TAURI_INTERNALS__.invoke = async (name, args) => {
      if (name === "list_versions") return versions;
      if (name === "list_download_tasks" && host.__createCalls!.length) {
        return { revision: 99, tasks: [taskFor(String(host.__createCalls![0]?.gameVersion ?? "1.21.4"))] };
      }
      if (name === "create_game_instance") {
        host.__createCalls!.push(args);
        const created = await original(name, args);
        const version = String(args?.gameVersion ?? "1.21.4");
        host.__VX_EMIT__?.("launcher://tasks", { revision: 99, tasks: [taskFor(version)] });
        return created;
      }
      return original(name, args);
    };
  }, manifest);
}

for (const [width, height] of [[1440, 930], [1050, 720]] as const) {
  test(`create dialog keeps 800 x 640, a 296 + 24 + 432 body and a footer inside the window at ${width}`, async ({ page }, info) => {
    await page.setViewportSize({ width, height });
    await installLauncherFixture(page, { language: "en-US" });
    await instrument(page);
    const dialog = await openCreate(page);

    const box = (await dialog.boundingBox())!;
    expect(Math.abs(box.width - 800)).toBeLessThanOrEqual(1);
    expect(Math.abs(box.height - 640)).toBeLessThanOrEqual(1);
    expect(Math.abs(box.y - (height - 640) / 2)).toBeLessThanOrEqual(1);

    const footer = dialog.locator(".vx-create-footer");
    const footerBox = (await footer.boundingBox())!;
    expect(footerBox.y + footerBox.height).toBeLessThanOrEqual(box.y + box.height + 1);
    expect(footerBox.y).toBeGreaterThanOrEqual(box.y + 500);

    const columns = dialog.locator(".vx-create-column");
    await expect(columns).toHaveCount(2);
    const left = (await columns.nth(0).boundingBox())!;
    const right = (await columns.nth(1).boundingBox())!;
    expect(Math.abs(left.width - 296)).toBeLessThanOrEqual(1);
    expect(Math.abs(right.width - 432)).toBeLessThanOrEqual(1);
    expect(Math.abs(right.x - (left.x + left.width + 24))).toBeLessThanOrEqual(1);
    expect(Math.abs(left.y - right.y)).toBeLessThanOrEqual(1);
    expect(Math.abs(left.x - (box.x + 24))).toBeLessThanOrEqual(1);

    await expect(dialog.locator('[role="listbox"]')).toBeVisible();
    expect(await dialog.locator('[role="listbox"]').evaluate(node => node === document.activeElement)).toBe(true);

    await record(info, `create-geometry-${width}.json`, { viewport: { width, height }, box, footer: footerBox, left, right });
    await page.screenshot({ path: info.outputPath(`create__dialog__dark-${width}.png`), scale: "css" });
  });
}

test("the folder block shows one read-only 56 px row", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US" });
  const dialog = await openCreate(page);
  // Library mounts its create and import dialogs together; only the open one
  // owns the page's folder block.
  await expect(dialog.locator(".vx-create-folder-row")).toHaveCount(1);
  await expect(dialog.locator(".vx-create-folder-choice")).toHaveCount(0);
  const one = await dialog.locator(".vx-create-folder-row").evaluate(node => ({
    height: node.getBoundingClientRect().height,
    text: node.textContent,
  }));
  expect(Math.abs(one.height - 56)).toBeLessThanOrEqual(1);
  expect(one.text).toContain("Current");
  await record(info, "create-folder-one.json", one);
  await page.screenshot({ path: info.outputPath("create__folder__one-dark-1440.png"), scale: "css" });
});

test("the folder block shows three 56 px choice cards, the active one badged", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, {
    language: "en-US",
    gameFolders: [
      { path: "C:\\SyntheticFixture", label: "Main", active: true },
      { path: "D:\\Games\\Second", label: "Second", active: false },
      { path: "E:\\Games\\Third", label: "Third", active: false },
    ],
  });
  const dialog = await openCreate(page);
  await expect(dialog.locator(".vx-create-folder-row")).toHaveCount(0);
  const cards = dialog.locator(".vx-create-folder-choice");
  await expect(cards).toHaveCount(3);
  expect(await cards.first().getAttribute("aria-checked")).toBe("true");
  expect(await cards.first().textContent()).toContain("Current");
  for (const card of await cards.all()) expect(Math.abs((await card.boundingBox())!.height - 56)).toBeLessThanOrEqual(2);
  await record(info, "create-folder-three.json", {
    heights: await cards.evaluateAll(nodes => nodes.map(node => node.getBoundingClientRect().height)),
  });
  await page.screenshot({ path: info.outputPath("create__folder__three-dark-1440.png"), scale: "css" });
});

test("three folders keep the summary above the footer and the loader field scrolls into view", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, {
    language: "en-US",
    gameFolders: [
      { path: "C:\\SyntheticFixture", label: "Main", active: true },
      { path: "D:\\Games\\Second", label: "Second", active: false },
      { path: "E:\\Games\\Third", label: "Third", active: false },
    ],
  });
  const dialog = await openCreate(page);
  const summary = dialog.locator(".vx-create-summary");
  await expect(summary).toBeVisible();

  const before = await page.evaluate(() => {
    const dialog = document.querySelector<HTMLElement>(".vx-create-dialog[open]")!;
    const body = dialog.querySelector<HTMLElement>(".vx-dialog__body")!;
    const summary = dialog.querySelector<HTMLElement>(".vx-create-summary")!;
    const right = dialog.querySelector<HTMLElement>(".vx-create-column--right")!;
    return {
      summaryBottom: summary.getBoundingClientRect().bottom,
      bodyBottom: body.getBoundingClientRect().bottom,
      bodyHorizontal: body.scrollWidth - body.clientWidth,
      bodyScrollbar: getComputedStyle(body).getPropertyValue("scrollbar-width"),
      rightOverflow: getComputedStyle(right).overflowY,
    };
  });
  expect(before.bodyHorizontal).toBeLessThanOrEqual(1);
  expect(before.summaryBottom).toBeLessThanOrEqual(before.bodyBottom + 1);
  expect(before.bodyScrollbar).not.toBe("none");
  expect(before.rightOverflow).toBe("auto");

  // The loader version field sits below the list; opening it scrolls the right
  // column only, so the summary and the footer stay where they are.
  await dialog.getByRole("radio", { name: "Fabric", exact: true }).click();
  const select = dialog.locator('[id$="-create-loader-version"]');
  await expect(select).toBeEnabled();
  await expect.poll(() => dialog.locator(".vx-create-loader-slot").evaluate(node => node.getAnimations().length)).toBe(0);
  await expect(select).toBeInViewport({ ratio: 1 });
  const columnScroll = await dialog.locator(".vx-create-column--right").evaluate((column) => {
    const button = column.querySelector<HTMLElement>('[id$="-create-loader-version"]')!;
    const box = button.getBoundingClientRect(), rect = column.getBoundingClientRect();
    return {
      scrollTop: column.scrollTop,
      fullyInside: box.top >= rect.top && box.bottom <= rect.bottom,
    };
  });
  expect(columnScroll.scrollTop).toBeGreaterThan(0);
  expect(columnScroll.fullyInside).toBe(true);
  const after = await page.evaluate(() => {
    const dialog = document.querySelector<HTMLElement>(".vx-create-dialog[open]")!;
    const body = dialog.querySelector<HTMLElement>(".vx-dialog__body")!;
    const summary = dialog.querySelector<HTMLElement>(".vx-create-summary")!;
    const footer = dialog.querySelector<HTMLElement>(".vx-create-footer")!;
    return {
      summaryBottom: summary.getBoundingClientRect().bottom,
      bodyBottom: body.getBoundingClientRect().bottom,
      footerTop: footer.getBoundingClientRect().top,
    };
  });
  expect(after.summaryBottom).toBeLessThanOrEqual(after.bodyBottom + 1);
  expect(after.footerTop).toBeGreaterThan(0);
  await record(info, "create-loader-overflow.json", { before, after });
  await page.screenshot({ path: info.outputPath("create__loader-chosen__dark-1440.png"), scale: "css" });
});

test("categories keep curated April Fools ids out of Snapshots and the listbox moves with the keyboard", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US" });
  await instrument(page);
  const dialog = await openCreate(page);
  await expect(dialog.locator('[role="option"][data-value="1.21.4"]')).toBeVisible();

  const ids = () => dialog.locator('[role="option"]').evaluateAll(nodes => nodes.map(node => (node as HTMLElement).dataset.value));
  await dialog.getByRole("button", { name: "April Fools", exact: true }).click();
  expect(await ids()).toEqual(["25w14craftmine", "24w14potato"]);
  await dialog.getByRole("button", { name: "Snapshots", exact: true }).click();
  expect(await ids()).toEqual(["24w14a"]);

  // Back to Releases through another type: the new type picks its first row.
  await dialog.getByRole("button", { name: "Beta & Alpha", exact: true }).click();
  await dialog.getByRole("button", { name: "Releases", exact: true }).click();
  const list = dialog.locator('[role="listbox"]');
  await list.focus();
  expect(await dialog.locator('[role="option"][aria-selected="true"]').getAttribute("data-value")).toBe("1.21.4");
  await page.keyboard.press("ArrowDown");
  expect(await dialog.locator('[role="option"][aria-selected="true"]').getAttribute("data-value")).toBe("1.21.3");
  await page.keyboard.press("End");
  expect(await dialog.locator('[role="option"][aria-selected="true"]').getAttribute("data-value")).toBe("1.21.2");
  await page.keyboard.press("Home");
  expect(await dialog.locator('[role="option"][aria-selected="true"]').getAttribute("data-value")).toBe("1.21.4");

  // Enter in the list or a field never submits; Ctrl+Enter does, closes the
  // dialog at once and leaves the task in the bar's task layer.
  await page.keyboard.press("Enter");
  await page.waitForTimeout(150);
  expect(await page.evaluate(() => (window as unknown as { __createCalls: unknown[] }).__createCalls.length)).toBe(0);
  await expect(dialog).toHaveAttribute("open", "");

  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".vx-create-dialog[open]")).toHaveCount(0);
  await expect.poll(async () => page.evaluate(() => (window as unknown as { __createCalls: Array<Record<string, unknown>> }).__createCalls.length)).toBe(1);
  const accepted = await page.evaluate(() => (window as unknown as { __createCalls: Array<Record<string, unknown>> }).__createCalls[0]);
  expect(accepted).toEqual(expect.objectContaining({ gameVersion: "1.21.4", loader: "vanilla" }));
  const toast = page.locator(".vx-toast");
  await expect(toast).toBeVisible();
  await expect(toast).toContainText("Installing 1.21.4");

  const indicator = page.locator('[data-layer="downloads"]');
  await expect(indicator).toHaveAttribute("data-queue-state", "active");
  await indicator.click();
  const queue = page.locator(".vx-queue-popup");
  await expect(queue).toBeVisible();
  await expect(queue.locator('[data-queue-task="fixture-create-task"]')).toHaveCount(1);
  await expect(queue.locator('[data-queue-task="fixture-create-task"]')).toContainText("1.21.4");
  await record(info, "create-accepted.json", { accepted, queue: await queue.textContent() });
  await page.screenshot({ path: info.outputPath("create__accepted-task-layer__dark-1440.png"), scale: "css" });
});

test("ru at 1050 keeps the dialog inside the window, the footer above the edge and every control whole", async ({ page }, info) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "ru-RU" as unknown as "en-US" });
  await instrument(page);
  const dialog = await openCreate(page);

  const overflow = await page.evaluate(() => {
    const root = document.documentElement;
    const dialog = document.querySelector<HTMLElement>(".vx-create-dialog[open]")!;
    const body = dialog.querySelector<HTMLElement>(".vx-dialog__body")!;
    const footer = dialog.querySelector<HTMLElement>(".vx-create-footer")!;
    const actions = dialog.querySelector<HTMLElement>(".vx-create-footer__actions")!;
    const categories = dialog.querySelector<HTMLElement>(".vx-create-categories")!;
    const mode = dialog.querySelector<HTMLElement>(".vx-create-modes")!;
    return {
      document: root.scrollWidth - root.clientWidth,
      dialog: dialog.scrollWidth - dialog.clientWidth,
      body: body.scrollWidth - body.clientWidth,
      footer: footer.scrollWidth - footer.clientWidth,
      actions: actions.scrollWidth - actions.clientWidth,
      categories: categories.scrollWidth - categories.clientWidth,
      mode: mode.scrollWidth - mode.clientWidth,
    };
  });
  for (const [name, value] of Object.entries(overflow)) expect(value, `${name} horizontal overflow`).toBeLessThanOrEqual(1);

  // Both segmented controls stay one 38 px line in Russian at 1050.
  const controlHeights = await page.evaluate(() => {
    const dialog = document.querySelector<HTMLElement>(".vx-create-dialog[open]")!;
    const height = (selector: string) => dialog.querySelector<HTMLElement>(selector)!.getBoundingClientRect().height;
    return { categories: height(".vx-create-categories"), mode: height(".vx-create-modes") };
  });
  expect(Math.abs(controlHeights.categories - 38)).toBeLessThanOrEqual(1);
  expect(Math.abs(controlHeights.mode - 38)).toBeLessThanOrEqual(1);

  const footer = (await dialog.locator(".vx-create-footer").boundingBox())!;
  expect(footer.y + footer.height).toBeLessThanOrEqual(720);
  const primary = dialog.locator('.vx-create-footer [data-create-primary="version"]');
  const primaryBox = (await primary.boundingBox())!;
  expect(primaryBox.x + primaryBox.width).toBeLessThanOrEqual(1050);
  expect(await primary.evaluate((node: HTMLElement) => node.scrollWidth - node.clientWidth)).toBeLessThanOrEqual(1);
  await expect(primary).toBeVisible();

  await record(info, "create-ru-1050.json", { overflow, controlHeights, footer, primary: primaryBox });
  await page.screenshot({ path: info.outputPath("create__dialog__dark-1050-ru.png"), scale: "css" });
});
