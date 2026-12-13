import { expect, test, type Page } from "@playwright/test";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";
import { decodePng, probeGlassRefraction } from "./helpers/glass-pixel-probe.mjs";
import { captureWorld, worldStructure } from "./helpers/world-image";
import { evidenceDirectory } from "./helpers/evidence-directory";

const evidence = evidenceDirectory("global-glass");
const pages = [
  ["home", ".vx-home"], ["library", ".vx-library-page"],
  ["discover", ".vx-discover-page"], ["multiplayer", ".vx-multiplayer-page"],
  ["downloads", ".vx-downloads-page"], ["accounts", ".vx-accounts-page"],
  ["settings", ".vx-settings-page"],
] as const;

for (const theme of ["dark", "light"] as const) {
  for (const [width, height] of [[1440, 930], [1050, 720]]) {
    test(`global ${theme} ${width}: crystal world contributes visible structure on every page`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ reducedMotion: "reduce" });
      await installLauncherFixture(page, { theme });
      await page.goto("/");
      const scene = page.locator(".vx-global-scene");
      await expect(scene.locator(".world-scene__canvas")).toBeVisible();
      await expect(scene).toHaveAttribute("data-world-tier", "static");
      await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(0);
      await mkdir(evidence, { recursive: true });
      const measurements: Array<{ page: string; region: string; changedPixels: number; range: number; edges: number }> = [];
      for (const [id, selector] of pages) {
        if (id === "downloads" || id === "accounts") await openLayerPage(page, id);
        else await page.locator(`button[data-page="${id}"]`).click();
        await expect(page.locator(selector)).toBeInViewport();
        const structure = worldStructure(await captureWorld(page, resolve(evidence, `world-${theme}-${id}-${width}.png`)));
        // An opaque CSS fill, a smooth sky gradient, or a blank WebGL draw cannot
        // satisfy these real terrain-structure assertions by changing base color.
        expect(structure.range, `${id}: terrain must have a visible tonal range`).toBeGreaterThanOrEqual(16);
        expect(structure.edges, `${id}: terrain must contain actual spatial structure`).toBeGreaterThan(100);
        // Capture the real page once, then cover only the background plane.
        // Repeated visibility toggles can retain stale composited canvas tiles.
        const visible = decodePng(await page.screenshot({ path: resolve(evidence, `global-${theme}-${id}-${width}.png`) }));
        await page.locator(".vx-app-body").evaluate(host => {
          const cover = document.createElement("div");
          cover.dataset.backgroundComparison = "";
          cover.setAttribute("aria-hidden", "true");
          Object.assign(cover.style, { position: "absolute", inset: "0", zIndex: "0", background: "var(--world-ink)", pointerEvents: "none" });
          host.append(cover);
        });
        await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
        const hidden = decodePng(await page.screenshot());
        await page.locator("[data-background-comparison]").evaluate(el => el.remove());
        await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
        // The confirmed horizon intentionally leaves the upper sky quiet.
        for (const [region, y] of [["terrain", Math.round(height * .65)], ["foreground", Math.round(height * .85)]] as const) {
          let changedPixels = 0;
          for (let row = y; row < y + 18; row++) for (let column = 24; column < width - 24; column++) {
            const at = (row * visible.width + column) * 4;
            if (Math.max(...[0, 1, 2].map(c => Math.abs(visible.pixels[at + c] - hidden.pixels[at + c]))) > 3) changedPixels++;
          }
          expect(changedPixels, `${id}/${region}: the shared scene must remain visible`).toBeGreaterThan(200);
          measurements.push({ page: id, region, changedPixels, ...structure });
        }
      }
      await writeFile(resolve(evidence, `background-pixels-${theme}-${width}.json`), JSON.stringify(measurements, null, 2));
    });
  }
}

test("the selected navigation slider refracts the real backdrop outside the entire bar", async ({ page }) => {
  await installLauncherFixture(page);
  // Pins the clear track; the light frost default is covered by the WindowChrome unit test.
  await page.goto("/?bar-material=clear");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const bar = page.locator(".vx-window-chrome__bar");
  await expect(bar).toHaveAttribute("data-bar-material", "clear");
  await expect(bar).not.toHaveClass(/vx-glass-surface/);
  await expect(bar).toHaveCSS("backdrop-filter", "none");
  const slider = page.locator(".vx-floating-nav__indicator");
  await expect(slider).toHaveAttribute("data-glass-refraction", "curvature");
  await expect(page.locator(".vx-floating-nav")).toHaveAttribute("data-motion-settled", "true");
  const result = await probeGlassRefraction(page, resolve(evidence, "slider"));
  expect(result.initial.sourceParentClass).toContain("vx-app-body");
  expect(result.initial.ancestorBackdropFilters).toEqual([]);
  expect(result.maxEdgeShift).toBeGreaterThanOrEqual(2);
  expect(result.maxCenterShift).toBeLessThanOrEqual(1);
  expect(result.liveShift).toBeGreaterThanOrEqual(6);
  expect(result.liveShift).toBeLessThanOrEqual(8);
  expect(result.maxUniformDelta).toBeLessThanOrEqual(1);
  expect(result.pass).toBe(true);
});

