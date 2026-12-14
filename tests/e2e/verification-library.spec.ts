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
    const canvas = document.querySelector<HTMLCanvasElement>(".world-scene canvas");
    const gl = canvas?.getContext("webgl2"), debug = gl?.getExtension("WEBGL_debug_renderer_info");
    return { renderer: debug ? String(gl!.getParameter(debug.UNMASKED_RENDERER_WEBGL)) : null,
      dpr: devicePixelRatio, theme: document.documentElement.dataset.theme,
      viewport: { width: innerWidth, height: innerHeight } };
  });
  await writeFile(info.outputPath("runtime.json"), JSON.stringify(runtime, null, 2));
  expect(runtime.renderer).toMatch(/D3D11|Direct3D11/);
  expect(runtime.renderer).not.toMatch(/swiftshader|software|llvmpipe/i);
  expect(runtime.dpr).toBe(1);
});

async function prepare(page: Page, width = 1440, stress = false, overrides: { language?: "en-US"; firstInstanceName?: string } = {}) {
  await page.setViewportSize({ width, height: width <= 1150 ? 720 : width === 1920 ? 1080 : 930 });
  await installLauncherFixture(page, { theme: "dark", instanceCount: 2, stress, ...overrides });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}
async function navigate(page: Page, destination: string) {
  // beta.5 keeps the five destinations in [data-page]. Downloads and Players
  // are layer pages (2.1 lines 95-96), so Ctrl+6/7 opens them; the cluster
  // controls only open their popovers (2.4).
  if (destination === "downloads" || destination === "accounts") await openLayerPage(page, destination);
  else await page.locator(`.vx-floating-nav [data-page="${destination}"]`).click();
  const stage = page.locator(`[data-page-stage="${destination}"]`);
  await expect(stage).toHaveCSS("opacity", "1");
  await expect.poll(() => stage.evaluate(element => {
    const transform = getComputedStyle(element).transform;
    return transform === "none" || new DOMMatrixReadOnly(transform).isIdentity;
  })).toBe(true);
}
async function openFirstInstance(page: Page) {
  await navigate(page, "library");
  await page.locator('.vx-instance-card[data-instance-id="fixture-world"] .vx-instance-card__select').click();
  await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
}

for (const width of [1050, 1150, 1440]) {
  nativeTest(`R2-21 compact cascade ${width}: rail, grid and detail padding win`, async ({ page }, info) => {
    await prepare(page, width); await navigate(page, "library");
    const layout = await page.locator(".vx-library-page").evaluate((root) => {
      const rail = root.querySelector(".vx-library-rail")!.getBoundingClientRect();
      const pageShell = root.getBoundingClientRect();
      const grid = root.querySelector(".vx-library-content")!;
      const cards = [...root.querySelectorAll(".vx-instance-card")];
      const toolbar = root.querySelector(".vx-library-toolbar")!.getBoundingClientRect();
      return {
        rail: rail.width,
        page: { left: pageShell.left, right: pageShell.right },
        gridColumns: getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean).length,
        cardWidths: cards.map((card) => card.getBoundingClientRect().width),
        cardHeights: cards.map((card) => card.getBoundingClientRect().height),
        toolbarRight: toolbar.right,
        viewport: innerWidth,
        scrollWidth: document.documentElement.scrollWidth,
      };
    });
    await openFirstInstance(page);
    const padding = await page.locator(".vx-detail-page--drawer").evaluate(element => {
      const css = getComputedStyle(element);
      return [css.paddingTop, css.paddingRight, css.paddingBottom, css.paddingLeft].map(Number.parseFloat);
    });
    await writeFile(info.outputPath("compact-cascade.json"), JSON.stringify({ width, layout, padding }, null, 2));
    await page.screenshot({ path: info.outputPath("compact-detail.png"), scale: "css" });
    const columns = width <= 1179 ? 2 : 3;
    // 2.6 line 174 / Appendix B line 876: page inner 1216 at 1440 and 1002 at
    // 1050, rail 248 + 24 gap; 3.2 line 247 gives 3 × 304 / 2 × 357 with a
    // 16 px gap.
    const content = Math.min(width, 1280) - (width <= 1179 ? 48 : 64);
    const main = content - 248 - 24;
    const expectedCardWidth = (main - (columns - 1) * 16) / columns;
    expect.soft(layout.rail).toBeCloseTo(248, 1);
    expect.soft(layout.gridColumns).toBe(columns);
    expect.soft(layout.cardWidths.every(value => Math.abs(value - expectedCardWidth) <= 1)).toBe(true);
    expect.soft(layout.cardHeights.every(value => Math.abs(value - 172) <= 2)).toBe(true);
    expect.soft(layout.toolbarRight).toBeLessThanOrEqual(layout.viewport);
    expect.soft(layout.scrollWidth).toBeLessThanOrEqual(layout.viewport);
    // The cascade RED used the historical 22 / 24,26,28 values. Item 10 then
    // deliberately maps them to the real 24 / 24,24,32 spacing scale.
    expect.soft(padding).toEqual(width <= 1179 ? [0, 16, 48, 16] : [0, 24, 48, 24]);
  });
}

