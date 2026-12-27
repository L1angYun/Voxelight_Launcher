import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

const projects = ["Aurora Peaks", "Aurora Lights", "Aurora Trails", "Aurora Drift", "Aurora Stars", "Aurora Haven"].map((title, index) => ({
  project_id: String(101 + index), slug: "aurora-" + index, title,
  description: ["描绘高山与积雪之间的自然过渡", "为夜空增添柔和的极光", "记录沿途的足迹与营地", "让云雾随风穿过山谷", "标记星空下的坐标", "为山间小屋增添舒适的细节"][index],
  icon_url: "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="a" x2="0.4" y2="1"><stop stop-color="${["#46777a","#485086","#a45435","#3988ad","#66508c","#348777"][index]}"/><stop offset="1" stop-color="#18263b"/></linearGradient></defs><path fill="url(#a)" d="M0 0H64V64H0z"/><circle cx="${43-index*4}" cy="20" r="10" fill="#ffdd9b"/><path d="M0 50L19 20L36 44L48 28L64 47V64H0" fill="#acdfdb"/><path d="M0 59L19 32L32 54L48 38L64 55V64H0" fill="#2b5058"/></svg>`),
  downloads: 92000 - index * 7539, author: "Aurora", project_type: "mod",
  versions: ["1.21.1"], loaders: ["fabric"],
}));