for (const theme of ["dark", "light"] as const) {
  for (const [width, height] of [[1440, 930], [1050, 720]]) {
    test(`picker ${theme} ${width}: themed instance menu opens above the dock and selects a real context`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await installLauncherFixture(page, { theme, instanceCount: 2 });
      await page.goto("/");
      // The L-21 cold intro keeps the dock visible but not hit-testable during
      // the warm-up, so open the picker only once the console owns the input.
      await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
      const trigger = page.locator("[data-home-picker]");
      await trigger.click();
      const menu = page.getByRole("listbox", { name: "实例", exact: true });
      await expect(menu).toBeVisible();
      const popover = page.locator(".vx-instance-switcher-popup");
      const material = popover.locator(":scope > .vx-launcher-popover__surface");
      await expect(material).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
      const menuBlur = await material.evaluate(element => getComputedStyle(element).getPropertyValue("--glass-blur-frosted").trim());
      await expect(material).toHaveCSS("backdrop-filter", new RegExp(`blur\\(${menuBlur}\\).*vx-liquid-refraction`));
      await expect(material).toHaveCSS("opacity", "1");
      await expect(popover).toHaveAttribute("data-placement", "top");
      const menuBox = (await popover.boundingBox())!;
      await expect(popover).toHaveCSS("opacity", "1");
      const triggerBox = (await trigger.boundingBox())!;
      expect(menuBox.x).toBeGreaterThanOrEqual(16);
      expect(menuBox.x + menuBox.width).toBeLessThanOrEqual(width - 16);
      expect(menuBox.y).toBeGreaterThanOrEqual(16);
      expect(menuBox.y + menuBox.height).toBeLessThanOrEqual(triggerBox.y);
      expect(await popover.evaluate(el => el.parentElement?.classList.contains("vx-glass-provider"))).toBe(true);
      await expect(menu.locator('[data-instance-id="fixture-world"]')).toHaveAttribute("aria-selected", "true");
      await expect(menu.locator('[data-instance-id="fixture-world"] .vx-instance-switcher__check')).toHaveCSS("opacity", "1");
      await expect(menu.locator('[data-instance-id="fixture-world-002"] .vx-instance-switcher__check')).toHaveCSS("opacity", "0");
      await expect(page.locator(".vx-launch-console select")).toHaveCount(0);
      await page.screenshot({ path: resolve(evidence, `picker-${theme}-${width}.png`) });
      // The picker lists instances only; selecting one switches the real context.
      await expect(menu.getByRole("option")).toHaveCount(2);
      await expect(menu.locator('[role="option"]:not([data-instance-id])')).toHaveCount(0);
      await menu.locator('[data-instance-id="fixture-world-002"]').click();
      await expect(trigger).toHaveAttribute("title", "切换实例");
      await expect(page.locator(".vx-home__console-name")).toHaveText("合成测试世界 002");
      await expect(popover).toHaveCount(0);
      // Reopen from the picker and choose the first instance with the keyboard:
      // the switcher starts on its search field and ArrowDown enters the list.
      await trigger.click();
      const search = page.getByRole("searchbox", { name: "搜索实例", exact: true });
      await expect(search).toBeFocused();
      await search.press("ArrowDown");
      await expect(menu.locator('[data-instance-id="fixture-world"]')).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(page.locator(".vx-home__console-name")).toHaveText("合成测试世界");
      await expect(trigger).toBeFocused();
    });
  }
}

