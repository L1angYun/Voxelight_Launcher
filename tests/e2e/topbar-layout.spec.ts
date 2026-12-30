import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";

const destinations = ["home", "library", "discover", "multiplayer", "settings"] as const;
const routes = [...destinations, "downloads", "accounts"] as const;
const locales = ["en-US", "es-ES", "ja-JP", "ko-KR", "ru-RU", "zh-CN", "zh-TW"] as const;

async function open(page: Page, route: typeof routes[number]) {
  if (route === "downloads" || route === "accounts") await openLayerPage(page, route);
  else await page.locator(`[data-page="${route}"]`).click();
  await expect(page.locator(`[data-page-stage="${route}"][data-exiting="false"]`)).toBeVisible();
}

async function setLocale(page: Page, locale: typeof locales[number]) {
  await installLauncherFixture(page, { language: "en-US" });
  await page.addInitScript(language => {
    type Api = { invoke(name: string, args?: unknown): Promise<unknown> };
    const host = window as unknown as { __TAURI_INTERNALS__?: Api };
    const wrap = (api: Api) => {
      const invoke = api.invoke;
      api.invoke = async (name, args) => {
        const data = await invoke(name, args);
        if (name === "bootstrap") (data as { config: { language: string } }).config.language = language;
        if (name === "get_system_appearance") (data as { locale: string }).locale = language;
        return data;
      };
    };
    let api = host.__TAURI_INTERNALS__;
    Object.defineProperty(host, "__TAURI_INTERNALS__", {
      configurable: true, enumerable: true, get: () => api, set(value: Api) { api = value; wrap(value); },
    });
    if (api) wrap(api);
  }, locale);
}

for (const locale of locales) {
  test(`five labels fit with the instance anchor at 1050 and 1440 in ${locale}`, async ({ page }, info) => {
    await setLocale(page, locale);
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("lang", locale);
    await open(page, "library");
    const measured = [];
    for (const width of [1050, 1440]) {
      await page.setViewportSize({ width, height: width === 1050 ? 720 : 930 });
      await page.evaluate(() => document.fonts.ready);
      const bar = page.locator(".vx-window-chrome__bar");
      const box = (await bar.boundingBox())!;
      expect(box).toEqual({ x: 24, y: 12, width: width - 48, height: 58 });
      const layout = await bar.evaluate(node => {
        const bounds = node.getBoundingClientRect();
        const controls = [...node.querySelectorAll("button")].map(el => {
          const rect = el.getBoundingClientRect();
          return { id: el.dataset.page ?? el.dataset.layer ?? el.getAttribute("aria-label"), left: rect.left, right: rect.right };
        });
        const cluster = [...node.querySelectorAll<HTMLElement>(".vx-topbar .vx-bar-control")].map(el => {
          const rect = el.getBoundingClientRect();
          return {
            id: el.dataset.layer ?? (el.classList.contains("vx-topbar__search") ? "search" : "instance"),
            width: rect.width, height: rect.height,
          };
        });
        const labels = [...node.querySelectorAll<HTMLElement>(".vx-floating-nav__label")].map(el => {
          const style = getComputedStyle(el);
          const range = document.createRange();
          range.selectNodeContents(el);
          const line = range.getClientRects()[0];
          return { text: el.textContent, elWidth: el.getBoundingClientRect().width, textWidth: line.width,
            lines: range.getClientRects().length, overflow: style.textOverflow };
        });
        return { bounds: { left: bounds.left, right: bounds.right }, controls, cluster, labels,
          scroll: [document.documentElement.scrollWidth, document.documentElement.clientWidth] };
      });
      expect(layout.labels).toHaveLength(5);
      expect(layout.labels.every(label => label.lines === 1 && label.overflow !== "ellipsis" && label.textWidth <= label.elWidth + .2)).toBe(true);
      expect(layout.controls.every((control, index) => control.left >= (layout.controls[index - 1]?.right ?? layout.bounds.left) - .2
        && control.right <= layout.bounds.right)).toBe(true);
      expect(layout.cluster.map(control => control.id)).toEqual(["instance", "search", "downloads", "accounts"]);
      expect(layout.cluster.every(control => control.height === 44)).toBe(true);
      expect(layout.cluster[0]?.width).toBe(width === 1050 ? 44 : 176);
      expect(layout.cluster[1]?.width).toBe(width === 1050 ? 44 : 168);
      expect(layout.scroll[0]).toBeLessThanOrEqual(layout.scroll[1]);
      await expect(page.locator("[data-layer]")).toHaveCount(2);
      if (width === 1050) await expect(page.locator(".vx-topbar__search-text")).toBeHidden();
      else await expect(page.locator(".vx-topbar__search-text")).toBeVisible();
      await expect(page.locator(".vx-topbar__instance-copy")).toHaveCSS("display", width === 1050 ? "none" : "grid");
      measured.push({ width, ...layout });
    }
    await info.attach("width-probe", { body: JSON.stringify(measured, null, 2), contentType: "application/json" });
  });
}

