// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaults, type Bootstrap, type Config, type Instance } from "../lib/launcher";

const mocks = vi.hoisted(() => ({
  command: vi.fn(),
  events: vi.fn(async (_name: string, _handler: (value: unknown) => void) => () => {}),
}));

const fixture = vi.hoisted(() => ({
  config: {} as Config,
  instances: [] as Instance[],
  versions: [] as { id: string; type: string; installed: boolean; launchable: boolean; javaMajor: number }[],
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

vi.mock("../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/launcher")>()),
  desktop: true,
  command: mocks.command,
  events: mocks.events,
}));

vi.mock("../lib/window", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/window")>()),
  getLauncherWindow: () => null,
  revealLauncherWindow: vi.fn(async () => true),
}));

vi.mock("../components/WorldScene", () => ({
  WorldScene: () => <div data-testid="world-scene" />,
}));

vi.mock("../app/HomeBackground", () => ({
  AppBackground: () => null,
}));

vi.mock("../visual/ambient/AmbientLayer", () => ({
  AmbientLayer: () => null,
  AmbientOverlay: () => null,
}));

vi.mock("../components/ui/WindowRim", () => ({
  WindowRim: () => null,
}));

vi.mock("../features/updates/LauncherUpdates", () => ({
  LauncherUpdateProvider: ({ children }: { children?: ReactNode }) => children,
  UpdateNoticeBridge: () => null,
}));

vi.mock("../app/useWindowQuiet", () => ({
  useWindowQuiet: () => "none",
}));

vi.mock("../design/useDaylightAmbient", () => ({
  useDaylightAmbient: () => ({ enabled: false, phase: "day" }),
}));

vi.mock("../design/useMotionTier", () => ({
  useMotionTier: () => ({ tier: "none", sceneStatic: true }),
}));

vi.mock("../features/home/HomePage", async () => {
  const { createElement } = await import("react");
  const { useLauncher } = await import("./controller/LauncherProvider");
  return {
    HomePage: () => {
      const { selectedInstance, launch } = useLauncher();
      return createElement(
        "div",
        null,
        createElement(
          "span",
          { "data-testid": "selected-instance" },
          selectedInstance?.id ?? "none",
        ),
        createElement(
          "button",
          { type: "button", "data-launch-primary": "", onClick: () => void launch() },
          "Launch fixture",
        ),
      );
    },
  };
});

vi.mock("../features/settings/SettingsPage", async () => {
  const { createElement, useState } = await import("react");
  const { useLauncher } = await import("./controller/LauncherProvider");
  const { useLeaveGuard } = await import("./leaveGuard");
  return {
    SettingsPage: () => {
      const { config, saveConfig, reload } = useLauncher();
      const [dirty, setDirty] = useState(false);
      useLeaveGuard(dirty, {
        save: async () => {
          const target = "D:\\NewGame";
          const gameFolders = config.gameFolders.map((folder) => ({
            ...folder,
            active: folder.path === target,
          }));
          await saveConfig(
            { ...config, gameFolders, gameDirectory: target },
            { preserveAppearance: true },
          );
          await reload();
          setDirty(false);
          return { ok: true };
        },
        discard: () => setDirty(false),
      });
      return createElement(
        "div",
        null,
        createElement("h1", null, "Settings fixture"),
        createElement(
          "button",
          { type: "button", onClick: () => setDirty(true) },
          "Change active folder",
        ),
      );
    },
  };
});

vi.mock("../features/library/LibraryPage", async () => {
  const { createElement, useRef } = await import("react");
  return {
    // Stands on an instance's full page until the list is asked for again.
    LibraryPage: ({ navResetTick }: { navResetTick: number }) => {
      const first = useRef(navResetTick);
      return navResetTick === first.current
        ? createElement("h1", null, "Instance page")
        : createElement("div", { className: "vx-library-folder" },
          createElement("button", { type: "button", role: "option", "aria-selected": true }, "Current folder"));
    },
  };
});
vi.mock("../features/discover/DiscoverPage", () => ({ DiscoverPage: () => null }));
vi.mock("../features/downloads/DownloadsPage", () => ({ DownloadsPage: () => <div data-testid="downloads" /> }));
vi.mock("../features/accounts/AccountsPage", () => ({ AccountsPage: () => null }));
vi.mock("../features/multiplayer/MultiplayerPage", () => ({ MultiplayerPage: () => null }));

let root: Root;
let container: HTMLDivElement;

function sameFolder(left: string, right: string): boolean {
  const normalize = (value: string) =>
    value.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
  return normalize(left) === normalize(right);
}

