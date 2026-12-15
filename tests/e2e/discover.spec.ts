import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

const project = {
  project_id: "sodium",
  slug: "sodium",
  title: "Sodium",
  description: "Rendering optimization",
  icon_url: null,
  downloads: 1200,
  author: "Author",
  project_type: "mod",
  versions: ["1.21.1"],
};
const details = {
  project,
  versions: [{ id: "v1", name: "1.0", versionNumber: "1.0", datePublished: "2026-01-01", gameVersions: ["1.21.1"], loaders: ["fabric"], compatible: true }],
  dependencies: [{ projectId: "dep", kind: "unknown", name: null }],
};

function mockRemote(page: import("@playwright/test").Page) {
  return page.addInitScript((details) => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown>;
      };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const record = (result: unknown) => {
        (window as unknown as {
          __appearanceFixtures: {
            calls: { name: string; args?: Record<string, unknown> }[];
          };
        }).__appearanceFixtures.calls.push({ name, args });
        return result;
      };
      if (name === "get_service_status") return record({ curseforgeConfigured: true, microsoftConfigured: false });
      if (name === "get_modrinth_project_details" || name === "get_curseforge_project_details") return record(details);
      if (name === "install_resource" || name === "install_curseforge_resource") return record({ name: "Sodium", fileName: "sodium.jar", path: "fixture/sodium.jar" });
      if (name === "list_modpack_versions") return record([{ id: "pack-1", name: "Pack 1", versionNumber: "1.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01" }]);
      if (name === "install_modrinth_modpack") return record({ instance: { id: "pack-instance", name: "Pack 1", versionId: "1.21.1", gameDirectory: "C:\\SyntheticFixture\\pack", createdAt: "2026-01-01", category: "", notes: "", totalPlayTime: 0, loader: "fabric", loaderVersion: "0.16.9" }, warnings: [] });
      return original(name, args);
    };
  }, details);
}

test("discovery shows real details, installs into the selected instance, and switches source", async ({ page }) => {
  await installLauncherFixture(page, {
    instanceLoader: "fabric",
    modrinthSearch: { hits: [project], totalHits: 1 },
    curseforgeSearch: { hits: [project], totalHits: 1 },
  });
  await mockRemote(page);
  await page.goto("/?next-ui");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  await expect(page.getByText("Sodium", { exact: true }).first()).toBeVisible();
  await page.getByRole("button", { name: "查看详情", exact: true }).click();
  await expect(page.getByRole("dialog").getByRole("heading", { name: "Sodium", exact: true })).toBeVisible();
  await expect(page.getByText("1.0", { exact: true })).toBeVisible();
  await expect(page.getByText("未知关系", { exact: true })).toBeVisible();
  await page.getByRole("dialog", { name: "Sodium", exact: true }).getByRole("button", { name: "安装最新兼容版到“合成测试世界”", exact: true }).click();
  const calls = await page.evaluate(() => (window as unknown as { __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] } }).__appearanceFixtures.calls);
  expect(calls.some((call) => call.name === "install_resource" && call.args?.projectId === "sodium" && call.args?.instanceId === "fixture-world")).toBe(true);
  await page.getByRole("dialog", { name: "Sodium", exact: true }).getByRole("button", { name: "关闭", exact: true }).click();
  await page.getByRole("button", { name: "CurseForge", exact: true }).click();
  await expect(page.getByText("Sodium", { exact: true }).first()).toBeVisible();
});

test("results keep the 112/120 row rhythm and start above 320 with no solid primary", async ({ page }) => {
  await installLauncherFixture(page, {
    instanceLoader: "fabric",
    modrinthSearch: { hits: [project], totalHits: 1 },
  });
  await mockRemote(page);
  await page.goto("/");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  await expect(page.locator(".vx-project-card")).toHaveCount(1);
  for (const [width, height, rowHeight] of [[1440, 930, 112], [1050, 720, 120]] as const) {
    await page.setViewportSize({ width, height });
    await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
    const geometry = await page.evaluate(() => {
      const rect = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
      const workspace = document.querySelector<HTMLElement>(".vx-discover-workspace")!;
      const rail = document.querySelector<HTMLElement>(".vx-discover-rail")!;
      const clear = rail.querySelector<HTMLElement>(".vx-discover-rail-block > .vx-button--ghost");
      return {
        rowTop: rect(".vx-project-card").top,
        rowHeight: rect(".vx-project-card").height,
        railWidth: rect(".vx-discover-rail").width,
        railOverflow: rail.scrollHeight - rail.clientHeight,
        railBottom: rail.getBoundingClientRect().bottom,
        clearBottom: clear ? clear.getBoundingClientRect().bottom : 9999,
        primaries: document.querySelectorAll(".vx-discover-results .vx-button--primary").length,
        workspaceHorizontal: workspace.scrollWidth - workspace.clientWidth,
      };
    });
    expect(geometry.rowTop).toBeLessThanOrEqual(320);
    expect(Math.abs(geometry.rowHeight - rowHeight)).toBeLessThanOrEqual(2);
    expect(Math.abs(geometry.railWidth - 248)).toBeLessThanOrEqual(1);
    expect(geometry.primaries).toBe(0);
    expect(geometry.workspaceHorizontal, `${width}: the lattice frame stays inside the workspace`).toBeLessThanOrEqual(0);
    if (width === 1440) {
      // The 656 px rail ends inside the first screen: the compact hint and the
      // tightened dividers bring the loader and Clear filters fully into view.
      expect(geometry.railOverflow).toBeLessThanOrEqual(1);
      expect(geometry.railBottom).toBeLessThanOrEqual(930);
      expect(geometry.clearBottom).toBeLessThanOrEqual(930);
    }
  }
});

