import { expect, test } from "@playwright/test";
import { fixtureInstanceIcon, installLauncherFixture } from "./fixtures";

const libraryButton = 'nav button[data-page="library"]';
const openCard = (id: string) => `.vx-instance-card[data-instance-id="${id}"] .vx-instance-card__select`;

async function openLibrary(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page.locator(libraryButton).click();
  await expect(page.getByRole("heading", { name: "游戏库", exact: true })).toBeVisible({ timeout: 15000 });
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1", { timeout: 15000 });
}

/** Wait until the cards and groups have finished arriving and gliding. */
async function settleCards(page: import("@playwright/test").Page) {
  await page.evaluate(() => new Promise<void>((resolve) => {
    let calm = 0;
    const check = () => {
      const elements = [...document.querySelectorAll<HTMLElement>(".vx-instance-card, .vx-library-group")];
      const still = elements.length > 0 && elements.every((element) => getComputedStyle(element).transform === "none"
        && getComputedStyle(element).translate === "none" && element.getAnimations().length === 0);
      calm = still ? calm + 1 : 0;
      if (calm >= 2) resolve();
      else requestAnimationFrame(check);
    };
    requestAnimationFrame(check);
  }));
}

function folderRow(page: import("@playwright/test").Page, name: string) {
  return page.locator(".vx-library-folder").filter({ has: page.locator(".vx-rail-list__title", { hasText: name }) });
}

test("library keeps the 248 rail, 3 x 304 grid, 172 cards and opens the drawer", async ({ page }) => {
  const iconPath = "C:\\SyntheticFixture\\world\\icon.png";
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { instances: [{ iconPath }], instanceIcons: { [iconPath]: fixtureInstanceIcon }, launchDelay: 6000 });
  await openLibrary(page);
  const rail = await page.locator(".vx-library-rail").boundingBox();
  expect(Math.abs(rail!.width - 248)).toBeLessThanOrEqual(1);
  const cards = page.locator(".vx-instance-card");
  await expect(cards).toHaveCount(1);
  const card = await cards.first().boundingBox();
  expect(Math.abs(card!.width - 304)).toBeLessThanOrEqual(1);
  expect(Math.abs(card!.height - 172)).toBeLessThanOrEqual(2);
  const cardLocator = page.locator('[data-instance-id="fixture-world"]');
  await expect(cardLocator.locator(".vx-instance-icon-image")).toHaveJSProperty("naturalWidth", 1);
  await cardLocator.locator("[data-launch]").click();
  await expect(page.locator(".vx-running-strip")).toBeVisible();
  // The spec gives both the strip (3.2 line 242) and the preparing card
  // (3.2 line 249) a Cancel action, so scope the lookup to the strip.
  const stripCancel = page.locator(".vx-running-strip").getByRole("button", { name: "取消", exact: true });
  await expect(stripCancel).toBeVisible();
  await stripCancel.click();
  await expect(page.locator(".vx-running-strip")).toBeHidden({ timeout: 8000 });
  await cardLocator.locator(".vx-instance-card__select").click();
  await expect(page.getByRole("heading", { name: "合成测试世界", exact: true })).toBeVisible();
  await expect(page.locator(".vx-detail-header .vx-instance-icon-image")).toHaveAttribute("src", fixtureInstanceIcon);
  await page.getByRole("tab", { name: "内容", exact: true }).click();
  await expect(page.getByText("此分类暂无资源", { exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "实例设置", exact: true }).click();
  await expect(page.getByLabel("实例名称", { exact: true })).toHaveValue("合成测试世界");
});

test("browser Back restores the drawer entry until unsaved settings are discarded", async ({ page }) => {
  await installLauncherFixture(page, { instanceCount: 2, effects: "full" });
  await page.goto("/");
  await page.locator(libraryButton).click();
  const opener = page.locator(openCard("fixture-world"));
  await opener.click();
  const drawer = page.locator(".vx-detail-drawer");
  await drawer.locator('[role="tab"][data-tab="settings"]').click();
  const category = drawer.locator("#instance-category");
  await category.fill("dirty-category");
  const entry = await page.evaluate(() => history.state);
  expect(entry.vxDrawerSession).toBeTruthy();

  const confirmation = page.locator("dialog.vx-confirm-dialog[open]");
  await page.goBack();
  await expect(confirmation).toHaveCount(1);
  expect(await page.evaluate(() => history.state)).toEqual(entry);
  await page.goBack();
  await expect(confirmation).toHaveCount(1);
  expect(await page.evaluate(() => history.state)).toEqual(entry);
  await confirmation.locator("[data-confirm-cancel]").click();
  await expect(category).toHaveValue("dirty-category");

  await page.goBack();
  await expect(confirmation).toBeVisible();
  await confirmation.locator("[data-confirm-accept]").click();
  await expect(drawer).toHaveCount(0);
  await expect(opener).toBeFocused();
  await expect.poll(() => page.evaluate(() => history.state?.vxDrawerSession ?? null)).toBeNull();
});

