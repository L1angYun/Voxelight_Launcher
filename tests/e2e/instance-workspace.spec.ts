import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

async function openFirstInstance(page: import("@playwright/test").Page) {
  await page.locator('nav button[data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  await page.locator(".vx-instance-card__select").first().click();
  const drawer = page.locator(".vx-detail-drawer");
  await expect(drawer).toBeVisible();
  await drawer.evaluate((element) => Promise.all(element.getAnimations().map((animation) => animation.finished)));
}

test("instance drawer keeps the beta.5 geometry and one horizontal tab band", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 2, localResources: [{ fileName: "alpha.zip" }] });
  await page.goto("/");
  await openFirstInstance(page);

  const drawer = await page.locator(".vx-detail-drawer").boundingBox();
  expect(Math.abs(drawer!.width - 1037)).toBeLessThanOrEqual(2);
  expect(Math.abs(drawer!.y - 82)).toBeLessThanOrEqual(1);

  const tabs = page.locator(".vx-instance-tabstrip");
  expect(await tabs.getAttribute("class")).toContain("vx-detail-context");
  expect(Math.abs((await tabs.boundingBox())!.height - 44)).toBeLessThanOrEqual(1);
  expect(Math.abs((await tabs.boundingBox())!.y - 170)).toBeLessThanOrEqual(1);
  await expect(tabs.locator('[role="tablist"]')).toHaveAttribute("aria-orientation", "horizontal");
  await expect(tabs.locator('[role="tab"]')).toHaveCount(5);

  // The folder fact names the containing game folder, and a plain instance is
  // one 32 px "not managed" line rather than a Modpack update section.
  await expect(page.locator(".vx-facts > div").filter({ hasText: "Game folder" }).locator(".vx-detail-link"))
    .toHaveText("SyntheticFixture");
  await expect(page.locator(".vx-modpack__line")).toHaveText("Not managed by a modpack.");
  await expect(page.locator(".vx-modpack .vx-section-heading")).toHaveCount(0);

  const content = page.locator(".vx-detail-workspace");
  expect(Math.abs((await content.boundingBox())!.width - 989)).toBeLessThanOrEqual(2);
  await expect(page.locator(".vx-detail-header .vx-button--primary")).toHaveCount(1);

  await page.locator('[role="tab"][data-tab="content"]').click();
  await expect(page.locator(".vx-fluid-tray")).toHaveCount(0);
  await expect(page.locator(".vx-content-toolbar")).toBeVisible();
  const toolbar = await page.locator(".vx-content-toolbar").boundingBox();
  expect(toolbar!.height).toBeLessThanOrEqual(48);
  await page.locator('.vx-content-row input[type="checkbox"]').first().check();
  await expect(page.locator(".vx-fluid-tray")).toBeVisible();
});

test("instance settings use one column and one left edge at 1440", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1 });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="settings"]').click();
  const form = page.locator(".vx-settings-form");
  await expect(form).toBeVisible();

  const geometry = await form.evaluate((form) => {
    const group = form.querySelector<HTMLElement>(".vx-settings-group")!;
    const x = (node: Element | null) => node?.getBoundingClientRect().x ?? -1;
    return {
      columns: getComputedStyle(group).gridTemplateColumns.split(" ").filter(Boolean).length,
      formX: form.getBoundingClientRect().x,
      headingX: x(group.querySelector("h2")),
      fieldLabelX: x(group.querySelector(".vx-field > label")),
      fieldControlX: x(group.querySelector(".vx-field input")),
      rowLabelX: x(group.querySelector(".vx-settings-group__label")),
      rowControlX: x(group.querySelector(".vx-settings-group__row > :last-child")),
    };
  });
  expect(geometry.columns).toBe(1);
  expect(Math.abs(geometry.headingX - geometry.formX)).toBeLessThanOrEqual(1);
  for (const key of ["fieldLabelX", "fieldControlX", "rowLabelX", "rowControlX"] as const)
    expect(Math.abs(geometry[key] - geometry.headingX), key).toBeLessThanOrEqual(1);

  const headings = await form.locator(".vx-settings-group__heading > h2").evaluateAll(nodes => nodes.map(node => {
    const style = getComputedStyle(node);
    return { size: style.fontSize, weight: style.fontWeight, lineHeight: style.lineHeight };
  }));
  expect(headings.length).toBeGreaterThan(0);
  for (const heading of headings) expect(heading).toEqual({ size: "16px", weight: "600", lineHeight: "24px" });
});

