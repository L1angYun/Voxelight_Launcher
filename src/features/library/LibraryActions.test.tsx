// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetViewState } from "../../app/viewState";
import type { LauncherContextValue } from "../../app/controller/types";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Config, type Instance } from "../../lib/launcher";
import { LibraryPage } from "./LibraryPage";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()), command: vi.fn(), desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => <div className={className}>{children}</div>,
}));
vi.mock("../../visual/overture/OvertureProvider", () => ({ useOverture: () => ({ play: vi.fn() }) }));

const MAIN = "C:\\Games\\Main";
const OTHER = "D:\\Games\\Other";
const commandMock = vi.mocked(command);
const confirmMock = vi.fn<ConfirmFn>();
let launcher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;

function instance(id: string, name: string, overrides: Partial<Instance> = {}): Instance {
  return {
    id, name, versionId: name, gameDirectory: `${MAIN}\\versions\\${name}`, gameFolder: MAIN, kind: "version",
    createdAt: "2026-11-03T08:00:00Z", category: "", notes: "", totalPlayTime: 0, loader: "vanilla", loaderVersion: "", ...overrides,
  };
}

function fixture(instances: Instance[], config: Partial<Config> = {}): LauncherContextValue {
  const shown: Config = { ...defaults, gameDirectory: MAIN, gameFolders: [
    { path: MAIN, label: "Main", active: true }, { path: OTHER, label: "Other", active: false },
  ], ...config };
  return {
    bootstrapped: true, data: { config: shown, accounts: [], instances, installedVersions: [], capabilities: {} }, config: shown,
    manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [] }, activeAccount: undefined,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined,
      hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: instances[0], selectedVersion: undefined, selectedVersionId: instances[0]?.versionId ?? "",
    selectedRunningGame: undefined, running: [], preparing: false, progress: null, resourceProgress: null, logs: [], busy: "",
    notice: null, gamePid: undefined,
    reload: vi.fn(async () => {}), refresh: vi.fn(async () => { await launcher.reload(); return true; }),
    saveConfig: vi.fn(async (next) => next), setTourCompleted: vi.fn(async () => shown), setConfig: vi.fn(),
    selectInstance: vi.fn(), selectVersion: vi.fn(), watchSelection: () => () => true,
    launch: vi.fn(async () => {}), launchMultiplayer: vi.fn(async () => {}), stop: vi.fn(async () => {}),
    cancelPreparation: vi.fn(async () => {}),
    run: vi.fn(async (_key, action) => { try { return await action(); } catch { return undefined; } }), dismissNotice: vi.fn(),
  };
}

async function render(props: Parameters<typeof LibraryPage>[0] = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <ConfirmContext.Provider value={confirmMock}><LibraryPage {...props} /></ConfirmContext.Provider>
  </I18nextProvider>));
}
const buttons = (scope: ParentNode = document) => [...scope.querySelectorAll<HTMLButtonElement>("button")];
function button(label: string, scope: ParentNode = document) {
  const found = buttons(scope).find((item) => item.textContent?.trim() === label || item.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}
const click = (target: HTMLElement, init: MouseEventInit = {}) =>
  act(async () => { target.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ...init })); });
const card = (id: string) => container.querySelector<HTMLElement>(`[data-instance-id="${id}"]`)!;
const select = (id: string) => card(id).querySelector<HTMLButtonElement>(".vx-instance-card__select")!;
const checked = () => [...container.querySelectorAll<HTMLElement>("[data-instance-id]")]
  .filter((item) => item.querySelector<HTMLInputElement>('input[type="checkbox"]')?.checked)
  .map((item) => item.dataset.instanceId);