test("navigation, layer history, focus and command shortcuts", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await page.goto("/");
  const ribbon = page.locator(".vx-floating-nav");
  const lens = ribbon.locator(".vx-floating-nav__indicator-slot");
  const destinationBoxes = () => ribbon.locator("[data-page]").evaluateAll(elements => elements.map(el => el.getBoundingClientRect().toJSON()));
  await expect(lens).toHaveAttribute("data-visible", "true");
  await expect(page.locator(".vx-topbar__instance")).toBeHidden();
  const before = await destinationBoxes();
  for (const [index, route] of routes.entries()) {
    await page.keyboard.press(`Control+${index + 1}`);
    await expect(page.locator(`[data-page-stage="${route}"][data-exiting="false"]`)).toBeVisible();
    expect(await destinationBoxes()).toEqual(before);
  }
  await expect(lens).toHaveAttribute("data-visible", "false");
  await expect(page.locator(".vx-topbar__instance")).toBeVisible();
  await page.getByRole("button", { name: "Back to Settings" }).click();
  await expect(page.locator("[data-page=settings]")).toHaveAttribute("aria-current", "page");
  await expect(lens).toHaveAttribute("data-visible", "true");
  // Wait for the Settings stage to arrive (AnimatePresence mode="wait" after the
  // accounts exit) and take its h1 focus before opening the task layer: a late
  // arrival focus would otherwise blur and close the popover.
  await expect(page.locator('[data-page-stage="settings"][data-exiting="false"]')).toBeVisible();
  await expect(page.locator('[data-page-stage="settings"] h1')).toBeFocused();

  const download = page.locator("[data-layer=downloads]");
  // L-02: the bar indicator opens the task layer; its "Open Downloads" action
  // is the page entry and keeps the indicator as the layer-history opener.
  await download.click();
  await expect(page.locator(".vx-queue-popup:popover-open")).toBeVisible();
  await page.getByRole("button", { name: "Open Downloads", exact: true }).click();
  await expect(page.locator('.vx-downloads-page h1')).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(download).toBeFocused();
  await expect(page.locator("[data-page=settings]")).toHaveAttribute("aria-current", "page");

  await page.keyboard.press("Control+j");
  await expect(page.locator(".vx-queue-popup:popover-open")).toBeVisible();
  await page.keyboard.press("Control+j");
  await expect(page.locator("[data-page=settings]")).toHaveAttribute("aria-current", "page");
  await openLayerPage(page, "accounts");
  await page.keyboard.press("Alt+ArrowLeft");
  await expect(page.locator("[data-page=settings]")).toHaveAttribute("aria-current", "page");
  await openLayerPage(page, "downloads");
  await page.goBack();
  await expect(page.locator("[data-page=settings]")).toHaveAttribute("aria-current", "page");

  for (const shortcut of ["Control+k", "Control+Shift+k", "Control+p"]) {
    await page.keyboard.press(shortcut);
    await expect(page.locator(".vx-command-palette__input")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator(".vx-command-palette[open]")).toHaveCount(0);
  }
  const search = page.getByRole("button", { name: "Search launcher", exact: true }).first();
  await search.click();
  await expect(page.locator(".vx-command-palette__input")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(search).toBeFocused();

  await page.locator(".vx-skip-link").focus();
  for (const selector of [
    ...destinations.map(id => `[data-page="${id}"]`),
    ".vx-topbar__instance", ".vx-topbar__search", "[data-layer=downloads]", "[data-layer=accounts]",
    ".vx-window-chrome__controls button:nth-child(1)", ".vx-window-chrome__controls button:nth-child(2)",
    ".vx-window-chrome__controls button:nth-child(3)",
  ]) {
    await page.keyboard.press("Tab");
    await expect(page.locator(selector)).toBeFocused();
  }
});