test("instance drawer at 1050 keeps 760 / 728, a 2x2 preflight and a ru toolbar that fits", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "ru-RU" as unknown as "en-US", instanceCount: 2 });
  await page.goto("/");
  await openFirstInstance(page);

  const drawer = await page.locator(".vx-detail-drawer").boundingBox();
  expect(Math.abs(drawer!.width - 760)).toBeLessThanOrEqual(2);
  expect(Math.abs((await page.locator(".vx-detail-workspace").boundingBox())!.width - 728)).toBeLessThanOrEqual(2);
  // L-07 keeps the closed create dialog in the DOM with its own summary wells;
  // the Overview contract is about the drawer's two wells.
  expect(await page.locator(".vx-detail-workspace .vx-well").count()).toBe(2);
  const preflightColumns = await page.locator(".vx-preflight__list").evaluate((element) =>
    getComputedStyle(element).gridTemplateColumns.split(" ").filter(Boolean).length);
  expect(preflightColumns).toBe(2);
  expect(await page.locator(".vx-detail-workspace .vx-well .vx-panel, .vx-detail-workspace .vx-well .vx-card").count()).toBe(0);

  await page.locator('[role="tab"][data-tab="content"]').click();
  const overflow = await page.evaluate(() => {
    const documentOverflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
    const shell = [...document.querySelectorAll<HTMLElement>(".vx-page-shell, .vx-detail-page")];
    const pageOverflow = shell.map((element) => element.scrollWidth - element.clientWidth).filter((value) => value > 0);
    return { documentOverflow, pageOverflow };
  });
  expect(overflow.documentOverflow).toBeLessThanOrEqual(0);
  expect(overflow.pageOverflow).toEqual([]);
  const row = page.locator(".vx-content-row").first();
  const rowOverflow = await row.evaluate((element) => element.scrollWidth - element.clientWidth);
  expect(rowOverflow).toBeLessThanOrEqual(1);
});

test("logs keep the last line inside the well at 1050", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1, effects: "lite" });
  await page.goto("/");
  await page.evaluate(() => {
    const { __TAURI_INTERNALS__: internals } = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    };
    const original = internals.invoke;
    internals.invoke = (name, args) => name === "read_game_log"
      ? Promise.resolve({
        path: "C:\\SyntheticFixture\\logs\\latest.log",
        lines: Array.from({ length: 40 }, (_, index) => ({
          time: `12:00:${String(index).padStart(2, "0")}`,
          thread: "Render thread",
          level: index % 4 === 0 ? "error" : index % 4 === 1 ? "warn" : "info",
          message: `Fixture log line ${index + 1}`,
        })),
        truncated: false,
      })
      : original(name, args);
  });
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="logs"]').click();
  const lines = page.locator(".vx-game-log__lines");
  await expect(lines).toBeVisible();
  await lines.evaluate((element) => { element.scrollTop = element.scrollHeight; });
  const lastLineVisible = await lines.evaluate((element) => {
    const last = element.lastElementChild!.getBoundingClientRect();
    const viewport = element.getBoundingClientRect();
    return last.bottom <= viewport.bottom + 1 && last.top >= viewport.top - 1;
  });
  expect(lastLineVisible).toBe(true);
});

test("instance settings shows a save bar only while dirty", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1 });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="settings"]').click();
  const bar = page.locator(".vx-settings-savebar");
  await expect(bar).toHaveCount(0);
  const name = page.locator("#instance-name");
  const original = await name.inputValue();
  await name.fill(`${original} edited`);
  await expect(bar).toBeVisible();
  await expect(bar.getByRole("button", { name: "Save", exact: true })).toBeEnabled();
  await name.fill(original);
  await expect(bar).toHaveCount(0);
});

