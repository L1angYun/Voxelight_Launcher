import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { writeFile } from "node:fs/promises";

test.use({ viewport: { width: 1280, height: 720 }, channel: "chromium", launchOptions: { args: ["--enable-automation", "--use-angle=d3d11"], ignoreDefaultArgs: ["--enable-unsafe-swiftshader"] } });

test.afterEach(async ({ page, browser }, info) => {
  const session = await browser.newBrowserCDPSession();
  const commandLine = await session.send("Browser.getBrowserCommandLine");
  await session.detach();
  const renderer = await page.evaluate(() => {
    for (const canvas of document.querySelectorAll("canvas")) {
      const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
      if (!gl) continue;
      const debug = gl.getExtension("WEBGL_debug_renderer_info");
      if (debug) return String(gl.getParameter(debug.UNMASKED_RENDERER_WEBGL));
    }
    return "No WebGL context";
  }).catch(() => "Page unavailable");
  await writeFile(info.outputPath("browser-runtime.json"), JSON.stringify({ renderer, version: browser.version(), channel: "chromium", actualArguments: commandLine.arguments }, null, 2));
});

const project = {
  project_id: "fixture-pack", slug: "fixture-pack", title: "Fixture pack", description: "A complete drawer snapshot",
  icon_url: null, downloads: 1200, author: "Fixture author", project_type: "modpack", versions: ["1.21.1"],
};

async function prepare(page: Page, options: { bootstrapFailure?: boolean; noAccount?: boolean } = {}) {
  await installLauncherFixture(page, { noAccount: options.noAccount, effects: "full", instanceCount: 2, modrinthSearch: { hits: [project], totalHits: 1 } });
  await page.addInitScript(({ project, bootstrapFailure }) => {
    const fixtureWindow = window as unknown as {
      __frontendCompletion: { bootstrapFailure: boolean };
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    };
    fixtureWindow.__frontendCompletion = { bootstrapFailure: Boolean(bootstrapFailure) };
    const original = fixtureWindow.__TAURI_INTERNALS__.invoke;
    fixtureWindow.__TAURI_INTERNALS__.invoke = async (name, args) => {
      if (name === "bootstrap" && fixtureWindow.__frontendCompletion.bootstrapFailure) throw { code: "internal.unexpected" };
      if (name === "get_modrinth_project_details") return {
        project,
        versions: [{ id: "v1", name: "Fixture release", versionNumber: "1.0", datePublished: "2026-01-01", gameVersions: ["1.21.1"], loaders: ["fabric"], compatible: true }],
        dependencies: [{ projectId: "dep", kind: "unknown", name: "Fixture dependency" }],
      };
      if (name === "list_modpack_versions") return [{ id: "pack-v1", name: "Pack release", versionNumber: "1.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01" }];
      if (name === "install_modrinth_modpack") throw { code: "internal.unexpected" };
      if (name === "list_loader_versions") return [{ id: "0.16.9", stable: true, recommended: true }];
      return original(name, args);
    };
  }, { project, bootstrapFailure: options.bootstrapFailure });
  await page.goto("/?next-ui");
  await expect(page.locator(".vx-home")).toBeVisible();
}

async function navigate(page: Page, destination: string) {
  await page.locator(`.vx-floating-nav button[data-page="${destination}"]`).click();
  await expect(page.locator(`[data-page-stage="${destination}"]`)).toBeVisible();
  await expect(page.locator(`[data-page-stage="${destination}"]`)).toHaveCSS("opacity", "1");
  await expect.poll(() => page.locator(`[data-page-stage="${destination}"]`).evaluate((element) => {
    const transform = getComputedStyle(element).transform;
    return transform === "none" || new DOMMatrixReadOnly(transform).isIdentity;
  })).toBe(true);
}

