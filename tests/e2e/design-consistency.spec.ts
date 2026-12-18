// SPDX-License-Identifier: GPL-3.0-only
import { chromium, expect, test, type Locator, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";
import { captureReadingSurface, readLargeReadingFills } from "./helpers/reading-surface-probe";

const nativeTest = test.extend({
  context: async ({ baseURL }, use) => {
    const browser = await chromium.launch({ channel: "chromium", args: ["--use-angle=d3d11"] });
    const context = await browser.newContext({ baseURL, deviceScaleFactor: 1 });
    try { await use(context); } finally { await context.close(); await browser.close(); }
  },
});

nativeTest.afterEach(async ({ page }, info) => {
  const runtime = await page.evaluate(() => {
    const world = document.querySelector<HTMLElement>(".world-scene");
    const gl = world?.querySelector("canvas")?.getContext("webgl2");
    const debug = gl?.getExtension("WEBGL_debug_renderer_info");
    return { renderer: debug ? String(gl!.getParameter(debug.UNMASKED_RENDERER_WEBGL)) : null,
      dpr: devicePixelRatio, viewport: { width: innerWidth, height: innerHeight },
      theme: document.documentElement.dataset.theme, world: { ...world?.dataset } };
  });
  await writeFile(info.outputPath("runtime.json"), JSON.stringify(runtime, null, 2));
  expect(runtime.renderer).toMatch(/Direct3D11|D3D11/);
  expect(runtime.renderer).not.toMatch(/swiftshader|llvmpipe|software|basic render/i);
  expect(runtime.dpr).toBe(1);
});

const project = { project_id: "design-fixture", slug: "design-fixture", title: "Design fixture",
  description: "A local resource fixture for layout verification.", icon_url: null, downloads: 1200,
  author: "Fixture", project_type: "mod", versions: ["1.21.1"] };

async function prepare(page: Page, theme: "dark" | "light", stress = true) {
  await installLauncherFixture(page, { theme, stress, instanceCount: 2, modrinthSearch: { hits: [project], totalHits: 1 } });
  await page.addInitScript(project => {
    type Api = { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> };
    const host = window as unknown as { __TAURI_INTERNALS__?: Api };
    const wrapped = new WeakSet<Api>();
    function attach(api: Api) {
      if (wrapped.has(api)) return; wrapped.add(api);
      const previous = api.invoke;
      api.invoke = (name, args) => name === "get_modrinth_project_details"
        ? Promise.resolve({ project, versions: [], dependencies: [] }) : previous(name, args);
    }
    let api = host.__TAURI_INTERNALS__;
    Object.defineProperty(host, "__TAURI_INTERNALS__", { configurable: true, enumerable: true,
      get: () => api, set(value: Api) { api = value; attach(value); } });
    if (api) attach(api);
  }, project);
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

/** Viewport-visible interactive controls and reading surfaces, with no page-specific exemptions. */
async function readDesign(page: Page, pageId: string) {
  return page.evaluate(pageId => {
    const shown = (element: HTMLElement) => {
      const bounds = element.getBoundingClientRect();
      return element.checkVisibility({ opacityProperty: true, visibilityProperty: true })
        && !element.closest('[inert],[aria-hidden="true"]')
        && bounds.width > 0 && bounds.height > 0 && bounds.bottom > 0 && bounds.top < innerHeight
        && bounds.right > 0 && bounds.left < innerWidth;
    };
    const stage = document.querySelector<HTMLElement>(`[data-page-stage="${pageId}"]`)!;
    const heading = stage.querySelector<HTMLElement>("h1")!;
    const bounds = heading.getBoundingClientRect();
    const titleGroup = heading.closest(".vx-page-header__title")?.getBoundingClientRect();
    const readingPlane = heading.closest<HTMLElement>(".vx-page-shell");
    const planeBounds = readingPlane?.getBoundingClientRect();
    const buttons = [...stage.querySelectorAll<HTMLElement>(".vx-button")].filter(shown).map(element => {
      const css = getComputedStyle(element), rect = element.getBoundingClientRect();
      const icon = element.querySelector<HTMLElement>(".vx-button__icon svg")?.getBoundingClientRect();
      // Home zooms its controls in a window larger than the default; a button's
      // own size is what every page shares, so the zoom is taken out.
      const zoom = (element as HTMLElement & { currentCSSZoom?: number }).currentCSSZoom ?? 1;
      // A zoomed box snaps to device pixels, so its own size comes back a
      // hundredth off; it is read to a tenth there.
      const step = zoom === 1 ? 100 : 10;
      const own = (length: number) => Math.round(length / zoom * step) / step;
      return { text: element.textContent?.trim(), classes: element.className,
        size: (element.classList.contains("vx-button--sm") ? "sm" : element.classList.contains("vx-button--lg") ? "lg" : "md") as "sm" | "md" | "lg",
        // Hundredths of a pixel: a card still settling from its arrival can report 32.00003.
        height: own(rect.height), radius: css.borderRadius, x: rect.x, right: rect.right,
        icon: icon ? { width: own(icon.width), height: own(icon.height) } : null };
    });
    const surfaces = [...stage.querySelectorAll<HTMLElement>(".vx-panel,.vx-card,.vx-appearance-preview")].filter(shown).map(element => {
      const css = getComputedStyle(element);
      return { classes: element.className, radius: css.borderRadius, background: css.backgroundColor,
        border: css.borderTopWidth, borderStyle: css.borderTopStyle };
    });
    return { page: pageId, heading: { x: bounds.x, y: bounds.y, text: heading.textContent,
      anchorX: titleGroup?.x ?? bounds.x,
      planeX: planeBounds?.x ?? null, planeWidth: planeBounds?.width ?? null,
      inset: planeBounds ? bounds.x - planeBounds.x : null }, buttons, surfaces,
      scrollWidth: document.documentElement.scrollWidth, viewport: innerWidth };
  }, pageId);
}

function checkDesign(row: Awaited<ReturnType<typeof readDesign>>) {
  for (const button of row.buttons) {
    const label = `${row.page}: ${button.classes} '${button.text}'`;
    expect.soft(button.height, label).toBe({ sm: 32, md: 38, lg: 56 }[button.size]);
    expect.soft(button.radius, label).toBe("999px");
    // R9 icon scale: every button size keeps its own glyph step, including the
    // small Menu triggers (a sm trigger is a small icon button, 14px).
    const glyph = { sm: 14, md: 16, lg: 20 }[button.size];
    if (button.icon) expect.soft(button.icon, label).toEqual({ width: glyph, height: glyph });
  }
  for (const surface of row.surfaces) {
    // R9 radius scale (ui-language-spec §2.7): .vx-panel uses --radius-lg (16px), cards --radius-md (12px).
    const panel = surface.classes.split(/\s+/).includes("vx-panel");
    expect.soft(surface.radius, `${row.page}: ${surface.classes}`).toBe(panel ? "16px" : "12px");
    expect.soft(surface.border, `${row.page}: ${surface.classes} hairline`).toBe("1px");
    expect.soft(surface.borderStyle, `${row.page}: ${surface.classes} hairline`).toBe("solid");
  }
  expect.soft(row.scrollWidth, `${row.page}: horizontal page overflow`).toBeLessThanOrEqual(row.viewport);
}

const pages = ["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"] as const;

async function selectionAppearance(target: Locator) {
  return target.evaluate(element => {
    const root = element as HTMLElement;
    const mark = root.querySelector<HTMLElement>(":scope > .vx-selection__mark");
    const surface = mark ?? root, css = getComputedStyle(surface), bounds = root.getBoundingClientRect();
    const resolve = (color: string) => {
      const probe = document.createElement("span"); probe.style.color = color; probe.style.display = "none"; root.append(probe);
      const resolved = getComputedStyle(probe).color; probe.remove(); return resolved;
    };
    const pseudo = ["::before", "::after"].map(name => {
      const style = getComputedStyle(root, name);
      return { name, content: style.content, display: style.display, width: style.width, height: style.height, background: style.backgroundColor };
    });
    // Layered rails, segmented marks and listbox choices lift the selected
    // item. The Home instance switcher still uses the flat selection fill.
    const layered = document.documentElement.matches('[data-inner-material="layered"]:not([data-high-contrast="true"])');
    const raised = layered && surface.matches(".vx-rail-list__item, .vx-selection__mark, .vx-select__option");
    const token = raised ? "--chip-raised" : "--fill-selected";
    return { classes: root.className, background: css.backgroundColor, token, selection: resolve(`var(${token})`),
      accentSoft: resolve("var(--accent-soft)"), bounds: bounds.toJSON(), mark: mark?.getBoundingClientRect().toJSON() ?? null,
      borderLeft: getComputedStyle(root).borderLeftWidth, shadow: css.boxShadow, pseudo };
  });
}

function checkSelection(row: Awaited<ReturnType<typeof selectionAppearance>>, label: string) {
  expect.soft(row.background, `${label}: resolved ${row.token}`).toBe(row.selection);
  if (row.token === "--chip-raised") expect.soft(row.shadow, `${label}: raised chip edge`).not.toBe("none");
  expect.soft(row.background, `${label}: no accent-soft selection`).not.toBe(row.accentSoft);
  expect.soft(row.borderLeft, `${label}: no 3px side border`).not.toBe("3px");
  if (row.mark) {
    expect.soft(Math.abs(row.mark.width - row.bounds.width), `${label}: mark fills button width`).toBeLessThanOrEqual(1);
    expect.soft(Math.abs(row.mark.height - row.bounds.height), `${label}: mark fills button height`).toBeLessThanOrEqual(1);
  }
  for (const pseudo of row.pseudo) if (pseudo.content !== "none" && pseudo.display !== "none")
    expect.soft(pseudo.width, `${label}: no 3px ${pseudo.name} side stripe`).not.toBe("3px");
}

for (const theme of ["dark", "light"] as const) {
  nativeTest(`R2-04 ${theme}: selected rows tabs sidebars and menu options retain selection fill on hover`, async ({ page }, info) => {
    nativeTest.setTimeout(90000);
    await page.setViewportSize({ width: 1440, height: 930 });
    await prepare(page, theme, false);
    const rows: { label: string; resting: Awaited<ReturnType<typeof selectionAppearance>>; hovered: Awaited<ReturnType<typeof selectionAppearance>> }[] = [];
    const inspect = async (label: string, target: Locator) => {
      await expect(target).toBeVisible();
      await page.mouse.move(1435, 100);
      const resting = await selectionAppearance(target);
      await target.hover();
      const hovered = await selectionAppearance(target);
      rows.push({ label, resting, hovered });
      checkSelection(resting, `${label} resting`); checkSelection(hovered, `${label} hovered`);
    };
    await page.locator("[data-home-picker]").click();
    const glassMenu = page.locator(".vx-instance-switcher-popup > .vx-launcher-popover__surface");
    await expect(glassMenu).toHaveCSS("opacity", "1");
    await inspect("glass menu option", glassMenu.locator('[role="option"][aria-selected="true"]'));
    await page.keyboard.press("Escape");
    await navigate(page, "accounts");
    await inspect("current account row", page.locator('.vx-account-row[data-selected="true"]'));
    await navigate(page, "settings");
    await inspect("settings sidebar", page.locator('.vx-settings-nav > button[data-selected]'));
    await page.locator(".vx-settings-nav").getByRole("button", { name: "下载", exact: true }).click();
    await expect(page.locator(".vx-settings-content")).toHaveCSS("opacity", "1");
    const field = page.locator(".vx-settings-content .vx-select__button").first();
    await field.click();
    const flatMenu = page.locator(".vx-listbox-popover:not(.vx-instance-switcher-popup) > .vx-listbox-surface.vx-glass-surface");
    await expect(flatMenu).toHaveCSS("opacity", "1");
    await inspect("flat menu option", flatMenu.locator('[role="option"][aria-selected="true"]'));
    await page.keyboard.press("Escape");
    await navigate(page, "library");
    await page.locator('.vx-instance-card[data-instance-id="fixture-world"] .vx-instance-card__select').click();
    await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
    await inspect("instance detail tab", page.locator('.vx-detail-selection > button[aria-selected="true"]'));
    await page.screenshot({ path: info.outputPath(`${theme}-selected-detail.png`), scale: "css" });
    await writeFile(info.outputPath("selection-fills.json"), JSON.stringify({ theme, rows }, null, 2));
  });
}
for (const theme of ["dark", "light"] as const) for (const width of [1050, 1440, 1920]) {
  nativeTest(`design matrix ${theme} ${width}: seven pages share buttons surfaces and content heading alignment`, async ({ page }, info) => {
    nativeTest.setTimeout(120000);
    await page.setViewportSize({ width, height: width === 1050 ? 720 : width === 1440 ? 930 : 1080 });
    const errors: string[] = []; page.on("pageerror", error => errors.push(error.message));
    await prepare(page, theme);
    const rows = [], fills = [];
    for (const id of pages) {
      if (id !== "home") await navigate(page, id);
      await page.mouse.move(width - 4, 100);
      const row = await readDesign(page, id); rows.push(row);
      await page.screenshot({ path: info.outputPath(`${theme}-${width}-${id}.png`), scale: "css" });
      checkDesign(row);
      if (theme === "dark" && id !== "home") {
        const reading = await readLargeReadingFills(page); fills.push({ page: id, ...reading });
        for (const surface of reading.rows)
          expect.soft(surface.allowedTokens.length, `${id}/${surface.classes}: page, panel, card, well or selection fill`).toBeGreaterThan(0);
      }
    }
    await writeFile(info.outputPath("design-audit.json"), JSON.stringify({ theme, width, rows, fills, errors }, null, 2));
    const headingXs = rows.filter(row => row.page !== "home").map(row => row.heading.anchorX);
    expect(headingXs).toHaveLength(6);
    expect(Math.max(...headingXs) - Math.min(...headingXs)).toBeLessThanOrEqual(.01);
    expect(errors).toEqual([]);
  });
}

nativeTest("R2-07 discovery details keeps its 720px width at 1440", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await prepare(page, "light", false);
  await navigate(page, "discover");
  await page.locator('.vx-project-card[data-project-id="design-fixture"] .vx-project-card__actions .vx-button--ghost').click();
  const dialog = page.locator(".vx-dialog.vx-project-details[open]");
  await expect(dialog).toHaveCSS("opacity", "1");
  const geometry = await dialog.evaluate(element => ({ bounds: element.getBoundingClientRect().toJSON(),
    cssWidth: getComputedStyle(element).width, radius: getComputedStyle(element).borderRadius }));
  await page.screenshot({ path: info.outputPath("discover-details-1440.png"), scale: "css" });
  await writeFile(info.outputPath("discover-details-geometry.json"), JSON.stringify(geometry, null, 2));
  expect(geometry.bounds.width).toBe(720);
});

for (const theme of ["dark", "light"] as const) {
  nativeTest(`R2-06 ${theme}: composited reading surfaces include both instance detail pages`, async ({ page }, info) => {
    nativeTest.setTimeout(90000);
    await page.setViewportSize({ width: 1440, height: 930 });
    await prepare(page, theme, false);
    const rows: { name: string; pixels: Awaited<ReturnType<typeof captureReadingSurface>>; fills: Awaited<ReturnType<typeof readLargeReadingFills>> }[] = [];
    const capture = async (name: string, selector: string) => {
      await expect(page.locator(selector).first()).toBeVisible();
      await page.mouse.move(1435, 100);
      const pixels = await captureReadingSurface(page, selector, info.outputPath(`${theme}-${name}.png`));
      const fills = await readLargeReadingFills(page);
      expect(fills.rows.length, `${name}: real reading surfaces`).toBeGreaterThan(0);
      if (theme === "dark") for (const surface of fills.rows)
        expect.soft(surface.allowedTokens.length, `${name}/${surface.classes}: allowed reading fill`).toBeGreaterThan(0);
      const result = { name, pixels, fills }; rows.push(result); return result;
    };
    await navigate(page, "library");
    const card = await capture("library-card", '.vx-instance-card[data-instance-id="fixture-world"]');
    await navigate(page, "settings");
    const panel = await capture("settings-panel", ".vx-settings-content.vx-panel");
    await navigate(page, "accounts");
    await expect(page.locator(".vx-appearance-preview canvas, .vx-appearance-preview .vx-appearance-placeholder").first()).toBeVisible();
    const preview = await capture("character-preview", ".vx-appearance-preview");
    expect.soft(preview.pixels.surface.medianBrightness - preview.pixels.page.medianBrightness, "preview is brighter than its page").toBeGreaterThan(0);
    const frosted = await page.evaluate(() => document.documentElement.dataset.panelMaterial === "frosted");
    if (frosted) {
      // Frosted panels take their light from the blurred world, so their
      // brightness order follows the world behind them. What must hold is that
      // the world's dot pattern never reaches the text: every patch is smooth.
      for (const surface of [card, panel])
        expect.soft(surface.pixels.surface.maximum - surface.pixels.surface.minimum, `${surface.name}: smooth frost`).toBeLessThanOrEqual(6);
      if (theme === "light")
        expect.soft(panel.pixels.surface.medianBrightness - panel.pixels.page.medianBrightness, "light panel minus page").toBeGreaterThanOrEqual(4);
    } else if (theme === "light") {
      expect.soft(panel.pixels.surface.medianBrightness - panel.pixels.page.medianBrightness, "light panel minus page").toBeGreaterThanOrEqual(4);
      expect.soft(card.pixels.surface.medianBrightness - panel.pixels.surface.medianBrightness, "light card minus panel").toBeGreaterThanOrEqual(4);
      expect.soft(preview.pixels.surface.medianBrightness - panel.pixels.surface.medianBrightness, "light preview minus panel").toBeGreaterThanOrEqual(4);
    }
    // The Library opens an instance in the sliding drawer (FX-14), so the
    // detail is read once the drawer and its content have come to rest.
    const settledDetail = async () => {
      await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
      await page.locator(".vx-detail-drawer").evaluate(drawer => Promise.all(
        [drawer, ...drawer.querySelectorAll(".vx-detail-workspace")].flatMap(element => element.getAnimations())
          .map(animation => animation.finished)));
    };
    await navigate(page, "library");
    await page.locator('.vx-instance-card[data-instance-id="fixture-world"] .vx-instance-card__select').click();
    await settledDetail();
    await capture("instance-detail", ".vx-detail-workspace");
    await page.locator(".vx-detail-header > button").first().click();
    await expect(page.locator(".vx-library-page")).toBeVisible();
    await page.locator('.vx-instance-card[data-instance-id="fixture-world-002"] .vx-instance-card__select').click();
    await settledDetail();
    await capture("second-instance-detail", ".vx-detail-workspace");
    await writeFile(info.outputPath("reading-surfaces.json"), JSON.stringify({ theme, rows,
      method: "Fixed 6x6 geometric patches; reject text/control/media overlap and DOM occlusion before reading pixels. No brightness-based candidate selection, recoloring or hidden content.",
      scope: "Visible explicit reading surfaces across the matrix and both default InstanceDetailPage drills; controls, icons, badges and unopened detail tabs are not large reading surfaces in this check." }, null, 2));
  });
}

async function keyboardReach(page: Page, selector: string) {
  const target = page.locator(selector);
  await expect(target).toBeVisible();
  for (let index = 0; index < 70; index++) {
    await page.keyboard.press("Tab");
    if (await target.evaluate(element => element === document.activeElement)) return;
  }
  await expect(target).toBeFocused();
}

nativeTest("R2-04 current accounts and selected instances expose their state on keyboard targets", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await prepare(page, "light", false);
  const secondSlot = page.locator('.vx-home-hotbar__slot[data-instance-id="fixture-world-002"]');
  await expect(secondSlot).toBeVisible();
  await secondSlot.click();
  await expect(page.locator(".vx-home__console-name")).toHaveText("合成测试世界 002");
  const currentSlot = page.locator('.vx-home-hotbar__slot[data-instance-id="fixture-world"]');
  await currentSlot.click();
  await expect(page.locator(".vx-home__console-name")).toHaveText("合成测试世界");
  await expect(secondSlot).not.toHaveAttribute("aria-current", "true");
  await expect(currentSlot).toHaveAttribute("aria-current", "true");
  await navigate(page, "library");
  const card = '.vx-instance-card[data-instance-id="fixture-world"] .vx-instance-card__select';
  await keyboardReach(page, card);
  await expect(page.locator(card)).toHaveAttribute("aria-current", "true");
  await expect(page.locator('.vx-instance-card[data-instance-id="fixture-world"]')).not.toHaveAttribute("aria-current", /.+/);
  await page.screenshot({ path: info.outputPath("library-current-keyboard.png"), scale: "css" });
  await navigate(page, "accounts");
  const accountSelector = '.vx-account-choice[aria-current="true"]';
  await expect(page.locator(accountSelector)).toBeEnabled();
  await keyboardReach(page, accountSelector);
  await expect(page.locator(accountSelector)).toHaveAccessibleName(/当前/);
  const countCalls = () => page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: { name: string }[] };
  }).__appearanceFixtures.calls.filter(call => call.name === "select_account").length);
  const before = await countCalls();
  await page.keyboard.press("Enter");
  expect(await countCalls()).toBe(before);
  await expect(page.locator(accountSelector)).toBeFocused();
  const appearance = await selectionAppearance(page.locator('.vx-account-row[data-selected="true"]'));
  const current = {
    label: await page.locator(accountSelector).getAttribute("aria-label"),
    current: await page.locator(accountSelector).getAttribute("aria-current"),
    selectedFill: appearance.background, token: appearance.selection,
  };
  await page.screenshot({ path: info.outputPath("account-current-keyboard.png"), scale: "css" });
  await writeFile(info.outputPath("current-semantics.json"), JSON.stringify({ current, selectionCallsBefore: before, selectionCallsAfter: await countCalls() }, null, 2));
});

