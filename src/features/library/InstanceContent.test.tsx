// @vitest-environment jsdom
import { act, createElement, StrictMode, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createLauncherI18n } from "../../i18n";
import { command } from "../../lib/launcher";
import type { LocalResource } from "./types";
import { InstanceContent } from "./InstanceContent";
import { clearUpdateCheckCache, UPDATE_CHECK_TTL_MS, useResourceManager } from "./useInstanceContent";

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
  running: [] as import("../../lib/launcher").RunningGame[],
  run: vi.fn(async (_key: string, action: () => Promise<unknown>) => action().catch(() => undefined)),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => ({ running: launcher.running, run: launcher.run }) }));
const appearance = vi.hoisted(() => ({
  effects: "lite" as "full" | "lite", reducedMotion: true, reducedTransparency: false, highContrast: false,
}));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));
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

async function render(language: "en-US" | "zh-CN" = "en-US", instanceId = "fixture", loader = "fabric", directoryRevision = 0) {
  const i18n = createLauncherI18n(language, language);
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n },
      createElement(InstanceContent, { versionId: "1.21.1", instanceId, loader, directoryRevision })));
    for (let i = 0; i < 24; i += 1) await Promise.resolve();
  });
  await act(async () => { for (let i = 0; i < 12; i += 1) await Promise.resolve(); });
}