async function sampleDialog(page: Page, selector: string, duration = 400) {
  return page.evaluate(async ({ selector, duration }) => {
    const frames: { opacity: number; open: boolean; display: string; text: string }[] = [];
    await new Promise<void>((resolve) => {
      let start: number;
      function tick() {
        const dialog = document.querySelector<HTMLDialogElement>(selector);
        if (dialog) {
          const style = getComputedStyle(dialog);
          frames.push({ opacity: Number(style.opacity), open: dialog.open, display: style.display, text: dialog.textContent ?? "" });
        }
        if (performance.now() - start < duration) requestAnimationFrame(tick); else resolve();
      }
      document.addEventListener("click", () => { start = performance.now(); requestAnimationFrame(tick); }, { once: true, capture: true });
    });
    return frames;
  }, { selector, duration });
}

test("completion: bootstrap failure keeps the app usable and retry restores its data", async ({ page }) => {
  await prepare(page, { bootstrapFailure: true });
  await expect(page.locator(".vx-bootstrap-error")).toBeVisible();
  await page.evaluate(() => { (window as unknown as { __frontendCompletion: { bootstrapFailure: boolean } }).__frontendCompletion.bootstrapFailure = false; });
  await page.locator(".vx-bootstrap-error").getByRole("button").click();
  await expect(page.locator(".vx-bootstrap-error")).toHaveCount(0);
  await navigate(page, "library");
  await expect(page.locator("article[data-instance-id]")).toHaveCount(2);
});

test("completion: scrolled content stays below the floating navigation at minimum size", async ({ page }, info) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { instanceCount: 30 });
  await page.goto("/");
  await navigate(page, "library");
  const main = page.locator("#main-content");
  await main.evaluate(element => { element.scrollTop = element.scrollHeight / 2; });
  expect(await main.evaluate(element => element.scrollTop)).toBeGreaterThan(100);
  const viewport = await main.boundingBox();
  const navigation = await page.locator(".vx-window-chrome__bar").boundingBox();
  expect(viewport!.y).toBeGreaterThanOrEqual(navigation!.y + navigation!.height);
  await page.screenshot({ path: info.outputPath("scrolled-library-below-navigation.png") });
  await page.locator("article[data-instance-id] .vx-instance-card__select").last().click();
  await expect(page.locator(".vx-detail-header h1")).toBeFocused();
  const heading = await page.locator(".vx-detail-header h1").boundingBox();
  expect(heading!.y).toBeGreaterThanOrEqual(navigation!.y + navigation!.height);
});

test("completion: the first home intro frame leaves navigation visible and reveals launch by completion", async ({ page }, info) => {
  await page.addInitScript(() => {
    const probe = window as unknown as { __firstHomeVisibility?: { navigation: boolean[]; layers: boolean[]; stageOpacity?: string; stage?: string } };
    const observer = new MutationObserver(() => {
      if (probe.__firstHomeVisibility || document.documentElement?.dataset.worldIntro !== "on") return;
      const navigation = [...document.querySelectorAll<HTMLElement>(".vx-floating-nav button[data-page]")];
      // L-01 keeps five destinations and moves Downloads and Players to layer chips.
      const layers = [...document.querySelectorAll<HTMLElement>(".vx-window-chrome [data-layer]")];
      if (navigation.length < 5 || layers.length < 2) return;
      const stage = document.querySelector('[data-page-stage="home"]');
      probe.__firstHomeVisibility = {
        navigation: navigation.map((item) => item.checkVisibility({ opacityProperty: true, visibilityProperty: true })),
        layers: layers.map((item) => item.checkVisibility({ opacityProperty: true, visibilityProperty: true })),
        stageOpacity: stage ? getComputedStyle(stage).opacity : undefined,
        stage: document.documentElement?.dataset.worldIntroStage,
      };
      observer.disconnect();
    });
    observer.observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-world-intro", "data-world-intro-stage", "style", "class"] });
  });
  await prepare(page);
  await expect.poll(() => page.evaluate(() => (window as unknown as { __firstHomeVisibility?: unknown }).__firstHomeVisibility)).toBeTruthy();
  const measured = await page.evaluate(() => (window as unknown as { __firstHomeVisibility: { navigation: boolean[]; layers: boolean[]; stageOpacity?: string; stage?: string } }).__firstHomeVisibility);
  await writeFile(info.outputPath("first-home-visibility.json"), JSON.stringify(measured, null, 2));
  expect(measured.navigation, "the five destination buttons are on the first intro frame").toHaveLength(5);
  expect(measured.layers, "the Downloads and Players layer chips are on the first intro frame").toHaveLength(2);
  expect(measured.navigation.every(Boolean)).toBe(true);
  expect(measured.layers.every(Boolean)).toBe(true);
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await expect(page.locator("button[data-launch-primary]")).toBeVisible();
});

