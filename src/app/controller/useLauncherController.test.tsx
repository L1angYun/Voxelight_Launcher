// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { InstanceLogs } from "../../features/library/InstanceLogs";
import { useInstanceWork } from "../../features/library/useInstanceWork";
import { createLauncherI18n } from "../../i18n";
import { GlassProvider } from "../../visual/glass/GlassSystem";
import { AppearanceProvider } from "../AppearanceProvider";
import {
  acknowledgeGameLog,
  command,
  defaults,
  events,
  type Bootstrap,
  type Config,
  type Instance,
  type RunningGame,
} from "../../lib/launcher";
import { LauncherError } from "../../lib/errors";
import { LauncherProvider, useLauncher } from "./LauncherProvider";
import type { LauncherContextValue } from "./types";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  acknowledgeGameLog: vi.fn(),
  command: vi.fn(),
  events: vi.fn(),
}));

vi.mock("../../lib/accountSkin", () => ({
  useAccountSkin: () => ({
    profile: null,
    skinUrl: undefined,
    model: "auto",
    capeUrl: undefined,
    hasAccountSkin: false,
    loading: false,
    error: "",
    refresh: vi.fn(),
    setProfile: vi.fn(),
  }),
}));

const commandMock = vi.mocked(command);
const eventsMock = vi.mocked(events);
const listeners = new Map<string, (value: unknown) => void>();
let container: HTMLDivElement;
let root: Root;
let current: LauncherContextValue;
let bootstrap: Bootstrap;

function fixtureBootstrap(): Bootstrap {
  return {
    config: { ...defaults },
    accounts: [
      {
        id: "fixture-classic",
        username: "CyanFixture",
        uuid: "11111111111111111111111111111111",
        type: "microsoft",
        isSelected: true,
        expiresAt: null,
        skinUrl: null,
        skinModel: "classic",
        authlibServer: null,
      },
    ],
    instances: [
      {
        id: "fixture-world",
        name: "合成测试世界",
        versionId: "1.21.1",
        gameDirectory: "C:\\SyntheticFixture\\world",
        createdAt: "2026-10-25T08:00:00Z",
        lastPlayed: undefined,
        category: "",
        iconPath: null,
        notes: "",
        maxMemoryMb: null,
        javaPath: null,
        jvmArguments: null,
        screenWidth: null,
        screenHeight: null,
        totalPlayTime: 0,
        loader: "vanilla",
        loaderVersion: "",
      },
    ],
    installedVersions: [
      {
        id: "1.21.1",
        type: "release",
        installed: true,
        launchable: true,
        reason: undefined,
        javaMajor: 21,
      },
    ],
    capabilities: {},
  };
}

function instanceFixture(id: string, versionId: string, overrides: Partial<Instance> = {}): Instance {
  return {
    ...fixtureBootstrap().instances[0],
    id,
    name: id,
    versionId,
    kind: "version",
    ...overrides,
  };
}

function installedFixture(id: string) {
  return { id, type: "release", installed: true, launchable: true, reason: undefined, javaMajor: 21 };
}