test("the rail switches folders, shows skeletons and lists only the open folder", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, {
    folderSwitchDelay: 400,
    gameFolders: [
      { path: "C:\\SyntheticFixture", label: "Main", active: true },
      { path: "D:\\Second", label: "Second", active: false },
    ],
    instances: [
      { id: "main-one", name: "Main one", gameFolder: "C:\\SyntheticFixture" },
      { id: "second-one", name: "Second one", gameFolder: "D:\\Second" },
    ],
  });
  await openLibrary(page);
  await expect(page.locator(".vx-library-folder")).toHaveCount(2);
  await expect(page.locator('[data-instance-id="main-one"]')).toBeVisible();
  await expect(page.locator('[data-instance-id="second-one"]')).toHaveCount(0);
  await folderRow(page, "Second").locator(".vx-rail-list__button").click();
  await expect(page.locator(".vx-instance-card--skeleton")).toHaveCount(6);
  await expect(page.locator('[data-instance-id="second-one"]')).toBeVisible({ timeout: 5000 });
  await expect(page.locator('[data-instance-id="main-one"]')).toHaveCount(0);
  await expect(page.locator(".vx-page-header")).toContainText("Second");
  await expect(folderRow(page, "Second").locator(".vx-rail-list__button")).toHaveAttribute("aria-current", "true");
  const grid = await page.locator(".vx-library-content").evaluate((element) =>
    getComputedStyle(element).gridTemplateColumns.split(" ").filter(Boolean).length);
  expect(grid).toBe(2);
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test("the list view keeps the lattice frame inside the workspace and ellipsises its labels", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, {
    instances: [{ loader: "fabric", loaderVersion: "0.16.9+build.20261203.abcdef" }],
  });
  await openLibrary(page);
  await page.getByRole("button", { name: "列表视图", exact: true }).click();
  await expect(page.locator(".vx-instance-card--list")).toHaveCount(1);
  const result = await page.evaluate(() => {
    const workspace = document.querySelector<HTMLElement>(".vx-library-workspace")!;
    const loader = document.querySelector<HTMLElement>(".vx-instance-card--list .vx-instance-card__loader")!;
    const version = document.querySelector<HTMLElement>(".vx-instance-card--list .vx-instance-card__version")!;
    return {
      workspace: workspace.scrollWidth - workspace.clientWidth,
      loaderDisplay: getComputedStyle(loader).display,
      loaderOverflow: getComputedStyle(loader).textOverflow,
      loaderClipped: loader.scrollWidth > loader.clientWidth,
      versionDisplay: getComputedStyle(version).display,
      versionOverflow: getComputedStyle(version).textOverflow,
    };
  });
  expect(result.workspace).toBeLessThanOrEqual(0);
  expect(result.loaderDisplay).toBe("block");
  expect(result.loaderOverflow).toBe("ellipsis");
  expect(result.loaderClipped).toBe(true);
  expect(result.versionDisplay).toBe("block");
  expect(result.versionOverflow).toBe("ellipsis");
});

test("a download installing into the current folder leaves the rail on that folder", async ({ page }) => {
  await installLauncherFixture(page, {
    gameFolderDownloadActive: true,
    gameFolders: [
      { path: "C:\\SyntheticFixture", label: "Main", active: true },
      { path: "D:\\Second", label: "Second", active: false },
    ],
    instances: [{ id: "main-one", name: "Main one", gameFolder: "C:\\SyntheticFixture" }],
  });
  await openLibrary(page);
  await folderRow(page, "Second").locator(".vx-rail-list__button").click();
  await expect(page.getByText("有下载正在安装到这个文件夹，完成后再切换。", { exact: true })).toBeVisible();
  await expect(page.locator(".vx-library-stage")).toHaveAttribute("data-folder-path", "C:\\SyntheticFixture");
  await expect(folderRow(page, "Main").locator(".vx-rail-list__button")).toHaveAttribute("aria-current", "true");
});

test("selection supports the keyboard model and compares two or three instances", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { instanceCount: 3 });
  await openLibrary(page);
  const selectMode = page.getByRole("button", { name: "批量选择", exact: true });
  await selectMode.click();
  await expect(selectMode).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".vx-instance-card__check input")).toHaveCount(3);
  const first = page.locator(openCard("fixture-world"));
  await first.focus();
  await page.keyboard.press("Control+a");
  await expect(page.locator(".vx-fluid-tray--sticky [role='status']")).toHaveText("已选择 3 个");
  await page.keyboard.press("Escape");
  await expect(page.locator(".vx-fluid-tray--sticky [role='status']")).toHaveText("选择实例以比较、隐藏或移到回收站");
  await page.keyboard.press("Escape");
  await expect(page.locator(".vx-instance-card__check")).toHaveCount(0);
  await selectMode.click();
  await page.locator(openCard("fixture-world")).click();
  await page.locator(openCard("fixture-world-002")).click();
  await expect(page.locator(".vx-fluid-tray--sticky [role='status']")).toHaveText("已选择 2 个");
  const compare = page.getByRole("button", { name: "比较", exact: true });
  await expect(compare).toBeEnabled();
  await compare.click();
  const dialog = page.locator("dialog.vx-compare-dialog");
  await expect(dialog).toBeVisible();
  // The sheet is 800 wide (3.2 line 257 / 5.3 P25); its entrance scales from
  // 0.98, so measure only after the transform has settled to none.
  await expect(dialog).toHaveCSS("transform", "none");
  const box = await dialog.boundingBox();
  expect(Math.abs(box!.width - 800)).toBeLessThanOrEqual(2);
  await expect(dialog.locator(".vx-fluted-band")).toHaveCount(0);
  await expect(dialog.locator(".vx-compare-col-head")).toHaveCount(2);
  const heads = await dialog.locator(".vx-compare-col-name").evaluateAll((elements) =>
    elements.map((element) => element.scrollWidth <= element.clientWidth));
  expect(heads.every(Boolean)).toBe(true);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(compare).toBeFocused();
});

