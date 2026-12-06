import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";

async function openPage(page: Page, id: string) {
  if (id === "downloads" || id === "accounts") await openLayerPage(page, id);
  else await page.locator(`[data-page="${id}"]`).click();
}

const pageIds = ["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"] as const;

async function navigate(page: Page, id: typeof pageIds[number]) {
  await openPage(page, id);
  await expect(page.locator(`[data-page="${id}"], [data-layer="${id}"]`)).toHaveAttribute("aria-current", "page");
  const ready = {
    home: "text=Christopher Alexander Montgomery III",
    library: "text=Christopher Alexander Montgomery III",
    discover: "text=Advanced Rendering Performance",
    multiplayer: "text=Community Survival",
    downloads: '[data-task-id="task-long"]',
    accounts: "text=LongPlayer_12345",
    settings: ".vx-settings-layout",
  }[id];
  // The page can contain hidden matches (for example a high-contrast text
  // fallback) before the visible inventory. The page is ready when one of the
  // matching elements is actually on screen; the visible server name wraps or
  // truncates with its full text in `title`.
  await expect(page.locator(ready).filter({ visible: true }).first()).toBeVisible();
}

async function expectUsable(page: Page) {
  const result = await page.evaluate(() => {
    const viewport = window.innerWidth;
    const offenders = [...document.querySelectorAll<HTMLElement>("button,input,select,textarea,a,h1,h2,h3,p,strong,small")]
      .filter((element) => {
        const style = getComputedStyle(element);
        if (style.display === "none" || style.visibility === "hidden") return false;
        const rect = element.getBoundingClientRect();
        return rect.width > 0 && (rect.left < -2 || rect.right > viewport + 2);
      })
      .map((element) => {
        const rect = element.getBoundingClientRect();
        return `${element.tagName}.${element.className}@${Math.round(rect.left)}..${Math.round(rect.right)}`;
      });
    const unnamed = [...document.querySelectorAll<HTMLElement>("button,a,input,select,textarea")]
      .filter((element) => {
        const style = getComputedStyle(element);
        if (style.display === "none" || style.visibility === "hidden" || element.closest("[aria-hidden='true']")) return false;
        const labels = "labels" in element && element.labels ? Array.from(element.labels as NodeListOf<HTMLLabelElement>).map((label) => label.textContent).join(" ") : "";
        const name = element.getAttribute("aria-label") || element.textContent || element.getAttribute("title") || labels || element.getAttribute("placeholder");
        return !name?.trim();
      })
      .map((element) => `${element.tagName}.${element.className}`);
    return { scrollWidth: document.documentElement.scrollWidth, viewport, offenders, unnamed };
  });
  expect(result.scrollWidth, JSON.stringify(result)).toBeLessThanOrEqual(result.viewport);
  expect(result.offenders, JSON.stringify(result)).toEqual([]);
  expect(result.unnamed, JSON.stringify(result)).toEqual([]);
}

async function expectKeyboardFocus(page: Page) {
  // §3.13: navigation focuses the arriving h1, but re-requesting the current
  // route is a scroll reset and keeps the old focus. Put the active page's h1
  // in a deterministic starting position before tabbing so this check reads the
  // next control's ring, not a race with page arrival.
  const heading = page.locator('[data-page-stage]:not([inert]) h1').first();
  await expect(heading).toBeVisible();
  await heading.evaluate(element => {
    const node = element as HTMLElement;
    if (!node.hasAttribute("tabindex")) node.tabIndex = -1;
    node.focus({ preventScroll: true });
  });
  await expect(heading).toBeFocused();
  await page.keyboard.press("Tab");
  const focus = await page.evaluate(() => {
    const element = document.activeElement as HTMLElement | null;
    if (!element || element === document.body || element === document.documentElement) return { name: "", outline: "" };
    const labels = "labels" in element && element.labels ? Array.from(element.labels as NodeListOf<HTMLLabelElement>).map((label) => label.textContent).join(" ") : "";
    // The Home picker and the launch capsule draw their ring on the jelly
    // wrapper (the button itself is transparent), as does the legacy glass
    // select; follow the same wrapper rule for all three.
    const ring = element.matches(".vx-select__button")
      ? element.closest(".vx-jelly-control, .vx-select--glass")
      : element.closest(".vx-jelly-control, .vx-home__picker-wrap, .vx-launch-console__launch-wrap");
    const outline = getComputedStyle(ring ?? element).outlineStyle;
    return {
      name: element.getAttribute("aria-label") || element.textContent || element.getAttribute("title") || labels || element.getAttribute("placeholder") || "",
      outline: outline === "none" && ring ? getComputedStyle(element).outlineStyle : outline,
    };
  });
  expect(focus.name.trim()).not.toBe("");
  expect(focus.outline).not.toBe("none");
}