test("picker keyboard exploration, cancellation, Tab and outside click keep focus and context", async ({ page }) => {
  await installLauncherFixture(page, { stress: true });
  await page.goto("/");
  // L-21 leaves the dock visible but inert during the warm-up, so wait for the
  // console stage before focusing or typing into the picker.
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const trigger = page.locator("[data-home-picker]");
  const popup = page.locator(".vx-instance-switcher-popup");
  await expect(trigger).toHaveAccessibleName(/Christopher/);
  await trigger.click();
  const menu = page.getByRole("listbox", { name: "Instances", exact: true });
  const search = page.getByRole("searchbox", { name: "Search instances", exact: true });
  await expect(search).toBeFocused();
  await search.fill("j");
  const shortOption = menu.locator('[role="option"][data-instance-id="short-instance"]');
  await expect(shortOption).toBeVisible();
  await search.press("ArrowDown");
  await expect(shortOption).toBeFocused();
  await search.press("Escape");
  await expect(trigger).toHaveAttribute("title", "Switch instance");
  await expect(page.locator(".vx-home__console-name")).toContainText("Christopher");
  await expect(trigger).toBeFocused();
  await expect(popup).toHaveCount(0);
  await trigger.click();
  await expect(search).toBeFocused();
  await search.fill("j");
  await search.press("ArrowDown");
  await expect(shortOption).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator(".vx-home__console-name")).toHaveText("Jo");
  // Return to the first instance so the End/Tab commit below is observable.
  await expect(popup).toHaveCount(0);
  await trigger.click();
  await expect(search).toBeFocused();
  await search.press("ArrowDown");
  await expect(menu.locator('[data-instance-id="long-instance"]')).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator(".vx-home__console-name")).toContainText("Christopher");
  await expect(popup).toHaveCount(0);
  // Tab leaves the search for the folder action and then the option list; End
  // walks to the final option and Enter commits it.
  await trigger.click();
  await expect(search).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.getByRole("button", { name: "Manage folders", exact: true })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(menu.locator('[role="option"]').first()).toBeFocused();
  await page.keyboard.press("End");
  await expect(shortOption).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(trigger).toHaveAttribute("title", "Switch instance");
  await expect(page.locator(".vx-home__console-name")).toHaveText("Jo");
  await expect(trigger).toHaveAccessibleName(/^Jo,/);
  await page.keyboard.press("Tab");
  await expect(page.getByRole("button", { name: "Open folder", exact: true })).toBeFocused();
  // The hotbar, not the removed Recent cards, is the Home recent-selection surface.
  const hotbar = page.locator("[data-home-hotbar]");
  const joSlot = hotbar.locator('[data-instance-id="short-instance"]');
  await joSlot.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".vx-home__console-name")).toHaveText("Jo");
  await expect(hotbar.locator('[data-instance-id="short-instance"]')).toBeFocused();
  await trigger.click();
  const settings = page.locator('button[data-page="settings"]');
  await settings.click();
  await expect(page.locator(".vx-settings-page h1")).toBeFocused();
  await expect(popup).toHaveCount(0);
});

test("picker long instance collections scroll within the menu and expose the last option", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await page.addInitScript(() => {
    const api = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
    const original = api.invoke;
    api.invoke = async (name, args) => {
      const result = await original(name, args);
      if (name === "bootstrap") {
        const data = result as { instances: { id: string; name: string }[] };
        data.instances = Array.from({ length: 60 }, (_, index) => ({ ...data.instances[0], id: `menu-world-${index}`, name: `世界 ${index} ${"A".repeat(80)}` }));
      }
      return result;
    };
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const trigger = page.locator("[data-home-picker]");
  await trigger.click();
  const menu = page.getByRole("listbox", { name: "实例", exact: true });
  await expect(menu).toBeVisible();
  const body = page.locator(".vx-instance-switcher-popup .vx-launcher-popover__body");
  expect(await body.evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
  await expect(menu.getByRole("option")).toHaveCount(60);
  await expect(menu.locator('[role="option"]:not([data-instance-id])')).toHaveCount(0);
  await menu.locator('[role="option"]').first().focus();
  await page.keyboard.press("End");
  const last = menu.locator('[role="option"]').last();
  await expect(last).toHaveAttribute("data-instance-id", "menu-world-59");
  await expect(last).toBeFocused();
  await expect(last).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: resolve(evidence, "picker-long-collection-1050.png") });
  await page.keyboard.press("Enter");
  await expect(trigger).toHaveAttribute("title", "切换实例");
  await expect(page.locator(".vx-home__console-name")).toContainText("世界 59");
});

