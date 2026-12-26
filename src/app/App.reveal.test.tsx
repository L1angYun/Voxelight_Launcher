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
  disposeWarmCharacterViewer: vi.fn(),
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
  Object.defineProperty(HTMLElement.prototype, "scrollTo", {
    configurable: true,
    writable: true,
    value: vi.fn(),
  });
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
    config: { ...defaults, theme: "system", language: "system", effects: "full", worldMaterial: "lattice", tourCompleted: true, tourVersion: "0.8" },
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
  // The first test pays the whole app's cold import (about 4.5 s alone), which
  // ran past the 5 s default while the gate compiled Rust beside it.
  }, 20_000);

  it("holds the first non-intro reveal for the MiSans faces, 300 ms at most (DL-01)", async () => {
    const load = vi.fn((_font: string) => new Promise<FontFace[]>(() => {}));
    Object.defineProperty(document, "fonts", {
      configurable: true,
      value: { load, check: () => false, ready: new Promise(() => {}), addEventListener: vi.fn(), removeEventListener: vi.fn() },
    });
    const bootstrap = bootstrapPayload();
    bootstrap.config.effects = "lite";
    mocks.command.mockImplementation(async (name: string) => {
      if (name === "get_system_appearance") {
        return { accentColor: "#e66699", animationsEnabled: true, advancedEffectsEnabled: true, locale: "en-US" };
      }
      if (name === "bootstrap") return bootstrap;
      if (name.includes("manifest")) return { latestRelease: "26.3", latestSnapshot: "26.3", versions: [] };
      if (name === "list_running_games") return [];
      return null;
    });
    try {
      const { App } = await import("./App");
      await act(async () => { root.render(<App />); });
      expect(load.mock.calls.map(([font]) => font)).toEqual(['400 14px MiSans, "MiSans Latin"', '600 14px MiSans, "MiSans Latin"']);
      expect(container.querySelector(".vx-floating-nav")).toBeNull();
      expect(container.querySelector("main")).toBeNull();
      expect(mocks.show).not.toHaveBeenCalled();

      await act(async () => { await vi.advanceTimersByTimeAsync(299); });
      expect(container.querySelector(".vx-floating-nav")).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(1); });
      expect(container.querySelector(".vx-floating-nav")).not.toBeNull();
      expect(container.querySelector("main")).not.toBeNull();
      expect(mocks.show).toHaveBeenCalledTimes(1);
    } finally {
      delete (document as { fonts?: unknown }).fonts;
    }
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

it("never renders a completion sweep when a download completes", async () => {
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
  await update([previousSuccess, task("success", "running")]);
  await update([previousSuccess, task("success", "completed")]);
  expect(container.querySelector(".vx-window-rim")).not.toBeNull();
  expect(pulse()).toBeNull();
});

