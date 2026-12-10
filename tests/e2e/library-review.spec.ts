// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";

test.use({ viewport: { width: 1280, height: 720 }, channel: "chromium",
  launchOptions: { args: ["--enable-automation", "--use-angle=d3d11"], ignoreDefaultArgs: ["--enable-unsafe-swiftshader"] } });

test.afterEach(async ({ page, browser }, info) => {
  const session = await browser.newBrowserCDPSession();
  const commandLine = await session.send("Browser.getBrowserCommandLine");
  await session.detach();
  const renderer = await page.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>(".world-scene__canvas");
    const gl = canvas?.getContext("webgl2");
    const extension = gl?.getExtension("WEBGL_debug_renderer_info");
    return extension ? String(gl!.getParameter(extension.UNMASKED_RENDERER_WEBGL)) : null;
  }).catch(() => null);
  await writeFile(info.outputPath("browser-runtime.json"), JSON.stringify({ renderer, version: browser.version(),
    channel: "chromium", actualArguments: commandLine.arguments }, null, 2));
});

async function prepareLibrary(page: Page, mode: "full" | "lite" | "reduced" = "full") {
  if (mode === "reduced") await page.emulateMedia({ reducedMotion: "reduce" });
  await installLauncherFixture(page, { effects: mode === "lite" ? "lite" : "full", instanceCount: 2 });
  await page.addInitScript(() => {
    const host = window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> } };
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (name, args) => name === "list_loader_versions"
      ? [{ id: "0.16.9", stable: true, recommended: true }, { id: "0.16.8", stable: true, recommended: false }]
      : original(name, args);
  });
  await page.goto("/");
  await expect(page.locator(".vx-home")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
}

async function openCreate(page: Page) {
  await page.locator(".vx-page-header__actions").getByRole("button", { name: "创建实例", exact: true }).click();
  const dialog = page.locator(".vx-create-dialog[open]");
  await expect(dialog).toHaveCSS("opacity", "1");
  return dialog;
}

type LoaderFrame = { at: number; height: number; dialogHeight: number; expanded: boolean; inert: boolean;
  disabled: boolean; transitionMs: number | null };

async function sampleLoaderClick(page: Page, name: "Fabric" | "原版") {
  await page.evaluate(() => {
    const host = window as unknown as { __loaderFrames: Promise<LoaderFrame[]> };
    host.__loaderFrames = new Promise(resolve => {
      document.addEventListener("click", () => {
        const start = performance.now(), rows: LoaderFrame[] = [];
        const sample = () => {
          const slot = document.querySelector<HTMLElement>(".vx-create-dialog[open] .vx-create-loader-slot")!;
          const choice = slot.querySelector<HTMLButtonElement>('[role="combobox"]')!;
          const animation = slot.getAnimations().find(item => item instanceof CSSTransition);
          const duration = animation?.effect?.getTiming().duration;
          rows.push({ at: performance.now() - start, height: slot.getBoundingClientRect().height,
            dialogHeight: slot.closest("dialog")!.getBoundingClientRect().height,
            expanded: slot.dataset.expanded === "true", inert: slot.inert, disabled: choice.disabled,
            transitionMs: typeof duration === "number" ? duration : null });
        };
        sample();
        const frame = () => { sample(); if (performance.now() - start < 330) requestAnimationFrame(frame); else resolve(rows); };
        requestAnimationFrame(frame);
      }, { once: true, capture: true });
    });
  });
  await page.locator(".vx-create-dialog[open]").getByRole("radio", { name, exact: true }).click();
  return page.evaluate(() => (window as unknown as { __loaderFrames: Promise<LoaderFrame[]> }).__loaderFrames);
}