const calls = (name: string) => commandMock.mock.calls.filter(([called]) => called === name).map(([, args]) => args);
async function selectCards(...ids: string[]) {
  await click(button("Select multiple"));
  for (const id of ids) await click(select(id));
}
async function chooseInMenu(trigger: HTMLElement, label: string) {
  vi.spyOn(trigger, "getBoundingClientRect").mockReturnValue(new DOMRect(400, 160, 38, 38));
  await click(trigger);
  const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((entry) => entry.textContent === label);
  if (!item) throw new Error(`Missing menu item: ${label}`);
  await click(item);
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  resetViewState();
  launcher = fixture([instance("a", "Alpha"), instance("b", "Beta"), instance("c", "Gamma")]);
  confirmMock.mockReset().mockResolvedValue(true);
  commandMock.mockReset().mockImplementation(async (name) => {
    if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
    if (["list_local_resources", "list_worlds", "list_screenshots"].includes(name)) return [];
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
  vi.unstubAllGlobals();
});

describe("library actions on several instances", () => {
  it("hides every kind of instance reversibly, without asking", async () => {
    launcher = fixture([instance("a", "Alpha"), instance("managed", "Old record", { kind: "managed", gameFolder: "" })]);
    await render();
    await selectCards("a", "managed");
    await click(button("Hide"));
    expect(confirmMock).not.toHaveBeenCalled();
    expect(calls("remove_instance")).toEqual([
      { instanceId: "a", hide: true }, { instanceId: "managed", hide: true },
    ]);
  });

  it("hides an instance from before version folders from its card", async () => {
    launcher = fixture([instance("managed", "Old record", { kind: "managed", gameFolder: "" })]);
    await render();
    await chooseInMenu(button("More", card("managed")), "Hide");
    expect(confirmMock).not.toHaveBeenCalled();
    expect(calls("remove_instance")).toEqual([{ instanceId: "managed", hide: true }]);
  });

  it.each(["another folder", "another instance", "nowhere"])("hands the focus on after hiding, unless it went to %s", async (went) => {
    let finish!: () => void;
    vi.mocked(launcher.reload).mockImplementation(() => new Promise<void>((resolve) => { finish = resolve; }));
    await render();
    await chooseInMenu(button("More", card("a")), "Hide");
    const { config, data } = launcher;
    const other = went === "another folder", shown = other ? { ...config, gameDirectory: OTHER } : config;
    const instances = [...data.instances.slice(1), instance("d", "Delta", { gameFolder: OTHER }), instance("e", "Epsilon", { gameFolder: OTHER })];
    launcher = { ...launcher, config: shown, data: { ...data, config: shown, instances } };
    await render();
    const to = { "another folder": "e", "another instance": "c", nowhere: undefined }[went];
    if (to) await act(async () => select(to).focus());
    await act(async () => finish());
    expect(document.activeElement).toBe(select(to ?? "b"));
  });

  it("keeps the focus on an instance whose tick box leaves with the selection", async () => {
    let finish!: () => void;
    vi.mocked(launcher.reload).mockImplementation(() => new Promise<void>((resolve) => { finish = resolve; }));
    await render();
    await selectCards("a");
    await click(button("Hide"));
    await act(async () => card("c").querySelector<HTMLInputElement>('input[type="checkbox"]')!.focus());
    await act(async () => finish());
    expect(card("c").querySelector('input[type="checkbox"]')).toBeNull();
    expect(document.activeElement).toBe(select("c"));
  });

  it("reads the list again after a batch that failed midway and keeps the rest selected", async () => {
    commandMock.mockImplementation(async (name, args) => {
      if (name === "remove_instance" && args?.instanceId === "b") throw { code: "internal.unexpected" };
      return null;
    });
    vi.mocked(launcher.reload).mockImplementation(async () => {
      launcher.data = { ...launcher.data, instances: launcher.data.instances.filter((item) => item.id !== "a") };
    });
    await render();
    await selectCards("a", "b");
    await click(button("Hide"));
    expect(launcher.reload).toHaveBeenCalledTimes(1);
    await render();
    expect(checked()).toEqual(["b"]);
    expect(button("Hide").disabled).toBe(false);
  });

  it("runs one batch however often its action is pressed", async () => {
    let finish!: () => void;
    commandMock.mockImplementation(async (name) => {
      if (name === "remove_instance") await new Promise<void>((resolve) => { finish = resolve; });
      return null;
    });
    await render();
    await selectCards("a");
    const hide = button("Hide");
    await act(async () => { hide.click(); hide.click(); });
    expect(calls("remove_instance")).toHaveLength(1);
    expect(button("Hide").disabled).toBe(true);
    await act(async () => finish());
  });

  it("selects the range as the groups draw it", async () => {
    // Drawn as Fabric, Forge, then the plain ones, whatever the sort order is.
    launcher = fixture([
      instance("plain", "Alpha"), instance("forge", "Beta", { loader: "forge" }),
      instance("fabric", "Gamma", { loader: "fabric" }), instance("plain-2", "Omega"),
    ]);
    await render();
    const drawn = [...container.querySelectorAll<HTMLElement>("[data-instance-id]")].map((item) => item.dataset.instanceId);
    expect(drawn.slice(0, 2)).toEqual(["fabric", "forge"]);
    await selectCards("fabric");
    await click(select("forge"), { shiftKey: true });
    expect(checked()).toEqual(["fabric", "forge"]);
  });
});

describe("interrupted restores and modpack updates", () => {
  const parked = { instanceId: "parked", name: "Parked", kind: "packUpdate", missing: true };
  const notice = () => container.querySelector<HTMLElement>(".vx-library-interrupted__item");

  it("offers retry when interrupted instances cannot be listed", async () => {
    let attempts = 0;
    commandMock.mockImplementation(async (name) => {
      if (name !== "list_interrupted_instances") return [];
      if (++attempts === 1) throw { code: "internal.unexpected" };
      return [parked];
    });
    await render();
    const section = container.querySelector<HTMLElement>(".vx-library-interrupted")!;
    expect(section.textContent).toContain("Could not check for interrupted restores or modpack updates.");
    await click(button("Retry", section));
    expect(section.textContent).toContain("Parked");
    expect(section.textContent).not.toContain("Retry");
  });

  it("removes a recovered instance even if the launcher refresh fails", async () => {
    vi.mocked(launcher.refresh).mockResolvedValue(false);
    commandMock.mockImplementation(async (name) => {
      if (name === "list_interrupted_instances" && !calls("recover_instance_restore").length) return [parked];
      return [];
    });
    await render();
    await click(button("Recover"));
    expect(launcher.refresh).toHaveBeenCalledOnce();
    expect(notice()).toBeNull();
    expect(calls("recover_instance_restore")).toHaveLength(1);
  });

  it("offers the recovery of an instance the library cannot list, and reads the library again", async () => {
    let interrupted = [parked];
    commandMock.mockImplementation(async (name) => {
      if (name === "list_interrupted_instances") return interrupted;
      if (name === "recover_instance_restore") { interrupted = []; return {}; }
      return null;
    });
    confirmMock.mockResolvedValueOnce(false);
    await render();
    expect(notice()?.textContent).toContain('The modpack update of “Parked” was interrupted.');
    expect(notice()?.textContent).toContain("It is missing from the library until you recover it.");
    await click(button("Recover"));
    expect(calls("recover_instance_restore")).toEqual([]);
    await click(button("Recover"));
    expect(confirmMock.mock.calls[1][0]).toContain('Undo the interrupted modpack update of “Parked”');
    expect(calls("recover_instance_restore")).toEqual([{ instanceId: "parked" }]);
    expect(launcher.reload).toHaveBeenCalledTimes(1);
    await act(async () => { await vi.waitFor(() => expect(notice()).toBeNull()); });
  });

  it("keeps the entry and names the folders when the recovery fails", async () => {
    commandMock.mockImplementation(async (name) => {
      if (name === "list_interrupted_instances") return [parked];
      if (name === "recover_instance_restore") throw {
        code: "backup.restoreRecoveryRequired",
        params: { kind: "packUpdate", currentDirectory: "C:\\Games\\Main\\versions\\Parked", previousDirectory: "C:\\Games\\Main\\kept" },
      };
      return null;
    });
    await render();
    await click(button("Recover"));
    expect(notice()?.querySelector('[role="alert"]')?.textContent).toContain("The modpack update did not finish.");
    expect(notice()?.textContent).toContain("C:\\Games\\Main\\kept");
    expect(button("Recover").disabled).toBe(false);
    expect(launcher.reload).not.toHaveBeenCalled();
  });
});

describe("library details", () => {
  it.each(["drawer", "page"] as const)("opens the requested tab in the %s at once", async (presentation) => {
    await render({ detailRequest: { instanceId: "b", tab: "content", requestId: 1, presentation } });
    expect(container.querySelector('.vx-instance-tabstrip [role="tab"][aria-selected="true"]')?.getAttribute("data-tab")).toBe("content");
  });

  it.each(["drawer", "page"] as const)("analyses a crash once when its report is asked for in the %s", async (presentation) => {
    await render({ detailRequest: { instanceId: "b", tab: "logs", report: true, requestId: 1, presentation } });
    expect(calls("diagnose_instance")).toHaveLength(1);
    const tab = (id: string) => container.querySelector<HTMLElement>(`.vx-instance-tabstrip [role="tab"][data-tab="${id}"]`)!;
    await click(tab("overview"));
    await click(tab("logs"));
    expect(calls("diagnose_instance")).toHaveLength(1);
    await render({ detailRequest: { instanceId: "b", tab: "logs", report: true, requestId: 2, presentation } });
    expect(calls("diagnose_instance")).toHaveLength(2);
    await render({ detailRequest: { instanceId: "b", tab: "logs", requestId: 3, presentation } });
    expect(calls("diagnose_instance")).toHaveLength(2);
  });

  it.each(["drawer", "page"] as const)("closes deleted settings in the %s even when the launcher cannot refresh", async (presentation) => {
    vi.mocked(launcher.refresh).mockResolvedValue(false);
    confirmMock.mockResolvedValue(false);
    const rest = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_instance_dependants" ? [] : rest(name, args));
    await render({ detailRequest: { instanceId: "a", tab: "settings", requestId: 1, presentation } });
    const field = container.querySelector<HTMLInputElement>("#instance-name")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, "Draft");
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(button("Delete instance"));
    await click(document.querySelector<HTMLButtonElement>("[data-delete-recycle]")!);
    expect(calls("delete_instance")).toHaveLength(1);
    expect(launcher.refresh).toHaveBeenCalledOnce();
    expect(confirmMock).not.toHaveBeenCalled();
    expect(container.querySelector(".vx-settings-form")).toBeNull();
  });

  it("asks about unsaved settings before Back leaves the full page", async () => {
    confirmMock.mockResolvedValue(false);
    await render({ detailRequest: { instanceId: "a", tab: "settings", requestId: 1, presentation: "page" } });
    const name = container.querySelector<HTMLInputElement>(".vx-settings-form input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, "Draft name");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(button("Back"));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(container.querySelector<HTMLInputElement>(".vx-settings-form input")?.value).toBe("Draft name");
    confirmMock.mockResolvedValue(true);
    await click(button("Back"));
    expect(container.querySelector(".vx-settings-form")).toBeNull();
  });

  it("leaves the details the user opened alone when a background install ends", async () => {
    let finish!: (value: Instance) => void;
    launcher.manifest = { latestRelease: "1.21.1", latestSnapshot: "", versions: [{ id: "1.21.1", type: "release", releaseTime: "2024-08-08T00:00:00Z", url: "" }] };
    commandMock.mockImplementation(async (name) => {
      if (name === "list_versions") return launcher.manifest;
      if (name === "suggest_instance_name") return "1.21.1";
      if (name === "create_game_instance") return new Promise((resolve) => { finish = resolve; });
      if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
      return null;
    });
    await render();
    await click(button("Create instance"));
    await click(container.querySelector<HTMLButtonElement>('[data-create-primary="version"]')!);
    await click(select("b"));
    const title = () => container.querySelector(".vx-detail-header h1")?.textContent;
    expect(title()).toBe("Beta");
    vi.mocked(launcher.reload).mockImplementation(async () => {
      launcher.data = { ...launcher.data, instances: [...launcher.data.instances, instance("new", "Newest")] };
    });
    await act(async () => finish(instance("new", "Newest")));
    expect(launcher.selectInstance).toHaveBeenCalledWith("new");
    expect(title()).toBe("Beta");
  });

  it("keeps the selection when Play is pressed while another game is being prepared", async () => {
    launcher = { ...launcher, preparing: true, preparingInstanceId: "a" };
    await render();
    expect(button("Cancel", card("a"))).toBeDefined();
    await click(button("Play", card("b")));
    expect(launcher.selectInstance).not.toHaveBeenCalled();
    expect(launcher.launch).toHaveBeenCalledWith("b");
  });
});

describe("library folders", () => {
  const folderRow = (label: string) => [...container.querySelectorAll<HTMLElement>(".vx-library-folder")]
    .find((row) => row.textContent?.includes(label))!;

  it("marks a disconnected game folder and restores its cards on refresh", async () => {
    let connected = false;
    commandMock.mockImplementation(async (name) => {
      if (name === "list_game_folder_counts") return [
        { path: MAIN, instances: 3, available: connected },
        { path: OTHER, instances: 2, available: true },
      ];
      return null;
    });
    await render();
    expect(folderRow("Main").textContent).toContain("Drive not connected");
    expect(folderRow("Other").textContent).not.toContain("Drive not connected");
    expect(container.querySelector(".vx-library-empty-panel")?.textContent).toContain("Connect the drive to see your instances again.");
    expect(card("a")).toBeNull();

    connected = true;
    await click(button("Refresh"));
    expect(launcher.reload).toHaveBeenCalled();
    launcher.data = { ...launcher.data, instances: [...launcher.data.instances] };
    await render();
    expect(folderRow("Main").textContent).not.toContain("Drive not connected");
    expect(button("Play", card("a")).disabled).toBe(false);
  });

  it("shows a disconnected folder from the initial listing before counts arrive", async () => {
    launcher = fixture([instance("a", "Alpha")], { gameFolders: [
      { path: MAIN, label: "Main", active: true, available: true },
      { path: OTHER, label: "Other", active: false, available: false },
    ] });
    await render();
    expect(folderRow("Main").textContent).not.toContain("Drive not connected");
    expect(folderRow("Other").textContent).toContain("Drive not connected");
    expect(button("Play", card("a")).disabled).toBe(false);
  });

  it("does not let counts from a previous refresh hide a disconnected drive", async () => {
    commandMock.mockImplementation(async (name) => name === "list_game_folder_counts"
      ? [{ path: MAIN, instances: 3, available: true }] : null);
    await render();
    expect(card("a")).not.toBeNull();
    commandMock.mockResolvedValue(null);
    launcher = fixture([instance("a", "Alpha")], { gameFolders: [
      { path: MAIN, label: "Main", active: true, available: false },
    ] });
    await render();
    expect(folderRow("Main").textContent).toContain("Drive not connected");
    expect(card("a")).toBeNull();
  });

  it("reads the instances again when the drive is back before the Library opens", async () => {
    commandMock.mockImplementation(async (name) => name === "list_game_folder_counts"
      ? [{ path: MAIN, instances: 1, available: true }] : null);
    launcher = fixture([], { gameFolders: [{ path: MAIN, label: "Main", active: true, available: false }] });
    await render();
    // The list still comes from the start, when the drive was away: never an
    // empty folder that offers to create the first instance.
    expect(folderRow("Main").textContent).toContain("Drive not connected");
    expect(launcher.reload).toHaveBeenCalledTimes(1);

    // A drive that answers one check and not the other does not reload forever.
    launcher = { ...launcher, data: { ...launcher.data, instances: [] } };
    await render();
    expect(launcher.reload).toHaveBeenCalledTimes(1);

    launcher = { ...fixture([instance("a", "Alpha")], { gameFolders: [{ path: MAIN, label: "Main", active: true, available: true }] }), reload: launcher.reload };
    await render();
    expect(folderRow("Main").textContent).not.toContain("Drive not connected");
    expect(card("a")).not.toBeNull();
  });

  it("repeats the failed folder action from its Retry", async () => {
    let fail = true;
    commandMock.mockImplementation(async (name) => {
      if (name === "set_active_game_folder" && fail) throw { code: "internal.unexpected" };
      return null;
    });
    await render();
    await click(folderRow("Other").querySelector<HTMLButtonElement>('[role="option"]')!);
    fail = false;
    await click(button("Retry"));
    expect(calls("set_active_game_folder")).toEqual([{ path: OTHER }, { path: OTHER }]);
    expect(buttons().some((item) => item.textContent === "Retry")).toBe(false);
  });

  it("replays a folder move by path against the current folder names and order", async () => {
    vi.mocked(launcher.saveConfig).mockRejectedValueOnce({ code: "internal.unexpected" });
    await render();
    await chooseInMenu(folderRow("Other").querySelector<HTMLElement>(".vx-library-folder__menu")!, "Move up");
    launcher.config = { ...launcher.config, gameFolders: [
      { path: "C:\\New", label: "New", active: false },
      ...launcher.config.gameFolders.map(folder => folder.path === MAIN ? { ...folder, label: "Renamed" } : folder),
    ] };
    launcher.data = { ...launcher.data, config: launcher.config };
    await render();
    await click(button("Retry"));
    const saved = vi.mocked(launcher.saveConfig).mock.calls.at(-1)![0];
    expect(saved.gameFolders.map(folder => folder.label)).toEqual(["New", "Other", "Renamed"]);
  });

  it("retires a failed folder move when another folder edit succeeds", async () => {
    vi.mocked(launcher.saveConfig).mockRejectedValueOnce({ code: "internal.unexpected" });
    await render();
    await chooseInMenu(folderRow("Other").querySelector<HTMLElement>(".vx-library-folder__menu")!, "Move up");
    expect(button("Retry")).toBeDefined();
    await chooseInMenu(folderRow("Main").querySelector<HTMLElement>(".vx-library-folder__menu")!, "Move down");
    expect(launcher.saveConfig).toHaveBeenCalledTimes(2);
    expect(buttons().some(item => item.textContent === "Retry")).toBe(false);
  });

  it("compares resolved versions and leaves an unreadable profile unmarked", async () => {
    commandMock.mockImplementation(async (name, args) =>
      name === "get_resource_context" && args?.instanceId !== "c" ? { gameVersion: "1.21.1" } : null);
    await render();
    await selectCards("a", "b", "c");
    await click(button("Compare"));
    const cells = [...document.querySelectorAll<HTMLElement>(".vx-compare-table tbody tr:first-child td")];
    expect(cells.map(cell => cell.textContent)).toEqual(["1.21.1", "1.21.1", ""]);
    expect(cells.some(cell => cell.dataset.diff)).toBe(false);
    await click(document.querySelectorAll<HTMLButtonElement>(".vx-compare-pin")[2]);
    expect(cells.some(cell => cell.dataset.diff)).toBe(false);
  });

  it("removes a folder and its instances' settings in one native write, then focuses the folder left", async () => {
    vi.mocked(launcher.reload).mockImplementation(async () => {
      launcher.config = { ...launcher.config, gameFolders: launcher.config.gameFolders.filter((folder) => folder.path !== OTHER) };
      launcher.data = { ...launcher.data, config: launcher.config };
    });
    await render();
    await chooseInMenu(folderRow("Other").querySelector<HTMLElement>(".vx-library-folder__menu")!, "Remove from list");
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    await click(dialog.querySelectorAll<HTMLInputElement>('input[type="radio"]')[1]);
    await click(button("Remove from list", dialog));
    expect(calls("remove_game_folder_settings")).toEqual([{ path: OTHER, nextActive: MAIN }]);
    expect(launcher.saveConfig).not.toHaveBeenCalled();
    await render();
    expect(folderRow("Other")).toBeUndefined();
    expect(document.activeElement).toBe(folderRow("Main").querySelector('[role="option"]'));
  });

  it("compares only the selected instances the filter still shows", async () => {
    launcher = fixture([instance("a", "Alpha"), instance("b", "Alpine"), instance("c", "Gamma")]);
    await render();
    await selectCards("a", "b", "c");
    const search = container.querySelector<HTMLInputElement>('input[type="search"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, "Alp");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(button("Compare"));
    const sheet = document.querySelector<HTMLElement>("dialog[open]")!;
    const compared = [...sheet.querySelectorAll("thead th")].map((cell) => cell.textContent).join(" | ");
    expect(compared).toContain("Alpha");
    expect(compared).toContain("Alpine");
    expect(compared).not.toContain("Gamma");
  });

  it("updates hidden rows without reopening the dialog after a late restore", async () => {
    let finish!: () => void;
    const restored = new Promise<void>(resolve => { finish = resolve; });
    commandMock.mockImplementation(async name => {
      if (name === "list_hidden_instances") return [instance("pine", "Pine"), instance("cedar", "Cedar")];
      if (name === "restore_instance") return restored;
      return null;
    });
    await render();
    await click(button("Hidden", container));
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    await click(button("Restore", dialog));
    await act(async () => { dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(dialog.open).toBe(false);
    await act(async () => finish());
    expect(launcher.refresh).toHaveBeenCalled();
    expect(dialog.textContent).not.toContain("Pine");
    expect(dialog.textContent).toContain("Cedar");
    expect(dialog.open).toBe(false);
  });

  it("says why the hidden instances could not be listed and retries in place", async () => {
    let fail = true;
    commandMock.mockImplementation(async (name) => {
      if (name !== "list_hidden_instances") return null;
      if (fail) throw { code: "internal.unexpected" };
      return [instance("hidden", "Hidden world")];
    });
    await render();
    await click(buttons(container).find((item) => item.matches(".vx-library-rail__action") && item.textContent === "Hidden")!);
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    expect(dialog.querySelector('[role="alert"], .vx-notice')).not.toBeNull();
    expect(dialog.textContent).not.toContain("No hidden instances");
    fail = false;
    await click(button("Retry", dialog));
    expect(dialog.textContent).toContain("Hidden world");
  });
});