const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];
const calls = (name: string) => commandMock.mock.calls.filter(([command]) => command === name);

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  clearUpdateCheckCache();
  appearance.effects = "lite";
  appearance.reducedMotion = true;
  appearance.reducedTransparency = false;
  appearance.highContrast = false;
  launcher.running = [];
  Object.defineProperty(navigator, "onLine", { configurable: true, value: true });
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
    if (name === "update_resources") return { failed: [] };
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
  it("looks up selected Aurora updates by the workspace key", () => {
    const source = readFileSync(join(process.cwd(), "src/features/library/InstanceContent.tsx"), "utf8");
    expect(source.includes("selectedKeys.has(workspaceFileKey(update))")).toBe(true);
  });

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

  async function deleteFromMenu(name: string) {
    const more = container.querySelector<HTMLButtonElement>(`.vx-content-more[aria-label*="${name}"]`)!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 38, 38) });
    await act(async () => more.click());
    const remove = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent === "Delete")!;
    await act(async () => { remove.click(); for (let i = 0; i < 12; i += 1) await Promise.resolve(); });
  }
  const row = (name: string) => [...container.querySelectorAll<HTMLElement>(".vx-resource-file-row")]
    .find((item) => item.textContent?.includes(name));

  it("says on the row that the file is being deleted, and takes it back when that fails", async () => {
    let settle!: { resolve: (value: unknown) => void; reject: (reason: unknown) => void };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "delete_local_resources"
      ? new Promise((resolve, reject) => { settle = { resolve, reject }; }) : normal(name, args));
    await render();
    await deleteFromMenu("Gamma");
    expect(row("Gamma")!.dataset.pending).toBe("");
    expect(row("Gamma")!.getAttribute("aria-busy")).toBe("true");
    expect(row("Gamma")!.textContent).toContain("Deleting");
    expect(row("Alpha")!.dataset.pending).toBeUndefined();
    expect(row("Alpha")!.textContent).not.toContain("Deleting");
    await act(async () => { settle.reject({ code: "resource.unavailable" }); for (let i = 0; i < 24; i += 1) await Promise.resolve(); });
    expect(row("Gamma")!.dataset.pending).toBeUndefined();
    expect(row("Gamma")!.textContent).not.toContain("Deleting");
  });

  it("reports a deletion beside the list, so that the rows closing up are not pushed away", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "delete_local_resources" ? { deleted: ["gamma.jar"] } : normal(name, args));
    notify.mockClear();
    await render();
    await deleteFromMenu("Gamma");
    expect(notify.mock.calls.map(([toast]) => [toast.kind, toast.message])).toEqual([["success", "1 resource permanently deleted from disk."]]);
    expect(container.textContent).not.toContain("permanently deleted");
  });

  it("keeps a deleted row in its place, as it was, until it has gone", async () => {
    appearance.effects = "full";
    appearance.reducedMotion = false;
    const animations: Array<{ cancel: () => void }> = [];
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
    vi.stubGlobal("cancelAnimationFrame", () => {});
    HTMLElement.prototype.animate = function animate() {
      const animation = { cancel: vi.fn(), finished: Promise.resolve(), addEventListener: vi.fn() };
      animations.push(animation);
      return animation as unknown as Animation;
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(new Proxy({}, {
      get: (_, key) => key === "getImageData" ? () => ({ width: 1, height: 1, data: new Uint8ClampedArray(4) }) : () => {},
      set: () => true,
    }) as unknown as CanvasRenderingContext2D);
    try {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name !== "delete_local_resources") return normal(name, args);
        files.mod = [];
        return { deleted: ["alpha.jar"] };
      });
      await render();
      await act(async () => container.querySelector<HTMLInputElement>('input[aria-label*="Alpha"]')!.click());
      const order = () => [...container.querySelectorAll<HTMLElement>(".vx-resource-file-row strong")].map((item) => item.textContent);
      const before = order();
      await deleteFromMenu("Alpha");
      expect(order()).toEqual(before);
      const leaving = row("Alpha")!;
      expect(leaving.dataset.leaving).toBe("");
      expect(leaving.hasAttribute("inert")).toBe(true);
      expect(leaving.getAttribute("aria-hidden")).toBe("true");
      expect(leaving.querySelector<HTMLInputElement>("input")!.checked).toBe(true);
      // Everything that counts files already goes by what is left.
      expect(container.textContent).toContain("All (2)");
      expect(container.querySelector(".vx-tray, .vx-fluid-tray")).toBeNull();
      // Run the frames a second on.
      await act(async () => {
        const start = performance.now();
        for (let at = 0; at < 1500; at += 100) for (const frame of frames.splice(0)) frame(start + at);
      });
      expect(row("Alpha")).toBeUndefined();
      expect(order()).toEqual(before.slice(1));
    } finally {
      vi.unstubAllGlobals();
      Reflect.deleteProperty(HTMLElement.prototype, "animate");
    }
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
    const pendingChecks: Array<(value: unknown) => void> = [];
    const base = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "check_resource_updates"
      ? new Promise((resolve) => { pendingChecks.push(resolve); })
      : base(name, args));
    await render();
    expect(pendingChecks).toHaveLength(3);
    const automatic = buttons().find((button) => button.textContent === "Check for updates")!;
    expect(automatic.disabled).toBe(true);
    expect(automatic.getAttribute("aria-busy")).toBe("true");
    expect(container.querySelector(".vx-content > [role=status]")?.textContent).toBe("Checking for updates…");
    await act(async () => {
      for (const resolve of pendingChecks.splice(0)) resolve({ updates: [], curseforgeSkipped: false });
      for (let i = 0; i < 12; i += 1) await Promise.resolve();
    });
    expect(buttons().some((button) => button.textContent === "No updates, check again")).toBe(true);
    const check = (await openMenu()).find((item) => item.textContent?.includes("Check for updates"))!;
    await act(async () => check.click());
    expect(container.querySelector(".vx-content-updates [role=status]")?.textContent).toBe("Checking for updates…");
    expect(container.querySelector(".vx-content-skeleton__text")?.textContent).toBe("Checking for updates…");
    await act(async () => {
      for (const resolve of pendingChecks.splice(0)) resolve({ updates: [], curseforgeSkipped: false });
      for (let i = 0; i < 12; i += 1) await Promise.resolve();
    });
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

  it("puts one search, the type control, the update check and Add content in one toolbar", async () => {
    await render();
    const toolbar = container.querySelector<HTMLElement>(".vx-content-toolbar")!;
    expect(toolbar.querySelector(".vx-search-field")).not.toBeNull();
    expect(toolbar.querySelector('[role="group"][aria-label="Resource type"]')).not.toBeNull();
    expect(buttons().some((button) => button.textContent === "No updates, check again")).toBe(true);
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
    const automaticCalls = calls("check_resource_updates").length;
    expect(automaticCalls).toBe(3);
    const add = buttons().find((button) => button.textContent === "Add content")!;
    Object.defineProperty(add, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(120, 120, 120, 38) });
    await act(async () => add.click());
    const check = [...document.querySelectorAll<HTMLButtonElement>(".vx-content-menu [role=menuitem]")]
      .find((item) => item.textContent?.includes("Check for updates"))!;
    await act(async () => { check.click(); await Promise.resolve(); await Promise.resolve(); });
    expect(calls("check_resource_updates").length).toBe(automaticCalls + 3);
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
    const trayUpdate = [...container.querySelectorAll<HTMLButtonElement>(".vx-resource-batch button")]
      .find((button) => button.textContent === "Update")!;
    await act(async () => trayUpdate.click());
    if (mode === "single") expect(calls("update_resource")[0][1]?.fileName).toBe("alpha.jar.disabled");
    else expect(calls("update_resources")[0][1]?.updates).toMatchObject([
      { fileName: "alpha.jar.disabled" }, { fileName: "beta.jar" },
    ]);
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
      if (name === "check_resource_updates") {
        if ((args as { instanceId?: string })?.instanceId !== "fixture") await check;
        return { updates: [], curseforgeSkipped: false };
      }
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    await render("en-US", "different");
    await act(async () => finishHistory());
    await act(async () => { drop.handle?.({ mods: ["a.jar"], zips: [], modpacks: [], skins: [], unsupported: 0 }); });
    // A read-only check no longer holds the write lock, so the import can start.
    expect(calls("import_local_resources")).toHaveLength(1);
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

  describe("Clearing the update history", () => {
    const entry = (name: string, more: object) => ({
      updateId: name, name, createdAt: "2026-10-01", projects: [], status: "committed", canRecover: false, ...more,
    });
    let history: Record<string, unknown[]>;
    beforeEach(() => {
      history = {
        mod: [entry("Alpha", { sizeBytes: 3 * 1024 * 1024 }), entry("Stopped", { sizeBytes: 9 * 1024 * 1024, status: "recoveryRequired", canRecover: true })],
        resourcepack: [entry("Beta", { sizeBytes: 1024 * 1024, status: "rolledBack" })],
        shader: [],
      };
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        const kind = String((args as { resourceType?: string })?.resourceType);
        if (name === "list_resource_update_history") return history[kind];
        if (name === "clear_resource_update_history") {
          const ended = (history[kind] as { canRecover: boolean; sizeBytes: number }[]).filter((item) => !item.canRecover);
          history[kind] = history[kind].filter((item) => !ended.includes(item as never));
          return { removed: ended.length, freedBytes: ended.reduce((sum, item) => sum + item.sizeBytes, 0) };
        }
        return normal(name, args);
      });
    });
    const clear = () => buttons().find((button) => button.textContent === "Clear history");

    it("says what the finished updates take, asks first, and keeps an interrupted one", async () => {
      await render();
      await choose("Update history");
      expect(container.textContent).toContain("4 MiB used by finished updates");
      expect([...container.querySelectorAll(".vx-resource-row")].map((row) => row.textContent!.includes("MiB"))).toEqual([true, true, true]);
      confirm.mockResolvedValueOnce(false);
      await click("Clear history");
      expect(confirm).toHaveBeenLastCalledWith(expect.stringContaining("4 MiB"), { tone: "danger" });
      expect(calls("clear_resource_update_history")).toHaveLength(0);
      await click("Clear history");
      expect(calls("clear_resource_update_history").map(([, args]) => args)).toEqual(["mod", "resourcepack", "shader"]
        .map((resourceType) => ({ versionId: "1.21.1", instanceId: "fixture", resourceType })));
      expect(container.textContent).toContain("Update history cleared. 4 MiB freed.");
      expect([...container.querySelectorAll(".vx-resource-row strong")].map((name) => name.textContent)).toEqual(["Stopped"]);
      expect(clear()).toBeUndefined();
    });

    it("shows what is left after one folder could not be cleared", async () => {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "clear_resource_update_history" && args?.resourceType === "resourcepack") throw { code: "app.expected", detail: "in use" };
        return normal(name, args);
      });
      await render();
      await choose("Update history");
      await click("Clear history");
      expect(container.querySelector('[role="alert"]')).not.toBeNull();
      expect(container.textContent).not.toContain("Update history cleared");
      expect([...container.querySelectorAll(".vx-resource-row strong")].map((name) => name.textContent)).toEqual(["Stopped", "Beta"]);
      expect(clear()?.disabled).toBe(false);
    });

    it("offers nothing to clear without a finished update", async () => {
      history = { mod: [history.mod[1]], resourcepack: [], shader: [] };
      await render();
      await choose("Update history");
      expect(clear()).toBeUndefined();
      expect(container.textContent).not.toContain("used by finished updates");
    });
  });

  it("sends the Aurora selection to one update command", async () => {
    files.resourcepack = [file("Aurora", "resourcepack")];
    offerUpdates();
    await render();
    await choose("Check for updates");
    await click("Update all (2)");
    expect(calls("update_resources")).toHaveLength(1);
    expect(calls("update_resources")[0][1]?.updates).toMatchObject([
      { resourceType: "mod", fileName: "alpha.jar" },
      { resourceType: "resourcepack", fileName: "aurora.jar" },
    ]);
    expect(calls("update_resource")).toHaveLength(0);
  });

  it("lists a damaged Aurora record alongside readable history without offering to clear it", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_resource_update_history") return args?.resourceType === "mod" ? [{
        updateId: "batch/aurora", createdAt: "", name: "Aurora", status: "unreadable", projects: [], canRecover: false,
      }] : [];
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    expect(container.textContent).toContain("update record in Aurora could not be read");
    expect(container.textContent).not.toContain("Clear history");
    expect(container.textContent).not.toContain("Roll back");
  });

  it("shows Aurora as applied and retries only launch cleanup", async () => {
    files.resourcepack = [file("Aurora", "resourcepack")];
    offerUpdates();
    const normal = commandMock.getMockImplementation()!;
    const batch = {
      updateId: "batch/aurora", createdAt: "2026-12-20T00:00:00Z", name: "Aurora", status: "committed",
      items: [{ name: "Aurora", fileName: "mods/aurora.jar" }], projects: [], canRecover: true,
    };
    commandMock.mockImplementation(async (name, args) => {
      if (name === "update_resources") return { failed: [], cleanupPending: true };
      if (name === "list_resource_update_history") return args?.resourceType === "mod" ? [batch] : [];
      if (name === "recover_resource_update") {
        batch.canRecover = false;
        return { status: "committed" };
      }
      return normal(name, args);
    });
    await render();
    await choose("Check for updates");
    await click("Update all (2)");
    expect(container.textContent).toContain("Updates applied");
    await choose("Update history");
    await click("Retry cleanup");
    expect(calls("recover_resource_update")).toHaveLength(1);
    expect(calls("update_resources")).toHaveLength(1);
    expect(calls("rollback_resource_update")).toHaveLength(0);
    expect(buttons().some(button => button.textContent === "Roll back")).toBe(true);
  });

  it("shows one Aurora history row with the items and separate rollback on demand", async () => {
    const batch = {
      updateId: "batch/aurora", createdAt: "2026-12-20T00:00:00Z", name: "Aurora", status: "committed",
      items: [{ name: "Aurora", fileName: "mods/aurora.jar" }, { name: "Night", fileName: "shaderpacks/night.zip" }],
      projects: [], canRecover: false, sizeBytes: 4096,
    };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_resource_update_history") return args?.resourceType === "mod" ? [batch] : [];
      if (name === "rollback_resource_update") return { updateId: batch.updateId, status: "committed" };
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    expect(container.querySelectorAll(".vx-content-history [role=row]")).toHaveLength(1);
    expect(container.textContent).toContain("2 items");
    expect(container.textContent).not.toContain("Night");
    await click("Show items");
    expect(container.textContent).toContain("Aurora");
    expect(container.textContent).toContain("Night");
    const undo = buttons().filter((button) => button.textContent === "Roll back");
    expect(undo.length).toBeGreaterThanOrEqual(2);
    await act(async () => undo.at(-1)!.click());
    expect(calls("rollback_resource_update")[0][1]).toMatchObject({ updateId: batch.updateId, itemIndex: 1 });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("Night"), { tone: "danger" });
  });

  it("keeps the whole Aurora batch available when an item shares files", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_resource_update_history") return args?.resourceType === "mod" ? [{
        updateId: "batch/aurora", createdAt: "2026-12-20T00:00:00Z", name: "Aurora", status: "committed",
        items: [
          { name: "Aurora", fileName: "mods/aurora.jar", shared: true },
          { name: "Sky", fileName: "mods/sky.jar", undone: true },
          { name: "Night", fileName: "mods/night.jar" },
        ],
        projects: [], canRecover: false, sizeBytes: 4096,
      }] : [];
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    await click("Show items");
    expect(container.textContent).toContain("Roll back together");
    expect(container.textContent).toContain("Rolled back");
    expect(buttons().filter((button) => button.textContent === "Roll back")).toHaveLength(2);
    expect(container.querySelector('button[aria-label*="Night"]')).not.toBeNull();
    await click("Hide items");
    expect(buttons().filter((button) => button.textContent === "Roll back")).toHaveLength(1);
  });

  it("names all Aurora rollback conflicts and keeps the batch available", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_resource_update_history") return args?.resourceType === "mod" ? [{
        updateId: "batch/aurora", createdAt: "2026-12-20T00:00:00Z", name: "Aurora", status: "committed",
        items: [{ name: "Aurora", fileName: "mods/aurora.jar" }, { name: "Night", fileName: "shaderpacks/night.zip" }],
        projects: [], canRecover: false, sizeBytes: 4096,
      }] : [];
      if (name === "rollback_resource_update") throw {
        code: "resource.batchConflict", params: { names: "Aurora, Night, mods/aurora.jar, shaderpacks/night.zip" },
      };
      return normal(name, args);
    });
    await render();
    await choose("Update history");
    await click("Roll back");
    expect(calls("rollback_resource_update")[0][1]).toEqual({
      resourceType: "mod", versionId: "1.21.1", instanceId: "fixture", updateId: "batch/aurora",
    });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("2 items"), { tone: "danger" });
    const error = container.querySelector('[role="alert"]')?.textContent;
    expect(error).toContain("Aurora, Night");
    expect(error).toContain("shaderpacks/night.zip");
    expect(buttons().find((button) => button.textContent === "Roll back")?.disabled).toBe(false);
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
        if (name === "update_resources") {
          const failed: number[] = [];
          let failure: unknown;
          for (const [index, row] of (args?.updates as { fileName: string }[]).entries()) {
            try { update(row.fileName); } catch (cause) { failure ??= cause; failed.push(index); }
          }
          return { failed, failure };
        }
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
    const attempts = () => calls("update_resources").flatMap(([, args]) =>
      (args?.updates as { fileName: string }[]).map((row) => row.fileName));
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
      expect(alert?.textContent).toContain("1 of 2 done. Alpha failed.");
      expect(offered()).toEqual(["Alpha"]);
    });

    it("keeps the failed update visible when the subsequent scan fails too", async () => {
      await updateAll(["Alpha", "Beta"], (name) => {
        if (name === "alpha.jar") throw { code: "resource.fileInvalid", params: { file: name } };
        commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
      });
      expect(container.textContent).toContain("1 of 2 done. Alpha failed.");
      expect(container.textContent).toContain("alpha.jar is not a valid JAR");
      expect(container.textContent).toContain("The resource directory cannot be read");
      expect(offered()).toEqual(["Alpha"]);
      await click("Refresh");
      expect(calls("list_local_resources")).toHaveLength(9);
      expect(attempts()).toEqual(["alpha.jar", "beta.jar"]);
    });

    it("reports an unverified Aurora version even when its original filename disappears", async () => {
      await updateAll(["Library", "Addon"], (fileName) => {
        if (fileName === "library.jar") files = { ...files, mod: [file("Library-new", "mod"), file("Addon-new", "mod")] };
        else throw { code: "resource.unavailable", params: {} };
      });
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("1 of 2 done. Addon failed.");
      expect(offered()).toEqual([]);
    });

    it("summarizes all the files a failed Aurora batch left unchanged", async () => {
      await updateAll(["A", "B", "C", "D", "E", "F"], () => { throw { code: "resource.unavailable", params: {} }; });
      expect(calls("update_resources")).toHaveLength(1);
      expect(attempts()).toHaveLength(6);
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("0 of 6 done. A, B, C, D +2 failed.");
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

    it("keeps the empty panel in place while importing the first Aurora mod", async () => {
      files = { mod: [], resourcepack: [], shader: [] };
      await render();
      const panel = container.querySelector(".vx-content-empty");
      expect(panel).not.toBeNull();
      let finish = () => {};
      commandMock.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve([]); }) as never);
      await dropped({ mods: ["Aurora.jar"] });
      expect(imports()).toHaveLength(1);
      expect(container.querySelector(".vx-content-empty")).toBe(panel);
      await act(async () => finish());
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

    it("names uncertain Aurora files without counting them as completed", async () => {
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
      expect(alert.textContent).toContain("Check copied.jar before trying again.");
      expect(alert.textContent).not.toContain("of 2 done");
    });

    it("keeps the offending file in a localized import error", async () => {
      await render();
      commandMock.mockRejectedValueOnce({ code: "resource.fileInvalid", params: { file: "Broken.jar" } });
      await dropped({ mods: ["C:\\in\\Broken.jar"] });
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("Broken.jar is not a valid JAR");
    });

    it("offers a fresh file selection after an import failed, even after changing views", async () => {
      await render();
      const automaticChecks = calls("check_resource_updates").length;
      commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
      await dropped({ mods: ["C:\\in\\lost.jar"] });
      await choose("Updates");
      const action = container.querySelector<HTMLButtonElement>('[role="alert"] button')!;
      expect(action.textContent).toBe("Import resources");
      await act(async () => action.click());
      expect(calls("choose_launcher_path").at(-1)?.[1]).toMatchObject({ purpose: "localResources" });
      expect(calls("check_resource_updates")).toHaveLength(automaticChecks);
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

  describe("content update check", () => {
    const updateRow = {
      fileName: "alpha.jar", name: "Alpha", currentVersion: "1.0.0", newVersion: "1.1.0",
      projectId: "alpha-project", newVersionId: "alpha-next", enabled: true, source: "modrinth" as const,
    };
    const serve = (updates: Partial<Record<"mod" | "resourcepack" | "shader", typeof updateRow[]>> = {}) =>
      commandMock.mockImplementation(async (name, args) => {
        if (name === "list_local_resources") return files[(args as { resourceType: string }).resourceType] ?? [];
        if (name === "check_resource_updates") {
          return { updates: updates[(args as { resourceType: "mod" | "resourcepack" | "shader" }).resourceType] ?? [], curseforgeSkipped: false };
        }
        return null;
      });
    const remount = async (options: { loader?: string; directoryRevision?: number } = {}) => {
      await act(async () => root.unmount());
      root = createRoot(container);
      await render("en-US", "fixture", options.loader ?? "fabric", options.directoryRevision ?? 0);
    };
    const flush = async (work: () => void = () => {}) => act(async () => {
      work();
      for (let i = 0; i < 24; i += 1) await Promise.resolve();
    });

    it("keeps cached updates hidden when the folder cannot be read", async () => {
      serve({ mod: [updateRow] });
      await render();
      expect(buttons().some((button) => button.textContent === "Update all (1)")).toBe(true);
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "list_local_resources") throw { code: "resource.unavailable" };
        return normal(name, args);
      });
      await remount();
      expect(buttons().some((button) => button.textContent?.startsWith("Update all"))).toBe(false);
    });

    it("offers a working check before any result and skips the automatic check while offline", async () => {
      Object.defineProperty(navigator, "onLine", { configurable: true, value: false });
      serve({ mod: [updateRow] });
      await render();
      expect(calls("check_resource_updates")).toHaveLength(0);
      const check = buttons().find((button) => button.textContent === "Check for updates")!;
      expect(check).toBeDefined();
      expect(check.disabled).toBe(false);
      expect(check.getAttribute("aria-busy")).toBeNull();
      await flush(() => check.click());
      expect(calls("check_resource_updates")).toHaveLength(3);
      expect(buttons().find((button) => button.textContent?.startsWith("Update all"))?.textContent).toBe("Update all (1)");
    });

    it("shows the update count and a per-row update affordance after a check", async () => {
      serve({ mod: [updateRow] });
      await render();
      const updateAll = buttons().find((button) => button.textContent === "Update all (1)")!;
      expect(updateAll).toBeDefined();
      expect(updateAll.disabled).toBe(false);
      const row = [...container.querySelectorAll<HTMLElement>(".vx-content-row")]
        .find((item) => item.textContent?.includes("Alpha"))!;
      expect(row.textContent).toContain("Modrinth");
      expect(row.textContent).toContain("1.0.0 → 1.1.0");
      const rowUpdate = [...row.querySelectorAll<HTMLButtonElement>("button")]
        .find((button) => button.textContent === "Update")!;
      await flush(() => rowUpdate.click());
      expect(calls("update_resource")[0]?.[1]).toMatchObject({
        fileName: "alpha.jar", newVersionId: "alpha-next", source: "modrinth", resourceType: "mod",
      });
    });

    it("says there is nothing to update and checks again from the button", async () => {
      serve();
      await render();
      expect(calls("check_resource_updates")).toHaveLength(3);
      const again = buttons().find((button) => button.textContent === "No updates, check again")!;
      expect(again).toBeDefined();
      expect(again.disabled).toBe(false);
      await flush(() => again.click());
      expect(calls("check_resource_updates")).toHaveLength(6);
      expect(buttons().some((button) => button.textContent === "No updates, check again")).toBe(true);
      expect(container.querySelector('[role="alert"]')).toBeNull();
    });

    it("offers a retry after a failed check and recovers when retried", async () => {
      let failNext = true;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "list_local_resources") return files[(args as { resourceType: string }).resourceType] ?? [];
        if (name === "check_resource_updates") {
          if ((args as { resourceType: string }).resourceType === "mod" && failNext) {
            failNext = false;
            throw { code: "resource.unavailable" };
          }
          return { updates: [], curseforgeSkipped: false };
        }
        return null;
      });
      await render();
      expect(calls("check_resource_updates")).toHaveLength(3);
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("The resource directory cannot be read");
      const retry = buttons().find((button) => button.textContent === "Retry check")!;
      expect(retry).toBeDefined();
      expect(retry.disabled).toBe(false);
      expect(container.querySelector('[role="alert"] button')?.textContent).toBe("Retry");
      await flush(() => retry.click());
      expect(calls("check_resource_updates")).toHaveLength(6);
      expect(container.querySelector('[role="alert"]')).toBeNull();
      expect(buttons().some((button) => button.textContent === "No updates, check again")).toBe(true);
    });

    it("checks once per opening, ignores filters and re-renders, and reuses a fresh result", async () => {
      let now = 1_700_000_000_000;
      vi.spyOn(Date, "now").mockImplementation(() => now);
      serve({ mod: [updateRow] });
      await render();
      expect(calls("check_resource_updates")).toHaveLength(3);
      expect(buttons().some((button) => button.textContent === "Update all (1)")).toBe(true);

      const mods = buttons().find((button) => button.textContent === "Mods (1)")!;
      await act(async () => { mods.click(); await Promise.resolve(); });
      const search = container.querySelector<HTMLInputElement>(".vx-resource-search input")!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, "alpha");
        search.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const checkbox = container.querySelector<HTMLInputElement>('.vx-content-row input[type="checkbox"]')!;
      await act(async () => checkbox.click());
      expect(calls("check_resource_updates")).toHaveLength(3);

      now += 60_000;
      await remount();
      expect(calls("check_resource_updates")).toHaveLength(3);
      expect(buttons().some((button) => button.textContent === "Update all (1)")).toBe(true);

      now += UPDATE_CHECK_TTL_MS;
      await remount();
      expect(calls("check_resource_updates")).toHaveLength(6);
      expect(buttons().some((button) => button.textContent === "Update all (1)")).toBe(true);
    });

    it("does not auto-check while that instance's game runs, but checks for another instance", async () => {
      launcher.running = [{ gameId: "game-1", pid: 42, versionId: "1.21.1", instanceId: "fixture" }];
      serve();
      await render();
      expect(calls("check_resource_updates")).toHaveLength(0);
      expect(buttons().find((button) => button.textContent === "Check for updates")?.disabled).toBe(false);

      launcher.running = [{ gameId: "game-2", pid: 43, versionId: "1.21.1", instanceId: "other" }];
      await remount();
      expect(calls("check_resource_updates")).toHaveLength(3);
    });

    it("checks once on open under StrictMode", async () => {
      serve();
      const i18n = createLauncherI18n("en-US", "en-US");
      await i18n.initPromise;
      await act(async () => {
        root.render(createElement(StrictMode, null,
          createElement(I18nextProvider, { i18n },
            createElement(InstanceContent, { versionId: "1.21.1", instanceId: "fixture" }))));
        for (let i = 0; i < 60; i += 1) await Promise.resolve();
      });
      expect(calls("check_resource_updates")).toHaveLength(3);
    });
  });

  it("reuses vx-row-arrive on the rows group only, replays on filter switch, and skips search and selection", async () => {
    await render();
    const header = container.querySelector<HTMLElement>(".vx-content-table__head")!;
    const rowsGroup = () => container.querySelector<HTMLElement>(".vx-content-table__rows")!;
    expect(header.classList.contains("vx-row-arrive")).toBe(false);
    expect(container.querySelector(".vx-content-table")?.classList.contains("vx-arrive")).toBe(false);
    expect(rowsGroup().classList.contains("vx-row-arrive")).toBe(true);

    const firstRow = container.querySelector<HTMLElement>(".vx-content-row")!;
    const checkbox = firstRow.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    await act(async () => checkbox.click());
    expect(container.querySelector(".vx-content-row")).toBe(firstRow);

    const modsButton = buttons().find((button) => button.textContent === "Mods (1)")!;
    await act(async () => modsButton.click());
    expect(rowsGroup().classList.contains("vx-row-arrive")).toBe(true);
    expect(container.querySelector(".vx-content-row")).not.toBe(firstRow);

    const search = container.querySelector<HTMLInputElement>('.vx-search-field input')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, "Al");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(rowsGroup().classList.contains("vx-row-arrive")).toBe(false);

    const allButton = buttons().find((button) => button.textContent === "All (3)")!;
    await act(async () => allButton.click());
    expect(rowsGroup().classList.contains("vx-row-arrive")).toBe(true);
  });

  it("keeps the Content header and empty state when an empty filter is chosen and left (reduced motion)", async () => {
    await render();
    const button = (prefix: string) => buttons().find((item) => item.textContent?.startsWith(prefix))!;
    await act(async () => { button("Shaders (0)").click(); });
    expect(container.querySelector(".vx-content-table__head")).toBeNull();
    expect(container.querySelector(".vx-content-empty")).not.toBeNull();
    expect(container.querySelector(".vx-content-empty .vx-content-row--empty")).not.toBeNull();
    expect(container.querySelector(".vx-content-table")).toBeNull();

    await act(async () => { button("Mods (1)").click(); });
    expect(container.querySelector(".vx-content-table__head")).not.toBeNull();
    expect(container.querySelector(".vx-content-table--files .vx-content-table__rows > .vx-content-row")).not.toBeNull();
    expect(container.querySelector(".vx-content-empty")).toBeNull();
  });

  it("keeps the Content header and empty state when an empty filter is chosen and left (full motion)", async () => {
    appearance.effects = "full";
    appearance.reducedMotion = false;
    const original = Object.getOwnPropertyDescriptor(Element.prototype, "animate");
    Object.defineProperty(Element.prototype, "animate", { configurable: true, value: vi.fn(() => ({ cancel: vi.fn() })) });
    try {
      await render();
      const button = (prefix: string) => buttons().find((item) => item.textContent?.startsWith(prefix))!;
      const settle = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 110)); });
      await act(async () => { button("Shaders (0)").click(); });
      await settle();
      expect(container.querySelector(".vx-content-table__head")).toBeNull();
      expect(container.querySelector(".vx-content-empty .vx-content-row--empty")).not.toBeNull();
      expect(container.querySelector(".vx-content-table")).toBeNull();

      await act(async () => { button("Mods (1)").click(); });
      await settle();
      expect(container.querySelector(".vx-content-table__head")).not.toBeNull();
      expect(container.querySelector(".vx-content-table--files .vx-content-table__rows > .vx-content-row")).not.toBeNull();
      expect(container.querySelector(".vx-content-empty")).toBeNull();
    } finally {
      if (original) Object.defineProperty(Element.prototype, "animate", original);
      else Reflect.deleteProperty(Element.prototype, "animate");
    }
  });

  it("scopes the file-table subgrid so update and history rows keep their two columns", () => {
    expect(css).toMatch(/\.vx-content-table--files \{ grid-template-columns:/);
    expect(css).not.toMatch(/\.vx-content-table \.vx-content-row:not\(\.vx-content-row--empty\)/);
    expect(css).toMatch(/\.vx-content-table__rows > \.vx-content-row \{ grid-column: 1 \/ -1; \}/);
    expect(css).toMatch(/\.vx-content-table__rows > \.vx-content-row:not\(\.vx-content-row--empty\) \{ grid-template-columns: subgrid; \}/);
  });

  it.each([
    { name: "a skipped CurseForge check", result: { updates: [], curseforgeSkipped: true }, label: "Retry check",
      notice: "No CurseForge API key is set" },
    { name: "a partial check with Modrinth updates", result: {
      updates: [{ fileName: "alpha.jar", name: "Alpha", currentVersion: "1.0.0", newVersion: "1.1.0",
        projectId: "alpha-project", newVersionId: "alpha-next", enabled: true, source: "modrinth" }],
      curseforgeSkipped: false, curseforgeError: "fixture",
    }, label: "Update all (1)", notice: "CurseForge files could not be checked" },
  ])("shows $name while still in the Files view", async ({ result, label, notice }) => {
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_local_resources") return files[(args as { resourceType: string }).resourceType] ?? [];
      if (name === "check_resource_updates") return {
        ...result, updates: args?.resourceType === "mod" ? result.updates : [],
      };
      return null;
    });
    await render();
    expect(buttons().some((button) => button.textContent === label)).toBe(true);
    expect(buttons().some((button) => button.textContent === "No updates, check again")).toBe(false);
    expect(container.querySelector(".vx-content-check-notices .vx-curseforge-notice")?.textContent).toContain(notice);
    expect(container.querySelector(".vx-content-row--empty")).toBeNull();
  });

  it("checks again when the folder changes behind a fresh cached result", async () => {
    let checks = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_local_resources") return files[args!.resourceType as string] ?? [];
      if (name === "check_resource_updates") {
        checks += 1;
        return { updates: checks <= 3 && args?.resourceType === "mod" ? [{
          fileName: "alpha.jar", name: "Alpha", currentVersion: "1.0.0", newVersion: "1.1.0",
          projectId: "alpha-project", newVersionId: "alpha-next", enabled: true, source: "modrinth",
        }] : [], curseforgeSkipped: false };
      }
      return null;
    });
    await render();
    expect(calls("check_resource_updates")).toHaveLength(3);
    expect(buttons().some((button) => button.textContent === "Update all (1)")).toBe(true);

    files.mod = [{ ...files.mod[0], size: 4096, modifiedMs: 222, metadata: { ...files.mod[0].metadata!, version: "1.1.0" } }];
    await act(async () => root.unmount());
    root = createRoot(container);
    await render();
    expect(calls("check_resource_updates")).toHaveLength(6);
    expect(buttons().some((button) => button.textContent === "Update all (1)")).toBe(false);
    expect(container.textContent).not.toContain("1.0.0 → 1.1.0");
    expect(buttons().some((button) => button.textContent === "No updates, check again")).toBe(true);
  });

  it.each([
    { name: "the loader", options: { loader: "forge" } },
    { name: "the directory revision", options: { directoryRevision: 1 } },
  ])("does not reuse cached updates when $name changes", async ({ options }) => {
    let checks = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_local_resources") return files[args!.resourceType as string] ?? [];
      if (name === "check_resource_updates") {
        checks += 1;
        return { updates: args?.resourceType === "mod" ? [{
          fileName: "alpha.jar", name: "Alpha", currentVersion: "1.0.0", newVersion: "1.1.0",
          projectId: "alpha-project", newVersionId: "alpha-next", enabled: true, source: "modrinth",
        }] : [], curseforgeSkipped: false };
      }
      return null;
    });
    await render();
    expect(checks).toBe(3);
    await act(async () => root.unmount());
    root = createRoot(container);
    await render("en-US", "fixture", options.loader ?? "fabric", options.directoryRevision ?? 0);
    expect(checks).toBe(6);
  });

  it("cancels Aurora checks on instance change and unmount", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "check_resource_updates"
      ? new Promise(() => {}) : normal(name, args));
    await render("en-US", "Aurora");
    await render("en-US", "Aurora-2");
    expect(calls("cancel_resource_checks").map(([, args]) => args?.instanceId)).toEqual(["Aurora"]);
    await act(async () => root.render(null));
    expect(calls("cancel_resource_checks").map(([, args]) => args?.instanceId)).toEqual(["Aurora", "Aurora-2"]);
  });

  it("keeps row controls usable while the automatic update check is in flight", async () => {
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "check_resource_updates") {
        await pending;
        return { updates: [], curseforgeSkipped: false };
      }
      return normal(name, args);
    });
    await render();
    expect(calls("check_resource_updates")).toHaveLength(3);
    const toggle = container.querySelector<HTMLButtonElement>('[role="switch"]')!;
    const checkbox = container.querySelector<HTMLInputElement>('.vx-content-row input[type="checkbox"]')!;
    expect(toggle.disabled).toBe(false);
    expect(checkbox.disabled).toBe(false);

    await act(async () => {
      toggle.click();
      for (let i = 0; i < 24; i += 1) await Promise.resolve();
    });
    expect(calls("toggle_resource")).toHaveLength(1);
    expect(calls("cancel_resource_checks")).toHaveLength(1);
    await act(async () => {
      finish();
      for (let i = 0; i < 12; i += 1) await Promise.resolve();
    });
    // The superseded read-only result must not replace the state the write produced.
    expect(buttons().some((button) => button.textContent === "Check for updates")).toBe(true);
  });

  it("returns focus to the file list when a row update replaces the focused button", async () => {
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_local_resources") return files[args!.resourceType as string] ?? [];
      if (name === "check_resource_updates") return {
        updates: args?.resourceType === "mod" ? [{
          fileName: "alpha.jar", name: "Alpha", currentVersion: "1.0.0", newVersion: "1.1.0",
          projectId: "alpha-project", newVersionId: "alpha-next", enabled: true, source: "modrinth",
        }] : [], curseforgeSkipped: false,
      };
      if (name === "update_resource") {
        files.mod = [{ ...file("Alpha", "mod", true, "1.1.0"), fileName: "alpha-1.1.0.jar", path: "mods/alpha-1.1.0.jar", size: 4096 }];
        return {};
      }
      return null;
    });
    await render();
    const row = [...container.querySelectorAll<HTMLElement>(".vx-content-row")]
      .find((item) => item.textContent?.includes("Alpha"))!;
    const update = [...row.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Update")!;
    update.focus();
    expect(document.activeElement).toBe(update);
    await act(async () => {
      update.click();
      for (let i = 0; i < 40; i += 1) await Promise.resolve();
    });
    expect(container.querySelector(".vx-content-table__head input[type=checkbox]")).toBe(document.activeElement);
  });
});
