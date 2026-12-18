// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Bootstrap, type Instance, type VersionManifest } from "../../lib/launcher";
import type { LauncherContextValue } from "../../app/controller/types";
import { LeaveGuardProvider, useLeaveGuard } from "../../app/leaveGuard";
import { CreateInstanceDialog } from "./CreateInstanceDialog";

const appearance = vi.hoisted(() => ({
  effects: "lite" as "full" | "lite",
  reducedMotion: true,
  reducedTransparency: false,
  highContrast: false,
}));

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => appearance,
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const commandMock = vi.mocked(command);
let launcher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;

const instance: Instance = {
  id: "created-instance", name: "1.21.1", versionId: "1.21.1", gameDirectory: "C:\\SyntheticFixture\\created",
  createdAt: "2026-10-25T08:00:00Z", category: "", notes: "", totalPlayTime: 0, loader: "vanilla", loaderVersion: "",
};
const at = (id: string, type: string, releaseTime: string) => ({ id, type, releaseTime, url: "" });
const manifest: VersionManifest = {
  latestRelease: "1.21.4",
  latestSnapshot: "",
  versions: [
    at("1.21.4", "release", "2024-12-03T10:00:00Z"),
    at("1.21.3", "release", "2024-10-23T10:00:00Z"),
    at("1.21.2", "release", "2024-10-22T10:00:00Z"),
    at("1.21.1", "release", "2024-08-08T10:00:00Z"),
    at("1.21", "release", "2024-06-13T10:00:00Z"),
    at("1.20.6", "release", "2024-04-29T10:00:00Z"),
    at("1.20.4", "release", "2023-12-07T10:00:00Z"),
    at("1.20.1", "release", "2023-06-12T10:00:00Z"),
    at("b1.7.3", "old_beta", "2011-07-08T00:00:00Z"),
    at("a1.2.6", "old_alpha", "2010-12-03T00:00:00Z"),
  ],
} as VersionManifest;

function fixture(): LauncherContextValue {
  const data: Bootstrap = {
    config: { ...defaults }, accounts: [], instances: [],
    installedVersions: [{ id: "1.21.1", type: "release", installed: true, launchable: true, reason: undefined, javaMajor: 21 }],
    capabilities: {},
  };
  return {
    bootstrapped: true, data, config: data.config, manifest, activeAccount: undefined,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined, hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: undefined, selectedVersion: undefined, selectedVersionId: "", selectedRunningGame: undefined,
    running: [], preparing: false, progress: null, resourceProgress: null, logs: [], busy: "", notice: null, gamePid: undefined,
    reload: vi.fn(async () => {}), saveConfig: vi.fn(async (next) => next),
    setTourCompleted: vi.fn(async (completed) => ({ ...defaults, tourCompleted: completed })), setConfig: vi.fn(),
    selectInstance: vi.fn(), selectVersion: vi.fn(), launch: vi.fn(async () => {}), launchMultiplayer: vi.fn(async () => {}),
    stop: vi.fn(async () => {}), cancelPreparation: vi.fn(async () => {}), run: vi.fn(async (_key, action) => action()), dismissNotice: vi.fn(),
    refresh: vi.fn(async () => true), watchSelection: () => () => true,
  } as LauncherContextValue;
}

let i18n: ReturnType<typeof createLauncherI18n> | undefined;
/** Renders the dialog again with the same translator, as the launcher's re-renders do. */
async function open(isOpen = true) {
  if (!i18n) {
    i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
  }
  await act(async () => root.render(createElement(I18nextProvider, { i18n: i18n! },
    createElement(CreateInstanceDialog, { open: isOpen, onOpenChange, onInstalled }))));
}
const onOpenChange = vi.fn();
const onInstalled = vi.fn();
/** Gives the list rows of 44px in an 88px box, laid out only while its dialog is open. */
function layOutList() {
  const element = list()!;
  const shown = () => Boolean(element.closest("dialog")?.open);
  Object.defineProperty(element, "clientHeight", { configurable: true, get: () => shown() ? 88 : 0 });
  Object.defineProperty(element, "scrollTop", { configurable: true, writable: true, value: 0 });
  rows().forEach((row, index) => {
    Object.defineProperty(row, "offsetTop", { configurable: true, get: () => shown() ? index * 44 : 0 });
    Object.defineProperty(row, "offsetHeight", { configurable: true, get: () => shown() ? 44 : 0 });
  });
  return element;
}
const nextFrame = () => act(async () => { await new Promise<void>(resolve => requestAnimationFrame(() => resolve())); });

