// SPDX-License-Identifier: GPL-3.0-only
import { chromium, expect, test, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";

const nativeTest = test.extend({
  context: async ({ baseURL }, use) => {
    const browser = await chromium.launch({ channel: "chromium", args: ["--use-angle=d3d11"] });
    const context = await browser.newContext({ baseURL, deviceScaleFactor: 1 });
    try { await use(context); } finally { await context.close(); await browser.close(); }
  },
});

nativeTest.afterEach(async ({ page }, info) => {
  const runtime = await page.evaluate(() => {
    const gl = document.querySelector<HTMLCanvasElement>(".world-scene canvas")!.getContext("webgl2")!;
    const debug = gl.getExtension("WEBGL_debug_renderer_info")!;
    return { renderer: String(gl.getParameter(debug.UNMASKED_RENDERER_WEBGL)), dpr: devicePixelRatio,
      viewport: { width: innerWidth, height: innerHeight }, theme: document.documentElement.dataset.theme };
  });
  await writeFile(info.outputPath("runtime.json"), JSON.stringify(runtime, null, 2));
  expect(runtime.renderer).toMatch(/D3D11|Direct3D11/);
  expect(runtime.renderer).not.toMatch(/swiftshader|llvmpipe|software|basic render/i);
  expect(runtime.dpr).toBe(1);
});

async function prepare(page: Page, language: "zh-CN" | "en-US") {
  await installLauncherFixture(page, { theme: "dark", stress: true });
  // Keep all 200 task records intact; only select the requested UI language.
  await page.addInitScript(language => {
    type Api = { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> };
    const host = window as unknown as { __TAURI_INTERNALS__?: Api };
    const wrapped = new WeakSet<Api>();
    const attach = (api: Api) => {
      if (wrapped.has(api)) return; wrapped.add(api);
      const original = api.invoke;
      api.invoke = async (name, args) => {
        const data = await original(name, args);
        return name === "bootstrap" ? { ...data as object, config: { ...(data as { config: object }).config, language } } : data;
      };
    };
    let api = host.__TAURI_INTERNALS__;
    Object.defineProperty(host, "__TAURI_INTERNALS__", { configurable: true, get: () => api,
      set(value: Api) { api = value; attach(value); } });
    if (api) attach(api);
  }, language);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await openLayerPage(page, "downloads");
  await expect(page.locator('[data-page-stage="downloads"]')).toHaveCSS("opacity", "1");
}

function historyRowGeometry(element: Element) {
  const rectangle = (target: Element) => {
    const rect = target.getBoundingClientRect();
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height,
      top: rect.top, right: rect.right, bottom: rect.bottom, left: rect.left };
  };
  const columns = [".vx-task-row__name", ".vx-task-row__kind", ".vx-task-row__size",
    ".vx-task-row__finished", ".vx-task-row__status", ".vx-task-row__actions"];
  const style = getComputedStyle(element);
  return { id: element.getAttribute("data-task-id"), status: element.getAttribute("data-status"),
    layout: { columns: style.gridTemplateColumns, containment: style.contain,
      contentVisibility: style.contentVisibility },
    row: rectangle(element), columns: columns.map(selector => {
      const target = element.querySelector<HTMLElement>(`:scope > ${selector}`)!;
      return { selector, display: getComputedStyle(target).display, text: target.textContent, ...rectangle(target) };
    }) };
}

