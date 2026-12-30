// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";
import { changedPixels, withWorldView, worldStructure } from "./helpers/world-image";
import { selectValue } from "./select-helpers";
import { writeFile } from "node:fs/promises";
import { decodePng } from "./helpers/glass-pixel-probe.mjs";

test.use({ viewport: { width: 1280, height: 720 } });

type IntroProbe = {
  events: { state: string; stage: string | null; at: number; page: string | null }[];
  firstInteractive: {
    navigation: { visible: boolean; enabled: boolean; hit: boolean }[];
    layers: { visible: boolean; enabled: boolean; hit: boolean }[];
    titleOpacity: string;
  } | null;
  presses: { state: string | undefined; page: string | null; launch: boolean }[];
  wordmarkShown: boolean;
  worldRevealedDuringIntro: boolean;
};

async function observeWorldIntro(page: Page) {
  await page.addInitScript(() => {
    const probe: IntroProbe = { events: [], firstInteractive: null, presses: [], wordmarkShown: false, worldRevealedDuringIntro: false };
    (window as unknown as { __worldIntroProbe: IntroProbe }).__worldIntroProbe = probe;
    const operable = (element: HTMLButtonElement) => {
      const box = element.getBoundingClientRect();
      return { visible: box.width > 0 && box.height > 0 && element.checkVisibility({ opacityProperty: true, visibilityProperty: true }),
        enabled: !element.disabled, hit: element.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)) };
    };
    const sample = () => {
      const root = document.documentElement;
      if (!root) return;
      const state = root.dataset.worldIntro;
      const stage = root.dataset.worldIntroStage ?? null;
      if (state !== "on" && state !== "off") return;
      const last = probe.events.at(-1);
      if (!last || last.state !== state) {
        probe.events.push({ state, stage, at: performance.now(), page: document.querySelector<HTMLElement>(".vx-app-body")?.dataset.currentPage ?? null });
      }
      if (state === "on") {
        const wordmark = document.querySelector<HTMLCanvasElement>(".world-scene__wordmark");
        if (wordmark && wordmark.width > 0 && wordmark.height > 0) {
          probe.wordmarkShown = true;
        }
        const reveal = document.querySelector<HTMLElement>(".vx-global-scene")?.dataset.worldReveal;
        if (reveal === "reveal" || reveal === "shown") {
          probe.worldRevealedDuringIntro = true;
        }
      }
      const navigation = [...document.querySelectorAll<HTMLButtonElement>("nav button[data-page]")];
      const layers = [...document.querySelectorAll<HTMLButtonElement>(".vx-window-chrome button[data-layer]")];
      const identity = document.querySelector(".vx-home__identity");
      if (state === "on" && stage === "word" && !probe.firstInteractive && navigation.length && layers.length && identity) {
        probe.firstInteractive = { navigation: navigation.map(operable), layers: layers.map(operable),
          titleOpacity: getComputedStyle(identity).opacity };
      }
    };
    new MutationObserver(sample).observe(document, {
      attributes: true,
      attributeFilter: ["data-world-intro", "data-world-intro-stage", "data-world-reveal", "data-current-page"],
      childList: true,
      subtree: true,
    });
    document.addEventListener("pointerdown", event => {
      const target = event.target instanceof Element ? event.target : null;
      probe.presses.push({ state: document.documentElement?.dataset.worldIntro, page: target?.closest<HTMLButtonElement>("button[data-page]")?.dataset.page ?? null,
        launch: Boolean(target?.closest("button[data-launch-primary]")) });
    }, true);
    sample();
  });
}

