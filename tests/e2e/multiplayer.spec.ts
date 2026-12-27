import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

const managedFixture = {
  id: "fixture-server",
  name: "合成测试服务端",
  versionId: "1.21.1",
  createdAt: "2026-01-01T00:00:00Z",
  directory: "C:\\SyntheticFixture\\server",
  settings: {
    port: 25565,
    maxPlayers: 20,
    onlineMode: true,
    whitelist: false,
    motd: "Synthetic server",
    difficulty: "normal",
    gamemode: "survival",
    viewDistance: 10,
    maxMemoryMb: 2048,
    bindAddress: "",
  },
  eulaAccepted: false,
  eulaUrl: "https://aka.ms/MinecraftEULA",
  installed: true,
  status: "stopped",
  pid: null,
  exitCode: null,
  error: null,
  javaMajor: 21,
};

function mockMultiplayer(page: Page, lan: { motd: string; address: string; port: number }[] = []) {
  return page.addInitScript(({ fixture, lan }) => {
    let managed: Omit<typeof fixture, "pid"> & { pid: number | null } = { ...fixture, settings: { ...fixture.settings } };
    const rowsByVersion = new Map([["1.21.1", [{ index: 0, name: "Fixture server", address: "play.example.invalid:25565", hideAddress: false, snapshot: "fixture-0" }]]]);
    let generation = 0;
    function saveRows(version: string, rows: NonNullable<ReturnType<typeof rowsByVersion.get>>) {
      generation++;
      const next = rows.map((row, index) => ({ ...row, index, snapshot: `${version}-${generation}-${index}` }));
      rowsByVersion.set(version, next);
      return next;
    }
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const record = (result: unknown) => {
        (window as unknown as {
          __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
        }).__appearanceFixtures.calls.push({ name, args });
        return result;
      };
      const version = String(args?.versionId ?? "");
      const rows = rowsByVersion.get(version) ?? [];
      if (name === "list_servers") return record(rows);
      if (name === "save_server") {
        const entry = args?.entry as { name: string; address: string; hideAddress: boolean };
        return record(saveRows(version, [...rows, { ...entry, index: rows.length, snapshot: "" }]));
      }
      if (name === "remove_server") {
        const expected = args?.expected as { index: number; snapshot: string } | undefined;
        const matches = expected && args?.index === expected.index
          && rows[expected.index]?.snapshot === expected.snapshot;
        if (!matches) {
          record(null);
          throw { code: "server.snapshotChanged", params: {} };
        }
        return record(saveRows(version, rows.filter((row) => row.index !== expected.index)));
      }
      if (name === "ping_server") return record({ online: true, latencyMs: 42, version: "1.21.1", playersOnline: 3, playersMax: 20, description: "Fixture MOTD" });
      if (name === "discover_lan") return record(lan);
      if (name === "list_managed_servers") return record([managed]);
      if (name === "read_managed_server_logs") return record([{ serverId: managed.id, timestamp: "2026-01-01T00:00:00Z", stream: "stdout", message: "Fixture log" }]);
      if (name === "set_managed_server_eula") {
        managed = { ...managed, eulaAccepted: Boolean(args?.accepted) };
        return record(managed);
      }
      if (name === "start_managed_server") {
        managed = { ...managed, status: "running", pid: 12345 };
        return record({ serverId: managed.id, status: "running", pid: 12345, exitCode: null });
      }
      if (name === "stop_managed_server") {
        managed = { ...managed, status: "stopped", pid: null };
        return record(null);
      }
      if (name === "update_managed_server") {
        managed = { ...managed, settings: args?.settings as typeof managed.settings };
        return record(managed);
      }
      if (name === "create_managed_server") {
        managed = { ...managed, name: "Created server", status: "stopped", pid: null, eulaAccepted: false };
        return record(managed);
      }
      if (name === "send_managed_server_command") return record(null);
      return original(name, args);
    };
  }, { fixture: managedFixture, lan });
}

async function openMultiplayer(page: Page) {
  await page.goto("/?next-ui");
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "联机", exact: true }).click();
  await expect(page.getByRole("heading", { name: "联机", exact: true })).toBeVisible();
  // Pages land with a little depth (enter scale 1.012); geometry is read once
  // the stage has settled.
  await expect.poll(() => page.locator('[data-page-stage="multiplayer"]').evaluate((stage) => getComputedStyle(stage).transform))
    .toMatch(/^(?:none|matrix\(1, 0, 0, 1, 0, 0\))$/);
}

async function calls(page: Page) {
  return page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
  }).__appearanceFixtures.calls);
}

test("real status queries and direct join preserve the selected address", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  const row = page.locator('[data-server-address="play.example.invalid:25565"]');
  await expect(row).toContainText("尚未查询");
  const stateLabel = row.locator(".vx-server-row__state .vx-status-mark__label");
  await expect(stateLabel).toHaveText("尚未查询");
  const headerHeight = () => page.locator(".vx-server-row__header").evaluate((head) => head.getBoundingClientRect().height);
  const before = await headerHeight();
  await row.getByRole("button", { name: "查询状态", exact: true }).click();
  await expect(row).toContainText("在线");
  await expect(row).toContainText("42 ms");
  await expect(stateLabel).toHaveText("在线");
  // The status line (mark + label) is always visible now, so the header keeps one height: 74.
  expect([before, await headerHeight()]).toEqual([74, 74]);
  await row.getByRole("button", { name: "加入", exact: true }).click();
  await expect.poll(async () => (await calls(page)).some((call) => call.name === "launch_game" && call.args?.serverAddress === "play.example.invalid:25565"
    && call.args?.instanceId === "fixture-world" && call.args?.versionId === "1.21.1")).toBe(true);
});

