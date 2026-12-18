// SPDX-License-Identifier: GPL-3.0-only
import { chromium, expect, test, type Page, type TestInfo } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";
import { decodePng, probeGlassRefraction } from "./helpers/glass-pixel-probe.mjs";

const nativeTest = test.extend({
  context: async ({ baseURL }, use) => {
    const browser = await chromium.launch({ channel: "chromium", args: ["--use-angle=d3d11"] });
    const context = await browser.newContext({ baseURL, deviceScaleFactor: 1 });
    try { await use(context); } finally { await context.close(); await browser.close(); }
  },
});

nativeTest("cascade layer registration gives system overrides the highest priority", async ({ page }, info) => {
  await prepare(page);
  const registration = await page.evaluate(() => {
    const names: string[] = [];
    for (const sheet of document.styleSheets) for (const rule of sheet.cssRules) {
      const match = /^@layer\s+([^;{]+)[;{]/.exec(rule.cssText);
      if (match) for (const name of match[1].split(",").map(value => value.trim())) if (!names.includes(name)) names.push(name);
    }
    return names;
  });
  await writeFile(info.outputPath("layer-order.json"), JSON.stringify(registration, null, 2));
  expect(registration).toEqual(["tokens", "base", "primitives", "features", "overrides"]);
});

for (const theme of ["dark", "light"] as const) nativeTest(`curvature ${theme}: navigation keeps real refraction across cascade layers`, async ({ page }, info) => {
  await prepare(page, { theme });
  const indicator = page.locator(".vx-floating-nav__indicator");
  await expect(page.locator(".vx-floating-nav")).toHaveAttribute("data-motion-settled", "true");
  await expect(indicator).toHaveAttribute("data-glass-refraction", "curvature");
  // DL-04: a dynamic lens refracts in its optic child (the surface keeps its layout box).
  await expect(indicator.locator(":scope > .vx-glass-surface__optic")).toHaveCSS("backdrop-filter", /url\(/);
  const result = await probeGlassRefraction(page, info.outputPath("refraction"));
  expect(result.maxEdgeShift).toBeGreaterThanOrEqual(2);
  expect(result.maxCenterShift).toBeLessThanOrEqual(1);
  expect(result.liveShift).toBeGreaterThanOrEqual(6);
  expect(result.liveShift).toBeLessThanOrEqual(8);
  expect(result.maxUniformDelta).toBeLessThanOrEqual(1);
  expect(result.pass).toBe(true);
});
nativeTest.setTimeout(120000);
const failures = new WeakMap<Page, string[]>();
nativeTest.beforeEach(async ({ page }) => {
  const errors: string[] = []; failures.set(page, errors);
  page.on("pageerror", error => errors.push(error.message));
});
nativeTest.afterEach(async ({ page }, info) => {
  const runtime = await page.evaluate(() => {
    const element = document.querySelector<HTMLElement>(".world-scene");
    const gl = element?.querySelector("canvas")?.getContext("webgl2");
    const debug = gl?.getExtension("WEBGL_debug_renderer_info");
    return { renderer: debug ? String(gl!.getParameter(debug.UNMASKED_RENDERER_WEBGL)) : null,
      theme: document.documentElement.dataset.theme, dpr: devicePixelRatio, world: { ...element?.dataset } };
  });
  await writeFile(info.outputPath("runtime.json"), JSON.stringify({ ...runtime, errors: failures.get(page) }, null, 2));
  expect(runtime.renderer).toMatch(/Direct3D11|D3D11/);
  expect(runtime.renderer).not.toMatch(/swiftshader|llvmpipe|software|basic render/i);
  expect(runtime.dpr).toBe(1); expect(failures.get(page)).toEqual([]);
});

type FixtureOptions = NonNullable<Parameters<typeof installLauncherFixture>[1]>;
async function prepare(page: Page, options: FixtureOptions & { locale?: "zh-CN" | "en-US"; login?: boolean; emptyServers?: boolean; libraryDirectory?: string } = {}) {
  const { locale = "en-US", login = false, emptyServers = false, libraryDirectory, ...fixture } = options;
  await installLauncherFixture(page, { theme: "light", instanceCount: 2, ...fixture });
  await page.addInitScript(({ locale, login, emptyServers, libraryDirectory }) => {
    type Api = { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> };
    const host = window as unknown as { __TAURI_INTERNALS__?: Api; __appearanceFixtures?: { calls: { name: string; args?: Record<string, unknown> }[] } };
    const wrapped = new WeakSet<Api>();
    function attach(api: Api) {
      if (wrapped.has(api)) return; wrapped.add(api);
      const original = api.invoke;
      api.invoke = async (name, args) => {
        if (name === "bootstrap") {
          const data = await original(name, args) as { config: Record<string, unknown>; instances: Record<string, unknown>[] };
          return { ...data, config: { ...data.config, language: locale, ...(login ? { microsoftClientId: "fixture-client-id" } : {}) },
            instances: libraryDirectory ? data.instances.map((instance, index) => index === 0 ? { ...instance, gameDirectory: libraryDirectory } : instance) : data.instances };
        }
        if (name === "list_servers" && emptyServers) { await original(name, args); return []; }
        if (login && (name === "begin_microsoft_login" || name === "poll_microsoft_login")) {
          host.__appearanceFixtures?.calls.push({ name, args });
          return name === "begin_microsoft_login" ? { sessionId: "interface-device-fixture", userCode: "INTERFACE-CODE",
            verificationUri: "https://microsoft.com/devicelogin", expiresIn: 300, interval: 5, message: "Synthetic authorization" }
            : { status: "pending", retryAfterSeconds: 5, account: null };
        }
        return original(name, args);
      };
    }
    let api = host.__TAURI_INTERNALS__;
    Object.defineProperty(host, "__TAURI_INTERNALS__", { configurable: true, enumerable: true,
      get: () => api, set(value: Api) { api = value; attach(value); } });
    if (api) attach(api);
  }, { locale, login, emptyServers, libraryDirectory });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-theme", fixture.theme ?? "light");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}
async function navigate(page: Page, id: string) {
  if (id === "downloads" || id === "accounts") await openLayerPage(page, id);
  else {
    await page.locator(`.vx-floating-nav [data-page="${id}"]`).click();
    // The destination label and its accent icon turn current only when the lens
    // settles, so probes below must read a settled bar.
    await expect(page.locator(`.vx-floating-nav [data-page="${id}"].is-highlight`)).toHaveCount(1);
  }
  await expect(page.locator(`[data-page-stage="${id}"]`)).toHaveCSS("opacity", "1");
}
async function evidence(page: Page, info: TestInfo, name: string, metrics: unknown) {
  await writeFile(info.outputPath(`${name}.json`), JSON.stringify(metrics, null, 2));
  await page.screenshot({ path: info.outputPath(`${name}.png`), scale: "css" });
}

nativeTest("R2-08 login tabs automatically activate until a device session requires explicit activation", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 }); await prepare(page, { login: true });
  await navigate(page, "accounts"); await page.getByRole("button", { name: "Add account", exact: true }).click();
  const dialog = page.locator(".vx-login-dialog[open]");
  const microsoft = dialog.getByRole("tab", { name: "Microsoft", exact: true }), offline = dialog.getByRole("tab", { name: "Offline", exact: true });
  await microsoft.focus(); await page.keyboard.press("ArrowRight");
  await expect(offline).toBeFocused(); await expect(offline).toHaveAttribute("aria-selected", "true");
  const offlineTab = await dialog.locator('[role="tab"][aria-selected="true"]').getAttribute("id");
  await expect(dialog.locator('[role="tabpanel"]')).toHaveAttribute("aria-labelledby", offlineTab!);
  await page.keyboard.press("ArrowLeft"); await expect(microsoft).toHaveAttribute("aria-selected", "true");
  await dialog.getByRole("button", { name: "Sign in with Microsoft", exact: true }).click();
  await expect(dialog.getByText("INTERFACE-CODE", { exact: true })).toBeVisible();
  await microsoft.focus(); await page.keyboard.press("ArrowRight");
  await expect(offline).toBeFocused(); await expect(microsoft).toHaveAttribute("aria-selected", "true");
  const cancelled = () => page.evaluate(() => (window as unknown as { __appearanceFixtures: { calls: { name: string }[] } }).__appearanceFixtures.calls.filter(call => call.name === "cancel_auth_login").length);
  expect(await cancelled()).toBe(0);
  await page.keyboard.press("ArrowLeft"); await expect(microsoft).toBeFocused();
  await page.keyboard.press("Enter"); await page.keyboard.press("Space");
  await expect(dialog.getByText("INTERFACE-CODE", { exact: true })).toBeVisible();
  expect(await cancelled()).toBe(0);
  await page.keyboard.press("ArrowRight"); await expect(offline).toBeFocused();
  await evidence(page, info, "login-manual-focus", { cancelled: await cancelled(), selected: await microsoft.getAttribute("aria-selected"), focused: await offline.evaluate(e => e === document.activeElement) });
  await page.keyboard.press("Enter"); await expect(offline).toHaveAttribute("aria-selected", "true");
  expect(await cancelled()).toBe(1);
});

for (const theme of ["dark", "light"] as const) nativeTest(`R2-11 ${theme} profile failure retains a standard retry outside its live region`, async ({ page }, info) => {
  await page.setViewportSize({ width: 1050, height: 720 }); await prepare(page, { theme, profileFailure: true });
  const fallback = page.locator(".vx-character-placeholder"), retry = fallback.getByRole("button");
  await expect(retry).toBeVisible();
  const result = await fallback.evaluate(element => {
    const button = element.querySelector<HTMLButtonElement>("button")!, live = element.querySelector('[role="status"]');
    return { height: button.getBoundingClientRect().height, font: parseFloat(getComputedStyle(button).fontSize),
      radius: getComputedStyle(element).borderRadius, statusText: live?.textContent, buttonText: button.textContent,
      statusContainsButton: Boolean(button.closest('[role="status"]')) };
  });
  await evidence(page, info, "profile-failure", result);
  expect(result.height).toBe(38); expect(result.font).toBeGreaterThanOrEqual(13);
  expect(result.radius).toBe("12px"); expect(result.statusContainsButton).toBe(false);
  expect(result.statusText).not.toContain(result.buttonText!.trim());
});

for (const width of [1050, 1440]) nativeTest(`R2-13 empty home ${width} keeps explanation close and the three actions ordered`, async ({ page }, info) => {
  await page.setViewportSize({ width, height: width === 1050 ? 720 : 930 });
  await prepare(page, { noInstances: true, versionDirectoryCount: 0 });
  const result = await page.locator(".vx-home__empty").evaluate(element => {
    // Beta.5 §3.1: the empty dock repeats the title, then one explanation and the
    // three ordered actions (primary, secondary, ghost). The primary fills the
    // action column; the other two stay their natural width beneath it.
    const title = element.querySelector("h2")!.getBoundingClientRect(), copy = element.querySelector("p")!.getBoundingClientRect();
    const action = element.querySelector(".vx-empty__action")!.getBoundingClientRect();
    const buttons = [...element.querySelectorAll(".vx-home__empty-actions .vx-button")].map(node => ({
      bounds: node.getBoundingClientRect().toJSON(), variant: node.getAttribute("data-variant"),
    }));
    return { gap: copy.top - title.bottom, actionWidth: action.width, buttons };
  });
  await evidence(page, info, "empty-home", result);
  expect(result.gap).toBeGreaterThanOrEqual(0); expect(result.gap).toBeLessThanOrEqual(20);
  // Create, import a modpack, import from another launcher (B4-05-13).
  expect(result.buttons).toHaveLength(3);
  expect(result.buttons.map(button => button.variant)).toEqual(["primary", "secondary", "ghost"]);
  // §3.1: the primary is the full-width dock action; the other two share its
  // left edge, so the empty dock reads as one ordered stack rather than a row.
  expect(result.buttons[0].bounds.width).toBeGreaterThanOrEqual(result.actionWidth - 1);
  for (const button of result.buttons) expect(Math.round(button.bounds.left)).toBe(Math.round(result.buttons[0].bounds.left));
  expect(result.buttons[1].bounds.width).toBeLessThan(result.buttons[0].bounds.width);
});

nativeTest("R2-14 English 1050 server details use a two-line title and the shared rail position", async ({ page }, info) => {
  await page.setViewportSize({ width: 1050, height: 720 }); await prepare(page, { stress: true, theme: "dark" }); await navigate(page, "multiplayer");
  const result = await page.locator(".vx-server-row").evaluate(element => {
    const heading = element.querySelector("h2")!, css = getComputedStyle(heading), title = heading.getBoundingClientRect();
    const address = element.querySelector(".vx-server-row__copy p")!;
    return { x: element.getBoundingClientRect().x, title: { text: heading.textContent, title: heading.getAttribute("title"), height: title.height, lineHeight: parseFloat(css.lineHeight), font: css.fontSize }, addressBreaks: address.querySelectorAll("wbr").length };
  });
  await evidence(page, info, "server-1050", result);
  expect(result.x).toBe(296); expect(result.title.height).toBeLessThanOrEqual(result.title.lineHeight * 2 + .01);
  expect(result.title.title).toBe(result.title.text); expect(result.addressBreaks).toBeGreaterThan(1);
});

// R9 moved the multiplayer view tabs into the page header actions (ui-language-spec
// §4.6.3), so the multiplayer content now begins with its tab panel. Beta.5
// §2.6: the first content element of every reading page starts at y=196.
const sections = { library: ".vx-library-commandbar", discover: ".vx-discover-toolbar", multiplayer: '.vx-multiplayer-page [role="tabpanel"]',
  downloads: ".vx-downloads-active", accounts: ".vx-accounts-workspace", settings: ".vx-settings-workspace" } as const;
for (const locale of ["zh-CN", "en-US"] as const) for (const width of [1050, 1440]) nativeTest(`R2-15 ${locale} ${width} content pages align and the multiplayer tabs wrap at 1050`, async ({ page }, info) => {
  await page.setViewportSize({ width, height: width === 1050 ? 720 : 930 }); await prepare(page, { locale, stress: true });
  const rows = [];
  let multiplayerHeader: { actionsTop: number; textBottom: number } | undefined;
  for (const [id, selector] of Object.entries(sections)) {
    await navigate(page, id); await expect(page.locator(selector)).toBeVisible();
    const result = await page.locator(selector).evaluate(element => ({ top: element.getBoundingClientRect().top,
      description: document.querySelector('[data-page-stage]:not([inert]) .vx-page-header__text p')?.textContent }));
    let accountHeadings: number[] | undefined;
    // L-10 replaced the two titled panels with the shared Workspace: the
    // accounts rail and the appearance main column must start on one line.
    if (id === "accounts") accountHeadings = await page.locator(".vx-accounts-rail,.vx-accounts-main").evaluateAll(elements => elements.map(element => element.getBoundingClientRect().y));
    if (id === "multiplayer") multiplayerHeader = await page.locator(".vx-multiplayer-page .vx-page-header").evaluate(element => {
      const text = element.querySelector(".vx-page-header__text")!.getBoundingClientRect();
      const actions = element.querySelector(".vx-page-header__actions")!.getBoundingClientRect();
      return { actionsTop: actions.top, textBottom: text.bottom };
    });
    rows.push({ id, selector, ...result, accountHeadings });
    await page.screenshot({ path: info.outputPath(`${locale}-${width}-${id}.png`), scale: "css" });
  }
  await writeFile(info.outputPath("content-origins.json"), JSON.stringify(rows, null, 2));
  for (const row of rows) expect.soft(row.description, `${row.id} description`).toBeTruthy();
  const aligned = rows.filter(row => !(width === 1050 && row.id === "multiplayer")).map(row => row.top);
  expect(Math.max(...aligned) - Math.min(...aligned)).toBeLessThanOrEqual(2);
  if (width === 1050) {
    // §3.8: the three view tabs wrap under the title at 1050, so this header is taller.
    expect(multiplayerHeader!.actionsTop).toBeGreaterThan(multiplayerHeader!.textBottom);
    expect(rows.find(row => row.id === "multiplayer")!.top).toBeGreaterThan(Math.max(...aligned) + 30);
  } else {
    const positions = rows.map(row => row.top);
    expect(Math.max(...positions) - Math.min(...positions)).toBeLessThanOrEqual(2);
    expect(multiplayerHeader!.actionsTop).toBeLessThan(multiplayerHeader!.textBottom);
  }
  const accountHeadings = rows.find(row => row.id === "accounts")!.accountHeadings!;
  expect(accountHeadings).toHaveLength(2); expect(accountHeadings[0]).toBe(accountHeadings[1]);
});

nativeTest("R2-18 two hundred real fixture tasks retain counts in compact paged history", async ({ page }, info) => {
  await page.setViewportSize({ width: 1920, height: 1080 }); await prepare(page, { stress: true }); await navigate(page, "downloads");
  const history = page.locator(".vx-task-section--history"), rows = history.locator("[data-task-id]");
  await expect(rows).toHaveCount(30); await expect(page.getByLabel("199 in history", { exact: true })).toBeVisible();
  // Rows are measured at rest: on their way in they stand between pixels.
  await page.waitForFunction(() => !document.getAnimations().some(animation => (animation as CSSAnimation).animationName === "vx-arrive-rise"));
  const result = await page.evaluate(() => {
    const rows = [...document.querySelectorAll<HTMLElement>(".vx-task-section--history [data-task-id]")].map(element => element.getBoundingClientRect().toJSON());
    const active = document.querySelector("#downloads-active")!.getBoundingClientRect(), history = document.querySelector("#downloads-history")!.getBoundingClientRect();
    return { rows, fullyVisible: rows.filter(row => row.top >= 0 && row.bottom <= innerHeight).length,
      pageHeight: document.querySelector<HTMLElement>(".vx-downloads-page")!.scrollHeight, headingX: [active.x, history.x] };
  });
  await evidence(page, info, "downloads-200", result);
  expect(result.fullyVisible).toBeGreaterThanOrEqual(8); expect(result.pageHeight).toBeLessThan(4000);
  // Beta.5 §3.6: history rows are 44 at 1440 and wider (48 only at 1050).
  for (const row of result.rows) expect.soft(row.height).toBe(44);
  expect(result.headingX[0]).toBe(result.headingX[1]); await expect(history.locator(".vx-lattice-progress")).toHaveCount(0);
  await history.getByRole("button", { name: "Show more", exact: true }).click(); await expect(rows).toHaveCount(60);
  await history.getByRole("button", { name: "Failed", exact: true }).click(); await expect(rows).toHaveCount(1);
  await expect(rows).not.toContainText("Size pending"); await expect(rows).toHaveAttribute("data-status", "failed");
  await history.getByRole("button", { name: "Completed", exact: true }).click(); await expect(rows).toHaveCount(30);
});

for (const width of [1050, 1280, 1920]) nativeTest(`R2-19 home ${width} records its feet anchor and responsive controls`, async ({ page }, info) => {
  await page.setViewportSize({ width, height: width === 1920 ? 1080 : 720 }); await prepare(page, { stress: true });
  const result = await page.evaluate(() => {
    const rect = (selector: string) => document.querySelector(selector)?.getBoundingClientRect().toJSON() ?? null;
    return {
      feet: rect(".vx-home__feet[data-world-anchor]"),
      character: rect(".vx-home__character-panel"),
      // L-03: the picker is the shared InstanceSwitcher trigger inside the dock,
      // and the Recent cards became the bottom hotbar's 56 px slots.
      picker: rect("[data-home-picker]"),
      pickerLabel: rect("[data-home-picker] .vx-home__picker-label"),
      slots: [...document.querySelectorAll("[data-home-hotbar] [data-instance-id]")].map(element => element.getBoundingClientRect().toJSON()),
      createSlot: rect("[data-home-hotbar] .vx-home-hotbar__slot--create"),
      // A window larger than the default zooms Home's hotbar with the rest of Home.
      hotbarZoom: (document.querySelector("[data-home-hotbar]") as (HTMLElement & { currentCSSZoom?: number }) | null)?.currentCSSZoom ?? 1,
      dock: rect("[data-home-dock]"),
    };
  });
  await evidence(page, info, "home-anchor", result);
  expect(result.feet!.width).toBeGreaterThan(0); expect(result.feet!.bottom).toBeLessThanOrEqual(width === 1920 ? 1080 : 720);
  expect(result.character!.width).toBeGreaterThan(0);
  // The dock keeps its 376 / 336 width and the picker fills it at every
  // supported width, so a long instance line has a stable place to truncate.
  expect(result.picker!.width).toBeGreaterThan(width === 1050 ? 240 : 280);
  expect(result.pickerLabel!.width).toBeGreaterThan(120);
  expect(result.slots.length).toBeGreaterThanOrEqual(1);
  for (const slot of [...result.slots, result.createSlot!]) expect(Math.abs(slot.width / result.hotbarZoom - 56)).toBeLessThanOrEqual(1);
  for (const slot of [...result.slots, result.createSlot!]) { expect(slot.left).toBeGreaterThanOrEqual(0); expect(slot.right).toBeLessThanOrEqual(width); }
});

nativeTest("R2-23 Chinese accounts distinguish accounts from players and translate model names", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 }); await prepare(page, { locale: "zh-CN" }); await navigate(page, "accounts");
  await expect(page.locator(".vx-accounts-page h1")).toHaveText("角色");
  await expect(page.getByRole("button", { name: "添加账号", exact: true })).toBeVisible();
  await expect(page.locator(".vx-accounts-page")).not.toContainText(/Classic|Slim|添加角色/);
  await evidence(page, info, "accounts-terminology", { text: await page.locator(".vx-accounts-page").innerText() });
});

