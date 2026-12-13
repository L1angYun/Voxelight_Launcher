// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n, type LauncherI18n } from "../../i18n";
import { command, type Instance } from "../../lib/launcher";
import type { LauncherSuggestion } from "../../lib/launcherSources";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { LauncherImportDialog } from "./LauncherSources";
import { CreateInstanceDialog } from "./CreateInstanceDialog";

const commandMock = vi.mocked(command);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let root: Root;
let container: HTMLDivElement;
let i18n: LauncherI18n;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({
    busy: "",
    data: { instances: [], installedVersions: [], config: { gameDirectory: "C:/Fixture/.minecraft", gameFolders: [] } },
    manifest: undefined,
    reload: vi.fn(async () => {}),
    selectInstance: vi.fn(),
  }),
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const instance: Instance = {
  id: "imported-instance",
  name: "Adopted Prism",
  versionId: "Adopted Prism",
  gameDirectory: "E:\\Game\\versions\\Adopted Prism",
  createdAt: "2026-11-27T08:00:00Z",
  category: "整合包",
  notes: "",
  totalPlayTime: 0,
  loader: "fabric",
  loaderVersion: "0.16.9",
  kind: "version",
  gameFolder: "E:\\Game",
  isolated: true,
};

function suggestion(source: LauncherSuggestion["source"], origin: string): LauncherSuggestion {
  return { source, origin };
}

const prism = suggestion({
  path: "E:\\AppData\\PrismLauncher\\instances\\Adopted Prism",
  kind: "prism",
  label: "Adopted Prism",
  gameDataPath: "E:\\AppData\\PrismLauncher\\instances\\Adopted Prism\\.minecraft",
  gameVersion: "1.21.1",
  loader: "fabric",
  loaderVersion: "0.16.9",
  versionCount: 0,
  empty: false,
  requiresVersion: false,
  importable: true,
  warnings: [],
}, "prism");

const prismWarning = suggestion({
  ...prism.source,
  warnings: ["unsupportedComponents"],
}, "prism");

const official = suggestion({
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
}, "official");

const modrinth = suggestion({
  path: "E:\\AppData\\ModrinthApp\\profiles\\Database Only",
  kind: "modrinth",
  label: "Database Only",
  gameDataPath: "E:\\AppData\\ModrinthApp\\profiles\\Database Only",
  gameVersion: null,
  loader: "fabric",
  loaderVersion: null,
  versionCount: 0,
  empty: false,
  requiresVersion: true,
  importable: true,
  warnings: [],
}, "modrinth");

const unknownLoader = suggestion({
  ...modrinth.source,
  path: "E:\\AppData\\ModrinthApp\\profiles\\Unknown Loader",
  label: "Unknown Loader",
  loader: null,
}, "modrinth");

const emptyFolder = suggestion({
  path: "E:\\Empty",
  kind: "gameFolder",
  label: "Empty",
  gameDataPath: "E:\\Empty",
  gameVersion: null,
  loader: null,
  loaderVersion: null,
  versionCount: 0,
  empty: true,
  requiresVersion: false,
  importable: false,
  warnings: [],
}, "official");

const dataOnlyFolder = suggestion({
  ...emptyFolder.source,
  path: "E:\\Data Only",
  label: "Data Only",
  empty: false,
}, "official");

function tree(node: React.ReactNode) {
  return createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock }, node));
}

async function render(node: React.ReactNode, locale = "en-US") {
  i18n = createLauncherI18n(locale, locale);
  await i18n.initPromise;
  await act(async () => {
    root.render(tree(node));
  });
}

async function rerender(node: React.ReactNode) {
  await act(async () => {
    root.render(tree(node));
  });
}