nativeTest("R2-17 zh dark Discover selectors expose matching surfaces and Settings field borders", async ({ page }, info) => {
  await prepare(page); await navigate(page, "discover");
  // Beta.5 §3.5: Source is a Segmented, not a Select. The two enabled Selects
  // are Install to and the toolbar Sort (game version and loader are locked by
  // "Match this instance" and legitimately paint differently).
  const surfaces = page.locator(".vx-discover-target .vx-select__surface, .vx-discover-sort .vx-select__surface");
  await expect(surfaces).toHaveCount(2);
  await expect(page.locator(".vx-discover-source")).toHaveAttribute("role", "group");
  await expect(page.locator(".vx-discover-page .vx-select--embedded")).toHaveCount(0);
  const styles = await surfaces.evaluateAll(elements => elements.map(element => {
    const css = getComputedStyle(element);
    return { background: css.backgroundColor, borderColor: css.borderTopColor, borderWidth: css.borderTopWidth,
      borderStyle: css.borderTopStyle, radius: css.borderRadius };
  }));
  await page.screenshot({ path: info.outputPath("discover-fields.png"), scale: "css" });
  expect(styles[0]).toEqual(styles[1]);
  expect(styles[0].background).not.toBe("rgba(0, 0, 0, 0)");
  expect(styles[0].borderWidth).toBe("1px");
  await navigate(page, "settings");
  await page.locator(".vx-settings-nav").getByRole("button", { name: "下载", exact: true }).click();
  await expect(page.locator(".vx-settings-content input[type=number]").first()).toBeVisible();
  await expect(page.locator(".vx-settings-content")).toHaveCSS("opacity", "1");
  const fields = await page.locator(".vx-settings-content").evaluate(element => {
    const read = (node: Element) => { const css = getComputedStyle(node); return { color: css.borderTopColor,
      width: css.borderTopWidth, style: css.borderTopStyle }; };
    return { input: read(element.querySelector("input[type=number]")!), select: read(element.querySelector(".vx-select__surface")!) };
  });
  await page.screenshot({ path: info.outputPath("settings-fields.png"), scale: "css" });
  await writeFile(info.outputPath("field-surfaces.json"), JSON.stringify({ styles, fields }, null, 2));
  expect(fields.input).toEqual(fields.select);
});