for (const theme of ["dark", "light"] as const) for (const mode of ["forced-colors", "contrast-more", "reduced-transparency"] as const) {
  nativeTest(`R2-07 ${theme} ${mode}: layers retain geometry and opaque unblurred materials`, async ({ page }, info) => {
    nativeTest.setTimeout(120000);
    await page.setViewportSize({ width: 1440, height: 930 });
    await prepare(page, theme);
    const pageIds = ["library", "discover", "accounts"] as const;
    const baseline = [];
    for (const id of pageIds) { await navigate(page, id); baseline.push(await readDesign(page, id)); }
    if (mode === "forced-colors") await page.emulateMedia({ forcedColors: "active" });
    if (mode === "contrast-more") await page.emulateMedia({ contrast: "more" });
    // Keep the CDP session alive: a matchMedia-only shim does not activate CSS
    // media rules, and detaching the session clears the emulation override.
    const media = mode === "reduced-transparency" ? await page.context().newCDPSession(page) : null;
    if (media) await media.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-transparency", value: "reduce" }] });
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute(mode === "reduced-transparency" ? "data-reduced-transparency" : "data-high-contrast", "true");
    const query = mode === "forced-colors" ? "(forced-colors: active)" : mode === "contrast-more" ? "(prefers-contrast: more)" : "(prefers-reduced-transparency: reduce)";
    expect(await page.evaluate(query => matchMedia(query).matches, query)).toBe(true);
    await expect(page.locator(".vx-glass-provider")).toHaveAttribute("data-glass-mode", "fallback");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const degraded = [], materials = [];
    for (const id of pageIds) {
      await navigate(page, id);
      const row = await readDesign(page, id); degraded.push(row); checkDesign(row);
      const material = await page.evaluate(({ id, mode }) => {
        const rgba = (color: string) => {
          const canvas = document.createElement("canvas"); canvas.width = canvas.height = 1;
          const context = canvas.getContext("2d")!;
          context.clearRect(0, 0, 1, 1); context.fillStyle = color; context.fillRect(0, 0, 1, 1);
          return [...context.getImageData(0, 0, 1, 1).data];
        };
        const probe = document.createElement("span"); probe.style.display = "none";
        probe.style.color = mode === "forced-colors" ? "Canvas" : "var(--surface-overlay)"; document.body.append(probe);
        const expected = rgba(getComputedStyle(probe).color); probe.remove();
        const read = (element: Element) => {
          const css = getComputedStyle(element);
          return { classes: element.className, background: css.backgroundColor, rgba: rgba(css.backgroundColor),
            backdrop: css.backdropFilter, webkitBackdrop: css.getPropertyValue("-webkit-backdrop-filter"),
            bounds: element.getBoundingClientRect().toJSON() };
        };
        const glass = [...document.querySelectorAll<HTMLElement>(".vx-glass-surface")].filter(element => {
          const rect = element.getBoundingClientRect();
          return element.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && rect.width > 0 && rect.height > 0;
        }).map(read);
        const chrome = read(document.querySelector(".vx-window-chrome__bar")!);
        const panels = [...document.querySelectorAll(`[data-page-stage="${id}"] .vx-panel`)].map(read);
        return { page: id, expected, glass, chrome, panels };
      }, { id, mode });
      materials.push(material);
      if (id === "accounts") expect.soft(material.glass.length, `${mode}/${id}: destination lens fades on layer pages`).toBe(0);
      else expect.soft(material.glass.length, `${mode}/${id}: actual visible glass`).toBeGreaterThan(0);
      for (const surface of [...material.glass, material.chrome, ...material.panels]) {
        expect.soft(surface.rgba, `${mode}/${id}/${surface.classes}: opaque resolved fallback`).toEqual(material.expected);
        expect.soft(surface.rgba[3], `${mode}/${id}/${surface.classes}: opaque alpha`).toBe(255);
        expect.soft(surface.backdrop, `${mode}/${id}/${surface.classes}: no backdrop blur or refraction`).toBe("none");
      }
      await page.screenshot({ path: info.outputPath(`${mode}-${id}.png`), scale: "css" });
      const previous = baseline.find(value => value.page === id)!;
      // Forced colors uses the system scrollbar rather than the custom one.
      // Its viewport width can recenter the reading plane; preserve its inset.
      expect.soft(row.heading.inset, `${id} heading inset`).toBe(previous.heading.inset);
      expect.soft(row.heading.planeWidth, `${id} reading width`).toBe(previous.heading.planeWidth);
      expect.soft(row.heading.y, `${id} heading y`).toBe(previous.heading.y);
      // Forced colors pins the card More trigger visible on purpose
      // (library-grid.css, @media (forced-colors: active) .vx-instance-card__more);
      // the baseline shows it only on hover or focus, so it is not a geometry change.
      const buttonGeometry = (value: typeof row) => value.buttons
        .filter(button => mode !== "forced-colors" || !button.classes.includes("vx-instance-card__more"))
        .map(button => ({ text: button.text, height: button.height, radius: button.radius, icon: button.icon }));
      expect.soft(buttonGeometry(row), `${id} button geometry`).toEqual(buttonGeometry(previous));
    }
    const headingXs = degraded.map(row => row.heading.anchorX);
    expect(Math.max(...headingXs) - Math.min(...headingXs)).toBeLessThanOrEqual(.01);
    await writeFile(info.outputPath("degraded-geometry.json"), JSON.stringify({ theme, mode, query, baseline, degraded, materials }, null, 2));
    await media?.detach();
  });
}

