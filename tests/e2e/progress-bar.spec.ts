// SPDX-License-Identifier: GPL-3.0-only
import { writeFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";
import type { DownloadTaskSnapshot } from "../../src/features/downloads/useDownloadTasks";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";
import { decodePng } from "./helpers/glass-pixel-probe.mjs";

// The done share against the empty groove beside it, in both themes: at rest in
// high contrast, and in full motion while the moving light is on it.
const BAR = '[data-task-id="task-long"] .vx-lattice-progress';

function contrast(first: readonly number[], second: readonly number[]) {
  const luminance = (rgb: readonly number[]) => rgb.map(value => {
    const s = value / 255; return s <= .04045 ? s / 12.92 : ((s + .055) / 1.055) ** 2.4;
  }).reduce((sum, value, index) => sum + value * [.2126, .7152, .0722][index], 0);
  const a = luminance(first), b = luminance(second);
  return (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
}

async function open(page: Page, theme: "dark" | "light") {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { theme, stress: true });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await openLayerPage(page, "downloads");
  await expect(page.locator('[data-page-stage="downloads"]')).toHaveCSS("opacity", "1");
  const bar = page.locator(BAR);
  await bar.scrollIntoViewIfNeeded();
  await expect(bar).toHaveAttribute("data-percent", "50");
  return bar;
}

async function sample(page: Page, path: string) {
  const box = (await page.locator(BAR).boundingBox())!;
  const image = decodePng(await page.screenshot({ path, scale: "css" }));
  const at = (share: number) => {
    const offset = (Math.floor(box.y + box.height / 2) * image.width + Math.floor(box.x + box.width * share)) * 4;
    return [...image.pixels.subarray(offset, offset + 3)] as number[];
  };
  const empty = at(.75);
  return [.04, .1, .2, .3, .4, .47].map(share => ({ share, fill: at(share), empty, ratio: contrast(at(share), empty) }));
}

const worst = (samples: { ratio: number }[]) => Math.min(...samples.map(item => item.ratio));

test("a bar in the queue popover rests while the window is in the background, and the top bar's once the queue is empty", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US", theme: "dark" });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  let revision = 10;
  const emit = (status: string) => page.evaluate(payload => {
    (window as unknown as { __VX_EMIT__: (event: string, payload: unknown) => void }).__VX_EMIT__("launcher://tasks", payload);
  }, { revision: ++revision, tasks: [{ id: "quiet-bar", kind: "install", target: "1.21.1", label: "Aurora", status, stage: "download",
    completed: 1, total: 2, bytesCompleted: 512, bytesTotal: 1024, message: "",
    createdAt: "2026-12-05T00:00:00Z", updatedAt: "2026-12-05T00:00:00Z" }] });
  // What still moves on a bar: an endless animation that is not paused.
  const moving = (selector: string) => page.locator(selector).evaluateAll(bars => bars.flatMap(bar =>
    bar.getAnimations({ subtree: true }).filter(animation => animation.playState === "running"
      && animation.effect!.getComputedTiming().iterations === Infinity)).length);

  await emit("running");
  const topBar = ".vx-topbar__progress .vx-lattice-progress", popover = ".vx-queue-popup .vx-lattice-progress";
  await page.locator("[data-layer=downloads]").click();
  await expect(page.locator(popover).first()).toBeVisible();
  await expect.poll(() => moving(popover)).toBeGreaterThan(0);
  await expect.poll(() => moving(topBar)).toBeGreaterThan(0);

  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(page.locator(".vx-app-body")).toHaveAttribute("data-quiet-mode", "unfocused");
  await expect.poll(() => moving(popover)).toBe(0);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(() => moving(popover)).toBeGreaterThan(0);

  await emit("completed");
  await expect(page.locator(".vx-topbar__progress")).toHaveAttribute("data-visible", "false");
  await expect.poll(() => moving(topBar)).toBe(0);
});

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: high contrast keeps the done share apart from the groove in every state`, async ({ page }, info) => {
    await page.emulateMedia({ contrast: "more" });
    const bar = await open(page, theme);
    await expect(page.locator("html")).toHaveAttribute("data-high-contrast", "true");
    const results: Record<string, unknown> = {};
    for (const status of ["active", "paused", "error"]) {
      await bar.evaluate((element, value) => { (element as HTMLElement).dataset.status = value; }, status);
      await bar.evaluate(element => Promise.all(element.getAnimations({ subtree: true }).map(animation => animation.finished)));
      const samples = await sample(page, info.outputPath(`high-contrast-${theme}-${status}.png`));
      results[status] = samples;
      expect.soft(worst(samples), status).toBeGreaterThanOrEqual(3);
    }
    await writeFile(info.outputPath("contrast.json"), JSON.stringify(results, null, 2));
  });

  test(`${theme}: incoming dots light the leading edge without hiding the done share`, async ({ page }, info) => {
    const bar = await open(page, theme);
    const dots = page.locator('[data-task-id="task-long"] .vx-lattice-progress__dots');
    await expect(dots).toHaveAttribute("data-visible", "true");
    // The merge effect follows measured traffic. A lone static snapshot has
    // no byte delta and leaves the field idle even on a running task.
    await expect(bar).toHaveAttribute("data-merge", "true");
    await page.evaluate(async () => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: { invoke(name: string): Promise<DownloadTaskSnapshot> };
        __VX_EMIT__(event: string, snapshot: DownloadTaskSnapshot): void;
      };
      const { revision, tasks } = await host.__TAURI_INTERNALS__.invoke("list_download_tasks");
      const task = tasks.find(task => task.id === "task-long")!;
      task.networkBytes = (task.networkBytes ?? 0) + 4 * 1024 * 1024;
      task.updatedAt = new Date(Date.parse(task.updatedAt) + 1000).toISOString();
      host.__VX_EMIT__("launcher://tasks", { revision: revision + 1, tasks });
    });
    const painted = () => dots.evaluate(element => {
      const canvas = element as HTMLCanvasElement;
      const { data } = canvas.getContext("2d")!.getImageData(0, 0, canvas.width, canvas.height);
      let count = 0;
      for (let index = 3; index < data.length; index += 4) if (data[index] > 0) count += 1;
      return count;
    });
    await expect.poll(painted).toBeGreaterThan(20);

    await dots.evaluate(element => (element as HTMLElement).style.setProperty("visibility", "hidden", "important"));
    // Each arrival lights the tip. Sample six live frames with a lit tip.
    // A screenshot that disables animations would force the fill to 100%.
    const tip = bar.locator(".vx-lattice-progress__tip");
    const results = [];
    for (let frame = 0; frame < 6; frame++) {
      await expect.poll(() => tip.evaluate(element => Number(getComputedStyle(element).opacity))).toBeGreaterThan(0);
      results.push({ frame, samples: await sample(page, info.outputPath(`merge-${theme}-${frame}.png`)) });
    }
    await writeFile(info.outputPath("contrast.json"), JSON.stringify(results, null, 2));
    expect(Math.min(...results.map(item => worst(item.samples)))).toBeGreaterThanOrEqual(3);
  });
}