function bootstrapSnapshot(): Bootstrap {
  const instances = fixture.instances.filter(
    (instance) => !instance.gameFolder || sameFolder(instance.gameFolder, fixture.config.gameDirectory),
  );
  return {
    config: structuredClone(fixture.config),
    accounts: [],
    instances: structuredClone(instances),
    installedVersions: structuredClone(fixture.versions),
    capabilities: {},
  };
}

function installDialogPolyfill() {
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    writable: true,
    value(this: HTMLDialogElement) {
      this.open = true;
    },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    writable: true,
    value(this: HTMLDialogElement) {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
  });
}

async function flush() {
  await act(async () => {
    for (let index = 0; index < 8; index += 1) await Promise.resolve();
    await new Promise<void>((resolve) => window.setTimeout(() => resolve(), 0));
  });
}

async function waitFor(check: () => boolean, message: string, timeout = 2000) {
  const started = Date.now();
  while (!check()) {
    if (Date.now() - started > timeout) throw new Error(message);
    await flush();
  }
}

async function renderApp() {
  const { App } = await import("./App");
  await act(async () => {
    root.render(<App />);
  });
  await flush();
}

async function pressKey(key: string, init: KeyboardEventInit = {}) {
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  });
}

async function fill(input: HTMLInputElement, value: string) {
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setValue.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function buttonWithText(text: string, scope: ParentNode = document): HTMLButtonElement | undefined {
  return [...scope.querySelectorAll<HTMLButtonElement>("button")]
    .find((candidate) => candidate.textContent?.trim() === text);
}

function makeInstance(id: string, name: string, gameFolder: string): Instance {
  return {
    id,
    name,
    versionId: "1.21.1",
    gameDirectory: `${gameFolder}\\${id}`,
    createdAt: "2026-01-01T00:00:00Z",
    category: "",
    notes: "",
    totalPlayTime: 0,
    loader: "vanilla",
    loaderVersion: "",
    kind: "version",
    gameFolder,
    isolated: true,
    hidden: false,
  };
}

const originalScrollTo = HTMLElement.prototype.scrollTo;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  // jsdom has no element scrolling; App scrolls its main region on page changes.
  Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: vi.fn() });
  mocks.command.mockReset();
  mocks.events.mockReset();
  mocks.events.mockImplementation(async () => () => {});
  fixture.config = {
    ...defaults,
    language: "en-US",
    theme: "dark",
    effects: "full",
    worldMaterial: "solid",
    worldScene: "horizon",
    customBackground: null,
    tourCompleted: true,
    tourVersion: "0.8",
    gameDirectory: "C:\\OldGame",
    gameFolders: [
      { path: "C:\\OldGame", label: "Old game", active: true },
      { path: "D:\\NewGame", label: "New game", active: false },
    ],
  };
  fixture.instances = [
    makeInstance("old-instance", "Old folder instance", "C:\\OldGame"),
    makeInstance("new-instance", "New folder instance", "D:\\NewGame"),
  ];
  fixture.versions = [{ id: "1.21.1", type: "release", installed: true, launchable: true, javaMajor: 21 }];
  mocks.command.mockImplementation(async (name: string, args?: Record<string, unknown>) => {
    if (name === "get_system_appearance") {
      return {
        accentColor: "#0078d4",
        animationsEnabled: true,
        advancedEffectsEnabled: true,
        locale: "en-US",
      };
    }
    if (name === "bootstrap") return bootstrapSnapshot();
    if (name === "list_versions") return { latestRelease: "1.21.1", latestSnapshot: "", versions: [] };
    if (name === "list_running_games") return [];
    if (name === "list_download_tasks") return { revision: 0, tasks: [] };
    if (name === "get_assistant_status") return null;
    if (name === "get_launcher_background") return null;
    if (name === "save_config") {
      fixture.config = { ...fixture.config, ...(args?.config as Config) };
      return structuredClone(fixture.config);
    }
    if (name === "set_tour_completed") {
      fixture.config = { ...fixture.config, tourCompleted: args?.completed === true, tourVersion: args?.completed ? "0.8" : undefined };
      return structuredClone(fixture.config);
    }
    if (name === "set_active_game_folder") {
      const path = String(args?.path ?? "");
      fixture.config = {
        ...fixture.config,
        gameDirectory: path,
        gameFolders: fixture.config.gameFolders.map((folder) => ({
          ...folder,
          active: sameFolder(folder.path, path),
        })),
      };
      return structuredClone(fixture.config);
    }
    return null;
  });
  installDialogPolyfill();
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("prefers-color-scheme: light"),
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: originalScrollTo });
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.worldIntro;
});