nativeTest("R2-24 empty servers retain a single explanation in the 380px detail frame", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 }); await prepare(page, { emptyServers: true }); await navigate(page, "multiplayer");
  const empty = page.locator(".vx-server-row--empty"); await expect(empty).toBeVisible();
  const result = await empty.evaluate(element => ({ height: element.getBoundingClientRect().height,
    border: getComputedStyle(element).borderTopWidth, borderStyle: getComputedStyle(element).borderTopStyle }));
  await evidence(page, info, "server-empty", result);
  await expect(page.getByText("No servers saved", { exact: true })).toHaveCount(1);
  expect(result.height).toBe(380); expect(result.border).toBe("1px"); expect(result.borderStyle).toBe("solid");
});

nativeTest("R2-25 keyboard traversal reaches the hotbar before the single animation control", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 }); await prepare(page, { instanceCount: 2 });
  await page.locator('[data-launch-action="idle"]').focus();
  const order: { text: string | null; recent: boolean; animation: boolean }[] = [];
  for (let index = 0; index < 30; index++) {
    await page.keyboard.press("Tab");
    const row = await page.evaluate(() => ({ text: document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.textContent ?? null,
      // L-03: the hotbar slots replace the Recent cards as the Home recent surface.
      recent: Boolean(document.activeElement?.closest("[data-home-hotbar]")), animation: Boolean(document.activeElement?.closest(".vx-home__animation-controls")) }));
    order.push(row); if (row.animation) break;
  }
  await evidence(page, info, "home-tab-order", order);
  expect(order.some(row => row.recent)).toBe(true); expect(order.at(-1)?.animation).toBe(true);
  await expect(page.locator('.vx-home__animation-controls[role],.vx-home__animation-controls[aria-label]')).toHaveCount(0);
  await expect(page.getByRole("group", { name: "Animation mode", exact: true })).toHaveCount(1);
});

