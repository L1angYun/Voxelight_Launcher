// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { GlassProvider } from "../../visual/glass/GlassSystem";
import { command, defaults, events, type Account, type Bootstrap, type Instance } from "../../lib/launcher";
import type { LauncherContextValue } from "../../app/controller/types";
import { createLauncherI18n } from "../../i18n";
import { LeaveGuardProvider } from "../../app/leaveGuard";
import { ConfirmContext, ConfirmProvider, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { MultiplayerPage } from "./MultiplayerPage";
import type { ManagedServer, ServerEntry, ServerImportInspection } from "./useMultiplayer";

const mocks = vi.hoisted(() => ({ openUrl: vi.fn() }));
const commandMock = vi.mocked(command);
const eventsMock = vi.mocked(events);
const listeners = new Map<string, (value: unknown) => void>();
let mockLauncher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;
let servers: ServerEntry[];
let managed: ManagedServer;
let pickedPath: string | null;
let inspection: ServerImportInspection;
const confirmMock = vi.fn<ConfirmFn>(async () => true);

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  events: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => mockLauncher,
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
  useOptionalAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: mocks.openUrl }));

const account: Account = {
  id: "fixture-account",
  username: "Fixture",
  uuid: "11111111111111111111111111111111",
  type: "microsoft",
  isSelected: true,
};

/** A version-folder instance, the record the backend resolves for a bare version. */
function versionInstance(versionId: string, overrides: Partial<Instance> = {}): Instance {
  return {
    id: "version-" + versionId,
    name: versionId,
    versionId,
    gameDirectory: "C:\\SyntheticFixture\\versions\\" + versionId,
    createdAt: "2026-01-01T00:00:00Z",
    category: "",
    notes: "",
    totalPlayTime: 0,
    loader: "vanilla",
    loaderVersion: "",
    kind: "version",
    gameFolder: "C:\\SyntheticFixture",
    ...overrides,
  };
}

function managedFixture(): ManagedServer {
  return {
    id: "fixture-server",
    name: "Synthetic server",
    versionId: "1.21.1",
    createdAt: "2026-01-01T00:00:00Z",
    directory: "C:\\SyntheticFixture\\server",
    settings: {
      port: 25565,
      maxPlayers: 20,
      onlineMode: true,
      whitelist: false,
      motd: "Synthetic MOTD",
      difficulty: "normal",
      gamemode: "survival",
      viewDistance: 10,
      maxMemoryMb: 2048,
      bindAddress: "",
    },
    eulaAccepted: false,
    eulaUrl: "https://aka.ms/MinecraftEULA",
    installed: true,
    status: "stopped",
    pid: null,
    exitCode: null,
    error: null,
    javaMajor: 21,
    source: "vanilla",
    software: null,
    jar: null,
  };
}

function fixture(): LauncherContextValue {
  const data: Bootstrap = {
    config: { ...defaults },
    accounts: [account],
    instances: ["1.21.1", "A", "B", "C"].map((id) => versionInstance(id)),
    installedVersions: [{ id: "1.21.1", type: "release", installed: true, launchable: true, javaMajor: 21 }],
    capabilities: {},
  };
  return {
    bootstrapped: true,
    data,
    config: data.config,
    manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [{ id: "1.21.1", type: "release", releaseTime: "", url: "" }] },
    activeAccount: account,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined, hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: undefined,
    selectedVersion: data.installedVersions[0],
    selectedVersionId: "1.21.1",
    selectedRunningGame: undefined,
    running: [],
    preparing: false, progress: null, resourceProgress: null,
    logs: [],
    busy: "",
    notice: null,
    gamePid: undefined,
    reload: vi.fn(async () => {}),
    saveConfig: vi.fn(async (next) => next),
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

async function render(withConfirmDialog = false, withLeaveGuard = false) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  const page = createElement(GlassProvider, { effects: "lite", reducedMotion: true },
    withLeaveGuard ? createElement(LeaveGuardProvider, null, createElement(MultiplayerPage)) : createElement(MultiplayerPage));
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    withConfirmDialog ? createElement(ConfirmProvider, null, page) : createElement(ConfirmContext.Provider, { value: confirmMock }, page))));
}

function button(scope: ParentNode, label: string): HTMLButtonElement {
  const found = Array.from(scope.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.trim() === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

async function click(label: string, scope: ParentNode = container) {
  await act(async () => button(scope, label).click());
}

async function openServerMenu() {
  await act(async () => button(container, "More server actions").click());
  const menu = document.querySelector<HTMLElement>('[role="menu"]');
  if (!menu) throw new Error("Missing server menu");
  return menu;
}

async function chooseServerMenu(label: string) {
  const menu = await openServerMenu();
  await act(async () => button(menu, label).click());
}

async function fill(label: string, value: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing input: ${label}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function dialog() {
  const found = container.querySelector<HTMLDialogElement>("dialog.vx-import-dialog[open]");
  if (!found) throw new Error("Missing import dialog");
  return found;
}

async function chooseSelect(label: string, optionText: string, scope: ParentNode = container) {
  const trigger = scope.querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${label}"]`);
  if (!trigger) throw new Error(`Missing select: ${label}`);
  await act(async () => trigger.click());
  const list = document.querySelector<HTMLElement>(`[role="listbox"][aria-label="${label}"]`);
  if (!list) throw new Error(`Missing listbox: ${label}`);
  const option = [...list.querySelectorAll<HTMLElement>('[role="option"]')]
    .find((candidate) => candidate.textContent?.includes(optionText));
  if (!option) throw new Error(`Missing option: ${optionText}`);
  await act(async () => option.click());
}

async function openImport() {
  await click("Managed servers");
  await click("Import server", container.querySelector(".vx-managed-workbench__tools")!);
  return dialog();
}

function releaseManifest(...ids: string[]) {
  return {
    latestRelease: ids[0] ?? "",
    latestSnapshot: "",
    versions: ids.map((id, index) => ({
      id,
      type: "release",
      releaseTime: `2026-01-${String(ids.length - index).padStart(2, "0")}T00:00:00Z`,
      url: "",
    })),
  };
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.getAttribute("role") === "combobox" || this.getAttribute("aria-haspopup") === "menu"
      ? new DOMRect(24, 120, 260, 48)
      : new DOMRect();
  });
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mockLauncher = fixture();
  servers = [{ index: 0, name: "Fixture server", address: "play.example.invalid:25565", hideAddress: false, snapshot: "fixture-0" }];
  managed = managedFixture();
  pickedPath = "C:\\SyntheticFixture\\paper.jar";
  inspection = {
    kind: "jar",
    software: "Paper",
    minecraftVersion: "1.21.4",
    jars: ["paper.jar"],
    details: [{ jar: "paper.jar", software: "Paper", minecraftVersion: "1.21.4" }],
    defaultJar: "paper.jar",
    totalBytes: 3670016,
    fileCount: 1,
    unsupported: null,
  };
  listeners.clear();
  commandMock.mockReset();
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_servers") return servers;
    if (name === "save_server") {
      const entryIndex = args?.index;
      const entry = args?.entry as ServerEntry | undefined;
      if (typeof entryIndex === "number" && entry) {
        servers = servers.map((server, index) => index === entryIndex
          ? { ...server, name: entry.name, address: entry.address, snapshot: "edited-" + index }
          : server);
        return servers;
      }
      servers = [
        ...servers.map((server) => ({ ...server, snapshot: "saved-" + server.index })),
        { index: 1, name: "Added server", address: "added.example.invalid", hideAddress: false, snapshot: "saved-1" },
      ];
      return servers;
    }
    if (name === "remove_server") {
      servers = [];
      return servers;
    }
    if (name === "ping_server") return { online: true, latencyMs: 42, version: "1.21.1", playersOnline: 3, playersMax: 20, description: "Fixture MOTD" };
    if (name === "discover_lan") return [];
    if (name === "list_managed_servers") return [managed];
    if (name === "read_managed_server_logs") return [{ serverId: managed.id, timestamp: "2026-01-01T00:00:00Z", stream: "stdout", message: "Fixture log" }];
    if (name === "set_managed_server_eula") {
      managed = { ...managed, eulaAccepted: Boolean(args?.accepted) };
      return managed;
    }
    if (name === "start_managed_server") {
      managed = { ...managed, status: "running", pid: 12345 };
      return { serverId: managed.id, status: "running", pid: 12345 };
    }
    if (name === "stop_managed_server") {
      managed = { ...managed, status: "stopped", pid: null };
      return null;
    }
    if (name === "update_managed_server") {
      managed = { ...managed, settings: args?.settings as ManagedServer["settings"] };
      return managed;
    }
    if (name === "create_managed_server") {
      managed = { ...managedFixture(), name: "Created server" };
      return managed;
    }
    if (name === "choose_launcher_path") return pickedPath ? [pickedPath] : null;
    if (name === "inspect_server_import") return inspection;
    if (name === "import_managed_server") {
      const request = args?.request as { name: string; versionId: string; jar: string };
      managed = {
        ...managedFixture(),
        id: "imported-server",
        name: request.name,
        versionId: request.versionId,
        source: "imported",
        software: inspection.software,
        jar: request.jar,
      };
      return managed;
    }
    return null;
  });
  eventsMock.mockReset();
  eventsMock.mockImplementation((name, callback) => {
    listeners.set(name, callback);
    return Promise.resolve(() => listeners.delete(name));
  });
  mocks.openUrl.mockReset();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

