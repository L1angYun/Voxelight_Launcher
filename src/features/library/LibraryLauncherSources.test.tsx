// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Bootstrap } from "../../lib/launcher";
import type { LauncherSuggestion } from "../../lib/launcherSources";
import type { LauncherContextValue } from "../../app/controller/types";
import { resetViewState } from "../../app/viewState";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { LibraryPage } from "./LibraryPage";

const commandMock = vi.mocked(command);
const saveConfig = vi.fn(async (next) => next);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let mockLauncher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => mockLauncher,
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className }, children),
}));
vi.mock("../../visual/overture/OvertureProvider", () => ({
  useOverture: () => ({ current: null, playing: false, reducedMotion: false, soundEnabled: false, play: vi.fn(), dismiss: vi.fn() }),
}));

const official: LauncherSuggestion = {
  origin: "official",
  source: {
    path: "E:\\AppData\\.minecraft",
    kind: "gameFolder",
    label: ".minecraft",
    gameDataPath: "E:\\AppData\\.minecraft",
    gameVersion: null,
    loader: null,
    loaderVersion: null,
    versionCount: 3,
    empty: false,
    requiresVersion: false,
    importable: false,
    warnings: [],
  },
};

const prism: LauncherSuggestion = {
  origin: "prism",
  source: {
    path: "E:\\AppData\\PrismLauncher\\instances\\Adopted",
    kind: "prism",
    label: "Adopted",
    gameDataPath: "E:\\AppData\\PrismLauncher\\instances\\Adopted\\.minecraft",
    gameVersion: "1.21.1",
    loader: "fabric",
    loaderVersion: "0.16.9",
    versionCount: 0,
    empty: false,
    requiresVersion: false,
    importable: true,
    warnings: [],
  },
};

const importedInstance = {
  id: "imported",
  name: "Adopted",
  versionId: "Adopted",
  gameDirectory: "E:\\Game\\versions\\Adopted",
  createdAt: "2026-11-27T08:00:00Z",
  category: "整合包",
  notes: "",
  totalPlayTime: 0,
  loader: "fabric",
  loaderVersion: "0.16.9",
  kind: "version" as const,
  gameFolder: "E:\\Game",
  isolated: true,
};

function fixture(): LauncherContextValue {
  const config = { ...defaults, gameDirectory: "E:\\Game", gameFolders: [{ path: "E:\\Game", label: "", active: true }] };
  const data: Bootstrap = { config, accounts: [], instances: [], installedVersions: [], capabilities: {} };
  return {
    bootstrapped: true,
    data,
    config,
    manifest: null,
    activeAccount: undefined,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined, hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: undefined,
    selectedVersion: undefined,
    selectedVersionId: "",
    selectedRunningGame: undefined,
    running: [],
    preparing: false,
    progress: null,
    resourceProgress: null,
    logs: [],
    busy: "",
    notice: null,
    gamePid: undefined,
    reload: vi.fn(async () => {}),
    saveConfig,
    setTourCompleted: vi.fn(async (completed) => ({ ...defaults, tourCompleted: completed })),
    setConfig: vi.fn(),
    selectInstance: vi.fn(),
    selectVersion: vi.fn(),
    launch: vi.fn(async () => {}),
    launchMultiplayer: vi.fn(async () => {}),
    stop: vi.fn(async () => {}),
    cancelPreparation: vi.fn(async () => {}),
    run: vi.fn(async (_key, action) => action()),
    dismissNotice: vi.fn(),
    refresh: vi.fn(async () => true),
    watchSelection: () => () => true,
  };
}

async function render() {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock }, createElement(LibraryPage)))));
}