nativeTest("R2-26 English wide cards retain the PCL version line and two-line names", async ({ page }, info) => {
  await page.setViewportSize({ width: 1920, height: 1080 });
  await prepare(page, { stress: true });
  await navigate(page, "library");
  const result = await page.locator('.vx-instance-card[data-instance-id="long-instance"]').evaluate(element => {
    const name = element.querySelector<HTMLElement>(".vx-instance-card__name")!;
    const version = element.querySelector<HTMLElement>(".vx-instance-card__versionline")!;
    const versionText = version.querySelector<HTMLElement>(".vx-instance-card__version")!;
    const loader = version.querySelector<HTMLElement>(".vx-instance-card__loader")!;
    const style = getComputedStyle(name);
    return { title: name.title, nameText: name.textContent, nameHeight: name.getBoundingClientRect().height,
      lineHeight: parseFloat(style.lineHeight),
      versionText: versionText.textContent, loaderText: loader.textContent, versionTitle: version.title,
      versionWidth: version.clientWidth, versionScrollWidth: version.scrollWidth,
      pathCount: element.querySelectorAll(".vx-instance-card__path").length };
  });
  await evidence(page, info, "library-long-version", result);
  // Beta.5 §3.2: name 16/24 600 clamped to two lines, then the PCL version line
  // ("Release 1.21.1" plus the loader, never the folder path); full text in title.
  expect(result.nameHeight).toBeLessThanOrEqual(result.lineHeight * 2 + .01);
  expect(result.title).toBe(result.nameText);
  expect.soft(result.versionText).toBe("Release 1.21.1");
  expect.soft(result.loaderText).toMatch(/Fabric/);
  // The title carries the full version directory id (the label shows the clean version).
  expect.soft(result.versionTitle).toContain("1.21.1");
  expect.soft(result.versionTitle).toContain("0.16.9");
  expect.soft(result.versionScrollWidth).toBeLessThanOrEqual(result.versionWidth);
  expect.soft(result.pathCount, "the card no longer shows a folder path").toBe(0);
});