async function openAurora(page: Page, effects: "full" | "lite" = "full", scenario = "normal") {
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    return ["localhost", "127.0.0.1"].includes(url.hostname) ? route.continue() : route.abort();
  });
  await installLauncherFixture(page, {
    effects, instanceLoader: "fabric", instanceCount: 2,
    modrinthSearch: { hits: projects, totalHits: projects.length },
    curseforgeSearch: { hits: projects.slice(0, 2), totalHits: 2 },
  });
  await page.addInitScript(({ projects, scenario }) => {
    const internals = (window as unknown as { __TAURI_INTERNALS__: {
      invoke(name: string, args?: Record<string, unknown>): Promise<unknown>;
    } }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    const calls: { name: string; args: Record<string, unknown> }[] = [];
    Object.assign(window, { auroraCalls: calls });
    let failOnce = true;
    let release: (() => void) | undefined;
    internals.invoke = async (name, args = {}) => {
      if (name === "bootstrap" && (window as unknown as { auroraTargetMissing?: boolean }).auroraTargetMissing) {
        const data = await original(name, args) as { instances: { id: string }[] };
        return { ...data, instances: data.instances.filter(instance => instance.id !== "fixture-world") };
      }
      if (name === "get_service_status") return { curseforgeConfigured: true };
      if (name === "search_modrinth") {
        const hits = projects.map(project => ({ ...project, project_type: args.resourceType }));
        if (args.query) return { hits: [hits[2]], totalHits: 1 };
        if (scenario === "pages") {
          return { hits: args.offset ? hits.slice(2) : hits.slice(0, 2), totalHits: hits.length, nextOffset: args.offset ? hits.length : 2 };
        }
        return { hits, totalHits: hits.length };
      }
      if (name === "get_modrinth_project_details" || name === "get_curseforge_project_details") {
        const project = projects.find(item => item.project_id === args.projectId);
        return {
          project,
          versions: [{ id: "4780", compatible: false }, { id: args.projectId === "101" ? "4812" : "4813", compatible: true }],
          // The older file for Peaks conflicts with Lights. The selected one does not.
          dependencies: args.projectId === "101"
            ? [{ kind: "incompatible", projectId: "102" }, { kind: "required", projectId: "OldAurora" }] : [],
        };
      }
      if (["reserve_resource_task", "install_resource", "install_curseforge_resource", "cancel_download_task", "create_instance_for_resource", "resolve_resource_targets"].includes(name)) {
        calls.push({ name, args });
      }
      if (name === "resolve_resource_targets") {
        const plan = await original(name, args) as { targets: { resourceVersionId: string; compatible: boolean; dependencies?: { projectId: string; kind: string; name: string }[] }[] };
        for (const row of plan.targets) {
          if (args.fileId) row.resourceVersionId = String(args.fileId);
          row.dependencies = [{ projectId: "AuroraCore", kind: "required", name: "AuroraCore-1.2.jar" }];
          if (scenario === "conflict" && args.projectId === "101") {
            row.dependencies.push({ projectId: "102", kind: "incompatible", name: "AuroraLights-2.1.jar" });
          }
          if (args.projectId === "104" && scenario === "partial") row.compatible = false;
        }
        return plan;
      }
      if (name === "cancel_download_task") release?.();
      if (name === "install_resource" && scenario === "partial" && args.projectId === "102" && failOnce) {
        failOnce = false;
        throw { code: "resource.versionMissing", params: {} };
      }
      if (name === "reserve_resource_task" && scenario === "cancel") {
        const id = await original(name, args);
        await new Promise<void>(resolve => { Object.assign(window, { auroraRelease: resolve }); });
        return id;
      }
      if (name === "install_resource" && scenario === "running") {
        await new Promise<void>(resolve => { release = resolve; });
        throw { code: "download.cancelled", params: {} };
      }
      return original(name, args);
    };
  }, { projects, scenario });
  await page.goto("/");
  await page.getByRole("button", { name: "探索", exact: true }).click();
  await expect(page.locator(".vx-project-card").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

const row = (page: Page, id: number) => page.locator(`[data-project-id="${id}"]`);
const add = (page: Page, id: number) => row(page, id).locator(".vx-queue-toggle").click();
const calls = (page: Page, name: string) => page.evaluate(name =>
  (window as unknown as { auroraCalls: { name: string; args: Record<string, unknown> }[] }).auroraCalls
    .filter(item => item.name === name).map(item => item.args), name);
const review = (page: Page) => page.getByRole("dialog", { name: "确认批量安装" });
const confirm = (page: Page, count: number) => review(page).getByRole("button", { name: `安装 ${count} 个项目` }).click();

test("Aurora confirms selection immediately but adds icons to the stack only on landing", async ({ page }) => {
  await openAurora(page);
  const dock = page.locator(".vx-queue-dock");
  const flight = page.locator(".vx-queue-flight");
  async function hold(id: number) {
    await page.evaluate(() => {
      const observer = new MutationObserver(() => {
        const path = document.querySelector(".vx-queue-flight")?.getAnimations()[0];
        if (!path) return;
        observer.disconnect();
        path.pause();
        path.currentTime = Number(path.effect!.getTiming().duration) / 2;
      });
      observer.observe(document.body, { childList: true });
    });
    await add(page, id);
    await expect(flight).toHaveCount(1);
  }
  async function land(count: number) {
    const center = await flight.evaluate(async el => {
      const path = el.getAnimations()[0];
      path.currentTime = Number(path.effect!.getTiming().duration) - 1;
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const a = el.getBoundingClientRect();
      path.play();
      return [a.x + a.width / 2, a.y + a.height / 2];
    });
    await expect(flight).toHaveCount(0);
    await expect(dock.getByText(`已选 ${count} 项`)).toBeVisible();
    const delta = await dock.locator("[data-tile] .vx-queue-icon").first().evaluate((el, [x, y]) => {
      const b = el.getBoundingClientRect();
      return Math.hypot(x - b.x - b.width / 2, y - b.y - b.height / 2);
    }, center);
    expect(delta).toBeLessThan(1);
  }
  await hold(101);
  await expect(dock.getByText("已选 1 项")).toBeVisible();
  await expect(dock.locator("[data-tile]")).toHaveCount(0);
  await land(1);
  const first = dock.locator("[data-tile]");
  const position = await first.boundingBox();
  await hold(102);
  await expect(first).toHaveCount(1);
  await expect(dock.getByText("已选 2 项")).toBeVisible();
  await expect(dock.locator('[title^="Aurora Lights"]')).toHaveCount(0);
  expect(await first.boundingBox()).toEqual(position);
  await land(2);
  await hold(103);
  await add(page, 103);
  await expect(flight).toHaveCount(0);
  await expect(dock.getByText("已选 2 项")).toBeVisible();
});

for (const mode of ["full", "lite", "reduced"] as const) {
  test("Aurora deck " + mode, async ({ page }, info) => {
    if (mode === "reduced") await page.emulateMedia({ reducedMotion: "reduce" });
    if (mode !== "full") await page.setViewportSize({ width: 1050, height: 720 });
    await openAurora(page, mode === "lite" ? "lite" : "full");
    await page.evaluate(() => {
      const observed = { flights: 0 };
      Object.assign(window, { auroraMotion: observed });
      new MutationObserver(records => {
        for (const record of records) for (const node of record.addedNodes) {
          if (node instanceof Element && node.matches(".vx-queue-flight")) {
            observed.flights++;
            if (observed.flights === 3) {
              // Capture the actual in-flight icon at a repeatable point along its path.
              const [path] = node.getAnimations();
              path.pause();
              path.currentTime = Number(path.effect?.getTiming().duration) / 2;
            }
          }
        }
      }).observe(document.body, { childList: true });
    });
    for (const id of [101, 102, 103]) await add(page, id);
    const dock = page.locator(".vx-queue-dock");
    if (mode === "full") {
      const airborne = page.locator(".vx-queue-flight");
      await expect(airborne).toHaveCount(1);
      await page.screenshot({ path: info.outputPath("flight.png") });
      await airborne.evaluate(node => node.getAnimations()[0].play());
    }
    await expect(page.locator(".vx-queue-flight")).toHaveCount(0);
    await expect(dock.getByText("已选 3 项")).toBeVisible();
    await page.mouse.move(8, 90);
    await page.waitForTimeout(300);
    expect(await page.evaluate(() => (window as unknown as { auroraMotion: { flights: number } }).auroraMotion.flights)).toBe(mode === "full" ? 3 : 0);
    await page.screenshot({ path: info.outputPath(mode + "-stack.png") });
    await dock.locator(".vx-queue-label").click();
    await expect(dock).toHaveAttribute("data-expanded", "true");
    await page.mouse.move(8, 90);
    await page.waitForTimeout(350);
    await page.screenshot({ path: info.outputPath(mode + "-open.png") });
    await dock.locator("[data-tile]").nth(1).click();
    await expect(dock.locator("[data-tile]")).toHaveCount(2);
    await expect(row(page, 102).locator(".vx-queue-toggle")).toHaveAttribute("aria-pressed", "false");
    await dock.getByRole("button", { name: "清空队列" }).click();
    await expect(dock).toHaveCount(0);
    expect(await calls(page, "reserve_resource_task")).toHaveLength(0);
  });
}

test("Aurora keeps selection across pages, favorites, queries and sources and confirms once", async ({ page }, info) => {
  await openAurora(page, "lite", "pages");
  await row(page, 101).getByRole("button", { name: "收藏 Aurora Peaks" }).click();
  await page.locator(".vx-queue-favorites").click();
  await expect(page.locator(".vx-project-card")).toHaveCount(1);
  await add(page, 101);
  await page.locator(".vx-queue-favorites").click();
  await expect(row(page, 101).locator(".vx-queue-toggle")).toHaveAttribute("aria-pressed", "true");
  await page.locator(".vx-discover-load-more button").first().click();
  await add(page, 103);
  await page.locator(".vx-discover-search-form input").fill("Aurora Trails");
  await expect(page.locator(".vx-project-card")).toHaveCount(1);
  await expect(row(page, 103).locator(".vx-queue-toggle")).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "CurseForge", exact: true }).click();
  await add(page, 101);
  await page.locator(".vx-queue-check").click();
  await expect(review(page).getByText(/可安装 3/)).toBeVisible();
  await expect(review(page).getByText(/AuroraCore-1.2.jar/)).toHaveCount(3);
  await expect(review(page)).not.toContainText("OldAurora");
  expect(await calls(page, "reserve_resource_task")).toHaveLength(0);
  await page.waitForTimeout(350);
  await page.screenshot({ path: info.outputPath("review.png") });
  await confirm(page, 3);
  await expect(page.locator(".vx-queue-dock")).toHaveCount(0);
  expect(await calls(page, "install_resource")).toMatchObject([
    { projectId: "101", instanceId: "fixture-world", resourceVersionId: "fixture-resource-version" },
    { projectId: "103", instanceId: "fixture-world", resourceVersionId: "fixture-resource-version" },
  ]);
  expect(await calls(page, "install_curseforge_resource")).toMatchObject([{ projectId: "101", fileId: 4812, instanceId: "fixture-world" }]);
  expect(await calls(page, "create_instance_for_resource")).toHaveLength(0);
});

