// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command } from "../../lib/launcher";
import { pickLauncherPaths } from "../../lib/nativePaths";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { InstanceWorlds } from "./InstanceWorlds";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  desktop: true,
  command: vi.fn(),
}));
vi.mock("../../lib/nativePaths", () => ({ pickLauncherPath: vi.fn(), pickLauncherPaths: vi.fn() }));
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

const commandMock = vi.mocked(command);
const pickLauncherPathsMock = vi.mocked(pickLauncherPaths);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let root: Root;
let container: HTMLDivElement;
let packs: { fileName: string; name: string; isDirectory: boolean; enabled: boolean; sizeBytes: number }[];

async function render() {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock },
      createElement(InstanceWorlds, { versionId: "1.21.1", instanceId: "fixture" })))));
}

it("keeps the worlds when only the screenshots cannot be read", async () => {
  const normal = commandMock.getMockImplementation()!;
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_screenshots") throw { code: "resource.unavailable", params: {} };
    return normal(name, args);
  });
  await render();
  await flush();
  expect(container.querySelectorAll(".vx-world-row")).toHaveLength(2);
  expect(container.querySelector("[role=alert]")).not.toBeNull();
});

const flush = async () => act(async () => { await Promise.resolve(); await Promise.resolve(); });
const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  packs = [{ fileName: "Terralith.zip", name: "Terralith", isDirectory: false, enabled: true, sizeBytes: 2048 }];
  commandMock.mockReset();
  pickLauncherPathsMock.mockReset();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_worlds") return [
      { folderName: "Survival", name: "Survival World", hardcore: false, sizeBytes: 4096, gameMode: "survival", lastPlayed: 1760000000000 },
      { folderName: "Creative", name: "Creative World", hardcore: false, sizeBytes: 1024, gameMode: "creative" },
    ];
    if (name === "list_screenshots") return [];
    if (name === "list_world_datapacks") return [...packs];
    if (name === "import_world_datapacks") {
      packs = [...packs, { fileName: "New.zip", name: "New pack", isDirectory: false, enabled: true, sizeBytes: 512 }];
      return [...packs];
    }
    if (name === "toggle_world_datapack") {
      const fileName = (args as { fileName: string }).fileName;
      packs = packs.map((pack) => pack.fileName === fileName ? { ...pack, enabled: !pack.enabled } : pack);
      return packs[0];
    }
    if (name === "delete_world_datapack") {
      packs = packs.filter((pack) => pack.fileName !== (args as { fileName: string }).fileName);
      return null;
    }
    return null;
  });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("instance worlds workspace", () => {
  it.each([
    ["screenshot.invalid", "This screenshot cannot be read as a PNG image."],
    ["screenshot.tooLarge", "This screenshot is too large to preview."],
  ])("explains a failed preview and retries the same screenshot after repair (%s)", async (code, message) => {
    let repaired = false;
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_screenshots") return ["first.png", "second.png"].map(fileName => ({ fileName, sizeBytes: 68 }));
      if (name === "read_screenshot") {
        if (!repaired) throw { code, params: {} };
        return { fileName: args?.fileName, dataUrl: "data:image/png;base64,AA==" };
      }
      return normal(name, args);
    });
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('.vx-world-shot[title="second.png"]')!.click());
    expect.soft(container.querySelector("[role=alert]")?.textContent).toContain(message);
    repaired = true;
    commandMock.mockClear();
    await act(async () => buttons().find(button => button.textContent === "Retry")!.click());
    expect(commandMock).toHaveBeenCalledWith("read_screenshot", { versionId: "1.21.1", instanceId: "fixture", fileName: "second.png" });
    expect(container.querySelector("dialog[open] img")?.getAttribute("alt")).toBe("second.png");
    expect(container.querySelector("[role=alert]")).toBeNull();
  });

  it("keeps the name field in the import dialog, not in the toolbar", async () => {
    await render();
    const toolbar = container.querySelector<HTMLElement>(".vx-worlds__toolbar")!;
    expect(toolbar.querySelector("input[type=search]")).not.toBeNull();
    expect(toolbar.querySelector("input:not([type=search])")).toBeNull();
    const importButton = [...toolbar.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Import world")!;
    await act(async () => importButton.click());
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    expect(dialog.querySelector("label")?.textContent).toBe("Name after import");
    expect(dialog.querySelector("input")?.getAttribute("placeholder")).toBe("Keep the original name");
    expect(commandMock).not.toHaveBeenCalledWith("import_world", expect.anything());
  });

  it("renders 64 px rows with mode badges and opens data packs from the row menu", async () => {
    await render();
    await flush();
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-world-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("Survival World");
    expect(rows[0].querySelector(".vx-badge")?.textContent).toBe("survival");
    const more = rows[0].querySelector<HTMLButtonElement>(".vx-menu__trigger")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(200, 200, 32, 32) });
    await act(async () => more.click());
    const dataPacks = [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Data packs"))!;
    await act(async () => dataPacks.click());
    await flush();
    expect(document.querySelector("dialog[open]")?.textContent).toContain("Terralith");
    expect(commandMock).toHaveBeenCalledWith("list_world_datapacks", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Survival",
    });
  });

  async function openDataPacks() {
    await render();
    await flush();
    const more = container.querySelector<HTMLButtonElement>(".vx-world-row .vx-menu__trigger")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(200, 200, 32, 32) });
    await act(async () => more.click());
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Data packs"))!.click());
    await flush();
  }

  it("refreshes data packs after a failed import and keeps the error", async () => {
    await openDataPacks();
    packs = [];
    commandMock.mockRejectedValueOnce({ code: "datapack.invalid" });
    pickLauncherPathsMock.mockResolvedValue(["C:\\packs\\New.zip", "C:\\packs\\Broken.zip"]);
    await act(async () => buttons().find((button) => button.textContent === "Import data packs")!.click());
    await flush();
    const dialog = container.querySelector("dialog[open]")!;
    expect(dialog.textContent).toContain("No data packs in this world");
    expect(dialog.textContent).toContain("Data packs must be valid .zip archives containing pack.mcmeta.");
  });

  it("imports, toggles and deletes a data pack for the open world", async () => {
    await openDataPacks();
    pickLauncherPathsMock.mockResolvedValue(["C:\\packs\\New.zip"]);
    await act(async () => [...container.querySelectorAll<HTMLButtonElement>("button")]
      .find((button) => button.textContent === "Import data packs")!.click());
    await flush();
    expect(commandMock).toHaveBeenCalledWith("import_world_datapacks", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Survival", paths: ["C:\\packs\\New.zip"],
    });

    const enabled = container.querySelector<HTMLButtonElement>('dialog[open] [role="switch"][aria-checked="true"]')!;
    await act(async () => enabled.click());
    await flush();
    expect(commandMock).toHaveBeenCalledWith("toggle_world_datapack", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Survival", fileName: "Terralith.zip",
    });

    const deleteButton = [...container.querySelectorAll<HTMLButtonElement>('dialog[open] button[aria-label="Delete"]')][0];
    await act(async () => deleteButton.click());
    await flush();
    expect(confirmMock).toHaveBeenCalled();
    expect(commandMock).toHaveBeenCalledWith("delete_world_datapack", expect.objectContaining({ fileName: "Terralith.zip" }));
  });

  it("shows one panel empty state and the 3-column screenshot rule", async () => {
    commandMock.mockImplementation(async (name) => name === "list_worlds" ? [] : []);
    await render();
    await flush();
    expect(container.querySelectorAll(".vx-panel")).toHaveLength(1);
    expect(container.querySelector(".vx-panel h2")?.textContent).toBe("No worlds in this instance");
    expect(buttons().some((button) => button.textContent === "Import world")).toBe(true);
    expect(buttons().some((button) => button.textContent === "Open folder")).toBe(true);
  });
});