async function settle() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function button(label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetViewState();
  mockLauncher = fixture();
  root = createRoot(container = document.createElement("div"));
  document.body.append(container);
  saveConfig.mockClear();
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "list_launcher_sources") return [official];
    if (name === "dismiss_launcher_suggestion") return undefined;
    if (name === "list_hidden_instances" || name === "list_interrupted_instances") return [];
    if (name === "choose_launcher_path") return null;
    if (name === "set_active_game_folder") return mockLauncher.config;
    if (name === "import_launcher_instance") {
      return { instance: importedInstance, copiedFiles: 1, copiedBytes: 2048, warnings: ["linksSkipped"] };
    }
    throw new Error(`unexpected command ${name}`);
  });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the empty library", () => {
  it("lists game folders found on this PC and adds one by using it in place and activating it", async () => {
    let scans = 0;
    commandMock.mockImplementation(async (name) => {
      if (name === "list_launcher_sources") {
        scans += 1;
        return scans === 1 ? [official] : [];
      }
      if (name === "set_active_game_folder") return { ...mockLauncher.config, gameDirectory: official.source.path };
      if (name === "list_hidden_instances") return [];
      if (name === "choose_launcher_path") return null;
      throw new Error(`unexpected command ${name}`);
    });
    await render();
    await settle();
    expect(container.textContent).toContain("This game folder is empty");
    expect(container.textContent).toContain("Import existing games");
    await act(async () => button("Import existing games").click());
    await settle();
    expect(container.textContent).toContain("Import existing games");
    expect(container.textContent).toContain("Version folders found: 3");
    expect(container.textContent).toContain("Minecraft game folder");
    expect(container.textContent).not.toContain("·");
    await act(async () => button("Add game folder").click());
    await settle();
    expect(saveConfig).toHaveBeenCalledWith(expect.objectContaining({
      gameFolders: expect.arrayContaining([
        expect.objectContaining({ path: official.source.path, active: false }),
      ]),
    }), { preserveAppearance: true });
    // From the empty Library the added folder becomes active so its instances
    // replace the empty state. Adding from the import dialog is one step: it
    // closes instead of opening the rail's folder-name dialog. Both dialogs
    // stay mounted, so only the open state is asserted, not the absence of a
    // label somewhere in the closed DOM.
    expect(commandMock).toHaveBeenCalledWith("set_active_game_folder", { path: official.source.path });
    const importDialog = container.querySelector<HTMLDialogElement>("dialog.vx-launcher-import-dialog")!;
    expect(importDialog.hasAttribute("open")).toBe(false);
    expect(container.querySelector("dialog[open]")).toBeNull();
    // Opening it again rescans, and the folder added a moment ago is no longer
    // offered as a suggestion, so its "Add game folder" action is gone.
    await act(async () => button("Import existing games").click());
    await settle();
    expect(scans).toBeGreaterThanOrEqual(2);
    expect(importDialog.hasAttribute("open")).toBe(true);
    expect(importDialog.textContent).not.toContain("Add game folder");
  });

  it("activates a new game folder when retrying a failed add from the empty library", async () => {
    saveConfig.mockRejectedValueOnce({ code: "internal.unexpected" });
    await render();
    await act(async () => button("Import existing games").click());
    await act(async () => button("Add game folder").click());
    const dialog = container.querySelector<HTMLDialogElement>("dialog.vx-launcher-import-dialog")!;
    await act(async () => dialog.querySelector<HTMLButtonElement>("[data-dialog-close]")!.click());
    await act(async () => button("Retry").click());
    expect(saveConfig).toHaveBeenCalledTimes(2);
    expect(commandMock).toHaveBeenCalledWith("set_active_game_folder", { path: official.source.path });
  });

  it("leaves a reopened import alone when the previous result finishes refreshing", async () => {
    let finish!: () => void;
    mockLauncher.refresh = vi.fn(() => new Promise<boolean>(resolve => { finish = () => resolve(true); }));
    commandMock.mockImplementation(async name => {
      if (name === "list_launcher_sources") return [prism];
      if (name === "import_launcher_instance") return { instance: importedInstance, copiedFiles: 1, copiedBytes: 2048, warnings: [] };
      return [];
    });
    await render();
    await act(async () => button("Import existing games").click());
    await act(async () => button("Import…").click());
    await act(async () => button("Import as a copy").click());
    const dialog = container.querySelector<HTMLDialogElement>("dialog.vx-launcher-import-dialog")!;
    await act(async () => dialog.querySelector<HTMLButtonElement>(".vx-dialog__footer button")!.click());
    await act(async () => button("Import existing games").click());
    expect(dialog.open).toBe(true);
    await act(async () => finish());
    expect(mockLauncher.selectInstance).not.toHaveBeenCalled();
    expect(dialog.open).toBe(true);
    expect(container.querySelector(".vx-detail-drawer")).toBeNull();
  });

  it("keeps the result view open when an import has warnings", async () => {
    commandMock.mockImplementation(async (name) => {
      if (name === "list_launcher_sources") return [prism];
      if (name === "list_hidden_instances") return [];
      if (name === "choose_launcher_path") return null;
      if (name === "import_launcher_instance") {
        return { instance: importedInstance, copiedFiles: 1, copiedBytes: 2048, warnings: ["linksSkipped"] };
      }
      throw new Error(`unexpected command ${name}`);
    });
    await render();
    await settle();
    await act(async () => button("Import existing games").click());
    await settle();
    await act(async () => button("Import…").click());
    await settle();
    await act(async () => button("Import as a copy").click());
    await settle();
    expect(container.textContent).toContain("“Adopted” was imported");
    expect(container.textContent).toContain("Links inside the source instance were skipped");
    expect(container.textContent).toContain("Copied 1 file (2 KiB).");
    const dialog = container.querySelector<HTMLDialogElement>("dialog.vx-launcher-import-dialog")!;
    const close = dialog.querySelector<HTMLButtonElement>(".vx-dialog__footer button")!;
    await act(async () => close.click());
    await settle();
    expect(dialog.hasAttribute("open")).toBe(false);
  });

  it("opens the same picker from the empty state", async () => {
    await render();
    await settle();
    const launcherButtons = [...container.querySelectorAll<HTMLButtonElement>("button")]
      .filter((candidate) => candidate.textContent?.trim() === "Import existing games");
    expect(launcherButtons.length).toBeGreaterThan(0);
    await act(async () => launcherButtons.at(-1)!.click());
    await settle();
    expect(container.textContent).toContain("Import existing games");
  });

  it("keeps the import dialog and focus when the folder save is cancelled", async () => {
    saveConfig.mockRejectedValueOnce({ code: "storage.pathAuthorizationRequired", params: {} });
    // The real controller catches a failed save and resolves the action with
    // undefined; mirror that so the dialog sees the failed add outcome.
    mockLauncher.run = (async (_key: string, action: () => Promise<unknown>) => {
      try {
        return await action();
      } catch {
        return undefined;
      }
    }) as unknown as LauncherContextValue["run"];
    await render();
    await settle();
    await act(async () => button("Import existing games").click());
    await settle();
    const dialog = container.querySelector<HTMLDialogElement>("dialog.vx-launcher-import-dialog")!;
    const add = Array.from(dialog.querySelectorAll<HTMLButtonElement>("button"))
      .find((candidate) => candidate.textContent?.trim() === "Add game folder")!;
    await act(async () => add.focus());
    await act(async () => add.click());
    await settle();
    expect(saveConfig).toHaveBeenCalledWith(expect.objectContaining({
      gameFolders: expect.arrayContaining([
        expect.objectContaining({ path: official.source.path, active: false }),
      ]),
    }), { preserveAppearance: true });
    expect(dialog.hasAttribute("open")).toBe(true);
    expect(dialog.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).toBe(add);
  });

  it("closes the import dialog once the folder is saved, even if the reload afterwards fails", async () => {
    mockLauncher.reload = vi.fn(async () => { throw new Error("bootstrap failed"); });
    mockLauncher.run = (async (_key: string, action: () => Promise<unknown>) => {
      try {
        return await action();
      } catch {
        return undefined;
      }
    }) as unknown as LauncherContextValue["run"];
    await render();
    await settle();
    await act(async () => button("Import existing games").click());
    await settle();
    const dialog = container.querySelector<HTMLDialogElement>("dialog.vx-launcher-import-dialog")!;
    const add = Array.from(dialog.querySelectorAll<HTMLButtonElement>("button"))
      .find((candidate) => candidate.textContent?.trim() === "Add game folder")!;
    await act(async () => add.click());
    await settle();
    expect(saveConfig).toHaveBeenCalled();
    expect(mockLauncher.reload).toHaveBeenCalled();
    expect(dialog.hasAttribute("open")).toBe(false);
  });
});
