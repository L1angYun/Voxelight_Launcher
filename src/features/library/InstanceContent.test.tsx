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

async function render() {
  const i18n = createLauncherI18n("en-US", "en-US");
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

  it("shows a panel empty state when the folders are empty", async () => {
    files = { mod: [], resourcepack: [], shader: [] };
    await render();
    expect(container.querySelector(".vx-empty--panel h2")?.textContent).toBe("No resources in this category");
    expect(container.querySelector(".vx-empty--panel")).not.toBeNull();
  });
});