function Harness() {
  current = useLauncher();
  return null;
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function render() {
  await act(async () => {
    root.render(createElement(LauncherProvider, null, createElement(Harness)));
  });
  await flush();
}

beforeEach(() => {
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
    removeItem: (key: string) => store.delete(key),
  });
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  bootstrap = fixtureBootstrap();
  listeners.clear();
  commandMock.mockImplementation(async (name, args) => {
    if (name === "bootstrap") return bootstrap;
    if (name === "list_versions")
      return { latestRelease: "1.21.1", latestSnapshot: "", versions: [] };
    if (name === "list_running_games") return [];
    if (name === "reserve_launch_task") return "reserved-fixture-task";
    if (name === "launch_game") return { gameId: "owned-fixture", pid: 12345 };
    if (name === "save_config") return args?.config as Config;
    if (name === "set_tour_completed") return {
      ...bootstrap.config, tourCompleted: Boolean(args?.completed), tourVersion: args?.completed ? "0.8" : undefined,
    };
    if (name === "cancel_download_task" || name === "set_download_paused") return { revision: 0, tasks: [] };
    return null;
  });
  eventsMock.mockImplementation((name, callback) => {
    listeners.set(name, callback);
    return Promise.resolve(() => listeners.delete(name));
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("launcher controller", () => {
  it("clears only the same instance's copy error after a successful retry", async () => {
    let first!: ReturnType<typeof useInstanceWork>;
    let other!: ReturnType<typeof useInstanceWork>;
    function Copies() {
      first = useInstanceWork("fixture-world", "copy");
      other = useInstanceWork("other", "copy");
      return null;
    }
    await act(async () => {
      root.render(createElement(LauncherProvider, null, createElement(Harness), createElement(Copies)));
    });
    const conflict = async () => { throw new LauncherError("instance.folderNameTaken"); };
    const success = async () => {};
    await act(async () => first.start("instance.clone", conflict));
    const failure = current.notice;
    expect(failure?.code).toBe("instance.folderNameTaken");
    await act(async () => other.start("instance.clone", success));
    expect(current.notice).toBe(failure);
    await act(async () => first.start("instance.clone", success));
    expect(current.notice).toBeNull();

    // The same error from a different operation can arrive while the retry runs.
    await act(async () => first.start("instance.clone", conflict));
    const unrelated = new LauncherError("instance.folderNameTaken");
    await act(async () => first.start("instance.clone", async () => {
      await current.run("instance.create", async () => { throw unrelated; });
    }));
    expect(current.notice?.error).toBe(unrelated);
  });

  it("refreshes the Library when Aurora receives a late pack icon", async () => {
    await render();
    const updated = { ...bootstrap.instances[0], iconPath: "D:\\Aurora\\icon.png" };
    bootstrap = { ...bootstrap, instances: [updated] };
    await act(async () => listeners.get("launcher://pack-icon-changed")?.(updated.id));
    expect(current.data.instances[0].iconPath).toBe(updated.iconPath);
  });

  it("reloads the active and listed account after automatic renewal", async () => {
    bootstrap.accounts[0].expiresAt = 1;
    await render();
    const renewed = { ...bootstrap.accounts[0], username: "Aurora", expiresAt: 4102444800, skinModel: "slim" };
    bootstrap = { ...bootstrap, accounts: [renewed] };
    await act(async () => listeners.get("launcher://accounts-changed")?.(null));
    expect(current.activeAccount).toEqual(renewed);
    expect(current.data.accounts).toEqual([renewed]);
  });

  it("ignores the cancelled initial failure after StrictMode's active bootstrap succeeds", async () => {
    const normal = commandMock.getMockImplementation()!;
    let reject!: (reason: Error) => void;
    let calls = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "bootstrap" && ++calls === 1) return new Promise((_resolve, fail) => { reject = fail; });
      return normal(name, args);
    });
    await act(async () => root.render(createElement(StrictMode, null, createElement(LauncherProvider, null, createElement(Harness)))));
    expect(current.bootstrapped).toBe(true);
    await act(async () => reject(new Error("obsolete initial error")));
    expect(current.bootstrapFailed).toBe(false);
  });
  it("ignores a stale successful bootstrap after current StrictMode data arrives", async () => {
    const normal = commandMock.getMockImplementation()!;
    let resolveOld!: (data: Bootstrap) => void;
    let calls = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "bootstrap" && ++calls === 1) return new Promise((resolve) => { resolveOld = resolve; });
      return normal(name, args);
    });
    bootstrap.config = { ...defaults, theme: "dark" };
    await act(async () => root.render(createElement(StrictMode, null, createElement(LauncherProvider, null, createElement(Harness)))));
    expect(current.config.theme).toBe("dark");
    await act(async () => resolveOld({ ...bootstrap, config: { ...defaults, theme: "light" }, accounts: [] }));
    expect(current.config.theme).toBe("dark");
    expect(current.data.accounts).toHaveLength(1);
  });

  it("reloads saved data without clobbering an in-progress appearance preview", async () => {
    bootstrap.config = { ...defaults, theme: "dark", maxMemoryMb: 4096 };
    await render();
    await act(async () => current.setConfig({ ...current.config, theme: "light" }));
    bootstrap = { ...bootstrap, config: { ...bootstrap.config, maxMemoryMb: 16384 } };
    await act(async () => current.reload());
    expect(current.data.config.maxMemoryMb).toBe(16384);
    expect(current.config.theme).toBe("light");
    expect(current.config.maxMemoryMb).toBe(16384);
  });

  it("publishes a completed save even when a pre-save Bootstrap response arrives afterwards", async () => {
    await render();
    const normal = commandMock.getMockImplementation()!;
    const reads: ((data: Bootstrap) => void)[] = [];
    commandMock.mockImplementation(async (name,args) => name === "bootstrap"
      ? new Promise((resolve) => { reads.push(resolve); }) : normal(name,args));
    let reload!: Promise<void>;
    await act(async () => { reload = current.reload(); });
    const revised = { ...current.config, theme: "light" as const };
    await act(async () => current.saveConfig(revised));
    await act(async () => { reads[0](bootstrap); });
    expect(current.config.theme).toBe("light");
    await act(async () => { reads[1]({ ...bootstrap, config: revised }); await reload; });
    expect(current.data.config.theme).toBe("light");
    expect(current.config.theme).toBe("light");
  });

  it("publishes only saved update preferences and rejects a bootstrap that predates them", async () => {
    bootstrap.config = { ...defaults, theme: "dark", maxMemoryMb: 4096 };
    await render();
    const normal = commandMock.getMockImplementation()!;
    let resolveOld!: (data: Bootstrap) => void;
    let reads = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "bootstrap") return normal(name, args);
      if (++reads === 1) return new Promise((resolve) => { resolveOld = resolve; });
      throw new LauncherError("config.busy");
    });
    let pending!: Promise<boolean>;
    await act(async () => { pending = current.refresh(); });
    const updates = { updateChannel: "stable", updateSource: "gitee", checkForUpdates: false } as const;
    const draft = { ...current.config, ...updates, theme: "light", maxMemoryMb: 8192 } as const;
    await act(async () => current.setConfig(draft));
    expect(current.config.updateChannel).toBe("auto");
    await act(async () => current.setConfig(draft, { persistedUpdates: true }));
    await act(async () => { resolveOld(bootstrap); await pending; });
    expect(current.data.config).toMatchObject({ ...updates, theme: "dark", maxMemoryMb: 4096 });
    expect(current.config).toMatchObject({ ...updates, theme: "light", maxMemoryMb: 4096 });
    expect(reads).toBe(2);
  });

  it("uses the explicit appearance-only IPC while another operation owns the global lock", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "save_appearance_config") return Object.assign({}, bootstrap.config, args?.patch);
      if (name === "save_config") throw new LauncherError("config.busy");
      return normal(name, args);
    });
    await render();
    const candidate = { ...current.config, theme: "light" as const };
    await act(async () => {
      await expect(current.saveConfig(candidate, { appearancePatch: { theme: "light" } })).resolves.toMatchObject({ theme: "light" });
    });
    expect(commandMock).toHaveBeenCalledWith("save_appearance_config", { patch: { theme: "light" } });
    expect(commandMock.mock.calls.some(([name]) => name === "save_config")).toBe(false);
    expect(current.data.config.theme).toBe("light");
  });

  it("reads again when a config save lands during a reload, so what the reload was for is not lost", async () => {
    await render();
    const account = { ...bootstrap.accounts[0], id: "added", username: "Aurora" };
    const normal = commandMock.getMockImplementation()!;
    let resolveOld: (value: Bootstrap) => void = () => {}, reads = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "bootstrap") return normal(name, args);
      reads += 1;
      return reads === 1 ? new Promise((resolve) => { resolveOld = resolve; }) : bootstrap;
    });
    const before = bootstrap;
    bootstrap = { ...bootstrap, accounts: [...bootstrap.accounts, account] };
    let reload!: Promise<void>;
    await act(async () => { reload = current.reload(); });
    await act(async () => { await current.setTourCompleted(true); });
    bootstrap = { ...bootstrap, config: { ...bootstrap.config, tourCompleted: true } };
    await act(async () => { resolveOld({ ...before, accounts: bootstrap.accounts }); await reload; });
    expect(current.data.accounts.map((item) => item.username)).toContain("Aurora");
    expect(current.config.tourCompleted).toBe(true);
  });
  it("leaves the lifetime of a notice to the notification that shows it", async () => {
    await render();
    vi.useFakeTimers();
    try {
      await act(async () => { await current.run("fixture", async () => { throw new LauncherError("desktop.required"); }); });
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      expect(current.notice?.code).toBe("desktop.required");
      await act(async () => current.dismissNotice());
      expect(current.notice).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
  it("exposes a retryable initial bootstrap failure without treating a later reload failure as boot failure", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "bootstrap") throw new Error("offline");
      return normal(name, args);
    });
    await render();
    expect(current.bootstrapped).toBe(false);
    expect(current.bootstrapFailed).toBe(true);
    commandMock.mockImplementation(normal);
    await act(async () => { await current.reload(); });
    expect(current.bootstrapped).toBe(true);
    expect(current.bootstrapFailed).toBe(false);
    commandMock.mockImplementation(async (name, args) => {
      if (name === "bootstrap") throw new Error("offline again");
      return normal(name, args);
    });
    await act(async () => { await expect(current.reload()).rejects.toThrow("offline again"); });
    expect(current.bootstrapped).toBe(true);
    expect(current.bootstrapFailed).toBe(false);
  });

  it("waits for the actual bootstrap config even for an empty library, and stays ready during later reloads", async () => {
    let resolve!: (value: Bootstrap) => void;
    let pending = new Promise<Bootstrap>(done => { resolve = done; });
    commandMock.mockImplementation(async name => name === "bootstrap" ? pending : name === "list_running_games" ? [] : null);
    bootstrap = { ...bootstrap, accounts: [], instances: [], installedVersions: [], config: { ...defaults, effects: "lite" } };
    await render();
    expect(current.bootstrapped).toBe(false);
    await act(async () => resolve(bootstrap));
    expect(current.bootstrapped).toBe(true);
    expect(current.config.effects).toBe("lite");
    expect(current.data.instances).toEqual([]);
    pending = new Promise<Bootstrap>(done => { resolve = done; });
    let reloading!: Promise<void>;
    await act(async () => { reloading = current.reload(); });
    expect(current.bootstrapped).toBe(true);
    await act(async () => { resolve(bootstrap); await reloading; });
    expect(current.bootstrapped).toBe(true);
  });

  it("does not mark a failed initial bootstrap as loaded defaults", async () => {
    commandMock.mockImplementation(async name => {
      if (name === "bootstrap") throw new LauncherError("desktop.required");
      return name === "list_running_games" ? [] : null;
    });
    await render();
    expect(current.bootstrapped).toBe(false);
    expect(current.notice?.code).toBe("desktop.required");
  });

  it("reads a snapshot without a memory mode as manual memory, as the backend does, and fills the other missing fields", async () => {
    const legacy: Partial<Config> = { ...defaults, maxMemoryMb: 6144 };
    delete legacy.memoryMode;
    delete legacy.ambientLightIntensity;
    bootstrap = { ...bootstrap, config: legacy as Config };
    await render();
    expect(current.bootstrapped).toBe(true);
    expect(current.config.memoryMode).toBe("manual");
    expect(current.data.config.memoryMode).toBe("manual");
    expect(current.config.maxMemoryMb).toBe(6144);
    expect(current.config.ambientLightIntensity).toBe(defaults.ambientLightIntensity);
    // A snapshot that names its mode keeps it.
    bootstrap = { ...bootstrap, config: { ...defaults, memoryMode: "auto" } };
    await act(async () => { await current.reload(); });
    expect(current.config.memoryMode).toBe("auto");
  });

  it("cancels the exact launch reservation before a delayed reservation can start anything", async () => {
    const normal = commandMock.getMockImplementation()!;
    let reserve!: (id: string) => void;
    const reservation = new Promise<string>(resolve => { reserve = resolve; });
    commandMock.mockImplementation(async (name, args) => name === "reserve_launch_task" ? reservation : normal(name, args));
    await render();
    act(() => current.selectInstance("fixture-world"));
    let launching!: Promise<void>;
    let cancelling!: Promise<void>;
    await act(async () => { launching = current.launch(); });
    await act(async () => { cancelling = current.cancelPreparation(); });
    await act(async () => { reserve("reserved-world-29"); await Promise.all([launching, cancelling]); });
    expect(commandMock).toHaveBeenCalledWith("cancel_download_task", { taskId: "reserved-world-29" });
    expect(commandMock).not.toHaveBeenCalledWith("cancel_download_task", { taskId: null });
    expect(commandMock.mock.calls.some(([name]) => name === "launch_game" || name === "set_download_paused")).toBe(false);
  });

  it("owns launch preparation and exact cancellation while another install owns the busy message", async () => {
    const normal = commandMock.getMockImplementation()!;
    let finishInstall!: () => void;
    const installResult = new Promise<void>(resolve => { finishInstall = resolve; });
    let finishLaunch!: (reason: LauncherError) => void;
    const launchResult = new Promise<never>((_resolve, reject) => { finishLaunch = reject; });
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_launch_task") return "launch-while-installing";
      if (name === "launch_game") return launchResult;
      return normal(name, args);
    });
    await render();
    let installing!: Promise<unknown>;
    let launching!: Promise<void>;
    await act(async () => { installing = current.run("instance.install", () => installResult); });
    await act(async () => { launching = current.launch(); });
    const wasPreparing = current.preparing;
    const competingBusy = current.busy;
    await act(async () => current.cancelPreparation());
    const didCancelLaunch = commandMock.mock.calls.some(([name, args]) => name === "cancel_download_task" && args?.taskId === "launch-while-installing");
    await act(async () => { finishLaunch(new LauncherError("download.cancelled")); await launching; });
    expect(wasPreparing).toBe(true);
    expect(competingBusy).toBe("instance.install");
    expect(didCancelLaunch).toBe(true);
    expect(current.preparing).toBe(false);
    expect(current.notice?.kind).not.toBe("error");
    await act(async () => { finishInstall(); await installing; });
  });

  it("ignores another operation's progress even when it targets the same version", async () => {
    const normal = commandMock.getMockImplementation()!;
    let finish!: (result: { gameId: string; pid: number }) => void;
    const launchResult = new Promise<{ pid: number }>(resolve => { finish = resolve; });
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_launch_task") return "owned-launch-33";
      if (name === "launch_game") return launchResult;
      return normal(name, args);
    });
    await render();
    let launching!: Promise<void>;
    await act(async () => { launching = current.launch(); });
    const delivered = { versionId: "1.21.1", stage: "assets", total: 100, bytesCompleted: 0, bytesTotal: 0, message: "fixture progress" };
    await act(async () => listeners.get("launcher://progress")?.({ ...delivered, taskId: "owned-launch-33", operation: "launch", completed: 37 }));
    expect(current.progress?.completed).toBe(37);
    await act(async () => listeners.get("launcher://progress")?.({ ...delivered, taskId: "separate-install-51", operation: "install", completed: 82 }));
    expect(current.progress?.completed).toBe(37);
    await act(async () => { finish({ gameId: "owned-fixture", pid: 12345 }); await launching; });
    await act(async () => listeners.get("launcher://progress")?.({ ...delivered, taskId: "owned-launch-33", operation: "launch", completed: 100 }));
    expect(current.progress).toBeNull();
  });

  it("keeps Aurora's last launch stage on failure, but never on cancel or retry", async () => {
    const normal = commandMock.getMockImplementation()!;
    let reject!: (reason: LauncherError) => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_launch_task") return "aurora-launch";
      if (name === "launch_game") return new Promise<never>((_, fail) => { reject = fail; });
      return normal(name, args);
    });
    await render();
    let launching!: Promise<void>;
    const send = (taskId: string, stage: string) => listeners.get("launcher://progress")?.({
      taskId, stage, versionId: "1.21.1", operation: "launch", completed: 0, total: 0, bytesCompleted: 0, bytesTotal: 0, message: "",
    });
    await act(async () => { launching = current.launch(); });
    await act(async () => {
      send("aurora-launch", "java-check");
      send("unrelated-launch", "download");
      reject(new LauncherError("java.invalid"));
      await launching;
    });
    expect(current.progress).toBeNull();
    expect(current.failedLaunch).toMatchObject({ instanceId: "fixture-world", stage: "java-check" });
    await act(async () => { launching = current.launch(); });
    expect(current.failedLaunch).toBeUndefined();
    await act(async () => {
      send("aurora-launch", "download");
      reject(new LauncherError("download.cancelled"));
      await launching;
    });
    expect(current.failedLaunch).toBeUndefined();
  });

  it("coalesces a burst of launch progress while delivering the latest reading", async () => {
    const normal = commandMock.getMockImplementation()!;
    let finish!: (result: { gameId: string; pid: number }) => void;
    const launchResult = new Promise<{ gameId: string; pid: number }>(resolve => { finish = resolve; });
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_launch_task") return "owned-launch-burst";
      if (name === "launch_game") return launchResult;
      return normal(name, args);
    });
    await render();
    let launching!: Promise<void>;
    await act(async () => { launching = current.launch(); });
    const delivered = { versionId: "1.21.1", stage: "assets", total: 100, bytesCompleted: 0, bytesTotal: 0, message: "fixture progress" };
    const emit = (completed: number) => listeners.get("launcher://progress")?.({ ...delivered, taskId: "owned-launch-burst", operation: "launch", completed });
    vi.useFakeTimers();
    try {
      await act(async () => emit(1));
      expect(current.progress?.completed).toBe(1);
      for (let completed = 2; completed <= 50; completed++) {
        await act(async () => emit(completed));
        expect(current.progress?.completed, `event ${completed} waited for the coalescing interval`).toBe(1);
      }
      await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
      expect(current.progress?.completed).toBe(50);
      await act(async () => emit(51));
      expect(current.progress?.completed).toBe(51);
      // A different total can revise the batch, never the launch meter.
      const reached = current.progress?.launch?.fraction;
      expect(reached).toBeGreaterThan(0);
      await act(async () => emit(5));
      await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
      expect(current.progress?.completed).toBe(5);
      expect(current.progress?.launch?.fraction).toBe(reached);
      // A pending trailing update is discarded when the launch ends.
      await act(async () => emit(52));
      await act(async () => { finish({ gameId: "owned-fixture", pid: 12345 }); await launching; });
      await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
      expect(current.progress).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("launches the selected instance using its reservation and ignores cancellation after it starts", async () => {
    await render();
    act(() => current.selectInstance("fixture-world"));
    expect(current.selectedInstance?.id).toBe("fixture-world");
    await act(async () => current.launch());
    expect(commandMock).toHaveBeenCalledWith("reserve_launch_task", { versionId: "1.21.1", instanceId: "fixture-world" });
    expect(commandMock).toHaveBeenCalledWith("launch_game", {
      versionId: "1.21.1",
      instanceId: "fixture-world",
      accountId: "fixture-classic",
      taskId: "reserved-fixture-task",
    });
    await act(async () => current.cancelPreparation());
    expect(commandMock.mock.calls.some(([name]) => name === "cancel_download_task" || name === "set_download_paused")).toBe(false);
    expect(current.busy).toBe("");
  });

  it("releases only its queued reservation if launch IPC fails before entering the handler", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_launch_task") return "aborted-launch-fixture";
      if (name === "launch_game") throw new LauncherError("desktop.required");
      if (name === "cancel_download_task") throw new LauncherError("download.notFound");
      return normal(name, args);
    });
    await render();
    await act(async () => current.launch());
    expect(commandMock.mock.calls.filter(([name]) => name === "cancel_download_task")).toEqual([
      ["cancel_download_task", { taskId: "aborted-launch-fixture" }],
    ]);
    expect(current.notice?.code).toBe("desktop.required");
    expect(current.preparing).toBe(false);
  });

  it("launches the Aurora save in the exact instance using the usual reservation", async () => {
    await render();
    await act(async () => current.launch("fixture-world", { folderName: "Aurora Hills", snapshot: "aurora-save" }));
    expect(commandMock).toHaveBeenCalledWith("launch_game", {
      versionId: "1.21.1", instanceId: "fixture-world", accountId: "fixture-classic",
      worldFolder: "Aurora Hills", worldSnapshot: "aurora-save", taskId: "reserved-fixture-task",
    });
  });

  it("passes a direct multiplayer address to the native launch boundary", async () => {
    await render();
    await act(async () => current.launchMultiplayer("fixture-world", "play.example.invalid:25565"));
    expect(commandMock).toHaveBeenCalledWith("launch_game", {
      versionId: "1.21.1",
      instanceId: "fixture-world",
      accountId: "fixture-classic",
      serverAddress: "play.example.invalid:25565",
      taskId: "reserved-fixture-task",
    });
  });

  it("returns the canonical settings saved by the native command", async () => {
    await render();
    await act(async () => {
      await expect(current.saveConfig(current.config)).resolves.toEqual(current.config);
    });
  });

  it("explains an offline game folder before reserving Play or joining a server", async () => {
    const path = bootstrap.instances[0].gameDirectory;
    bootstrap.accounts[0].username = "Aurora";
    bootstrap.config = { ...bootstrap.config, gameDirectory: path, gameFolders: [
      { path, label: "External", active: true, available: false },
    ] };
    await render();
    await act(async () => current.launch("fixture-world"));
    expect(current.notice).toMatchObject({ code: "gameFolder.unavailable", params: { reason: "driveMissing" } });
    act(() => current.dismissNotice());
    await act(async () => current.launchMultiplayer("fixture-world", "play.example.invalid"));
    expect(current.notice).toMatchObject({ code: "gameFolder.unavailable", params: { reason: "driveMissing" } });
    expect(commandMock).not.toHaveBeenCalledWith("reserve_launch_task", expect.anything());
    expect(commandMock).not.toHaveBeenCalledWith("launch_game", expect.anything());
    // A new snapshot, as the native command returns it: the folder the page
    // already holds stays offline until it has reloaded.
    bootstrap = { ...bootstrap, config: { ...bootstrap.config,
      gameFolders: bootstrap.config.gameFolders.map((folder) => ({ ...folder, available: true })) } };
    await act(async () => current.launch("fixture-world"));
    expect(commandMock).not.toHaveBeenCalledWith("reserve_launch_task", expect.anything());
    await act(async () => current.reload());
    await act(async () => current.launch("fixture-world"));
    expect(commandMock).toHaveBeenCalledWith("reserve_launch_task", expect.objectContaining({ instanceId: "fixture-world" }));
  });

  it("reconciles selection after the selected instance disappears", async () => {
    await render();
    act(() => current.selectInstance("fixture-world"));
    bootstrap.instances = [];
    await act(async () => current.reload());
    expect(current.selectedInstance).toBeUndefined();
    expect(current.selectedVersionId).toBe("1.21.1");
  });

  it("restores the selected instance after a restart even without launching it", async () => {
    bootstrap.instances = [instanceFixture("world-old", "1.20.1"), instanceFixture("Aurora", "1.21.1")];
    await render();
    act(() => current.selectInstance("Aurora"));
    await act(async () => root.render(null));
    bootstrap.instances[1].versionId = "1.21.2";
    await render();
    expect(current.selectedInstance?.id).toBe("Aurora");
    expect(current.selectedVersionId).toBe("1.21.2");
    await act(async () => root.render(null));
    bootstrap.instances.pop();
    await render();
    expect(current.selectedInstance?.id).toBe("world-old");
    expect(current.selectedVersionId).toBe("1.20.1");
  });

  it("restores an explicit version-only choice and ignores malformed storage", async () => {
    window.localStorage.setItem("vx:launch-target", "{");
    bootstrap.installedVersions = [installedFixture("1.21.1")];
    await render();
    expect(current.selectedInstance?.id).toBe("fixture-world");
    act(() => current.selectVersion("1.21.1"));
    await act(async () => root.render(null));
    await render();
    expect(current.selectedInstance).toBeUndefined();
    expect(current.selectedVersionId).toBe("1.21.1");
  });

  it("can switch instances when the WebView blocks local storage", async () => {
    const blocked = () => { throw new Error("Storage unavailable"); };
    vi.stubGlobal("localStorage", { getItem: blocked, setItem: blocked, removeItem: blocked });
    bootstrap.instances.push(instanceFixture("Aurora", "1.20.4"));
    await render();
    act(() => current.selectInstance("Aurora"));
    expect(current.selectedInstance?.id).toBe("Aurora");
  });

  it("selects the first instance when the launcher starts without a choice", async () => {
    await render();
    expect(current.selectedInstance?.id).toBe("fixture-world");
  });

  it("keeps the selected version on the instance the launcher selects at start", async () => {
    // The loader instance's own version is not the first installed version, so
    // a selection that kept the first version would pair this instance with
    // the wrong version (Discover would then resolve and install against it).
    bootstrap.instances = [{
      ...bootstrap.instances[0],
      versionId: "fabric-loader-0.16.9-1.21.1",
      loader: "fabric",
      loaderVersion: "0.16.9",
    }];
    bootstrap.installedVersions = [
      ...bootstrap.installedVersions,
      { ...bootstrap.installedVersions[0], id: "fabric-loader-0.16.9-1.21.1" },
    ];
    await render();
    expect(current.selectedInstance?.id).toBe("fixture-world");
    expect(current.selectedVersionId).toBe("fabric-loader-0.16.9-1.21.1");
    expect(current.selectedVersion?.id).toBe("fabric-loader-0.16.9-1.21.1");
    act(() => current.selectVersion("1.21.1"));
    expect(current.selectedInstance).toBeUndefined();
    expect(current.selectedVersionId).toBe("1.21.1");
  });

  it("pairs the startup instance with its own version even when the version list sorts differently", async () => {
    // state.json order differs from the backend's descending id sort.
    bootstrap.instances = [instanceFixture("world-old", "1.20.1"), instanceFixture("world-new", "1.21.1")];
    bootstrap.installedVersions = [installedFixture("1.21.1"), installedFixture("1.20.1")];
    await render();
    expect(current.selectedInstance?.id).toBe("world-old");
    expect(current.selectedVersionId).toBe("1.20.1");
    expect(current.selectedVersion?.id).toBe("1.20.1");

    await act(async () => current.reload());
    expect(current.selectedVersionId).toBe(current.selectedInstance?.versionId);
  });

  it("moves to another instance together with its version when the selected one disappears", async () => {
    bootstrap.instances = [instanceFixture("world-old", "1.20.1"), instanceFixture("world-new", "1.21.1")];
    bootstrap.installedVersions = [installedFixture("1.21.1"), installedFixture("1.20.1")];
    await render();
    act(() => current.selectInstance("world-new"));
    expect(current.selectedVersionId).toBe("1.21.1");
    bootstrap.instances = [instanceFixture("world-old", "1.20.1")];
    bootstrap.installedVersions = [installedFixture("1.20.1")];
    await act(async () => current.reload());
    expect(current.selectedInstance?.id).toBe("world-old");
    expect(current.selectedVersionId).toBe("1.20.1");
  });

  it("keeps an explicit version-only choice across reloads instead of pairing it with the first instance", async () => {
    bootstrap.instances = [instanceFixture("world-old", "1.20.1")];
    bootstrap.installedVersions = [installedFixture("1.21.1"), installedFixture("1.20.1")];
    await render();
    act(() => current.selectVersion("1.21.1"));
    await act(async () => current.reload());
    expect(current.selectedInstance).toBeUndefined();
    expect(current.selectedVersionId).toBe("1.21.1");

    act(() => current.selectInstance("world-old"));
    await act(async () => current.reload());
    expect(current.selectedInstance?.id).toBe("world-old");
    expect(current.selectedVersionId).toBe("1.20.1");
  });

  it("joins a server with exactly the instance it names when another record shares its version", async () => {
    const versionId = "fabric-loader-0.16.9-1.21.1";
    bootstrap.instances = [
      instanceFixture("managed-modded", versionId, { kind: "managed" }),
      instanceFixture("version-folder", versionId),
    ];
    bootstrap.installedVersions = [installedFixture(versionId)];
    await render();
    await act(async () => current.launchMultiplayer("version-folder", "play.example.invalid:25565"));
    expect(commandMock).toHaveBeenCalledWith("launch_game", {
      versionId,
      instanceId: "version-folder",
      accountId: "fixture-classic",
      serverAddress: "play.example.invalid:25565",
      taskId: "reserved-fixture-task",
    });
    expect(commandMock).not.toHaveBeenCalledWith("launch_game", expect.objectContaining({ instanceId: "managed-modded" }));
  });

  it("refuses a multiplayer join for an instance that is not in the library", async () => {
    await render();
    await act(async () => current.launchMultiplayer("1.21.1", "play.example.invalid:25565"));
    expect(commandMock).not.toHaveBeenCalledWith("launch_game", expect.anything());
    expect(current.notice?.code).toBe("instance.required");
  });

  it("acknowledges Aurora batches once applied and keeps cumulative gaps past the copied tail", async () => {
    await render();
    const log = listeners.get("launcher://log")!;
    const gameId = "Aurora";
    const line = (n: number) => ({ gameId, level: "game", message: String(n), timestamp: "now" });
    await act(async () => {
      for (let i = 0; i < 2048; i += 64) {
        const batch = { gameId, sequence: i + 64, skipped: 7, lines: Array.from({ length: 64 }, (_, j) => line(i + j)) };
        log(batch);
        log(batch);
      }
      listeners.get("launcher://game-exit")!({ gameId, code: 1 });
    });
    expect(acknowledgeGameLog).toHaveBeenCalledWith(gameId, 2048);
    expect(current.logs[0].output?.skipped).toBe(7);
    expect(current.logs.slice(-2).map(row => row.message)).toEqual(["2046", "2047"]);
    expect(current.logs).toHaveLength(400);
  });

  it("keeps one translatable Aurora warning when a large line fills the byte budget", async () => {
    await render();
    const gameId = "Aurora-gap";
    const line = (message: string) => ({ gameId, level: "warn", message, timestamp: "now" });
    await act(async () => {
      listeners.get("launcher://log")!({
        gameId, sequence: 8, skipped: 7, gap: true,
        lines: [line("Game output queue full. Skipped 7 lines."), line("Aurora tail")],
      });
      listeners.get("launcher://game-exit")!({ gameId, code: 1, output: { skipped: 7 } });
    });
    expect(current.logs.map(row => row.message)).toEqual(["", "Aurora tail"]);
    expect(current.logs[0].output?.skipped).toBe(7);
  });

  it("discards an unregistered Aurora launch without a crash or a late buffer", async () => {
    await render();
    const gameId = "Aurora-failed";
    const log = listeners.get("launcher://log")!;
    const initial = current.notice;
    await act(async () => {
      log({ gameId, level: "warn", message: "Aurora early output" });
      log({ gameId, sequence: 2, discard: true, lines: [] });
      log({ gameId, level: "warn", message: "Aurora late output" });
      listeners.get("launcher://game-exit")!({ gameId, code: 1 });
    });
    expect(acknowledgeGameLog).toHaveBeenCalledWith(gameId, 2);
    expect(current.notice).toBe(initial);
    expect(current.logs).toEqual([]);
  });

  it("takes Aurora's last 400 lines in batch order before handling a crash", async () => {
    await render();
    const lines = Array.from({ length: 402 }, (_, index) => ({
      gameId: "Aurora", level: index % 2 ? "warn" : "game", message: String(index), timestamp: String(index),
    }));
    await act(async () => {
      const log = listeners.get("launcher://log")!;
      log(lines[0]);
      for (let i = 1; i < lines.length; i += 32) log(lines.slice(i, i + 32));
      log([{ ...lines[0], gameId: "Aurora-other" }]);
      listeners.get("launcher://game-exit")!({ gameId: "Aurora", code: 1 });
      log([lines[0]]);
    });
    expect(current.logs).toHaveLength(400);
    expect(current.logs).toEqual(lines.slice(-400));
  });

  it("keeps only the crashed game's output even when other launches log before and after exit", async () => {
    await render();
    await act(async () => {
      const log = listeners.get("launcher://log")!;
      listeners.get("launcher://games")?.([{ gameId: "stock", instanceId: "fixture-world", versionId: "1.21.1" }]);
      log({ level: "error", message: "A failed preparation" });
      log({ gameId: "patched", level: "info", message: "patched DLL hash" });
      log({ gameId: "stock", level: "game", message: "[main/ERROR]: Stock failure" });
      listeners.get("launcher://game-exit")?.({ gameId: "stock", code: 1, requestedStop: false });
      log({ gameId: "patched", level: "error", message: "other failure" });
      log({ gameId: "stock", level: "warn", message: "late pipe output" });
    });
    expect(current.notice?.code).toBe("game.crashed");
    expect(current.logs.map(entry => entry.message)).toEqual(["[main/ERROR]: Stock failure"]);
  });

  it("replaces the visible and copied patched log when a stock game starts and exits in one batch", async () => {
    const normal = commandMock.getMockImplementation()!;
    let message = "patched DLL hash";
    commandMock.mockImplementation(async (name, args) => name === "read_game_log"
      ? { path: null, lines: [{ time: null, thread: null, level: "info", message }], truncated: false }
      : normal(name, args));
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      <I18nextProvider i18n={i18n}>
        <LauncherProvider>
          <AppearanceProvider config={bootstrap.config}>
            <GlassProvider effects="lite" reducedMotion>
              <InstanceLogs versionId="1.21.1" instanceId="fixture-world" />
            </GlassProvider>
          </AppearanceProvider>
        </LauncherProvider>
      </I18nextProvider>,
    ));
    expect(container.textContent).toContain("patched DLL hash");
    const game: RunningGame = { gameId: "stock", pid: 99, versionId: "1.21.1", instanceId: "fixture-world" };
    const briefSession = async (session: RunningGame) => act(async () => {
      listeners.get("launcher://games")!([session]);
      listeners.get("launcher://games")!([]);
      listeners.get("launcher://game-exit")!({ gameId: session.gameId, pid: session.pid, code: 1, requestedStop: false });
    });
    message = "unrelated exit";
    await briefSession({ ...game, gameId: "other", instanceId: "other-world" });
    expect(container.textContent).toContain("patched DLL hash");
    message = "stock exit";
    await briefSession(game);
    expect(container.textContent).not.toContain("patched DLL hash");
    expect(container.textContent).toContain("stock exit");
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      await act(async () => [...container.querySelectorAll("button")].find(button => button.textContent === "Copy log")!.click());
      expect(writeText).toHaveBeenCalledWith("info stock exit");
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("applies running events and exposes normalized busy errors", async () => {
    await render();
    const running: RunningGame = {
      gameId: "owned-fixture",
      pid: 99,
      versionId: "1.21.1",
      instanceId: "fixture-world",
      gameDirectory: "C:\\SyntheticFixture\\world",
      startedAt: "2026-10-26T00:00:00Z",
    };
    act(() => listeners.get("launcher://games")?.([running]));
    expect(current.running).toEqual([running]);
    commandMock.mockImplementation(async (name) => {
      if (name === "reserve_launch_task") return "reserved-busy-fixture";
      if (name === "launch_game") throw new LauncherError("instance.running", {}, "实例正在运行");
      if (name === "bootstrap") return bootstrap;
      if (name === "list_versions") return { latestRelease: "1.21.1", versions: [] };
      return null;
    });
    await act(async () => current.launch());
    expect(current.busy).toBe("");
    expect(current.notice?.code).toBe("instance.running");
    expect(current.notice?.error).toBeInstanceOf(LauncherError);
  });

  it("reports a real crash while force-stop consent is still pending", async () => {
    const normal = commandMock.getMockImplementation()!;
    let decline!: () => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "stop_game") return normal(name, args);
      if (!args?.force) return { status: "forceRequired" };
      return new Promise(resolve => { decline = () => resolve({ status: "declined" }); });
    });
    await render();
    act(() => listeners.get("launcher://games")?.([{ gameId: "owned", instanceId: "fixture-world", versionId: "1.21.1" }]));
    let stopping!: Promise<unknown>;
    await act(async () => { stopping = current.stop(); });
    await act(async () => {
      listeners.get("launcher://game-exit")?.({ gameId: "owned", code: 1, requestedStop: false,
        notice: { code: "patchedLwjglLoadFailed", params: { instanceId: "fixture-world", version: "3.3.3" } } });
      decline();
      await stopping;
    });
    expect(current.notice).toMatchObject({ code: "game.crashed", params: { patchedLwjgl: { version: "3.3.3" } } });
  });

  it("requests grace before native consent and a decline leaves the selected game running", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "stop_game") return { status: args?.force ? "declined" : "forceRequired" };
      return normal(name, args);
    });
    await render();
    act(() => listeners.get("launcher://games")?.([{ gameId: "owned-game", pid: 42, versionId: "1.21.1" }]));
    await act(async () => current.stop());
    expect(commandMock.mock.calls.filter(([name]) => name === "stop_game")).toEqual([
      ["stop_game", { gameId: "owned-game", force: false }],
      ["stop_game", { gameId: "owned-game", force: true }],
    ]);
    expect(current.running.map(game => game.gameId)).toEqual(["owned-game"]);
  });

  it("stops the named instance's game instead of the selected one", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "stop_game") return { status: "stopped" };
      return normal(name, args);
    });
    await render();
    act(() => listeners.get("launcher://games")?.([
      { gameId: "selected-game", pid: 41, versionId: "1.21.1", instanceId: "fixture-world" },
      { gameId: "other-game", pid: 42, versionId: "1.21.1", instanceId: "other-world" },
    ]));
    await act(async () => current.stop("other-world"));
    expect(commandMock.mock.calls.filter(([name]) => name === "stop_game")).toEqual([
      ["stop_game", { gameId: "other-game", force: false }],
    ]);
    expect(current.running.map(game => game.gameId)).toEqual(["selected-game"]);
    // An instance without a running game stops nothing, not the selected game.
    await act(async () => current.stop("idle-world"));
    expect(commandMock.mock.calls.filter(([name]) => name === "stop_game")).toHaveLength(1);
    expect(current.notice?.code).toBe("game.notRunning");
  });

  it("a stopped game does not clear another game that reuses its displayed PID", async () => {
    const normal = commandMock.getMockImplementation()!;
    let finish!: () => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "stop_game") return new Promise(resolve => { finish = () => resolve({ status: "stopped" }); });
      return normal(name, args);
    });
    await render();
    const first = { gameId: "older", pid: 42, versionId: "1.21.1" };
    const second = { ...first, gameId: "newer" };
    act(() => listeners.get("launcher://games")?.([first]));
    let request!: Promise<void>;
    await act(async () => { request = current.stop(); });
    act(() => listeners.get("launcher://games")?.([second]));
    await act(async () => { finish(); await request; });
    expect(current.running).toEqual([second]);
    expect(commandMock).not.toHaveBeenCalledWith("stop_game", { gameId: "newer", force: false });
  });

  it("saves config through the same command and updates the shared snapshot", async () => {
    await render();
    const next = { ...current.config, effects: "lite" as const };
    await act(async () => current.saveConfig(next));
    expect(commandMock).toHaveBeenCalledWith("save_config", { config: next });
    expect(current.config.effects).toBe("lite");
    expect(current.data.config.effects).toBe("lite");
  });

  it.each(["save_config", "set_tour_completed"])("Aurora preserves both writes when %s returns last", async (late) => {
    bootstrap.config = { ...defaults, tourCompleted: true, tourVersion: "0.7" };
    await render();
    const normal = commandMock.getMockImplementation()!;
    let release!: () => void;
    const delayed = new Promise<void>((resolve) => { release = resolve; });
    commandMock.mockImplementation(async (name, args) => {
      if (name === late) await delayed;
      return normal(name, args);
    });
    await act(async () => {
      const settings = current.saveConfig({ ...current.config, downloadSource: "bmclapi" });
      const tour = current.setTourCompleted(true);
      await (late === "save_config" ? tour : settings);
      release();
      await Promise.all([settings, tour]);
    });
    for (const snapshot of [current.config, current.data.config]) {
      expect(snapshot).toMatchObject({ tourCompleted: true, tourVersion: "0.8", downloadSource: "bmclapi" });
    }
  });

  it("Aurora waits for the running game snapshot without replacing a newer event", async () => {
    const normal = commandMock.getMockImplementation()!;
    let resolve!: (games: RunningGame[]) => void;
    const initial = new Promise<RunningGame[]>((done) => { resolve = done; });
    commandMock.mockImplementation(async (name, args) => name === "list_running_games" ? initial : normal(name, args));
    await render();
    expect(current.loadingGames).toBe(true);
    act(() => listeners.get("launcher://games")?.([{ gameId: "Aurora", versionId: "1.21.1" }]));
    expect(current.loadingGames).toBe(false);
    await act(async () => { resolve([]); });
    expect(current.running[0]?.gameId).toBe("Aurora");
  });

  it("records the tour flag without a whole-config save and keeps an appearance preview", async () => {
    bootstrap.config = { ...defaults, theme: "dark", tourCompleted: false };
    await render();
    await act(async () => current.setConfig({ ...current.config, theme: "light" }));

    await act(async () => {
      await expect(current.setTourCompleted(true)).resolves.toMatchObject({ tourCompleted: true });
    });

    expect(commandMock).toHaveBeenCalledWith("set_tour_completed", { completed: true });
    expect(commandMock.mock.calls.some(([name]) => name === "save_config")).toBe(false);
    expect(current.data.config.tourCompleted).toBe(true);
    expect(current.data.config.theme).toBe("dark");
    // The unsaved Light preview stays visible and is not written to the config.
    expect(current.config.tourCompleted).toBe(true);
    expect(current.config.theme).toBe("light");
  });

  it("records the patched LWJGL notice flag alone and keeps an appearance preview", async () => {
    bootstrap.config = { ...defaults, theme: "dark", patchedLwjglNoticeShown: false };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "mark_patched_lwjgl_notice_shown"
      ? { ...bootstrap.config, patchedLwjglNoticeShown: true }
      : normal(name, args));
    await render();
    await act(async () => current.setConfig({ ...current.config, theme: "light" }));

    await act(async () => {
      await expect(current.markPatchedLwjglNoticeShown!()).resolves.toMatchObject({ patchedLwjglNoticeShown: true });
    });

    expect(commandMock).toHaveBeenCalledWith("mark_patched_lwjgl_notice_shown");
    expect(commandMock.mock.calls.some(([name]) => name === "save_config")).toBe(false);
    expect(current.data.config.patchedLwjglNoticeShown).toBe(true);
    expect(current.config.patchedLwjglNoticeShown).toBe(true);
    expect(current.config.theme).toBe("light");
  });

  it("reports a patched LWJGL load failure as its instance's crash, named from the notice", async () => {
    await render();
    const build = { version: "3.3.3", sha256: "c6e89cb7" };
    const game = { gameId: "lwjgl-game", pid: 61, versionId: "1.21.1", instanceId: "fixture-world", gameDirectory: "C:\\SyntheticFixture\\world", patchedLwjgl: build };
    act(() => listeners.get("launcher://games")?.([game]));
    const notice = { code: "patchedLwjglLoadFailed", params: { ...build, instanceId: "fixture-world", persisted: true } };
    await act(async () => listeners.get("launcher://game-exit")?.({ gameId: game.gameId, pid: game.pid, code: 1, requestedStop: false, notice }));
    expect(current.notice).toMatchObject({
      kind: "error", code: "game.crashed",
      params: { name: "合成测试世界", instanceId: "fixture-world", code: 1, patchedLwjgl: { ...build, persisted: true } },
    });

    // A game the launcher never listed is named from the notice, and a missing exit code is still a crash.
    await act(async () => listeners.get("launcher://game-exit")?.({
      gameId: "unlisted-game", pid: 62, code: null, requestedStop: false,
      notice: { ...notice, params: { ...notice.params, persisted: false } },
    }));
    expect(current.notice).toMatchObject({
      kind: "error", code: "game.crashed",
      params: { name: "合成测试世界", instanceId: "fixture-world", code: null, patchedLwjgl: { persisted: false } },
    });
  });

  it("only marks a clean exit of the last Aurora game for the home lights", async () => {
    await render();
    const game = { gameId: "aurora", instanceId: "fixture-world", pid: 61, versionId: "1.21.1" };
    const emit = (name: string, data: unknown) => act(() => { listeners.get("launcher://" + name)?.(data); });
    const other = { ...game, pid: 62, gameId: "second" };
    emit("games", [game, other]);
    emit("game-exit", { ...other, code: 0 });
    expect(current.lastCleanExit).toBeUndefined();
    // The game list may empty before the exit code arrives.
    emit("games", []);
    expect(current.lastCleanExit).toBeUndefined();
    emit("game-exit", { ...game, code: 0, requestedStop: false });
    expect(current.lastCleanExit).toEqual({ gameId: game.gameId, instanceId: game.instanceId });
    const clean = current.lastCleanExit;
    for (const [index, fields] of [
      { code: 1 }, { code: null }, { code: 0, requestedStop: true },
      { code: 0, notice: { code: "patchedLwjglLoadFailed", params: { instanceId: game.instanceId } } },
    ].entries()) {
      const next = { ...game, gameId: "failed-" + index };
      emit("games", [next]);
      emit("game-exit", { ...next, ...fields });
      expect(current.lastCleanExit).toBe(clean);
    }
    emit("game-exit", { ...game, code: 0 });
    expect(current.lastCleanExit).toBe(clean);
  });

  it("unsubscribes all native events on unmount", async () => {
    await render();
    expect(listeners.size).toBeGreaterThan(0);
    await act(async () => root.unmount());
    await flush();
    expect(listeners.size).toBe(0);
    root = createRoot(container);
  });

  it("emits named launch, requested-stop exit, and unexpected crash notice params and kinds", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_launch_task") return "launch-task-notice";
      if (name === "launch_game") return { gameId: "notice-game", pid: 77, startedAt: "2026-10-26T00:00:00Z" };
      if (name === "stop_game") return { status: "stopped" };
      return normal(name, args);
    });
    await render();
    await act(async () => current.launch());
    expect(current.lastLaunchedGameId).toBe("notice-game");
    expect(current.notice).toMatchObject({ kind: "success", code: "game.launchedNamed", params: { gameId: "notice-game", name: "合成测试世界" } });

    act(() => listeners.get("launcher://game-exit")?.({ gameId: "notice-game", pid: 77, code: 0 }));
    expect(current.lastLaunchedGameId).toBeUndefined();
    expect(current.notice).toMatchObject({ kind: "info", code: "game.exitedNamed", params: { name: "合成测试世界", code: 0, requestedStop: false } });

    act(() => listeners.get("launcher://games")?.([{ gameId: "crash-game", pid: 88, versionId: "1.21.1", instanceId: "fixture-world", gameDirectory: "C:\\SyntheticFixture\\world" }]));
    act(() => listeners.get("launcher://game-exit")?.({ gameId: "crash-game", pid: 88, code: 1 }));
    expect(current.notice).toMatchObject({ kind: "error", code: "game.crashed", params: { name: "合成测试世界", code: 1, requestedStop: false } });

    act(() => listeners.get("launcher://games")?.([{ gameId: "stop-game", pid: 99, versionId: "1.21.1", instanceId: "fixture-world", gameDirectory: "C:\\SyntheticFixture\\world" }]));
    await act(async () => current.stop());
    act(() => listeners.get("launcher://game-exit")?.({ gameId: "stop-game", pid: 99, code: 1 }));
    expect(current.notice).toMatchObject({ kind: "info", code: "game.exitedNamed", params: { name: "合成测试世界", code: 1, requestedStop: true } });
  });

  it("names the crashed game's own instance and reads the playtime its exit saved", async () => {
    await render();
    const game = { gameId: "elsewhere-game", pid: 88, versionId: "Pack", instanceId: "elsewhere", gameDirectory: "D:\\Games\\Packs\\versions\\Pack" };
    act(() => listeners.get("launcher://games")?.([game]));
    bootstrap = { ...bootstrap, instances: [{ ...bootstrap.instances[0], totalPlayTime: 3600 }] };
    await act(async () => listeners.get("launcher://game-exit")?.({ gameId: game.gameId, pid: game.pid, code: 1 }));
    await flush();
    expect(current.notice).toMatchObject({ code: "game.crashed", params: { instanceId: "elsewhere", gameDirectory: game.gameDirectory } });
    expect(current.data.instances[0].totalPlayTime).toBe(3600);
  });

  describe("automatic graphics restart", () => {
    const game = { gameId: "game-1", pid: 1, versionId: "1.21.1", instanceId: "fixture-world", gameDirectory: "C:\\SyntheticFixture\\world" };
    const race = { code: -1073741819, hint: "graphicsLibraryRace" };
    const launches = () => commandMock.mock.calls.filter(([name]) => name === "launch_game").map(([, args]) => args);
    const exit = (id = 1, ending: object = race) => act(async () => {
      listeners.get("launcher://game-exit")?.({ gameId: `game-${id}`, pid: id, ...ending });
    });

    beforeEach(async () => {
      bootstrap.instances.push(instanceFixture("other", "1.21.1"));
      const normal = commandMock.getMockImplementation()!;
      let tasks = 0, starts = 0;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "reserve_launch_task") return `task-${++tasks}`;
        if (name === "launch_game") return { gameId: `game-${++starts}`, pid: starts };
        if (name === "stop_game") return { status: "stopped" };
        return normal(name, args);
      });
      await render();
    });

    it("reuses the original account and server exactly once, then shows the existing crash notice", async () => {
      await act(async () => current.launchMultiplayer("fixture-world", "play.example.invalid:25566"));
      bootstrap.accounts[0].isSelected = false;
      bootstrap.accounts.push({ ...bootstrap.accounts[0], id: "another-account", isSelected: true });
      await act(async () => current.reload());
      act(() => listeners.get("launcher://games")?.([game]));
      act(() => listeners.get("launcher://games")?.([]));
      await exit();
      const target = { instanceId: "fixture-world", versionId: "1.21.1", accountId: "fixture-classic", serverAddress: "play.example.invalid:25566" };
      expect(launches()).toEqual([{ ...target, taskId: "task-1" }, { ...target, taskId: "task-2", graphicsRetry: true }]);
      expect(current.notice?.code).not.toBe("game.crashed");
      await exit(); // late duplicate for the first process
      expect(current.notice?.code).not.toBe("game.crashed");
      await exit(2);
      expect(launches()).toHaveLength(2);
      expect(current.notice).toMatchObject({ code: "game.crashed", params: { ...race, instanceId: "fixture-world" } });
      await act(async () => current.launch());
      await exit(3);
      expect(launches()).toHaveLength(4);
    });

    it("shows the restart status before dispatch and reports a different second crash normally", async () => {
      await act(async () => current.launch());
      const normal = commandMock.getMockImplementation()!;
      let release!: (id: string) => void;
      commandMock.mockImplementation((name, args) => name === "reserve_launch_task"
        ? new Promise(resolve => { release = resolve; }) : normal(name, args));
      await exit();
      expect(current.startingAgain).toBe(true);
      act(() => listeners.get("launcher://tasks")?.({
        revision: 2, tasks: [{ kind: "launch", id: "task-2", status: "queued" }],
      }));
      expect(current.notice?.code).not.toBe("game.crashed");
      await act(async () => release("task-2"));
      expect(current.startingAgain).toBe(false);
      await exit(2, { code: 1 });
      expect(current.notice).toMatchObject({ code: "game.crashed", params: { code: 1 } });
      expect(current.notice?.params).not.toHaveProperty("hint");
      expect(launches()).toHaveLength(2);
    });

    it("waits for the matching launch result if the hinted exit arrives first", async () => {
      const normal = commandMock.getMockImplementation()!;
      let started!: (value: unknown) => void;
      commandMock.mockImplementation((name, args) => name === "launch_game" && !args?.graphicsRetry
        ? new Promise(resolve => { started = resolve; }) : normal(name, args));
      await act(async () => { void current.launch(); });
      act(() => listeners.get("launcher://games")?.([game]));
      await exit();
      expect(current.notice?.code).not.toBe("game.crashed");
      await act(async () => started(game));
      expect(launches()).toHaveLength(2);
    });

    it.each(["native stop", "local stop", "stop pending", "switch", "switch back", "version", "closed",
      "unmounted", "other game", "other preparation", "other task", "superseded", "settings changed", "no hint"])("does not restart after %s", async reason => {
      await act(async () => current.launch());
      act(() => listeners.get("launcher://games")?.([game]));
      const onExit = listeners.get("launcher://game-exit")!;
      if (reason === "local stop") await act(async () => current.stop());
      if (reason === "stop pending" || reason === "other preparation") {
        const hold = reason === "stop pending" ? "stop_game" : "reserve_launch_task";
        const normal = commandMock.getMockImplementation()!;
        commandMock.mockImplementation((name, args) => name === hold ? new Promise(() => {}) : normal(name, args));
        await act(async () => { void (reason === "stop pending" ? current.stop() : current.launch("other")); });
      }
      if (reason === "switch" || reason === "switch back") act(() => current.selectInstance("other"));
      if (reason === "switch back") act(() => current.selectInstance("fixture-world"));
      if (reason === "version") act(() => current.selectVersion("1.21.1"));
      if (reason === "closed") act(() => { window.dispatchEvent(new Event("pagehide")); });
      if (reason === "unmounted") await act(async () => root.render(null));
      if (reason === "other game") act(() => listeners.get("launcher://games")?.([{ ...game, gameId: "external", instanceId: "other" }]));
      // A modpack install started from Discover while the game loads.
      if (reason === "other task") act(() => listeners.get("launcher://tasks")?.({
        revision: 2, tasks: [{ kind: "modpack", id: "pack-install", status: "running", createdAt: new Date().toISOString() }],
      }));
      if (reason === "superseded") await act(async () => current.launch("other"));
      if (reason === "settings changed") {
        bootstrap.instances[0] = { ...bootstrap.instances[0], jvmArguments: "-Dupdated=true" };
        await act(async () => current.reload());
      }
      const before = commandMock.mock.calls.filter(([name]) => name === "reserve_launch_task").length;
      await act(async () => onExit({ gameId: game.gameId, pid: game.pid, code: race.code,
        hint: reason === "no hint" ? undefined : race.hint, requestedStop: reason === "native stop" }));
      expect(commandMock.mock.calls.filter(([name]) => name === "reserve_launch_task")).toHaveLength(before);
      expect(launches()).toHaveLength(reason === "superseded" ? 2 : 1);
    });

    it("ignores later exits while another launch is preparing outside the controller", async () => {
      await act(async () => current.launch());
      act(() => listeners.get("launcher://tasks")?.({ revision: 2, tasks: [{ kind: "launch", id: "outside", status: "queued" }] }));
      await exit();
      expect(launches()).toHaveLength(1);
    });

    it.each(["close", "switch", "another game", "another reservation", "another task", "new settings", "patched LWJGL change"])("releases an automatic reservation on %s before dispatch", async reason => {
      await act(async () => current.launch());
      let release!: (id: string) => void;
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation((name, args) => name === "reserve_launch_task"
        ? new Promise(resolve => { release = resolve; }) : normal(name, args));
      await exit();
      expect(current.preparing).toBe(true);
      act(() => {
        if (reason === "close") window.dispatchEvent(new Event("pagehide"));
        else if (reason === "switch") current.selectInstance("other");
        else if (reason === "another game") listeners.get("launcher://games")?.([{ ...game, gameId: "external", instanceId: "other" }]);
        else if (reason === "another reservation") listeners.get("launcher://tasks")?.({
          revision: 3, tasks: [{ kind: "launch", id: "outside", status: "queued" }],
        });
        else if (reason === "another task") listeners.get("launcher://tasks")?.({
          revision: 3, tasks: [{ kind: "backup", id: "backup", status: "queued", createdAt: new Date().toISOString() }],
        });
      });
      if (reason === "new settings") {
        bootstrap.instances[0] = { ...bootstrap.instances[0], jvmArguments: "-Dupdated=true" };
        await act(async () => current.reload());
      }
      if (reason === "patched LWJGL change") {
        await act(async () => {
          await current.saveConfig({ ...current.config, usePatchedLwjgl: !current.config.usePatchedLwjgl });
        });
      }
      await act(async () => release("task-2"));
      expect(commandMock).toHaveBeenCalledWith("cancel_download_task", { taskId: "task-2" });
      expect(launches()).toHaveLength(1);
      // The crash really happened: it keeps its notice, with Start again and the hint.
      expect(current.preparing).toBe(false);
      expect(current.notice).toMatchObject({ code: "game.crashed", kind: "error", params: { ...race, instanceId: "fixture-world" } });
    });

    it("reports the crash when a restart is called off after it was dispatched", async () => {
      await act(async () => current.launch());
      const normal = commandMock.getMockImplementation()!;
      let refuse!: (error: LauncherError) => void;
      commandMock.mockImplementation((name, args) => name === "launch_game"
        ? new Promise((_resolve, reject) => { refuse = reject; }) : normal(name, args));
      await exit();
      expect(launches()).toHaveLength(2);
      act(() => listeners.get("launcher://games")?.([{ ...game, gameId: "external", instanceId: "other" }]));
      await flush();
      expect(commandMock).toHaveBeenCalledWith("cancel_download_task", { taskId: "task-2" });
      await act(async () => refuse(new LauncherError("download.cancelled")));
      expect(current.preparing).toBe(false);
      expect(current.notice).toMatchObject({ code: "game.crashed", params: { ...race, instanceId: "fixture-world" } });
    });

    it("shows the crash a restart followed when the player cancels the restart", async () => {
      await act(async () => current.launch());
      let release!: (id: string) => void;
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation((name, args) => name === "reserve_launch_task"
        ? new Promise(resolve => { release = resolve; }) : normal(name, args));
      await exit();
      expect(current.startingAgain).toBe(true);
      await act(async () => { void current.cancelPreparation(); });
      // Switching away afterwards changes nothing: the Cancel already called the restart off.
      act(() => current.selectInstance("other"));
      await act(async () => release("task-2"));
      expect(commandMock).toHaveBeenCalledWith("cancel_download_task", { taskId: "task-2" });
      expect(launches()).toHaveLength(1);
      expect(current.preparing).toBe(false);
      // The player saw "Starting the game again"; the notice now says why, with Start again and the log.
      expect(current.notice).toMatchObject({ code: "game.crashed", kind: "error", params: { ...race, instanceId: "fixture-world" } });
    });

    it("shows the crash once when the player cancels a restart that was already dispatched", async () => {
      await act(async () => current.launch());
      const normal = commandMock.getMockImplementation()!;
      let refuse!: (error: LauncherError) => void;
      commandMock.mockImplementation((name, args) => name === "launch_game"
        ? new Promise((_resolve, reject) => { refuse = reject; }) : normal(name, args));
      await exit();
      expect(launches()).toHaveLength(2);
      await act(async () => { void current.cancelPreparation(); });
      await flush();
      expect(commandMock).toHaveBeenCalledWith("cancel_download_task", { taskId: "task-2" });
      expect(current.notice?.code).not.toBe("preparation.cancelRequested");
      await act(async () => refuse(new LauncherError("download.cancelled")));
      expect(current.preparing).toBe(false);
      expect(current.notice).toMatchObject({ code: "game.crashed", params: { ...race, instanceId: "fixture-world" } });
    });

    it("keeps the player's own Cancel of a first start a cancellation", async () => {
      let release!: (id: string) => void;
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation((name, args) => name === "reserve_launch_task"
        ? new Promise(resolve => { release = resolve; }) : normal(name, args));
      await act(async () => { void current.launch(); });
      await act(async () => { void current.cancelPreparation(); });
      await act(async () => release("task-1"));
      expect(launches()).toHaveLength(0);
      expect(current.notice?.code).toBe("preparation.cancelRequested");
    });

    it("restarts beside a game and a task that were there before the request", async () => {
      const earlier = { ...game, gameId: "earlier", instanceId: "other" };
      const paused = { kind: "install", id: "paused-install", status: "paused", createdAt: "2020-01-01T00:00:00Z" };
      act(() => listeners.get("launcher://games")?.([earlier]));
      act(() => listeners.get("launcher://tasks")?.({ revision: 1, tasks: [paused] }));
      await act(async () => current.launch());
      act(() => listeners.get("launcher://games")?.([earlier, game]));
      act(() => listeners.get("launcher://tasks")?.({ revision: 2, tasks: [paused] }));
      let release!: (id: string) => void;
      const normal = commandMock.getMockImplementation()!;
      commandMock.mockImplementation((name, args) => name === "reserve_launch_task"
        ? new Promise(resolve => { release = resolve; }) : normal(name, args));
      await exit();
      expect(current.startingAgain).toBe(true);
      act(() => listeners.get("launcher://games")?.([earlier]));
      act(() => listeners.get("launcher://tasks")?.({
        revision: 3, tasks: [paused, { kind: "launch", id: "task-2", status: "queued", createdAt: new Date().toISOString() }],
      }));
      await act(async () => release("task-2"));
      expect(launches()).toEqual([
        expect.objectContaining({ taskId: "task-1" }),
        expect.objectContaining({ taskId: "task-2", graphicsRetry: true }),
      ]);
      expect(current.notice?.code).not.toBe("game.crashed");
    });
  });

  it("passes a known exit hint to the crash notice and drops an unknown one", async () => {
    await render();
    const game = { gameId: "race-game", pid: 77, versionId: "Pack", instanceId: "elsewhere", gameDirectory: "D:\\Games\\Packs\\versions\\Pack" };
    act(() => listeners.get("launcher://games")?.([game]));
    await act(async () => listeners.get("launcher://game-exit")?.({ gameId: game.gameId, pid: game.pid, code: -1073741819, hint: "graphicsLibraryRace" }));
    expect(current.notice).toMatchObject({ code: "game.crashed", params: { code: -1073741819, hint: "graphicsLibraryRace" } });
    act(() => listeners.get("launcher://games")?.([{ ...game, gameId: "odd-game" }]));
    await act(async () => listeners.get("launcher://game-exit")?.({ gameId: "odd-game", pid: game.pid, code: 1, hint: "<b>made up</b>" }));
    expect(current.notice?.params).not.toHaveProperty("hint");
  });

  it("keeps a started game a success when the read after it fails", async () => {
    const normal = commandMock.getMockImplementation()!;
    let started = false;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "launch_game") { started = true; return { gameId: "started", pid: 5, startedAt: "2026-10-26T00:00:00Z" }; }
      if (name === "bootstrap" && started) throw new LauncherError("internal.unexpected", {}, "unreadable");
      return normal(name, args);
    });
    await render();
    await act(async () => expect(current.launch()).resolves.toBeUndefined());
    expect(current.notice).toMatchObject({ kind: "warning", code: "refresh.failed" });
    commandMock.mockImplementation(normal);
    await act(async () => expect(await current.refresh()).toBe(true));
  });

  it("keeps the exit notice of a game that ended before its launch reported back", async () => {
    let started!: (value: unknown) => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name === "launch_game"
      ? new Promise((resolve) => { started = resolve; })
      : dispatch(name, args));
    await render();
    const game = { gameId: "brief-game", pid: 91, instanceId: "fixture-world", versionId: "1.21.1", startedAt: "2026-12-13T12:00:00Z" } as RunningGame;
    let launching!: Promise<void>;
    await act(async () => { launching = current.launch(); });
    act(() => listeners.get("launcher://games")?.([game]));
    await act(async () => listeners.get("launcher://game-exit")?.({ gameId: game.gameId, pid: game.pid, code: 1 }));
    expect(current.notice).toMatchObject({ kind: "error", code: "game.crashed" });

    await act(async () => { started({ gameId: game.gameId, pid: game.pid, versionId: game.versionId }); await launching; });
    expect(current.notice).toMatchObject({ kind: "error", code: "game.crashed" });
    // A list that was read before the exit arrives late and must not bring the game back.
    act(() => listeners.get("launcher://games")?.([game]));
    expect(current.running).toEqual([]);
  });

  it("names the game being prepared when a second launch is asked for, and keeps its instance", async () => {
    bootstrap.instances.push(instanceFixture("second", "1.21.1"));
    const normal = commandMock.getMockImplementation()!;
    let finish!: (value: unknown) => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "launch_game") return new Promise(resolve => { finish = resolve; });
      return normal(name, args);
    });
    await render();
    let first!: Promise<void>;
    await act(async () => { first = current.launch("fixture-world"); });
    expect(current.preparingInstanceId).toBe("fixture-world");
    await act(async () => current.launch("second"));
    expect(current.preparingInstanceId).toBe("fixture-world");
    expect(current.notice).toMatchObject({ kind: "info", code: "preparation.inProgress", params: { name: "合成测试世界" } });
    await act(async () => { finish({ gameId: "g", pid: 6, startedAt: "2026-10-26T00:00:00Z" }); await first; });
    expect(current.preparingInstanceId).toBeUndefined();
    expect(commandMock.mock.calls.filter(([name]) => name === "launch_game")).toHaveLength(1);
  });

  it("notices a selection made during long work, whatever was selected", async () => {
    await render();
    const kept = current.watchSelection();
    expect(kept()).toBe(true);
    act(() => current.selectInstance("fixture-world"));
    expect(kept()).toBe(false);
  });

  it("honours native requested-stop exits even when the controller hasn't received a stop result", async () => {
    await render();
    const game = { gameId: "native-stop", pid: 100, versionId: "1.21.1", instanceId: "fixture-world", gameDirectory: "C:\\SyntheticFixture\\world" };
    act(() => listeners.get("launcher://games")?.([game]));
    act(() => listeners.get("launcher://game-exit")?.({ gameId: game.gameId, pid: game.pid, code: 1, requestedStop: true }));
    expect(current.notice).toMatchObject({ kind: "info", code: "game.exitedNamed", params: { code: 1, requestedStop: true } });
    expect(commandMock).not.toHaveBeenCalledWith("stop_game", expect.anything());
  });
});