describe("palette selection after a saved game-folder switch", () => {
  it("keeps the refreshed active-folder selection instead of restoring the old id", async () => {
    await renderApp();
    await waitFor(
      () => container.querySelector('[data-testid="selected-instance"]')?.textContent === "old-instance",
      "the initial active folder did not select its instance",
    );

    await pressKey("5", { ctrlKey: true });
    await waitFor(() => Boolean(container.textContent?.includes("Settings fixture")), "Settings did not open");
    await act(async () => {
      buttonWithText("Change active folder")!.click();
    });

    await pressKey("p", { ctrlKey: true });
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input");
    await waitFor(() => Boolean(input?.isConnected), "the palette did not open");
    await fill(input!, "Old folder instance");
    await act(async () => {
      input!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });

    // Saving the Settings draft switches the active folder and reloads.
    await waitFor(
      () => Boolean(buttonWithText("Save", document)),
      "the leave guard did not open",
    );
    await act(async () => {
      buttonWithText("Save", document)!.click();
    });

    await waitFor(
      () => container.querySelector('[data-testid="selected-instance"]')?.textContent === "new-instance",
      "the deferred callback restored the old instance id after the reload",
    );
    expect(container.textContent).not.toContain("Settings fixture");
    expect(fixture.config.gameDirectory).toBe("D:\\NewGame");
    // Six sequential waits through a full app render: the 5 s default runs out
    // when the gate builds Rust and TypeScript beside it.
  }, 15_000);
});

describe("instance selection while a launch is being prepared", () => {
  it("offers no other instance in the command palette", async () => {
    fixture.instances.push(makeInstance("other-instance", "Other instance", "C:\\OldGame"));
    const normal = mocks.command.getMockImplementation()!;
    mocks.command.mockImplementation(async (name: string, args?: Record<string, unknown>) => {
      if (name === "bootstrap") {
        return { ...bootstrapSnapshot(), accounts: [{ id: "a", username: "Aurora", uuid: "", type: "offline", isSelected: true }] };
      }
      if (name === "reserve_launch_task") return "launch-task";
      if (name === "launch_game") return new Promise(() => {});
      return normal(name, args);
    });
    await renderApp();
    const found = async () => {
      await pressKey("p", { ctrlKey: true });
      await waitFor(() => Boolean(document.querySelector(".vx-command-palette__input")), "the palette did not open");
      await fill(document.querySelector<HTMLInputElement>(".vx-command-palette__input")!, "Other instance");
      const offered = [...document.querySelectorAll('[role="option"]')].some((item) => item.textContent?.includes("Other instance"));
      await pressKey("p", { ctrlKey: true });
      return offered;
    };
    await waitFor(() => Boolean(container.querySelector("[data-launch-primary]")), "Home did not render");
    expect(await found()).toBe(true);
    await act(async () => container.querySelector<HTMLButtonElement>("[data-launch-primary]")!.click());
    await waitFor(() => mocks.command.mock.calls.some(([name]) => name === "launch_game"), "the launch did not start");
    expect(await found()).toBe(false);
  }, 15_000);
});

describe("Manage folders", () => {
  it("leaves an instance's full page and focuses the current folder", async () => {
    await renderApp();
    await pressKey("2", { ctrlKey: true });
    await waitFor(() => Boolean(container.textContent?.includes("Instance page")), "the Library did not open");
    // jsdom measures everything as zero, and a switcher whose button is off the screen closes.
    vi.spyOn(container.querySelector<HTMLElement>(".vx-topbar__instance")!, "getBoundingClientRect")
      .mockReturnValue(new DOMRect(400, 20, 200, 40));
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-topbar__instance")!.click());
    const manage = () => document.querySelector<HTMLButtonElement>('button[aria-label="Manage folders"]') ?? buttonWithText("Manage folders");
    await waitFor(() => Boolean(manage()), "the switcher did not open");
    await act(async () => manage()!.click());
    await waitFor(() => document.activeElement?.textContent === "Current folder", "the current folder did not get the focus");
    expect(container.textContent).not.toContain("Instance page");
  }, 15_000);
});