nativeTest("R2-14 server entity h2 uses 20px while R2-16 sections use 16px", async ({ page }, info) => {
  nativeTest.setTimeout(120000);
  await prepare(page, 1050, true);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await navigate(page, "multiplayer");
  await expect(page.locator('[data-page-stage="multiplayer"] h1')).toHaveText("Multiplayer");
  const serverTitle = page.locator(".vx-server-row__copy h2");
  await expect(serverTitle).toHaveText("Community Survival & Creative Building Server — Europe West With A Very Long But Valid Name");
  await expect(serverTitle).toBeVisible();
  const server = await serverTitle.evaluate(element => {
    const css = getComputedStyle(element);
    return { text: element.textContent, size: parseFloat(css.fontSize), lineHeight: parseFloat(css.lineHeight),
      height: element.getBoundingClientRect().height };
  });
  await page.screenshot({ path: info.outputPath("en-dark-1050-server-title.png"), scale: "css" });
  expect.soft(server.size).toBe(20);
  expect.soft(server.height).toBeGreaterThan(0);
  expect.soft(server.height).toBeLessThanOrEqual(2 * server.lineHeight);
  await expect(page.locator(".vx-server-rail__saved .vx-section-heading")).toHaveCount(1);
  const managedTab = page.getByRole("tab", { name: "Managed servers" });
  const serversTab = page.getByRole("tab", { name: "Servers", exact: true });
  await managedTab.click();
  const managedTitle = page.locator(".vx-managed-overview h2");
  const managedConsole = page.locator(".vx-managed-console h2");
  await expect(managedTitle).toHaveText(server.text!);
  await expect(managedTitle).toBeVisible();
  await expect(managedConsole).toBeVisible();
  const size = (element: Element) => parseFloat(getComputedStyle(element).fontSize);
  const typography = await managedTitle.evaluate(element => {
    const css = getComputedStyle(element);
    return { weight: css.fontWeight, lineHeight: parseFloat(css.lineHeight) };
  });
  const managed = { entity: await managedTitle.evaluate(size), console: await managedConsole.evaluate(size), ...typography };
  expect.soft(managed.entity, "the managed server's name is an entity title").toBe(20);
  expect.soft(managed.weight, "the managed entity title has the same strong weight as server details").toBe("600");
  expect.soft(managed.lineHeight, "the managed entity title uses the 28px title line height (DL-01)").toBe(28);
  expect.soft(managed.console, "the console is a section").toBe(16);
  await page.screenshot({ path: info.outputPath("en-dark-1050-managed-title.png"), scale: "css" });
  await serversTab.click();
  await expect(serverTitle).toBeVisible();
  const rows = [];
  for (const destination of ["library", "discover", "multiplayer", "downloads", "accounts", "settings"]) {
    await navigate(page, destination);
    rows.push(await page.locator(`[data-page-stage="${destination}"]`).evaluate((stage, pageId) => {
      const shown = (element: Element) => element.checkVisibility({ opacityProperty: true, visibilityProperty: true })
        && element.getBoundingClientRect().width > 0 && element.getBoundingClientRect().height > 0;
      // The LAN worlds title is a sibling of the saved-server list, so both use
      // the section level (16px); the server detail and account names are
      // entities (20px). A global Settings section header is also deliberately
      // 20/28 (LAYOUT-beta5 §3.9 line 383: h2 --type-title). The Discover rail
      // uses SectionHeading variant="overline" (12/18 labels), not sections.
      const h2 = [...stage.querySelectorAll("h2")].filter(shown).map(element => ({
        text: element.textContent, size: parseFloat(getComputedStyle(element).fontSize),
        role: (element.matches(".vx-server-row__copy h2, .vx-account-identity h2") ? "entity"
          : element.matches(".vx-settings-section > header > h2") ? "settings"
            : element.matches('.vx-section-heading[data-variant="overline"] h2') ? "overline"
              : "section") as "entity" | "settings" | "overline" | "section",
      }));
      const large = [...stage.querySelectorAll("*")].filter(element => shown(element)
        && [...element.childNodes].some(node => node.nodeType === Node.TEXT_NODE && node.textContent?.trim())
        && parseFloat(getComputedStyle(element).fontSize) === 28).map(element => ({ tag: element.tagName, text: element.textContent }));
      return { page: pageId, h2, large };
    }, destination));
  }
  await navigate(page, "library");
  await page.locator('.vx-instance-card[data-instance-id="long-instance"] .vx-instance-card__select').click();
  await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
  // Section titles take the section type token, whose line height is the integer --lh-subhead step (DL-01).
  const detail = await page.locator(".vx-detail-section > h2, .vx-detail-section > .vx-section-heading > h2").evaluateAll(elements => elements.map(element => ({
    text: element.textContent, size: parseFloat(getComputedStyle(element).fontSize), lineHeight: parseFloat(getComputedStyle(element).lineHeight),
    step: parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--lh-subhead")),
  })));
  await writeFile(info.outputPath("heading-scale.json"), JSON.stringify({ server, managed, rows, detail }, null, 2));
  for (const row of rows) {
    expect.soft(row.large, `${row.page} 28px text`).toHaveLength(1);
    expect.soft(row.large[0]?.tag, row.page).toBe("H1");
    for (const heading of row.h2) expect.soft(heading.size, `${row.page}/${heading.text}`).toBe({ entity: 20, settings: 20, overline: 12, section: 16 }[heading.role]);
    if (row.page === "multiplayer") expect.soft(row.h2.filter(heading => heading.role === "section"), "multiplayer sibling section titles").toHaveLength(2);
  }
  expect(detail.length).toBeGreaterThan(0);
  for (const heading of detail) {
    expect.soft(heading.size, `detail/${heading.text}`).toBe(16);
    expect.soft(heading.step, "the section line height token").toBe(24);
    expect.soft(heading.lineHeight, `detail/${heading.text}`).toBe(heading.step);
  }
});

