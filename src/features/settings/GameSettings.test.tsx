// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Config } from "../../lib/launcher";
import type { LauncherSuggestion } from "../../lib/launcherSources";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { GameSettings } from "./GameSettings";

const commandMock = vi.mocked(command);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let root: Root;
let container: HTMLDivElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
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
    versionCount: 4,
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

function fixtureConfig(): Config {
  return {
    ...defaults,
    gameDirectory: "E:\\Game",
    gameFolders: [{ path: "E:\\Game", label: "", active: true }],
  };
}

async function render(
  onChange = vi.fn(),
  onNotice = vi.fn(),
  onReload = vi.fn(async () => {}),
  config = fixtureConfig(),
) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  function DraftSettings() {
    const [draft, setDraft] = useState(config);
    return createElement(GameSettings, {
      config: draft,
      onChange: (next) => { onChange(next); setDraft(next); },
      onPersisted: vi.fn(async () => {}),
      onPersistedPatch: vi.fn(async () => {}),
      onError: vi.fn(),
      onNotice,
      onReload,
    });
  }
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock }, createElement(DraftSettings)))));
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
  root = createRoot(container = document.createElement("div"));
  document.body.append(container);
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "list_launcher_sources") return [official, prism];
    if (name === "dismiss_launcher_suggestion") return undefined;
    if (name === "choose_launcher_path") return null;
    throw new Error(`unexpected command ${name}`);
  });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("Settings > Game sources", () => {
  it("shows found game folders and instances with their version count", async () => {
    await render();
    await settle();
    expect(container.textContent).toContain("Found on this PC");
    expect(container.textContent).toContain("Version folders found: 4");
    expect(container.textContent).toContain("Prism Launcher instance");
    expect(container.textContent).toContain("Minecraft 1.21.1");
    expect(container.textContent).not.toContain("·");
  });

  it("gives the found-on-this-PC block vertical rhythm and puts Add folder under the folder list", async () => {
    await render();
    await settle();
    const group = container.querySelector(".vx-launcher-sources-group");
    expect(group).not.toBeNull();
    const description = Array.from(group!.querySelectorAll("p"))
      .find((node) => node.textContent?.includes("detected from other launchers"));
    expect(description?.className).toContain("vx-muted");
    const folderList = container.querySelector(".vx-game-folders")!;
    const addButton = button("Add folder…");
    expect(folderList.compareDocumentPosition(addButton) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(group!.textContent).toContain("Scan again");
  });

  it("does not list a folder that is already configured", async () => {
    const config = fixtureConfig();
    config.gameFolders = [
      ...config.gameFolders,
      { path: official.source.path, label: "", active: false },
    ];
    await render(vi.fn(), vi.fn(), vi.fn(async () => {}), config);
    await settle();
    expect(container.textContent).not.toContain("Version folders found: 4");
    expect(container.textContent).toContain("Prism Launcher instance");
  });

  it("adds a suggested game folder to the folder list without copying anything", async () => {
    const onChange = vi.fn();
    await render(onChange);
    await settle();
    await act(async () => button("Add game folder").click());
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({
      gameFolders: expect.arrayContaining([
        expect.objectContaining({ path: official.source.path, active: false }),
      ]),
    }));
    expect(commandMock).not.toHaveBeenCalledWith("import_launcher_instance", expect.anything());
  });

  it.each(["next", "previous", "heading"] as const)("moves focus to %s after adding a suggested folder", async (target) => {
    const sources = target === "heading" ? [official] : target === "next" ? [official, prism] : [prism, official];
    commandMock.mockResolvedValue(sources);
    await render();
    await settle();

    const add = button("Add game folder");
    add.focus();
    await act(async () => add.click());

    expect(add.isConnected).toBe(false);
    const expected = target === "heading"
      ? container.querySelector(".vx-launcher-sources-group h3")
      : container.querySelector(".vx-launcher-source__actions button");
    expect(document.activeElement).toBe(expected);
  });

  it("dismisses a suggestion through the launcher-only command", async () => {
    await render();
    await settle();
    await act(async () => button("Dismiss Adopted").click());
    await settle();
    expect(commandMock).toHaveBeenCalledWith("dismiss_launcher_suggestion", { path: prism.source.path });
    expect(container.textContent).not.toContain("Adopted");
  });

  it("imports an instance folder picked through the same Add folder button", async () => {
    commandMock.mockImplementation(async (name) => {
      if (name === "list_launcher_sources") return [];
      if (name === "choose_launcher_path") return [prism.source.path];
      if (name === "inspect_launcher_source") return prism.source;
      if (name === "import_launcher_instance") return {
        instance: {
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
        },
        copiedFiles: 2,
        copiedBytes: 1024,
        warnings: [],
      };
      return undefined;
    });
    const onChange = vi.fn();
    const onNotice = vi.fn();
    const onReload = vi.fn(async () => {});
    await render(onChange, onNotice, onReload);
    await settle();
    await act(async () => button("Add folder…").click());
    await settle();
    expect(container.textContent).toContain("Prism Launcher instance");
    expect(container.textContent).toContain("Only mods, config, resource packs");
    await act(async () => button("Import as a copy").click());
    await settle();
    expect(commandMock).toHaveBeenCalledWith("import_launcher_instance", expect.objectContaining({
      path: prism.source.path,
      name: "Adopted",
    }));
    expect(onChange).not.toHaveBeenCalled();
    // The imported instance must appear in Library/Home without another action.
    expect(onReload).toHaveBeenCalledTimes(1);
    expect(onNotice).toHaveBeenCalledWith("launcherImported");
  });
});