test("the folder menu renames, reorders and removes without touching files", async ({ page }) => {
  await installLauncherFixture(page, {
    gameFolders: [
      { path: "C:\\SyntheticFixture", label: "Main", active: true },
      { path: "D:\\Second", label: "Second", active: false },
    ],
    instances: [{ id: "main-one", name: "Main one", gameFolder: "C:\\SyntheticFixture" }],
  });
  await openLibrary(page);
  const openMenu = async (name: string) => {
    const row = folderRow(page, name);
    // 3.2 line 244: the ⋯ IconButton appears on hover/focus. Playwright does
    // not synthesise hover before its hit test, so reveal the row first.
    await row.hover();
    await row.locator(".vx-library-folder__menu").click();
  };
  await openMenu("Main");
  await page.getByRole("menuitem", { name: "重命名", exact: true }).click();
  const rename = page.locator("dialog[open]").filter({ hasText: "重命名游戏文件夹" });
  await rename.getByLabel("显示名称").fill("Renamed");
  await rename.getByRole("button", { name: "保存名称", exact: true }).click();
  await expect(folderRow(page, "Renamed")).toHaveCount(1);

  await openMenu("Renamed");
  await page.getByRole("menuitem", { name: "下移", exact: true }).click();
  await expect.poll(async () => page.locator(".vx-library-folder .vx-rail-list__title")
    .evaluateAll((elements) => elements.map((element) => element.textContent))).toEqual(["Second", "Renamed"]);

  await openMenu("Renamed");
  await page.getByRole("menuitem", { name: "移出列表", exact: true }).click();
  const remove = page.locator("dialog[open]").filter({ hasText: "将 Renamed 移出列表？" });
  await remove.getByRole("radio", { name: "清理 Voxelight 的配置" }).check();
  await remove.getByRole("button", { name: "移出列表", exact: true }).click();
  await expect(folderRow(page, "Renamed")).toHaveCount(0);
  await expect(page.locator('[data-instance-id="main-one"]')).toHaveCount(0);
  await expect(folderRow(page, "Second").locator(".vx-rail-list__button")).toHaveAttribute("aria-current", "true");
});

test("the rail adds a folder through the picker and its naming dialog", async ({ page }) => {
  await installLauncherFixture(page, { chosenGameFolder: "C:\\AddedFolder", instanceCount: 2 });
  await openLibrary(page);
  await page.getByRole("button", { name: "新建游戏文件夹", exact: true }).click();
  const dialog = page.locator("dialog[open]").filter({ hasText: "新建游戏文件夹" });
  await dialog.getByLabel("显示名称").fill("Adventure");
  await dialog.getByRole("button", { name: "添加文件夹", exact: true }).click();
  await expect(folderRow(page, "Adventure")).toHaveCount(1);
});

test("an empty folder keeps the rail and one primary, with no create tile", async ({ page }) => {
  await installLauncherFixture(page, { noInstances: true });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(0);
  await expect(page.locator(".vx-library-empty-panel")).toBeVisible();
  await expect(page.locator(".vx-page-header__actions [data-variant='primary']")).toHaveCount(0);
  await expect(page.locator(".vx-library-empty-panel [data-variant='primary']")).toHaveCount(1);
  await expect(page.locator(".vx-library-empty-panel button")).toHaveText(["创建实例", "导入整合包", "导入已有游戏"]);
  await expect(page.locator(".vx-library-rail")).toBeVisible();
  // The empty folder has no toolbar; its actions are in the header instead.
  await expect(page.locator(".vx-library-toolbar")).toHaveCount(0);
  await expect(page.locator(".vx-page-header__actions .vx-library-more")).toBeVisible();
});