const introProbe = (page: Page) => page.evaluate(() => (window as unknown as { __worldIntroProbe: IntroProbe }).__worldIntroProbe);
const introReport = (probe: IntroProbe) => probe;
// The intro limits below start here, not at navigation: loading the unbundled dev
// build takes 1 to 3 seconds, and the launch button appears late in the intro.
async function introStarted(page: Page) {
  await page.waitForFunction(() => document.documentElement?.dataset.worldIntro === "on", undefined, { timeout: 15_000 });
}
async function advanceIntro(page: Page, stage: "console" | "off", timeout: number) {
  for (let elapsed = 0; elapsed < timeout; elapsed += 100) {
    await page.clock.runFor(100);
    const current = await page.evaluate(() => {
      const { worldIntro, worldIntroStage } = document.documentElement.dataset;
      return worldIntro === "off" ? "off" : worldIntroStage;
    });
    if (current === stage) return;
  }
  throw new Error(`Intro never reached ${stage} within ${timeout} ms`);
}
async function pressDuringIntro(page: Page, selector: string) {
  const handle = await page.waitForFunction(selector => {
    const control = document.querySelector<HTMLButtonElement>(selector);
    if (document.documentElement?.dataset.worldIntro !== "on" || !control || control.disabled || !control.checkVisibility({ opacityProperty: true })) return null;
    const box = control.getBoundingClientRect();
    const x = box.x + box.width / 2, y = box.y + box.height / 2;
    return box.width > 0 && box.height > 0 && control.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
  }, selector, { timeout: 3000, polling: 16 });
  const point = await handle.jsonValue();
  expect(point).not.toBeNull();
  await page.mouse.move(point!.x, point!.y);
  await page.mouse.down();
}
const runtimeErrors = new WeakMap<Page, string[]>();
test.beforeEach(({ page }) => {
  const errors: string[] = [];
  runtimeErrors.set(page, errors);
  page.on("pageerror", error => errors.push(error.message));
});
test.afterEach(async ({ page }, testInfo) => {
  if (testInfo.status === testInfo.expectedStatus) return;
  const snapshot = await page.evaluate(() => {
    const probe = (window as unknown as { __worldIntroProbe?: IntroProbe }).__worldIntroProbe;
    return { probe,
      html: { ...document.documentElement.dataset }, scene: { ...document.querySelector<HTMLElement>(".vx-global-scene")?.dataset } };
  });
  const report = { ...snapshot, errors: runtimeErrors.get(page) };
  await writeFile(testInfo.outputPath("failure-runtime.json"), JSON.stringify(report, null, 2));
  console.log("Failure runtime:", JSON.stringify(report));
});

test("world intro: plays once on home, keeps navigation usable, and ends within three seconds", async ({ page }, testInfo) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page);
  await observeWorldIntro(page);
  await page.goto("/", { waitUntil: "commit" });
  const scene = page.locator(".vx-global-scene");
  await introStarted(page);
  await expect.poll(async () => (await introProbe(page)).wordmarkShown, { timeout: 3000 }).toBe(true);
  const during = await withWorldView(page, capture => capture(testInfo.outputPath("intro-forming-real-world.png")));
  expect(worldStructure(during).range).toBeGreaterThanOrEqual(16);
  expect(worldStructure(during).edges).toBeGreaterThan(100);
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 3000 });
  const settled = await withWorldView(page, capture => capture(testInfo.outputPath("intro-finished-compositor-world.png")));
  expect(worldStructure(settled).range).toBeGreaterThanOrEqual(16);
  expect(worldStructure(settled).edges).toBeGreaterThan(100);
  const initial = await introProbe(page);
  const on = initial.events.find(event => event.state === "on")!;
  const off = initial.events.find(event => event.state === "off" && event.at >= on.at)!;
  expect(on.page).toBe("home");
  expect(off.at - on.at).toBeGreaterThan(0);
  expect(off.at - on.at).toBeLessThanOrEqual(3000);
  expect(initial.wordmarkShown).toBe(true);
  expect(initial.worldRevealedDuringIntro).toBe(true);
  expect(initial.firstInteractive).not.toBeNull();
  expect(initial.firstInteractive!.navigation, "the five destination buttons stay operable").toHaveLength(5);
  expect(initial.firstInteractive!.layers, "the two layer chips stay operable").toHaveLength(2);
  for (const control of [...initial.firstInteractive!.navigation, ...initial.firstInteractive!.layers]) {
    expect(control).toEqual({ visible: true, enabled: true, hit: true });
  }
  expect(initial.firstInteractive!.titleOpacity).toBe("0");
  await expect(page.locator(".vx-home__identity")).toHaveCSS("opacity", "1");
  await expect(scene).toHaveAttribute("data-world-tier", "animated");
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  for (let index = 0; index < 2; index++) {
    await page.locator('button[data-page="library"]').click();
    await page.locator('button[data-page="home"]').click();
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  }
  const final = await introProbe(page);
  expect(final.events.filter(event => event.state === "on")).toHaveLength(1);
  expect(runtimeErrors.get(page)).toEqual([]);
  await writeFile(testInfo.outputPath("intro-lifecycle.json"), JSON.stringify(final, null, 2));
  await page.screenshot({ path: testInfo.outputPath("intro-finished-no-replay.png") });
});