test("review D3: create tabs use the smaller natural minimum and loader height animates both ways", async ({ page }, info) => {
  await prepareLibrary(page);
  const dialog = await openCreate(page);
  const panel = dialog.locator(".vx-create-column--right"), slot = dialog.locator(".vx-create-loader-slot");
  const choice = slot.locator('[role="combobox"]');
  // Beta.5 polish: the right column is its own scroll box inside the fixed
  // 800 x 640 body (no fixed floor; it never grows past the body and clips).
  await expect(panel).toHaveCSS("min-block-size", "0px");
  expect((await panel.boundingBox())!.height).toBeLessThanOrEqual((await dialog.locator(".vx-dialog__body").boundingBox())!.height + 1);
  expect((await slot.boundingBox())!.height).toBe(0);
  await expect(choice).toBeDisabled();
  await expect(slot).toHaveAttribute("inert", "");
  await expect(slot).toHaveAttribute("aria-hidden", "true");
  const vanilla = await dialog.boundingBox();
  await page.screenshot({ path: info.outputPath("create-vanilla.png") });
  await dialog.getByRole("tab").nth(1).click();
  const imported = await dialog.boundingBox();
  // Beta.5 fixes the dialog at 800 x 640 in both modes: the tab swaps the right
  // column's content and the shell does not resize.
  expect(Math.abs(imported!.height - vanilla!.height)).toBeLessThanOrEqual(1);
  expect(Math.abs(imported!.y - vanilla!.y)).toBeLessThanOrEqual(1);
  await expect(dialog.locator(".vx-create-drop")).toBeVisible();
  await expect(panel.locator('[role="listbox"]')).toHaveCount(0);
  await page.screenshot({ path: info.outputPath("create-import.png") });
  await dialog.getByRole("tab").first().click();
  const expanding = await sampleLoaderClick(page, "Fabric");
  const expanded = await dialog.boundingBox(), expandedHeight = expanding.at(-1)!.height;
  expect(expandedHeight).toBeGreaterThan(60);
  expect(expanding.filter(row => row.height > 1 && row.height < expandedHeight - 1).length).toBeGreaterThan(1);
  expect(expanding.some(row => row.transitionMs === 180)).toBe(true);
  await expect(choice).toBeEnabled();
  await expect(choice).toContainText("0.16.9");
  await page.screenshot({ path: info.outputPath("create-fabric.png") });
  await choice.click();
  await expect(page.getByRole("listbox", { name: "加载器版本", exact: true })).toBeVisible();
  // In the fixed 640 px dialog the version list opens upward over the loader
  // choices; close it first, as a user would, before switching back to vanilla.
  await page.keyboard.press("Escape");
  await expect(page.getByRole("listbox", { name: "加载器版本", exact: true })).toBeHidden();
  const collapsing = await sampleLoaderClick(page, "原版");
  await writeFile(info.outputPath("create-geometry.json"), JSON.stringify({ vanilla, imported, expanded, expanding, collapsing }, null, 2));
  expect(collapsing[0].height).toBe(expandedHeight);
  expect(collapsing.at(-1)!.height).toBe(0);
  expect(collapsing.filter(row => row.height > 1 && row.height < expandedHeight - 1).length).toBeGreaterThan(1);
  expect(collapsing.some(row => row.transitionMs === 180)).toBe(true);
  expect(collapsing.filter(row => !row.expanded).every(row => row.disabled && row.inert)).toBe(true);
  await expect(choice).toContainText("0.16.9");
  await expect(choice).toBeDisabled();
  await expect(page.locator(".vx-listbox-popover:popover-open")).toHaveCount(0);
  await dialog.getByRole("radio", { name: "OptiFine", exact: true }).focus();
  await page.keyboard.press("Tab");
  // The collapsed loader version field is disabled and skipped; the footer's
  // Cancel is the next control in the dialog's tab order.
  const cancel = dialog.locator(".vx-dialog__footer").getByRole("button").first();
  await expect(cancel).toBeFocused();
  await choice.evaluate(element => (element as HTMLElement).focus());
  await expect(cancel).toBeFocused();
  await page.screenshot({ path: info.outputPath("create-collapsed.png") });

  await sampleLoaderClick(page, "Fabric");
  await choice.click();
  await expect(page.locator(".vx-listbox-popover:popover-open")).toHaveCount(1);
  // A native dialog cancel can arrive while its portalled menu is still open.
  const formId = await dialog.locator("form").getAttribute("id");
  const owner = page.locator(".vx-create-dialog").filter({ has: page.locator(`form[id="${formId}"]`) });
  await dialog.evaluate(element => element.dispatchEvent(new Event("cancel", { cancelable: true })));
  const closedChoice = owner.locator('[id$="-create-loader-version"]');
  await expect(closedChoice).toBeDisabled();
  await expect(owner.locator(".vx-create-loader-slot")).toHaveAttribute("inert", "");
  await expect(page.locator(".vx-listbox-popover:popover-open")).toHaveCount(0);
  await expect(owner).not.toBeVisible();
  await page.screenshot({ path: info.outputPath("create-closed-no-popup.png") });
});