for (const view of ["grid", "list"] as const) test(`a search fades what it drops where it stood in the ${view}`, async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [
    { name: "Alpha", loader: "fabric" }, { name: "Beta", loader: "fabric" }, { name: "Gamma", loader: "forge" }, { name: "Delta", loader: "quilt" },
  ] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(4);
  if (view === "list") {
    await page.getByRole("button", { name: "列表视图", exact: true }).click();
    await expect(page.locator(".vx-instance-card--list")).toHaveCount(4);
  }
  await settleCards(page);
  await page.evaluate(() => {
    const cards = [...document.querySelectorAll<HTMLElement>(".vx-instance-card")].map((element) => {
      const { x, y } = element.getBoundingClientRect();
      return { element, name: element.querySelector(".vx-instance-card__name")!.textContent!, x, y };
    });
    const seen: { name: string; moved: number; opacity: number; inert: boolean }[] = [];
    Object.assign(window, { seen });
    const sample = () => {
      for (const { element, name, x, y } of cards) {
        if (!element.isConnected || name === "Delta") continue;
        const now = element.getBoundingClientRect();
        const group = element.closest<HTMLElement>(".vx-library-group")!;
        seen.push({ name, moved: Math.hypot(now.x - x, now.y - y), opacity: Number(getComputedStyle(element).opacity) * Number(getComputedStyle(group).opacity), inert: group.inert });
      }
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
  await page.locator(".vx-library-commandbar input").first().fill("Delta");
  await expect(page.locator(".vx-instance-card")).toHaveCount(1);
  const seen = await page.evaluate(() => (window as unknown as { seen: { name: string; moved: number; opacity: number; inert: boolean }[] }).seen);
  expect(seen.some(({ opacity }) => opacity < 1), "they fade").toBe(true);
  expect(Math.max(...seen.map(({ moved }) => moved)), "and stay where they were").toBeLessThanOrEqual(2);
  expect(seen.filter(({ name, opacity }) => name === "Gamma" && opacity < 0.95).every(({ inert }) => inert), "a group on its way out is no longer read").toBe(true);
});

test("a search that drops a card while an earlier search still glides leaves it where it stood", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [
    { name: "Alpha", loader: "fabric" }, { name: "Beta", loader: "fabric" }, { name: "Gamma", loader: "forge" }, { name: "Delta", loader: "quilt" },
  ] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(4);
  await settleCards(page);
  const start = await page.evaluate(async () => {
    const input = document.querySelector<HTMLInputElement>(".vx-library-commandbar input")!;
    const set = (value: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const beta = [...document.querySelectorAll<HTMLElement>(".vx-instance-card")]
      .find((card) => card.querySelector(".vx-instance-card__name")?.textContent === "Beta")!;
    const start: { current: { x: number; y: number; translate: string } | null } = { current: null };
    await new Promise<void>((resolve) => {
      const observer = new MutationObserver(() => {
        const style = getComputedStyle(beta);
        if (style.translate === "none") return;
        observer.disconnect();
        const rect = beta.getBoundingClientRect();
        start.current = { x: rect.x, y: rect.y, translate: style.translate };
        resolve();
      });
      observer.observe(beta, { attributes: true, attributeFilter: ["style"] });
      set("Beta");
    });
    return start.current;
  });
  expect(start, "the card was gliding when it was dropped").not.toBeNull();
  expect(start!.translate).not.toBe("none");
  await page.evaluate((origin) => {
    const input = document.querySelector<HTMLInputElement>(".vx-library-commandbar input")!;
    const set = (value: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const beta = [...document.querySelectorAll<HTMLElement>(".vx-instance-card")]
      .find((card) => card.querySelector(".vx-instance-card__name")?.textContent === "Beta")!;
    const seen: number[] = [];
    const sample = () => {
      if (!beta.isConnected) return;
      const rect = beta.getBoundingClientRect();
      seen.push(Math.hypot(rect.x - origin.x, rect.y - origin.y));
      requestAnimationFrame(sample);
    };
    Object.assign(window, { seen });
    set("Delta");
    sample();
  }, start!);
  await expect(page.locator(".vx-instance-card")).toHaveCount(1);
  await expect.poll(() => page.evaluate(() => (window as unknown as { seen: number[] }).seen.length)).toBeGreaterThan(0);
  const moved = await page.evaluate(() => (window as unknown as { seen: number[] }).seen);
  expect(Math.max(...moved), "and it faded where it stood").toBeLessThanOrEqual(2);
});

test("a search that drops a card still on its way in fades it from what was seen", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [
    { name: "Alpha", loader: "fabric" }, { name: "Beta", loader: "fabric" }, { name: "Gamma", loader: "forge" }, { name: "Delta", loader: "quilt" },
  ] });
  await page.goto("/");
  await page.locator(libraryButton).click();
  const { seen, starts, frames } = await page.evaluate(async () => {
    const find = () => [...document.querySelectorAll<HTMLElement>(".vx-instance-card")]
      .find((card) => card.querySelector(".vx-instance-card__name")?.textContent === "Beta");
    const arrival = (card: HTMLElement | undefined) => card?.getAnimations()
      .find((animation) => (animation as CSSAnimation).animationName === "vx-arrive-rise");
    let card = find();
    while (!arrival(card)) {
      await new Promise(requestAnimationFrame);
      card = find();
    }
    if (!card) throw new Error("no card");
    // Hold the card partway in, however slow the frames are.
    const rise = arrival(card)!;
    const timing = rise.effect!.getComputedTiming();
    rise.pause();
    rise.currentTime = Number(timing.delay) + Number(timing.duration) * 0.2;
    await new Promise(requestAnimationFrame);
    const seen = Number(getComputedStyle(card).opacity);
    // Every opacity the card is given from here on: where a fade the browser
    // plays starts, and each value written to the card frame by frame.
    const starts: number[] = [];
    const animate = card.animate.bind(card);
    card.animate = (keyframes, options) => {
      const opacity = (keyframes as { opacity?: Array<number | string | null> } | null)?.opacity;
      if (Array.isArray(opacity) && opacity.length) starts.push(Number(opacity[0]));
      return animate(keyframes, options);
    };
    let written = card.style.opacity;
    const observer = new MutationObserver(() => {
      if (card.style.opacity === written) return;
      written = card.style.opacity;
      if (written !== "") starts.push(Number(written));
    });
    observer.observe(card, { attributes: true, attributeFilter: ["style"] });
    const input = document.querySelector<HTMLInputElement>(".vx-library-commandbar input")!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Delta");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    const frames: number[] = [];
    while (card.isConnected) {
      await new Promise(requestAnimationFrame);
      if (card.isConnected) frames.push(Number(getComputedStyle(card).opacity));
    }
    observer.disconnect();
    return { seen, starts, frames };
  });
  expect(seen, "the card was partway in").toBeGreaterThan(0.1);
  expect(seen).toBeLessThan(0.9);
  expect(starts.length, "the card was given a fade").toBeGreaterThan(0);
  expect(Math.max(...starts), `its fade starts from what was seen (${seen}) and only goes down: ${starts.join(" ")}`).toBeLessThanOrEqual(seen + 0.02);
  expect(Math.max(...frames, 0), `and never shows more of itself: ${frames.join(" ")}`).toBeLessThanOrEqual(seen + 0.02);
});

