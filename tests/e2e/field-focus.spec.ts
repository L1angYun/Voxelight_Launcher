import { expect, test, type Page, type Locator } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";
import { waitForHomeIntro } from "./helpers/navigation";
import { decodePng } from "./helpers/glass-pixel-probe.mjs";

test.use({ channel: "chromium", viewport: { width: 1280, height: 930 },
  launchOptions: { args: ["--use-angle=d3d11"], ignoreDefaultArgs: ["--enable-unsafe-swiftshader"] } });

test.afterEach(async ({ page }, info) => {
  const runtime = await page.evaluate(() => {
    const world = document.querySelector<HTMLElement>(".world-scene");
    const gl = world?.querySelector("canvas")?.getContext("webgl2");
    const debug = gl?.getExtension("WEBGL_debug_renderer_info");
    return { renderer: debug ? String(gl!.getParameter(debug.UNMASKED_RENDERER_WEBGL)) : null,
      dpr: devicePixelRatio, theme: document.documentElement.dataset.theme,
      effects: document.documentElement.dataset.effects, forcedColors: matchMedia("(forced-colors: active)").matches };
  });
  await writeFile(info.outputPath("browser-runtime.json"), JSON.stringify(runtime, null, 2));
  expect(runtime.renderer).toMatch(/Direct3D11|D3D11/);
  expect(runtime.renderer).not.toMatch(/swiftshader|llvmpipe|software|basic render/i);
  expect(runtime.dpr).toBe(1);
  expect(runtime.theme).toBe("light");
});

async function tabTo(page: Page, target: Locator) {
  for (let index = 0; index < 55; index++) {
    await page.keyboard.press("Tab");
    if (await target.evaluate(node => node === document.activeElement)) return;
  }
  await expect(target).toBeFocused();
}
async function start(page: Page, mode: "full" | "reduced" | "forced" | "lite", holdLoader = false) {
  if (mode === "reduced") await page.emulateMedia({ reducedMotion: "reduce" });
  if (mode === "forced") await page.emulateMedia({ forcedColors: "active" });
  await installLauncherFixture(page, { theme: "light", effects: mode === "lite" ? "lite" : "full", instanceCount: 2 });
  await page.addInitScript(holdLoader => {
    const host = window as unknown as { __TAURI_INTERNALS__: { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> }; __releaseLoader?: () => void };
    let release = () => {};
    const pending = new Promise<void>(resolve => { release = resolve; });
    host.__releaseLoader = release;
    const previous = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = (name, args) => name === "list_loader_versions"
      ? (holdLoader ? pending : Promise.resolve()).then(() => [{ id: "0.16.9", stable: true, recommended: true }]) : previous(name, args);
  }, holdLoader);
  await page.goto("/");
  await waitForHomeIntro(page);
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
}