async function navigate(page: Page, id: string) {
  if (id === "downloads" || id === "accounts") await openLayerPage(page, id);
  else await page.locator(`.vx-floating-nav [data-page="${id}"]`).click();
  await expect(page.locator(`[data-page-stage="${id}"]`)).toHaveCSS("opacity", "1");
}

nativeTest("R2-05 library primary controls are 38px pills with 16px icons", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { theme: "light", instanceCount: 2 });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await navigate(page, "library");
  const controls = await page.locator(".vx-library-commandbar__actions .vx-button").evaluateAll(elements => elements.map(element => {
    const style = getComputedStyle(element), bounds = element.getBoundingClientRect();
    const icon = element.querySelector(".vx-button__icon svg")?.getBoundingClientRect();
    return { text: element.textContent, height: bounds.height, radius: style.borderRadius, icon: icon ? { width: Math.round(icon.width * 100) / 100, height: Math.round(icon.height * 100) / 100 } : null };
  }));
  await writeFile(info.outputPath("library-primary-controls.json"), JSON.stringify(controls, null, 2));
  await page.screenshot({ path: info.outputPath("library-primary-controls.png"), scale: "css" });
  expect(controls).toHaveLength(2);
  for (const control of controls) {
    expect.soft(control.height).toBe(38);
    expect.soft(control.radius).toBe("999px");
    expect.soft(control.icon).toEqual({ width: 16, height: 16 });
  }
});
