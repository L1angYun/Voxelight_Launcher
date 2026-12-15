// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createLauncherI18n } from "../../i18n";
import { command } from "../../lib/launcher";
import type { LocalResource } from "./types";
import { InstanceContent } from "./InstanceContent";
import { useResourceManager } from "./useInstanceContent";

const css = readFileSync(join(process.cwd(), "src/features/library/instance-detail.css"), "utf8");
const commandMock = vi.mocked(command);
let root: Root;
let container: HTMLDivElement;
let files: Record<string, LocalResource[]>;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
const confirm = vi.hoisted(() => vi.fn());
vi.mock("../../components/ui/ConfirmDialog", () => ({ useConfirm: () => confirm }));
const notify = vi.hoisted(() => vi.fn());
vi.mock("../../components/ui/ToastProvider", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../components/ui/ToastProvider")>()),
  useToast: () => ({ notify, dismiss: vi.fn() }),
}));
const drop = vi.hoisted(() => ({ handle: undefined as ((files: Record<string, unknown>) => boolean | void) | undefined }));
vi.mock("../../app/FileDropContext", () => ({
  useFileDrop: (handle: (files: Record<string, unknown>) => boolean | void) => { drop.handle = handle; },
}));
const launcher = vi.hoisted(() => ({
  run: vi.fn(async (_key: string, action: () => Promise<unknown>) => action().catch(() => undefined)),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => ({ running: [], run: launcher.run }) }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const file = (name: string, kind: "mod" | "resourcepack" | "shader", enabled = true, version = "1.0.0"): LocalResource => ({
  kind,
  name,
  fileName: `${name.toLowerCase()}.jar${enabled ? "" : ".disabled"}`,
  path: `${kind}/${name}.jar`,
  size: 2048,
  enabled,
  metadata: kind === "mod" ? {
    loader: "fabric", modId: name.toLowerCase(), name, version, description: "",
    authors: [], hasIcon: false, dependencies: [], additionalMods: 0,
  } : undefined,
});

async function render(language: "en-US" | "zh-CN" = "en-US", instanceId = "fixture", loader = "fabric") {
  const i18n = createLauncherI18n(language, language);
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n },
      createElement(InstanceContent, { versionId: "1.21.1", instanceId, loader })));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
  await act(async () => { await Promise.resolve(); });
}