test("switching A to B to C prevents a stale bookmark action and late B display", async ({ page }) => {
  // The game environment is an instance, so A, B and C are three instances on three versions.
  await installLauncherFixture(page, {
    versionDirectoryCount: 3,
    instances: [
      { id: "multiplayer-a", name: "联机环境 A", versionId: "1.21.1" },
      { id: "multiplayer-b", name: "联机环境 B", versionId: "fixture-version-002" },
      { id: "multiplayer-c", name: "联机环境 C", versionId: "fixture-version-003" },
    ],
  });
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await expect(page.locator(".vx-server-row__copy h2")).toHaveText("Fixture server");
  expect((await calls(page)).find((call) => call.name === "list_servers")?.args).toMatchObject({ instanceId: "multiplayer-a", versionId: "1.21.1" });
  await page.evaluate(() => {
    const probe = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
      releaseFixtureServerB?: () => void;
    };
    const original = probe.__TAURI_INTERNALS__.invoke;
    probe.__TAURI_INTERNALS__.invoke = async (name, args) => {
      const result = await original(name, args);
      const instance = args?.instanceId;
      if (name !== "list_servers" || (instance !== "multiplayer-b" && instance !== "multiplayer-c")) return result;
      const label = instance === "multiplayer-b" ? "B" : "C";
      if (label === "B") await new Promise<void>((resolve) => { probe.releaseFixtureServerB = resolve; });
      return [{ index: 0, name: `Bookmark ${label}`, address: `${label}.example.invalid`, hideAddress: false, snapshot: `snapshot-${label}` }];
    };
  });
  const environmentSelect = page.getByRole("combobox", { name: "实例", exact: true });
  const environmentMenu = page.getByRole("listbox", { name: "实例", exact: true });
  const environmentBox = (await page.locator(".vx-multiplayer-environment .vx-select").boundingBox())!;
  expect(Math.round(environmentBox.width)).toBe(260);
  expect(Math.round(environmentBox.height)).toBe(38);
  expect(await page.locator(".vx-multiplayer-toolbar").evaluate((toolbar) => toolbar.getBoundingClientRect().height)).toBe(38);
  await expect(environmentSelect.locator(".vx-select__value")).toHaveText("联机环境 A");
  await expect(environmentSelect.locator(".vx-select__metadata")).toHaveText("1.21.1");
  const environmentOption = (name: string) => environmentMenu.getByRole("option").filter({ has: page.getByTitle(name, { exact: true }) });
  await environmentSelect.click();
  // Instances are offered by name with their version as metadata; bare versions are not environments.
  await expect(environmentMenu.locator(".vx-select__value")).toHaveText(["选择实例", "联机环境 A", "联机环境 B", "联机环境 C"]);
  await expect(environmentMenu.locator(".vx-select__metadata")).toHaveText(["1.21.1", "fixture-version-002", "fixture-version-003"]);
  await environmentOption("联机环境 B").click();
  await expect.poll(async () => (await calls(page)).some((call) => call.name === "list_servers"
    && call.args?.instanceId === "multiplayer-b" && call.args?.versionId === "fixture-version-002")).toBe(true);
  await expect(page.getByRole("button", { name: "移除服务器", exact: true })).toHaveCount(0);
  await expect(page.locator(".vx-server-row__copy h2")).toHaveCount(0);
  await environmentSelect.click();
  await environmentOption("联机环境 C").click();
  await expect(page.locator(".vx-server-row__copy h2")).toHaveText("Bookmark C");
  await page.evaluate(async () => {
    const release = (window as unknown as { releaseFixtureServerB?: () => void }).releaseFixtureServerB;
    if (!release) throw new Error("B was never deferred");
    release();
    await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  });
  await expect(page.locator(".vx-server-row__copy h2")).toHaveText("Bookmark C");
  expect((await calls(page)).some((call) => call.name === "remove_server")).toBe(false);
});

test("add, remove and empty LAN discovery keep separate outcomes", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await page.waitForTimeout(500);
  const layoutTops = () => page.evaluate(() => ({
    radar: document.querySelector(".vx-server-radar")!.getBoundingClientRect().top,
    rail: document.querySelector(".vx-server-inventory")!.getBoundingClientRect().top,
    workspace: document.querySelector(".vx-server-workspace")!.getBoundingClientRect().top,
  }));
  const beforeForm = await layoutTops();
  await page.getByRole("button", { name: "添加服务器", exact: true }).click();
  await expect(page.locator(".vx-server-detail .vx-server-form")).toHaveCount(1);
  expect(await layoutTops()).toEqual(beforeForm);
  expect((await page.locator(".vx-server-form__fields").boundingBox())!.width).toBeLessThanOrEqual(480);
  await page.getByRole("textbox", { name: "服务器名称", exact: true }).fill("Added server");
  await page.getByRole("textbox", { name: "服务器地址", exact: true }).fill("added.example.invalid");
  await page.getByRole("button", { name: "保存服务器", exact: true }).click();
  await expect(page.locator(".vx-server-detail .vx-server-form")).toHaveCount(0);
  const listed = page.locator('[data-server-address="play.example.invalid:25565"]');
  await listed.getByRole("button", { name: "更多服务器操作", exact: true }).click();
  await page.getByRole("menuitem", { name: "移除服务器", exact: true }).click();
  await page.getByRole("dialog", { name: "移除 Fixture server？", exact: true }).getByRole("button", { name: "移除", exact: true }).click();
  await page.locator(".vx-lan-section").getByRole("button", { name: "搜索局域网", exact: true }).click();
  await expect(page.getByText("当前网络中没有发现局域网世界。", { exact: true })).toBeVisible();
  const recorded = await calls(page);
  expect(recorded.some((call) => call.name === "save_server")).toBe(true);
  expect(recorded.find((call) => call.name === "save_server")?.args).toMatchObject({ versionId: "1.21.1", instanceId: "fixture-world" });
  expect(recorded.find((call) => call.name === "remove_server")?.args).toMatchObject({
    versionId: "1.21.1",
    instanceId: "fixture-world",
    index: 0,
    expected: { index: 0, snapshot: "1.21.1-1-0" },
  });
  await expect(page.locator('[data-server-address="added.example.invalid"]')).toBeVisible();
});