test("a card still on its way in glides from where it was seen when a search moves it", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [
    { name: "Alpha", loader: "fabric" }, { name: "Beta", loader: "fabric" }, { name: "Gamma", loader: "fabric" }, { name: "Delta", loader: "fabric" },
  ] });
  await page.goto("/");
  await page.locator(libraryButton).click();
  const way = await page.evaluate(async () => {
    const find = () => [...document.querySelectorAll<HTMLElement>(".vx-instance-card")]
      .find((card) => card.querySelector(".vx-instance-card__name")?.textContent === "Gamma");
    const arrival = (card: HTMLElement | undefined) => card?.getAnimations()
      .find((animation) => (animation as CSSAnimation).animationName === "vx-arrive-rise");
    let card = find();
    while (!arrival(card)) {
      await new Promise(requestAnimationFrame);
      card = find();
    }
    if (!card) throw new Error("no card");
    // Hold the card halfway up, however slow the frames are.
    const rise = arrival(card)!;
    const timing = rise.effect!.getComputedTiming();
    rise.pause();
    rise.currentTime = Number(timing.delay) + Number(timing.duration) * 0.5;
    await new Promise(requestAnimationFrame);
    const before = card.getBoundingClientRect();
    const place = { left: card.offsetLeft, top: card.offsetTop };
    const input = document.querySelector<HTMLInputElement>(".vx-library-commandbar input")!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Gamma");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    for (const end = performance.now() + 5000; performance.now() < end;) {
      await new Promise(requestAnimationFrame);
      if (card.offsetLeft === place.left && card.offsetTop === place.top) continue;
      const after = card.getBoundingClientRect();
      return { moved: Math.hypot(card.offsetLeft - place.left, card.offsetTop - place.top), shown: Math.hypot(after.x - before.x, after.y - before.y) };
    }
    return null;
  });
  expect(way, "the search moved the card").not.toBeNull();
  expect(way!.moved, "to another place in the grid").toBeGreaterThan(100);
  // A card that jumped shows the whole way at once; one that glides has barely left.
  expect(way!.shown, "it is still about where it was seen when its place changes").toBeLessThan(way!.moved * 0.05);
});

test("a card brought back during its fade glides from where it was fading", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [
    { name: "Alpha", loader: "fabric" }, { name: "Beta", loader: "fabric" }, { name: "Gamma", loader: "fabric" }, { name: "Delta", loader: "fabric" },
  ] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(4);
  await settleCards(page);
  const way = await page.evaluate(async () => {
    const input = document.querySelector<HTMLInputElement>(".vx-library-commandbar input")!;
    const set = (value: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const delta = [...document.querySelectorAll<HTMLElement>(".vx-instance-card")]
      .find((card) => card.querySelector(".vx-instance-card__name")?.textContent === "Delta")!;
    // Hold its fade where it starts, however slow the frames are.
    let fading: Animation | null = null;
    const animate = delta.animate.bind(delta);
    delta.animate = (keyframes, options) => {
      const animation = animate(keyframes, options);
      const opacity = (keyframes as { opacity?: Array<number | string | null> } | null)?.opacity;
      if (Array.isArray(opacity) && Number(opacity[opacity.length - 1]) === 0) {
        animation.pause();
        fading = animation;
      }
      return animation;
    };
    set("Alpha");
    for (const end = performance.now() + 5000; !fading && performance.now() < end;) await new Promise(requestAnimationFrame);
    if (!fading) return null;
    await new Promise(requestAnimationFrame);
    const before = delta.getBoundingClientRect();
    const place = { left: delta.offsetLeft, top: delta.offsetTop };
    set("Delta");
    for (const end = performance.now() + 5000; performance.now() < end;) {
      await new Promise(requestAnimationFrame);
      if (delta.offsetLeft === place.left && delta.offsetTop === place.top) continue;
      const after = delta.getBoundingClientRect();
      return { moved: Math.hypot(delta.offsetLeft - place.left, delta.offsetTop - place.top), shown: Math.hypot(after.x - before.x, after.y - before.y) };
    }
    return { moved: 0, shown: 0 };
  });
  expect(way, "the card was fading").not.toBeNull();
  expect(way!.moved, "and came back at another place in the grid").toBeGreaterThan(100);
  expect(way!.shown, "it is still about where it was fading when it comes back").toBeLessThan(way!.moved * 0.05);
  await settleCards(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(1);
  await expect(page.locator(".vx-instance-card")).toHaveCSS("opacity", "1");
});

test("an instance that a quick search dropped and brought back is there again", async ({ page }) => {
  await installLauncherFixture(page, { effects: "full", instances: [{ name: "Pine" }, { name: "Port" }, { name: "Bay" }] });
  await openLibrary(page);
  const cards = page.locator(".vx-instance-card");
  await expect(cards).toHaveCount(3);
  await page.waitForTimeout(800);
  for (const gap of [50, 70, 90]) {
    await page.locator(".vx-library-commandbar input").first().evaluate(async (input: HTMLInputElement, step) => {
      const type = (value: string) => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      };
      const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
      type("p"); await pause(50); type("pi"); await pause(step); type("");
    }, gap);
    await page.waitForTimeout(700);
    await expect(cards).toHaveCount(3);
    expect(await cards.evaluateAll((all) => all.map((card) => [getComputedStyle(card).opacity, (card as HTMLElement).inert]))).toEqual([["1", false], ["1", false], ["1", false]]);
  }
});

test("a card that comes back with a long list is there again", async ({ page }) => {
  test.setTimeout(120000);
  // 41 cards change at once, 40 glide: the way back crosses that line while cards still fade.
  const instances = [...Array.from({ length: 38 }, (_, index) => ({ name: `Port ${index}` })), { name: "Pine" }, { name: "Pi" }, { name: "Bay" }];
  await installLauncherFixture(page, { effects: "full", instances });
  await openLibrary(page);
  const cards = page.locator(".vx-instance-card");
  await expect(cards).toHaveCount(41);
  await settleCards(page);
  for (const gap of [40, 60, 80]) {
    await page.locator(".vx-library-commandbar input").first().evaluate(async (input: HTMLInputElement, step) => {
      const type = (value: string) => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      };
      const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
      type("p"); await pause(600); type("pi"); await pause(50); type("pin"); await pause(step); type("");
    }, gap);
    await expect(cards).toHaveCount(41);
    await expect.poll(
      () => cards.evaluateAll((all) => all.filter((card) => getComputedStyle(card).opacity !== "1" || (card as HTMLElement).inert).length),
      { timeout: 8000, message: "every card that came back finishes arriving" },
    ).toBe(0);
  }
});