nativeTest("R2-27 create-dialog segmented tracks fit their actual option content", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 }); await prepare(page); await navigate(page, "library");
  await page.locator('.vx-library-commandbar__actions').getByRole("button", { name: "Create instance", exact: true }).click();
  const dialog = page.locator('.vx-create-dialog[open]'); await expect(dialog).toHaveCSS("opacity", "1");
  const tracks = await dialog.locator('.vx-segmented').evaluateAll(elements => elements.map(element => {
    const bounds = element.getBoundingClientRect(), style = getComputedStyle(element);
    const children = [...element.querySelectorAll(':scope > button')].map(button => button.getBoundingClientRect());
    const contentWidth = Math.max(...children.map(rect => rect.right)) - Math.min(...children.map(rect => rect.left));
    const insets = [style.paddingLeft, style.paddingRight, style.borderLeftWidth, style.borderRightWidth].reduce((total, value) => total + parseFloat(value || "0"), 0);
    return { width: bounds.width, contentWidth, insets, fill: element.getAttribute("data-fill") };
  }));
  await evidence(page, info, "create-tracks", tracks);
  // Two segmented controls: the create-mode tabs in the header row stay exactly
  // as wide as their options, while the version-type toggle fills the main column.
  expect(tracks).toHaveLength(2);
  const main = await dialog.locator(".vx-create-column--main").boundingBox();
  const [modes, categories] = tracks;
  expect(modes.fill).toBe("false");
  expect(categories.fill, "the version-type toggle fills its column").toBe("true");
  // The main column keeps a 4 px inset for focus halos.
  expect(Math.abs(categories.width - (main!.width - 8))).toBeLessThanOrEqual(1);
  for (const track of tracks.filter(track => track.fill !== "true")) {
    expect(Math.abs(track.width - track.contentWidth - track.insets)).toBeLessThanOrEqual(1);
  }
});