describe("scenic mode focus", () => {
  it("returns focus to the Home launch control when the saved opener is disconnected", async () => {
    await renderApp();
    await waitFor(
      () => Boolean(container.querySelector("[data-launch-primary]")),
      "Home did not render",
    );

    const opener = document.createElement("button");
    opener.type = "button";
    opener.textContent = "Recent card";
    document.body.append(opener);
    await act(async () => opener.focus());
    expect(document.activeElement).toBe(opener);

    await pressKey("p", { ctrlKey: true });
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input");
    await waitFor(() => Boolean(input?.isConnected), "the palette did not open");
    await fill(input!, "Scenic view");
    await act(async () => {
      input!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    await waitFor(
      () => Boolean(document.querySelector(".vx-scenic-overlay")),
      "scenic mode did not open",
    );

    // The instance list changed while scenic mode was open, removing the card.
    opener.remove();
    await pressKey("Escape");
    await waitFor(
      () => !document.querySelector(".vx-scenic-overlay"),
      "scenic mode did not close",
    );
    expect(document.activeElement).toBe(container.querySelector("[data-launch-primary]"));
  });
});

describe("Windows notifications", () => {
  const emit = (name: string, payload: unknown) => act(async () => {
    for (const [event, handle] of mocks.events.mock.calls) if (event === name) handle(payload);
  });
  const task = (id: string, status: string, kind = "install") => ({
    id, kind, status, target: "Aurora", label: "Aurora", completed: 0, total: 0,
  });
  const sent = () => mocks.command.mock.calls.filter(([name]) => name === "show_notification").map(([, args]) => args);

  it("combines the whole queue once, ignoring cancelled, hidden and launch tasks", async () => {
    fixture.config.language = "zh-CN";
    await renderApp();
    await emit("launcher://tasks", { revision: 1, tasks: [task("a", "completed"), task("b", "paused")] });
    expect(sent()).toEqual([]);
    const tasks = [task("a", "completed"), task("b", "failed"), task("c", "completed", "resource"),
      task("d", "cancelled"), task("e", "failed", "resource-check"), task("f", "completed", "default-skin"),
      task("g", "failed", "launch"), task("h", "running", "server-start")];
    await emit("launcher://tasks", { revision: 2, tasks });
    await emit("launcher://tasks", { revision: 3, tasks });
    expect(sent()).toEqual([{ id: "downloads", title: "下载完成", body: "2 项已完成，1 项失败" }]);
    await emit("launcher://tasks", { revision: 4, tasks: [task("i", "failed")] });
    expect(sent()[1]).toEqual({ id: "downloads", title: "下载失败", body: "Aurora" });
    await emit("launcher://tasks", { revision: 5, tasks: [task("j", "cancelled")] });
    expect(sent()).toHaveLength(2);
  });

  it("reports a partial Aurora batch on the desktop without blaming its first file", async () => {
    fixture.config.language = "zh-CN";
    await renderApp();
    await emit("launcher://tasks", { revision: 1, tasks: [
      { ...task("a", "failed", "resource-update"), target: "batch:3:1", displayTarget: "Aurora.jar" },
    ] });
    expect(sent()).toEqual([{ id: "downloads", title: "下载失败", body: "共 3 项，已更新 2 项" }]);
  });

  it("keeps paths and addresses out of single downloads", async () => {
    fixture.config.language = "zh-CN";
    await renderApp();
    await emit("launcher://tasks", { revision: 1, tasks: [{ ...task("a", "completed"), target: "C:\\Private\\Aurora" }] });
    await emit("launcher://tasks", { revision: 2, tasks: [{ ...task("b", "completed", "server-install"), displayTarget: "aurora.example:25565" }] });
    await emit("launcher://tasks", { revision: 3, tasks: [{ ...task("c", "completed", "resource-update"), target: "Aurora.jar" }] });
    expect(sent()).toEqual([
      { id: "downloads", title: "下载完成", body: "Aurora" },
      { id: "downloads", title: "下载完成", body: "点击查看" },
      { id: "downloads", title: "下载完成", body: "Aurora.jar" },
    ]);
  });

  it("only announces abnormal exits and keeps game paths private", async () => {
    fixture.config.language = "zh-CN";
    await renderApp();
    await emit("launcher://game-exit", { gameId: "Aurora-1", code: 0 });
    await emit("launcher://game-exit", { gameId: "Aurora-2", code: 1, requestedStop: true });
    expect(sent()).toEqual([]);
    await emit("launcher://game-exit", { gameId: "Aurora-3", code: 1 });
    expect(sent()).toEqual([{ id: "game", title: "游戏异常退出", body: "Minecraft" }]);
  });

  it("does not dispatch when disabled", async () => {
    fixture.config.notificationsEnabled = false;
    await renderApp();
    await emit("launcher://tasks", { revision: 1, tasks: [task("a", "completed")] });
    expect(sent()).toEqual([]);
  });

  it("opens Downloads and returns to Home on a game notification", async () => {
    await renderApp();
    await emit("launcher://notification", "downloads");
    await waitFor(() => Boolean(document.querySelector('[data-testid="downloads"]')), "Downloads did not open");
    await emit("launcher://notification", "game");
    await waitFor(() => Boolean(document.querySelector('[data-testid="selected-instance"]')), "Home did not open");
  });
});