test("world intro: the first launch press skips the intro and keeps the real launch action", async ({ page }, testInfo) => {
  await installLauncherFixture(page, { launchDelay: 10_000 });
  await observeWorldIntro(page);
  // Keep the native press inside the short console stage even when browser
  // round trips take several frames. The lifecycle test above uses real time.
  const start = new Date();
  await page.clock.install({ time: new Date(start.getTime() - 60_000) });
  await page.clock.pauseAt(start);
  try {
    await page.goto("/", { waitUntil: "commit" });
    await introStarted(page);
    await advanceIntro(page, "console", 3000);
    await pressDuringIntro(page, "button[data-launch-primary]");
    await advanceIntro(page, "off", 1000);
  } finally {
    await page.clock.resume();
  }
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 1000 });
  await expect(page.locator(".vx-global-scene")).toHaveAttribute("data-world-phase", "idle");
  await page.mouse.up();
  await expect(page.locator(".vx-launch-console__progress-text")).toHaveText("27%");
  await expect(page.locator(".vx-global-scene")).toHaveAttribute("data-world-phase", "preparing");
  expect((await introProbe(page)).presses.some(press => press.launch && press.state === "on")).toBe(true);
  await page.getByRole("button", { name: "取消准备", exact: true }).click();
  await expect(page.locator(".vx-global-scene")).toHaveAttribute("data-world-phase", "idle");
  await page.locator('button[data-page="library"]').click();
  await page.locator('button[data-page="home"]').click();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const probe = await introProbe(page);
  expect(probe.events.filter(event => event.state === "on")).toHaveLength(1);
  expect(runtimeErrors.get(page)).toEqual([]);
  await writeFile(testInfo.outputPath("intro-launch-skip.json"), JSON.stringify(introReport(probe), null, 2));
});

test("world intro: a first navigation press skips without blocking navigation or replaying on return", async ({ page }, testInfo) => {
  await installLauncherFixture(page);
  await observeWorldIntro(page);
  await page.goto("/", { waitUntil: "commit" });
  await introStarted(page);
  await pressDuringIntro(page, 'button[data-page="library"]');
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 1000 });
  await expect(page.locator(".vx-app-body")).toHaveAttribute("data-current-page", "home");
  await page.mouse.up();
  await expect(page.locator(".vx-library-page")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 1000 });
  expect((await introProbe(page)).presses.some(press => press.page === "library" && press.state === "on")).toBe(true);
  await page.locator('button[data-page="home"]').click();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const probe = await introProbe(page);
  expect(probe.events.filter(event => event.state === "on")).toHaveLength(1);
  expect(runtimeErrors.get(page)).toEqual([]);
  await writeFile(testInfo.outputPath("intro-navigation-skip.json"), JSON.stringify(introReport(probe), null, 2));
});

async function openAppearance(page: Page) {
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "设置", exact: true }).click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "世界材质", exact: true })).toBeVisible();
}

test("default lattice renders real animated terrain and continues through pointer movement", async ({ page }, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page);
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  await expect(scene.locator(".world-scene__canvas")).toBeVisible();
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  await expect(scene).toHaveAttribute("data-world-tier", "animated");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(0);
  await withWorldView(page, async capture => {
    const before = await capture(testInfo.outputPath("lattice-before.png"));
    const structure = worldStructure(before);
    expect(structure.range).toBeGreaterThanOrEqual(16);
    expect(structure.edges).toBeGreaterThan(100);
    const frames = Number(await scene.getAttribute("data-world-frames"));
    for (let x = 620; x <= 1040; x += 35) await page.mouse.move(x, 650 + Math.sin(x / 50) * 50);
    await page.waitForTimeout(900);
    const after = await capture(testInfo.outputPath("lattice-after.png"));
    expect(Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(frames);
    expect(changedPixels(before, after)).toBeGreaterThan(100);
  });
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeEnabled();
  expect(errors).toEqual([]);
});