for (const language of ["zh-CN", "en-US"] as const) for (const width of [1050, 1440, 1920]) {
  nativeTest(`R2-18 ${language} ${width}: history rows share every column and the 44/48 px line`, async ({ page }, info) => {
    nativeTest.setTimeout(90000);
    await page.setViewportSize({ width, height: width === 1050 ? 720 : width === 1440 ? 930 : 1080 });
    await prepare(page, language);
    const rows = page.locator(".vx-task-section--history .vx-task-row--history");
    await expect(rows).toHaveCount(30);
    await expect(rows.filter({ has: page.locator('[data-status="failed"]') })).toHaveCount(1);
    const geometry: ReturnType<typeof historyRowGeometry>[] = [];
    for (let index = 0; index < 30; index++) {
      const row = rows.nth(index);
      await row.scrollIntoViewIfNeeded();
      geometry.push(await row.evaluate(historyRowGeometry));
    }
    await page.locator(".vx-app-main").evaluate(element => element.scrollTo({ top: 0, behavior: "instant" }));
    await page.screenshot({ path: info.outputPath("downloads-200-columns.png"), scale: "css" });
    const expectedHeight = width === 1050 ? 48 : 44;
    const finishedVisible = width !== 1050;
    // LAYOUT-beta5 §3.6, line 333: "size 96 right, finished 140 right". Those
    // two columns share a right edge between rows; the other columns share a
    // left edge. The old assertion compared only x, which right-aligned cells
    // cannot satisfy when their text width changes ("—" vs "77.2 MiB", and the
    // failed row's date).
    const rightAligned = new Set([".vx-task-row__size", ".vx-task-row__finished"]);
    // LAYOUT-beta5 §3.6, line 333: name flex, kind 120, size 96, finished 140,
    // status 96, more 32; the finished track is removed at 1050.
    const expectedTracks = ["120px", "96px", ...(finishedVisible ? ["140px"] : []), "96px", "32px"];
    const deltas = Array.from({ length: finishedVisible ? 6 : 5 }, (_, column) => {
      const cells = geometry.map(row => row.columns.filter(entry => entry.display !== "none")[column]);
      const positions = cells.map(cell => rightAligned.has(cell.selector) ? cell.right : cell.left);
      return { column, selector: cells[0].selector,
        alignment: rightAligned.has(cells[0].selector) ? "right" : "left",
        minimum: Math.min(...positions), maximum: Math.max(...positions),
        delta: Math.max(...positions) - Math.min(...positions) };
    });
    await writeFile(info.outputPath("history-columns.json"), JSON.stringify({ language, width, expectedHeight, geometry, deltas }, null, 2));
    expect(new Set(geometry.map(row => row.status))).toEqual(new Set(["failed", "completed"]));
    for (const measured of geometry) {
      expect(measured.row.height, `${measured.id} keeps the ${expectedHeight} px table line`).toBe(expectedHeight);
      expect(measured.layout.columns.split(" ").slice(1), `${measured.id} keeps the spec column widths`)
        .toEqual(expectedTracks);
      const visible = measured.columns.filter(column => column.display !== "none");
      expect(visible, `${measured.id} shows five columns at 1050 and six above it`).toHaveLength(finishedVisible ? 6 : 5);
      for (const [index, column] of visible.entries()) {
        const label = `${measured.id} ${column.selector}`;
        expect(column.width, `${label} reserves its column even without an action`).toBeGreaterThan(0);
        expect(column.left, `${label} inside row left edge`).toBeGreaterThanOrEqual(measured.row.left - .5);
        expect(column.right, `${label} inside row right edge`).toBeLessThanOrEqual(measured.row.right + .5);
        expect(column.top, `${label} inside row top edge`).toBeGreaterThanOrEqual(measured.row.top - .5);
        expect(column.bottom, `${label} inside row bottom edge`).toBeLessThanOrEqual(measured.row.bottom + .5);
        expect(Math.abs((column.top + column.bottom) / 2 - (measured.row.top + measured.row.bottom) / 2),
          `${label} centered in the same horizontal row`).toBeLessThanOrEqual(1);
        if (index) expect(column.left, `${label} follows the previous column without overlap`)
          .toBeGreaterThanOrEqual(visible[index - 1].right - .5);
      }
      if (!finishedVisible) {
        expect(measured.columns.find(column => column.selector === ".vx-task-row__finished")?.display, "finished date hides at 1050")
          .toBe("none");
      }
    }
    for (const column of deltas)
      expect(column.delta, `${column.selector} must align on its ${column.alignment} edge between all 30 rows`)
        .toBeLessThanOrEqual(.5);
  });
}