test("completion: library launch failure has one global toast that follows a native dialog", async ({ page }) => {
  await prepare(page, { noAccount: true });
  await navigate(page, "library");
  await page.locator("article[data-instance-id] [data-launch]").first().click();
  await expect(page.locator(".vx-toast[role=alert]")).toHaveCount(1);
  await page.locator(".vx-library-commandbar__actions").getByRole("button", { name: "创建实例", exact: true }).click();
  await expect(page.locator("dialog[open] .vx-toast[role=alert]")).toHaveCount(1);
  await page.locator("dialog[open] [data-dialog-close]").click();
  await expect(page.locator(".vx-toast-root .vx-toast[role=alert]")).toHaveCount(1);
});

test("completion: shared selection slides within the library view toggle", async ({ page }, info) => {
  await prepare(page);
  await navigate(page, "library");
  const view = page.locator(".vx-library-view");
  const source = await view.locator("[data-selection-mark]").boundingBox();
  const viewport = await view.boundingBox();
  expect(source).not.toBeNull();
  expect(viewport).not.toBeNull();
  const sampled = page.evaluate(async () => {
    const frames: { x: number; y: number }[] = [];
    await new Promise<void>((resolve) => {
      let start: number;
      function tick() {
        const mark = document.querySelector(".vx-library-view [data-selection-mark]");
        if (mark) {
          const bounds = mark.getBoundingClientRect();
          frames.push({ x: bounds.x, y: bounds.y });
        }
        if (performance.now() - start < 650) requestAnimationFrame(tick); else resolve();
      }
      document.addEventListener("click", () => { start = performance.now(); requestAnimationFrame(tick); }, { once: true, capture: true });
    });
    return frames;
  });
  await view.getByRole("button", { name: "列表视图", exact: true }).click();
  const frames = await sampled;
  const destination = await view.locator("[data-selection-mark]").boundingBox();
  const low = Math.min(source!.x, destination!.x), high = Math.max(source!.x, destination!.x);
  await info.attach("selection-geometry", { body: JSON.stringify({ source, viewport, destination, frames }), contentType: "application/json" });
  await writeFile(info.outputPath("selection-geometry.json"), JSON.stringify({ source, viewport, destination, frames }, null, 2));
  await expect(view.getByRole("button", { name: "列表视图", exact: true })).toHaveAttribute("aria-pressed", "true");
  expect(high - low).toBeGreaterThan(20);
  expect(frames.filter((frame) => frame.x > low + 1 && frame.x < high - 1).length).toBeGreaterThan(1);
  // The shared mark crosses grid/list without leaving its own segmented control.
  expect(frames.every((frame) => frame.x >= viewport!.x && frame.x <= viewport!.x + viewport!.width)).toBe(true);
  expect(frames.every((frame) => Math.abs(frame.y - source!.y) < 1)).toBe(true);
});