test("no float targets uses solid while preserving the requested lattice preference and localized explanation", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page);
  await page.addInitScript(() => {
    const getExtension = WebGL2RenderingContext.prototype.getExtension as (this: WebGL2RenderingContext, name: string) => unknown;
    WebGL2RenderingContext.prototype.getExtension = function (this: WebGL2RenderingContext, name: string) {
      return name === "EXT_color_buffer_float" ? null : getExtension.call(this, name);
    } as typeof WebGL2RenderingContext.prototype.getExtension;
  });
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  await expect(scene).toHaveAttribute("data-world-material", "solid");
  await expect(scene).toHaveAttribute("data-world-tier", "animated");
  await openAppearance(page);
  await expect(page.getByRole("combobox", { name: "世界材质", exact: true })).toContainText("点阵");
  const chineseExplanation = page.getByRole("status").filter({ hasText: "当前设备无法使用浮点粒子渲染" });
  await expect(chineseExplanation).toBeVisible();
  await expect(chineseExplanation).toContainText("已暂用实体材质");
  await expect(chineseExplanation).toContainText("点阵选择仍会保留");
  await selectValue(page, "界面语言", "en-US");
  const englishExplanation = page.getByRole("status").filter({ hasText: "Floating-point particle rendering is unavailable on this device." });
  await expect(englishExplanation).toBeVisible();
  await expect(englishExplanation).toContainText("Solid is used temporarily");
  await expect(englishExplanation).toContainText("your Lattice preference is preserved");
  await expect(page.getByRole("combobox", { name: "World material", exact: true })).toContainText("Lattice");
  await expect.poll(() => page.evaluate(() => {
    const fixture = (window as unknown as {
      __appearanceFixtures: { calls: { name: string; args?: { patch?: { language?: string } } }[] };
    }).__appearanceFixtures;
    return fixture.calls.filter(call => call.name === "save_appearance_config").at(-1)?.args?.patch;
  }), { timeout: 5000 }).toEqual({ language: "en-US" });
  const persisted = await page.evaluate(async () => {
    const native = (window as unknown as { __TAURI_INTERNALS__: {
      invoke: (command: string) => Promise<{ config: { worldMaterial: string } }>;
    } }).__TAURI_INTERNALS__;
    return (await native.invoke("bootstrap")).config.worldMaterial;
  });
  expect(persisted).toBe("lattice");
  await expect(scene).toHaveAttribute("data-world-material", "solid");
  expect(errors).toEqual([]);
});

test("appearance switches world material and scene without replacing its canvas or WebGL context", async ({ page }, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page);
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  const canvas = scene.locator(".world-scene__canvas");
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  const originalCanvas = await canvas.elementHandle();
  const originalContext = await canvas.evaluateHandle(node => (node as HTMLCanvasElement).getContext("webgl2"));
  expect(await originalContext.evaluate(context => context !== null)).toBe(true);
  await openAppearance(page);
  await page.getByRole("checkbox", { name: "声音效果", exact: true }).check();
  const before = await withWorldView(page, capture => capture(testInfo.outputPath("settings-lattice-horizon.png")));
  const frames = Number(await scene.getAttribute("data-world-frames"));
  await selectValue(page, "世界材质", "solid");
  await expect(scene).toHaveAttribute("data-world-material", "solid");
  await selectValue(page, "世界场景", "massif");
  await expect(page.getByRole("combobox", { name: "世界场景", exact: true })).toContainText("山体");
  await expect(page.getByRole("checkbox", { name: "声音效果", exact: true })).toBeChecked();
  await expect(page.getByRole("heading", { name: "设置", exact: true })).toBeVisible();
  await page.waitForTimeout(1200);
  const after = await withWorldView(page, capture => capture(testInfo.outputPath("settings-solid-massif.png")));
  expect(changedPixels(before, after)).toBeGreaterThan(100);
  await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(frames);
  expect(await canvas.evaluate((node, previous) => node === previous, originalCanvas)).toBe(true);
  expect(await canvas.evaluate((node, previous) => (node as HTMLCanvasElement).getContext("webgl2") === previous, originalContext)).toBe(true);
  expect(await originalContext.evaluate(context => context?.isContextLost())).toBe(false);
  await expect.poll(async () => page.evaluate(async () => (await (window as unknown as {
    __TAURI_INTERNALS__: { invoke: (command: string) => Promise<{ config: Record<string, unknown> }> };
  }).__TAURI_INTERNALS__.invoke("bootstrap")).config), { timeout: 5000 }).toMatchObject({
    worldMaterial: "solid",
    worldScene: "massif",
    soundEnabled: true,
  });
  expect(errors).toEqual([]);
});