for (const mode of ["full", "lite", "reduced"] as const) test(`create ${mode}: choosing a loader opens one field without moving the footer and its focus is not clipped`, async ({ page }, info) => {
  await start(page, mode);
  await page.locator(".vx-library-commandbar__actions").getByRole("button", { name: "创建实例", exact: true }).click();
  const dialog = page.locator(".vx-create-dialog[open]");
  await expect(dialog).toHaveCSS("opacity", "1");
  const footer = dialog.locator(".vx-create-footer");
  const footerTop = await footer.evaluate(node => node.getBoundingClientRect().top);
  await page.screenshot({ path: info.outputPath("create-collapsed.png") });
  // The loader choices are a card row: one compact choice, one field below it.
  await dialog.getByRole("radio", { name: "Fabric", exact: true }).click();
  const target = dialog.locator('[id$="-create-loader-version"]');
  await expect(target).toBeEnabled();
  await tabTo(page, target);
  await expect(target).toBeFocused();
  await expect.poll(() => dialog.locator(".vx-create-loader-slot").evaluate(node => node.getAnimations().length)).toBe(0);
  const focus = await target.evaluate(node => {
    // R9 spec §3.2 single focus ring: the flat select surface takes the
    // indicator border plus a 1px --field-focus shadow; its transparent
    // -2px outline is only the forced-colors fallback.
    const owner = node.closest(".vx-select")!, clip = node.closest(".vx-create-loader-slot__content")!;
    const surface = owner.querySelector(".vx-select__surface")!;
    const probe = document.createElement("span"); probe.style.color = "var(--accent-indicator)";
    document.body.append(probe);
    const indicator = getComputedStyle(probe).color; probe.remove();
    const bounds = surface.getBoundingClientRect(), clipBounds = clip.getBoundingClientRect(), style = getComputedStyle(surface);
    // The first layer is the 1px indicator ring; the field-mode contrast halo
    // (DL-01, transparent in Lite) follows it under the ring.
    const layers = style.boxShadow.split(/,(?![^(]*\))/).map(layer => layer.trim());
    const spreadOf = (layer: string | undefined) => /^(rgba?\([^)]*\)) 0px 0px 0px (\d+(?:\.\d+)?)px$/.exec(layer ?? "");
    const shadow = spreadOf(layers[0]);
    const spread = shadow ? parseFloat(shadow[2]) : 0;
    const halo = layers.slice(1).map(spreadOf);
    const haloSpread = halo.length === 1 && halo[0] ? parseFloat(halo[0][2]) : null;
    // Outer extent of whatever paints outside the surface box.
    const ring = Math.max(spread, haloSpread ?? 0, parseFloat(style.outlineWidth) + parseFloat(style.outlineOffset));
    const clippingAncestors = [];
    for (let parent = surface.parentElement; parent; parent = parent.parentElement) {
      const css = getComputedStyle(parent), rect = parent.getBoundingClientRect();
      const clearance = [];
      if (["hidden", "auto", "scroll", "clip"].includes(css.overflowX)) clearance.push(bounds.left - rect.left, rect.right - bounds.right);
      if (["hidden", "auto", "scroll", "clip"].includes(css.overflowY)) clearance.push(bounds.top - rect.top, rect.bottom - bounds.bottom);
      if (clearance.length) clippingAncestors.push({ className: parent.className, clearance });
    }
    return { indicator, boxShadow: style.boxShadow, shadowColor: shadow?.[1] ?? null, spread, haloSpread,
      borderStyle: style.borderTopStyle, borderWidth: style.borderTopWidth, borderColor: style.borderTopColor,
      width: parseFloat(style.borderTopWidth) + spread + "px",
      outline: { style: style.outlineStyle, width: style.outlineWidth, offset: style.outlineOffset, color: style.outlineColor }, ring,
      clippingAncestors,
      clearance: [bounds.left - clipBounds.left, clipBounds.right - bounds.right, bounds.top - clipBounds.top, clipBounds.bottom - bounds.bottom] };
  });
  const footerAfter = await footer.evaluate(node => node.getBoundingClientRect().top);
  await page.screenshot({ path: info.outputPath("create-loader-keyboard-focus.png") });
  await writeFile(info.outputPath("field-focus.json"), JSON.stringify({ mode, footerTop, footerAfter, focus }, null, 2));
  // The right column scrolls, so opening the loader field never pushes the footer away.
  expect.soft(Math.abs(footerAfter - footerTop), "the footer stays put").toBeLessThanOrEqual(1);
  expect.soft(focus.borderStyle).toBe("solid");
  expect.soft(focus.borderWidth).toBe("1px");
  expect.soft(focus.borderColor, "focused surface border resolves the indicator").toBe(focus.indicator);
  expect.soft(focus.shadowColor, "focus ring shadow resolves the indicator").toBe(focus.indicator);
  expect.soft(focus.spread).toBe(1);
  // One visible 2px ring: the 1px indicator border and the 1px field shadow.
  expect.soft(focus.width).toBe("2px");
  expect.soft(focus.outline).toEqual({ style: "solid", width: "2px", offset: "-2px", color: "rgba(0, 0, 0, 0)" });
  // The field halo runs 1px past that ring, so nothing may clip the outer 2px.
  expect.soft(focus.haloSpread, "one field halo layer under the ring").toBe(2);
  expect.soft(focus.ring).toBe(2);
  for (const clearance of focus.clearance) expect.soft(clearance).toBeGreaterThanOrEqual(focus.ring);
  for (const ancestor of focus.clippingAncestors) for (const clearance of ancestor.clearance)
    expect.soft(clearance, `Focus ring clipped by ${ancestor.className}`).toBeGreaterThanOrEqual(focus.ring);
});