nativeTest("R2-26 the 1920 stress card keeps its PCL line and name inside one card", async ({ page }, info) => {
  await prepare(page, 1920, true); await navigate(page, "library");
  const result = await page.locator('.vx-instance-card[data-instance-id="long-instance"]').evaluate(element => {
    const name = element.querySelector(".vx-instance-card__name")!;
    const version = element.querySelector(".vx-instance-card__versionline")!;
    const date = element.querySelector(".vx-instance-card__date")!;
    return {
      card: element.getBoundingClientRect().toJSON(),
      name: { scrollHeight: name.scrollHeight, clientHeight: name.clientHeight, scrollWidth: name.scrollWidth, clientWidth: name.clientWidth },
      version: { text: version.textContent, scrollWidth: version.scrollWidth, clientWidth: version.clientWidth },
      date: { scrollWidth: date.scrollWidth, clientWidth: date.clientWidth, whiteSpace: getComputedStyle(date.querySelector("time")!).whiteSpace },
      pageScrollWidth: document.documentElement.scrollWidth,
      viewport: innerWidth,
    };
  });
  await writeFile(info.outputPath("unmodified-stress-tail.json"), JSON.stringify(result, null, 2));
  await page.screenshot({ path: info.outputPath("unmodified-stress-tail.png"), scale: "css" });
  expect(result.name.clientHeight).toBeGreaterThan(0);
  expect(result.name.scrollWidth).toBeLessThanOrEqual(result.name.clientWidth);
  expect(result.version.text).toContain("1.21.1");
  expect(result.version.scrollWidth).toBeLessThanOrEqual(result.version.clientWidth);
  expect(result.date.whiteSpace).toBe("nowrap");
  expect(result.pageScrollWidth).toBeLessThanOrEqual(result.viewport);
  expect(Math.abs(result.card.height - 172)).toBeLessThanOrEqual(2);
});

nativeTest("R2-26 common names fit their actual scroll box without line-clamp hiding overflow", async ({ page }, info) => {
  const wrapped = "Western Wilderness Workshop District";
  await prepare(page, 1920, false, { language: "en-US", firstInstanceName: wrapped }); await navigate(page, "library");
  await expect(page.locator('[data-page-stage="library"] h1')).toHaveText("Library");
  const names = await page.locator(".vx-instance-card[data-instance-id] .vx-instance-card__name").evaluateAll(elements => elements.map(element => ({
    text: element.textContent, scrollHeight: element.scrollHeight, clientHeight: element.clientHeight,
    scrollWidth: element.scrollWidth, clientWidth: element.clientWidth,
    lineHeight: parseFloat(getComputedStyle(element).lineHeight),
    height: element.getBoundingClientRect().height,
  })));
  await writeFile(info.outputPath("common-name-overflow.json"), JSON.stringify(names, null, 2));
  await page.screenshot({ path: info.outputPath("common-name-overflow.png"), scale: "css" });
  expect(names).toHaveLength(2);
  const twoLine = names.find(name => name.text === wrapped);
  expect(twoLine).toBeDefined();
  expect(twoLine!.height / twoLine!.lineHeight).toBeCloseTo(2, 2);
  for (const name of names) {
    expect(name.scrollHeight, name.text!).toBeLessThanOrEqual(name.clientHeight);
    expect(name.scrollWidth, name.text!).toBeLessThanOrEqual(name.clientWidth);
  }
});

nativeTest("R2-12 the instance tile keeps its palette through the library drill", async ({ page }, info) => {
  await prepare(page); await navigate(page, "library");
  // The card stays mounted behind the instance drawer, so each read names its own copy.
  const read = (scope: string) => page.locator(scope + ' .vx-instance-identity[data-identity="fixture-world"]').evaluate(element => {
    const tile = element.querySelector(".vx-instance-icon-tile");
    return {
      family: tile?.getAttribute("data-family"),
      fills: [...(tile?.querySelectorAll("path") ?? [])].map(path => getComputedStyle(path).fill),
      key: element.getAttribute("data-layout-id"),
    };
  });
  const card = await read('article[data-instance-id="fixture-world"]'); await openFirstInstance(page);
  const detail = await read(".vx-detail-drawer .vx-detail-header");
  // The background card keeps the same tile while the drawer shows it.
  expect(await read('article[data-instance-id="fixture-world"]')).toEqual(card);
  await writeFile(info.outputPath("identity-resolved-color.json"), JSON.stringify({ card, detail }, null, 2));
  expect(card.family).toBe("vanilla");
  expect(new Set(card.fills).size).toBeGreaterThan(1);
  expect(card.key).toBe("instance-identity-fixture-world");
  expect(detail).toEqual(card);
});