const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];
const calls = (name: string) => commandMock.mock.calls.filter(([command]) => command === name);

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  confirm.mockReset().mockResolvedValue(true);
  files = {
    mod: [file("Alpha", "mod")],
    resourcepack: [file("Beta", "resourcepack", false), file("Gamma", "resourcepack")],
    shader: [],
  };
  commandMock.mockReset();
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_local_resources") return files[(args as { resourceType: string }).resourceType] ?? [];
    if (name === "toggle_resource") {
      const kind = (args as { resourceType: string }).resourceType;
      const index = files[kind].findIndex((item) => item.fileName === args?.fileName);
      const current = files[kind][index];
      const toggled = file(current.name, current.kind ?? "resourcepack", !current.enabled);
      files[kind][index] = toggled;
      return toggled;
    }
    if (name === "check_resource_updates") return { updates: [], curseforgeSkipped: false };
    return null;
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("instance content workspace", () => {
  it("retains manual update parameters and refreshes a category after a failed import", async () => {
    let manager!: ReturnType<typeof useResourceManager>;
    function Category() {
      manager = useResourceManager("1.21.1", "fixture");
      return null;
    }
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(createElement(I18nextProvider, { i18n }, createElement(Category))));
    const params = { name: "Fixture", file: "fixture.zip", url: "https://example.org/fixture", folder: "resourcepacks" };
    commandMock.mockRejectedValueOnce({ code: "resource.dependencyManualDownload", params });
    await act(async () => manager.applyUpdate({
      fileName: "old.zip", name: "Fixture", projectId: "456", currentVersion: "1", newVersion: "2",
      newVersionId: "123", enabled: true, source: "curseforge",
    }));
    expect(manager.error).toMatchObject({ code: "resource.dependencyManualDownload", params });
    commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
    await act(async () => manager.importPaths(["a.zip", "b.zip"]));
    expect(calls("list_local_resources")).toHaveLength(2);
    expect(manager.error).toMatchObject({ code: "resource.unavailable" });
  });

  it("keeps a file's row and its switch in place when the file is turned off", async () => {
    files.resourcepack.push(file("Gamma", "resourcepack", false));
    await render();
    const toggle = (name: string) => container.querySelector<HTMLButtonElement>(`[role="switch"][aria-label*="${name}"]`)!;
    const alpha = toggle("Alpha");
    alpha.focus();
    await act(async () => { alpha.click(); await Promise.resolve(); });
    await act(async () => { await Promise.resolve(); });
    expect(alpha.getAttribute("aria-checked")).toBe("false");
    expect(toggle("Alpha")).toBe(alpha);
    expect(document.activeElement).toBe(alpha);
    // Both forms of one name can lie side by side; each keeps its own row.
    expect(container.querySelectorAll('[role="switch"][aria-label*="Gamma"]')).toHaveLength(2);
  });

  it("names the file when its own menu deletes it, whatever is ticked", async () => {
    await render();
    const check = container.querySelector<HTMLInputElement>('input[aria-label*="Alpha"]')!;
    await act(async () => check.click());
    const more = container.querySelector<HTMLButtonElement>('.vx-content-more[aria-label*="Gamma"]')!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 38, 38) });
    await act(async () => more.click());
    const remove = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent === "Delete")!;
    confirm.mockResolvedValue(false);
    await act(async () => remove.click());
    expect(confirm.mock.calls[0][0]).toContain("gamma.jar");
    expect(calls("delete_local_resources")).toHaveLength(0);
  });

  it("says that it is checking for updates until the answer is there", async () => {
    let answer = (_: unknown) => {};
    const waiting = new Promise((resolve) => { answer = resolve; });
    const base = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "check_resource_updates" ? waiting : base(name, args));
    await render();
    const check = (await openMenu()).find((item) => item.textContent?.includes("Check for updates"))!;
    await act(async () => check.click());
    expect(container.querySelector(".vx-content-updates [role=status]")?.textContent).toBe("Checking for updates…");
    expect(container.querySelector(".vx-content-skeleton__text")?.textContent).toBe("Checking for updates…");
    await act(async () => { answer({ updates: [], curseforgeSkipped: false }); await waiting; });
    expect(container.querySelector(".vx-content-updates [role=status]")).toBeNull();
    expect(container.querySelector(".vx-content-updates")?.textContent).toContain("No updates available");
  });

  it("loads all three folders into one table and swaps the switch without repeating its state", async () => {
    await render();
    expect(calls("list_local_resources").map(([, args]) => (args as { resourceType: string }).resourceType).sort()).toEqual(["mod", "resourcepack", "shader"]);
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-content-row")];
    expect(rows).toHaveLength(3);
    const switches = [...container.querySelectorAll<HTMLButtonElement>(".vx-content-row [role=switch]")];
    expect(switches.map((item) => item.getAttribute("aria-checked"))).toEqual(["true", "false", "true"]);
    expect(switches.every((item) => item.textContent?.trim() === "")).toBe(true);
    expect(switches[1].getAttribute("aria-label")).toBe("Enable Beta");
    await act(async () => switches[1].click());
    expect(calls("toggle_resource").at(-1)?.[1]).toMatchObject({ resourceType: "resourcepack", fileName: "beta.jar.disabled" });
    expect(css).toMatch(/--vx-switch-on:\s*var\(--accent-indicator\);/);
  });

  it("puts one search, the type control, Update all and Add content in one toolbar", async () => {
    await render();
    const toolbar = container.querySelector<HTMLElement>(".vx-content-toolbar")!;
    expect(toolbar.querySelector(".vx-search-field")).not.toBeNull();
    expect(toolbar.querySelector('[role="group"][aria-label="Resource type"]')).not.toBeNull();
    expect(buttons().some((button) => button.textContent === "Update all")).toBe(true);
    expect(buttons().some((button) => button.textContent === "Add content")).toBe(true);
    expect(css).toMatch(/\.vx-content-toolbar \{ flex-wrap: nowrap;/);
  });

  it("writes the counts of the type control the way the language does", async () => {
    await render("zh-CN");
    const labels = [...container.querySelectorAll(".vx-content-toolbar [role=group] button")].map((item) => item.textContent);
    expect(labels[0]).toBe("全部（3）");
    expect(labels.every((label) => /^[^ ()]+（\d+）$/.test(label ?? ""))).toBe(true);
  });

  it("shows the batch tray only after a row is selected", async () => {
    await render();
    expect(container.querySelector(".vx-fluid-tray")).toBeNull();
    const checkbox = container.querySelector<HTMLInputElement>('.vx-content-row input[type="checkbox"]')!;
    await act(async () => checkbox.click());
    const tray = container.querySelector(".vx-fluid-tray")!;
    expect(tray).not.toBeNull();
    expect(tray.querySelector('[role="status"]')?.textContent).toBe("1 file selected");
    expect(buttons().filter((button) => button.textContent === "Delete").length).toBeGreaterThan(0);
  });

  it("filters by folder and clears the selection when the type changes", async () => {
    await render();
    const mods = buttons().find((button) => button.textContent === "Mods (1)")!;
    await act(async () => mods.click());
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-content-row")];
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain("Alpha");
    expect(calls("list_local_resources")).toHaveLength(3);
  });

  it("checks updates from Add content and enables Update all only with updates", async () => {
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_local_resources") return files[(args as { resourceType: string }).resourceType] ?? [];
      if (name === "check_resource_updates") return {
        updates: (args as { resourceType: string }).resourceType === "mod"
          ? [{ fileName: "alpha.jar", name: "Alpha", currentVersion: "1.0.0", newVersion: "1.1.0", projectId: "p", newVersionId: "v", enabled: true, source: "modrinth" }]
          : [],
        curseforgeSkipped: false,
      };
      return null;
    });
    await render();
    const add = buttons().find((button) => button.textContent === "Add content")!;
    Object.defineProperty(add, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 120, 38) });
    await act(async () => add.click());
    const check = [...document.querySelectorAll<HTMLButtonElement>(".vx-content-menu [role=menuitem]")]
      .find((item) => item.textContent?.includes("Check for updates"))!;
    await act(async () => { check.click(); await Promise.resolve(); await Promise.resolve(); });
    expect(calls("check_resource_updates").length).toBe(3);
    const updateAll = buttons().find((button) => button.textContent?.startsWith("Update all"))!;
    expect(updateAll.disabled).toBe(false);
    expect(updateAll.textContent).toBe("Update all (1)");
  });

  it("checks packs and shaders on a vanilla instance without requiring a mod loader", async () => {
    files.mod = [];
    files.shader = [file("Light", "shader")];
    commandMock.mockImplementation(async (name, args) => {
      const kind = String(args?.resourceType);
      if (name === "list_local_resources") return files[kind];
      if (name !== "check_resource_updates") return null;
      if (kind === "mod") throw { code: "resource.loaderRequired" };
      return {
        updates: [{ fileName: kind + ".zip", name: kind, currentVersion: "1", newVersion: "2",
          projectId: kind, newVersionId: "next", enabled: true, source: "modrinth" }],
        curseforgeSkipped: false,
      };
    });
    await render("en-US", "fixture", "vanilla");
    await choose("Check for updates");
    expect(buttons().find((button) => button.textContent?.startsWith("Update all"))?.textContent).toBe("Update all (2)");
  });

  async function openMenu() {
    const add = buttons().find((button) => button.textContent === "Add content")!;
    Object.defineProperty(add, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 120, 38) });
    await act(async () => add.click());
    return [...document.querySelectorAll<HTMLButtonElement>(".vx-content-menu [role=menuitem]")];
  }
  async function choose(label: string) {
    const item = (await openMenu()).find((button) => button.textContent === label)!;
    await act(async () => item.click());
  }
  const selectAll = () => act(async () => container.querySelector<HTMLInputElement>(".vx-content-table__head input")!.click());
  const click = (text: string) => act(async () => buttons().find((button) => button.textContent === text)!.click());

  function offerUpdates() {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "check_resource_updates") return {
        updates: files[String(args?.resourceType)].map(({ name, fileName, enabled }) => ({
          name, fileName, enabled, currentVersion: "1", newVersion: "2", projectId: name, newVersionId: "next", source: "modrinth",
        })),
      };
      return normal(name, args);
    });
  }

  it.each([false, true])("reports an incomplete rollback and drops selection even for a replacement (%s)", async (replaced) => {
    files.resourcepack = [file("Beta", "resourcepack")];
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "delete_local_resources") {
        files.mod = replaced ? [file("Alpha", "mod")] : [];
        throw { code: "resource.deleteIncomplete", params: { path: "C:\\kept", removed: ["mod:alpha.jar"] } };
      }
      return normal(name, args);
    });
    offerUpdates();
    await render();
    await selectAll();
    await choose("Check for updates");
    await choose("Files");
    await click("Delete");
    const alert = container.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("alpha.jar");
    expect(alert.textContent).toContain("beta.jar");
    expect(alert.textContent).toContain("C:\\kept");
    expect(calls("delete_local_resources").map(([, args]) => args?.groups)).toEqual([[
      { resourceType: "mod", fileNames: ["alpha.jar"] },
      { resourceType: "resourcepack", fileNames: ["beta.jar"] },
    ]]);
    expect(container.querySelectorAll(".vx-content-row")).toHaveLength(replaced ? 2 : 1);
    expect([...container.querySelectorAll<HTMLInputElement>(".vx-content-row input")].map((item) => item.checked))
      .toEqual(replaced ? [false, true] : [true]);
    await click("Update all (1)");
    expect(calls("update_resource").map(([, args]) => args?.fileName)).toEqual(["beta.jar"]);
  });

  it("keeps everything usable while it asks about a deletion, and drops the answer after a change of instance", async () => {
    let answer!: (confirmed: boolean) => void;
    confirm.mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
    await render();
    await selectAll();
    await click("Delete");
    expect(buttons().find((button) => button.textContent === "Delete")!.disabled).toBe(false);
    await act(async () => answer(false));
    expect(container.querySelector<HTMLInputElement>(".vx-content-row input")?.checked).toBe(true);
    await click("Delete");
    await render("en-US", "different");
    await act(async () => answer(true));
    expect(calls("delete_local_resources")).toHaveLength(0);
  });

  it("does not count an already missing file as deleted by a rejected batch", async () => {
    files.resourcepack = [file("Beta", "resourcepack")];
    await render();
    await selectAll();
    files.mod = [];
    commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
    await click("Delete");
    const alert = container.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("0 of 2 done.");
    expect(alert.textContent).not.toContain("Removed");
    expect(container.querySelectorAll(".vx-content-row")).toHaveLength(1);
    expect(container.querySelector<HTMLInputElement>(".vx-content-row input")?.checked).toBe(true);
  });

  it.each(["single", "batch"])("uses the native name for selection after a %s toggle", async (mode) => {
    files.mod[0] = { ...files.mod[0], fileName: "alpha.jar.DISABLED", enabled: false };
    files.resourcepack = [];
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "toggle_resource") {
        files.mod[0] = file("Alpha", "mod");
        return files.mod[0];
      }
      return normal(name, args);
    });
    await render();
    await selectAll();
    if (mode === "single") await act(async () => container.querySelector<HTMLButtonElement>('[role="switch"]')!.click());
    else await click("Enable");
    expect(container.querySelector<HTMLInputElement>(".vx-content-row input")?.checked).toBe(true);
  });

  it.each(["single", "partial batch"])("addresses cached updates by the returned name after a %s toggle", async (mode) => {
    files.resourcepack = mode === "single" ? [] : [file("Beta", "resourcepack")];
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "toggle_resource") {
        if (args?.resourceType !== "mod") throw { code: "resource.unavailable" };
        files.mod[0] = file("Alpha", "mod", false);
        return files.mod[0];
      }
      return normal(name, args);
    });
    offerUpdates();
    await render();
    await selectAll();
    await choose("Check for updates");
    await choose("Files");
    if (mode === "single") await act(async () => container.querySelector<HTMLButtonElement>('[role="switch"]')!.click());
    else await click("Disable");
    await click("Update");
    expect(calls("update_resource").map(([, args]) => args?.fileName))
      .toEqual(mode === "single" ? ["alpha.jar.disabled"] : ["alpha.jar.disabled", "beta.jar"]);
  });

  it("blocks other actions while the first folder scan owns the workspace", async () => {
    let finish!: () => void;
    const scan = new Promise<void>((resolve) => { finish = resolve; });
    commandMock.mockImplementation(async () => { await scan; return []; });
    await render();
    const menu = await openMenu();
    expect(menu.filter((item) => ["Check for updates", "Update history", "Import resources"].includes(item.textContent!))
      .map((item) => item.disabled)).toEqual([true, true, true]);
    await act(async () => finish());
  });

  it("ignores a late history result while another instance is checking updates", async () => {
    let finishHistory!: () => void;
    let finishCheck!: () => void;
    const history = new Promise<void>((resolve) => { finishHistory = resolve; });
    const check = new Promise<void>((resolve) => { finishCheck = resolve; });
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_resource_update_history") { await history; return []; }
      if (name === "check_resource_updates") await check;
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    await render("en-US", "different");
    await choose("Check for updates");
    await act(async () => finishHistory());
    await act(async () => { drop.handle?.({ mods: ["a.jar"], zips: [], modpacks: [], skins: [], unsupported: 0 }); });
    expect(calls("import_local_resources")).toHaveLength(0);
    await act(async () => finishCheck());
  });

  it.each([false, true])("retries history after successful recovery even if the file scan also failed (%s)", async (failScan) => {
    const normal = commandMock.getMockImplementation()!;
    let recovered = false;
    let failHistory = true;
    let filesUnavailable = false;
    const entry = { updateId: "alpha", name: "Alpha", createdAt: "2026-10-01", projects: [] };
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_resource_update_history") {
        if (recovered && failHistory) throw { code: "resource.fileInvalid", params: { file: "history.jar" } };
        return [{ ...entry, canRecover: !recovered, status: recovered ? "rolledBack" : "recoveryRequired" }];
      }
      if (name === "recover_resource_update") {
        recovered = true;
        filesUnavailable = failScan;
        return { updateId: "alpha", status: "rolledBack", restoredFiles: 1 };
      }
      if (name === "list_local_resources" && filesUnavailable) throw { code: "resource.unavailable" };
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    await click("Recover interrupted change");
    expect(container.textContent).toContain("history.jar");
    expect(buttons().some((button) => button.textContent === "Recover interrupted change")).toBe(false);
    if (failScan) {
      expect(container.textContent).toContain("The resource directory cannot be read");
      filesUnavailable = false;
      await click("Retry");
      expect(container.textContent).not.toContain("The resource directory cannot be read");
      expect(container.textContent).toContain("history.jar");
    }
    failHistory = false;
    await click("Retry");
    expect(container.textContent).toContain("Rolled back");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(calls("recover_resource_update")).toHaveLength(1);
    expect(calls("list_local_resources")).toHaveLength(failScan ? 9 : 6);
    expect(calls("list_resource_update_history")).toHaveLength(failScan ? 12 : 9);
  });

  describe("Update all", () => {
    const row = (name: string) => ({
      fileName: `${name.toLowerCase()}.jar`, name, currentVersion: "1.0.0", newVersion: "1.1.0",
      projectId: name, newVersionId: `${name}-new`, enabled: true, source: "modrinth" as const,
    });

    async function updateAll(names: string[], update: (fileName: string) => void) {
      files = { mod: names.map((name) => file(name, "mod")), resourcepack: [], shader: [] };
      commandMock.mockImplementation(async (name, args) => {
        const resourceType = (args as { resourceType: string })?.resourceType;
        if (name === "list_local_resources") return files[resourceType] ?? [];
        if (name === "check_resource_updates") return { updates: resourceType === "mod" ? names.map(row) : [], curseforgeSkipped: false };
        if (name === "update_resource") update(String(args?.fileName));
        return null;
      });
      await render();
      const add = buttons().find((button) => button.textContent === "Add content")!;
      Object.defineProperty(add, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 120, 38) });
      await act(async () => add.click());
      const check = [...document.querySelectorAll<HTMLButtonElement>(".vx-content-menu [role=menuitem]")]
        .find((item) => item.textContent?.includes("Check for updates"))!;
      await act(async () => { check.click(); await Promise.resolve(); await Promise.resolve(); });
      await act(async () => {
        buttons().find((button) => button.textContent?.startsWith("Update all"))!.click();
        for (let i = 0; i < 20; i += 1) await Promise.resolve();
      });
    }
    const attempts = () => calls("update_resource").map(([, args]) => args?.fileName);
    const offered = () => [...container.querySelectorAll(".vx-content-updates .vx-content-row strong")].map((node) => node.textContent);

    it("shows the file, link and folder for a manual update dependency", async () => {
      await updateAll(["Alpha", "Beta"], (name) => {
        if (name === "alpha.jar") throw {
          code: "resource.dependencyManualDownload",
          params: { name: "Fixture", file: "fixture-1.0.jar", url: "https://example.org/fixture", folder: "mods" },
        };
      });
      const message = container.querySelector('[role="alert"]')?.textContent;
      for (const detail of ["Fixture", "fixture-1.0.jar", "https://example.org/fixture", "mods"]) {
        expect(message).toContain(detail);
      }
    });

    it("keeps an earlier failure on screen after a later file succeeds", async () => {
      await updateAll(["Alpha", "Beta"], (fileName) => {
        if (fileName === "alpha.jar") throw { code: "resource.unavailable", params: {} };
        files = { ...files, mod: [files.mod[0], file("Beta-new", "mod")] };
      });
      expect(attempts()).toEqual(["alpha.jar", "beta.jar"]);
      const alert = container.querySelector('[role="alert"]');
      expect(alert?.textContent).toContain("1 of 2 done. Left as they were: Alpha.");
      expect(offered()).toEqual(["Alpha"]);
    });

    it("keeps the failed update visible when the subsequent scan fails too", async () => {
      await updateAll(["Alpha", "Beta"], (name) => {
        if (name === "alpha.jar") throw { code: "resource.fileInvalid", params: { file: name } };
        commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
      });
      expect(container.textContent).toContain("1 of 2 done. Left as they were: Alpha.");
      expect(container.textContent).toContain("alpha.jar is not a valid JAR");
      expect(container.textContent).toContain("The resource directory cannot be read");
      expect(offered()).toEqual(["Alpha"]);
      await click("Refresh");
      expect(calls("list_local_resources")).toHaveLength(9);
      expect(attempts()).toEqual(["alpha.jar", "beta.jar"]);
    });

    it("does not report a file that another update already replaced", async () => {
      await updateAll(["Library", "Addon"], (fileName) => {
        if (fileName === "library.jar") files = { ...files, mod: [file("Library-new", "mod"), file("Addon-new", "mod")] };
        else throw { code: "resource.unavailable", params: {} };
      });
      expect(container.querySelector('[role="alert"]')).toBeNull();
      expect(offered()).toEqual([]);
    });

    it("stops when nothing works and every file fails alike", async () => {
      await updateAll(["A", "B", "C", "D", "E", "F"], () => { throw { code: "resource.unavailable", params: {} }; });
      expect(attempts()).toEqual(["a.jar", "b.jar"]);
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("0 of 6 done. Left as they were: A, B, C, D +2.");
    });
  });

  describe("importing local files", () => {
    const imports = () => calls("import_local_resources").map(([, args]) => ({ resourceType: args?.resourceType, paths: args?.paths }));
    const dropped = (files: Partial<Record<"mods" | "zips" | "modpacks" | "skins", string[]>> & { unsupported?: number }) =>
      act(async () => {
        expect(drop.handle?.({ mods: [], zips: [], modpacks: [], skins: [], unsupported: 0, ...files })).toBe(true);
        for (let i = 0; i < 12; i += 1) await Promise.resolve();
      });

    it("sends a mixed drop through in one go and counts what it left out", async () => {
      await render();
      await dropped({ mods: ["C:\\in\\a.jar"], zips: ["C:\\in\\b.zip"], modpacks: ["C:\\in\\c.mrpack"], unsupported: 1 });
      expect(imports()).toEqual([{ resourceType: "auto", paths: ["C:\\in\\a.jar", "C:\\in\\b.zip"] }]);
      expect(container.querySelector(".vx-notice--success")?.textContent).toBe("Resources imported. Files of other types left out: 2.");
    });

    it("keeps a mixed selection in one import with the shown category", async () => {
      await render();
      await act(async () => buttons().find((button) => button.textContent === "Shaders (0)")!.click());
      await dropped({ mods: ["C:\\in\\a.jar"], zips: ["C:\\in\\b.zip"] });
      expect(imports()).toEqual([
        { resourceType: "shader", paths: ["C:\\in\\a.jar", "C:\\in\\b.zip"] },
      ]);
    });

    it("does not start beside another change and says so", async () => {
      const normal = commandMock.getMockImplementation()!;
      let finish = () => {};
      commandMock.mockImplementation((name, args) => name === "import_local_resources"
        ? new Promise((resolve) => { finish = () => resolve([]); }) as never : normal(name, args));
      await render();
      await dropped({ mods: ["C:\\in\\a.jar"] });
      await dropped({ mods: ["C:\\in\\b.jar"] });
      expect(imports()).toHaveLength(1);
      expect(notify).toHaveBeenCalledWith(expect.objectContaining({ message: expect.stringContaining("still running") }));
      await act(async () => finish());
    });

    it("rereads the list and names the entire failed selection", async () => {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "import_local_resources") throw { code: "resource.unavailable", params: {} };
        return normal(name, args);
      });
      await render();
      await act(async () => buttons().find((button) => button.textContent === "Mods (1)")!.click());
      await dropped({ mods: ["C:\\in\\a.jar"], zips: ["C:\\in\\b.zip"] });
      expect(imports()).toHaveLength(1);
      expect(calls("list_local_resources")).toHaveLength(6);
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("0 of 2 done. Left as they were: a.jar, b.zip.");
    });

    it("rereads and names files copied before a single import group failed", async () => {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "import_local_resources") {
          files.mod = [...files.mod, file("Copied", "mod")];
          throw { code: "resource.fileInvalid", params: { file: "later.jar", imported: ["copied.jar"] } };
        }
        return normal(name, args);
      });
      await render();
      await dropped({ mods: ["C:\\in\\copied.jar", "C:\\in\\later.jar"] });
      expect(calls("list_local_resources")).toHaveLength(6);
      expect(container.querySelector(".vx-content-table")?.textContent).toContain("copied.jar");
      const alert = container.querySelector('[role="alert"]')!;
      expect(alert.textContent).not.toContain("Nothing was imported");
      expect(alert.textContent).toContain("copied.jar");
      expect(alert.textContent).toContain("1 of 2 done. Left as they were: later.jar.");
    });

    it("keeps the offending file in a localized import error", async () => {
      await render();
      commandMock.mockRejectedValueOnce({ code: "resource.fileInvalid", params: { file: "Broken.jar" } });
      await dropped({ mods: ["C:\\in\\Broken.jar"] });
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("Broken.jar is not a valid JAR");
    });

    it("offers a fresh file selection after an import failed, even after changing views", async () => {
      await render();
      commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
      await dropped({ mods: ["C:\\in\\lost.jar"] });
      await choose("Updates");
      const action = container.querySelector<HTMLButtonElement>('[role="alert"] button')!;
      expect(action.textContent).toBe("Import resources");
      await act(async () => action.click());
      expect(calls("choose_launcher_path").at(-1)?.[1]).toMatchObject({ purpose: "localResources" });
      expect(calls("check_resource_updates")).toHaveLength(0);
    });

    it("leaves a drop without resources to the rest of the app", async () => {
      await render();
      expect(drop.handle?.({ mods: [], zips: [], modpacks: ["C:\\in\\c.mrpack"], skins: [], unsupported: 0 })).toBe(false);
      expect(imports()).toEqual([]);
    });
  });

  it("closes the Add content menu when Tab leaves it", async () => {
    await render();
    const trigger = [...container.querySelectorAll<HTMLButtonElement>("button[aria-haspopup=menu]")]
      .find((button) => button.textContent === "Add content")!;
    Object.defineProperty(trigger, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 120, 38) });
    await act(async () => { trigger.focus(); trigger.click(); });
    const item = document.querySelector<HTMLElement>('.vx-content-menu [role="menuitem"]')!;
    expect(document.activeElement).toBe(item);
    await act(async () => item.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).not.toBe(trigger);
    expect(trigger.compareDocumentPosition(document.activeElement!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("opens the folder through the launcher, which reports a failure", async () => {
    commandMock.mockImplementation(async (name, args) => {
      if (name === "open_folder") throw { code: "storage.folderUnavailable", params: {} };
      return name === "list_local_resources" ? files[(args as { resourceType: string }).resourceType] ?? [] : null;
    });
    launcher.run.mockClear();
    await render();
    const more = container.querySelector<HTMLButtonElement>(".vx-content-more")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 38, 38) });
    await act(async () => more.click());
    const open = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent === "Open folder")!;
    await act(async () => open.click());
    expect(launcher.run).toHaveBeenCalledWith("folder.open", expect.any(Function));
    expect(commandMock).toHaveBeenCalledWith("open_folder", { kind: "instance", instanceId: "fixture" });
  });

  it("shows a panel empty state when the folders are empty", async () => {
    files = { mod: [], resourcepack: [], shader: [] };
    await render();
    expect(container.querySelector(".vx-empty--panel h2")?.textContent).toBe("No resources in this category");
    expect(container.querySelector(".vx-empty--panel")).not.toBeNull();
  });
});
