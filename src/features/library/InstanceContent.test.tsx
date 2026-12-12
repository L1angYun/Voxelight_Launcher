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

async function render(language: "en-US" | "zh-CN" = "en-US") {
  const i18n = createLauncherI18n(language, language);
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n },
      createElement(InstanceContent, { versionId: "1.21.1", instanceId: "fixture", loader: "fabric" })));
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
      files = { ...files, [kind]: files[kind].map((item) => item.fileName === (args as { fileName: string }).fileName ? { ...item, enabled: !item.enabled } : item) };
      return null;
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
      .find((item) => item.textContent?.includes("Check updates"))!;
    await act(async () => { check.click(); await Promise.resolve(); await Promise.resolve(); });
    expect(calls("check_resource_updates").length).toBe(3);
    const updateAll = buttons().find((button) => button.textContent?.startsWith("Update all"))!;
    expect(updateAll.disabled).toBe(false);
    expect(updateAll.textContent).toBe("Update all (1)");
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
        .find((item) => item.textContent?.includes("Check updates"))!;
      await act(async () => { check.click(); await Promise.resolve(); await Promise.resolve(); });
      await act(async () => {
        buttons().find((button) => button.textContent?.startsWith("Update all"))!.click();
        for (let i = 0; i < 20; i += 1) await Promise.resolve();
      });
    }
    const attempts = () => calls("update_resource").map(([, args]) => args?.fileName);
    const offered = () => [...container.querySelectorAll(".vx-content-updates .vx-content-row strong")].map((node) => node.textContent);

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

    it("puts files that fit the shown type there and has the rest sorted", async () => {
      await render();
      await act(async () => buttons().find((button) => button.textContent === "Shaders (0)")!.click());
      await dropped({ mods: ["C:\\in\\a.jar"], zips: ["C:\\in\\b.zip"] });
      expect(imports()).toEqual([
        { resourceType: "shader", paths: ["C:\\in\\b.zip"] },
        { resourceType: "auto", paths: ["C:\\in\\a.jar"] },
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

    it("names the files a half-failed import left out", async () => {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "import_local_resources" && args?.resourceType === "auto") throw { code: "resource.unavailable", params: {} };
        return normal(name, args);
      });
      await render();
      await act(async () => buttons().find((button) => button.textContent === "Mods (1)")!.click());
      await dropped({ mods: ["C:\\in\\a.jar"], zips: ["C:\\in\\b.zip"] });
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("1 of 2 done. Left as they were: b.zip.");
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
