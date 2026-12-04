// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act, useEffect, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaults, type Bootstrap, type SystemAppearance } from "../lib/launcher";
import { resetWindowRevealForTest } from "../lib/window";
import type { DownloadTask } from "../features/downloads/useDownloadTasks";

const mocks = vi.hoisted(() => ({
  show: vi.fn(async () => {}),
  setFocus: vi.fn(async () => {}),
  command: vi.fn(),
  events: vi.fn(async (_name: string, _receive: (payload: unknown) => void) => () => {}),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    show: mocks.show,
    setFocus: mocks.setFocus,
    isMinimized: vi.fn(async () => false),
    isMaximized: vi.fn(async () => false),
    onFocusChanged: vi.fn(async () => () => {}),
    onResized: vi.fn(async () => () => {}),
  }),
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

vi.mock("../components/WorldScene", () => ({
  WorldScene: () => <div className="world-scene" data-testid="world-scene" />,
}));

vi.mock("../visual/character/CharacterCanvas", () => ({
  CharacterCanvas: () => <div data-testid="character-canvas" />,
}));

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  resetWindowRevealForTest();
  mocks.show.mockClear();
  mocks.setFocus.mockClear();
  mocks.command.mockReset();
  mocks.events.mockClear();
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
  container.remove();
  delete document.documentElement.dataset.theme;
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => { resolve = res; });
  return { promise, resolve };
}

function bootstrapPayload(): Bootstrap {
  return {
    config: { ...defaults, theme: "system", language: "system", effects: "full", worldMaterial: "lattice", tourCompleted: true },
    accounts: [],
    instances: [{
      id: "i1", name: "26.3", versionId: "26.3", gameDirectory: "C:\\Synthetic", createdAt: "2026-01-01T00:00:00Z",
      category: "", notes: "", totalPlayTime: 0, loader: "vanilla", loaderVersion: "",
    }],
    installedVersions: [{ id: "26.3", type: "release", installed: true, launchable: true, javaMajor: 25 }],
    capabilities: {},
  };
}

describe("first paint gating and window reveal", () => {
  it("renders no nav text before appearance resolves and reveals once after bootstrap + appearance", async () => {
    const sys = deferred<SystemAppearance>();
    const boot = deferred<Bootstrap>();
    mocks.command.mockImplementation((name: string) => {
      if (name === "get_system_appearance") return sys.promise;
      if (name === "bootstrap") return boot.promise;
      if (name.includes("manifest")) return Promise.resolve({ latestRelease: "26.3", latestSnapshot: "26.3", versions: [] });
      if (name === "list_running_games") return Promise.resolve([]);
      return Promise.resolve(null);
    });

    const { App } = await import("./App");
    await act(async () => { root.render(<App />); });

    expect(container.querySelector(".vx-floating-nav")).toBeNull();
    expect(container.querySelector("main")).toBeNull();
    expect(container.querySelector(".vx-skip-link")).toBeNull();
    expect(container.querySelector(".vx-app-body")?.textContent?.trim()).toBe("");
    expect(mocks.show).not.toHaveBeenCalled();

    await act(async () => { boot.resolve(bootstrapPayload()); });
    expect(container.querySelector(".vx-floating-nav")).toBeNull();
    expect(mocks.show).not.toHaveBeenCalled();

    await act(async () => {
      sys.resolve({ accentColor: "#e66699", animationsEnabled: true, advancedEffectsEnabled: true, locale: "zh-CN" });
    });
    expect(container.querySelector(".vx-floating-nav")).not.toBeNull();
    expect(container.textContent).toContain("开始");
    expect(container.textContent).not.toContain("Players");
    expect(mocks.show).toHaveBeenCalledTimes(1);
    expect(mocks.setFocus).toHaveBeenCalledTimes(1);
  });

  it("reveals via the 1500 ms frontend fallback if appearance never resolves", async () => {
    const never = new Promise<SystemAppearance>(() => {});
    mocks.command.mockImplementation((name: string) => {
      if (name === "get_system_appearance") return never;
      if (name === "bootstrap") return Promise.resolve(bootstrapPayload());
      if (name.includes("manifest")) return Promise.resolve({ latestRelease: "26.3", latestSnapshot: "26.3", versions: [] });
      if (name === "list_running_games") return Promise.resolve([]);
      return Promise.resolve(null);
    });

    const { App } = await import("./App");
    await act(async () => { root.render(<App />); });
    expect(mocks.show).not.toHaveBeenCalled();

    await act(async () => { vi.advanceTimersByTime(1500); });
    expect(mocks.show).toHaveBeenCalledTimes(1);
    expect(mocks.setFocus).toHaveBeenCalledTimes(1);
  });

  it("applies root theme attributes in useLayoutEffect before any passive effect", async () => {
    const { AppearanceProvider } = await import("./AppearanceProvider");
    const observed: { inLayout?: string; inEffect?: string } = {};
    function Probe() {
      useLayoutEffect(() => { observed.inLayout = document.documentElement.dataset.theme; }, []);
      useEffect(() => { observed.inEffect = document.documentElement.dataset.theme; }, []);
      return null;
    }
    await act(async () => {
      root.render(
        <AppearanceProvider config={{ ...defaults, theme: "light" }}>
          <Probe />
        </AppearanceProvider>,
      );
    });
    expect(observed.inEffect).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
  });
});

it("sweeps the window rim only when the last active download completes successfully", async () => {
  const bootstrap = bootstrapPayload();
  bootstrap.config.effects = "lite";
  mocks.command.mockImplementation(async (name: string) => {
    if (name === "get_system_appearance") {
      return { accentColor: "#e66699", animationsEnabled: true, advancedEffectsEnabled: true, locale: "en-US" };
    }
    if (name === "bootstrap") return bootstrap;
    if (name === "list_download_tasks") return { revision: 0, tasks: [] };
    if (name === "list_running_games") return [];
    if (name.includes("manifest")) return { latestRelease: "26.3", latestSnapshot: "26.3", versions: [] };
    return null;
  });
  const { App } = await import("./App");
  await act(async () => { root.render(<App />); });

  const receiveTasks = mocks.events.mock.calls.find(([name]) => name === "launcher://tasks")![1];
  const task = (id: string, status: string): DownloadTask => ({
    id, status, kind: "install", target: "26.3", label: "Fixture download", stage: "download",
    completed: 3, total: 5, bytesCompleted: 25, bytesTotal: 100, message: "",
    createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:01Z",
  });
  let revision = 0;
  const update = (tasks: DownloadTask[]) => act(async () => receiveTasks({ revision: ++revision, tasks }));
  const pulse = () => container.querySelector(".vx-window-rim__pulse");
  const previousSuccess = task("older", "completed");
  for (const status of ["cancelled", "failed"]) {
    await update([previousSuccess, task(status, "running")]);
    await update([previousSuccess, task(status, status)]);
    expect(pulse()).toBeNull();
  }
  await update([previousSuccess, task("success", "running")]);
  await update([previousSuccess, task("success", "completed")]);
  expect(pulse()).not.toBeNull();
});