test("200% pseudo-locale and schema-backed worst-case data stay usable at every supported width", async ({ page }) => {
  test.setTimeout(90_000);
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await installLauncherFixture(page, { stress: true, modrinthSearch: { hits: [{
    project_id: "advanced-rendering",
    slug: "advanced-rendering",
    title: "Advanced Rendering Performance and Compatibility Toolkit for Community Modpacks",
    description: "A detailed rendering toolkit for long-running community worlds, modpack reviewers, and players who need predictable frame pacing across many different hardware configurations.",
    icon_url: null,
    downloads: 12345678,
    author: "Senior Product Design Engineer, Platform Infrastructure",
    project_type: "mod",
    versions: ["1.21.1"],
  }, {
    project_id: "second-rendering",
    slug: "second-rendering",
    title: "Second Rendering Fixture",
    description: "A second result so the paged heading, filters and Load more are exercised.",
    icon_url: null,
    downloads: 1234,
    author: "Fixture Author",
    project_type: "mod",
    versions: ["1.21.1"],
  }], totalHits: 3 } });
  await page.goto("/?next-ui&stress-locale");
  await expect(page.locator("body")).toContainText("⟦");
  for (const width of [1050, 1440, 1920]) {
    await page.setViewportSize({ width, height: width === 1050 ? 720 : width === 1440 ? 930 : 1080 });
    for (const id of pageIds) {
      await navigate(page, id);
      const chrome = page.locator(".vx-window-chrome__bar");
      // The Home instance anchor is always mounted but display:none, and reports
      // a 0,0,0,0 rect; only rendered buttons participate in the neighbour check.
      const overlaps = await chrome.locator("button").evaluateAll(buttons => {
        const bounds = buttons.filter(button => button.getClientRects().length > 0)
          .map(button => button.getBoundingClientRect());
        return bounds.some((rect, index) => index > 0 && rect.left < bounds[index - 1].right - .5);
      });
      expect(overlaps, `Top-bar targets overlap at ${width}px on ${id} with expanded labels`).toBe(false);
      await expectUsable(page);
    }
  }
  await navigate(page, "home");
  // Home mounts its stage after the page swap; wait for the launch capsule before measuring it.
  await expect(page.locator("[data-launch-primary]")).toBeVisible();
  const overlap = await page.evaluate(() => {
    const launch = document.querySelector("[data-launch-primary]")!.getBoundingClientRect();
    const controls = document.querySelector(".vx-window-chrome__controls")!.getBoundingClientRect();
    return launch.left < controls.right && launch.right > controls.left && launch.top < controls.bottom && launch.bottom > controls.top;
  });
  expect(overlap).toBe(false);
  await expect(page.locator(".vx-home h1")).toBeFocused();
  await expectKeyboardFocus(page);
  expect(errors).toEqual([]);
});

test("empty accounts, instances, resources and tasks keep one useful state and no overflow", async ({ page }) => {
  await installLauncherFixture(page, { noAccount: true, noInstances: true });
  await page.setViewportSize({ width: 1050, height: 720 });
  await page.goto("/?next-ui");
  for (const id of pageIds) {
    await openPage(page, id);
    await expect(page.locator(`[data-page="${id}"], [data-layer="${id}"]`)).toHaveAttribute("aria-current", "page");
    await expectUsable(page);
    expect(await page.locator(".vx-empty").count()).toBeLessThanOrEqual(1);
  }
});