test("Aurora checks only dependencies of the pinned files, even for conflicting older releases", async ({ page }) => {
  await openAurora(page, "lite");
  await page.getByRole("button", { name: "CurseForge", exact: true }).click();
  await add(page, 101);
  await add(page, 102);
  await page.locator(".vx-queue-check").click();
  await expect(review(page).getByText(/可安装 2 .*共有 1 项直接前置/)).toBeVisible();
  await expect(review(page)).not.toContainText("OldAurora");
  await confirm(page, 2);
  await expect(page.locator(".vx-queue-dock")).toHaveCount(0);
  const pinned = [{ projectId: "101", fileId: 4812 }, { projectId: "102", fileId: 4813 }];
  expect(await calls(page, "resolve_resource_targets")).toMatchObject(pinned);
  expect(await calls(page, "reserve_resource_task")).toMatchObject(pinned.map(({ projectId, fileId }) => ({
    request: { projectId, source: "curseforge", target: { mode: "existing", instanceId: "fixture-world", fileId } },
  })));
  expect(await calls(page, "install_curseforge_resource")).toMatchObject(pinned);
});

test("Aurora names both sides of an actual conflict and reserves neither", async ({ page }, info) => {
  await openAurora(page, "full", "conflict");
  await add(page, 101);
  await add(page, 102);
  await page.locator(".vx-queue-check").click();
  await expect(review(page).getByText(/与 AuroraLights-2.1.jar 冲突/)).toBeVisible();
  await expect(review(page).getByText(/与 Aurora Peaks 冲突/)).toBeVisible();
  await expect(review(page).getByRole("button", { name: /安装 .* 个项目/ })).toHaveCount(0);
  await expect(page.locator(".vx-queue-flight")).toHaveCount(0);
  await page.waitForTimeout(350);
  await page.screenshot({ path: info.outputPath("conflict.png") });
  expect(await calls(page, "reserve_resource_task")).toHaveLength(0);
});