for (const mode of ["reduced", "forced"] as const) test(`search ${mode}: library and discover expose matching keyboard focus rings`, async ({ page }, info) => {
  await start(page, mode);
  const expectedColor = await page.evaluate(mode => {
    const probe = document.createElement("span");
    probe.style.color = mode === "forced" ? "Highlight" : "var(--accent-indicator)";
    document.body.append(probe);
    try { return getComputedStyle(probe).color; } finally { probe.remove(); }
  }, mode);
  expect(expectedColor).not.toBe("");
  expect(expectedColor).not.toBe("rgba(0, 0, 0, 0)");
  const results = [];
  for (const name of ["library", "discover"]) {
    if (name === "discover") {
      await page.locator('.vx-floating-nav [data-page="discover"]').click();
      await expect(page.locator('[data-page-stage="discover"]')).toHaveCSS("opacity", "1");
    }
    // L-05 and L-08 share one SearchField; the field paints the ring, not a
    // page-local .vx-search wrapper.
    // L-07 mounts the closed create dialog inside the Library page too, with the
    // same field class; the toolbar owns the page search.
    const container = page.locator(name === "library" ? ".vx-library-commandbar .vx-search-field" : ".vx-discover-search-form .vx-search-field");
    const input = container.locator(".vx-search-field__input");
    await tabTo(page, input);
    const style = await container.evaluate(node => {
      const css = getComputedStyle(node);
      const firstShadow = css.boxShadow.split(/,(?![^(]*\))/)[0]?.trim() ?? "";
      return { outlineStyle: css.outlineStyle, outlineWidth: css.outlineWidth, outlineColor: css.outlineColor,
        borderTopColor: css.borderTopColor, borderTopWidth: css.borderTopWidth,
        boxShadow: css.boxShadow, firstShadow };
    });
    results.push({ name, ...style });
    await page.screenshot({ path: info.outputPath(`${name}-search-focus.png`) });
    if (mode === "forced") {
      expect.soft(style.outlineStyle).toBe("solid");
      expect.soft(style.outlineWidth).toBe("2px");
      expect.soft(style.outlineColor, `${name} must resolve the system Highlight color`).toBe(expectedColor);
    } else {
      // In the calm tier the shared field draws the R9 ring: a 1 px indicator
      // border and a 1 px --field-focus shadow; no outline.
      expect.soft(style.borderTopColor, `${name} must resolve the indicator color`).toBe(expectedColor);
      expect.soft(style.borderTopWidth).toBe("1px");
      expect.soft(style.firstShadow, `${name} must draw the 1px field ring`).toBe(`${expectedColor} 0px 0px 0px 1px`);
    }
  }
  let lattice = null;
  if (mode === "forced") {
    await page.locator('.vx-floating-nav [data-page="library"]').click();
    await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
    const card = page.locator('.vx-instance-card[data-instance-id="fixture-world"]');
    await tabTo(page, card.locator(".vx-instance-card__select"));
    const frame = card.locator(":scope > .vx-lattice-frame");
    await expect(frame).toHaveAttribute("data-focused", "true");
    await expect(frame).toHaveAttribute("data-selected", "true");
    lattice = await frame.evaluate(element => ({ outlineColor: getComputedStyle(element).outlineColor,
      outlineStyle: getComputedStyle(element).outlineStyle, outlineWidth: getComputedStyle(element).outlineWidth,
      visible: (element as HTMLElement).checkVisibility({ opacityProperty: true, visibilityProperty: true }) }));
    expect.soft(lattice.visible).toBe(true);
    expect.soft(lattice.outlineStyle).toBe("solid");
    expect.soft(lattice.outlineWidth).toBe("2px");
    expect.soft(lattice.outlineColor).toBe(expectedColor);
    await page.screenshot({ path: info.outputPath("library-lattice-system-focus.png"), scale: "css" });
  }
  await writeFile(info.outputPath("search-focus.json"), JSON.stringify({ mode, expectedColor, results, lattice }, null, 2));
  expect(results[0].borderTopColor).toBe(results[1].borderTopColor);
  expect(results[0].boxShadow).toBe(results[1].boxShadow);
  if (mode === "forced") expect(results[0].outlineColor).toBe(results[1].outlineColor);
});