for (const width of [1280, 1050]) {
test(`completion: create tabs preserve native focus order, compact height and overlay intermediates at ${width}px`, async ({ page }, info) => {
  await page.setViewportSize({ width, height: 720 });
  await prepare(page);
  await navigate(page, "library");
  const opening = sampleDialog(page, ".vx-create-dialog");
  await page.locator(".vx-library-commandbar__actions").getByRole("button", { name: "创建实例", exact: true }).click();
  const frames = await opening;
  await info.attach("dialog-enter", { body: JSON.stringify(frames), contentType: "application/json" });
  await writeFile(info.outputPath("dialog-enter.json"), JSON.stringify(frames, null, 2));
  expect(frames.some((frame) => frame.open && frame.opacity > 0 && frame.opacity < 1)).toBe(true);
  const dialog = page.locator(".vx-create-dialog[open]");
  const before = await dialog.boundingBox();
  expect(before!.y).toBeGreaterThanOrEqual(24);
  expect(before!.y + before!.height).toBeLessThanOrEqual(696);
  const tabs = dialog.getByRole("tab");
  await tabs.first().focus();
  await page.keyboard.press("Tab");
  // The mode switch sits in the header row, so Tab from the active mode tab
  // reaches the close button before the body.
  await expect(dialog.locator(".vx-dialog__header [data-dialog-close]")).toBeFocused();
  await tabs.first().focus();
  await page.keyboard.press("ArrowRight");
  await expect(tabs.nth(1)).toBeFocused();
  await expect(tabs.nth(1)).toHaveAttribute("aria-selected", "true");
  const imported = await dialog.boundingBox();
  // The beta.5 dialog keeps its 800 × 640 shell across modes; the tab swaps the
  // columns' content instead of shrinking the dialog.
  expect(Math.abs(imported!.height - before!.height)).toBeLessThanOrEqual(1);
  expect(Math.abs(imported!.y - before!.y)).toBeLessThanOrEqual(1);
  await expect(dialog.locator(".vx-create-drop")).toBeVisible();
  await page.keyboard.press("Home");
  await dialog.getByRole("radio", { name: "Fabric", exact: true }).click();
  const loaderVersion = dialog.getByRole("combobox", { name: "加载器版本", exact: true });
  await expect(loaderVersion).toBeEnabled();
  // The loader's fields sit in the side column beside the version list, whole
  // and in view without scrolling, while the install action stays in view.
  const column = dialog.locator(".vx-create-column--side");
  await expect.poll(() => dialog.locator(".vx-create-loader-slot").evaluate(node => node.getAnimations().length)).toBe(0);
  expect(await column.evaluate((element) => element.scrollHeight - element.clientHeight)).toBeLessThanOrEqual(1);
  await expect(loaderVersion).toBeInViewport({ ratio: 1 });
  await expect(dialog.locator(".vx-dialog__footer").getByRole("button", { name: "安装并准备游戏", exact: true })).toBeInViewport({ ratio: 1 });
  const expanded = await dialog.boundingBox();
  expect(expanded!.y).toBeGreaterThanOrEqual(24);
  expect(expanded!.y + expanded!.height).toBeLessThanOrEqual(696);
});
}

test("completion: nested install feedback stays above the top dialog and closing preserves drawer content", async ({ page }, info) => {
  await prepare(page);
  await navigate(page, "discover");
  await page.getByRole("tab", { name: "整合包", exact: true }).click();
  await page.getByRole("button", { name: "查看详情", exact: true }).click();
  const drawer = page.locator(".vx-project-details[open]");
  await expect(drawer.getByText("Fixture release", { exact: true })).toBeVisible();
  await drawer.locator(".vx-dialog__footer").getByRole("button", { name: /^安装/ }).click();
  const create = page.locator(".vx-create-dialog[open]");
  await expect(create).toBeVisible();
  // L-07: Cancel and the primary share the footer; submit the primary.
  await create.locator(".vx-dialog__footer").locator(".vx-button--primary").click();
  // The install goes on in the background: the dialog closes at once, and the failure
  // surfaces above the drawer that is still open.
  await expect(page.locator(".vx-create-dialog[open]")).toHaveCount(0);
  await expect(page.locator(".vx-toast[role=alert]")).toHaveCount(1);
  await writeFile(info.outputPath("nested-after-close.json"), JSON.stringify(await page.locator("dialog").evaluateAll((dialogs) => dialogs.map((dialog) => ({ open: (dialog as HTMLDialogElement).open, modal: dialog.matches(":modal"), className: dialog.className, hasToast: Boolean(dialog.querySelector(".vx-toast")) }))), null, 2));
  await expect(drawer.locator(".vx-toast[role=alert]")).toHaveCount(1);
  const closing = sampleDialog(page, ".vx-project-details", 220);
  await drawer.locator("[data-dialog-close]").click();
  const frames = await closing;
  await info.attach("drawer-close", { body: JSON.stringify(frames), contentType: "application/json" });
  await writeFile(info.outputPath("drawer-close.json"), JSON.stringify(frames, null, 2));
  expect(frames.some((frame) => !frame.open && frame.display !== "none" && frame.opacity > 0 && frame.opacity < 1)).toBe(true);
  expect(frames.every((frame) => frame.text.includes("Fixture release") && frame.text.includes("Fixture dependency"))).toBe(true);
  await expect(page.locator(".vx-project-details")).not.toBeVisible();
  await expect(page.locator(".vx-toast-root .vx-toast")).toHaveCount(1);
});