test("a card of a long list leaves from its place when a later search drops it", async ({ page }) => {
  const instances = [...Array.from({ length: 38 }, (_, index) => ({ name: `Bay ${index}` })), { name: "Port A" }, { name: "Port B" }, { name: "Pine" }];
  await installLauncherFixture(page, { effects: "full", instances });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(41);
  const search = page.locator(".vx-library-commandbar input").first();
  await search.fill("p");
  await expect(page.locator(".vx-instance-card")).toHaveCount(3);
  await page.waitForTimeout(600);
  // The cards were there before the list was short enough to glide.
  const popped = await search.evaluate(async (input: HTMLInputElement) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "pine");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
    return [...document.querySelectorAll<HTMLElement>(".vx-instance-card[inert], .vx-instance-card")].filter((card) => !card.textContent!.includes("Pine")).map((card) => getComputedStyle(card).position);
  });
  expect(popped).toEqual(["absolute", "absolute"]);
});

test("a card of a long list glides to its place in the short one", async ({ page }) => {
  test.setTimeout(120000);
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: Array.from({ length: 48 }, (_, index) => ({ name: index === 8 ? "Pine" : index === 1 ? "Port" : `World ${index}` })) });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(48);
  await settleCards(page);
  const way = await page.locator(".vx-library-commandbar input").first().evaluate(async (input: HTMLInputElement) => {
    const tops: Record<string, number[]> = { p: [], pine: [] };
    const findPine = () => [...document.querySelectorAll<HTMLElement>(".vx-instance-card:not([inert])")]
      .find((item) => item.textContent!.includes("Pine"))!;
    for (const text of ["p", "pine"]) {
      const before = Math.round(findPine().getBoundingClientRect().left + findPine().getBoundingClientRect().top);
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      const places: number[] = [];
      const end = performance.now() + 6000;
      while (performance.now() < end) {
        await new Promise(requestAnimationFrame);
        const card = findPine();
        const { left, top } = card.getBoundingClientRect();
        const place = Math.round(left + top);
        places.push(place);
        const moving = card.style.translate !== "" && card.style.translate !== "none";
        if (!moving && place !== before) break;
      }
      tops[text] = places;
    }
    return tops;
  });
  for (const [text, places] of Object.entries(way)) expect(new Set(places).size, `${text}: ${places.slice(0, 12).join(" ")}`).toBeGreaterThan(4);
});

test("a heading that glides comes back once, without a second entry", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { effects: "full", instances: [
    { name: "Alpha", loader: "fabric" }, { name: "Beta", loader: "fabric" }, { name: "Gamma", loader: "forge" }, { name: "Delta", loader: "quilt" },
  ] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(4);
  await page.waitForTimeout(800);
  // The test browser renders in software, a few frames a second with every
  // effect on, so sampling frames can miss the whole way. The heading's own
  // animations are read instead: what they are, and the opacity they give.
  await page.evaluate(() => {
    const group = [...document.querySelectorAll<HTMLElement>(".vx-library-group")].find((item) => item.textContent!.includes("Delta"))!;
    const heading = group.querySelector<HTMLElement>(".vx-library-group__heading")!;
    const started: Animation[] = [], entries: string[] = [];
    Object.assign(window, { headingAnimations: started, entries });
    heading.addEventListener("animationstart", (event) => entries.push((event as AnimationEvent).animationName));
    const animate = heading.animate.bind(heading);
    heading.animate = (keyframes, options) => {
      const animation = animate(keyframes, options);
      started.push(animation);
      return animation;
    };
  });
  await page.locator(".vx-library-commandbar input").first().fill("Delta");
  await expect.poll(() => page.evaluate(() => (window as unknown as { headingAnimations: Animation[] }).headingAnimations.length), { timeout: 3000 }).toBeGreaterThan(0);
  const way = await page.evaluate(async () => {
    const { headingAnimations, entries } = window as unknown as { headingAnimations: Animation[]; entries: string[] };
    const animation = headingAnimations[0]!;
    const heading = (animation.effect as KeyframeEffect).target as HTMLElement;
    const duration = Number(animation.effect!.getComputedTiming().duration);
    const opacityAt = (share: number) => {
      animation.pause();
      animation.currentTime = duration * share;
      return Number(getComputedStyle(heading).opacity);
    };
    const middle = opacityAt(.5);
    animation.finish();
    const end = Number(getComputedStyle(heading).opacity);
    const after: number[] = [];
    for (let check = 0; check < 6; check += 1) {
      await new Promise((resolve) => setTimeout(resolve, 50));
      after.push(Number(getComputedStyle(heading).opacity));
    }
    return { count: headingAnimations.length, middle, end, after, entries };
  });
  expect(way.count, "the heading goes out and comes back once").toBe(1);
  expect(way.middle, "it goes out for the way").toBeLessThan(.05);
  expect(way.end, "it comes back").toBeGreaterThan(.89);
  expect(Math.min(...way.after), "and stays once it is back").toBeGreaterThan(.89);
  expect(way.entries, "its first entry is not played again").not.toContain("vx-settle");
});