test("M4 collapsed loader version slot paints no label pixels at 1280px", async ({ page }, info) => {
  await start(page, "full");
  await page.locator(".vx-library-commandbar__actions").getByRole("button", { name: "创建实例", exact: true }).click();
  const dialog = page.locator(".vx-create-dialog[open]");
  await expect(dialog).toHaveCSS("opacity", "1");
  const slot = dialog.locator(".vx-create-loader-slot");
  const label = slot.locator('label[for$="-create-loader-version"]');
  await expect(label).toHaveCount(1);
  // The loader group sits below the 240 px version well at 720; bring it into
  // the body's scrollport before sampling its pixels.
  await dialog.locator(".vx-create-loader-group").scrollIntoViewIfNeeded();
  // Freeze only the animated backdrop, leaving all form styles and the real
  // clipping hierarchy intact. Hiding the label must not change its geometry.
  await page.addStyleTag({ content: ".world-scene canvas, .vx-glass-canvas { visibility:hidden!important }" });
  const measure = async (state: string) => {
    await expect.poll(() => slot.evaluate(node => node.getAnimations({ subtree: true }).length)).toBe(0);
    const clip = await label.evaluate(element => {
      const bounds = element.getBoundingClientRect();
      const x = Math.floor(bounds.left), y = Math.floor(bounds.top);
      return { x, y, width: Math.ceil(bounds.right) - x, height: Math.ceil(bounds.bottom) - y };
    });
    expect(clip.width).toBeGreaterThan(0);
    expect(clip.height).toBeGreaterThan(0);
    const screenshot = async (suffix: string) => decodePng(await page.screenshot({
      path: info.outputPath(`loader-label-${state}-${suffix}.png`), clip, scale: "css",
    }));
    const normal = await screenshot("normal");
    const mask = await page.addStyleTag({ content: '.vx-create-loader-slot label[for$="-create-loader-version"] { visibility:hidden!important }' });
    const hidden = await screenshot("hidden");
    await mask.evaluate(element => element.parentNode?.removeChild(element));
    let changed = 0;
    for (let at = 0; at < normal.pixels.length; at += 4) {
      if ([0, 1, 2].some(channel => normal.pixels[at + channel] !== hidden.pixels[at + channel])) changed++;
    }
    return { clip, changed };
  };
  await expect(slot).toHaveAttribute("data-expanded", "false");
  const collapsed = await measure("collapsed");
  await dialog.getByRole("radio", { name: "Fabric", exact: true }).click();
  await expect(slot).toHaveAttribute("data-expanded", "true");
  await dialog.locator(".vx-create-loader-group").scrollIntoViewIfNeeded();
  const expanded = await measure("expanded");
  await writeFile(info.outputPath("loader-label-pixels.json"), JSON.stringify({ collapsed, expanded }, null, 2));
  expect(expanded.changed, "positive control: the expanded label paints visible text").toBeGreaterThan(0);
  expect(collapsed.changed, "the collapsed label must contribute no pixels").toBe(0);
});

test("M4 loading status keeps its twelve-pixel inset inside the loader Select", async ({ page }, info) => {
  await start(page, "full", true);
  await page.locator(".vx-library-commandbar__actions").getByRole("button", { name: "创建实例", exact: true }).click();
  const dialog = page.locator(".vx-create-dialog[open]");
  await expect(dialog).toHaveCSS("opacity", "1");
  await dialog.getByRole("radio", { name: "Fabric", exact: true }).click();
  const status = dialog.locator(".vx-create-loader-status");
  await expect(status).toHaveText(/加载/);
  await expect(status).not.toHaveClass(/sr-only/);
  await expect.poll(() => dialog.locator(".vx-create-loader-slot").evaluate(node => node.getAnimations().length)).toBe(0);
  const geometry = await status.evaluate(node => {
    const select = node.parentElement!.querySelector(".vx-select")!;
    const label = node.parentElement!.querySelector("label")!;
    const bounds = node.getBoundingClientRect(), selectBounds = select.getBoundingClientRect();
    return { status: bounds.toJSON(), select: selectBounds.toJSON(), label: label.getBoundingClientRect().toJSON(),
      insetLeft: bounds.left - selectBounds.left, insetBottom: selectBounds.bottom - bounds.bottom };
  });
  await writeFile(info.outputPath("loader-status-inset.json"), JSON.stringify(geometry, null, 2));
  await page.screenshot({ path: info.outputPath("loader-status-pending.png"), scale: "css" });
  expect.soft(geometry.insetLeft).toBeCloseTo(12, 1);
  expect.soft(geometry.insetBottom).toBeCloseTo(12, 1);
  expect.soft(geometry.status.top).toBeGreaterThanOrEqual(geometry.label.bottom);
  await page.evaluate(() => (window as unknown as { __releaseLoader: () => void }).__releaseLoader());
  await expect(dialog.locator('[id$="-create-loader-version"]')).toBeEnabled();
  await expect(status).toHaveClass(/sr-only/);
});