const list = () => container.querySelector<HTMLElement>('[role="listbox"][id$="-create-game-version"]');
const rows = () => [...list()!.querySelectorAll<HTMLElement>('[role="option"]')];
const picked = () => rows().find(row => row.getAttribute("aria-selected") === "true");
const press = (key: string) => act(async () => { list()!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
const button = (label: string) => [...container.querySelectorAll<HTMLButtonElement>("button")].find(item => item.textContent?.startsWith(label))!;
const primary = (mode = "version") => container.querySelector<HTMLButtonElement>(`.vx-dialog__footer [data-create-primary="${mode}"]`)!;
async function search(text: string) {
  const input = container.querySelector<HTMLInputElement>('input[type="search"][id$="-create-version-search"]')!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  i18n = undefined;
  appearance.effects = "lite";
  appearance.reducedMotion = true;
  appearance.reducedTransparency = false;
  appearance.highContrast = false;
  document.documentElement.dataset.effects = "lite";
  launcher = fixture();
  commandMock.mockReset();
  commandMock.mockImplementation(async (name, args) => {
    // The backend answers with the launcher's manifest, so a test that replaces
    // `launcher.manifest` also changes what the dialog's refresh request sees.
    if (name === "list_versions") return launcher.manifest ?? manifest;
    if (name === "list_loader_versions") return [{ id: "0.16.9", stable: true, recommended: true }];
    if (name === "suggest_instance_name") return args?.gameVersion as string;
    if (name === "import_modpack") return { instance };
    if (name === "create_game_instance") return { ...instance, versionId: args?.gameVersion as string };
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
  vi.clearAllMocks();
});

describe("create instance version list", () => {
  it("shows the shown versions as one visible single-choice list instead of a dropdown", async () => {
    await open();
    expect(container.querySelector('[role="combobox"][id$="-create-game-version"]')).toBeNull();
    expect(list()).not.toBeNull();
    expect(list()!.tabIndex).toBe(0);
    expect(document.getElementById(list()!.getAttribute("aria-labelledby")!)?.textContent).toBe("Game version");
    expect(rows().map(row => row.dataset.value)).toEqual(["1.21.4", "1.21.3", "1.21.2", "1.21.1", "1.21", "1.20.6", "1.20.4", "1.20.1"]);
    // The newest release is picked, marked and named as the list's active row.
    expect(picked()?.dataset.value).toBe("1.21.4");
    expect(picked()?.querySelector("svg[data-selected-mark]")).not.toBeNull();
    expect(list()!.getAttribute("aria-activedescendant")).toBe(picked()!.id);
    expect(rows().filter(row => row.querySelector("[data-selected-mark]"))).toHaveLength(1);
    // Each row: the version, a machine-readable date, and only the badges the filter does not already say.
    const installed = rows().find(row => row.dataset.value === "1.21.1")!;
    expect(installed.querySelector("time")?.getAttribute("datetime")).toBe("2024-08-08T10:00:00Z");
    expect(installed.querySelector("time")?.textContent).toBe("Aug 8, 2024");
    expect([...installed.querySelectorAll(".vx-create-version-option__badge")].map(badge => [badge.textContent, badge.getAttribute("data-tone")]))
      .toEqual([["Installed", "success"]]);
    expect(rows()[0].querySelectorAll(".vx-create-version-option__badge")).toHaveLength(0);
    await act(async () => button("Beta & Alpha").click());
    expect(rows().map(row => [row.dataset.value, row.querySelector(".vx-create-version-option__badge")?.textContent]))
      .toEqual([["b1.7.3", "Beta"], ["a1.2.6", "Alpha"]]);
  });

  it("moves the pick with the arrow, Home, End and page keys, and installs the version it lands on", async () => {
    await open();
    await press("ArrowDown");
    expect(picked()?.dataset.value).toBe("1.21.3");
    await press("End");
    expect(picked()?.dataset.value).toBe("1.20.1");
    await press("ArrowDown");
    expect(picked()?.dataset.value).toBe("1.20.1");
    await press("Home");
    expect(picked()?.dataset.value).toBe("1.21.4");
    await press("ArrowUp");
    expect(picked()?.dataset.value).toBe("1.21.4");
    await press("PageDown");
    expect(picked()?.dataset.value).toBe("1.20.6");
    await press("PageUp");
    expect(picked()?.dataset.value).toBe("1.21.4");
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    await act(async () => { list()!.dispatchEvent(enter); });
    expect(commandMock.mock.calls.some(([name]) => name === "create_game_instance")).toBe(false);
    await act(async () => rows().find(row => row.dataset.value === "1.20.4")!.click());
    expect(picked()?.dataset.value).toBe("1.20.4");
    expect(list()!.getAttribute("aria-activedescendant")).toBe(picked()!.id);
    await act(async () => primary().click());
    expect(commandMock).toHaveBeenCalledWith("create_game_instance", expect.objectContaining({ gameVersion: "1.20.4", loader: "vanilla" }));
  });

  it("forgets a CurseForge key typed for one import when the dialog closes", async () => {
    const key = () => container.querySelector<HTMLInputElement>('input[type="password"]')!;
    await open();
    await act(async () => button("Import modpack").click());
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(key(), "one-off-key");
      key().dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(key().value).toBe("one-off-key");
    await open(false);
    await open();
    await act(async () => button("Import modpack").click());
    expect(key().value).toBe("");
  });

  it("keeps the picked row in view when the keyboard moves it past the list's edge", async () => {
    await open();
    const element = layOutList();
    await press("End");
    expect(element.scrollTop).toBe(7 * 44 + 44 - 88);
    await press("Home");
    expect(element.scrollTop).toBe(0);
  });

  it("leaves a list the user scrolled where it is when the launcher renders the dialog again", async () => {
    await open();
    // Opening shows the pick on the next frame; only what comes after it counts here.
    await nextFrame();
    const element = layOutList();
    await press("End");
    expect(element.scrollTop).toBe(264);
    // The wheel scrolls back up to browse; then a log line or a progress event
    // hands the dialog a new launcher context and it renders again.
    element.scrollTop = 0;
    launcher = { ...launcher };
    await open();
    await open();
    expect(picked()?.dataset.value).toBe("1.20.1");
    expect(element.scrollTop).toBe(0);
  });

  it("shows the pick again when the dialog reopens", async () => {
    await open();
    const element = layOutList();
    await press("End");
    expect(element.scrollTop).toBe(264);
    await open(false);
    // A hidden list loses its scroll position.
    element.scrollTop = 0;
    await open(true);
    await nextFrame();
    expect(picked()?.dataset.value).toBe("1.20.1");
    expect(element.scrollTop).toBe(264);
  });

  it("names the list with the field's visible label, which moves focus to the list", async () => {
    await open();
    const label = document.getElementById(list()!.getAttribute("aria-labelledby")!) as HTMLLabelElement;
    expect(label.tagName).toBe("LABEL");
    expect(label.textContent).toBe("Game version");
    // A label's for cannot point at a list, so the label has none.
    expect(label.hasAttribute("for")).toBe(false);
    expect(list()!.hasAttribute("aria-label")).toBe(false);
    await act(async () => label.click());
    expect(document.activeElement).toBe(list());
  });

  it("clears a suggested version name and swaps the description when switching to import", async () => {
    await open();
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const name = () => container.querySelector<HTMLInputElement>('[id$="-create-instance-name"]')!;
    expect(name().value).toBe("1.21.4");
    expect(container.querySelector(".vx-dialog__header p")?.textContent)
      .toBe("Download and verify files to create an isolated game environment.");
    const tab = (label: string) => [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')]
      .find((item) => item.textContent === label)!;
    await act(async () => tab("Import modpack").click());
    expect(name().value).toBe("");
    expect(container.querySelector(".vx-dialog__header p")?.textContent)
      .toBe("Create an instance from a modpack file; the name defaults to the modpack.");

    // A name the user typed is theirs: switching modes keeps it.
    await act(async () => tab("Version and loader").click());
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name(), "My pack");
      name().dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => tab("Import modpack").click());
    expect(name().value).toBe("My pack");
  });

  it("says inside the list's place when a search matches nothing, and offers nothing to install", async () => {
    await open();
    await search("zzz");
    expect(list()).toBeNull();
    const well = container.querySelector(".vx-create-version-well")!;
    expect(well.getAttribute("data-empty")).toBe("true");
    expect(well.querySelector('[role="status"]')?.textContent).toBe("No versions match the search.");
    expect(primary().disabled).toBe(true);
    await search("1.20");
    expect(rows().map(row => row.dataset.value)).toEqual(["1.20.6", "1.20.4", "1.20.1"]);
    expect(picked()?.dataset.value).toBe("1.20.6");
    expect(primary().disabled).toBe(false);
  });

  it("shows a failed version request with its retry where the list would be", async () => {
    launcher.manifest = null;
    let attempts = 0;
    commandMock.mockImplementation(async (name) => {
      if (name !== "list_versions") return null;
      if (++attempts === 1) throw new Error("fixture-native-diagnostic");
      return manifest;
    });
    await open();
    const well = container.querySelector(".vx-create-version-well")!;
    expect(well.querySelector('[role="alert"]')?.textContent).toContain("Could not load Minecraft versions.");
    await act(async () => button("Retry").click());
    expect(attempts).toBe(2);
    expect(picked()?.dataset.value).toBe("1.21.4");
  });
});

describe("create instance beta.5 layout", () => {
  it("composes a two-column body with the version list first and the loader, name and folder beside it", async () => {
    await open();
    const dialog = container.querySelector<HTMLDialogElement>("dialog.vx-create-dialog")!;
    const columns = [...dialog.querySelectorAll<HTMLElement>(".vx-create-column")];
    expect(columns).toHaveLength(2);
    expect(columns[0].classList.contains("vx-create-column--main")).toBe(true);
    expect(columns[0].querySelector('[role="listbox"]')).not.toBeNull();
    expect(columns[0].querySelector(".vx-create-loader-group")).toBeNull();
    expect(columns[1].querySelector('input[id$="-create-instance-name"]')).not.toBeNull();
    expect(columns[1].querySelector(".vx-create-loader-group")).not.toBeNull();
    // The footer line is the only summary; there is no summary well and no series ruler.
    expect(dialog.querySelector(".vx-create-summary, .vx-version-ruler")).toBeNull();
    // The mode switch sits in the header row; its panel holds both columns.
    expect(dialog.querySelector(".vx-dialog__header-actions .vx-create-modes")).not.toBeNull();
    const form = dialog.querySelector("form")!;
    const panel = dialog.querySelector('[role="tabpanel"]')!;
    expect(panel.classList.contains("vx-create-columns")).toBe(true);
    expect(panel.contains(columns[0]) && panel.contains(columns[1])).toBe(true);
    expect(panel.getAttribute("aria-labelledby")).toBe(container.querySelector('[role="tab"][aria-selected="true"]')!.id);
    // The footer sits outside the scrolling body, Cancel before the primary.
    const footer = dialog.querySelector(".vx-dialog__footer")!;
    const footerButtons = [...footer.querySelectorAll("button")];
    expect(footerButtons[0].textContent).toBe("Cancel");
    expect(footerButtons[1]).toBe(primary());
    expect(primary().getAttribute("form")).toBe(form.id);
    expect(dialog.querySelector(".vx-create-footer__summary")?.textContent).toContain("1.21.4");
    expect(dialog.querySelector(".vx-create-footer__summary")?.textContent).toContain("Vanilla");
  });

  it("puts the initial focus on the version list, where the arrow keys work", async () => {
    await open();
    expect(document.activeElement).toBe(list());
    expect(list()!.hasAttribute("data-dialog-autofocus")).toBe(true);
  });

  it("shows one compact folder row for one folder and a folder select for three", async () => {
    await open();
    expect(container.querySelectorAll(".vx-create-folder-row")).toHaveLength(1);
    expect(container.querySelector('.vx-create-folder-row button[aria-label="Add folder"], .vx-create-folder-row button')).not.toBeNull();
    expect(container.querySelector('[id$="-create-folder"]')).toBeNull();

    const config = {
      ...launcher.data.config,
      gameDirectory: "C:\\Games\\Main\\.minecraft",
      gameFolders: [
        { path: "C:\\Games\\Main\\.minecraft", label: "Main", active: true },
        { path: "C:\\Games\\Second\\.minecraft", label: "Second", active: false },
        { path: "C:\\Games\\Third\\.minecraft", label: "Third", active: false },
      ],
    };
    launcher = { ...launcher, data: { ...launcher.data, config } };
    await open(false);
    await open(true);
    expect(container.querySelectorAll(".vx-create-folder-row")).toHaveLength(0);
    const folder = container.querySelector<HTMLButtonElement>('[id$="-create-folder"]')!;
    expect(folder).not.toBeNull();
    expect(folder.textContent).toContain("Main");
    expect(folder.textContent).toContain("Current");
    expect(container.querySelector(".vx-create-folder-pick button + button, .vx-create-folder-pick > button")).not.toBeNull();
  });

  it.each(["version", "import"] as const)("checks unsaved edits before switching folders for %s", async (mode) => {
    function DirtyEditor() {
      useLeaveGuard(true, { save: () => false, discard: vi.fn() });
      return null;
    }
    const config = { ...launcher.data.config, gameDirectory: "C:\\Main", gameFolders: [
      { path: "C:\\Main", label: "Main", active: true }, { path: "C:\\Second", label: "Second", active: false },
    ] };
    launcher = { ...launcher, data: { ...launcher.data, config } };
    const translator = createLauncherI18n("en-US", "en-US");
    await translator.initPromise;
    await act(async () => root.render(<I18nextProvider i18n={translator}>
      <LeaveGuardProvider>
        <DirtyEditor />
        <CreateInstanceDialog open onOpenChange={onOpenChange} initialPackPath={mode === "import" ? "pack.mrpack" : null} />
      </LeaveGuardProvider>
    </I18nextProvider>));
    const folder = container.querySelector<HTMLButtonElement>('[id$="-create-folder"]')!;
    vi.spyOn(folder, "getBoundingClientRect").mockReturnValue(new DOMRect(400, 160, 240, 38));
    await act(async () => folder.click());
    const second = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find(option => option.textContent?.includes("Second"))!;
    await act(async () => second.click());
    await act(async () => primary(mode).click());
    expect(commandMock.mock.calls.some(([name]) => name === "set_active_game_folder")).toBe(false);
    await act(async () => button("Save").click());
    await act(async () => button("Stay").click());
    expect(commandMock.mock.calls.some(([name]) => name === "set_active_game_folder")).toBe(false);
    expect(onOpenChange).not.toHaveBeenCalled();
    const action = mode === "import" ? "import_modpack" : "create_game_instance";
    expect(commandMock.mock.calls.some(([name]) => name === action)).toBe(false);
    await act(async () => primary(mode).click());
    await act(async () => button("Discard").click());
    expect(commandMock).toHaveBeenCalledWith("set_active_game_folder", { path: "C:\\Second" });
    expect(commandMock).toHaveBeenCalledWith(action, expect.objectContaining(mode === "import"
      ? { path: "pack.mrpack" } : { gameVersion: "1.21.4" }));
  });

  it("does not submit the previous suggestion while a new one is pending", async () => {
    await open();
    const name = container.querySelector<HTMLInputElement>('[id$="-create-instance-name"]')!;
    expect(name.value).toBe("1.21.4");
    commandMock.mockImplementationOnce(() => new Promise(() => {}));
    await press("End");
    await act(async () => {
      name.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    expect(commandMock).toHaveBeenCalledWith("create_game_instance", expect.objectContaining({ gameVersion: "1.20.1", name: undefined }));
  });

  it("shows a failed game folder picker in the dialog and accepts cancellation", async () => {
    await open();
    const add = container.querySelector<HTMLButtonElement>(".vx-create-folder-row button")!;
    commandMock.mockRejectedValueOnce({ code: "storage.pathAuthorizationRequired" });
    await act(async () => add.click());
    expect(container.querySelector("dialog[open]")?.textContent).toContain("Choose or approve this exact path");
    await act(async () => add.click());
    expect(container.querySelector("dialog[open]")?.textContent).not.toContain("Choose or approve this exact path");
    expect(launcher.saveConfig).not.toHaveBeenCalled();
  });

  it("sends no suggested name to a folder it was not checked against", async () => {
    const config = { ...launcher.data.config, gameDirectory: "C:\\Main", gameFolders: [
      { path: "C:\\Main", label: "Main", active: true }, { path: "C:\\Second", label: "Second", active: false },
    ] };
    launcher = { ...launcher, data: { ...launcher.data, config } };
    await open();
    const name = container.querySelector<HTMLInputElement>('[id$="-create-instance-name"]')!;
    expect(name.value).toBe("1.21.4");
    const created = () => commandMock.mock.calls.filter(([called]) => called === "create_game_instance").map(([, args]) => args);

    vi.spyOn(container.querySelector<HTMLElement>('[id$="-create-folder"]')!, "getBoundingClientRect").mockReturnValue(new DOMRect(400, 160, 240, 38));
    await act(async () => container.querySelector<HTMLButtonElement>('[id$="-create-folder"]')!.click());
    const second = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((option) => option.textContent?.includes("Second"))!;
    await act(async () => second.click());
    await act(async () => { primary().click(); for (let tick = 0; tick < 6; tick++) await Promise.resolve(); });
    expect(created()).toHaveLength(1);
    expect(commandMock).toHaveBeenCalledWith("set_active_game_folder", { path: "C:\\Second" });
    expect((created()[0] as { name?: string }).name).toBeUndefined();
  });

  it("settles on the new instance by itself when nobody else listens for it", async () => {
    i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(createElement(I18nextProvider, { i18n: i18n! },
      createElement(CreateInstanceDialog, { open: true, onOpenChange }))));
    await act(async () => { primary().click(); for (let tick = 0; tick < 6; tick++) await Promise.resolve(); });
    expect(launcher.refresh).toHaveBeenCalled();
    expect(launcher.selectInstance).toHaveBeenCalledWith("created-instance");
  });

  it("omits the previous loader version from the OptiFine summary", async () => {
    await open();
    const loader = () => container.querySelector(".vx-create-footer__summary span:nth-child(2)")?.textContent;
    await act(async () => button("Fabric").click());
    expect(loader()).toBe("Fabric 0.16.9");
    await act(async () => button("OptiFine").click());
    expect(loader()).toBe("OptiFine");
    expect(primary().disabled).toBe(true);
  });

  it("reveals the opened loader field when it takes focus, and keeps the row static in the calm tiers", async () => {
    await open();
    const fabric = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')]
      .find(radio => radio.textContent === "Fabric")!;
    await act(async () => fabric.click());
    await nextFrame();
    const slot = container.querySelector<HTMLElement>(".vx-create-loader-slot")!;
    expect(slot.getAttribute("data-static")).toBe("true");
    const select = container.querySelector<HTMLButtonElement>('[id$="-create-loader-version"]')!;
    expect(select.disabled).toBe(false);
    const scroll = vi.fn();
    Object.defineProperty(select, "scrollIntoView", { configurable: true, value: scroll });
    await act(async () => select.focus());
    expect(scroll).toHaveBeenCalledWith({ block: "nearest" });
  });

  it("filters the curated April Fools ids out of Snapshots", async () => {
    launcher.manifest = {
      latestRelease: "1.21.4",
      latestSnapshot: "24w14a",
      versions: [
        at("24w14potato", "snapshot", "2024-04-01T11:07:19+00:00"),
        at("24w14a", "snapshot", "2024-04-03T12:49:39+00:00"),
        at("25w14craftmine", "snapshot", "2025-04-01T15:50:09+00:00"),
        at("1.21.4", "release", "2024-12-03T10:00:00Z"),
      ],
    };
    await open();
    await act(async () => button("April Fools").click());
    expect(rows().map(row => row.dataset.value)).toEqual(["25w14craftmine", "24w14potato"]);
    await act(async () => button("Snapshots").click());
    expect(rows().map(row => row.dataset.value)).toEqual(["24w14a"]);
  });

  it("never submits on Enter, submits on Ctrl+Enter, and closes when the request is accepted", async () => {
    await open();
    const name = container.querySelector<HTMLInputElement>('[id$="-create-instance-name"]')!;
    await act(async () => {
      name.focus();
      name.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(commandMock.mock.calls.some(([commandName]) => commandName === "create_game_instance")).toBe(false);

    const ctrlEnter = new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true });
    await act(async () => {
      name.dispatchEvent(ctrlEnter);
      for (let tick = 0; tick < 6; tick++) await Promise.resolve();
    });
    expect(ctrlEnter.defaultPrevented).toBe(true);
    expect(commandMock).toHaveBeenCalledWith("create_game_instance", expect.objectContaining({
      gameVersion: "1.21.4", loader: "vanilla", loaderVersion: "",
    }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onInstalled).toHaveBeenCalled();
  });

  it("marks the loader versions the launcher cannot install and never picks one", async () => {
    let versions = [
      { id: "3", stable: true, recommended: false, supported: false },
      { id: "2", stable: true, recommended: false, supported: true },
    ];
    commandMock.mockImplementation(async (name) => name === "list_versions" ? manifest : name === "list_loader_versions" ? versions : null);
    const options = () => [...document.querySelectorAll<HTMLElement>('[role="listbox"]:not([id$="-create-game-version"]) [role="option"]')]
      .map(option => [option.textContent, option.getAttribute("aria-disabled")]);
    const select = () => container.querySelector<HTMLButtonElement>('[role="combobox"][id$="-create-loader-version"]')!;
    const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("role") === "combobox" ? new DOMRect(24, 300, 260, 48) : new DOMRect();
    });
    await open();
    await act(async () => button("Forge").click());
    expect(select().textContent).toBe("2");
    expect(primary().disabled).toBe(false);
    await act(async () => select().click());
    expect(options()).toEqual([["3 / Not supported", "true"], ["2", null]]);
    layout.mockRestore();

    versions = versions.slice(0, 1);
    await act(async () => button("NeoForge").click());
    expect(select().textContent).toBe("Select loader version");
    expect(primary().disabled).toBe(true);

    versions = [];
    await act(async () => button("Quilt").click());
    expect(select().textContent).toBe("No loader versions available");
  });
});

describe("primary button width glide", () => {
  const originalDescriptors = Object.getOwnPropertyDescriptors(HTMLElement.prototype);
  const originalAnimate = (Element.prototype as { animate?: unknown }).animate;

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
    for (const name of ["offsetWidth", "offsetHeight"] as const) {
      Object.defineProperty(HTMLElement.prototype, name, originalDescriptors[name]);
    }
    if (originalAnimate === undefined) {
      delete (Element.prototype as { animate?: unknown }).animate;
    } else {
      Element.prototype.animate = originalAnimate as typeof Element.prototype.animate;
    }
  });

  function setupGlideLayout() {
    let now = 1000;
    let nextId = 1;
    const frames = new Map<number, FrameRequestCallback>();
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = nextId++;
      frames.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      frames.delete(id);
    });
    vi.spyOn(performance, "now").mockImplementation(() => now);
    Element.prototype.animate = vi.fn(() => ({ cancel() {} }) as unknown as Animation);

    const observers: Array<{ callback: ResizeObserverCallback; targets: Set<Element>; reported: Map<Element, { width: number; height: number }> }> = [];
    const labelSize = (el: Element): { width: number; height: number } => {
      if (el.classList.contains("vx-size-glide")) {
        const box = el as HTMLElement;
        const inner = box.querySelector(":scope > .vx-size-glide__content");
        const innerSize = inner ? labelSize(inner) : { width: 0, height: 0 };
        return {
          width: box.style.width ? Number.parseFloat(box.style.width) : innerSize.width,
          height: box.style.height ? Number.parseFloat(box.style.height) : innerSize.height,
        };
      }
      if (el.classList.contains("vx-size-glide__content")) {
        const live = el.querySelector(":scope > .vx-size-glide__layer:not([data-leaving])") ?? el;
        const text = live.textContent?.trim() ?? "";
        if (text === "Install and prepare game") return { width: 97, height: 20 };
        if (text === "Import modpack") return { width: 69, height: 20 };
        return { width: 80, height: 20 };
      }
      return { width: 0, height: 0 };
    };

    Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
      configurable: true,
      get() { return labelSize(this).width; },
    });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
      configurable: true,
      get() { return labelSize(this).height; },
    });

    vi.stubGlobal("ResizeObserver", class {
      readonly callback: ResizeObserverCallback;
      readonly targets = new Set<Element>();
      readonly reported = new Map<Element, { width: number; height: number }>();
      constructor(callback: ResizeObserverCallback) {
        this.callback = callback;
        observers.push(this);
      }
      observe(target: Element) {
        this.targets.add(target);
        this.reported.set(target, { width: -1, height: -1 });
      }
      unobserve(target: Element) {
        this.targets.delete(target);
        this.reported.delete(target);
      }
      disconnect() {
        this.targets.clear();
      }
    });

    const deliverObservers = () => {
      for (const observer of [...observers]) {
        const entries: ResizeObserverEntry[] = [];
        for (const [target, prev] of observer.reported) {
          const next = labelSize(target);
          if (next.width === prev.width && next.height === prev.height) continue;
          observer.reported.set(target, next);
          entries.push({ target, contentRect: next as DOMRectReadOnly } as unknown as ResizeObserverEntry);
        }
        if (entries.length) observer.callback(entries, observer as unknown as ResizeObserver);
      }
    };

    const advanceFrame = async (ms = 16) => {
      await act(async () => {
        now += ms;
        const due = [...frames.values()];
        frames.clear();
        for (const cb of due) cb(now);
        deliverObservers();
      });
    };

    return { deliverObservers, advanceFrame, frames };
  }

  it("glides the primary button width smoothly without stretching text when switching modes in full motion", async () => {
    appearance.effects = "full";
    appearance.reducedMotion = false;
    document.documentElement.dataset.effects = "full";
    const { deliverObservers, advanceFrame, frames } = setupGlideLayout();

    await open();
    await act(async () => { deliverObservers(); });

    const btn = container.querySelector<HTMLButtonElement>('.vx-dialog__footer [data-create-primary="version"]')!;
    const glideBox = () => btn.querySelector<HTMLElement>(".vx-size-glide");
    expect(glideBox()).not.toBeNull();
    expect(glideBox()!.style.width).toBe("");

    const importTab = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')]
      .find((item) => item.textContent === "Import modpack")!;
    await act(async () => { importTab.click(); });

    expect(container.querySelector('.vx-dialog__footer [data-create-primary="import"]')).toBe(btn);
    expect(glideBox()!.style.width).toBe("97px");

    const widths: number[] = [];
    for (let i = 0; i < 20 && glideBox()!.style.width; i += 1) {
      await advanceFrame(16);
      if (glideBox()!.style.width) widths.push(Number.parseFloat(glideBox()!.style.width));
    }
    expect(widths.filter((w) => w > 69.5 && w < 96.5).length, JSON.stringify(widths)).toBeGreaterThanOrEqual(4);
    for (let i = 1; i < widths.length; i += 1) {
      expect(widths[i]).toBeLessThan(widths[i - 1]);
    }
    // Text layers do not squash or stretch with scale transforms.
    for (const layer of btn.querySelectorAll<HTMLElement>(".vx-size-glide__layer")) {
      expect(layer.style.transform).toBe("");
    }
    while (frames.size) await advanceFrame(16);
    expect(glideBox()!.style.width).toBe("");
  });

  it.each([
    { effects: "lite" as const, reducedMotion: false },
    { effects: "full" as const, reducedMotion: true },
  ])("updates the primary button width immediately without gliding in calm tiers (%j)", async (override) => {
    appearance.effects = override.effects;
    appearance.reducedMotion = override.reducedMotion;
    document.documentElement.dataset.effects = override.effects;
    const { deliverObservers } = setupGlideLayout();

    await open();
    await act(async () => { deliverObservers(); });

    const btn = container.querySelector<HTMLButtonElement>('.vx-dialog__footer [data-create-primary="version"]')!;
    const importTab = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')]
      .find((item) => item.textContent === "Import modpack")!;
    await act(async () => { importTab.click(); });

    expect(container.querySelector('.vx-dialog__footer [data-create-primary="import"]')).toBe(btn);
    expect(btn.querySelector<HTMLElement>(".vx-size-glide")?.style.width ?? "").toBe("");
    expect(btn.querySelectorAll("[data-leaving]")).toHaveLength(0);
  });
});