test("Aurora single installation removes only that project and keeps its original version choice", async ({ page }) => {
  await openAurora(page, "lite");
  await add(page, 101);
  await add(page, 102);
  await row(page, 101).locator(".vx-project-card__install").click();
  await expect(page.locator(".vx-queue-dock")).toContainText("已选 1 项");
  await expect(row(page, 102).locator(".vx-queue-toggle")).toHaveAttribute("aria-pressed", "true");
  const installs = await calls(page, "install_resource");
  expect(installs).toMatchObject([{ projectId: "101", instanceId: "fixture-world" }]);
  expect(installs[0].resourceVersionId).toBeUndefined();
});

test("Aurora only retries unfinished projects", async ({ page }, info) => {
  await openAurora(page, "lite", "partial");
  for (const id of [101, 102, 104]) await add(page, id);
  await page.locator(".vx-queue-check").click();
  await confirm(page, 2);
  await expect(review(page).getByText(/还剩 2 项/)).toBeVisible();
  await page.waitForTimeout(350);
  await page.screenshot({ path: info.outputPath("partial.png") });
  await review(page).getByRole("button", { name: "重试" }).click();
  await confirm(page, 1);
  await expect(review(page).getByText(/还剩 1 项/)).toBeVisible();
  expect((await calls(page, "install_resource")).map(args => args.projectId)).toEqual(["101", "102", "102"]);
});

