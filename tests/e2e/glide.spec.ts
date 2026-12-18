// SPDX-License-Identifier: GPL-3.0-only
// Panels change size over several frames: a unit test cannot see a frame.
import { expect, test, type Page } from "@playwright/test";
import type { DownloadTask } from "../../src/features/downloads/useDownloadTasks";
import { installLauncherFixture } from "./fixtures";
import { expectGlide, expectSteady, heightsThrough } from "./helpers/height-sampling";
import { openLayerPage } from "./helpers/navigation";

/** Keeps the software-rendered world from starving the animation frames these tests measure. */
async function hideWorld(page: Page) {
  await page.addInitScript(() => {
    const patch = () => {
      const proto = window.HTMLCanvasElement?.prototype;
      if (!proto) return false;
      const marked = proto as unknown as { __vxNoWebgl?: boolean };
      if (marked.__vxNoWebgl) return true;
      const original = proto.getContext;
      proto.getContext = function (this: HTMLCanvasElement, type: string, ...args: unknown[]) {
        if (type === "webgl2" || type === "webgl" || type === "experimental-webgl") return null;
        return (original as (...values: unknown[]) => unknown).call(this, type, ...args);
      } as typeof proto.getContext;
      marked.__vxNoWebgl = true;
      return true;
    };
    if (!patch()) {
      const timer = window.setInterval(() => { if (patch()) window.clearInterval(timer); }, 0);
    }
  });
}

async function settleWorld(page: Page) {
  // The software compositor stretches each blurred backdrop over the resizing panel;
  // the panels' sizes do not depend on the blur behind them.
  await page.addStyleTag({ content: "*, *::before, *::after, .vx-dialog::backdrop { backdrop-filter: none !important; -webkit-backdrop-filter: none !important; }" });
  await page.evaluate(() => new Promise<void>(resolve => {
    const scene = document.querySelector<HTMLElement>(".vx-global-scene");
    if (!scene) { resolve(); return; }
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
  }));
}

const task = (id: string, status: string): DownloadTask => ({
  id, kind: "install", target: id, label: id, status, stage: status === "running" ? "download" : status,
  completed: 65, total: 130, bytesCompleted: 1024, bytesTotal: 2048, message: "",
  createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:01Z",
});

async function open(page: Page, tasks: DownloadTask[]) {
  await installLauncherFixture(page);
  await hideWorld(page);
  await page.addInitScript((initial) => {
    const host = window as unknown as {
      __snapshot: { revision: number; tasks: unknown[] };
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    };
    host.__snapshot = { revision: 1, tasks: initial };
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = (name, args) => name === "list_download_tasks"
      ? Promise.resolve(structuredClone(host.__snapshot)) : original(name, args);
  }, tasks);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 20_000 });
}

const publish = (page: Page, tasks: DownloadTask[]) => page.evaluate((tasks) => {
  const host = window as unknown as { __snapshot: { revision: number; tasks: unknown[] }; __VX_EMIT__: (event: string, payload: unknown) => void };
  host.__snapshot = { revision: host.__snapshot.revision + 1, tasks };
  host.__VX_EMIT__("launcher://tasks", host.__snapshot);
}, tasks);

test("the download panel glides as tasks come, finish and end", async ({ page }) => {
  await open(page, [task("a", "running")]);
  await page.locator(".vx-topbar__queue").click();
  const panel = { panel: ".vx-queue-popup .vx-launcher-popover" };
  await expect(page.locator('.vx-queue-popup [data-queue-task="a"]')).toBeVisible();
  await page.waitForTimeout(600);
  await settleWorld(page);

  const added = await heightsThrough(page, panel, 700, () => publish(page, [task("a", "running"), task("b", "running")]));
  expectGlide(added.panel, "a new task");
  await expect(page.locator(".vx-queue-popup [data-queue-task]")).toHaveCount(2);

  // One row closes while the finished one opens: the panel does not swell first.
  const finished = await heightsThrough(page, panel, 700, () => publish(page, [task("a", "completed"), task("b", "running")]));
  expectSteady(finished.panel, "a finished task", 24);
  await expect(page.locator(".vx-queue-popup [data-queue-task]")).toHaveCount(1);

  // The last one takes its group and the footer with it.
  const ended = await heightsThrough(page, panel, 700, () => publish(page, [task("a", "completed"), task("b", "completed")]));
  expectGlide(ended.panel, "the last task");
  await expect(page.locator(".vx-queue-popup .vx-queue-popup__footer")).toHaveCount(0);
});