test("the maximum download history scrolls to its last task", async ({ page }) => {
  await installLauncherFixture(page, { stress: true });
  await page.setViewportSize({ width: 1050, height: 720 });
  await page.goto("/?next-ui");
  await openLayerPage(page, "downloads");
  await expect(page.locator('[data-task-id="task-long"]')).toBeVisible();
  const history = page.locator(".vx-task-section--history");
  const historyRows = history.locator("[data-task-id]");
  await expect(historyRows).toHaveCount(30);
  await expect(history.getByLabel("199 in history", { exact: true })).toBeVisible();
  for (const count of [60, 90, 120, 150, 180, 199]) {
    await history.getByRole("button", { name: "Show more", exact: true }).click();
    await expect(historyRows).toHaveCount(count);
  }
  await expect(page.locator("[data-task-id]")).toHaveCount(200);
  await expect(history.getByRole("button", { name: "Show more", exact: true })).toHaveCount(0);
  await page.locator("main").hover();
  await expect.poll(async () => {
    await page.mouse.wheel(0, 20000);
    return page.locator("main").evaluate((element) => element.scrollHeight - element.scrollTop - element.clientHeight);
  }, { timeout: 30000 }).toBeLessThanOrEqual(2);
  await expect(page.locator('[data-task-id="history-0"]')).toBeVisible();
  const bounds = await page.locator('[data-task-id="history-0"]').evaluate((element) => {
    const rect = element.getBoundingClientRect();
    return { top: rect.top, bottom: rect.bottom, viewport: window.innerHeight };
  });
  expect(bounds.top).toBeGreaterThanOrEqual(0);
  expect(bounds.bottom).toBeLessThanOrEqual(bounds.viewport);
});

for (const theme of ["dark", "light"] as const) {
  for (const effects of ["lite", "full"] as const) {
    test(`${theme} theme and ${effects} effects preserve content and focus`, async ({ page }) => {
      await installLauncherFixture(page, { theme, effects });
      await page.setViewportSize({ width: 1050, height: 720 });
      await page.goto("/?next-ui");
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      await expect(page.locator("html")).toHaveAttribute("data-effects", effects);
      for (const id of ["home", "library", "downloads"] as const) {
        await openPage(page, id);
        await expectUsable(page);
      }
      await expectKeyboardFocus(page);
    });
  }
}

test("reduced motion, reduced transparency and high contrast keep the saved quality and every action", async ({ page }) => {
  await installLauncherFixture(page, { effects: "full" });
  await page.addInitScript(() => {
    const original = window.matchMedia;
    window.matchMedia = (query: string) => {
      const media = original(query);
      const forced = query === "(prefers-reduced-motion: reduce)" || query === "(prefers-reduced-transparency: reduce)" || query === "(forced-colors: active)" || query === "(prefers-contrast: more)";
      if (!forced) return media;
      return new Proxy(media, {
        get(target, property, receiver) {
          if (property === "matches") return true;
          const value = Reflect.get(target, property, receiver);
          return typeof value === "function" ? value.bind(target) : value;
        },
      });
    };
  });
  await page.setViewportSize({ width: 1050, height: 720 });
  await page.goto("/?next-ui");
  await expect(page.locator("html")).toHaveAttribute("data-reduced-motion", "true");
  await expect(page.locator("html")).toHaveAttribute("data-reduced-transparency", "true");
  await expect(page.locator("html")).toHaveAttribute("data-high-contrast", "true");
  await expect(page.locator("html")).toHaveAttribute("data-effects", "full");
  await expect(page.locator("[data-launch-primary]")).toBeVisible();
  for (const id of pageIds) {
    await openPage(page, id);
    await expectUsable(page);
  }
});