function button(label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

function hasButton(label: string): boolean {
  return Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
    .some((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
}

async function click(label: string) {
  await act(async () => button(label).click());
}

async function fill(label: string, value: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing input: ${label}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function chooseLoader(label: string) {
  await act(async () => button("Loader").click());
  await settle();
  const option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]'))
    .find((candidate) => candidate.textContent?.trim() === label);
  if (!option) throw new Error(`Missing loader option: ${label}; found ${Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).map((candidate) => candidate.textContent?.trim()).join(" | ")}`);
  await act(async () => option.click());
  await settle();
}

async function settle() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  // jsdom reports a zero rect for every element, which makes the anchored
  // listbox close before it renders. Give controls a usable on-screen box.
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    x: 100, y: 100, top: 100, bottom: 140, left: 100, right: 300,
    width: 200, height: 40, toJSON: () => ({}),
  } as DOMRect);
  commandMock.mockReset();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

function listResponse(items: LauncherSuggestion[], copiedFiles = 7, warnings = ["linksSkipped"]) {
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_launcher_sources") return items;
    if (name === "dismiss_launcher_suggestion") return undefined;
    if (name === "choose_launcher_path") return ["E:\\Picked\\.minecraft"];
    if (name === "inspect_launcher_source") return official.source;
    if (name === "import_launcher_instance") {
      return { instance, copiedFiles, copiedBytes: 2048, warnings };
    }
    throw new Error(`unexpected command ${name} ${JSON.stringify(args)}`);
  });
}