test("runtime accent changes keep real lattice pixels updating without a context restart", async ({ page }, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page);
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  const canvas = scene.locator(".world-scene__canvas");
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  const originalContext = await canvas.evaluateHandle(node => (node as HTMLCanvasElement).getContext("webgl2"));
  await withWorldView(page, async capture => {
    const before = await capture(testInfo.outputPath("accent-before.png"));
    const frames = Number(await scene.getAttribute("data-world-frames"));
    await page.evaluate(() => document.documentElement.style.setProperty("--accent", "#ff2b83"));
    for (let x = 540; x <= 1020; x += 40) await page.mouse.move(x, 580 + Math.sin(x / 60) * 40);
    await page.waitForTimeout(700);
    const after = await capture(testInfo.outputPath("accent-after.png"));
    expect(changedPixels(before, after)).toBeGreaterThan(100);
    expect(Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(frames);
  });
  expect(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--accent").trim())).toMatch(/^(#ff2b83|rgb\(255,\s*43,\s*131\))$/i);
  expect(await canvas.evaluate((node, previous) => (node as HTMLCanvasElement).getContext("webgl2") === previous, originalContext)).toBe(true);
  await expect(scene).toHaveAttribute("data-world-tier", "animated");
  expect(errors).toEqual([]);
});

test("holding and dragging the home title preserves native text selection", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page);
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  await expect(scene).toHaveCSS("pointer-events", "none");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const title = page.locator(".vx-home__console-name");
  await expect(title).toHaveText("合成测试世界");
  const text = await title.innerText();
  const bounds = await title.evaluate(element => {
    const range = document.createRange();
    range.selectNodeContents(element);
    const rect = range.getBoundingClientRect();
    return { left: rect.left, right: rect.right, y: rect.top + rect.height / 2 };
  });
  await page.mouse.move(bounds.left + 1, bounds.y);
  await page.mouse.down();
  await page.waitForTimeout(400);
  await page.mouse.move(bounds.right - 1, bounds.y, { steps: 16 });
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => window.getSelection()?.toString())).toBe(text);
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeEnabled();
  expect(errors).toEqual([]);
});