nativeTest("R2-16/21 small counts use meta typography and resource titles keep whole-pixel line spacing", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await prepare(page, { stress: true });
  await navigate(page, "multiplayer");
  const count = await page.locator(".vx-server-rail__saved .vx-section-heading__count").evaluate(element => {
    const style = getComputedStyle(element);
    const probe = document.createElement("span"); probe.style.display = "none";
    probe.style.color = "var(--text-tertiary)"; probe.style.fontFamily = "var(--font-ui)"; document.body.append(probe);
    const tokens = getComputedStyle(probe), tertiary = tokens.color, uiFamily = tokens.fontFamily; probe.remove();
    return { size: style.fontSize, weight: style.fontWeight, family: style.fontFamily, numeric: style.fontVariantNumeric,
      color: style.color, tertiary, uiFamily, text: element.textContent };
  });
  // §4.6.1 sets the server count in --type-meta + tabular-nums + --text-tertiary,
  // never the Doto dot face.
  expect.soft(count.size).toBe("12px");
  expect.soft(count.weight).toBe("400");
  expect.soft(count.family).not.toContain("Doto");
  expect.soft(count.family).toBe(count.uiFamily);
  expect.soft(count.numeric).toBe("tabular-nums");
  expect.soft(count.color).toBe(count.tertiary);
  await page.evaluate(() => {
    const host = window as unknown as { __TAURI_INTERNALS__: { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> } };
    const invoke = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (name, args) => name === "list_local_resources"
      ? [{ name: "Typography fixture", fileName: "typography.zip", path: "C:\\SyntheticFixture\\typography.zip", enabled: true, size: 1024 }]
      : invoke(name, args);
  });
  await navigate(page, "library");
  await page.locator("article[data-instance-id] .vx-instance-card__select").first().click();
  await page.locator("#instance-tab-content").click();
  // The content tab lists every resource kind, so the same fixture can appear
  // once per kind; the typography contract is read from the first real row.
  const title = page.locator(".vx-resource-row strong").filter({ hasText: "Typography fixture" }).first();
  await expect(title).toBeVisible();
  const resource = await title.evaluate(element => {
    const style = getComputedStyle(element), parent = getComputedStyle(element.parentElement!);
    return { fontSize: style.fontSize, lineHeight: style.lineHeight, family: style.fontFamily,
      parentFontSize: parent.fontSize, parentLineHeight: parent.lineHeight, parentFamily: parent.fontFamily,
      step: getComputedStyle(document.documentElement).getPropertyValue("--lh-control").trim() };
  });
  await evidence(page, info, "typography-contract", { count, resource });
  expect.soft(resource.family).toBe(resource.parentFamily);
  // DL-01: line heights are whole pixels. The title takes the body-strong
  // composite's step instead of scaling the row's ratio.
  expect.soft(resource.fontSize).toBe(resource.parentFontSize);
  expect.soft(Number.isInteger(parseFloat(resource.lineHeight))).toBe(true);
  expect.soft(resource.lineHeight).toBe(resource.step);
});