test("completion: reduced motion keeps selection visible and section opacity immediate", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await prepare(page);
  await navigate(page, "settings");
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
  await expect(page.locator(".vx-settings-nav [data-selection-mark]")).toBeVisible();
  await expect(page.locator(".vx-settings-content")).toHaveCSS("opacity", "1");
  await expect(page.locator(".vx-settings-content")).toHaveCSS("transition-duration", "0s");
});

test("completion: the appearance sound checkbox sits on one row with its label", async ({ page }) => {
  await prepare(page);
  await navigate(page, "settings");
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
  const row = page.locator('[data-settings-target="appearance-sound"]');
  await expect(row).toBeVisible();
  const [box, text] = await Promise.all([row.locator("input").boundingBox(), row.locator("span").first().boundingBox()]);
  expect(box && text).toBeTruthy();
  expect(box!.x + box!.width).toBeLessThanOrEqual(text!.x);
  expect(box!.y + box!.height / 2).toBeGreaterThan(text!.y);
  expect(box!.y + box!.height / 2).toBeLessThan(text!.y + text!.height);
});

test("completion: Discover names a vanilla target in the interface language", async ({ page }) => {
  await prepare(page);
  await navigate(page, "discover");
  // L-08 moved the target into the rail's "Install to" block and states the
  // missing loader once above the results.
  const target = page.locator(".vx-discover-rail .vx-discover-target");
  await expect(target).toBeVisible();
  await expect(target).not.toContainText("Vanilla");
  await expect(target.getByRole("combobox", { name: "安装到", exact: true })).toContainText("原版");
  const vanilla = page.locator(".vx-discover-vanilla");
  await expect(vanilla).toHaveCount(1);
  await expect(vanilla).toContainText("没有模组加载器");
  await expect(vanilla).not.toContainText("Vanilla");
});

test("completion: the first-run card never half-covers the home column", async ({ page }) => {
  await installLauncherFixture(page, { tourCompleted: false, effects: "full" });
  await page.goto("/?next-ui");
  await expect(page.locator(".vx-tour__card")).toBeVisible();
  await expect(page.locator(".vx-home__stage")).toHaveCSS("visibility", "hidden");
  await page.locator(".vx-tour__card").getByRole("button", { name: "跳过" }).click();
  await expect(page.locator(".vx-tour__card")).toHaveCount(0);
  await expect(page.locator(".vx-home__stage")).toHaveCSS("visibility", "visible");
});

test("completion: the window can be moved, minimized and closed during the first-run setup", async ({ page }) => {
  await installLauncherFixture(page, { tourCompleted: false, effects: "full" });
  await page.goto("/?next-ui");
  await expect(page.locator(".vx-tour__card")).toBeVisible();
  const under = await page.evaluate(() => {
    const at = (element: Element) => {
      const box = element.getBoundingClientRect();
      return document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    };
    const bar = document.querySelector(".vx-window-chrome")!;
    return {
      buttons: [...bar.querySelectorAll(".vx-window-chrome__controls button")].map(button => button.contains(at(button))),
      // The brand still drags the window, and so does what stands locked in the bar.
      drags: [".vx-window-chrome__brand", ".vx-floating-nav", ".vx-topbar"].map(part => at(bar.querySelector(part)!)?.closest("[data-tauri-drag-region]") === bar),
      // Pages and panels stay out of reach until the setup is done.
      pages: [...bar.querySelectorAll(".vx-floating-nav__item, .vx-topbar button")].filter(item => item.contains(at(item))).length,
      content: document.querySelector("#main-content")!.contains(document.elementFromPoint(innerWidth - 200, innerHeight - 200)),
    };
  });
  expect(under).toEqual({ buttons: [true, true, true], drags: [true, true, true], pages: 0, content: false });
});