test("a row's controls cannot be pressed before the row has begun to arrive", async ({ page }) => {
  const second = { ...project, project_id: "lithium", slug: "lithium", title: "Lithium" };
  await installLauncherFixture(page, { instanceLoader: "fabric", modrinthSearch: { hits: [project, second], totalHits: 2 } });
  await mockRemote(page);
  await page.goto("/");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  const row = page.locator(".vx-project-card").nth(1);
  await expect(row).toBeVisible();
  // The row itself opens the details, so it waits as well.
  const presses = await page.evaluate(async () => {
    const earlier = document.querySelectorAll<HTMLElement>(".vx-project-card")[1];
    document.querySelector<HTMLElement>("#discover-type-shader")!.click();
    const seen: { value: string; opacity: number }[] = [];
    for (const end = performance.now() + 900; performance.now() < end;) {
      const card = document.querySelectorAll<HTMLElement>(".vx-project-card")[1];
      const body = card?.querySelector(".vx-project-card__body");
      if (body && card !== earlier) seen.push({ value: getComputedStyle(card).pointerEvents, opacity: Number(getComputedStyle(body).opacity) });
      await new Promise(requestAnimationFrame);
    }
    return seen;
  });
  expect(presses[0]).toEqual({ value: "none", opacity: 0 });
  expect(presses.filter(({ opacity }) => opacity === 0).every(({ value }) => value === "none")).toBe(true);
  expect(presses.filter(({ opacity }) => opacity > .6).every(({ value }) => value === "auto")).toBe(true);
  await expect(row).toBeVisible();
  const at = (elapsed: "waiting" | "arriving") => row.evaluate((card, when) => [...card.children].flatMap((part) => part.getAnimations()
    .filter((animation) => (animation as CSSAnimation).animationName === "vx-discover-row-arrive")
    .map((animation) => {
      animation.pause();
      const delay = Number(animation.effect!.getTiming().delay);
      animation.currentTime = when === "waiting" ? delay / 2 : delay + 20;
      return getComputedStyle(part).visibility;
    })), elapsed);
  const waiting = await at("waiting");
  expect(waiting.length).toBeGreaterThan(0);
  expect(new Set(waiting)).toEqual(new Set(["hidden"]));
  expect(new Set(await at("arriving"))).toEqual(new Set(["visible"]));
});

test("the pointer glow fades from every row the pointer leaves, after the rows have arrived", async ({ page }) => {
  const second = { ...project, project_id: "lithium", slug: "lithium", title: "Lithium" };
  await installLauncherFixture(page, {
    instanceLoader: "fabric",
    modrinthSearch: { hits: [project, second], totalHits: 2 },
  });
  await mockRemote(page);
  await page.setViewportSize({ width: 1440, height: 930 });
  await page.goto("/");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  const cards = page.locator(".vx-project-card");
  await expect(cards).toHaveCount(2);
  // The rows' arrival fills forwards; the glow must still fade once it is over.
  await expect.poll(() => page.evaluate(() => document.getAnimations()
    .filter(animation => animation.timeline === document.timeline && animation.playState === "running").length)).toBe(0);
  const glow = (index: number) => cards.nth(index).locator(":scope > .vx-card-glow");
  const opacity = (index: number) => glow(index).evaluate(element => Number(getComputedStyle(element).opacity));
  const point = async (index: number) => {
    const box = (await cards.nth(index).boundingBox())!;
    return { x: box.x + box.width * .55, y: box.y + box.height / 2 };
  };
  const first = await point(0), next = await point(1);
  await page.mouse.move(first.x, first.y, { steps: 4 });
  await expect.poll(() => opacity(0)).toBeGreaterThan(0);
  await page.mouse.move(next.x, next.y, { steps: 6 });
  await expect.poll(() => opacity(1)).toBeGreaterThan(0);
  await expect.poll(() => opacity(0), "the row the pointer left keeps no glow").toBe(0);
  const rail = (await page.locator(".vx-discover-rail").boundingBox())!;
  await page.mouse.move(rail.x + rail.width / 2, rail.y + rail.height - 40, { steps: 6 });
  await expect.poll(() => opacity(1), "leaving the list clears the last glow").toBe(0);
  for (const index of [0, 1])
    await expect(cards.nth(index).locator(":scope > .vx-lattice-frame")).toHaveCSS("opacity", "0");
});