for (const mode of ["system reduced motion", "high contrast"] as const) {
  test(`${mode} keeps a real static world unchanged during pointer activity`, async ({ page }, testInfo) => {
    const errors: string[] = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.emulateMedia({
      reducedMotion: mode === "system reduced motion" ? "reduce" : "no-preference",
      contrast: mode === "high contrast" ? "more" : "no-preference",
    });
    await installLauncherFixture(page, { effects: "full" });
    await observeWorldIntro(page);
    await page.goto("/");
    const scene = page.locator(".vx-global-scene");
    await expect(scene.locator(".world-scene__canvas")).toBeVisible();
    await expect(scene).toHaveAttribute("data-world-tier", "static");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    await expect(page.locator(".vx-home__console-name")).toHaveText("合成测试世界");
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await expect(page.locator("html")).toHaveAttribute("data-high-contrast", String(mode === "high contrast"));
    await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(0);
    // Bootstrap, media policy, and the home anchor may each request an initial static redraw.
    await expect.poll(async () => {
      const frames = Number(await scene.getAttribute("data-world-frames"));
      await page.waitForTimeout(400);
      return Number(await scene.getAttribute("data-world-frames")) - frames;
    }).toBe(0);
    await withWorldView(page, async capture => {
      const before = await capture(testInfo.outputPath("static-before.png"));
      const structure = worldStructure(before);
      expect(structure.range).toBeGreaterThanOrEqual(16);
      expect(structure.edges).toBeGreaterThan(100);
      const frames = Number(await scene.getAttribute("data-world-frames"));
      await page.mouse.move(840, 610);
      await page.mouse.down();
      await page.waitForTimeout(400);
      await page.mouse.move(1020, 620, { steps: 4 });
      await page.mouse.up();
      const after = await capture(testInfo.outputPath("static-after.png"));
      expect(Number(await scene.getAttribute("data-world-frames"))).toBe(frames);
      expect(changedPixels(before, after, 0)).toBe(0);
    });
    expect((await introProbe(page)).events.filter(event => event.state === "on")).toHaveLength(0);
    expect(errors).toEqual([]);
  });
}