test("Aurora cancellation covers a pending reservation", async ({ page }) => {
  await openAurora(page, "lite", "cancel");
  await add(page, 101);
  await add(page, 102);
  await page.locator(".vx-queue-check").click();
  await confirm(page, 2);
  await page.waitForFunction(() => "auroraRelease" in window);
  await review(page).getByRole("button", { name: "取消安装" }).click();
  await page.evaluate(() => (window as unknown as { auroraRelease: () => void }).auroraRelease());
  await expect(review(page).getByText(/已停止/)).toBeVisible();
  expect(await calls(page, "cancel_download_task")).toHaveLength(1);
  expect(await calls(page, "reserve_resource_task")).toHaveLength(1);
  expect(await calls(page, "install_resource")).toHaveLength(0);
});

test("Aurora cancels only the dispatched task and retains both pending items", async ({ page }) => {
  await openAurora(page, "lite", "running");
  await add(page, 101);
  await add(page, 102);
  await page.locator(".vx-queue-check").click();
  await confirm(page, 2);
  await expect.poll(() => calls(page, "install_resource")).toHaveLength(1);
  const [{ taskId }] = await calls(page, "install_resource");
  await page.keyboard.press("Escape");
  await expect(review(page)).toHaveCount(0);
  await page.locator(".vx-queue-check").click();
  await expect(review(page).getByText(/正在安装.*Aurora Peaks/)).toBeVisible();
  await review(page).getByRole("button", { name: "取消安装" }).click();
  await expect(review(page).getByText(/已停止.*保留 2 项/)).toBeVisible();
  expect(await calls(page, "cancel_download_task")).toMatchObject([{ taskId }]);
  expect(await calls(page, "reserve_resource_task")).toHaveLength(1);
});

test("Aurora invalidates the reservation if the target changed in the background", async ({ page }) => {
  await openAurora(page, "lite", "cancel");
  await add(page, 101);
  await add(page, 102);
  await page.locator(".vx-queue-check").click();
  await confirm(page, 2);
  await page.waitForFunction(() => "auroraRelease" in window);
  await page.keyboard.press("Escape");
  const target = page.locator(".vx-discover-target [role=combobox]");
  await expect(target).toBeDisabled();
  // The picker stays locked while installing. A background bootstrap can
  // still remove the target, even when the review has been minimized.
  const refresh = (missing: boolean) => page.evaluate(missing => {
    Object.assign(window, { auroraTargetMissing: missing });
    (window as unknown as { __VX_EMIT__(event: string, payload: unknown): void })
      .__VX_EMIT__("launcher://accounts-changed", null);
  }, missing);
  await refresh(true);
  await expect(target).toContainText("合成测试世界 002");
  await expect(page.locator(".vx-queue-dock")).toHaveCount(0);
  await page.evaluate(() => (window as unknown as { auroraRelease: () => void }).auroraRelease());
  await expect.poll(() => calls(page, "cancel_download_task")).toHaveLength(1);
  await expect(target).toBeEnabled();
  await refresh(false);
  await target.click();
  await page.getByRole("option", { name: /合成测试世界/ }).first().click();
  await expect(page.locator(".vx-queue-dock")).toContainText("已选 2 项");
  expect(await calls(page, "reserve_resource_task")).toHaveLength(1);
  expect(await calls(page, "install_resource")).toHaveLength(0);
});

test("Aurora instance scopes stay separate and modpacks never enter the queue", async ({ page }) => {
  await openAurora(page, "lite");
  await add(page, 101);
  await page.locator(".vx-discover-target [role=combobox]").click();
  await page.getByRole("option", { name: /合成测试世界 002/ }).click();
  await expect(page.locator(".vx-queue-dock")).toHaveCount(0);
  await add(page, 102);
  await page.locator(".vx-queue-check").click();
  await confirm(page, 1);
  await expect(page.locator(".vx-queue-dock")).toHaveCount(0);
  expect(await calls(page, "install_resource")).toMatchObject([{ projectId: "102", instanceId: "fixture-world-002" }]);
  await page.locator("#discover-type-modpack").click();
  await expect(page.locator(".vx-project-card__install").first()).toHaveText("新建实例");
  await expect(page.locator(".vx-queue-toggle")).toHaveCount(0);
});