test("hiding the first instance hands the focus to the next one", async ({ page }) => {
  await installLauncherFixture(page, { effects: "full", instances: [{ name: "Alpha" }, { name: "Beta" }, { name: "Gamma" }] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(3);
  const second = await page.locator(".vx-instance-card").nth(1).getAttribute("data-instance-id");
  await page.getByRole("button", { name: "批量选择", exact: true }).click();
  await page.locator(".vx-instance-card__select").first().click();
  await page.locator(".vx-fluid-tray--sticky").getByRole("button", { name: "隐藏", exact: true }).click();
  await expect(page.locator(".vx-instance-card")).toHaveCount(2);
  await expect(page.locator(openCard(second!))).toBeFocused();
});

test("a hidden instance hands the focus on when its list is leaving, and only then", async ({ page }) => {
  const played = { lastPlayed: new Date().toISOString() };
  await installLauncherFixture(page, { effects: "full", instances: [{ name: "Alpha", ...played }, { name: "Beta", lastPlayed: undefined }, { name: "Gamma", lastPlayed: undefined }] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(3);
  const recent = page.locator(".vx-library-rail, .vx-library-page").first().getByRole("button", { name: "最近游玩", exact: true });
  await recent.click();
  await expect(page.locator(".vx-instance-card")).toHaveCount(1);
  await page.waitForTimeout(400);
  await page.getByRole("button", { name: "批量选择", exact: true }).click();
  await page.locator(".vx-instance-card__select").first().click();
  const hide = page.locator(".vx-fluid-tray--sticky").getByRole("button", { name: "隐藏", exact: true });
  const back = await recent.elementHandle();
  // The filter goes while the request runs: the next card is not on the page yet.
  await hide.evaluate((button: HTMLElement, filter) => { button.click(); (filter as HTMLElement).click(); }, back);
  await expect(page.locator(".vx-instance-card")).toHaveCount(2);
  await expect(page.locator(".vx-instance-card__select").first()).toBeFocused();
});

test("hiding from a card's menu leaves the search alone afterwards", async ({ page }) => {
  await installLauncherFixture(page, { effects: "full", instances: [{ name: "Alpha" }, { name: "Beta" }, { name: "Gamma" }] });
  await openLibrary(page);
  await expect(page.locator(".vx-instance-card")).toHaveCount(3);
  await page.locator(".vx-instance-card").first().getByRole("button", { name: "更多", exact: true }).click();
  await page.getByRole("menuitem", { name: /隐藏/ }).click();
  await expect(page.locator(".vx-instance-card")).toHaveCount(2);
  await expect(page.locator(".vx-instance-card__select").first()).toBeFocused();
  const search = page.locator(".vx-library-commandbar input").first();
  await search.click();
  await search.pressSequentially("amm", { delay: 60 });
  await expect(page.locator(".vx-instance-card")).toHaveCount(1);
  await expect(search).toBeFocused();
  await expect(search).toHaveValue("amm");
});

for (const effects of ["full", "lite"] as const) test(`the drawer's controls wait for their text, and its text for the sheet, in ${effects}`, async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { instanceCount: 4, effects });
  await openLibrary(page);
  await expect(page.locator(openCard("fixture-world"))).toBeVisible();
  await page.waitForTimeout(800);
  const seen = await page.evaluate(async (card) => {
    const frames: { step: string; sheet: number; body: number; presses: string }[] = [];
    const watch = async (step: string, ms: number) => {
      // A busy compositor may leave a transition pending at time zero.
      // Bound the CSS timeline separately and keep sampling until it settles.
      let settled = 0;
      for (const end = performance.now() + 3000; performance.now() < end;) {
        await new Promise(requestAnimationFrame);
        const sheet = document.querySelector(".vx-detail-drawer"), body = document.querySelector(".vx-detail-drawer__body");
        if (!sheet || !body) continue;
        const shown = Number(getComputedStyle(sheet).opacity);
        const opacity = Number(getComputedStyle(body).opacity), presses = getComputedStyle(body).pointerEvents;
        frames.push({ step, sheet: shown, body: opacity, presses });
        const fades = [...sheet.getAnimations(), ...body.getAnimations()]
          .filter(a => a instanceof CSSTransition && a.transitionProperty === "opacity");
        if (fades.some(a => Number(a.effect!.getComputedTiming().endTime) > ms)) {
          throw new Error(`Drawer ${step} fade exceeds ${ms} ms`);
        }
        settled = shown === 1 && opacity === 1 && presses === "auto" && !fades.length ? settled + 1 : 0;
        if (settled >= 2) return;
      }
      throw new Error(`Drawer ${step} did not reach its target`);
    };
    const open = () => document.querySelector<HTMLElement>(card)!.click();
    open(); await watch("open", 600);
    // The whole 80 ms exit can fit between two paints. Seek both live
    // transitions on one timeline and reverse them before the drawer unmounts.
    const sheet = document.querySelector(".vx-detail-drawer")!, body = document.querySelector(".vx-detail-drawer__body")!;
    const layer = sheet.closest(".vx-detail-drawer-layer")!;
    await new Promise<void>((resolve, reject) => {
      const observer = new MutationObserver(() => {
        if (layer.getAttribute("data-state") !== "closing") return;
        clearTimeout(timer);
        observer.disconnect();
        resolve();
      });
      const timer = setTimeout(() => {
        observer.disconnect();
        reject(new Error("Drawer did not start closing"));
      }, 3000);
      observer.observe(layer, { attributes: true, attributeFilter: ["data-state"] });
      document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    const exits = [...sheet.getAnimations(), ...body.getAnimations()].filter(a => a instanceof CSSTransition);
    for (let t = 0; t <= 300; t += 8) {
      for (const a of exits) a.currentTime = t;
      const shown = Number(getComputedStyle(sheet).opacity);
      frames.push({ step: "close", sheet: shown, body: Number(getComputedStyle(body).opacity), presses: getComputedStyle(body).pointerEvents });
      if (shown < .6) break;
    }
    open(); await watch("again", 600);
    return frames;
  }, openCard("fixture-world"));
  const open = seen.filter(({ step }) => step === "open");
  expect(open[0]).toMatchObject({ body: 0, presses: "none" });
  expect(open.filter(({ body }) => body < .05).every(({ presses }) => presses === "none"), "nobody presses what is not there yet").toBe(true);
  expect(Math.max(...open.filter(({ sheet }) => sheet < .6).map(({ body }) => body)), "the sheet covers the list first").toBeLessThan(.2);
  expect(open.at(-1)).toMatchObject({ sheet: 1, body: 1, presses: "auto" });
  // Closing and opening again in the middle: the text never stands on a sheet that is see-through.
  const turned = seen.filter(({ step }) => step !== "open");
  expect(turned.some(({ step, sheet }) => step === "close" && sheet > 0 && sheet < .6), "it was on its way out").toBe(true);
  expect(turned.filter(({ step }) => step === "close").every(({ presses }) => presses === "none")).toBe(true);
  expect(Math.max(...turned.filter(({ sheet }) => sheet < .6).map(({ body }) => body), 0)).toBeLessThan(.7);
  expect(turned.at(-1)).toMatchObject({ sheet: 1, body: 1, presses: "auto" });
});

test("the drawer header names the switched instance and navigation lets the drawer finish exiting", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { instanceCount: 4, effects: "full" });
  await page.goto("/");
  await page.locator(libraryButton).click();
  await page.locator(openCard("fixture-world")).click();
  const drawer = page.locator(".vx-detail-drawer");
  const title = drawer.locator("h1");
  await expect(title).toBeFocused();
  await page.keyboard.press("ArrowDown");
  const currentCard = page.locator(".vx-instance-card[data-drawer-current]");
  await expect(currentCard).toHaveAttribute("data-instance-id", "fixture-world-002");
  // The drawer header carries the instance and its position; no duplicate
  // floating cue competes with the page h1 behind the scrim.
  await expect(page.locator(".vx-detail-drawer__cue")).toHaveCount(0);
  await expect(title).toHaveText(await currentCard.locator(".vx-instance-card__name").innerText());
  await expect(drawer.locator(".vx-detail-drawer__position")).toHaveText("2 / 4");
  await expect(page.locator(".vx-library-stage .vx-lattice-frame[data-selected=true]").first()).toHaveCSS("visibility", "hidden");
  await drawer.evaluate(element => Promise.all(element.getAnimations().map(animation => animation.finished)));
  const [drawerBox, cardBox] = await Promise.all([drawer.boundingBox(), currentCard.boundingBox()]);
  expect(cardBox!.x).toBeGreaterThan(drawerBox!.x);

  await drawer.evaluate(element => {
    const evidence = document.createElement("output");
    evidence.hidden = true;
    evidence.id = "drawer-exit-probe";
    document.body.append(evidence);
    // The drawer fades out beside its place: how much of it still shows.
    const shown = () => getComputedStyle(element).opacity;
    // The outgoing page and the drawer share the 80 ms exit clock (2.6 line
    // 182). Read the final geometry in the capture phase of the drawer's own
    // transitionend: React unmounts it from a target-phase listener in that
    // same frame, and a per-frame sample can only observe the frame before the
    // end (≈90% progress), never the 100% geometry.
    let finalOpacity = "";
    const onTransitionEnd = (event: TransitionEvent) => {
      if (event.target !== element) return;
      if (event.propertyName !== "transform" && event.propertyName !== "opacity") return;
      finalOpacity = shown();
    };
    document.addEventListener("transitionend", onTransitionEnd, true);
    // Fallback if that event is swallowed (for example when the node is
    // removed in the same frame): the last sampled geometry after the
    // transition ran to completion is 0 as well.
    let lastSampled = "";
    const sample = () => {
      if (!element.isConnected) {
        evidence.value = finalOpacity || lastSampled;
        document.removeEventListener("transitionend", onTransitionEnd, true);
        return;
      }
      lastSampled = shown();
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
  await page.locator('nav button[data-page="home"]').click();
  await expect(drawer).toHaveCount(0);
  await expect(page.locator(".vx-home")).toBeVisible();
  await expect.poll(() => page.locator("#drawer-exit-probe").evaluate((element: HTMLOutputElement) => element.value)).not.toBe("");
  const lastOpacity = await page.locator("#drawer-exit-probe").evaluate((element: HTMLOutputElement) => element.value);
  expect(lastOpacity).not.toBe("");
  expect(Number(lastOpacity)).toBeLessThanOrEqual(0.01);
});

for (const mode of ["lite", "reduced motion", "high contrast", "forced colors"] as const) {
  test(`${mode} opens the drawer in place with the real identity`, async ({ page }) => {
    if (mode === "reduced motion") await page.emulateMedia({ reducedMotion: "reduce" });
    if (mode === "forced colors") await page.emulateMedia({ forcedColors: "active" });
    if (mode === "high contrast") {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-contrast", value: "more" }] });
    }
    await installLauncherFixture(page, { effects: mode === "lite" ? "lite" : "full" });
    await page.goto("/");
    await page.locator(libraryButton).click();
    await page.locator(openCard("fixture-world")).click();
    const layer = page.locator(".vx-detail-drawer-layer");
    const drawer = layer.locator(".vx-detail-drawer");
    await expect(layer).toHaveAttribute("data-motion-tier", mode === "lite" ? "fade" : "none");
    await expect(drawer.locator("h1")).toBeFocused();
    expect(await drawer.evaluate(element => ({
      ghost: Boolean(document.querySelector(".vx-drawer-identity-flight")),
      header: getComputedStyle(element.querySelector(".vx-detail-header__identity")!).opacity,
      // Lite may fade the sheet in; nothing travels, and the other modes show it at once.
      drawerMoves: element.getAnimations()
        .filter(animation => (animation as CSSTransition).transitionProperty !== "opacity").length,
    }))).toEqual({ ghost: false, header: "1", drawerMoves: 0 });
    if (mode !== "lite") expect(await drawer.evaluate(element => element.getAnimations().length)).toBe(0);
  });
}