describe("app navigation and download completion", () => {
  const makeTask = (id: string, status: string): DownloadTask => ({
    id, status, kind: "install", target: "26.3", label: "Fixture download", stage: "download",
    completed: 3, total: 5, bytesCompleted: 25, bytesTotal: 100, message: "",
    createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:01Z",
  });

  async function mountFullApp() {
    const bootstrap = bootstrapPayload();
    bootstrap.config.effects = "full";
    mocks.command.mockImplementation(async (name: string) => {
      if (name === "get_system_appearance") {
        return { accentColor: "#e66699", animationsEnabled: true, advancedEffectsEnabled: true, locale: "en-US" };
      }
      if (name === "bootstrap") return bootstrap;
      if (name === "list_download_tasks") return { revision: 0, tasks: [] };
      if (name === "list_running_games") return [];
      if (name.includes("manifest")) return { latestRelease: "26.3", latestSnapshot: "26.3", versions: [] };
      if (name === "list_installed_versions") return bootstrap.installedVersions;
      if (name === "list_instances") return bootstrap.instances;
      return null;
    });
    const { App } = await import("./App");
    await act(async () => { root.render(<App />); });
    const receiveTasks = mocks.events.mock.calls.find(([name]) => name === "launcher://tasks")![1];
    let revision = 0;
    const update = (tasks: DownloadTask[]) => act(async () => receiveTasks({ revision: ++revision, tasks }));
    return { update };
  }

  it.each(["Open Library", "Manage in Library"])("navigates from Game settings with %s", async (label) => {
    await mountFullApp();
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "5", code: "Digit5", ctrlKey: true, bubbles: true }));
    });
    const button = (text: string) => [...container.querySelectorAll<HTMLButtonElement>(".vx-settings-page button")]
      .find((item) => item.textContent?.trim() === text)!;
    await act(async () => button("Game").click());
    await act(async () => button(label).click());
    expect(container.querySelector('[data-page="library"]')?.getAttribute("aria-current")).toBe("page");
  }, 20_000);

  it("ignores failed or cancelled transitions and pulses WindowRim + Library badge on real completion", async () => {
    const { update } = await mountFullApp();
    const pulse = () => container.querySelector(".vx-window-rim__pulse");
    const libraryButton = () => container.querySelector<HTMLButtonElement>('[data-page="library"]')!;
    const libraryBadge = () => libraryButton().querySelector(".vx-floating-nav__count");

    // Start two tasks, then fail and cancel them — must NOT trigger ceremony.
    await update([makeTask("t-fail", "running"), makeTask("t-cancel", "queued")]);
    await update([makeTask("t-fail", "failed"), makeTask("t-cancel", "cancelled")]);
    expect(pulse()).toBeNull();
    expect(libraryBadge()).toBeNull();
    expect(libraryButton().dataset.arrivalPulse).toBeUndefined();

    // Off-page completion waits for the same arrival as the row flight.
    await update([makeTask("t-ok-1", "running")]);
    await update([makeTask("t-ok-1", "completed")]);
    await act(async () => { vi.advanceTimersByTime(379); });
    expect(pulse()).toBeNull();
    await act(async () => { vi.advanceTimersByTime(1); });
    expect(pulse()).not.toBeNull();
    expect(libraryBadge()?.textContent).toBe("1");
    expect(libraryButton().dataset.arrivalPulse).toBe("true");

    // Cooldown (< 800ms): still increments unseen badge count, without re-triggering pulse.
    const pulseElBefore = pulse();
    await act(async () => { vi.advanceTimersByTime(200); });
    await update([makeTask("t-ok-1", "completed"), makeTask("t-ok-2", "running")]);
    await update([makeTask("t-ok-1", "completed"), makeTask("t-ok-2", "completed")]);
    await act(async () => { vi.advanceTimersByTime(380); });
    expect(libraryBadge()?.textContent).toBe("2");
    expect(pulse()).toBe(pulseElBefore);

    // Navigating to Library clears unseen count.
    await act(async () => { libraryButton().click(); });
    await act(async () => { await Promise.resolve(); });
    expect(libraryBadge()).toBeNull();
  });

  it("a finished task that adds nothing to the library lights the rim, not the Library badge", async () => {
    const { update } = await mountFullApp();
    const libraryButton = () => container.querySelector<HTMLButtonElement>('[data-page="library"]')!;
    const of = (kind: string, status: DownloadTask["status"]) => ({ ...makeTask(`t-${kind}`, status), kind });
    for (const kind of ["launch", "server-start", "export"]) {
      await update([of(kind, "running")]);
      await update([of(kind, "completed")]);
      await act(async () => { vi.advanceTimersByTime(380); });
    }
    expect(container.querySelector(".vx-window-rim__pulse")).not.toBeNull();
    expect(libraryButton().querySelector(".vx-floating-nav__count")).toBeNull();
    expect(libraryButton().dataset.arrivalPulse).toBeUndefined();

    await update([of("modpack", "running")]);
    await update([of("modpack", "completed")]);
    await act(async () => { vi.advanceTimersByTime(380); });
    expect(libraryButton().querySelector(".vx-floating-nav__count")?.textContent).toBe("1");
  });

  it("lights the Library when the page changes while a finished download is on its way", async () => {
    const { update } = await mountFullApp();
    const libraryButton = () => container.querySelector<HTMLButtonElement>('[data-page="library"]')!;
    const goTo = (digit: string) => act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: digit, code: `Digit${digit}`, ctrlKey: true, bubbles: true }));
      await Promise.resolve();
      await Promise.resolve();
    });
    // The light lasts a moment; count each time it comes on.
    let lit = 0;
    const watch = new MutationObserver(() => {
      if (libraryButton().dataset.arrivalPulse === "true" && !lighting) lit += 1;
      lighting = libraryButton().dataset.arrivalPulse === "true";
    });
    let lighting = false;
    watch.observe(container, { subtree: true, attributes: true, attributeFilter: ["data-arrival-pulse"] });

    // From Home to Downloads: the top bar's flight stops on the way.
    await update([makeTask("t-away", "running")]);
    await update([makeTask("t-away", "completed")]);
    await act(async () => { vi.advanceTimersByTime(100); });
    await goTo("6");
    await act(async () => { vi.advanceTimersByTime(1000); });
    expect(lit).toBe(1);

    // From Downloads to Home: the page's own flight goes with the page.
    await update([makeTask("t-away", "completed"), makeTask("t-back", "running")]);
    await update([makeTask("t-away", "completed"), makeTask("t-back", "completed")]);
    await act(async () => { vi.advanceTimersByTime(100); });
    await goTo("1");
    await act(async () => { vi.advanceTimersByTime(1000); });
    watch.disconnect();
    expect(lit).toBe(2);
  });

  it("delays arrival pulse and WindowRim sweep by 380ms when on the Downloads page in Full mode", async () => {
    const { update } = await mountFullApp();
    const pulse = () => container.querySelector(".vx-window-rim__pulse");
    const libraryButton = () => container.querySelector<HTMLButtonElement>('[data-page="library"]')!;
    const libraryBadge = () => libraryButton().querySelector(".vx-floating-nav__count");

    await act(async () => {
      // L-02: the bar's downloads chip opens the task layer; Ctrl+6 is the page path.
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "6", code: "Digit6", ctrlKey: true, bubbles: true }));
      await Promise.resolve();
      await Promise.resolve();
    });
    await act(async () => { await Promise.resolve(); });

    await update([makeTask("t-dl", "running")]);
    await update([makeTask("t-dl", "completed")]);

    expect(pulse()).toBeNull();
    expect(libraryBadge()).toBeNull();
    expect(libraryButton().dataset.arrivalPulse).toBeUndefined();

    await act(async () => { vi.advanceTimersByTime(379); });
    expect(pulse()).toBeNull();
    expect(libraryBadge()).toBeNull();

    await act(async () => { vi.advanceTimersByTime(1); });
    expect(pulse()).not.toBeNull();
    expect(libraryBadge()?.textContent).toBe("1");
    expect(libraryButton().dataset.arrivalPulse).toBe("true");
  });
});