test("the instance picker glides to what a search leaves and keeps its edge at the button", async ({ page }) => {
  await installLauncherFixture(page, { instanceCount: 6 });
  await hideWorld(page);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 20_000 });
  await page.locator("[data-home-picker]").first().click();
  const search = page.locator(".vx-instance-switcher__search input");
  await expect(search).toBeFocused();
  await page.waitForTimeout(600);
  await settleWorld(page);
  await page.evaluate(() => {
    const host = window as unknown as { __bottoms: number[] };
    host.__bottoms = [];
    const sample = () => {
      const panel = document.querySelector(".vx-instance-switcher-popup");
      if (panel) host.__bottoms.push(panel.getBoundingClientRect().bottom);
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
  const heights = await heightsThrough(page, { panel: ".vx-instance-switcher-popup .vx-launcher-popover" }, 700, () => search.fill("no such instance"));
  expectGlide(heights.panel, "the picker");
  const bottoms = await page.evaluate(() => (window as unknown as { __bottoms: number[] }).__bottoms);
  expect(Math.max(...bottoms) - Math.min(...bottoms), "the edge at the button stays put").toBeLessThan(1);
});

test("the download page's panels glide as tasks come, finish and fail", async ({ page }) => {
  const old = task("old", "completed");
  await open(page, [task("a", "running"), old]);
  await openLayerPage(page, "downloads");
  const panels = { active: ".vx-task-section--active", history: ".vx-task-section--history" };
  await expect(page.locator(`${panels.active} [data-task-id="a"]`)).toBeVisible();
  await page.waitForTimeout(900);
  await settleWorld(page);

  const added = await heightsThrough(page, panels, 700, () => publish(page, [task("a", "running"), task("b", "running"), old]));
  expectGlide(added.active, "the active panel with a new task");

  const finished = await heightsThrough(page, panels, 700, () => publish(page, [task("a", "completed"), task("b", "running"), old]));
  expectGlide(finished.active, "the active panel after a finished task");
  expectGlide(finished.history, "the history after a finished task");

  // The failure opens its own section between the two, which moves the history down with it.
  await page.evaluate(() => {
    const host = window as unknown as { __tops: number[]; __topsSampling: boolean };
    host.__tops = [];
    host.__topsSampling = true;
    const sample = () => {
      if (!host.__topsSampling) return;
      const active = document.querySelector(".vx-task-section--active"), history = document.querySelector(".vx-task-section--history");
      if (active && history) host.__tops.push(history.getBoundingClientRect().top - active.getBoundingClientRect().bottom);
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
  const failed = await heightsThrough(page, panels, 700, () => publish(page, [task("a", "completed"), task("b", "failed"), old]));
  expectGlide(failed.active, "the active panel without a task", 10);
  const tops = await page.evaluate(() => {
    const host = window as unknown as { __tops: number[]; __topsSampling: boolean };
    host.__topsSampling = false;
    return host.__tops;
  });
  expectGlide(tops, "the space the failure opens");

  const again = await heightsThrough(page, panels, 700, () => publish(page, [task("a", "completed"), task("b", "running"), old]));
  expectGlide(again.active, "the active panel with a task again", 10);

  const filtered = await heightsThrough(page, panels, 700, () => page.locator(".vx-downloads-history__heading").getByRole("button", { name: "失败" }).click());
  expectGlide(filtered.history, "the history after a filter");
});

test("the create dialog keeps the old side as it was while it leaves", async ({ page }) => {
  await installLauncherFixture(page);
  await hideWorld(page);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 20_000 });
  await page.keyboard.press("Control+2");
  await page.getByRole("button", { name: /创建实例/ }).first().click();
  const well = { well: ".vx-create-version-well" };
  await expect(page.locator(well.well)).toBeVisible();
  await page.waitForTimeout(600);
  await settleWorld(page);
  const { well: heights } = await heightsThrough(page, well, 500, () => page.locator(".vx-create-modes").getByRole("tab", { name: "导入整合包" }).click());
  await expect(page.locator(".vx-create-drop")).toBeVisible();
  const shown = heights.filter(value => value > 0).map(value => Math.round(value));
  expect(new Set(shown).size, `the version list keeps its height: ${shown.join(" ")}`).toBe(1);
});

test("the detected proxies open in the download settings", async ({ page }) => {
  await installLauncherFixture(page);
  await hideWorld(page);
  await page.addInitScript(() => {
    const host = window as unknown as { __answer?: () => void; __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> } };
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = (name, args) => name === "detect_local_proxies"
      ? new Promise(resolve => { host.__answer = () => resolve({ systemProxy: null, autoConfigUrl: null, candidates: [{ scheme: "http", host: "127.0.0.1", port: 8080, source: "localPort", label: "8080", url: "http://127.0.0.1:8080" }] }); })
      : original(name, args);
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 20_000 });
  await page.locator(".vx-floating-nav, nav").getByRole("button", { name: "设置", exact: true }).first().click();
  await page.locator(".vx-settings-page").getByRole("button", { name: "下载", exact: true }).first().click();
  await expect(page.locator(".vx-proxy-detected")).toBeVisible();
  await page.waitForTimeout(700);
  await settleWorld(page);
  const box = { box: ".vx-proxy-detected" };
  const found = await heightsThrough(page, box, 700, () => page.evaluate(() => (window as unknown as { __answer: () => void }).__answer()));
  await expect(page.locator(".vx-proxy-detected__row")).toHaveCount(1);
  expectGlide(found.box, "the list of proxies");
});