describe("LauncherImportDialog", () => {
  it("lists found game folders and instances and adds a folder in place", async () => {
    listResponse([official, prism]);
    const onAdd = vi.fn();
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: onAdd,
      onImported: vi.fn(),
    }));
    await settle();
    expect(container.textContent).toContain("Import existing games");
    expect(container.textContent).toContain("Minecraft game folder");
    expect(container.textContent).toContain("Official launcher");
    expect(container.textContent).toContain("Version folders found: 3");
    expect(container.textContent).toContain("Prism Launcher instance");
    expect(container.textContent).toContain("Minecraft 1.21.1");
    // The line is assembled from translated parts, not English punctuation.
    expect(container.textContent).not.toContain("Minecraft game folder: Official launcher");
    expect(container.textContent).not.toContain("Prism Launcher instance: Prism Launcher");
    expect(container.textContent).not.toContain("·");
    // The row opens the review; it does not import.
    expect(hasButton("Import…")).toBe(true);
    expect(hasButton("Import as a copy")).toBe(false);
    await click("Add game folder");
    expect(onAdd).toHaveBeenCalledWith(official.source);
  });

  it("keeps the current source and focus when adding a folder is not saved", async () => {
    listResponse([official]);
    const onOpenChange = vi.fn();
    const onAdd = vi.fn(async () => false);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange,
      autoPick: false,
      initialSource: official.source,
      onAddGameFolder: onAdd,
      onImported: vi.fn(),
    }));
    await settle();
    const add = button("Add game folder");
    await act(async () => add.focus());
    await act(async () => add.click());
    await settle();
    expect(onAdd).toHaveBeenCalledWith(official.source);
    // A cancelled native confirmation must not dismiss the reviewed source.
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(container.textContent).toContain("This folder is used in place");
    expect(document.activeElement).toBe(add);
  });

  it("states the detected launcher before an import, confirms, and keeps the result warnings", async () => {
    listResponse([prism]);
    const onImported = vi.fn();
    const onOpenChange = vi.fn();
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange,
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported,
    }));
    await settle();
    await click("Import…");
    expect(container.textContent).toContain("Prism Launcher instance");
    expect(container.textContent).toContain("Only mods, config, resource packs");
    expect(hasButton("Back")).toBe(true);
    const name = container.querySelector<HTMLInputElement>('input[aria-label="Instance name"]')!;
    expect(name.value).toBe("Adopted Prism");
    // Choosing a source moves focus into its first field.
    expect(document.activeElement).toBe(name);
    await click("Import as a copy");
    expect(confirmMock).toHaveBeenCalledTimes(1);
    const message = String(confirmMock.mock.calls[0][0]);
    expect(message).toContain("from Prism Launcher as a new isolated instance");
    expect(message).not.toContain("Prism Launcher instance as");
    expect(commandMock).toHaveBeenCalledWith("import_launcher_instance", expect.objectContaining({
      path: prism.source.path,
      name: "Adopted Prism",
    }));
    await settle();
    expect(onImported).toHaveBeenCalledWith(expect.objectContaining({ instance: expect.objectContaining({ id: "imported-instance" }) }), expect.any(Function));
    expect(onImported.mock.calls[0][1]()).toBe(true);
    expect(container.textContent).toContain("“Adopted Prism” was imported");
    expect(container.textContent).toContain("Links inside the source instance were skipped");
    // The result heading receives focus so keyboard users do not fall to body.
    expect(document.activeElement?.textContent).toContain("was imported");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
  });

  it("leaves a newer session alone when an import from a closed one finishes", async () => {
    listResponse([prism, official]);
    const imports = commandMock.getMockImplementation()!;
    let finish!: () => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "import_launcher_instance") await new Promise<void>((resolve) => { finish = resolve; });
      return imports(name, args);
    });
    const onImported = vi.fn();
    const onOpenChange = vi.fn();
    const dialog = (open: boolean) => createElement(LauncherImportDialog, {
      open, onOpenChange, autoPick: false, onAddGameFolder: vi.fn(), onImported,
    });
    await render(dialog(true));
    await settle();
    await click("Import…");
    await click("Import as a copy");
    await rerender(dialog(false));
    await rerender(dialog(true));
    await settle();
    expect(hasButton("Import…")).toBe(true);

    await act(async () => finish());
    await settle();
    // The copy exists and the page reloads it, but this dialog and the page's
    // selection stay where the user is now.
    expect(onImported).toHaveBeenCalledWith(expect.objectContaining({ copiedFiles: 7 }), expect.any(Function));
    expect(onImported.mock.calls[0][1]()).toBe(false);
    expect(container.textContent).not.toContain("was imported");
    expect(hasButton("Import…")).toBe(true);
    expect(onOpenChange).not.toHaveBeenCalled();
  });

  it("picks a folder, says what it is, and only then adds it", async () => {
    listResponse([]);
    const onAdd = vi.fn();
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: true,
      onAddGameFolder: onAdd,
      onImported: vi.fn(),
    }));
    await settle();
    expect(onAdd).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Minecraft game folder");
    expect(container.textContent).toContain("This folder is used in place");
    await click("Add game folder");
    expect(onAdd).toHaveBeenCalledWith(official.source);
  });

  it("asks for the Minecraft version and loader when the other launcher kept them in its database", async () => {
    listResponse([modrinth]);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    await click("Import…");
    expect(container.querySelector('input[aria-label="Minecraft version"]')).not.toBeNull();
    expect(container.querySelector('input[aria-label="Loader version"]')).not.toBeNull();
    // The loader is preserved from the profile; only its version is missing.
    const loaderControl = container.querySelector<HTMLElement>('[aria-label="Loader"]')!;
    expect(loaderControl.textContent).toContain("Fabric");
    await click("Import as a copy");
    await settle();
    expect(confirmMock).not.toHaveBeenCalled();
    expect(commandMock).not.toHaveBeenCalledWith("import_launcher_instance", expect.anything());
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("did not store the Minecraft version");
    await fill("Minecraft version", "1.21.1");
    await fill("Loader version", "0.15.11");
    await click("Import as a copy");
    await settle();
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(String(confirmMock.mock.calls[0][0])).toContain("as Minecraft 1.21.1 with Fabric");
    expect(commandMock).toHaveBeenCalledWith("import_launcher_instance", expect.objectContaining({
      path: modrinth.source.path,
      gameVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.15.11",
    }));
  });

  it("starts with an explicit loader choice when the source has none", async () => {
    listResponse([unknownLoader]);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    await click("Import…");
    expect(container.textContent).toContain("The other launcher did not store the loader");
    const loaderControl = container.querySelector<HTMLElement>('[aria-label="Loader"]')!;
    expect(loaderControl.textContent).toContain("Choose a loader");
    expect(container.querySelector('input[aria-label="Loader version"]')).toBeNull();
    await fill("Minecraft version", "1.21.1");
    await click("Import as a copy");
    await settle();
    expect(confirmMock).not.toHaveBeenCalled();
    expect(commandMock).not.toHaveBeenCalledWith("import_launcher_instance", expect.anything());
    await chooseLoader("Fabric");
    expect(container.querySelector('input[aria-label="Loader version"]')).not.toBeNull();
    await fill("Loader version", "0.15.11");
    await click("Import as a copy");
    await settle();
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(commandMock).toHaveBeenCalledWith("import_launcher_instance", expect.objectContaining({
      path: unknownLoader.source.path,
      gameVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.15.11",
    }));
  });

  it("shows source warnings before the copy", async () => {
    listResponse([prismWarning]);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    await click("Import…");
    expect(container.textContent).toContain("Some loader components in the other launcher were not recognized");
  });

  it("uses plural forms for the copied-file count", async () => {
    listResponse([prism], 1, []);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    await click("Import…");
    await click("Import as a copy");
    await settle();
    expect(container.textContent).toContain("Copied 1 file (2 KiB).");
    expect(container.textContent).not.toContain("Copied 1 files");
  });

  it("dismisses a suggestion, moves focus to the next row, and shows dismissal failures", async () => {
    listResponse([official, prism]);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    await click("Dismiss .minecraft");
    expect(commandMock).toHaveBeenCalledWith("dismiss_launcher_suggestion", { path: official.source.path });
    expect(container.textContent).not.toContain("Version folders found: 3");
    expect(hasButton("Dismiss .minecraft")).toBe(false);
    expect(document.activeElement?.textContent?.trim()).toBe("Import…");

    commandMock.mockImplementation(async (name) => {
      if (name === "dismiss_launcher_suggestion") {
        throw { code: "launcherSource.dismissFailed", params: { reason: "Access is denied." } };
      }
      return [official, prism];
    });
    await click("Dismiss Adopted Prism");
    await settle();
    const alert = Array.from(container.querySelectorAll('[role="alert"]'))
      .map((node) => node.textContent ?? "").join(" ");
    expect(alert).toContain("could not be hidden");
  });

  it("starts at the browser when reopened for a new pick", async () => {
    listResponse([]);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: prism.source,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    expect(container.querySelector('input[aria-label="Instance name"]')).not.toBeNull();
    await rerender(createElement(LauncherImportDialog, {
      open: false,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: prism.source,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await rerender(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: null,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    expect(container.querySelector('input[aria-label="Instance name"]')).toBeNull();
    expect(hasButton("Choose a folder…")).toBe(true);
    expect(container.textContent).toContain("No other launcher's folders were found");
  });

  it("explains empty, versionless and already-listed game folders and ties labels to inputs", async () => {
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: emptyFolder.source,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    expect(container.textContent).toContain("This folder is empty");
    // A game folder has no input; the details heading receives focus instead.
    expect(document.activeElement?.textContent).toBe("Minecraft game folder");
    const add = button("Add game folder");
    expect(add.disabled).toBe(false);

    await rerender(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: dataOnlyFolder.source,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    expect(container.textContent).toContain("No installed versions were found here");

    await rerender(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: official.source,
      configuredFolders: [official.source.path],
      activeFolder: official.source.path,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    expect(container.textContent).toContain("This is the active game folder");
    expect(button("Add game folder").disabled).toBe(true);

    await rerender(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      initialSource: prism.source,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }));
    await settle();
    for (const label of Array.from(container.querySelectorAll("label"))) {
      const target = label.getAttribute("for");
      expect(target, label.textContent ?? "").toBeTruthy();
      expect(document.getElementById(target!), label.textContent ?? "").not.toBeNull();
    }
    const nameLabel = Array.from(container.querySelectorAll("label"))
      .find((candidate) => candidate.textContent?.trim() === "Instance name");
    expect(nameLabel).not.toBeUndefined();
    await act(async () => nameLabel!.click());
    expect(document.activeElement).toBe(container.querySelector('input[aria-label="Instance name"]'));
    await click("Back");
    await settle();
    expect(document.activeElement?.textContent?.trim()).toBe("Choose a folder…");
  });

  it("renders localized meta punctuation without hard-coded English separators", async () => {
    listResponse([official, prism]);
    await render(createElement(LauncherImportDialog, {
      open: true,
      onOpenChange: vi.fn(),
      autoPick: false,
      onAddGameFolder: vi.fn(),
      onImported: vi.fn(),
    }), "zh-CN");
    await settle();
    expect(container.textContent).toContain("官方启动器");
    expect(container.textContent).toContain("找到 3 个版本文件夹");
    expect(container.textContent).not.toContain("Minecraft 游戏文件夹: 官方启动器");
    expect(container.textContent).not.toContain("官方启动器, 找到");
  });
});

describe("the Import tab", () => {
  it("offers the other-launcher picker from the Import menu", async () => {
    const open = vi.fn();
    await render(createElement(CreateInstanceDialog, {
      open: true,
      onOpenChange: vi.fn(),
      onInstalled: vi.fn(),
      initialMode: "import",
      onImportFromLauncher: open,
    }));
    await settle();
    await click("Import existing games…");
    expect(open).toHaveBeenCalledTimes(1);
  });
});