test("LAN worlds and saved-server rows stay inside the 248px rail at the smallest window", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await mockMultiplayer(page, [
    { motd: "CyanFixture - 新的世界名称很长很长", address: "192.168.1.20:25565", port: 25565 },
    { motd: "AnotherFixture", address: "192.168.1.21:25565", port: 25565 },
  ]);
  await openMultiplayer(page);
  await page.getByRole("button", { name: "搜索局域网", exact: true }).click();
  const lanRows = page.locator(".vx-lan-row");
  await expect(lanRows).toHaveCount(2);
  const lanJoin = lanRows.first().getByRole("button");
  await expect(lanJoin).toHaveAttribute("aria-label", "加入 CyanFixture - 新的世界名称很长很长");
  await expect(lanJoin.locator("svg.lucide-play")).toHaveCount(1);
  // A LAN row now leads with the same world glyph slot as a saved row.
  await expect(lanRows.first().locator(".vx-lan-row__icon svg")).toHaveCount(1);
  const titleEdges = await page.evaluate(() => ({
    lan: document.querySelector(".vx-lan-row__copy strong")!.getBoundingClientRect().left,
    saved: document.querySelector(".vx-server-rail .vx-rail-list__title")!.getBoundingClientRect().left,
  }));
  expect(Math.abs(titleEdges.lan - titleEdges.saved)).toBeLessThanOrEqual(1);
  const address = page.locator(".vx-server-rail__address").first();
  expect(await address.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
  const detailHead = await page.locator(".vx-server-row__header").evaluate((head) => ({
    height: head.getBoundingClientRect().height,
    statusInCopy: Boolean(head.querySelector(".vx-server-row__copy .vx-server-row__state")),
    stateLabel: head.querySelector(".vx-server-row__state .vx-status-mark__label")?.textContent,
    stateLabelHidden: head.querySelector(".vx-server-row__state .vx-status-mark__label")?.classList.contains("sr-only"),
  }));
  expect(detailHead.statusInCopy).toBe(true);
  expect(detailHead.height).toBe(74);
  expect(detailHead.stateLabel).toBe("尚未查询");
  expect(detailHead.stateLabelHidden).toBe(false);
  const edge = await page.locator(".vx-server-inventory").evaluate((inventory) => inventory.getBoundingClientRect().right);
  const rows = page.locator(".vx-lan-row, .vx-server-rail .vx-rail-list__button");
  const count = await rows.count();
  expect(count).toBe(3);
  for (let index = 0; index < count; index += 1) {
    const right = await rows.nth(index).evaluate((row) => row.getBoundingClientRect().right);
    expect(right).toBeLessThanOrEqual(edge + 1);
  }
});