test("launch state: home preparation maps 37% file progress to 27% overall and cancellation restores idle", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page, { launchDelay: 10_000 });
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  await expect(scene).toHaveAttribute("data-world-phase", "idle");
  await page.getByRole("button", { name: "启动游戏", exact: true }).click();
  await expect(page.getByText("27%", { exact: true })).toBeVisible();
  const progress = page.locator(".vx-launch-console__progress-text");
  await expect(progress).toHaveText("27%");
  const typography = await progress.evaluate(element => {
    const style = getComputedStyle(element);
    const probe = document.createElement("span");
    probe.style.fontFamily = "var(--font-ui)";
    document.body.append(probe);
    const uiFamily = getComputedStyle(probe).fontFamily;
    probe.remove();
    return {
      family: style.fontFamily, uiFamily, size: parseFloat(style.fontSize), weight: style.fontWeight,
      numeric: style.fontVariantNumeric, matrix: element.hasAttribute("data-matrix") || Boolean(element.querySelector(".vx-rolling-digits")),
    };
  });
  // The capsule uses the UI face: tabular numerals at 600, not a 14 px Doto
  // glyph, and no per-glyph readout.
  expect(typography.family).not.toContain("Doto");
  expect(typography.family).toBe(typography.uiFamily);
  expect(typography.size).toBe(14);
  expect(typography.weight).toBe("600");
  expect(typography.numeric).toBe("tabular-nums");
  expect(typography.matrix).toBe(false);
  await expect(scene).toHaveAttribute("data-world-phase", "preparing");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-front"))).toBeGreaterThan(0);
  await expect.poll(async () => {
    const front = Number(await scene.getAttribute("data-world-front"));
    const frontMax = Number(await scene.getAttribute("data-world-front-max"));
    return frontMax > 0 && front >= Math.floor(frontMax * 0.15) && front < frontMax;
  }, { timeout: 8000 }).toBe(true);
  await page.getByRole("button", { name: "取消准备", exact: true }).click();
  await expect(scene).toHaveAttribute("data-world-phase", "idle", { timeout: 3000 });
  await expect(scene).toHaveAttribute("data-world-front", "0", { timeout: 3000 });
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeEnabled();
  // The original fixture timer still resolves. Its stale success must not revive a cancelled launch.
  await page.waitForTimeout(10_100);
  await expect(scene).toHaveAttribute("data-world-phase", "idle");
  await expect(scene).toHaveAttribute("data-world-front", "0");
  await expect(page.getByRole("button", { name: "停止", exact: true })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("launch state: success fills the world, keeps a calm moving world, and Stop restores idle", async ({ page }, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page, { launchDelay: 3000 });
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  await expect(scene).toHaveAttribute("data-world-phase", "idle");
  await expect(scene).toHaveAttribute("data-world-front", "0");
  const idle = await withWorldView(page, capture => capture(testInfo.outputPath("launch-idle.png")));
  await page.getByRole("button", { name: "启动游戏", exact: true }).click();
  await expect(page.getByText("27%", { exact: true })).toBeVisible();
  await expect(scene).toHaveAttribute("data-world-phase", "preparing");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-front"))).toBeGreaterThan(0);
  await expect(scene).toHaveAttribute("data-world-phase", "running");
  await expect.poll(async () => {
    const front = Number(await scene.getAttribute("data-world-front"));
    const frontMax = Number(await scene.getAttribute("data-world-front-max"));
    return frontMax > 0 && front === frontMax;
  }).toBe(true);
  await expect(page.getByRole("button", { name: "停止", exact: true })).toBeEnabled();
  // Exclude the legacy 830 ms Overture pause from the settled-world observation.
  await page.waitForTimeout(1000);
  await expect(scene).toHaveAttribute("data-paused", "false");
  await expect.poll(async () => await scene.getAttribute("data-world-settled"), { timeout: 15_000 }).toBe("true");
  await expect.poll(async () => {
    const before = Number(await scene.getAttribute("data-world-frames"));
    await page.waitForTimeout(700);
    return Number(await scene.getAttribute("data-world-frames")) - before;
  }, { timeout: 15_000 }).toBeGreaterThan(0);
  await withWorldView(page, async capture => {
    const before = await capture(testInfo.outputPath("launch-running-moving.png"));
    const frames = Number(await scene.getAttribute("data-world-frames"));
    await page.waitForTimeout(1000);
    const after = await capture(testInfo.outputPath("launch-running-moved.png"));
    expect(Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(frames);
    expect(changedPixels(before, after, 0)).toBeGreaterThan(0);
    expect(changedPixels(idle, before)).toBeGreaterThan(100);
  });
  const stoppedFrames = Number(await scene.getAttribute("data-world-frames"));
  await page.getByRole("button", { name: "停止", exact: true }).click();
  await expect(scene).toHaveAttribute("data-world-phase", "idle");
  await expect(scene).toHaveAttribute("data-world-front", "0");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(stoppedFrames);
  await expect(page.getByRole("button", { name: "启动游戏", exact: true })).toBeEnabled();
  expect(errors).toEqual([]);
});

test("launch state: launching from the library drives the shared world across navigation", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await installLauncherFixture(page, { launchDelay: 5000 });
  await page.goto("/");
  const scene = page.locator(".vx-global-scene");
  const canvas = scene.locator(".world-scene__canvas");
  const originalCanvas = await canvas.elementHandle();
  await page.locator('button[data-page="library"]').click();
  await expect(page.locator(".vx-library-page")).toBeVisible();
  const card = page.locator('.vx-instance-card[data-instance-id="fixture-world"]');
  await card.locator("[data-launch]").click();
  // L-05 replaced LibraryLaunchStatus with the RunningStrip: the same 40px
  // strip names the instance and offers Cancel, and it carries no percent.
  await expect(page.locator(".vx-running-strip")).toContainText("合成测试世界 正在准备");
  await expect(card.locator("[data-cancel]")).toBeVisible();
  await expect(scene).toHaveAttribute("data-world-phase", "preparing");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-front"))).toBeGreaterThan(0);
  await openLayerPage(page, "downloads");
  await expect(page.locator(".vx-downloads-page")).toBeVisible();
  await expect(scene).toHaveAttribute("data-world-phase", "preparing");
  await expect(scene).toHaveAttribute("data-world-phase", "running", { timeout: 8000 });
  await expect.poll(async () => {
    const front = Number(await scene.getAttribute("data-world-front"));
    const frontMax = Number(await scene.getAttribute("data-world-front-max"));
    return frontMax > 0 && front === frontMax;
  }).toBe(true);
  await page.locator('button[data-page="home"]').click();
  await expect(page.getByRole("button", { name: "停止", exact: true })).toBeEnabled();
  await expect(scene).toHaveAttribute("data-world-phase", "running");
  expect(await canvas.evaluate((node, previous) => node === previous, originalCanvas)).toBe(true);
  expect(errors).toEqual([]);
});