describe("multiplayer", () => {
  function deferred<T>() {
    let resolve!: (value: T) => void;
    let reject!: (cause: unknown) => void;
    const promise = new Promise<T>((complete, fail) => { resolve = complete; reject = fail; });
    return { promise, resolve, reject };
  }

  function environmentRows(id: string): ServerEntry[] {
    return [{ ...servers[0], name: `Bookmark ${id}`, address: `${id}.example.invalid`, snapshot: "snapshot-" + id }];
  }

  it("shows the Aurora saved server count only after a successful read", async () => {
    const pending = deferred<ServerEntry[]>();
    const normal = commandMock.getMockImplementation()!;
    let retry = false;
    commandMock.mockImplementation((name, args) => name !== "list_servers" ? normal(name, args)
      : retry ? Promise.resolve([]) : pending.promise);
    const count = () => container.querySelector(".vx-saved-heading .vx-section-heading__count");
    await render();
    expect(count()).toBeNull();
    await act(async () => pending.reject({ code: "storage.stateChanged", params: {} }));
    expect(count()).toBeNull();
    retry = true;
    const button = Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-server-detail button"))
      .find(item => item.textContent === "Retry")!;
    await act(async () => button.click());
    expect(count()?.textContent).toBe("0");
  });

  it("offers another try when the saved servers could not be read", async () => {
    const normal = commandMock.getMockImplementation()!;
    let fail = true;
    commandMock.mockImplementation((name, args) => name !== "list_servers" ? normal(name, args)
      : fail ? Promise.reject({ code: "storage.stateChanged", params: {} }) : Promise.resolve(environmentRows("A")));
    await render();
    const detail = () => container.querySelector<HTMLElement>(".vx-server-detail")!;
    expect(detail().textContent).toContain("The saved servers could not be read");
    expect(detail().querySelector('[class*="lattice-placeholder"]')).toBeNull();
    fail = false;
    const retry = Array.from(detail().querySelectorAll("button")).find((item) => item.textContent === "Retry")!;
    await act(async () => retry.click());
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark A");
  });

  it("never makes A's row actionable while a new B environment is still loading", async () => {
    const pendingB = deferred<ServerEntry[]>();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name !== "list_servers" ? normal(name, args)
      : args?.versionId === "B" ? pendingB.promise : Promise.resolve(environmentRows("A")));
    mockLauncher.selectedVersionId = "A";
    await render();
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark A");

    mockLauncher.selectedVersionId = "B";
    await render();
    const staleRemove = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
      .find((candidate) => candidate.textContent?.trim() === "Remove server");
    if (staleRemove) await act(async () => staleRemove.click());
    expect(commandMock.mock.calls.filter(([name]) => name === "remove_server")).toEqual([]);
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).not.toBe("Bookmark A");
    await act(async () => pendingB.resolve(environmentRows("B")));
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark B");
  });

  it("ignores the delayed B response after C has already displayed its bookmark", async () => {
    const pendingB = deferred<ServerEntry[]>();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name !== "list_servers" ? normal(name, args)
      : args?.versionId === "B" ? pendingB.promise : Promise.resolve(environmentRows(String(args?.versionId))));
    for (const environment of ["A", "B", "C"]) {
      mockLauncher.selectedVersionId = environment;
      await render();
    }
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark C");
    await act(async () => pendingB.resolve(environmentRows("B")));
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark C");
  });

  it("does not reaccept an old A request after leaving and revisiting the same environment", async () => {
    const firstA = deferred<ServerEntry[]>();
    const normal = commandMock.getMockImplementation()!;
    let aRequests = 0;
    commandMock.mockImplementation((name, args) => {
      if (name !== "list_servers") return normal(name, args);
      if (args?.versionId === "B") return Promise.resolve(environmentRows("B"));
      return ++aRequests === 1 ? firstA.promise : Promise.resolve(environmentRows("A-new"));
    });
    for (const environment of ["A", "B", "A"]) {
      mockLauncher.selectedVersionId = environment;
      await render();
    }
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark A-new");
    await act(async () => firstA.resolve(environmentRows("A-old")));
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark A-new");
  });

  it("refreshes on snapshot conflict and leaves the rejection visible for the current environment", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => {
      if (name !== "remove_server") return normal(name, args);
      servers = environmentRows("updated");
      return Promise.reject({ code: "server.snapshotChanged", params: {} });
    });
    await render();
    await chooseServerMenu("Remove server");
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Bookmark updated");
    expect(container.querySelector("[role=alert]")?.textContent).toContain("No bookmark was modified");
    expect(commandMock.mock.calls.filter(([name]) => name === "list_servers")).toHaveLength(2);
  });

  it("retains the complete long server name and offers semantic address break opportunities", async () => {
    servers[0].name = "A very long server name that remains available when the visible title is clamped";
    await render();
    expect(container.querySelector(".vx-server-row__copy h2")?.getAttribute("title")).toBe(servers[0].name);
    expect(container.querySelector(".vx-server-rail .vx-rail-list__title span")?.getAttribute("title")).toBe(servers[0].name);
    const address = container.querySelector(".vx-server-row__copy p")!;
    expect(address.textContent).toBe(servers[0].address);
    expect(address.querySelectorAll("wbr").length).toBeGreaterThan(1);
  });
  it("uses one saved-server empty explanation inside the normal detail frame", async () => {
    servers = []; await render();
    const empty = container.querySelector('.vx-server-row--empty');
    expect(empty).not.toBeNull();
    expect(empty?.querySelector('.vx-empty')).not.toBeNull();
    const title = empty!.querySelector('h2,h3,strong')!.textContent!;
    expect(container.textContent!.split(title)).toHaveLength(2);
  });
  it("offers the empty managed primary plus the rail add, and opens the create form", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [] : normal(name, args));
    await render();
    await click("Managed servers");
    const create = [...container.querySelectorAll<HTMLButtonElement>("button")].filter(button => button.textContent?.trim() === "Create server");
    expect(create).toHaveLength(1);
    expect(create[0].dataset.variant).toBe("primary");
    const railAdd = button(container.querySelector(".vx-managed-rail")!, "Add");
    expect(railAdd.dataset.variant).toBe("secondary");
    await act(async () => create[0].click());
    const workspace = container.querySelector(".vx-managed-workspace")!;
    const form = workspace.querySelector(".vx-managed-create");
    expect(form).not.toBeNull();
    expect(form?.parentElement).toBe(workspace);
    expect(container.querySelector(".vx-managed-servers > .vx-managed-create")).toBeNull();
    expect(workspace.querySelector(".vx-managed-empty")).toBeNull();
    await click("Cancel", form!);
    expect(container.querySelector(".vx-managed-create")).toBeNull();
    expect(container.querySelector(".vx-managed-empty")).not.toBeNull();
    expect(document.activeElement).toBe(railAdd);
  });
  it("offers the toolbar add and the empty-state primary, and opens the add form", async () => {
    servers = [];
    await render();
    const add = [...container.querySelectorAll<HTMLButtonElement>("button")].filter((candidate) => candidate.textContent?.trim() === "Add server");
    expect(add).toHaveLength(2);
    const primary = add.filter(candidate => candidate.dataset.variant === "primary");
    expect(primary).toHaveLength(1);
    await act(async () => primary[0].click());
    expect(container.querySelector('input[aria-label="Server name"]')).not.toBeNull();
    expect(container.querySelector('input[aria-label="Server address"]')).not.toBeNull();
  });

  it("keeps unknown status distinct from a real online query and joins the selected address", async () => {
    await render();
    const row = container.querySelector('[data-server-address="play.example.invalid:25565"]')!;
    expect(row.textContent).toContain("Not checked");
    expect(row.textContent).not.toContain("Online");
    const stateLabel = row.querySelector(".vx-server-row__state .vx-status-mark__label")!;
    expect(stateLabel.textContent).toBe("Not checked");
    expect(stateLabel.classList.contains("sr-only")).toBe(false);
    const actions = row.querySelector(".vx-server-row__actions")!;
    expect(actions.textContent).toContain("Check status");
    expect(row.querySelector(".vx-server-unchecked button")).toBeNull();
    await click("Check status", row);
    expect(row.textContent).toContain("Online");
    expect(row.textContent).toContain("42 ms");
    expect(stateLabel.textContent).toBe("Online");
    // The probe stayed in the same header action row across the state change.
    expect(row.querySelector(".vx-server-row__actions")?.textContent).toContain("Check status");
    await click("Join", row);
    expect(mockLauncher.launchMultiplayer).toHaveBeenCalledWith("version-1.21.1", "play.example.invalid:25565");
  });

  it("distinguishes an invalid status reply from no answer and clears the hint on success", async () => {
    await render();
    const row = container.querySelector(".vx-server-row")!;
    const failure = { online: false, description: "", error: "Diagnostic detail" };
    commandMock.mockResolvedValueOnce(failure);
    await click("Check status", row);
    expect(row.textContent).toContain("The server did not answer. Check the address or try again.");

    commandMock.mockResolvedValueOnce({ ...failure, errorCode: "server.invalidStatus" });
    await click("Check status", row);
    expect(row.textContent).toContain("The reply did not include a valid game server status. Check the address and port.");
    expect(row.textContent).not.toContain("did not answer");
    await click("Check status", row);
    expect(row.textContent).toContain("Fixture MOTD");
    expect(row.textContent).not.toContain("Check the address");
  });

  it("shows the latency radar in idle until queried, then transitions to active and selects nodes", async () => {
    servers = [
      { index: 0, name: "Fixture server", address: "play.example.invalid:25565", hideAddress: false, snapshot: "fixture-0" },
      { index: 1, name: "Second server", address: "second.example.invalid:25565", hideAddress: false, snapshot: "fixture-1" },
    ];
    await render();
    const rail = container.querySelector<HTMLButtonElement>(".vx-server-rail .vx-rail-list__button")!;
    // An unchecked row shows no number and reserves no room for one.
    expect(rail.querySelector(".vx-server-rail__latency")).toBeNull();
    expect(rail.textContent).not.toContain("42 ms");
    const radar = container.querySelector<HTMLElement>(".vx-latency-radar")!;
    expect(radar.dataset.state).toBe("idle");

    await click("Check status", container.querySelector('[data-server-address="play.example.invalid:25565"]')!);
    expect(rail.textContent).toContain("42 ms");
    expect(rail.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("good");
    expect(radar.dataset.state).toBe("active");
    expect(radar.textContent).toContain("Fixture server");
    expect(radar.textContent).toContain("42 ms");
    expect(radar.querySelector('.vx-latency-radar__dot[data-state="good"]')).not.toBeNull();

    const nodes = radar.querySelectorAll<HTMLButtonElement>("button.vx-latency-radar__node");
    expect(nodes).toHaveLength(2);
    await act(async () => nodes[1].click());
    expect(container.querySelector('[data-server-address="second.example.invalid:25565"]')).not.toBeNull();
  });

  it("adds and removes servers with a confirmation and the existing backup flow", async () => {
    await render();
    await click("Add server");
    await fill("Server name", "Added server");
    await fill("Server address", "added.example.invalid");
    await click("Save server");
    expect(commandMock).toHaveBeenCalledWith("save_server", {
      versionId: "1.21.1",
      instanceId: "version-1.21.1",
      entry: { name: "Added server", address: "added.example.invalid", hideAddress: false },
    });
    // Cancelling the confirmation keeps the server.
    confirmMock.mockResolvedValueOnce(false);
    await chooseServerMenu("Remove server");
    expect(confirmMock).toHaveBeenCalledWith("The previous server list will be backed up.", {
      tone: "danger",
      title: "Remove Fixture server?",
      confirmLabel: "Remove",
    });
    expect(commandMock).not.toHaveBeenCalledWith("remove_server", expect.anything());
    await chooseServerMenu("Remove server");
    expect(confirmMock).toHaveBeenCalledTimes(2);
    expect(commandMock).toHaveBeenCalledWith("remove_server", {
      versionId: "1.21.1",
      instanceId: "version-1.21.1",
      index: 0,
      expected: { index: 0, snapshot: "saved-0" },
    });
  });

  it("edits a saved server in place with its snapshot, instead of appending a duplicate", async () => {
    await render();
    await chooseServerMenu("Edit server");
    const form = container.querySelector<HTMLFormElement>(".vx-server-form")!;
    expect(form.querySelector<HTMLInputElement>('input[aria-label="Server name"]')?.value).toBe("Fixture server");
    expect(form.querySelector<HTMLInputElement>('input[aria-label="Server address"]')?.value).toBe("play.example.invalid:25565");
    await fill("Server name", "Renamed server");
    await click("Save server", form);
    expect(commandMock).toHaveBeenCalledWith("save_server", {
      versionId: "1.21.1",
      instanceId: "version-1.21.1",
      entry: { name: "Renamed server", address: "play.example.invalid:25565", hideAddress: false },
      index: 0,
      expected: { index: 0, snapshot: "fixture-0" },
    });
    expect(container.querySelector(".vx-server-row__copy h2")?.textContent).toBe("Renamed server");
    expect(container.querySelector(".vx-multiplayer-feedback .vx-notice--success")?.textContent).toBe("Server updated.");
    expect(container.querySelector(".vx-server-form")).toBeNull();
  });

  describe("editing a bookmark while the game rewrites the list", () => {
    const other = { index: 0, name: "Other server", address: "other.example.invalid", hideAddress: false, snapshot: "rewritten-0" };
    const edits = () => commandMock.mock.calls.filter(([name]) => name === "save_server").map(([, args]) => args);

    async function editThenRewrite(rewritten: ServerEntry[]) {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name !== "save_server") return normal(name, args);
        const expected = args?.expected as { index: number; snapshot: string };
        if (!servers.some((row) => row.index === expected.index && row.snapshot === expected.snapshot)) {
          throw { code: "server.snapshotChanged", params: {} };
        }
        return normal(name, args);
      });
      await render();
      await chooseServerMenu("Edit server");
      await fill("Server name", "Renamed server");
      servers = rewritten;
      await click("Save server", container.querySelector(".vx-server-form")!);
    }

    it("never saves the draft over the server that took its place", async () => {
      await editThenRewrite([other]);
      await click("Save server", container.querySelector(".vx-server-form")!);
      expect(edits()).toHaveLength(2);
      expect(edits().map((args) => args?.expected)).toEqual([
        { index: 0, snapshot: "fixture-0" },
        { index: 0, snapshot: "fixture-0" },
      ]);
      expect(servers).toEqual([other]);
      expect(container.querySelector<HTMLInputElement>('input[aria-label="Server name"]')?.value).toBe("Renamed server");
      expect(container.querySelector("[role=alert]")?.textContent).toContain("No bookmark was modified");
    });

    it("follows the same bookmark to its new place", async () => {
      await editThenRewrite([other, { index: 1, name: "Fixture server", address: "play.example.invalid:25565", hideAddress: false, snapshot: "rewritten-1" }]);
      await click("Save server", container.querySelector(".vx-server-form")!);
      expect(edits().at(-1)).toMatchObject({ index: 1, expected: { index: 1, snapshot: "rewritten-1" } });
      expect(servers.map((row) => row.name)).toEqual(["Other server", "Renamed server"]);
      expect(container.querySelector(".vx-server-form")).toBeNull();
    });
  });

  it("lists, saves and joins with the selected instance even when another record shares its version", async () => {
    const modded = versionInstance("fabric-loader-0.16.9-1.21.1", { id: "managed-modded", name: "My Modded", kind: "managed", gameFolder: undefined });
    const folder = versionInstance("fabric-loader-0.16.9-1.21.1");
    mockLauncher.data.instances = [modded, folder];
    mockLauncher.selectedInstance = folder;
    mockLauncher.selectedVersionId = folder.versionId;
    await render();
    expect(commandMock).toHaveBeenCalledWith("list_servers", { versionId: folder.versionId, instanceId: folder.id });
    await click("Join", container.querySelector('[data-server-address="play.example.invalid:25565"]')!);
    expect(mockLauncher.launchMultiplayer).toHaveBeenCalledWith(folder.id, "play.example.invalid:25565");

    mockLauncher.selectedInstance = modded;
    await render();
    expect(commandMock).toHaveBeenCalledWith("list_servers", { versionId: modded.versionId, instanceId: modded.id });
    await click("Add server");
    await fill("Server name", "Added server");
    await fill("Server address", "added.example.invalid");
    await click("Save server");
    expect(commandMock).toHaveBeenCalledWith("save_server", {
      versionId: modded.versionId,
      instanceId: modded.id,
      entry: { name: "Added server", address: "added.example.invalid", hideAddress: false },
    });
  });

  it("offers visible instances as environments and never a hidden loader parent", async () => {
    mockLauncher.data.installedVersions = [
      { id: "1.21.1", type: "release", installed: true, launchable: true, javaMajor: 21 },
      { id: "hidden-parent", type: "release", installed: true, launchable: true, javaMajor: 21 },
    ];
    mockLauncher.data.instances = [versionInstance("fabric-loader-0.16.9-1.21.1", { name: "Survival world" })];
    mockLauncher.selectedVersionId = "hidden-parent";
    await render();
    // A version-only choice without a visible record has no servers.dat to show.
    expect(commandMock).not.toHaveBeenCalledWith("list_servers", expect.anything());
    expect(container.textContent).toContain("Choose an instance to see servers and LAN worlds.");

    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Instance"]')!;
    await act(async () => trigger.click());
    const options = [...document.querySelectorAll<HTMLElement>('[role="listbox"][aria-label="Instance"] [role="option"]')]
      .map((option) => option.textContent ?? "");
    expect(options.some((text) => text.includes("Survival world"))).toBe(true);
    // The closed control and the list show the clean game version, never the
    // raw loader directory id.
    expect(options.some((text) => text.includes("1.21.1"))).toBe(true);
    expect(options.every((text) => !text.includes("fabric-loader"))).toBe(true);
    expect(options.some((text) => text.includes("hidden-parent"))).toBe(false);
    await act(async () => trigger.click());
    await chooseSelect("Instance", "Survival world");
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("version-fabric-loader-0.16.9-1.21.1");
  });

  it("shows an honest empty result after LAN discovery", async () => {
    await render();
    await click("Search LAN");
    expect(commandMock).toHaveBeenCalledWith("discover_lan");
    expect(container.textContent).toContain("No LAN worlds found");
  });

  it("uses an icon-only Join named after the LAN world and leaves the full address on its own line", async () => {
    await render();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "discover_lan"
      ? [{ motd: "Alice's world", address: "192.168.1.25:54321", port: 54321 }]
      : normal(name, args));
    await click("Search LAN");
    const row = container.querySelector(".vx-lan-row")!;
    const join = row.querySelector("button")!;
    expect(join.getAttribute("aria-label")).toBe("Join Alice's world");
    expect(join.querySelector("svg.lucide-play")).not.toBeNull();
    expect(row.querySelector(".vx-lan-row__title")?.contains(join)).toBe(true);
    expect(row.querySelector(".vx-lan-row__address")?.textContent).toBe("192.168.1.25:54321");
    expect(row.querySelector(".vx-lan-row__address")?.getAttribute("title")).toBe("192.168.1.25:54321");
  });

  it("puts saved-server latency at the end of the title line and the address on its own line", async () => {
    await render();
    const detail = container.querySelector('[data-server-address="play.example.invalid:25565"]')!;
    await click("Check status", detail);
    const row = container.querySelector<HTMLButtonElement>(".vx-server-rail .vx-rail-list__button")!;
    const title = row.querySelector(".vx-rail-list__title")!;
    expect(title.querySelector(".vx-server-rail__latency")?.textContent).toBe("42 ms");
    expect(row.querySelector(".vx-rail-list__meta")?.querySelector(".vx-server-rail__latency")).toBeNull();
    expect(row.querySelector(".vx-rail-list__meta")?.textContent).toBe("play.example.invalid:25565");
  });

  it("omits incomplete player counts and keeps zero players visible", async () => {
    await render();
    const row = container.querySelector(".vx-server-row")!;
    const status = { online: true, latencyMs: 42, version: "1.21.1", description: "Fixture MOTD" };
    for (const counts of [{ playersOnline: null, playersMax: null }, {}, { playersMax: 20 }, { playersOnline: 3 }, { playersOnline: 3, playersMax: null }]) {
      commandMock.mockResolvedValueOnce({ ...status, ...counts });
      await click("Check status", row);
      expect(row.textContent).toContain("Fixture MOTD");
      expect(row.textContent).not.toContain("/");
      expect(row.querySelector(".vx-server-players__grid")).toBeNull();
    }

    commandMock.mockResolvedValueOnce({ ...status, playersOnline: 0, playersMax: 20 });
    await click("Check status", row);
    expect(row.textContent).toContain("0 / 20 players");
    expect(row.querySelector(".vx-server-players__grid")?.getAttribute("aria-label")).toBe("0 / 20 players");
  });

  it("puts +N immediately after the player cells instead of at the far end", async () => {
    await render();
    const detail = container.querySelector('[data-server-address="play.example.invalid:25565"]')!;
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "ping_server"
      ? { online: true, latencyMs: 42, version: "1.21.1", playersOnline: 27, playersMax: 100, description: "Fixture MOTD" }
      : normal(name, args));
    await click("Check status", detail);
    const body = container.querySelector(".vx-server-players__body")!;
    expect(body.querySelector(".vx-server-players__grid")?.nextElementSibling?.classList.contains("vx-server-players__extra")).toBe(true);
    expect(body.querySelector(".vx-server-players__extra")?.textContent).toBe("+7");
  });

  it("cannot start a managed server until EULA is explicitly accepted", async () => {
    await render();
    await click("Managed servers");
    const current = container.querySelector<HTMLButtonElement>('.vx-managed-list [aria-selected="true"]');
    expect(current).not.toBeNull();
    expect(current?.textContent).toContain("Synthetic server");
    expect(current?.hasAttribute("aria-pressed")).toBe(false);
    current!.focus(); expect(document.activeElement).toBe(current);
    expect(container.querySelector(".vx-managed-workbench h2")?.textContent).toBe("Synthetic server");
    const start = button(container, "Start server");
    expect(start.disabled).toBe(true);
    expect(commandMock).not.toHaveBeenCalledWith("start_managed_server", expect.anything());
    const eula = container.querySelector<HTMLInputElement>('input[aria-label="Accept the Minecraft EULA"]')!;
    await act(async () => eula.click());
    expect(commandMock).toHaveBeenCalledWith("set_managed_server_eula", { serverId: managed.id, accepted: true });
    // Accepting removes the checkbox; focus moves to the action it unlocks,
    // never to <body>.
    expect(document.activeElement).toBe(button(container, "Start server"));
    await click("Start server");
    expect(commandMock).toHaveBeenCalledWith("start_managed_server", { serverId: managed.id });
  });

  it("shows the EULA as the current step, describes Start, and never pairs Start with Stop", async () => {
    await render();
    await click("Managed servers");
    const head = container.querySelector(".vx-managed-workbench__head")!;
    const block = head.querySelector(".vx-managed-eula-block")!;
    const reason = block.querySelector(".vx-managed-start-reason")!;
    expect(reason.textContent).toBe("Read and explicitly accept the Minecraft EULA before starting this server.");
    // The reason sentence owns the only EULA link; the consent row is just the
    // checkbox and its label.
    expect(reason.querySelector("a")?.textContent).toBe("Minecraft EULA");
    const start = button(head, "Start server");
    expect(start.getAttribute("aria-describedby")).toBe(reason.id);
    const eula = block.querySelector(".vx-managed-eula")!;
    expect(eula.querySelector("a")).toBeNull();
    // The reason sits directly above its remedy in the same column, and the
    // consent row precedes the header actions in reading order.
    expect(reason.nextElementSibling).toBe(eula);
    const actions = head.querySelector(".vx-managed-workbench__actions")!;
    expect(eula.compareDocumentPosition(actions) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect([...actions.querySelectorAll("button")].some((candidate) => candidate.textContent?.trim() === "Save and stop")).toBe(false);
    await act(async () => eula.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click());
    expect(container.querySelector(".vx-managed-start-reason")).toBeNull();
    expect(button(head, "Start server").hasAttribute("aria-describedby")).toBe(false);
    const accepted = head.querySelector(".vx-managed-eula-accepted");
    expect(accepted?.textContent).toContain("Accepted");
    expect(accepted?.querySelector("a")?.textContent).toBe("Minecraft EULA");
    expect(head.querySelector(".vx-managed-eula")).toBeNull();
  });

  it("replaces Start with Save and stop while the process is alive", async () => {
    managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
    await render();
    await click("Managed servers");
    const actions = container.querySelector(".vx-managed-workbench__actions")!;
    expect([...actions.querySelectorAll("button")].some((candidate) => candidate.textContent?.trim() === "Start server")).toBe(false);
    expect(button(actions, "Save and stop").dataset.variant).toBe("secondary");
    // A running server keeps the accepted EULA as one quiet line, not a
    // disabled checked checkbox in the current-step slot.
    expect(container.querySelector(".vx-managed-eula")).toBeNull();
    expect(container.querySelector(".vx-managed-eula-accepted")?.textContent).toContain("Minecraft EULA");
  });

  it("names the process of a server that outlived an earlier session and blocks starting or saving it", async () => {
    managed = { ...managedFixture(), status: "error", pid: 4120, eulaAccepted: true, error: "still running: 4120" };
    await render();
    await click("Managed servers");
    const bench = container.querySelector(".vx-managed-workbench")!;
    expect(bench.textContent).toContain("still running from an earlier launcher session (process 4120)");
    expect(bench.textContent).not.toContain("The server process failed");
    const actions = bench.querySelector(".vx-managed-workbench__actions")!;
    expect([...actions.querySelectorAll("button")].map((item) => item.textContent?.trim())).not.toContain("Save and stop");
    const start = button(actions, "Start server");
    expect(start.disabled).toBe(true);
    expect(document.getElementById(start.getAttribute("aria-describedby")!)?.textContent).toContain("process 4120");
    expect(bench.querySelector<HTMLInputElement>('input[aria-label="Port"]')!.disabled).toBe(true);
    expect(button(bench, "Save settings").disabled).toBe(true);
  });

  it("says in the managed server list that the settings were not saved completely", async () => {
    managed = { ...managedFixture(), status: "error", error: "server.settingsRecovery" };
    await render();
    await click("Managed servers");
    expect(container.querySelector(".vx-managed-workbench")!.textContent).toContain("The server settings were not saved completely");
  });

  it("cannot save settings edited before the server turned out to be running already", async () => {
    await render();
    await click("Managed servers");
    await fill("Port", "25570");
    expect(button(container, "Save settings").disabled).toBe(false);
    managed = { ...managedFixture(), status: "error", pid: 4120, eulaAccepted: true };
    await act(async () => listeners.get("launcher://server-state")?.({ serverId: managed.id }));
    expect(container.querySelector(".vx-managed-workbench")!.textContent).toContain("process 4120");
    const save = button(container, "Save settings");
    expect(save.disabled).toBe(true);
    await act(async () => save.click());
    expect(commandMock).not.toHaveBeenCalledWith("update_managed_server", expect.anything());
  });

  it("confirms Force stop for a server from an earlier session before sending the command", async () => {
    managed = { ...managedFixture(), status: "error", pid: 4120, eulaAccepted: true };
    await render(true);
    await click("Managed servers");
    expect(container.querySelector(".vx-managed-console")?.textContent).toContain("Only Force stop");
    await click("Server settings");
    const settings = container.querySelector(".vx-managed-settings__footer")!;
    await click("Force stop", settings);
    const confirmation = container.querySelector<HTMLDialogElement>("dialog.vx-confirm-dialog")!;
    expect(confirmation.open).toBe(true);
    expect(confirmation.textContent).toContain("last autosave");
    expect(commandMock).not.toHaveBeenCalledWith("stop_managed_server", expect.anything());
    await click("Cancel", confirmation);
    expect(commandMock).not.toHaveBeenCalledWith("stop_managed_server", expect.anything());
    await click("Force stop", settings);
    await click("Force stop", confirmation);
    expect(commandMock).toHaveBeenCalledWith("stop_managed_server", { serverId: "fixture-server", force: true });
    expect(button(container, "Start server").disabled).toBe(false);
  });

  it("uses a secondary small Add button for the managed rail and drops the duplicate toolbar description", async () => {
    await render();
    await click("Managed servers");
    const add = button(container.querySelector(".vx-managed-rail")!, "Add");
    expect(add.dataset.variant).toBe("secondary");
    expect(add.classList.contains("vx-button--sm")).toBe(true);
    expect(container.querySelector(".vx-managed-description")).toBeNull();
  });

  it("opens the managed create form in the workbench column and restores the workbench on cancel", async () => {
    await render();
    await click("Managed servers");
    const rail = container.querySelector(".vx-managed-rail")!;
    const add = button(rail, "Add");
    await click("Add", rail);
    const workspace = container.querySelector(".vx-managed-workspace")!;
    const form = workspace.querySelector<HTMLFormElement>(".vx-managed-create")!;
    expect(form).not.toBeNull();
    expect(form.parentElement).toBe(workspace);
    expect(workspace.querySelector(".vx-managed-workbench")).toBeNull();
    expect(rail.querySelector(".vx-managed-create")).toBeNull();
    expect(add.getAttribute("aria-expanded")).toBe("true");
    await click("Cancel", form);
    expect(container.querySelector(".vx-managed-create")).toBeNull();
    expect(workspace.querySelector(".vx-managed-workbench")).not.toBeNull();
    expect(document.activeElement).toBe(add);
  });

  it("keeps the detail status under the address inside the copy column", async () => {
    await render();
    const header = container.querySelector(".vx-server-row__header")!;
    const copy = header.querySelector(".vx-server-row__copy")!;
    expect(copy.querySelector(".vx-server-row__state")).not.toBeNull();
    expect([...header.children].some((child) => child.classList.contains("vx-server-row__state"))).toBe(false);
  });

  it("ignores an older Aurora server list after a new selection", async () => {
    await render();
    await click("Managed servers");
    const second = { ...managed, id: "second", name: "Aurora" };
    const normal = commandMock.getMockImplementation()!;
    let release!: () => void;
    let calls = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "list_managed_servers") return normal(name, args);
      if (++calls > 1) return [managed, second];
      await new Promise<void>(resolve => { release = resolve; });
      return [managed];
    });
    const refresh = () => listeners.get("launcher://server-state")?.({ serverId: managed.id });
    await act(async () => { refresh(); });
    expect(container.querySelector(".vx-managed-rail .vx-section-heading__count")?.textContent).toBe("1");
    await act(async () => { refresh(); });
    await act(async () => container.querySelectorAll<HTMLButtonElement>(".vx-managed-list .vx-rail-list__button")[1].click());
    await fill("Port", "25592");
    await act(async () => release());
    expect(container.querySelector(".vx-managed-list button[aria-selected='true']")?.textContent).toContain("Aurora");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25592");
  });

  it("keeps Aurora commands locked when a concurrent force stop finishes first", async () => {
    managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
    const other = { ...managed, id: "second", name: "Aurora", pid: 23456 };
    const normal = commandMock.getMockImplementation()!;
    let hold = false;
    let release!: () => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "list_managed_servers") return normal(name, args);
      if (hold) {
        hold = false;
        await new Promise<void>(resolve => { release = resolve; });
      }
      return [managed, other];
    });
    await render();
    await click("Managed servers");
    await fill("Console command", "list");
    hold = true;
    await click("Send command");
    await act(async () => container.querySelectorAll<HTMLButtonElement>(".vx-managed-list .vx-rail-list__button")[1].click());
    await click("Server settings");
    await click("Force stop");
    const field = container.querySelector<HTMLInputElement>('[aria-label="Console command"]')!;
    expect(field.disabled).toBe(true);
    await act(async () => release());
    expect(field.disabled).toBe(false);
  });

  it("locks Aurora command submission until the server refresh finishes", async () => {
    managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
    await render();
    await click("Managed servers");
    const normal = commandMock.getMockImplementation()!;
    let finish!: () => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_managed_servers") await new Promise<void>(resolve => { finish = resolve; });
      return normal(name, args);
    });
    await fill("Console command", "list");
    await click("Send command");
    expect(button(container, "Send command").disabled).toBe(true);
    await act(async () => finish());
    expect(container.querySelector<HTMLInputElement>('[aria-label="Console command"]')!.value).toBe("");
  });

  it("reads Aurora console history only while Managed servers is visible", async () => {
    await render();
    expect(listeners.has("launcher://server-log")).toBe(false);
    await click("Managed servers");
    expect(listeners.has("launcher://server-log")).toBe(true);
    await click("Network check");
    expect(listeners.has("launcher://server-log")).toBe(false);
    await click("Managed servers");
    expect(commandMock.mock.calls.filter(([name]) => name === "read_managed_server_logs")).toHaveLength(2);
  });

  it("keeps Aurora console failures visible after exit until saving succeeds", async () => {
    managed = { ...managedFixture(), status: "running", pid: 12345 };
    await render();
    await click("Managed servers");
    const refresh = () => listeners.get("launcher://server-state")?.({ serverId: managed.id });
    managed = { ...managed, status: "stopped", pid: null, consoleSaveFailed: true };
    await act(async () => refresh());
    const warning = () => container.querySelector(".vx-managed-console .vx-notice--warning");
    expect(warning()?.textContent).toContain("Some console messages could not be saved.");
    managed = { ...managed, status: "running", pid: 12346 };
    await act(async () => refresh());
    expect(warning()).not.toBeNull();
    managed = { ...managed, consoleSaveFailed: false };
    await act(async () => refresh());
    expect(warning()).toBeNull();
  });

  it("shows Aurora console save warnings in the selected language", async () => {
    managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
    await render();
    await click("Managed servers");
    vi.useFakeTimers();
    try {
      await act(async () => listeners.get("launcher://server-log")?.({ serverId: managed.id, timestamp: "2026-01-01T00:00:01Z", stream: "launcher", message: "consoleSaveFailed" }));
      await act(async () => vi.advanceTimersByTimeAsync(50));
    } finally {
      vi.useRealTimers();
    }
    expect(container.textContent).toContain("Some console messages could not be saved.");
  });

  it("preserves managed stop, console commands and live logs", async () => {
    managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
    await render();
    await click("Managed servers");
    expect(container.textContent).toContain("Fixture log");
    await fill("Console command", "list");
    await click("Send command");
    expect(commandMock).toHaveBeenCalledWith("send_managed_server_command", { serverId: managed.id, command: "list" });
    vi.useFakeTimers();
    try {
      await act(async () => listeners.get("launcher://server-log")?.({ serverId: managed.id, timestamp: "2026-01-01T00:00:01Z", stream: "stdout", message: "There are 3 players online" }));
      await act(async () => vi.advanceTimersByTimeAsync(50));
    } finally {
      vi.useRealTimers();
    }
    expect(container.textContent).toContain("There are 3 players online");
    await click("Save and stop");
    expect(commandMock).toHaveBeenCalledWith("stop_managed_server", { serverId: managed.id, force: false });
  });

  it("saves the complete managed settings object", async () => {
    await render();
    await click("Managed servers");
    await click("Server settings");
    await fill("Port", "25566");
    await fill("MOTD", "Changed MOTD");
    await click("Save settings");
    expect(commandMock).toHaveBeenCalledWith("update_managed_server", {
      serverId: managed.id,
      base: managedFixture().settings,
      settings: expect.objectContaining({ port: 25566, motd: "Changed MOTD", maxPlayers: 20, onlineMode: true }),
    });
  });

  it("keeps the original base across refresh and rebases only edited fields after a conflict", async () => {
    const original = managed.settings;
    const normal = commandMock.getMockImplementation()!;
    let conflict = true;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "update_managed_server" && conflict) {
        conflict = false;
        throw { code: "server.settingsConflict", params: { fields: ["port", "maxMemoryMb"] } };
      }
      return normal(name, args);
    });
    await render();
    await click("Managed servers");
    await fill("Port", "25570");
    await fill("Maximum memory (MB)", "4096");
    const outside = { ...original, port: 25580, maxMemoryMb: 3072, motd: "External edit" };
    managed = { ...managed, settings: outside };
    await act(async () => listeners.get("launcher://server-state")?.({ serverId: managed.id }));
    await click("Save settings");
    expect(commandMock).toHaveBeenCalledWith("update_managed_server", {
      serverId: managed.id, base: original, settings: expect.objectContaining({ port: 25570 }),
    });
    expect(container.textContent).toContain("Port and Maximum memory (MB)");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25570");
    await click("Save settings");
    expect(commandMock).toHaveBeenCalledWith("update_managed_server", {
      serverId: managed.id, base: outside, settings: { ...outside, port: 25570, maxMemoryMb: 4096 },
    });
    expect(button(container, "Save settings").disabled).toBe(true);
  });

  it.each(["Add", "Import server"])("guards the Aurora draft before %s", async label => {
    await render();
    await click("Managed servers");
    await click("Server settings");
    await fill("Port", "25570");
    confirmMock.mockResolvedValueOnce(false);
    await click(label);
    expect(confirmMock).toHaveBeenCalledOnce();
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25570");
    expect(container.querySelector(".vx-managed-create, dialog[open]")).toBeNull();
  });

  it("protects Aurora bookmark fields while saving", async () => {
    await render();
    await chooseServerMenu("Edit server");
    const form = container.querySelector<HTMLFormElement>(".vx-server-form")!;
    await fill("Server name", "Aurora");
    commandMock.mockReturnValueOnce(new Promise(() => {}));
    await click("Save server", form);
    for (const label of ["Server name", "Server address"]) {
      expect(form.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!.readOnly).toBe(true);
    }
  });

  it("confirms before switching servers when the settings draft is dirty", async () => {
    const second: ManagedServer = {
      ...managedFixture(),
      id: "fixture-server-2",
      name: "Second server",
      settings: { ...managedFixture().settings, port: 25566, motd: "Second MOTD" },
    };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) =>
      name === "list_managed_servers" ? [managed, second] : normal(name, args));
    await render();
    await click("Managed servers");
    const rows = () => [...container.querySelectorAll<HTMLButtonElement>(".vx-managed-list .vx-rail-list__button")];
    expect(rows()).toHaveLength(2);
    await click("Server settings");
    await fill("Port", "25570");

    confirmMock.mockResolvedValueOnce(false);
    await act(async () => rows()[1].click());
    expect(confirmMock).toHaveBeenCalledWith(expect.stringContaining("Save your changes"), {
      title: "Unsaved changes",
      confirmLabel: "Discard",
      cancelLabel: "Stay",
      tone: "danger",
    });
    expect(rows()[0].getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25570");

    await act(async () => rows()[1].click());
    expect(confirmMock).toHaveBeenCalledTimes(2);
    expect(rows()[1].getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25566");
    expect(commandMock).not.toHaveBeenCalledWith("update_managed_server", expect.anything());
  });

  it("leaves the newly chosen server's settings alone when the previous server's save answers late", async () => {
    const second: ManagedServer = { ...managedFixture(), id: "fixture-server-2", name: "Second server",
      settings: { ...managedFixture().settings, port: 25566 } };
    let answer: () => void = () => {};
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_managed_servers") return [managed, second];
      if (name !== "update_managed_server") return normal(name, args);
      await new Promise<void>((resolve) => { answer = resolve; });
      return normal(name, args);
    });
    await render();
    await click("Managed servers");
    await fill("Port", "25850");
    await click("Save settings");
    await act(async () => container.querySelectorAll<HTMLButtonElement>(".vx-managed-list .vx-rail-list__button")[1].click());
    await act(async () => answer());
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25566");
    expect(button(container, "Save settings").disabled).toBe(true);
  });

  it("starts the server with the settings on screen: an unsaved draft is saved first", async () => {
    managed = { ...managedFixture(), eulaAccepted: true };
    await render();
    await click("Managed servers");
    await fill("Port", "25640");
    await click("Start server");
    const sent = commandMock.mock.calls.map(([name]) => name).filter((name) => name === "update_managed_server" || name === "start_managed_server");
    expect(sent).toEqual(["update_managed_server", "start_managed_server"]);
    expect(managed.settings.port).toBe(25640);
  });

  it("does not start the server when the settings on screen cannot be saved", async () => {
    managed = { ...managedFixture(), eulaAccepted: true };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "update_managed_server") throw { code: "server.invalidSettings", params: {} };
      return normal(name, args);
    });
    await render();
    await click("Managed servers");
    await fill("Port", "0");
    await click("Start server");
    expect(commandMock).not.toHaveBeenCalledWith("start_managed_server", expect.anything());
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("0");
  });

  it("asks before another multiplayer view drops edited server settings", async () => {
    await render(false, true);
    await click("Managed servers");
    await fill("Port", "25612");
    const guard = () => [...container.querySelectorAll<HTMLDialogElement>("dialog[open]")].find((item) => item.textContent?.includes("Unsaved changes"))!;
    await click("Network check");
    await click("Stay", guard());
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25612");
    await click("Network check");
    await click("Save", guard());
    expect(commandMock).toHaveBeenCalledWith("update_managed_server", { serverId: managed.id, base: managedFixture().settings, settings: expect.objectContaining({ port: 25612 }) });
    expect(container.querySelector('input[aria-label="Port"]')).toBeNull();
    await click("Managed servers");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25612");
  });

  it("keeps an edited settings draft and a half-typed command when the server list refreshes", async () => {
    managed = { ...managedFixture(), eulaAccepted: true, status: "running", pid: 12345 };
    await render();
    await click("Managed servers");
    await fill("Console command", "say hel");
    managed = { ...managed, status: "stopped", pid: null, settings: { ...managed.settings } };
    await act(async () => listeners.get("launcher://server-state")?.({ serverId: managed.id }));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Console command"]')?.value).toBe("say hel");

    await fill("Port", "0");
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "update_managed_server") return normal(name, args);
      // The refresh after a refused save returns a fresh object with the old values.
      managed = { ...managed, settings: { ...managed.settings } };
      throw { code: "server.invalidSettings", params: {} };
    });
    await click("Save settings");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("0");
  });

  it("takes refreshed settings into a clean draft and shows what a save stored", async () => {
    await render();
    await click("Managed servers");
    managed = { ...managed, settings: { ...managed.settings, port: 25580 } };
    await act(async () => listeners.get("launcher://server-state")?.({ serverId: managed.id }));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25580");

    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "update_managed_server") return normal(name, args);
      managed = { ...managed, settings: { ...(args?.settings as ManagedServer["settings"]), maxMemoryMb: 4096 } };
      return managed;
    });
    await fill("Port", "25590");
    await click("Save settings");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Maximum memory (MB)"]')?.value).toBe("4096");
    expect(button(container, "Save settings").disabled).toBe(true);
  });

  it("lets a running server be force-stopped while an ordinary stop is still pending", async () => {
    managed = { ...managedFixture(), eulaAccepted: true, status: "running", pid: 12345 };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name === "stop_managed_server" && !args?.force
      ? new Promise(() => {})
      : normal(name, args));
    await render();
    await click("Managed servers");
    await click("Server settings");
    await click("Save and stop");
    expect(button(container, "Force stop").disabled).toBe(false);
    await click("Force stop");
    expect(commandMock).toHaveBeenCalledWith("stop_managed_server", { serverId: "fixture-server", force: true });
  });

  it("switches servers without a prompt when the settings draft is clean", async () => {
    const second: ManagedServer = { ...managedFixture(), id: "fixture-server-2", name: "Second server" };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) =>
      name === "list_managed_servers" ? [managed, second] : normal(name, args));
    await render();
    await click("Managed servers");
    await act(async () => container.querySelectorAll<HTMLButtonElement>(".vx-managed-list .vx-rail-list__button")[1].click());
    expect(confirmMock).not.toHaveBeenCalled();
    expect(container.querySelector(".vx-managed-list button[aria-selected='true']")?.textContent).toContain("Second server");
  });

  it("creates without accepting EULA or starting automatically", async () => {
    await render();
    await click("Managed servers");
    await click("Add");
    await fill("Server name", "Created server");
    await click("Install server");
    expect(commandMock).toHaveBeenCalledWith("create_managed_server", {
      request: expect.objectContaining({ name: "Created server", versionId: "1.21.1" }),
    });
    expect(commandMock).not.toHaveBeenCalledWith("set_managed_server_eula", expect.anything());
    expect(commandMock).not.toHaveBeenCalledWith("start_managed_server", expect.anything());
  });

  it("retries a failed installation on the newly saved server", async () => {
    const existing = managed;
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "create_managed_server") {
        managed = { ...managedFixture(), id: "retry-id", name: "Retry here", installed: false, status: "error", error: "offline" };
        return managed;
      }
      if (name === "list_managed_servers") return managed === existing ? [existing] : [existing, managed];
      return normal(name, args);
    });
    await render();
    await click("Managed servers");
    await click("Add");
    await fill("Server name", "Retry here");
    await click("Install server");
    expect(container.querySelector(".vx-managed-create")).toBeNull();
    expect(container.querySelector(".vx-managed-workbench h2")?.textContent).toBe("Retry here");
    expect(container.querySelector(".vx-multiplayer-feedback .vx-notice--success")).toBeNull();
    expect(container.textContent).toContain("Installation failed");
    expect(button(container, "Install and start").disabled).toBe(true);
    await act(async () => container.querySelector<HTMLInputElement>(".vx-managed-eula input")!.click());
    await click("Install and start");
    expect(commandMock).toHaveBeenCalledWith("start_managed_server", { serverId: "retry-id" });
    expect(commandMock.mock.calls.filter(([name]) => name === "create_managed_server")).toHaveLength(1);
  });

  it("uses process failure state instead of a decorative running indicator", async () => {
    managed = { ...managedFixture(), status: "error", error: "native diagnostic" };
    await render();
    await click("Managed servers");
    expect(container.textContent).toContain("Needs log review");
    expect(container.textContent).not.toContain("Running");
    expect(container.textContent).not.toContain("native diagnostic");
  });

  it("waits for the Aurora server list before showing a count or creation prompt", async () => {
    const pending = deferred<ManagedServer[]>();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? pending.promise : normal(name, args));
    vi.useFakeTimers();
    try {
      await render();
      await click("Managed servers");
      await act(async () => { vi.advanceTimersByTime(1500); });
      expect(container.querySelector(".vx-managed-empty, .vx-managed-rail__empty, .vx-managed-rail .vx-section-heading__count")).toBeNull();
      expect(container.querySelector(".vx-managed-servers .vx-loading-status:not(.sr-only)")?.textContent).toBeTruthy();
      await act(async () => pending.resolve([managed]));
      expect(container.querySelector(".vx-managed-rail .vx-section-heading__count")?.textContent).toBe("1");
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers Refresh after a failed Aurora server read and shows zero only after a successful retry", async () => {
    const normal = commandMock.getMockImplementation()!;
    let fail = true;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "list_managed_servers") return normal(name, args);
      if (fail) throw { code: "storage.stateChanged", params: {} };
      return [];
    });
    await render();
    await click("Managed servers");
    expect(container.querySelector(".vx-multiplayer-feedback")?.textContent).toBeTruthy();
    expect(container.querySelector(".vx-managed-empty, .vx-managed-rail__empty, .vx-managed-rail .vx-section-heading__count")).toBeNull();
    fail = false;
    await click("Refresh", container.querySelector(".vx-managed-servers")!);
    expect(container.querySelector(".vx-multiplayer-feedback")?.textContent ?? "").toBe("");
    expect(container.querySelector(".vx-managed-empty")).not.toBeNull();
    expect(container.querySelector(".vx-managed-rail .vx-section-heading__count")?.textContent).toBe("0");
  });

  it("shows the import action in the empty state and opens the dialog", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [] : normal(name, args));
    await render();
    await click("Managed servers");
    expect(container.querySelector(".vx-managed-servers > .vx-multiplayer-toolbar")).toBeNull();
    const empty = container.querySelector(".vx-empty")!;
    expect(button(empty, "Create server")).toBeTruthy();
    expect(button(empty, "Refresh")).toBeTruthy();
    await click("Import server", empty);
    expect(container.querySelector("dialog.vx-import-dialog[open]")).not.toBeNull();
    expect(dialog().textContent).toContain("Import a server");
    await click("Close", dialog());
    expect(container.querySelector("dialog.vx-import-dialog[open]")).toBeNull();
  });

  it("imports a JAR with detected software, size, warning, version and selects it", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4", "1.21.1");
    // The existing server stays first in the list, so the new one must be selected on purpose.
    const existing = managedFixture();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers"
      ? (managed.source === "imported" ? [existing, managed] : [existing])
      : normal(name, args));
    await render();
    const scope = await openImport();
    expect(scope.textContent).toContain("Voxelight can't verify third-party server files.");
    await click("Choose JAR…", scope);
    expect(commandMock).toHaveBeenCalledWith("choose_launcher_path", { purpose: "serverJar", suggestedName: undefined });
    expect(commandMock).toHaveBeenCalledWith("inspect_server_import", { kind: "jar", path: pickedPath });
    expect(scope.textContent).toContain(pickedPath!);
    expect(scope.textContent).toContain("Detected: Paper 1.21.4");
    expect(scope.textContent).toContain("1 file (3.5 MiB) will be copied into the launcher's data folder.");
    expect(scope.querySelector<HTMLInputElement>('input[aria-label="Server name"]')?.value).toBe("Paper 1.21.4");
    expect(scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Minecraft version"]')?.textContent).toContain("1.21.4");
    await click("Import", scope);
    expect(commandMock).toHaveBeenCalledWith("import_managed_server", {
      request: { kind: "jar", path: pickedPath, name: "Paper 1.21.4", versionId: "1.21.4", jar: "paper.jar" },
    });
    expect(container.querySelector("dialog.vx-import-dialog[open]")).toBeNull();
    const selected = container.querySelector<HTMLButtonElement>(".vx-managed-list [aria-selected='true']");
    expect(selected?.textContent).toContain("Paper 1.21.4");
    expect(selected?.textContent).toContain("Paper 1.21.4");
    expect(container.querySelector(".vx-multiplayer-feedback .vx-notice--success")?.textContent).toBe("Server imported. Review and accept the EULA before starting.");
    expect(commandMock.mock.calls.filter(([name]) => name === "inspect_server_import"), "a fresh choice is not looked at twice").toHaveLength(1);
  });

  it("chooses the JAR to run for a folder import, which brings its own version and name", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4", "1.21.1");
    pickedPath = "C:\\SyntheticFixture\\paper-folder";
    inspection = {
      kind: "folder",
      software: "Paper",
      minecraftVersion: "1.21.4",
      jars: ["paper-original.jar", "paper.jar"],
      details: [
        { jar: "paper-original.jar", software: "Paper", minecraftVersion: "1.21.1" },
        { jar: "paper.jar", software: "Paper", minecraftVersion: "1.21.4" },
      ],
      defaultJar: "paper.jar",
      totalBytes: 8192,
      fileCount: 4,
      unsupported: null,
    };
    await render();
    const scope = await openImport();
    await click("Server folder", scope);
    await click("Choose folder…", scope);
    expect(commandMock).toHaveBeenCalledWith("choose_launcher_path", { purpose: "serverFolder", suggestedName: undefined });
    expect(commandMock).toHaveBeenCalledWith("inspect_server_import", { kind: "folder", path: pickedPath });
    const jarSelect = scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Server JAR to run"]')!;
    expect(jarSelect.textContent).toContain("paper.jar");
    expect(scope.textContent).toContain("Detected: Paper 1.21.4");
    await chooseSelect("Server JAR to run", "paper-original.jar", scope);
    expect(jarSelect.textContent).toContain("paper-original.jar");
    expect(scope.textContent).toContain("Detected: Paper 1.21.1");
    expect(scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Minecraft version"]')?.textContent).toContain("1.21.1");
    await click("Import", scope);
    expect(commandMock).toHaveBeenCalledWith("import_managed_server", {
      request: { kind: "folder", path: pickedPath, name: "Paper 1.21.1", versionId: "1.21.1", jar: "paper-original.jar" },
    });
  });

  it("keeps a name and version the user chose when another JAR is picked", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4", "1.21.1", "1.20.1");
    pickedPath = "C:\\SyntheticFixture\\paper-folder";
    inspection = {
      kind: "folder",
      software: "Paper",
      minecraftVersion: "1.21.4",
      jars: ["paper-original.jar", "paper.jar"],
      details: [
        { jar: "paper-original.jar", software: "Paper", minecraftVersion: "1.21.1" },
        { jar: "paper.jar", software: "Paper", minecraftVersion: "1.21.4" },
      ],
      defaultJar: "paper.jar",
      totalBytes: 8192,
      fileCount: 4,
      unsupported: null,
    };
    await render();
    const scope = await openImport();
    await click("Server folder", scope);
    await click("Choose folder…", scope);
    const input = scope.querySelector<HTMLInputElement>('input[aria-label="Server name"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Survival");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await chooseSelect("Minecraft version", "1.20.1", scope);
    await chooseSelect("Server JAR to run", "paper-original.jar", scope);
    expect(input.value).toBe("Survival");
    expect(scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Minecraft version"]')?.textContent).toContain("1.20.1");
  });

  it.each([
    ["installer", "This is an installer, not a server."],
    ["argsFile", "This server only has Unix arguments files"],
    ["noJar", "This folder has no server JAR"],
    ["needsFolder", "This JAR cannot start on its own"],
  ] as const)("keeps Import disabled for %s imports", async (unsupported, message) => {
    mockLauncher.manifest = releaseManifest("1.21.4");
    pickedPath = "C:\\SyntheticFixture\\server-folder";
    inspection = {
      kind: "folder",
      software: "Paper",
      minecraftVersion: "1.21.4",
      jars: unsupported === "noJar" ? [] : ["paper.jar"],
      details: unsupported === "noJar" ? [] : [{ jar: "paper.jar", software: "Paper", minecraftVersion: "1.21.4" }],
      defaultJar: unsupported === "noJar" ? null : "paper.jar",
      totalBytes: 4096,
      fileCount: 2,
      unsupported,
    };
    await render();
    const scope = await openImport();
    await click("Server folder", scope);
    await click("Choose folder…", scope);
    expect(scope.textContent).toContain(message);
    const action = button(scope, "Import");
    expect(action.disabled).toBe(true);
    await act(async () => action.click());
    expect(commandMock).not.toHaveBeenCalledWith("import_managed_server", expect.anything());
  });

  it("does not offer a detected version missing from the manifest and requires a valid choice", async () => {
    inspection = { ...inspection, minecraftVersion: "1.21.9", details: [{ jar: "paper.jar", software: "Paper", minecraftVersion: "1.21.9" }] };
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    const versionSelect = scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Minecraft version"]')!;
    expect(versionSelect.textContent).toContain("Select game version");
    expect(button(scope, "Import").disabled).toBe(true);
    await act(async () => versionSelect.click());
    const list = document.querySelector<HTMLElement>('[role="listbox"][aria-label="Minecraft version"]')!;
    expect(list.textContent).not.toContain("1.21.9");
    expect(list.textContent).toContain("1.21.1");
    const option = [...list.querySelectorAll<HTMLElement>('[role="option"]')]
      .find((candidate) => candidate.textContent?.includes("1.21.1"))!;
    await act(async () => option.click());
    expect(button(scope, "Import").disabled).toBe(false);
    await click("Import", scope);
    expect(commandMock).toHaveBeenCalledWith("import_managed_server", {
      request: expect.objectContaining({ versionId: "1.21.1", name: "Paper 1.21.9" }),
    });
  });

  it("shows imported software in the list row while vanilla rows keep their version", async () => {
    const vanilla = managedFixture();
    const imported: ManagedServer = {
      ...managedFixture(),
      id: "imported-server",
      name: "Paper server",
      versionId: "1.21.4",
      source: "imported",
      software: "Paper",
      jar: "paper.jar",
    };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [vanilla, imported] : normal(name, args));
    await render();
    await click("Managed servers");
    const rows = [...container.querySelectorAll<HTMLButtonElement>(".vx-managed-list .vx-rail-list__button")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("0.0.0.0:25565");
    expect(rows[0].textContent).not.toContain("Paper");
    expect(rows[1].textContent).toContain("Paper server");
    const listMeta = rows[1].querySelector(".vx-rail-list__meta")!;
    expect([...listMeta.querySelectorAll(":scope > span")].map((item) => item.textContent)).toEqual(["0.0.0.0:25565", "Stopped"]);
    expect(listMeta.textContent).not.toContain("·");
    await act(async () => rows[1].click());
    const overview = container.querySelector(".vx-managed-overview header p")!;
    expect(overview.textContent).toContain("Paper 1.21.4");
    expect([...overview.querySelectorAll(":scope > span")].map((item) => item.textContent)).toEqual(["Stopped", "0.0.0.0:25565", "Paper", "1.21.4", "Java 21"]);
    expect(overview.textContent).not.toContain("·");
  });

  it("an imported server whose JAR is gone cannot start and says to import it again", async () => {
    const missing: ManagedServer = { ...managedFixture(), id: "imported-server", source: "imported", software: "Paper", jar: "paper.jar", installed: false, eulaAccepted: true };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [missing] : normal(name, args));
    await render();
    await click("Managed servers");
    expect(button(container, "Start server").disabled).toBe(true);
    expect(container.querySelector(".vx-notice--danger")?.textContent).toBe("The imported server's JAR is missing from its folder. Import the server again.");
    expect(container.textContent).not.toContain("Install and start");
  });

  it("imports a NeoForge arguments-file folder and surfaces missing win_args.txt clearly", async () => {
    mockLauncher.manifest = releaseManifest("1.21.1");
    pickedPath = "C:\\SyntheticFixture\\neoforge-folder";
    const rel = "libraries/net/neoforged/neoforge/21.1.77/win_args.txt";
    inspection = {
      kind: "folder",
      software: "NeoForge",
      minecraftVersion: "1.21.1",
      jars: [],
      details: [],
      defaultJar: null,
      argsFile: rel,
      totalBytes: 12288,
      fileCount: 6,
      unsupported: null,
    };
    await render();
    const scope = await openImport();
    await click("Server folder", scope);
    await click("Choose folder…", scope);
    expect(scope.textContent).toContain("Detected: NeoForge 1.21.1");
    expect(scope.textContent).toContain(`Start via arguments file: ${rel}`);
    expect(button(scope, "Import").disabled).toBe(false);
    await click("Import", scope);
    expect(commandMock).toHaveBeenCalledWith("import_managed_server", {
      request: { kind: "folder", path: pickedPath, name: "NeoForge 1.21.1", versionId: "1.21.1", jar: "", argsFile: rel },
    });

    const missingArgs: ManagedServer = {
      ...managedFixture(),
      id: "imported-args",
      source: "imported",
      software: "NeoForge",
      jar: null,
      argsFile: rel,
      installed: false,
      eulaAccepted: true,
    };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [missingArgs] : normal(name, args));
    await act(async () => button(container.querySelector(".vx-managed-workbench__tools")!, "Refresh").click());
    expect(button(container, "Start server").disabled).toBe(true);
    expect(container.querySelector(".vx-notice--danger")?.textContent).toBe(
      "The imported server's win_args.txt arguments file is missing from its folder. Import the server again.",
    );
  });

  it("shows the port an imported arguments file starts on and keeps the overridden property out of reach", async () => {
    const overridden: ManagedServer = {
      ...managedFixture(),
      id: "imported-forge",
      source: "imported",
      software: "Forge",
      jar: null,
      argsFile: "libraries/net/minecraftforge/forge/1.20.1-47.2.0/win_args.txt",
      launchPort: 25574,
      portOverridden: true,
    };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [overridden] : normal(name, args));
    await render();
    await click("Managed servers");
    expect(container.querySelector(".vx-managed-rail__address")?.textContent).toBe("0.0.0.0:25574");
    const port = container.querySelector<HTMLInputElement>('input[aria-label="Port"]')!;
    expect(port.value).toBe("25574");
    expect(port.disabled).toBe(true);
  });

  it("names an imported server of unknown software as imported", async () => {
    const unknown: ManagedServer = { ...managedFixture(), id: "imported-server", source: "imported", software: null, jar: "custom.jar" };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [unknown] : normal(name, args));
    await render();
    await click("Managed servers");
    expect(container.querySelector(".vx-managed-list .vx-rail-list__title")?.textContent).toContain("Synthetic server");
    expect(container.querySelector(".vx-managed-overview header p")?.textContent).toContain("Imported server 1.21.1");
    expect(container.querySelector(".vx-managed-overview header p")?.textContent).not.toContain("Vanilla");
  });

  it("shows the import's own errors in the dialog, not an earlier page error", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4");
    const normal = commandMock.getMockImplementation()!;
    let inspectError: unknown = { code: "server.importLinks", params: {} };
    commandMock.mockImplementation(async (name, args) => {
      if (name === "inspect_server_import" && inspectError) throw inspectError;
      if (name === "import_managed_server") throw { code: "server.importProperties", params: { key: "view-distance" } };
      if (name === "set_managed_server_eula") throw { code: "server.busy", params: {} };
      return normal(name, args);
    });
    await render();
    await click("Managed servers");
    const eula = container.querySelector<HTMLInputElement>('input[aria-label="Accept the Minecraft EULA"]')!;
    await act(async () => eula.click());
    expect(container.textContent).toContain("Another server or download operation is still running.");
    const scope = await openImport();
    expect(scope.querySelector(".vx-notice--danger"), "an earlier page error is not repeated").toBeNull();
    await click("Choose JAR…", scope);
    expect(scope.querySelector(".vx-notice--danger")?.textContent).toBe("The server folder contains links, junctions or special files, so it cannot be imported.");
    inspectError = null;
    await click("Choose JAR…", scope);
    expect(scope.querySelector(".vx-notice--danger")).toBeNull();
    await click("Import", scope);
    expect(scope.querySelector(".vx-notice--danger")?.textContent).toContain("sets view-distance to a value the launcher cannot manage");
    expect(container.querySelector("dialog.vx-import-dialog[open]")).not.toBeNull();
    // The launcher gives the choice back: the form stays for another try.
    expect(scope.querySelector(".vx-path")?.textContent).toBe(pickedPath);
    expect(button(scope, "Import").disabled).toBe(false);
    await click("Import", scope);
    expect(commandMock.mock.calls.filter(([name]) => name === "import_managed_server")).toHaveLength(2);
    // A failing native picker is reported too, in a freshly opened dialog.
    await click("Close", scope);
    commandMock.mockImplementation(async (name, args) => {
      if (name === "choose_launcher_path") throw { code: "storage.pathAuthorizationRequired", params: {} };
      return normal(name, args);
    });
    const reopened = await openImport();
    expect(reopened.querySelector(".vx-notice--danger")).toBeNull();
    await click("Choose JAR…", reopened);
    // A launcher-wide code is worded from the shell's texts.
    expect(reopened.querySelector(".vx-notice--danger")?.textContent).toBe("Choose or approve this exact path in the native dialog before continuing.");
  });

  it("a lapsed choice clears the form so the path is chosen again", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4");
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "import_managed_server") throw { code: "storage.pathAuthorizationRequired", params: {} };
      return normal(name, args);
    });
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    await click("Import", scope);
    expect(scope.querySelector(".vx-notice--danger")?.textContent).toBe("Choose or approve this exact path in the native dialog before continuing.");
    expect(scope.querySelector(".vx-path")).toBeNull();
    expect(scope.querySelector('input[aria-label="Server name"]')).toBeNull();
  });

  it("looks at a choice again before importing it when it is about to lapse", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4");
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    now.mockReturnValue(1_000_000 + 5 * 60_000);
    await click("Import", scope);
    const order = commandMock.mock.calls.map(([name]) => name).filter((name) => name === "inspect_server_import" || name === "import_managed_server");
    expect(order).toEqual(["inspect_server_import", "inspect_server_import", "import_managed_server"]);
    now.mockRestore();
  });

  it("saves Aurora settings during a background import without losing selection", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4");
    managed = { ...managedFixture(), name: "Aurora", eulaAccepted: true };
    const pending = deferred<ManagedServer>();
    const normal = commandMock.getMockImplementation()!;
    const imported = { ...managed, id: "imported", name: "Aurora import" };
    let completed = false;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "import_managed_server") return pending.promise;
      if (name === "list_managed_servers" && completed) return [imported, managed];
      return normal(name, args);
    });
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    await act(async () => button(scope, "Import").click());
    await act(async () => scope.querySelector<HTMLButtonElement>('button[aria-label="Close"]')!.click());
    expect(scope.open).toBe(false);
    expect(button(container, "Start server").disabled).toBe(true);
    expect(button(container.querySelector(".vx-managed-workbench__tools")!, "Import server").disabled).toBe(true);
    const port = container.querySelector<HTMLInputElement>('input[aria-label="Port"]')!;
    expect(port.disabled).toBe(false);
    await fill("Port", "25570");
    await click("Save settings");
    expect(managed.settings.port).toBe(25570);
    await fill("Port", "25571");
    completed = true;
    await act(async () => pending.resolve(imported));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Port"]')?.value).toBe("25571");
    expect(button(container, "Start server").disabled).toBe(false);
  });

  it("keeps the import's choices still while it runs", async () => {
    mockLauncher.manifest = releaseManifest("1.21.4");
    const pending = deferred<ManagedServer>();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "import_managed_server" ? pending.promise : normal(name, args));
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    await act(async () => button(scope, "Import").click());
    expect(button(scope, "Server folder").disabled).toBe(true);
    expect(button(scope, "Choose JAR…").disabled).toBe(true);
    await click("Server folder", scope);
    expect(scope.querySelector(".vx-path")?.textContent).toBe(pickedPath);
    expect(button(container.querySelector(".vx-managed-workbench__tools")!, "Import server").disabled).toBe(true);
    await act(async () => pending.reject({ code: "server.importChanged", params: {} }));
    expect(scope.querySelector(".vx-notice--danger")?.textContent).toContain("If it is running, stop it");
  });

  it("offers the latest release when the cached list does not name it yet", async () => {
    mockLauncher.manifest = { latestRelease: "1.21.4", latestSnapshot: "", versions: [] };
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    expect(scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Minecraft version"]')?.textContent).toContain("1.21.4");
    expect(button(scope, "Import").disabled).toBe(false);
  });

  it("lists releases newest first and offers a detected snapshot from the manifest", async () => {
    mockLauncher.manifest = {
      latestRelease: "1.21.4",
      latestSnapshot: "25w14a",
      versions: [
        { id: "1.20.1", type: "release", releaseTime: "2023-06-12T00:00:00Z", url: "" },
        { id: "25w14a", type: "snapshot", releaseTime: "2025-04-01T00:00:00Z", url: "" },
        { id: "1.21.4", type: "release", releaseTime: "2024-12-03T00:00:00Z", url: "" },
        { id: "24w01a", type: "snapshot", releaseTime: "2024-01-03T00:00:00Z", url: "" },
      ],
    };
    inspection = { ...inspection, minecraftVersion: "25w14a", details: [{ jar: "paper.jar", software: "Paper", minecraftVersion: "25w14a" }] };
    await render();
    const scope = await openImport();
    await click("Choose JAR…", scope);
    const versionSelect = scope.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Minecraft version"]')!;
    expect(versionSelect.textContent).toContain("25w14a");
    await act(async () => versionSelect.click());
    const list = document.querySelector<HTMLElement>('[role="listbox"][aria-label="Minecraft version"]')!;
    const offered = [...list.querySelectorAll<HTMLElement>('[role="option"]')].map((option) => option.textContent ?? "");
    expect(offered.slice(1).map((text) => text.trim())).toEqual(["1.21.4", "1.20.1", "25w14a"]);
  });

  describe("page layout and action hierarchy", () => {
    // The page's own primary actions; a closed dialog keeps its own footer.
    const primaries = () => [...container.querySelectorAll<HTMLButtonElement>(".vx-button--primary")]
      .filter((candidate) => !candidate.closest("dialog"))
      .map((candidate) => candidate.textContent?.trim());

    it("places the three views in the page header instead of a strip of their own", async () => {
      await render();
      const actions = container.querySelector(".vx-page-header__actions");
      expect(actions?.querySelector('[role="tablist"]')).not.toBeNull();
      expect(actions?.querySelectorAll('[role="tab"]')).toHaveLength(3);
      expect(container.querySelector(".vx-page-shell > .vx-multiplayer-tabs")).toBeNull();
    });

    it("keeps a listed address on one clipped line and its full text in the title", async () => {
      servers[0].address = "ops@sub.department.region.example.co.uk:25565";
      await render();
      const listed = container.querySelector(".vx-server-rail__address")!;
      expect(listed.textContent).toBe(servers[0].address);
      expect(listed.querySelectorAll("wbr")).toHaveLength(0);
      expect(listed.getAttribute("title")).toBe(servers[0].address);
      expect(container.querySelector(".vx-server-row__copy p")!.querySelectorAll("wbr").length).toBeGreaterThan(1);
    });

    it("marks the saved-server count for the small tabular figure style", async () => {
      await render();
      expect(container.querySelector(".vx-server-rail__saved .vx-section-heading__count")?.textContent).toBe("1");
    });

    it("keeps Join as the one primary action once a server is saved and Add while the list is empty", async () => {
      await render();
      expect(primaries()).toEqual(["Join"]);
      expect(button(container.querySelector(".vx-multiplayer-toolbar")!, "Add server").dataset.variant).toBe("secondary");
      await act(async () => root.unmount());
      root = createRoot(container);
      servers = [];
      await render();
      expect(primaries()).toEqual(["Add server"]);
    });

    it("replaces the detail with the add form and hands it the one primary", async () => {
      await render();
      const detail = container.querySelector(".vx-server-detail")!;
      await click("Add server");
      const form = detail.querySelector(".vx-server-form");
      expect(form).not.toBeNull();
      expect(detail.querySelector(".vx-server-row")).toBeNull();
      expect(primaries()).toEqual(["Save server"]);
      await click("Cancel", form!);
      expect(detail.querySelector(".vx-server-form")).toBeNull();
      expect(detail.querySelector(".vx-server-row")).not.toBeNull();
      expect(button(detail, "Join").dataset.variant).toBe("primary");
      expect(primaries()).toEqual(["Join"]);
    });

    it("hands the one primary action to Save server when the empty list opens the add form", async () => {
      servers = [];
      await render();
      await click("Add server");
      expect(container.querySelector(".vx-server-form")).not.toBeNull();
      expect(primaries()).toEqual(["Save server"]);
      expect(button(container.querySelector(".vx-multiplayer-toolbar")!, "Add server").dataset.variant).toBe("secondary");
    });

    it("keeps one primary action in the managed workbench, open settings included", async () => {
      managed = { ...managedFixture(), eulaAccepted: true };
      await render();
      await click("Managed servers");
      expect(primaries()).toEqual(["Start server"]);
      await click("Server settings");
      expect(primaries()).toEqual(["Start server"]);
      expect(button(container, "Save settings").dataset.variant).toBe("secondary");
    });

    it("moves the managed list actions into the workbench header instead of a toolbar row", async () => {
      await render();
      await click("Managed servers");
      expect(container.querySelector(".vx-managed-servers > .vx-multiplayer-toolbar")).toBeNull();
      // Refresh and Import act on the whole workbench: their own group in the header.
      const tools = container.querySelector(".vx-managed-workbench__head > .vx-managed-workbench__tools")!;
      expect(button(tools, "Refresh")).toBeTruthy();
      expect(button(tools, "Import server")).toBeTruthy();
    });

    it("marks stop with a stop icon instead of an empty square", async () => {
      managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
      await render();
      await click("Managed servers");
      const stop = button(container, "Save and stop");
      expect(stop.querySelector("svg.lucide-circle-stop")).not.toBeNull();
      expect(stop.querySelector("svg.lucide-square")).toBeNull();
    });

    it("folds the advanced server settings behind the Settings action", async () => {
      await render();
      await click("Managed servers");
      const toggle = button(container, "Server settings");
      expect(toggle.getAttribute("aria-expanded")).toBe("false");
      await act(async () => toggle.click());
      expect(toggle.getAttribute("aria-expanded")).toBe("true");
      const body = document.getElementById(toggle.getAttribute("aria-controls") ?? "");
      expect(body?.querySelector('input[aria-label="MOTD"]')).not.toBeNull();
      // The memory and port fields stay on the workbench and are not folded away.
      expect(container.querySelector('input[aria-label="Port"]')).not.toBeNull();
    });

    it("hints the expected player name format", async () => {
      managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
      await render();
      await click("Managed servers");
      expect(container.querySelector('input[aria-label="Player name"]')?.getAttribute("placeholder")).toBe("e.g. Steve");
    });

    it("keeps the EULA link in the reason and out of the consent row", async () => {
      await render();
      await click("Managed servers");
      const eula = container.querySelector<HTMLElement>(".vx-managed-eula")!;
      const label = eula.querySelector<HTMLLabelElement>("label.vx-managed-checkbox")!;
      expect(label.textContent).toBe("I have read and accept");
      expect(label.querySelector("a")).toBeNull();
      expect(eula.querySelector("a")).toBeNull();
      expect(container.querySelector(".vx-managed-start-reason a")?.textContent).toBe("Minecraft EULA");
    });

    it("pairs each managed status text with the shared pixel marker", async () => {
      managed = { ...managedFixture(), status: "running", pid: 12345, eulaAccepted: true };
      await render();
      await click("Managed servers");
      const listed = container.querySelector('.vx-managed-list [aria-selected="true"] .vx-status-mark');
      expect(listed?.getAttribute("data-state")).toBe("running");
      expect(listed?.querySelector(".vx-status-mark__glyph")).not.toBeNull();
      expect(container.querySelector('.vx-managed-list [aria-selected="true"]')?.textContent).toContain("Running");
      const header = container.querySelector(".vx-managed-overview .vx-status-mark");
      expect(header?.getAttribute("data-state")).toBe("running");
      expect(header?.querySelector(".vx-status-mark__glyph")).not.toBeNull();
    });

    it("gives the empty managed workbench an icon tile and its next steps", async () => {
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => name === "list_managed_servers" ? [] : normal(name, args));
      await render();
      await click("Managed servers");
      const empty = container.querySelector(".vx-managed-workspace > .vx-empty--panel");
      expect(empty?.querySelector(".vx-empty__icon.vx-icon-tile svg")).not.toBeNull();
      expect(button(empty!, "Create server").dataset.variant).toBe("primary");
    });

    it("draws the empty saved-server icon on the icon scale inside its tile", async () => {
      servers = [];
      await render();
      const icon = container.querySelector(".vx-server-row--empty .vx-empty--panel .vx-empty__icon.vx-icon-tile svg");
      expect(icon?.getAttribute("width")).toBe("24");
      expect(icon?.getAttribute("stroke-width")).not.toBe("1.2");
    });
  });
});