test("one world canvas serves full and lite modes while real data points remain independent", async ({ page }) => {
  for (const effects of ["full", "lite"] as const) {
    const context = await page.context().browser()!.newContext();
    const current = await context.newPage();
    await installLauncherFixture(current, { effects, instanceCount: 2 });
    await current.addInitScript(() => {
      const api = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
      const original = api.invoke;
      api.invoke = async (name, args) => name === "list_download_tasks" ? { revision: 0, tasks: [{
        id: "point-regression", kind: "install", target: "1.21.1", label: "1.21.1", status: "running", stage: "download",
        completed: 65, total: 130, bytesCompleted: 1024, bytesTotal: 2048, message: "",
        createdAt: "2026-11-01T00:00:00Z", updatedAt: "2026-11-01T00:00:01Z",
      }] } : original(name, args);
    });
    await current.goto("/");
    await expect(current.locator(".vx-global-scene canvas")).toHaveCount(1);
    if (effects === "full") {
      await expect(current.locator(".world-scene__canvas")).toBeVisible();
      await expect(current.locator(".vx-global-scene")).toHaveAttribute("data-world-tier", "animated");
    } else {
      await expect(current.locator(".vx-global-scene")).toHaveAttribute("data-world-tier", "css");
      await expect(current.locator(".vx-global-scene")).toHaveAttribute("data-world-frames", "0");
    }
    await expect(current.locator("html")).toHaveAttribute("data-world-intro", "off");
    await expect(current.locator("[data-home-hotbar]")).toBeVisible();
    await expect(current.locator('[data-home-hotbar] .vx-home-hotbar__slot[data-current="true"]')).toHaveCount(1);
    await openLayerPage(current, "downloads");
    const row = current.locator('[data-task-id="point-regression"]');
    // Every tier draws the same solid bar; full motion adds the loose dots around it.
    const progress = row.locator('.vx-lattice-progress[role="progressbar"]');
    await expect(progress).toBeVisible();
    await expect(progress).toHaveAttribute("aria-valuenow", "1024");
    await expect(progress).toHaveAttribute("aria-valuemax", "2048");
    await expect(progress).toHaveAttribute("aria-valuetext", "50%");
    const percent = row.locator(".vx-task-row__percent");
    // Full motion draws the digits twice: an atomic readout for assistive tech and
    // decorative flipping digits hidden from it. Check what a screen reader gets.
    await expect.poll(() => percent.evaluate(element => {
      const copy = element.cloneNode(true) as HTMLElement;
      copy.querySelectorAll('[aria-hidden="true"]').forEach(node => node.remove());
      return copy.textContent?.trim();
    })).toBe("50%");
    await expect.poll(() => progress.evaluate((element: Element) => {
      const track = element.getBoundingClientRect(), fill = element.querySelector(".vx-lattice-progress__fill")!.getBoundingClientRect();
      return Math.round((fill.right - track.left) / track.width * 100);
    })).toBe(50);
    await context.close();
  }
});

/**
 * Samples the navigation lens on every frame while `move` sends it to another
 * item, and requires places in between. Software rendering can hold up several
 * frames in a row, which hides a slide, so a run like that is taken again; a
 * lens that jumps never shows a place in between, however often it is tried.
 */
async function expectLensTravels(page: Page, label: string, move: () => Promise<unknown>, back: () => Promise<unknown>) {
  const nav = page.locator(".vx-floating-nav");
  const runs: string[] = [];
  for (let run = 0; run < 5; run += 1) {
    if (run) {
      await back();
      await page.waitForTimeout(600);
    }
    await expect(nav).toHaveAttribute("data-motion-settled", "true");
    // Places inside the bar: the bar itself may move when a page adds controls beside it.
    await page.evaluate(() => {
      const host = window as unknown as { __lensX: number[] };
      const slot = document.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!;
      host.__lensX = [];
      const sample = () => {
        host.__lensX.push(new DOMMatrix(slot.style.transform).e);
        if (host.__lensX.length < 60) requestAnimationFrame(sample);
      };
      requestAnimationFrame(sample);
    });
    await move();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __lensX: number[] }).__lensX.length)).toBe(60);
    const places = await page.evaluate(() => (window as unknown as { __lensX: number[] }).__lensX);
    const [low, high] = [places[0], places.at(-1)!].sort((a, b) => a - b);
    expect(high - low, label).toBeGreaterThan(20);
    if (places.filter(x => x > low + 3 && x < high - 3).length >= 3) return;
    runs.push(places.map(Math.round).join(","));
  }
  throw new Error(`${label}: the lens jumped in every run\n${runs.join("\n")}`);
}