test("frosted bar becomes opaque in Lite and selected routes retain a high-contrast outline", async ({ page }) => {
  await installLauncherFixture(page, { effects: "lite" });
  await page.goto("/?bar-material=frosted");
  const bar = page.locator(".vx-window-chrome__bar");
  await expect(bar.locator(".vx-window-chrome__material")).toBeHidden();
  await expect(bar).toHaveCSS("background-color", /^rgb\(/);
  await page.emulateMedia({ contrast: "more" });
  await expect(page.locator("[data-page=home]")).toHaveCSS("outline-style", "solid");
  await openLayerPage(page, "downloads");
  await expect(page.locator("[data-layer=downloads]")).toHaveCSS("outline-style", "solid");
  await page.emulateMedia({ forcedColors: "active" });
  await expect(page.locator("[data-layer=downloads]")).toHaveCSS("outline-style", "solid");
});

test.describe("queue indicator", () => {
  test.use({ deviceScaleFactor: 1.5 });
  for (const theme of ["dark", "light"] as const) for (const width of [1050, 1440]) {
    test(`${theme} ${width}: statuses and the completion flight stay in the shell off Downloads`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 1050 ? 720 : 930 });
      const capture = (state: string) => page.screenshot({
        path: info.outputPath(`discover__queue-${state}__${theme}-${width}.png`),
      });

      await installLauncherFixture(page, { language: "en-US", theme });
      await page.goto("/");
      await open(page, "discover");
      await page.mouse.move(8, 100);
      // Check each rendered frame within the same five-second window.
      await page.waitForFunction(() => {
        const bars = document.querySelectorAll(".vx-floating-nav");
        if (bars.length !== 1 || bars[0].getAttribute("data-motion-settled") !== "true") return false;
        const active = bars[0].querySelector('[data-page="discover"][aria-current="page"]')?.getBoundingClientRect();
        const lens = bars[0].querySelector(".vx-floating-nav__indicator-slot")?.getBoundingClientRect();
        return active && lens && active.width > 0 && Math.abs(lens.left - active.left) < 1 && Math.abs(lens.right - active.right) < 1;
      }, null, { timeout: 5_000 });
      await expect(page.locator(".vx-discover-page")).toBeVisible();
      const queue = page.locator("[data-layer=downloads]");
      const pulse = page.locator(".vx-window-rim__pulse");
      const comet = page.locator(".vx-topbar-flight .vx-completion-flight");
      let revision = 10;
      const task = { id: "shell-completion", kind: "install", target: "1.21.1", label: "Shell fixture",
        status: "running", stage: "download", completed: 1, total: 2, bytesCompleted: 512, bytesTotal: 1024,
        message: "", createdAt: "2026-12-05T00:00:00Z", updatedAt: "2026-12-05T00:00:00Z" };
      const emit = (status: string) => page.evaluate(payload => {
        const host = window as unknown as { __VX_EMIT__: (event: string, payload: unknown) => void };
        host.__VX_EMIT__("launcher://tasks", payload);
      }, { revision: ++revision, tasks: [{ ...task, status }] });

      await expect(queue).toHaveAttribute("data-queue-state", "idle");
      await emit("running");
      await expect(queue).toHaveAttribute("data-queue-state", "active");
      await expect(queue.locator(".vx-lattice-progress")).toHaveAttribute("data-percent", "50");
      const compact = (await queue.locator(".vx-topbar__progress").boundingBox())!;
      expect(compact.width).toBeCloseTo(24, 0);
      expect(compact.height).toBeCloseTo(6, 0);
      // A solid bar, half filled: the fill's right edge sits at the track's middle.
      await expect.poll(() => queue.locator(".vx-lattice-progress").evaluate(bar => {
        const track = bar.getBoundingClientRect(), fill = bar.querySelector(".vx-lattice-progress__fill")!.getBoundingClientRect();
        return Math.round((fill.right - track.left) / track.width * 100);
      })).toBe(50);
      await capture("active");
      await emit("failed");
      await expect(queue).toHaveAttribute("data-queue-state", "attention");
      await expect(queue.locator('[data-state="error"]')).toBeVisible();
      await expect(pulse).toHaveCount(0);
      await expect(comet).toHaveCount(0);
      await capture("attention");
      await emit("running");
      await expect(queue).toHaveAttribute("data-queue-state", "active");
      await emit("completed");
      await expect(queue.locator('[data-state="ok"]')).toBeVisible();
      await expect(comet).toHaveCount(1);
      await expect(pulse).toBeVisible();
      await expect(page.locator('[data-page="library"] .vx-floating-nav__count')).toHaveText("1");
      await expect(page.locator(".vx-discover-page h1")).toBeFocused();
      await capture("done");
    });
  }
});