for (const [theme, customBackground] of [
  ["light", undefined],
  ["light", "C:\\SyntheticFixture\\bg.png"],
  ["dark", undefined],
  ["dark", "C:\\SyntheticFixture\\bg.png"],
] as const) {
  test(`full-page Content panel uses the frosted glass material (${theme}, bg=${Boolean(customBackground)})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await installLauncherFixture(page, {
      language: "en-US",
      theme,
      effects: "full",
      instanceCount: 1,
      customBackground,
      backgroundWorld: false,
      localResources: [{ fileName: "alpha.zip" }],
    });
    if (customBackground) await page.addInitScript((theme) => {
      const api = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
      const invoke = api.invoke;
      api.invoke = async (name, args) => {
        if (name !== "get_launcher_background") return invoke(name, args);
        const canvas = document.createElement("canvas");
        const context = canvas.getContext("2d")!;
        context.fillStyle = theme === "light" ? "#a7ddee" : "#102232";
        context.fillRect(0, 0, canvas.width, canvas.height);
        return canvas.toDataURL();
      };
    }, theme);
    await page.goto("/");
    await openFirstInstance(page);
    await page.locator('.vx-detail-drawer button[aria-label="Open full page"]').click();
    await expect(page.locator(".vx-detail-page--page")).toBeVisible();
    await page.locator('[role="tab"][data-tab="content"]').click();
    const workspace = page.locator(".vx-detail-page--page .vx-detail-workspace");
    await expect(workspace).toBeVisible();
    await expect(workspace).toHaveClass(/vx-panel/);
    const style = await workspace.evaluate((el) => {
      const cs = getComputedStyle(el);
      return {
        backdropFilter: cs.backdropFilter,
        backgroundColor: cs.backgroundColor,
        backgroundImage: cs.backgroundImage,
      };
    });
    expect(style.backdropFilter).toContain("blur(");
    expect(style.backgroundImage).not.toBe("none");
    if (customBackground) {
      await expect(page.locator(".vx-app-background[data-visible=true]")).toBeVisible();
      await expect.poll(() => workspace.evaluate(el =>
        parseFloat(getComputedStyle(el).getPropertyValue("--vx-panel-frost")))).toBeLessThanOrEqual(65);
      await page.evaluate(() => document.documentElement.setAttribute("data-reduced-transparency", "true"));
      await expect(workspace).toHaveCSS("backdrop-filter", "none");
    }
  });
}

test("switching Content filters replays vx-row-arrive on every row without blank holes", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const mods = Array.from({ length: 12 }, (_, i) => ({
    kind: "mod",
    name: `Mod ${String(i + 1).padStart(2, "0")}`,
    fileName: `mod-${String(i + 1).padStart(2, "0")}.jar`,
    path: `mods/mod-${i + 1}.jar`,
    size: 100_000 + i * 1000,
    enabled: true,
    metadata: {
      loader: "fabric",
      modId: `mod_${i + 1}`,
      name: `Mod ${String(i + 1).padStart(2, "0")}`,
      version: "1.0.0",
      description: "",
      authors: [],
      hasIcon: false,
      dependencies: [],
      additionalMods: 0,
    },
  }));
  const resourcepacks = [
    { kind: "resourcepack", name: "00_TopPack.zip", fileName: "00_TopPack.zip", path: "resourcepacks/00_TopPack.zip", size: 50_000, enabled: true },
    { kind: "resourcepack", name: "01_SecondPack.zip", fileName: "01_SecondPack.zip", path: "resourcepacks/01_SecondPack.zip", size: 60_000, enabled: true },
  ];
  await installLauncherFixture(page, { language: "en-US", effects: "full", instanceCount: 1 });
  await page.addInitScript(({ mods, resourcepacks }) => {
    type Entry = { kind: string; name: string; fileName: string; path: string; size: number; enabled: boolean; metadata?: unknown };
    const store: Record<string, Entry[]> = {
      mod: structuredClone(mods),
      resourcepack: structuredClone(resourcepacks),
      shader: [],
    };
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = (name, args) => {
      if (name === "list_local_resources") {
        const type = String(args?.resourceType ?? "resourcepack");
        return Promise.resolve(structuredClone(store[type] ?? []));
      }
      if (name === "toggle_resource") {
        const type = String(args?.resourceType ?? "resourcepack");
        const list = store[type] ?? [];
        const fileName = String(args?.fileName ?? "");
        const index = list.findIndex((item) => item.fileName === fileName);
        if (index < 0) return Promise.reject({ code: "resource.unavailable", params: {} });
        const item = list[index];
        const nextName = item.enabled ? `${item.fileName}.disabled` : item.fileName.replace(/\.disabled$/, "");
        const toggled = {
          ...item,
          enabled: !item.enabled,
          fileName: nextName,
          path: item.path.slice(0, item.path.length - item.fileName.length) + nextName,
        };
        list[index] = toggled;
        return Promise.resolve(structuredClone(toggled));
      }
      return original(name, args);
    };
  }, { mods, resourcepacks });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="content"]').click();
  await expect(page.locator(".vx-content-row")).toHaveCount(14);
  const filter = page.getByRole("combobox", { name: "Resource type" });
  await filter.click();
  await page.getByRole("option", { name: "Mods (12)", exact: true }).click();
  await expect(page.locator(".vx-content-row")).toHaveCount(12);
  const waitArriveIdle = () => page.evaluate(() => new Promise<void>((resolve) => {
    const check = () => {
      const running = document.getAnimations().filter((a) => (a as CSSAnimation).animationName === "vx-row-arrive" && a.playState === "running");
      if (running.length === 0) resolve();
      else requestAnimationFrame(check);
    };
    requestAnimationFrame(check);
  }));
  await waitArriveIdle();

  // Toggling selection must not replay vx-row-arrive.
  await page.locator('.vx-content-row input[type="checkbox"]').first().check();
  const afterSelect = await page.evaluate(() =>
    document.getAnimations().filter((a) => (a as CSSAnimation).animationName === "vx-row-arrive" && a.playState === "running").length);
  expect(afterSelect).toBe(0);

  // Toggling a switch must not replay vx-row-arrive.
  await page.locator('.vx-content-row [role="switch"]').first().click();
  await expect(page.locator('.vx-content-row [role="switch"]').first()).toHaveAttribute("aria-checked", "false");
  const afterToggle = await page.evaluate(() =>
    document.getAnimations().filter((a) => (a as CSSAnimation).animationName === "vx-row-arrive" && a.playState === "running").length);
  expect(afterToggle).toBe(0);

  const sampleSwitch = async (targetLabel: string, expectedCount: number) => {
    await filter.click();
    const option = page.getByRole("option", { name: targetLabel, exact: true });
    await expect(option).toBeVisible();
    // Start watching for the new rows in the same browser task as the choice.
    return option.evaluate(async (item, expectedCount) => {
      const oldRows = new Set(document.querySelectorAll(".vx-content-row"));
      (item as HTMLElement).click();
      let rows: Element[] = [];
      for (const end = performance.now() + 5000; performance.now() < end;) {
        const current = [...document.querySelectorAll(".vx-content-row")];
        if (current.length === expectedCount && !oldRows.has(current[0])) {
          rows = current;
          break;
        }
        await new Promise(requestAnimationFrame);
      }
      return rows.slice(0, 10).map((row) => {
        const firstCell = row.firstElementChild!;
        const anim = firstCell.getAnimations().find((a) => (a as CSSAnimation).animationName === "vx-row-arrive");
        return anim ? Number(anim.effect!.getTiming().delay) : -1;
      });
    }, expectedCount);
  };

  // Switch Mods -> All: every row (including reused mod rows) arrives together with row 1 at 0 ms and cap at step 7.
  const modToAll = await sampleSwitch("All (14)", 14);
  expect(modToAll).toHaveLength(10);
  expect(modToAll[0]).toBe(0);
  expect(modToAll[7]).toBe(modToAll[8]);
  expect(modToAll[8]).toBe(modToAll[9]);
  expect(modToAll.every((delay) => delay >= 0)).toBe(true);

  await waitArriveIdle();

  // Switch All -> Mods: also mounts fresh rows with vx-row-arrive starting at 0 ms and cap at step 7.
  const allToMod = await sampleSwitch("Mods (12)", 12);
  expect(allToMod).toHaveLength(10);
  expect(allToMod[0]).toBe(0);
  expect(allToMod[7]).toBe(allToMod[8]);
  expect(allToMod[8]).toBe(allToMod[9]);
  expect(allToMod.every((delay) => delay >= 0)).toBe(true);
});

// A row with an update has an Update button beside its switch. Each row used to
// be its own grid, so that row's state column grew and pushed its version and
// source to the left of the header's. Header and rows now share one set of columns.
for (const width of [1440, 860]) {
  test(`Content columns stay aligned when some rows have updates (${width} px)`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await installLauncherFixture(page, { language: "en-US", instanceCount: 1 });
    await page.addInitScript(() => {
      const mod = (name: string, version: string) => ({
        kind: "mod", name, fileName: `${name.toLowerCase()}-${version}.jar`, path: `mods/${name.toLowerCase()}-${version}.jar`,
        size: 120_000, enabled: true,
        metadata: { loader: "fabric", modId: name.toLowerCase(), name, version, description: "", authors: [], hasIcon: false, dependencies: [], additionalMods: 0 },
      });
      const mods = [mod("Aurora", "1.0.0"), mod("Iris", "1.8.0"), mod("Lithium", "0.14.0"), mod("Sodium", "0.6.0")];
      const update = (name: string, from: string, to: string) => ({
        fileName: `${name.toLowerCase()}-${from}.jar`, name, currentVersion: from, newVersion: to,
        projectId: name.toLowerCase(), newVersionId: `${name}-next`, enabled: true, source: "modrinth",
      });
      const internals = (window as unknown as {
        __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
      }).__TAURI_INTERNALS__;
      const original = internals.invoke;
      internals.invoke = (name, args) => {
        const mods_ = String(args?.resourceType) === "mod";
        if (name === "list_local_resources") return Promise.resolve(mods_ ? structuredClone(mods) : []);
        if (name === "check_resource_updates") {
          return Promise.resolve({ curseforgeSkipped: false, updates: mods_ ? [update("Iris", "1.8.0", "1.8.8"), update("Sodium", "0.6.0", "0.6.13")] : [] });
        }
        return original(name, args);
      };
    });
    await page.goto("/");
    await openFirstInstance(page);
    await page.locator('.vx-detail-drawer button[aria-label="Open full page"]').click();
    await expect(page.locator(".vx-detail-page--page")).toBeVisible();
    await page.locator('[role="tab"][data-tab="content"]').click();
    await expect(page.locator(".vx-content-row")).toHaveCount(4);
    await expect(page.locator(".vx-content-row .vx-content-state .vx-button")).toHaveCount(2);
    const edges = () => page.evaluate(() => {
      const left = (el: Element | null) => (el && getComputedStyle(el).display !== "none" ? Math.round(el.getBoundingClientRect().left) : null);
      const rows = [document.querySelector(".vx-content-table__head")!, ...document.querySelectorAll(".vx-content-table .vx-content-row")];
      return rows.map((row) => [".vx-content-version", ".vx-content-source", ".vx-content-state"].map((cell) => left(row.querySelector(cell))));
    });
    await expect.poll(async () => new Set((await edges()).map((row) => row.join())).size).toBe(1);
    const [header] = await edges();
    if (width >= 1200) expect(header.every((edge) => edge !== null)).toBe(true);
    else expect(header.slice(0, 2)).toEqual([null, null]);
  });
}

// The Content file table shares its columns with the header through subgrid.
// Update and history rows reuse the table wrapper but must keep their own two columns.
test("Updates and history rows keep their name and action columns", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1 });
  await page.addInitScript(() => {
    const mod = {
      kind: "mod", name: "Aurora", fileName: "aurora-1.0.0.jar", path: "mods/aurora-1.0.0.jar",
      size: 120_000, enabled: true,
      metadata: { loader: "fabric", modId: "aurora", name: "Aurora", version: "1.0.0", description: "", authors: [], hasIcon: false, dependencies: [], additionalMods: 0 },
    };
    const update = {
      fileName: "aurora-1.0.0.jar", name: "Aurora", currentVersion: "1.0.0", newVersion: "1.1.0",
      projectId: "aurora", newVersionId: "aurora-next", enabled: true, source: "modrinth",
    };
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = (name, args) => {
      const mods = String(args?.resourceType) === "mod";
      if (name === "list_local_resources") return Promise.resolve(mods ? [structuredClone(mod)] : []);
      if (name === "check_resource_updates") {
        return Promise.resolve({ curseforgeSkipped: false, updates: mods ? [structuredClone(update)] : [] });
      }
      if (name === "list_resource_update_history") {
        return Promise.resolve(mods ? [{
          kind: "mod", updateId: "aurora-history", name: "Aurora", createdAt: "2026-12-19T10:00:00Z",
          status: "committed", projects: ["aurora"], canRecover: false,
        }] : []);
      }
      return original(name, args);
    };
  });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('.vx-detail-drawer button[aria-label="Open full page"]').click();
  await expect(page.locator(".vx-detail-page--page")).toBeVisible();
  await page.locator('[role="tab"][data-tab="content"]').click();
  await expect(page.locator(".vx-content-row")).toHaveCount(1);

  const choose = async (label: string) => {
    await page.getByRole("button", { name: "Add content" }).click();
    await page.getByRole("menuitem", { name: label, exact: true }).click();
  };
  const measure = async (selector: string) => {
    const row = page.locator(selector).first();
    await expect(row).toBeVisible();
    await expect.poll(() => page.locator(".vx-content").evaluate((node) =>
      node.getAnimations({ subtree: true }).filter((animation) => animation.playState === "running").length)).toBe(0);
    return row.evaluate((node) => {
      const table = node.closest(".vx-content-table")!;
      const name = node.querySelector(".vx-content-name")!;
      const action = node.querySelector('[role="cell"]:last-child')!;
      const bounds = (element: Element) => element.getBoundingClientRect();
      return {
        rowColumns: getComputedStyle(node).gridTemplateColumns.split(" ").filter(Boolean).length,
        tableLeft: bounds(table).left, tableWidth: bounds(table).width,
        nameLeft: bounds(name).left, actionLeft: bounds(action).left,
        actionRight: bounds(action).right, tableRight: bounds(table).right,
      };
    });
  };

  await choose("Updates");
  await expect(page.locator(".vx-content-updates .vx-content-row--entry")).toHaveCount(1);
  let layout = await measure(".vx-content-updates .vx-content-row--entry");
  expect(layout.rowColumns).toBe(2);
  expect(layout.nameLeft - layout.tableLeft).toBeLessThan(layout.tableWidth / 4);
  expect(layout.actionLeft - layout.tableLeft).toBeGreaterThan(layout.tableWidth / 2);
  expect(layout.tableRight - layout.actionRight).toBeLessThan(layout.tableWidth / 4);

  await choose("Update history");
  await expect(page.locator(".vx-content-history .vx-content-row--entry")).toHaveCount(1);
  layout = await measure(".vx-content-history .vx-content-row--entry");
  expect(layout.rowColumns).toBe(2);
  expect(layout.nameLeft - layout.tableLeft).toBeLessThan(layout.tableWidth / 4);
  expect(layout.actionLeft - layout.tableLeft).toBeGreaterThan(layout.tableWidth / 2);
  expect(layout.tableRight - layout.actionRight).toBeLessThan(layout.tableWidth / 4);
});

test("Aurora keeps the file columns when Mods is chosen during the first scan", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US", effects: "full", instanceCount: 1 });
  await page.addInitScript(() => {
    const api = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = api.invoke;
    const scan = new Promise<void>(resolve => Object.assign(window, { finishScan: resolve }));
    api.invoke = async (name, args) => {
      if (name !== "list_local_resources") return original(name, args);
      await scan;
      const kind = String(args?.resourceType);
      const count = kind === "mod" ? 47 : kind === "resourcepack" ? 8 : 1;
      return Array.from({ length: count }, (_, i) => ({
        kind, name: `Aurora ${i + 1}`, fileName: `aurora-${i + 1}.jar`, path: `${kind}/aurora-${i + 1}.jar`,
        size: 128_000, enabled: true,
        metadata: { loader: "fabric", modId: `aurora_${i}`, name: `Aurora ${i + 1}`, version: "1.0.0",
          description: "", authors: [], hasIcon: false, dependencies: [], additionalMods: 0 },
      }));
    };
  });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="content"]').click();
  const filter = page.getByRole("combobox", { name: "Resource type" });
  await expect(filter).toBeEnabled();
  await filter.click();
  await page.getByRole("option", { name: "Mods (0)", exact: true }).click();
  await page.evaluate(() => (window as unknown as { finishScan(): void }).finishScan());
  const rows = page.locator(".vx-resource-file-row");
  await expect(rows).toHaveCount(47);
  await expect(filter).toContainText("Mods (47)");
  await filter.click();
  await expect(page.getByRole("option", { name: "All (56)", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect.poll(() => rows.first().evaluate(row => row.getAnimations().length)).toBe(0);
  await page.screenshot({ path: info.outputPath("aurora-scan.png") });
  const first = await rows.first().evaluate(row => {
    const rects = Array.from(row.children, cell => cell.getBoundingClientRect());
    return { height: row.getBoundingClientRect().height, cells: rects.length,
      aligned: Math.max(...rects.map(r => r.top)) < Math.min(...rects.map(r => r.bottom)) };
  });
  expect(first).toMatchObject({ cells: 6, aligned: true });
  expect(first.height).toBeLessThan(100);
  await expect(page.locator(".vx-content-table__head")).toBeVisible();
});

test("Aurora fades a mod drag without flashing the library or replacing existing files", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US", effects: "full", instanceCount: 1,
    localResources: [{ fileName: "aurora-pack.zip" }] });
  await page.goto("/");
  await openFirstInstance(page);
  await page.locator('[role="tab"][data-tab="content"]').click();
  const rows = page.locator(".vx-resource-file-row");
  await expect(rows).toHaveCount(1);
  const existing = await rows.first().elementHandle();
  const emit = (event: string, payload: unknown) =>
    page.evaluate(([name, data]) => (window as unknown as { __VX_EMIT__: (e: string, p: unknown) => void }).__VX_EMIT__(name, data), [event, payload] as const);
  const overlay = page.locator(".vx-file-drop-overlay");
  const drag = (active: boolean) => emit("launcher://file-drag", { active, count: active ? 1 : 0 });
  await drag(true);
  await expect(overlay).toHaveCSS("opacity", "1");
  expect(await overlay.evaluate(node => getComputedStyle(node).transitionProperty)).toContain("opacity");
  const before = await overlay.elementHandle();
  await drag(false);
  await drag(true);
  await expect(overlay).toHaveCSS("opacity", "1");
  expect(await before.evaluate(node => node.isConnected)).toBe(true);
  await drag(false);
  await emit("launcher://file-drop", { mods: ["Aurora.jar"], zips: [], modpacks: [], skins: [], unsupported: 0 });
  await expect(rows).toHaveCount(2);
  await expect(overlay).toBeHidden();
  expect(await existing.evaluate(node => node.isConnected)).toBe(true);
  await expect(page.locator(".vx-content-table__head")).toBeVisible();
  await expect(page.locator(".vx-resource-file-row", { hasText: "Aurora.jar" })).toHaveCount(1);
});
