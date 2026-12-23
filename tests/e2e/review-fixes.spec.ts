// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";
import { decodePng } from "./helpers/glass-pixel-probe.mjs";
import { captureGlassInterior, installGlassFrameFreeze } from "./helpers/glass-interior-probe";

test.use({ viewport: { width: 1280, height: 720 }, channel: "chromium", launchOptions: { args: ["--use-angle=d3d11"] } });

test.afterEach(async ({ page }, info) => {
  const runtime = await page.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>(".world-scene__canvas");
    const gl = canvas?.getContext("webgl2");
    const extension = gl?.getExtension("WEBGL_debug_renderer_info");
    return { renderer: extension ? String(gl!.getParameter(extension.UNMASKED_RENDERER_WEBGL)) : null,
      world: { ...(document.querySelector<HTMLElement>(".world-scene")?.dataset ?? {}) } };
  }).catch(() => ({ renderer: null, world: {} }));
  await writeFile(info.outputPath("runtime.json"), JSON.stringify(runtime, null, 2));
});

type HomeSample = { at: number; identityY: number | null; selectorY: number | null; stageOpacity: number | null;
  titleOpacity: number | null; statusOpacity: number | null; statusText: string | null; cancelOpacity: number | null; cancelDisabled: boolean | null };

async function prepareHome(page: Page, effects: "full" | "lite" = "full", reduced = false) {
  if (reduced) await page.emulateMedia({ reducedMotion: "reduce" });
  await installLauncherFixture(page, { effects, instanceCount: 2, launchDelay: 3000 });
  await page.goto("/");
  await expect(page.locator(".vx-home")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await expect(page.locator(".vx-home__identity")).toHaveCSS("opacity", "1");
}

async function sampleHomeClick(page: Page, trigger: string, duration = 750): Promise<HomeSample[]> {
  await page.evaluate(({ trigger, duration }) => {
    const host = window as unknown as { __reviewHomeTrace: Promise<HomeSample[]> };
    host.__reviewHomeTrace = new Promise(resolve => {
      const rows: HomeSample[] = [];
      const sample = (start: number) => {
        const identity = document.querySelector(".vx-home__identity");
        // L-03 moved the instance selector into the dock's shared switcher
        // trigger; it must stay locked to the title while the capsule swaps.
        const selector = document.querySelector("[data-home-picker]");
        const stage = document.querySelector('[data-page-stage="home"]');
        const title = identity?.querySelector("h1");
        const status = document.querySelector(".vx-launch-console__status-line");
        const cancel = [...document.querySelectorAll<HTMLButtonElement>(".vx-launch-console__launch-wrap button")].find(button => button.textContent?.includes("取消准备"));
        rows.push({ at: performance.now() - start, identityY: identity?.getBoundingClientRect().y ?? null,
          selectorY: selector?.getBoundingClientRect().y ?? null, stageOpacity: stage ? Number(getComputedStyle(stage).opacity) : null,
          titleOpacity: title ? Number(getComputedStyle(title).opacity) : null, statusOpacity: status ? Number(getComputedStyle(status).opacity) : null,
          statusText: status?.querySelector(".vx-launch-console__status-text")?.textContent ?? null,
          cancelOpacity: cancel ? Number(getComputedStyle(cancel).opacity) : null,
          cancelDisabled: cancel ? cancel.getAttribute("aria-disabled") === "true" : null });
      };
      const clicked = (event: Event) => {
        if (!(event.target instanceof Element) || !event.target.closest(trigger)) return;
        document.removeEventListener("click", clicked, true);
        const start = performance.now(); sample(start);
        const frame = () => { sample(start); if (performance.now() - start < duration) requestAnimationFrame(frame); else resolve(rows); };
        requestAnimationFrame(frame);
      };
      document.addEventListener("click", clicked, true);
    });
  }, { trigger, duration });
  await page.locator(trigger).click();
  return page.evaluate(() => (window as unknown as { __reviewHomeTrace: Promise<HomeSample[]> }).__reviewHomeTrace);
}

test("review B: launch title and selector stay anchored while status and cancel appear smoothly", async ({ page }, info) => {
  await prepareHome(page);
  const rows = await sampleHomeClick(page, "button[data-launch-primary]");
  await writeFile(info.outputPath("launch-motion.json"), JSON.stringify(rows, null, 2));
  const first = rows[0], last = rows.at(-1)!;
  expect(Math.abs(last.identityY! - first.identityY!)).toBeLessThan(1);
  expect(Math.abs(last.selectorY! - first.selectorY!)).toBeLessThan(1);
  const drift = rows.filter(row => row.identityY !== null && row.selectorY !== null)
    .map(row => Math.abs((row.identityY! - first.identityY!) - (row.selectorY! - first.selectorY!)));
  expect.soft(Math.max(...drift), "title and selector must remain locked in position").toBeLessThan(2);
  // The status line fades over the same 120 ms edge. A frame-starved launch can
  // leave only one sample before the swap lands, so accept any value strictly
  // between hidden and fully opaque as the observed intermediate.
  expect.soft(rows.some(row => row.statusOpacity !== null && row.statusOpacity > .01 && row.statusOpacity < 1), "status has an opacity intermediate").toBe(true);
  // The line keeps the words it had until the launch's figures replace them,
  // and changes its words only while it cannot be seen.
  const swaps = rows.slice(1).filter((row, index) => row.statusText !== rows[index].statusText);
  expect.soft(swaps.every(row => (row.statusOpacity ?? 0) < .05), `the line changes its words only while hidden: ${JSON.stringify(swaps)}`).toBe(true);
  expect.soft(swaps.length, "the words change once, from what the line said to the figures").toBe(1);
  expect(rows.some(row => row.cancelDisabled === true)).toBe(true);
  expect(rows.some(row => row.cancelDisabled === false)).toBe(true);
  // R9 spec §3.1: a disabled primary keeps opacity 1 (the home.css launch guard
  // included), so the short cancel guard never dims the white-on-accent label
  // and enabling cancel cannot snap its own opacity.
  expect.soft(rows.filter(row => row.cancelOpacity !== null).map(row => row.cancelOpacity), "cancel keeps full opacity through its guard and once enabled")
    .toEqual(rows.filter(row => row.cancelOpacity !== null).map(() => 1));
  await page.screenshot({ path: info.outputPath("launch-preparing.png") });
});

test("review B: returning home keeps glass ancestors opaque and reveals non-glass text", async ({ page }, info) => {
  await prepareHome(page);
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  const rows = await sampleHomeClick(page, '.vx-floating-nav [data-page="home"]');
  await writeFile(info.outputPath("home-return.json"), JSON.stringify(rows, null, 2));
  const visible = rows.filter(row => row.stageOpacity !== null);
  expect(visible.length).toBeGreaterThan(5);
  expect.soft(visible.every(row => row.stageOpacity === 1), "home stage must never form a fading backdrop root").toBe(true);
  expect.soft(visible.some(row => row.titleOpacity !== null && row.titleOpacity > .01 && row.titleOpacity < .99), "return reveal belongs to text").toBe(true);
});

/** An opacity, held or still running, on anything around the dock's glass cuts
 * the glass off from the world: it loses its frost and refracts grey. */
const fadesAroundGlass = (page: Page) => page.evaluate(() => {
  const glass = [...document.querySelectorAll(":is(.vx-home__dock-wrap, .vx-home-hotbar) *")].filter(node => [undefined, "::before"].some(part => {
    const style = getComputedStyle(node, part);
    return style.backdropFilter !== "none" && (!part || style.content !== "none");
  }));
  const around = new Set<Element>();
  for (const pane of glass) for (let node = pane.parentElement; node; node = node.parentElement) around.add(node);
  return document.getAnimations().flatMap(animation => {
    const effect = animation.effect as KeyframeEffect;
    return !effect.pseudoElement && around.has(effect.target!) && effect.getKeyframes().some(frame => "opacity" in frame)
      ? [`${(animation as CSSAnimation).animationName ?? "script"} on ${effect.target!.className}`] : [];
  });
});

async function averageColour(page: Page, selector: string) {
  const { width, height, pixels } = decodePng(await page.locator(selector).screenshot());
  const sum = [0, 0, 0];
  let count = 0;
  // The ring between the icon and the rim is bare glass.
  for (let y = 0; y < height; y += 1) for (let x = 0; x < width; x += 1) {
    const away = Math.hypot(x + .5 - width / 2, y + .5 - height / 2) / width;
    if (away < .3 || away > .4) continue;
    count += 1;
    for (let channel = 0; channel < 3; channel += 1) sum[channel] += pixels[(y * width + x) * 4 + channel];
  }
  return sum.map(value => value / count);
}

for (const theme of ["light", "dark"] as const) {
  test(`review B: returning home leaves the dock's glass its background in ${theme}`, async ({ page }) => {
    await installLauncherFixture(page, { effects: "full", theme, instanceCount: 2 });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    await expect(page.locator(".vx-home__identity")).toHaveCSS("opacity", "1");
    const before = await averageColour(page, ".vx-home__folder");
    await page.locator('.vx-floating-nav [data-page="library"]').click();
    await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
    // Hold the return where it can be looked at.
    await page.addStyleTag({ content: ".vx-home *, .vx-home *::before { animation-play-state: paused !important; }" });
    await page.locator('.vx-floating-nav [data-page="home"]').click();
    await expect(page.locator(".vx-home__folder")).toBeVisible();
    expect(await fadesAroundGlass(page)).toEqual([]);
    const reveals = await page.evaluate(() => document.getAnimations()
      .filter(animation => (animation as CSSAnimation).animationName === "vx-home-content-reveal").length);
    expect(reveals, "the dock still arrives softly").toBeGreaterThan(5);
    await page.evaluate(() => document.getAnimations().forEach(animation => { try { animation.finish(); } catch { animation.cancel(); } }));
    const after = await averageColour(page, ".vx-home__folder");
    // The world behind keeps moving; grey is at least twice this far away.
    for (const channel of [0, 1, 2]) expect(Math.abs(after[channel] - before[channel])).toBeLessThan(28);
  });
}

test("review B: the folder button never turns grey while the dock first appears", async ({ page }) => {
  await page.addInitScript(() => {
    const seen: string[] = [];
    (window as unknown as { __folderGlass: string[] }).__folderGlass = seen;
    const look = () => {
      const dock = document.querySelector(".vx-home__dock-wrap"), folder = document.querySelector(".vx-home__folder");
      if (dock && folder && getComputedStyle(dock).opacity !== "1") seen.push(getComputedStyle(folder).backdropFilter);
      if (document.documentElement.dataset.worldIntro !== "off") requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
  });
  await installLauncherFixture(page, { effects: "full", instanceCount: 2 });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const seen = await page.evaluate(() => (window as unknown as { __folderGlass: string[] }).__folderGlass);
  expect(seen.length).toBeGreaterThan(0);
  expect(seen.filter(value => value.includes("url("))).toEqual([]);
  await expect(page.locator(".vx-home__folder")).toHaveCSS("backdrop-filter", /url\(/);
});

test("review B: a returned-home picker hides the title and restores it on every close path", async ({ page }, info) => {
  await prepareHome(page);
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  await page.locator('.vx-floating-nav [data-page="home"]').click();
  // L-03: the Home picker is the shared InstanceSwitcher trigger; the menu is
  // its popover and the world title hides through data-picker-open.
  const identity = page.locator(".vx-home__identity"), picker = page.locator("[data-home-picker]");
  const popup = page.locator(".vx-instance-switcher-popup");
  const surface = popup.locator(":scope > .vx-launcher-popover__surface");
  await expect(identity).toHaveCSS("opacity", "1");
  for (const close of ["escape", "outside", "select"] as const) {
    await picker.click();
    await expect(page.getByRole("listbox", { name: "实例", exact: true })).toBeVisible();
    await expect(surface).toHaveCSS("opacity", "1");
    await expect.soft(identity).toHaveCSS("opacity", "0");
    const title = await identity.boundingBox(), surfaceBox = await surface.boundingBox(), trigger = await picker.boundingBox();
    expect.soft(title!.width, "the hidden title keeps its layout box").toBeGreaterThan(0);
    expect.soft(surfaceBox!.y + surfaceBox!.height, "the menu opens above the picker").toBeLessThanOrEqual(trigger!.y + .1);
    if (close === "escape") { await page.screenshot({ path: info.outputPath("picker-returned-home.png") }); await page.keyboard.press("Escape"); }
    else if (close === "outside") await page.mouse.click(1100, 180);
    else await popup.locator('[role="option"]').nth(1).click();
    await expect(picker).toHaveAttribute("aria-expanded", "false");
    await expect(identity).toHaveCSS("opacity", "1");
  }
});

test("S2 picker keeps the title covered through the menu exit and restores it for keyboard closure", async ({ page }, info) => {
  await prepareHome(page);
  const picker = page.locator("[data-home-picker]"), identity = page.locator(".vx-home__identity");
  const popup = page.locator(".vx-instance-switcher-popup");
  const surface = popup.locator(":scope > .vx-launcher-popover__surface");
  const results = [];
  for (const mode of ["pointer", "Escape", "focus-out", "Enter"] as const) {
    await picker.click();
    await expect(identity).toHaveCSS("opacity", "0");
    await expect(surface).toHaveCSS("opacity", "1");
    // Each close path starts from the control that owns it in the new switcher:
    // a focus move out of the menu, an option for Enter, and the search for Esc.
    if (mode === "Enter") await popup.locator('[role="option"]').first().focus();
    await page.evaluate(mode => {
      type Frame = { at: number; menuOpacity: number; identityOpacity: number; menuPresent: boolean };
      const host = window as unknown as { __pickerCloseFrames: Promise<Frame[]> };
      host.__pickerCloseFrames = new Promise(resolve => {
        document.addEventListener(mode === "pointer" ? "pointerdown" : mode === "focus-out" ? "focusout" : "keydown", () => {
          const start = performance.now(), rows: Frame[] = [];
          const frame = () => {
            const menu = document.querySelector<HTMLElement>(".vx-instance-switcher-popup > .vx-launcher-popover__surface");
            const title = document.querySelector<HTMLElement>(".vx-home__identity")!;
            rows.push({ at: performance.now() - start, menuOpacity: menu ? Number(getComputedStyle(menu).opacity) : 0,
              identityOpacity: Number(getComputedStyle(title).opacity), menuPresent: Boolean(menu) });
            if (performance.now() - start < 300) requestAnimationFrame(frame); else resolve(rows);
          };
          requestAnimationFrame(frame);
        }, { once: true, capture: true });
      });
    }, mode);
    if (mode === "pointer") await page.mouse.click(1100, 180);
    else if (mode === "focus-out") await page.locator('button[data-page="home"]').focus();
    else await page.keyboard.press(mode);
    const rows = await page.evaluate(() => (window as unknown as { __pickerCloseFrames: Promise<{ at: number; menuOpacity: number; identityOpacity: number; menuPresent: boolean }[]> }).__pickerCloseFrames);
    results.push({ mode, rows });
    expect(rows.length).toBeGreaterThan(1);
    await page.screenshot({ path: info.outputPath(`picker-closed-${mode}.png`), scale: "css" });
    expect.soft(rows.some(row => row.menuOpacity > .05)).toBe(true);
    if (mode === "pointer") {
      // The title may start its 80 ms return in parallel with the menu exit (the
      // new switcher's cross-fade), but it must never sit visible under a fully
      // opaque menu.
      expect.soft(rows.filter(row => row.menuOpacity > .9).every(row => row.identityOpacity < .05)).toBe(true);
    } else expect.soft(rows.filter(row => row.menuOpacity <= .05).every(row => row.identityOpacity > .05), "keyboard close must not leave a blank presentation frame").toBe(true);
    await expect(identity).toHaveCSS("opacity", "1");
    if (mode === "Escape" || mode === "Enter") await expect(picker).toBeFocused();
    if (mode === "focus-out") await expect(picker).not.toBeFocused();
  }
  await writeFile(info.outputPath("picker-exit-frames.json"), JSON.stringify(results, null, 2));
});

test("R2-10 light lens selector has a readable left boundary against its adjacent background", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { theme: "light" });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  // L-03: the old Select glass became the shared switcher trigger in the dock.
  // It keeps the control lens boundary; in full glass the dock is a container,
  // so the picker refracts the dock's own frost layer (glass.css, home.css).
  const selector = page.locator(".vx-home__picker-glass");
  await expect(selector).toHaveAttribute("data-glass-refraction", "curvature");
  await page.mouse.move(1420, 910);
  const geometry = await selector.evaluate(element => {
    const matchedRules: { selector: string; shadow: string; groups: string[]; source: string | null }[] = [];
    for (const sheet of document.styleSheets) {
      const visit = (rules: CSSRuleList, groups: string[] = []) => {
        for (const rule of rules) {
          if (rule instanceof CSSStyleRule && rule.style.getPropertyValue("box-shadow") && element.matches(rule.selectorText))
            matchedRules.push({ selector: rule.selectorText, shadow: rule.style.getPropertyValue("box-shadow"), groups,
              source: (sheet.ownerNode as Element | null)?.getAttribute?.("data-vite-dev-id") ?? sheet.href });
          if ("cssRules" in rule) visit((rule as CSSGroupingRule).cssRules, [...groups, "name" in rule ? String(rule.name) : rule.cssText.split("{")[0]]);
        }
      };
      visit(sheet.cssRules);
    }
    const css = getComputedStyle(element);
    return { bounds: element.getBoundingClientRect().toJSON(), clip: (element as HTMLElement).style.clipPath,
      shadow: css.boxShadow, inline: element.getAttribute("style"), matchedRules,
      secondary: css.getPropertyValue("--text-secondary"), raised: css.getPropertyValue("--shadow-3"),
      variant: element.getAttribute("data-glass-variant"),
      // DL-04: a dynamic lens refracts in its optic child, a static one on the surface itself.
      backdrop: getComputedStyle(element.querySelector(":scope > .vx-glass-surface__optic") ?? element).backdropFilter,
      dispersion: Number(css.getPropertyValue("--vx-lens-dispersion")),
      refraction: Number(css.getPropertyValue("--vx-lens-refraction")),
      boundary: css.getPropertyValue("--vx-lens-boundary"), borderStrong: css.getPropertyValue("--border-strong"),
      glassControlBoundary: css.getPropertyValue("--glass-control-boundary"),
      boundaryStrokeWidth: element.querySelector("[data-vx-boundary]")?.getAttribute("stroke-width"),
      boundaryStroke: element.querySelector("[data-vx-boundary]") ? getComputedStyle(element.querySelector("[data-vx-boundary]")!).stroke : null };
  });
  const image = decodePng(await page.screenshot({ path: info.outputPath("light-selector-boundary.png"), scale: "css" }));
  const pixel = (x: number, y: number) => {
    const offset = (y * image.width + x) * 4; return [...image.pixels.subarray(offset, offset + 3)];
  };
  const luminance = (rgb: number[]) => rgb.map(value => {
    const s = value / 255; return s <= .04045 ? s / 12.92 : ((s + .055) / 1.055) ** 2.4;
  }).reduce((sum, value, index) => sum + value * [.2126, .7152, .0722][index], 0);
  const contrast = (a: number[], b: number[]) => {
    const x = luminance(a), y = luminance(b); return (Math.max(x, y) + .05) / (Math.min(x, y) + .05);
  };
  const r = geometry.bounds, radius = r.height / 2, rows = [];
  // DL-04: the material silhouette is flush with the layout box (the optic is outset 3px and
  // insets its contour by the same 3px). Inspect the fixed middle nine rows of its left arc,
  // away from icons/text; retain every edge pixel.
  for (let dy = -4; dy <= 4; dy++) {
    const y = Math.round(r.y + r.height / 2 + dy);
    const edgeX = r.x + radius - Math.sqrt(radius ** 2 - dy ** 2);
    // A 22px background lattice dot can land on a single reference pixel;
    // the adjacent background is the per-channel median of the five pixels
    // ending at the former single reference (edge - 3px).
    const run = [7, 6, 5, 4, 3].map(offset => pixel(Math.floor(edgeX) - offset, y));
    const median = [0, 1, 2].map(channel => run.map(rgb => rgb[channel]).sort((a, b) => a - b)[2]);
    const background = { x: Math.floor(edgeX) - 3, y, rgb: median, run };
    const strip = [];
    for (let x = Math.floor(edgeX) - 1; x <= Math.ceil(edgeX) + 2; x++) {
      const rgb = pixel(x, y); strip.push({ x, y, rgb, contrast: contrast(rgb, background.rgb) });
    }
    rows.push({ dy, edgeX, background, strip, maximumContrast: Math.max(...strip.map(sample => sample.contrast)) });
  }
  await writeFile(info.outputPath("light-selector-boundary.json"), JSON.stringify({ geometry, rows }, null, 2));
  expect(geometry.variant).toBe("control");
  // Glass on glass: the picker's optic refracts the dock's frost, which lies
  // beside it rather than above it (R12). The readable contour is the lens's.
  expect(geometry.backdrop).toContain("url(");
  expect(geometry.refraction).toBe(.9);
  expect(geometry.dispersion).toBe(1.15); // DL-04 level table: small lenses show visible dispersion
  expect(geometry.boundaryStrokeWidth).toBe("2");
  // Owner requirement (round 2, R2-10): the left boundary contrasts at least
  // 2.5:1 with its adjacent background. R9 ui-language-spec §2.8 moved this
  // boundary to --border-strong (28%), which measures only about 1.6:1 here and
  // misses that floor, so the owner requirement wins: the light glass control
  // paints --glass-control-boundary (65% --text-secondary) on both the lens
  // stroke and the inset edge, in every row.
  expect(geometry.boundary).toBe("rgb(72 76 82 / .65)");
  expect(geometry.boundary).toBe(geometry.glassControlBoundary);
  // DL-04: one rim grammar. A full-mode refracting control draws this boundary once, on its SVG contour
  // (the contour resolves to the same colour); the redundant CSS inset line is gone, only the drop shadow stays.
  expect(geometry.shadow).not.toContain("inset");
  expect(geometry.boundaryStroke).toBe("rgba(72, 76, 82, 0.65)");
  for (const row of rows) expect.soft(row.maximumContrast, `left edge row ${row.dy}`).toBeGreaterThanOrEqual(2.5);
});

for (const theme of ["dark", "light"] as const) for (const section of ["home", "library"] as const) {
  test(`S4 ${theme} ${section}: actual lens columns stay even with real refraction`, async ({ page }, info) => {
    await page.setViewportSize({ width: 1440, height: 930 });
    await installGlassFrameFreeze(page);
    await installLauncherFixture(page, { theme, instanceCount: 2 });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    if (section === "library") await page.locator('.vx-floating-nav [data-page="library"]').click();
    await expect(page.locator(`[data-page-stage="${section}"]`)).toHaveCSS("opacity", "1");
    await page.mouse.move(1420, 910);
    await expect(page.locator(".vx-floating-nav")).toHaveAttribute("data-motion-settled", "true");
    await page.waitForTimeout(350);
    const result = await captureGlassInterior(page, info.outputPath("glass-interior"));
    expect(result.geometry.theme).toBe(theme);
    expect(result.columns.maxDelta).toBeLessThanOrEqual(12);
    // Revision6: both interior/reference difference and left/right edge color
    // are recorded for inspection; the actual-image column gate remains active.
  });
}

test("review B: home metadata contains instance summary and Java information without repeating the trigger", async ({ page }) => {
  await prepareHome(page);
  const metadata = page.locator(".vx-home__meta");
  await expect(metadata).toContainText("Java 21");
  await expect(metadata).toContainText("1.21.1");
  await expect(metadata).toContainText("原版");
  // The closed picker shows what will launch; "Switch instance" is its tooltip.
  await expect(page.locator("[data-home-picker]")).toHaveAttribute("title", "切换实例");
  await expect(page.getByRole("heading", { name: "合成测试世界", exact: true })).toBeVisible();
});

for (const mode of ["lite", "reduced"] as const) test(`review B: ${mode} keeps cancel guarding without an opacity animation`, async ({ page }, info) => {
  await prepareHome(page, mode === "lite" ? "lite" : "full", mode === "reduced");
  const rows = await sampleHomeClick(page, "button[data-launch-primary]", 550);
  await writeFile(info.outputPath("static-cancel.json"), JSON.stringify(rows, null, 2));
  expect(rows.some(row => row.cancelDisabled === true)).toBe(true);
  expect(rows.some(row => row.cancelDisabled === false)).toBe(true);
  expect(rows.filter(row => row.cancelDisabled === false).every(row => row.cancelOpacity === 1)).toBe(true);
});

test("review C: light selected sections remain visibly distinct without losing forced-color outlines", async ({ page }, info) => {
  await installLauncherFixture(page, { theme: "light" });
  await page.goto("/");
  await page.locator('.vx-floating-nav [data-page="settings"]').click();
  await expect(page.locator('[data-page-stage="settings"]')).toHaveCSS("opacity", "1");
  const buttons = page.locator(".vx-settings-nav button");
  await expect(buttons.first()).toHaveAttribute("aria-current", "page");
  await page.mouse.move(1100, 680);
  const selected = await buttons.first().boundingBox(), inactive = await buttons.nth(1).boundingBox();
  const image = decodePng(await page.screenshot({ path: info.outputPath("light-section-selection.png"), scale: "css" }));
  const median = (rect: NonNullable<typeof selected>, edge = false) => {
    const values = [];
    const top = edge ? Math.round(rect.y + rect.height) : Math.floor(rect.y + rect.height / 2) - 4;
    const left = edge ? Math.floor(rect.x + rect.width / 2) - 32 : Math.floor(rect.x + rect.width) - 28;
    for (let y = top; y < top + (edge ? 1 : 8); y++)
      for (let x = left; x < left + (edge ? 64 : 8); x++) {
        const at = (y * image.width + x) * 4;
        values.push((image.pixels[at] + image.pixels[at + 1] + image.pixels[at + 2]) / 3);
      }
    return values.sort((a, b) => a - b)[Math.floor(values.length / 2)];
  };
  const measured = { selected: median(selected!), inactive: median(inactive!),
    selectedEdge: median(selected!, true), inactiveEdge: median(inactive!, true) };
  await writeFile(info.outputPath("selection-contrast.json"), JSON.stringify(measured, null, 2));
  if (await page.locator("html").getAttribute("data-inner-material") === "layered") {
    // The selected chip lifts off an already near-white track. Compare its
    // painted lower edge with the same 64 pixels beneath an unselected row.
    expect(measured.selected).toBeGreaterThan(measured.inactive);
    expect(measured.inactiveEdge - measured.selectedEdge).toBeGreaterThanOrEqual(10);
    expect(measured.selected - measured.selectedEdge).toBeGreaterThanOrEqual(10);
  } else {
    expect(Math.abs(measured.selected - measured.inactive)).toBeGreaterThanOrEqual(10);
  }
  await page.emulateMedia({ forcedColors: "active" });
  await expect(page.locator(".vx-settings-nav .vx-selection__mark")).toHaveCSS("outline-style", "solid");
  await expect(page.locator(".vx-settings-nav .vx-selection__mark")).toHaveCSS("outline-width", "2px");
});

test("review C: the real cursor canvas fades over a lens and restores keyboard feedback", async ({ page }, info) => {
  await prepareHome(page);
  const nav = await page.locator('.vx-floating-nav [data-page="home"]').boundingBox();
  const x = nav!.x + nav!.width / 2, y = nav!.y + nav!.height / 2;
  await page.mouse.move(x, 110);
  await expect(page.locator(".vx-cursor-halo")).toHaveAttribute("data-halo-state", "pointer");
  await page.evaluate((x) => {
    const host = window as unknown as { __lensFade: Promise<{ at: number; alpha: number; state: string | undefined }[]> };
    host.__lensFade = new Promise(resolve => {
      document.addEventListener("pointermove", () => {
        const start = performance.now(), rows: { at: number; alpha: number; state: string | undefined }[] = [];
        const canvas = document.querySelector<HTMLCanvasElement>(".vx-cursor-halo")!, context = canvas.getContext("2d")!;
        // The cursor canvas is a small canvas that follows the pointer (lattice grammar), so its whole
        // surface is the cursor; it no longer spans the viewport.
        const sample = (now: number) => {
          const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
          let alpha = 0;
          for (let index = 3; index < pixels.length; index += 4) alpha = Math.max(alpha, pixels[index]);
          rows.push({ at: Math.max(0, now - start), alpha, state: canvas.dataset.haloState });
          if (now - start < 260) requestAnimationFrame(sample); else resolve(rows);
        };
        sample(start);
      }, { once: true, capture: true });
    });
  }, x);
  await page.mouse.move(x, y);
  const rows = await page.evaluate(() => (window as unknown as { __lensFade: Promise<{ at: number; alpha: number; state: string | undefined }[]> }).__lensFade);
  await writeFile(info.outputPath("lens-cursor-alpha.json"), JSON.stringify(rows, null, 2));
  expect(rows[0].alpha).toBeGreaterThan(200);
  expect(rows.some(row => row.alpha > 0 && row.alpha < 200)).toBe(true);
  const invisible = rows.find(row => row.alpha === 0 && row.state === "lens");
  expect(invisible).toBeTruthy();
  const largestGap = Math.max(...rows.slice(1).map((row, index) => row.at - rows[index].at));
  // This reader can run before the canvas writer in a RAF batch. Account for
  // that observation frame and the deadline's next actual presentation frame.
  expect(invisible!.at).toBeLessThanOrEqual(120 + 2 * largestGap + 1);
  expect(rows.at(-1)!.alpha).toBe(0);
  await page.keyboard.press("Tab");
  await expect(page.locator(".vx-cursor-halo")).toHaveAttribute("data-halo-state", "focus");
  await page.mouse.move(x, 110);
  await expect(page.locator(".vx-cursor-halo")).toHaveAttribute("data-halo-state", "pointer");
  await page.screenshot({ path: info.outputPath("cursor-after-lens.png") });
});

test("review D: detail identity has a readable plate and scales the instance icon", async ({ page }, info) => {
  await prepareHome(page);
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  const cardIdentity = page.locator(".vx-instance-card .vx-instance-identity").first();
  await expect(cardIdentity).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await expect(cardIdentity.locator(".vx-instance-icon")).toHaveCSS("width", "48px");
  await page.locator(".vx-instance-card__select").first().click();
  const identity = page.locator(".vx-detail-header .vx-instance-identity");
  await expect(identity).toBeVisible();
  // L-06: the header identity is the 48 px `--glyph-lg` tile itself, not a plate.
  await expect.soft(identity).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await expect.soft(identity).toHaveCSS("border-top-width", "0px");
  await expect.soft(identity).toHaveCSS("border-radius", "0px");
  await expect.soft(identity.locator(".vx-instance-icon")).toHaveCSS("width", "48px");
  await page.screenshot({ path: info.outputPath("detail-identity-plate.png") });
});