for (const theme of ["dark", "light"] as const) {
  test(`the radar spans the page above the 248 rail and the unchecked detail stays 96 high (${theme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 930 });
    await installLauncherFixture(page, { theme, effects: "full" });
    await mockMultiplayer(page);
    await openMultiplayer(page);
    await expect(page.locator(".vx-server-unchecked")).toBeVisible();
    const idle = await page.evaluate(() => {
      const box = (selector: string) => document.querySelector(selector)!.getBoundingClientRect().toJSON();
      return {
        radar: box(".vx-latency-radar"),
        workspace: box(".vx-server-workspace"),
        rail: box(".vx-server-inventory"),
        detail: box(".vx-server-row"),
        unchecked: box(".vx-server-unchecked"),
      };
    });
    expect(Math.abs(idle.radar.x - idle.workspace.x)).toBeLessThanOrEqual(1);
    expect(Math.abs(idle.radar.width - idle.workspace.width)).toBeLessThanOrEqual(1);
    expect(Math.round(idle.rail.width)).toBe(248);
    expect(Math.round(idle.detail.width)).toBe(944);
    expect(idle.unchecked.height).toBe(96);
    expect(idle.radar.height).toBe(44);
    const radar = page.locator(".vx-server-radar");
    const inventoryFilter = await page.locator(".vx-server-inventory").evaluate((node) => getComputedStyle(node).backdropFilter);
    expect(inventoryFilter).toContain("blur(");
    await expect(radar).toHaveCSS("backdrop-filter", inventoryFilter);

    await page.locator('[data-server-address="play.example.invalid:25565"]').getByRole("button", { name: "查询状态", exact: true }).click();
    await expect(page.locator(".vx-server-players__grid")).toBeVisible();
    const checked = await page.evaluate(() => {
      const cells = [...document.querySelectorAll<HTMLElement>(".vx-server-players__grid > span")].map((cell) => cell.getBoundingClientRect().toJSON());
      return {
        cells: cells.length,
        width: cells[0]?.width,
        height: cells[0]?.height,
        rows: new Set(cells.map((cell) => Math.round(cell.y))).size,
        gap: Math.round(cells[1].x - cells[0].right),
        stage: document.querySelector<HTMLElement>(".vx-latency-radar__stage")!.getBoundingClientRect().height,
      };
    });
    expect(checked.cells).toBe(20);
    expect(checked.width).toBe(10);
    expect(checked.height).toBe(10);
    expect(checked.rows).toBe(2);
    expect(checked.gap).toBe(2);
    expect(checked.stage).toBe(104);
    expect(await radar.evaluate((node) => node.getBoundingClientRect().height)).toBe(104);
    await expect(radar).toHaveCSS("backdrop-filter", "none");
    await expect(radar).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  });
}

test("high-contrast radar chips remain real buttons that select a server", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await page.getByRole("button", { name: "添加服务器", exact: true }).click();
  await page.getByRole("textbox", { name: "服务器名称", exact: true }).fill("Second server");
  await page.getByRole("textbox", { name: "服务器地址", exact: true }).fill("second.example.invalid:25565");
  await page.getByRole("button", { name: "保存服务器", exact: true }).click();

  await page.locator('[data-server-address="play.example.invalid:25565"]').getByRole("button", { name: "查询状态", exact: true }).click();
  await page.locator(".vx-server-rail .vx-rail-list__button").filter({ hasText: "Second server" }).click();
  await page.locator('[data-server-address="second.example.invalid:25565"]').getByRole("button", { name: "查询状态", exact: true }).click();
  await expect(page.locator(".vx-latency-radar")).toHaveAttribute("data-state", "active");

  await page.evaluate(() => document.documentElement.setAttribute("data-high-contrast", "true"));
  const chips = page.locator(".vx-latency-radar__hc-chip");
  await expect(chips).toHaveCount(2);
  await expect(chips.first()).toBeVisible();
  await chips.filter({ hasText: "Fixture server" }).click();
  await expect(page.locator('[data-server-address="play.example.invalid:25565"]')).toBeVisible();
  await expect(chips.filter({ hasText: "Fixture server" })).toHaveAttribute("aria-pressed", "true");
  expect(await chips.first().evaluate((chip) => chip.getAttribute("aria-hidden"))).toBeNull();
});

test("a stopped managed server keeps the EULA link in the reason and the consent label at the control step", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  await expect(page.locator(".vx-managed-console__empty")).toBeVisible();
  expect(await page.locator(".vx-managed-console__empty").evaluate((well) => well.getBoundingClientRect().height)).toBe(96);
  await expect(page.locator(".vx-managed-log")).toHaveCount(0);
  // The reason sentence carries the only EULA link, not the consent row.
  await expect(page.locator(".vx-managed-start-reason a")).toHaveText("Minecraft EULA");
  const eula = await page.locator(".vx-managed-eula").evaluate((row) => {
    const label = row.querySelector("label")!;
    return { links: row.querySelectorAll("a").length, labelFont: parseFloat(getComputedStyle(label).fontSize) };
  });
  expect(eula.links).toBe(0);
  // The consent label is the current step: a 14px control, not a 12px caption.
  expect(eula.labelFont).toBe(14);
});

async function forceLocale(page: Page, locale: string) {
  await page.addInitScript((language) => {
    const host = window as unknown as {
      __TAURI_INTERNALS__?: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    };
    const api = host.__TAURI_INTERNALS__;
    if (!api) return;
    const original = api.invoke;
    api.invoke = async (name, args) => {
      const result = await original(name, args);
      if (name !== "bootstrap") return result;
      const data = result as { config: Record<string, unknown> };
      return { ...data, config: { ...data.config, language } };
    };
  }, locale);
}

test("Russian stopped managed EULA keeps its only link in the reason and one consent line at 1050", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await forceLocale(page, "ru-RU");
  await mockMultiplayer(page);
  await page.goto("/?next-ui");
  await page.locator('.vx-floating-nav [data-page="multiplayer"]').click();
  await expect(page.locator('[data-page-stage="multiplayer"] h1')).toHaveText("Сетевая игра");
  await page.getByRole("tab", { name: "Управляемые серверы", exact: true }).click();
  const reason = page.locator(".vx-managed-start-reason");
  await expect(reason).toBeVisible();
  // The sentence owns the EULA link, so it never orphans onto its own line.
  await expect(reason.locator("a")).toHaveText("Minecraft EULA");
  await expect(page.locator(".vx-managed-workbench__head a")).toHaveCount(1);
  const consent = await page.locator(".vx-managed-eula").evaluate((row) => {
    const label = row.querySelector<HTMLElement>("label.vx-managed-checkbox")!;
    const text = label.querySelector<HTMLElement>("span")!;
    const range = document.createRange();
    range.selectNodeContents(text);
    const lines = [...range.getClientRects()].filter((rect) => rect.width > 0);
    return {
      lines: lines.length,
      rowHeight: row.getBoundingClientRect().height,
      lineHeight: parseFloat(getComputedStyle(label).lineHeight),
    };
  });
  // Checkbox plus label only: one line, no fourth-line orphan.
  expect(consent.lines).toBe(1);
  expect(consent.rowHeight).toBeLessThanOrEqual(consent.lineHeight + 2);
});

test("Russian LAN rows and their long world names stay inside the 248px rail at 1050", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await forceLocale(page, "ru-RU");
  await mockMultiplayer(page, [
    { motd: "Долгое название мира для проверки русской вёрстки в узкой колонке", address: "192.168.1.20:25565", port: 25565 },
  ]);
  await page.goto("/?next-ui");
  await page.locator('.vx-floating-nav [data-page="multiplayer"]').click();
  await expect(page.locator('[data-page-stage="multiplayer"] h1')).toHaveText("Сетевая игра");
  await page.locator(".vx-lan-section").getByRole("button", { name: "Найти в LAN", exact: true }).click();
  await expect(page.locator(".vx-lan-row")).toHaveCount(1);
  const metrics = await page.evaluate(() => {
    const rail = document.querySelector(".vx-server-inventory")!.getBoundingClientRect();
    const lan = document.querySelector(".vx-lan-row")!.getBoundingClientRect();
    const copy = document.querySelector(".vx-lan-row__copy strong")!.getBoundingClientRect();
    const lanStyle = getComputedStyle(document.querySelector(".vx-lan-row")!);
    return {
      railWidth: rail.width,
      railLeft: rail.left,
      railRight: rail.right,
      lanRight: lan.right,
      copyLeft: copy.left,
      copyRight: copy.right,
      lanRadius: lanStyle.borderRadius,
      lanBackground: lanStyle.backgroundColor,
    };
  });
  expect(metrics.railWidth).toBe(248);
  expect(metrics.lanRight).toBeLessThanOrEqual(metrics.railRight + 1);
  expect(metrics.copyRight).toBeLessThanOrEqual(metrics.railRight);
  // A LAN row is a list row like a saved row: same 12px curve, no resting fill.
  expect(metrics.lanRadius).toBe("12px");
  expect(metrics.lanBackground).toBe("rgba(0, 0, 0, 0)");
  // The longer Russian LAN heading wraps in its own track; the scan button
  // stays on the first line instead of dropping to an empty band above the hint.
  const lanHeading = await page.locator(".vx-lan-heading").evaluate((heading) => {
    const title = heading.querySelector<HTMLElement>(".vx-section-heading__title")!;
    const range = document.createRange();
    range.selectNodeContents(title);
    const lines = [...range.getClientRects()].filter((rect) => rect.width > 0);
    const icon = heading.querySelector<HTMLElement>(".vx-section-heading__actions .vx-button")!.getBoundingClientRect();
    return {
      lines: lines.map((rect) => ({ top: rect.top, bottom: rect.bottom })),
      iconTop: icon.top,
      iconCenter: icon.top + icon.height / 2,
    };
  });
  expect(lanHeading.lines.length).toBeGreaterThanOrEqual(1);
  expect(lanHeading.iconTop).toBeLessThan(lanHeading.lines[lanHeading.lines.length - 1].bottom);
  // The 4px top padding centres the first title line on the 32px scan control.
  expect(Math.abs((lanHeading.lines[0].top + lanHeading.lines[0].bottom) / 2 - lanHeading.iconCenter)).toBeLessThanOrEqual(3);
  await page.getByRole("tab", { name: "Управляемые серверы", exact: true }).click();
  const managedHeading = page.locator(".vx-managed-rail__heading");
  const managedAdd = managedHeading.getByRole("button", { name: "Добавить", exact: true });
  const [headingBox, addBox] = await Promise.all([managedHeading.locator(".vx-section-heading__title").boundingBox(), managedAdd.boundingBox()]);
  expect(Math.abs(headingBox!.y - addBox!.y)).toBeLessThan(12);
  const count = await managedHeading.evaluate((heading) => {
    const title = heading.querySelector<HTMLElement>(".vx-section-heading__title")!;
    const range = document.createRange();
    range.selectNodeContents(title);
    const lines = [...range.getClientRects()].filter((rect) => rect.width > 0);
    const countBox = heading.querySelector<HTMLElement>(".vx-section-heading__count")!.getBoundingClientRect();
    const add = heading.querySelector<HTMLElement>(".vx-section-heading__actions .vx-button")!.getBoundingClientRect();
    return {
      lines: lines.map((rect) => ({ top: rect.top, bottom: rect.bottom, right: rect.right })),
      countTop: countBox.top,
      countLeft: countBox.left,
      addCenter: add.top + add.height / 2,
    };
  });
  const lastLine = count.lines[count.lines.length - 1];
  // The count follows the last title line instead of orphaning on a third line.
  expect(Math.abs(count.countTop - lastLine.top)).toBeLessThanOrEqual(6);
  expect(count.countLeft).toBeGreaterThanOrEqual(lastLine.right - 2);
  // The managed rail shares the compact icon inset, so its row titles start at
  // the same inset as the LAN rows the user just left.
  const managedOffset = await page.evaluate(() => {
    const rail = document.querySelector(".vx-managed-rail")!.getBoundingClientRect();
    const title = document.querySelector(".vx-managed-rail .vx-rail-list__title")!.getBoundingClientRect();
    return title.left - rail.left;
  });
  expect(Math.abs(managedOffset - (metrics.copyLeft - metrics.railLeft))).toBeLessThanOrEqual(1);
  expect(Math.abs((count.lines[0].top + count.lines[0].bottom) / 2 - count.addCenter)).toBeLessThanOrEqual(3);
});

test("managed start remains disabled until the user explicitly accepts EULA", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  const start = page.getByRole("button", { name: "启动服务端", exact: true });
  await expect(start).toBeDisabled();
  await expect(page.getByRole("button", { name: "保存并停止", exact: true })).toHaveCount(0);
  const reason = page.locator(".vx-managed-start-reason");
  await expect(reason).toBeVisible();
  expect(await start.getAttribute("aria-describedby")).toBe(await reason.getAttribute("id"));
  const eulaAboveActions = await page.locator(".vx-managed-workbench__head").evaluate((head) => {
    const block = head.querySelector(".vx-managed-eula-block")!;
    const reason = block.querySelector(".vx-managed-start-reason")!;
    const eula = block.querySelector(".vx-managed-eula")!;
    const actions = head.querySelector(".vx-managed-workbench__actions")!;
    const reasonBox = reason.getBoundingClientRect();
    const eulaBox = eula.getBoundingClientRect();
    return {
      domOrder: Boolean(eula.compareDocumentPosition(actions) & Node.DOCUMENT_POSITION_FOLLOWING),
      visuallyAbove: eulaBox.bottom <= actions.getBoundingClientRect().top + 1,
      reasonAboveEula: reasonBox.bottom <= eulaBox.top + 1,
      reasonSharesColumn: Math.abs(reasonBox.left - eulaBox.left) <= 2,
      reasonLeft: reasonBox.left,
      eulaLeft: eulaBox.left,
      actionsLeft: actions.getBoundingClientRect().left,
    };
  });
  expect(eulaAboveActions.domOrder).toBe(true);
  expect(eulaAboveActions.visuallyAbove).toBe(true);
  expect(eulaAboveActions.reasonAboveEula).toBe(true);
  expect(eulaAboveActions.reasonSharesColumn).toBe(true);
  // One left edge per column at 1440: the reason, the consent row and Start
  // all start where the actions row starts.
  expect(Math.abs(eulaAboveActions.reasonLeft - eulaAboveActions.actionsLeft)).toBeLessThanOrEqual(1);
  expect(Math.abs(eulaAboveActions.eulaLeft - eulaAboveActions.actionsLeft)).toBeLessThanOrEqual(1);
  // Accepting replaces the checkbox with a quiet "accepted" line, so click instead of check().
  await page.getByRole("checkbox", { name: "同意 Minecraft EULA", exact: true }).click();
  await expect(start).toBeEnabled();
  await expect(start).toBeFocused();
  await expect(reason).toHaveCount(0);
  await start.click();
  await expect(page.getByRole("button", { name: "保存并停止", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "启动服务端", exact: true })).toHaveCount(0);
  const recorded = await calls(page);
  expect(recorded.some((call) => call.name === "set_managed_server_eula" && call.args?.accepted === true)).toBe(true);
  expect(recorded.some((call) => call.name === "start_managed_server" && call.args?.serverId === "fixture-server")).toBe(true);
});

test("managed header keeps EULA and actions on one 1050 row and quiets the accepted step", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  const openManaged = async () => {
    await openMultiplayer(page);
    await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  };
  await openManaged();
  const head = page.locator(".vx-managed-workbench__head");
  const blocked = await head.evaluate((header) => {
    const reason = header.querySelector(".vx-managed-start-reason")!.getBoundingClientRect();
    const eula = header.querySelector(".vx-managed-eula")!.getBoundingClientRect();
    const actions = header.querySelector(".vx-managed-workbench__actions")!.getBoundingClientRect();
    return {
      height: header.getBoundingClientRect().height,
      reasonAboveEula: reason.bottom <= eula.top + 1,
      eulaLeading: eula.left < actions.left,
      sharingRow: eula.top < actions.bottom && actions.top < eula.bottom,
    };
  });
  // The workbench action group also carries the icon-only Refresh and Import;
  // the EULA reason stays on one line beside it at 1050.
  expect(blocked.height).toBeLessThan(130);
  expect(blocked.reasonAboveEula).toBe(true);
  expect(blocked.eulaLeading).toBe(true);
  expect(blocked.sharingRow).toBe(true);

  // Accepting replaces the checkbox with a quiet "accepted" line, so click instead of check().
  await page.getByRole("checkbox", { name: "同意 Minecraft EULA", exact: true }).click();
  await page.getByRole("button", { name: "启动服务端", exact: true }).click();
  await expect(page.locator(".vx-managed-eula")).toHaveCount(0);
  const accepted = page.locator(".vx-managed-eula-accepted");
  await expect(accepted).toBeVisible();
  await expect(accepted).toContainText("Minecraft EULA");
  const running = await accepted.evaluate((line) => {
    const probe = document.createElement("span");
    probe.style.color = "var(--text-tertiary)";
    // The tier is a step stronger inside the page than on the document.
    line.parentElement!.append(probe);
    const tertiary = getComputedStyle(probe).color;
    probe.remove();
    const style = getComputedStyle(line);
    const header = line.closest(".vx-managed-workbench__head")!;
    const box = line.getBoundingClientRect();
    const actions = header.querySelector(".vx-managed-workbench__actions")!.getBoundingClientRect();
    return {
      height: header.getBoundingClientRect().height,
      size: parseFloat(style.fontSize),
      color: style.color,
      tertiary,
      lineCenter: box.top + box.height / 2,
      lineRight: box.right,
      actionsCenter: actions.top + actions.height / 2,
      actionsLeft: actions.left,
    };
  });
  expect(running.height).toBeLessThan(120);
  expect(running.size).toBe(12);
  expect(running.color).toBe(running.tertiary);
  // The accepted line is centred on the action row, not pinned to its top.
  expect(Math.abs(running.lineCenter - running.actionsCenter)).toBeLessThan(2);
  expect(running.lineRight).toBeLessThan(running.actionsLeft);
});

test("managed console commands and graceful stop use the selected process", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await page.addInitScript(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      if (name === "list_managed_servers") return [{
        id: "fixture-server", name: "合成测试服务端", versionId: "1.21.1", createdAt: "2026-01-01T00:00:00Z", directory: "C:\\SyntheticFixture\\server",
        settings: { port: 25565, maxPlayers: 20, onlineMode: true, whitelist: false, motd: "Synthetic server", difficulty: "normal", gamemode: "survival", viewDistance: 10, maxMemoryMb: 2048, bindAddress: "" },
        eulaAccepted: true, eulaUrl: "https://aka.ms/MinecraftEULA", installed: true, status: "running", pid: 12345, exitCode: null, error: null, javaMajor: 21,
      }];
      return original(name, args);
    };
  });
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  await expect(page.getByRole("button", { name: "启动服务端", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "保存并停止", exact: true })).toBeVisible();
  await expect(page.getByRole("log", { name: "服务端控制台日志" })).toContainText("Fixture log");
  await page.getByRole("textbox", { name: "服务端控制台命令", exact: true }).fill("list");
  await page.getByRole("button", { name: "发送命令", exact: true }).click();
  await page.getByRole("button", { name: "保存并停止", exact: true }).click();
  const recorded = await calls(page);
  expect(recorded.some((call) => call.name === "send_managed_server_command" && call.args?.command === "list")).toBe(true);
  expect(recorded.some((call) => call.name === "stop_managed_server" && call.args?.force === false)).toBe(true);
});

test("the managed create form replaces the workbench without moving the rail", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  const rail = page.locator(".vx-managed-rail");
  const add = rail.getByRole("button", { name: "添加", exact: true });
  await expect(rail).toBeVisible();
  // Start from the top of the page: a shorter form clamps any existing scroll, which moves the
  // whole page (header included), not the rail inside the layout.
  await page.evaluate(() => {
    window.scrollTo(0, 0);
    for (const element of document.querySelectorAll<HTMLElement>("*")) if (element.scrollTop) element.scrollTop = 0;
  });
  // Measure after the tab's content entrance has settled (it slides the panel by a few px):
  // the rail top must hold still across consecutive frames.
  await expect.poll(async () => page.evaluate(async () => {
    const top = () => document.querySelector(".vx-managed-rail")!.getBoundingClientRect().top;
    const first = top();
    await new Promise((resolve) => setTimeout(resolve, 400));
    return Math.abs(top() - first);
  }), { intervals: [600, 400, 400] }).toBe(0);
  const before = await page.evaluate(() => {
    const railBox = document.querySelector(".vx-managed-rail")!.getBoundingClientRect();
    const addButton = [...document.querySelectorAll<HTMLElement>(".vx-managed-rail button")]
      .find((element) => element.textContent?.trim() === "添加")!;
    const workbench = document.querySelector(".vx-managed-workbench")!.getBoundingClientRect();
    return {
      railTop: railBox.top,
      railRight: railBox.right,
      addTop: addButton.getBoundingClientRect().top,
      workbenchLeft: workbench.left,
      workbenchWidth: workbench.width,
    };
  });
  await add.click();
  const form = page.locator(".vx-managed-workspace > .vx-managed-create");
  await expect(form).toHaveCount(1);
  await expect(page.locator(".vx-managed-workbench")).toHaveCount(0);
  expect(await page.locator(".vx-managed-create__fields").evaluate((fields) => fields.getBoundingClientRect().width)).toBeLessThanOrEqual(480);
  const after = await page.evaluate(() => {
    const railBox = document.querySelector(".vx-managed-rail")!.getBoundingClientRect();
    const addButton = [...document.querySelectorAll<HTMLElement>(".vx-managed-rail button")]
      .find((element) => element.textContent?.trim() === "添加")!;
    const formBox = document.querySelector(".vx-managed-create")!.getBoundingClientRect();
    return { railTop: railBox.top, railRight: railBox.right, addTop: addButton.getBoundingClientRect().top, formLeft: formBox.left, formWidth: formBox.width };
  });
  expect(after.railTop).toBe(before.railTop);
  expect(after.railRight).toBe(before.railRight);
  expect(after.addTop).toBe(before.addTop);
  expect(after.formLeft).toBeCloseTo(before.workbenchLeft, 0);
  // A shorter form can retire the window scrollbar, worth a few pixels of
  // available width; the form still occupies the same workbench column.
  expect(Math.abs(after.formWidth - before.workbenchWidth)).toBeLessThanOrEqual(8);
  await form.getByRole("button", { name: "取消", exact: true }).click();
  await expect(page.locator(".vx-managed-workbench")).toBeVisible();
  await expect(add).toBeFocused();
});

test("settings save the complete object and creation does not auto-start", async ({ page }) => {
  await installLauncherFixture(page);
  await mockMultiplayer(page);
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  await page.getByRole("button", { name: "服务端设置", exact: true }).click();
  await page.getByRole("spinbutton", { name: "端口", exact: true }).fill("25566");
  await page.getByRole("textbox", { name: "服务器简介 MOTD", exact: true }).fill("Changed MOTD");
  await page.getByRole("button", { name: "保存设置", exact: true }).click();
  await page.getByRole("button", { name: "添加", exact: true }).click();
  await page.getByRole("textbox", { name: "服务器名称", exact: true }).fill("Created server");
  await page.getByRole("button", { name: "安装服务端", exact: true }).click();
  const recorded = await calls(page);
  expect(recorded.some((call) => call.name === "update_managed_server" && JSON.stringify(call.args?.settings).includes("25566"))).toBe(true);
  expect(recorded.some((call) => call.name === "create_managed_server")).toBe(true);
  expect(recorded.some((call) => call.name === "set_managed_server_eula")).toBe(false);
  expect(recorded.some((call) => call.name === "start_managed_server")).toBe(false);
});

test("a server JAR is imported from its dialog, which fits the smallest window", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "服务端管理", exact: true }).click();
  // Import acts on the whole workbench, so it sits in the header's tools group.
  const actions = page.locator(".vx-managed-workbench__tools");
  await expect(actions.getByRole("button", { name: "导入服务端", exact: true })).toBeVisible();
  expect(await actions.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
  await actions.getByRole("button", { name: "导入服务端", exact: true }).click();
  const dialog = page.locator("dialog.vx-import-dialog[open]");
  await expect(dialog).toContainText("Voxelight 无法校验第三方服务端文件");
  // A folder shows the most: its JAR choice as well as the name and version.
  await dialog.getByRole("button", { name: "服务端文件夹", exact: true }).click();
  await dialog.getByRole("button", { name: "选择文件夹…", exact: true }).click();
  await expect(dialog).toContainText("识别为：Paper 1.21.1");
  await expect(dialog.getByRole("combobox", { name: "要运行的服务端 JAR", exact: true })).toContainText("paper.jar");
  await expect(dialog.getByRole("textbox", { name: "服务器名称", exact: true })).toHaveValue("Paper 1.21.1");
  await expect(dialog.getByRole("combobox", { name: "Minecraft 版本", exact: true })).toContainText("1.21.1");
  // The dialog grows as the folder details appear. Compare both edges in the same frame.
  const action = dialog.getByRole("button", { name: "导入", exact: true });
  await action.click({ trial: true });
  const bounds = await action.evaluate(button => {
    const box = button.closest("dialog")!.getBoundingClientRect();
    const rect = button.getBoundingClientRect();
    return { top: box.top, bottom: box.bottom, buttonTop: rect.top, buttonBottom: rect.bottom };
  });
  expect(bounds.top).toBeGreaterThanOrEqual(0);
  expect(bounds.bottom).toBeLessThanOrEqual(720);
  expect(bounds.buttonTop).toBeGreaterThanOrEqual(bounds.top);
  expect(bounds.buttonBottom).toBeLessThanOrEqual(bounds.bottom);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await action.click();
  await expect(page.locator("dialog.vx-import-dialog[open]")).toHaveCount(0);
  await expect(page.locator(".vx-managed-list [aria-selected='true']")).toContainText("Paper 1.21.1");
  await expect(page.locator(".vx-managed-overview .vx-managed-meta")).toContainText("Paper 1.21.1");
});

test("Russian network report collapses to one full-width column at 1050", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page);
  await forceLocale(page, "ru-RU");
  await page.goto("/?next-ui");
  await page.locator('.vx-floating-nav [data-page="multiplayer"]').click();
  await expect(page.locator('[data-page-stage="multiplayer"] h1')).toHaveText("Сетевая игра");
  await page.getByRole("tab", { name: "Проверка сети", exact: true }).click();
  await page.getByRole("button", { name: "Проверить сеть", exact: true }).click();
  await expect(page.locator(".vx-network-grid > .vx-network-well")).toHaveCount(3);
  const widths = await page.locator(".vx-network-grid > .vx-network-well").evaluateAll((wells) => wells.map((well) => Math.round(well.getBoundingClientRect().width)));
  expect(new Set(widths).size).toBe(1);
  // The 968 px panel is below the 980 px container step, so no third-width squeeze.
  expect(widths[0]).toBeGreaterThan(900);
  expect(await page.locator(".vx-network-grid").evaluate((grid) => grid.getBoundingClientRect().width <= document.documentElement.clientWidth)).toBe(true);
});

test("network check runs on demand and shows IPv4, IPv6, NAT type and direct-connect addresses", async ({ page }) => {
  await installLauncherFixture(page);
  await openMultiplayer(page);
  await page.getByRole("tab", { name: "网络检测", exact: true }).click();
  await expect(page.getByText("准备检测当前网络环境", { exact: true })).toBeVisible();
  expect((await calls(page)).some((call) => call.name === "check_network_environment")).toBe(false);
  await page.getByRole("button", { name: "开始网络检测", exact: true }).click();
  await expect(page.getByText("198.51.100.42", { exact: true })).toBeVisible();
  await expect(page.getByText("[2409:8a00:1234::42]:25565", { exact: true })).toBeVisible();
  await expect(page.getByText("锥型 NAT", { exact: true })).toBeVisible();
  await expect(page.getByText("公网 IPv6 直通", { exact: true })).toBeVisible();
  await expect(page.locator(".vx-network-verdict")).toHaveCount(1);
  await expect(page.locator(".vx-network-verdict .vx-status-mark")).toHaveCount(1);
  await expect(page.locator(".vx-network-verdict .vx-network-verdict__row > span:last-child")).toHaveText("端点无关映射（锥型 NAT）：不同 STUN 服务器看到同一个外部端口。");
  await expect(page.locator(".vx-network-well")).toHaveCount(3);
  const panelHeading = await page.locator(".vx-network-panel__titles h2").first().evaluate(node => {
    const style = getComputedStyle(node);
    return { size: style.fontSize, weight: style.fontWeight, lineHeight: style.lineHeight };
  });
  expect(panelHeading).toEqual({ size: "20px", weight: "600", lineHeight: "28px" });
  const verdictRow = await page.locator(".vx-network-verdict__row").evaluate((row) => getComputedStyle(row).alignItems);
  expect(verdictRow).toBe("center");
  const card = await page.locator(".vx-network-address-row").first().evaluate((row) => {
    const code = row.querySelector("code")!;
    const label = row.querySelector("strong")!;
    const button = row.querySelector("button")!;
    const codeBox = code.getBoundingClientRect();
    const buttonBox = button.getBoundingClientRect();
    return {
      codeSize: parseFloat(getComputedStyle(code).fontSize),
      codeFamily: getComputedStyle(code).fontFamily,
      labelSize: parseFloat(getComputedStyle(label).fontSize),
      copyAtEnd: buttonBox.left >= codeBox.right - 1,
      copyOnValueLine: Math.abs((codeBox.top + codeBox.height / 2) - (buttonBox.top + buttonBox.height / 2)) <= 2,
    };
  });
  expect(card.codeSize).toBe(14);
  expect(card.codeFamily).toMatch(/Cascadia|Consolas|monospace/i);
  expect(card.labelSize).toBe(12);
  expect(card.copyAtEnd).toBe(true);
  expect(card.copyOnValueLine).toBe(true);
  const wellWidths = await page.locator(".vx-network-grid > .vx-network-well").evaluateAll((wells) => wells.map((well) => well.getBoundingClientRect().width));
  // Balanced tracks at reading width: the data wells match, and the middle
  // connectivity well keeps 90% of their track instead of shrinking to content.
  expect(Math.abs(wellWidths[0] - wellWidths[2])).toBeLessThanOrEqual(1);
  expect(wellWidths[1]).toBeGreaterThan(wellWidths[0] * 0.75);
  expect(wellWidths[1]).toBeLessThan(wellWidths[0]);
  await page.getByRole("spinbutton", { name: "直连端口", exact: true }).fill("25570");
  await expect(page.getByText("[2409:8a00:1234::42]:25570", { exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});