for (const mode of ["lite", "reduced"] as const) test(`review D3: ${mode} changes loader height immediately`, async ({ page }, info) => {
  await prepareLibrary(page, mode);
  await openCreate(page);
  const expanding = await sampleLoaderClick(page, "Fabric");
  const collapsing = await sampleLoaderClick(page, "原版");
  await writeFile(info.outputPath("loader-immediate.json"), JSON.stringify({ expanding, collapsing }, null, 2));
  const expandedHeight = expanding.at(-1)!.height;
  expect(expandedHeight).toBeGreaterThan(60);
  expect(collapsing.at(-1)!.height).toBe(0);
  expect(expanding.filter(row => row.expanded).every(row => row.height === expandedHeight && row.transitionMs === null)).toBe(true);
  expect(collapsing.filter(row => !row.expanded).every(row => row.height === 0 && row.transitionMs === null && row.inert && row.disabled)).toBe(true);
  await page.screenshot({ path: info.outputPath(`create-${mode}-collapsed.png`) });
});

for (const width of [1280, 1050]) test(`library toolbar, rail and grid keep their measured roles at ${width}px`, async ({ page }, info) => {
  await page.setViewportSize({ width, height: 720 });
  await prepareLibrary(page);
  const measured = await page.locator(".vx-library-page").evaluate(root => {
    const read = (element: Element) => { const bounds = element.getBoundingClientRect(), style = getComputedStyle(element);
      return { className: String(element.className), text: element.textContent, x: bounds.x, right: bounds.right,
        width: bounds.width, height: bounds.height, radius: style.borderRadius, padding: style.padding }; };
    const grid = root.querySelector(".vx-instance-sheet")!;
    return {
      rail: read(root.querySelector(".vx-library-rail")!),
      toolbar: [...root.querySelectorAll(".vx-library-toolbar .vx-search-field, .vx-library-toolbar .vx-select__surface, .vx-library-toolbar .vx-library-view, .vx-library-toolbar .vx-button")].map(read),
      inner: [...root.querySelectorAll(".vx-library-view > button")].map(read),
      grid: { columns: getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean).length,
        cards: [...root.querySelectorAll(".vx-instance-card")].slice(0, 3).map(read) },
    };
  });
  await writeFile(info.outputPath("library-geometry.json"), JSON.stringify(measured, null, 2));
  expect(Math.abs(measured.rail.width - 248)).toBeLessThanOrEqual(1);
  // 3.2 line 241: Search, two selects and the segmented view share the 38 px
  // control height.
  for (const control of measured.toolbar.filter(control => !control.className.includes("vx-button--icon"))) {
    expect(control.height, control.className).toBe(38);
  }
  const toolbarButtons = measured.toolbar.filter(control => control.className.includes("vx-button"));
  for (const control of toolbarButtons) {
    expect(control.radius, control.className).toBe("999px");
  }
  expect(measured.grid.columns).toBe(width <= 1179 ? 2 : 3);
  expect(measured.grid.cards.every(card => Math.abs(card.height - 172) <= 2)).toBe(true);
  expect(measured.grid.cards.every(card => card.radius === "12px")).toBe(true);
  // 3.2 line 247 / Appendix B line 876: 2 × 357 at 1050 and the 1440 3 × 304
  // geometry (1280 keeps the same 304 column once the page is clamped to 1280).
  expect(measured.grid.cards.every(card => Math.abs(card.width - (width <= 1179 ? 357 : 304)) <= 1)).toBe(true);
  expect(measured.inner).toHaveLength(2);
  await page.screenshot({ path: info.outputPath(`library-layout-${width}.png`) });
});