nativeTest("R2-09 forced colors retain field boundaries and system-colored chevrons on four pages", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 }); await page.emulateMedia({ forcedColors: "active" }); await prepare(page, { stress: true });
  const results = [];
  for (const id of ["library", "discover", "downloads", "accounts"]) {
    await navigate(page, id);
    const result = await page.evaluate(() => {
      const probe = document.createElement("span"); probe.style.color = "CanvasText"; document.body.append(probe);
      const systemColor = getComputedStyle(probe).color; probe.style.color = "Highlight";
      const highlightColor = getComputedStyle(probe).color; probe.remove();
      // aria-hidden decorative SVGs remain visible and must be sampled.
      const visible = (element: Element) => element.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && !element.closest('[inert]');
      const fields = [...document.querySelectorAll('.vx-select__surface,.vx-library-page .vx-search,.vx-discover-search')].filter(visible).map(element => {
        const style = getComputedStyle(element); return { className: element.className, borderWidth: style.borderTopWidth, borderColor: style.borderTopColor, borderStyle: style.borderTopStyle };
      });
      const chevrons = [...document.querySelectorAll('.vx-select__chevron')].filter(visible).map(element => ({
        color: getComputedStyle(element).color, bounds: element.getBoundingClientRect().toJSON() }));
      const chromeIcons = [...document.querySelectorAll('.vx-window-chrome__brand svg,.vx-floating-nav__item>svg')].filter(visible).map(element => ({
        color: getComputedStyle(element).color, active: Boolean(element.closest('.vx-floating-nav__item.is-active')) }));
      return { systemColor, highlightColor, fields, chevrons, chromeIcons };
    });
    const screenshot = decodePng(await page.screenshot({ path: info.outputPath(`forced-${id}.png`), scale: "css" }));
    const rgb = result.systemColor.match(/[\d.]+/g)!.slice(0, 3).map(Number);
    const arrowPixels = result.chevrons.map(arrow => {
      let exactSystemPixels = 0;
      for (let y = Math.max(0, Math.floor(arrow.bounds.top)); y < Math.min(screenshot.height, Math.ceil(arrow.bounds.bottom)); y++)
        for (let x = Math.max(0, Math.floor(arrow.bounds.left)); x < Math.min(screenshot.width, Math.ceil(arrow.bounds.right)); x++) {
          const offset = (y * screenshot.width + x) * 4;
          if (rgb.every((channel, index) => screenshot.pixels[offset + index] === channel)) exactSystemPixels++;
        }
      return { ...arrow, exactSystemPixels };
    });
    results.push({ id, ...result, arrowPixels });
    for (const field of result.fields) { expect.soft(field.borderWidth, `${id} ${field.className}`).toBe("1px"); expect.soft(field.borderStyle).toBe("solid"); expect.soft(field.borderColor).toBe(result.systemColor); }
    for (const arrow of arrowPixels) { expect.soft(arrow.color).toBe(result.systemColor); expect.soft(arrow.exactSystemPixels).toBeGreaterThan(0); }
    for (const icon of result.chromeIcons) expect.soft(icon.color).toBe(icon.active ? result.highlightColor : result.systemColor);
  }
  await writeFile(info.outputPath("forced-fields.json"), JSON.stringify(results, null, 2));
});