test("the liquid navigation slider keeps pressure and edge lag while dragging across groups", async ({ page }) => {
  await installLauncherFixture(page);
  await page.goto("/");
  const nav = page.locator(".vx-floating-nav");
  await expect(nav).toHaveAttribute("data-motion-settled", "true");
  const home = (await page.locator('button[data-page="home"]').boundingBox())!;
  const settings = (await page.locator('button[data-page="settings"]').boundingBox())!;
  await page.mouse.move(home.x + home.width / 2, home.y + home.height / 2);
  await page.mouse.down();
  // The lens slides to the dragged-over item on its spring.
  const library = (await page.locator('button[data-page="library"]').boundingBox())!;
  const overHome = () => page.mouse.move(home.x + home.width / 2 + 8, home.y + home.height / 2);
  await overHome();
  await expectLensTravels(page, "drag",
    () => page.mouse.move(library.x + library.width / 2, library.y + library.height / 2, { steps: 2 }), overHome);
  await page.mouse.move(settings.x + settings.width / 2, settings.y + settings.height / 2, { steps: 15 });
  await expect(nav).toHaveAttribute("data-dragging", "true");
  const indicator = page.locator(".vx-floating-nav__indicator-slot");
  await expect.poll(async () => indicator.evaluate(el => Number(el.style.getPropertyValue("--jelly-press")))).toBeGreaterThan(.1);
  await page.locator(".vx-window-chrome").screenshot({ path: resolve(evidence, "bar-slider-drag.png") });
  await page.mouse.up();
  await expect(page.locator(".vx-settings-page")).toBeInViewport();
  await expect(nav).toHaveAttribute("data-motion-settled", "true");
  await page.screenshot({ path: resolve(evidence, "bar-slider-settings.png") });
});

test("the liquid navigation slider travels to a clicked destination", async ({ page }) => {
  await installLauncherFixture(page);
  await page.goto("/");
  const nav = page.locator(".vx-floating-nav");
  await expect(nav).toHaveAttribute("data-motion-settled", "true");
  const click = async (target: string) => {
    const bounds = (await nav.locator(`[data-page="${target}"]`).boundingBox())!;
    await page.mouse.click(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  };
  for (const [from, target] of [["home", "settings"], ["settings", "home"], ["home", "library"]]) {
    await expectLensTravels(page, target, () => click(target), () => click(from));
  }
});

for (const mode of ["lite", "reduced-motion", "reduced-transparency", "high-contrast"] as const) {
  test(`picker ${mode}: system preferences keep the menu immediate and usable`, async ({ page }) => {
    await page.setViewportSize({ width: 1050, height: 720 });
    if (mode === "reduced-motion") await page.emulateMedia({ reducedMotion: "reduce" });
    if (mode === "high-contrast") await page.emulateMedia({ forcedColors: "active" });
    await installLauncherFixture(page, { effects: mode === "lite" ? "lite" : "full" });
    if (mode === "reduced-transparency") await page.addInitScript(() => {
      const api = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
      const original = api.invoke;
      api.invoke = async (name, args) => name === "get_system_appearance"
        ? { accentColor: "#0078d4", animationsEnabled: true, advancedEffectsEnabled: false, locale: "zh-CN" }
        : original(name, args);
    });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    const trigger = page.locator("[data-home-picker]");
    await trigger.click();
    await expect(page.getByRole("listbox")).toBeVisible();
    // Since DL-01/DL-06 the motion tier decides: calm tiers never slide the menu in, and the
    // "none" tier (reduced motion, high contrast) has no duration at all; Lite keeps only a fade.
    const motion = await page.locator(".vx-instance-switcher-popup > .vx-overlay-motion").evaluate(element => {
      const style = getComputedStyle(element);
      return { tucked: style.getPropertyValue("--overlay-tucked").trim(), durations: style.transitionDuration.split(",").map(value => parseFloat(value)) };
    });
    expect(motion.tucked).toBe("none");
    if (mode === "reduced-motion" || mode === "high-contrast") expect(Math.max(...motion.durations)).toBe(0);
    if (mode === "reduced-transparency" || mode === "high-contrast") {
      const material = page.locator(".vx-instance-switcher-popup > .vx-launcher-popover__surface");
      await expect(material).toHaveCSS("backdrop-filter", "none");
      await expect(material).not.toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    }
    await page.screenshot({ path: resolve(evidence, `picker-${mode}-1050.png`) });
    await page.keyboard.press("Escape");
    await expect(trigger).toBeFocused();
    await expect(trigger).toHaveAttribute("aria-expanded", "false");
  });
}