test("a failed search keeps earlier rows and Retry restores results", async ({ page }) => {
  await installLauncherFixture(page, {
    instanceLoader: "fabric",
    modrinthSearch: { hits: [project], totalHits: 1 },
  });
  await mockRemote(page);
  await page.addInitScript(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = (name, args) => {
      if (name === "search_modrinth" && (window as unknown as { __failDiscoverSearch?: boolean }).__failDiscoverSearch) {
        return Promise.reject({ code: "discover.modrinthUnreachable" });
      }
      return original(name, args);
    };
  });
  await page.goto("/");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  await expect(page.locator('[data-project-id="sodium"]')).toBeVisible();
  await page.evaluate(() => { (window as unknown as { __failDiscoverSearch?: boolean }).__failDiscoverSearch = true; });
  // The top bar search (§4.4 line 476) and the Discover toolbar search (§3.5 line 306)
  // are both named "搜索"; scope the page's fields and submit button to #main-content.
  await page.locator("#main-content").getByRole("searchbox", { name: "搜索资源" }).fill("iris");
  await page.locator("#main-content").getByRole("button", { name: "搜索", exact: true }).click();
  await expect(page.getByText("无法连接 Modrinth，请检查网络后重试。", { exact: true })).toBeVisible();
  await expect(page.locator('[data-project-id="sodium"]')).toBeVisible();
  await expect(page.getByText("正在显示之前的结果", { exact: true })).toBeVisible();
  await page.evaluate(() => { (window as unknown as { __failDiscoverSearch?: boolean }).__failDiscoverSearch = false; });
  await page.getByRole("button", { name: "重试", exact: true }).click();
  await expect(page.getByText("正在显示之前的结果", { exact: true })).toHaveCount(0);
  await expect(page.locator('[data-project-id="sodium"]')).toBeVisible();
});

test("modpack installation uses the shared create flow", async ({ page }) => {
  await installLauncherFixture(page, {
    noInstances: true, versionDirectoryCount: 0,
    modrinthSearch: { hits: [{ ...project, project_type: "modpack" }], totalHits: 1 },
  });
  await mockRemote(page);
  await page.goto("/?next-ui");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  await page.getByRole("tab", { name: "整合包", exact: true }).click();
  // A modpack installs as a new instance, so its row action creates one instead of naming a target.
  await page.locator('[data-project-id="sodium"] .vx-project-card__actions button').first().click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.getByRole("heading", { name: "安装整合包", exact: true })).toBeVisible();
  await expect.poll(async () => {
    const calls = await page.evaluate(() => {
      const w = window as unknown as { __appearanceFixtures: { calls: { name: string }[] } };
      return w.__appearanceFixtures.calls;
    });
    return calls.some((call) => call.name === "list_modpack_versions");
  }).toBe(true);
  const calls = await page.evaluate(() => (window as unknown as { __appearanceFixtures: { calls: { name: string }[] } }).__appearanceFixtures.calls);
  expect(calls.some((call) => call.name === "install_resource")).toBe(false);
});

test("empty results and remote failure stay distinct", async ({ page }) => {
  await installLauncherFixture(page);
  await mockRemote(page);
  await page.addInitScript(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = (name, args) => {
      if (name === "search_modrinth" && (window as unknown as { __failDiscoverSearch?: boolean }).__failDiscoverSearch) {
        return Promise.reject({ code: "discover.modrinthUnreachable" });
      }
      return original(name, args);
    };
  });
  await page.goto("/?next-ui");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  // The fixture instance is vanilla, so its empty mod list says why (no loader).
  await expect(page.getByText("这个实例没有模组加载器", { exact: true })).toBeVisible();
  await page.evaluate(() => { (window as unknown as { __failDiscoverSearch?: boolean }).__failDiscoverSearch = true; });
  // The top bar search (§4.4 line 476) and the Discover toolbar search (§3.5 line 306)
  // are both named "搜索"; scope the page's fields and submit button to #main-content.
  await page.locator("#main-content").getByRole("searchbox", { name: "搜索资源" }).fill("sodium");
  await page.locator("#main-content").getByRole("button", { name: "搜索", exact: true }).click();
  await expect(page.getByText("无法连接 Modrinth，请检查网络后重试。", { exact: true })).toBeVisible();
});
