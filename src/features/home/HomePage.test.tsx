// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Bootstrap, type Config } from "../../lib/launcher";
import type { LauncherContextValue } from "../../app/controller/types";
import { HomePage } from "./HomePage";
import { ConfirmContext } from "../../components/ui/ConfirmDialog";
import { readFileSync } from "node:fs";
import { isolatedStylesheetCss } from "../../test/isolatedStylesheetCss";
import { MOTION } from "../../design/motion";

const homeStyles = isolatedStylesheetCss(readFileSync("src/features/home/home.css", "utf8"), ["features", "overrides"]);

const commandMock = vi.mocked(command);
let mockLauncher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;
let mockEffects: "lite" | "full" = "full";
let mockReducedMotion = false;
let mockHighContrast = false;
let mockReducedTransparency = false;
let mockCharacterState = "loading";
const overturePlay = vi.hoisted(() => vi.fn());
const resizeObservers: { callback: ResizeObserverCallback; observe: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }[] = [];
let style: HTMLStyleElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => mockLauncher,
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({
    effects: mockEffects,
    reducedMotion: mockReducedMotion,
    reducedTransparency: mockReducedTransparency,
    highContrast: mockHighContrast,
  }),
  useOptionalAppearance: () => ({
    effects: mockEffects,
    reducedMotion: mockReducedMotion,
    reducedTransparency: mockReducedTransparency,
    highContrast: mockHighContrast,
  }),
}));
vi.mock("../../visual/overture/OvertureProvider", () => ({
  useOverture: () => ({
    current: null,
    playing: false,
    reducedMotion: false,
    soundEnabled: false,
    play: overturePlay,
    dismiss: vi.fn(),
  }),
}));
vi.mock("../../components/WorldScene", () => ({
  WorldScene: () => createElement("div", { "data-testid": "world-scene" }),
}));
vi.mock("../../visual/character/CharacterCanvas", () => ({
  CharacterCanvas: ({ paused, deferMs, animation }: { paused: boolean; deferMs?: number; animation?: string }) => createElement("div", {
    "data-testid": "character-canvas", className: "vx-character-canvas", "data-paused": paused,
    "data-defer-ms": deferMs, "data-character-state": mockCharacterState, "data-animation": animation,
  }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className: `vx-glass-surface ${className ?? ""}` }, children),
}));
const defaultSkinMock = vi.hoisted(() => vi.fn());
vi.mock("../../lib/defaultSkin", () => ({
  useDefaultSkin: defaultSkinMock,
}));

function fixture(): LauncherContextValue {
  const config: Config = { ...defaults };
  const data: Bootstrap = {
    config,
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
  const selectedInstance = data.instances[0];
  const selectedVersion = data.installedVersions[0];
  return {
    bootstrapped: true,
    data,
    config,
    manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [] },
    activeAccount: data.accounts[0],
    accountAppearance: {
      profile: null,
      setProfile: vi.fn(),
      skinUrl: "skin.png",
      model: "classic",
      capeUrl: "cape.png",
      hasAccountSkin: true,
      loading: false,
      error: "",
      refresh: vi.fn(),
    },
    selectedInstance,
    selectedVersion,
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
  };
}

async function render(props: { returning?: boolean } = {}) {
  const i18n = createLauncherI18n("zh-CN", "zh-CN");
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n }, createElement(HomePage, props)));
  });
}

async function chooseHomeInstance(id: string) {
  const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="当前实例"]');
  expect(trigger).not.toBeNull();
  await act(async () => trigger!.click());
  const option = document.querySelector<HTMLElement>(`[role="option"][data-instance-id="${id}"]`);
  expect(option).not.toBeNull();
  await act(async () => option!.click());
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mockLauncher = fixture();
  mockEffects = "full";
  mockReducedMotion = false;
  mockHighContrast = false;
  mockReducedTransparency = false;
  mockCharacterState = "loading";
  resizeObservers.length = 0;
  vi.stubGlobal("ResizeObserver", class {
    observe = vi.fn();
    disconnect = vi.fn();
    constructor(public callback: ResizeObserverCallback) { resizeObservers.push(this); }
  });
  defaultSkinMock.mockReset();
  defaultSkinMock.mockReturnValue({
    skin: { id: "steve", name: "Steve", dataUrl: "steve.png", model: "classic" },
    loading: false,
    error: "",
    refresh: vi.fn(),
  });
  commandMock.mockReset();
  commandMock.mockResolvedValue(null);
  // jsdom cannot create a GPU/2D canvas. Keep the real progress fallback path.
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.getAttribute("role") === "combobox" ? new DOMRect(24, 600, 208, 48) : new DOMRect();
  });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    value: function () {
      this.open = true;
    },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    value: function () {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  style = document.createElement("style");
  style.textContent = homeStyles;
  document.head.append(style);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  style.remove();
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("HomePage", () => {
  it("skips character creation delay and reveal on the first home mount", async () => {
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-defer-ms")).toBe("0");
    expect(Number(getComputedStyle(container.querySelector(".vx-home__character-panel")!).opacity || 1)).toBe(1);
  });

  it("defers a returning character and reveals only its non-glass panel after ready", async () => {
    await render({ returning: true });
    const panel = container.querySelector<HTMLElement>(".vx-home__character-panel")!;
    const column = container.querySelector<HTMLElement>(".vx-home__char-col")!;
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-defer-ms")).toBe(String(MOTION.delay.characterMs));
    expect(Number(getComputedStyle(panel).opacity || 1)).toBe(0);
    expect(Number(getComputedStyle(column).opacity || 1)).toBe(1);
    mockCharacterState = "ready";
    await render({ returning: true });
    expect(Number(getComputedStyle(panel).opacity || 1)).toBe(1);
    expect(Number(getComputedStyle(container.querySelector(".vx-home__stage")!).opacity || 1)).toBe(1);
  });

  it("keeps transparent-mode character motion independent from the UI fade tier", async () => {
    mockReducedTransparency = true;
    await render({ returning: true });
    expect(container.querySelector('.vx-home')?.getAttribute("data-motion-tier")).toBe("fade");
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-paused")).toBe("false");
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-defer-ms")).toBe(String(MOTION.delay.characterMs));
  });

  it.each(["reduced motion", "high contrast"])("uses no character wait or reveal when %s takes priority on a return", async (preference) => {
    mockReducedMotion = preference === "reduced motion";
    mockHighContrast = preference === "high contrast";
    await render({ returning: true });
    expect(Number(getComputedStyle(container.querySelector(".vx-home__character-panel")!).opacity || 1)).toBe(1);
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-paused")).toBe("true");
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-defer-ms")).toBe("0");
  });

  it("publishes the mounted world anchor and republishes after home layout resizing", async () => {
    const anchors: Element[] = [];
    const listener = () => { const anchor = document.querySelector("[data-world-anchor]"); if (anchor) anchors.push(anchor); };
    window.addEventListener("vx:world-anchor", listener);
    try {
      await render();
      expect(anchors).toHaveLength(1);
      expect(anchors[0]).toBe(container.querySelector(".vx-home__feet"));
      const layout = container.querySelector(".vx-home__layout")!;
      const observer = resizeObservers.find((item) => item.observe.mock.calls.some(([target]) => target === layout));
      expect(observer).toBeDefined();
      await act(async () => observer!.callback([{ target: layout } as ResizeObserverEntry], {} as ResizeObserver));
      expect(anchors).toHaveLength(2);
      await act(async () => root.render(null));
      expect(observer!.disconnect).toHaveBeenCalledOnce();
      observer!.callback([{ target: layout } as ResizeObserverEntry], {} as ResizeObserver);
      expect(anchors).toHaveLength(2);
    } finally { window.removeEventListener("vx:world-anchor", listener); }
  });

  it("puts the instance heading before the character and reserves its own animation controls", async () => {
    await render();
    const heading = container.querySelector("h1");
    const character = container.querySelector(".vx-home__char-col")!;
    expect(heading?.textContent).toBe("合成测试世界");
    expect(Boolean(heading!.compareDocumentPosition(character) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(container.querySelector('.vx-home__animation-controls:not([role])')).not.toBeNull();
    expect(container.querySelector('[role="combobox"][aria-label="动画模式"]')).not.toBeNull();
    expect(container.querySelector(".vx-home__greeting-line")).toBeNull();
  });
  it("republishes the feet anchor when recent instances change the character row", async () => {
    const anchors: Element[] = [];
    const listener = () => { const anchor = document.querySelector("[data-world-anchor]"); if (anchor) anchors.push(anchor); };
    window.addEventListener("vx:world-anchor", listener);
    try {
      await render();
      mockLauncher.data.instances.push({ ...mockLauncher.data.instances[0], id: "second", name: "Second" });
      await render();
      expect(anchors).toHaveLength(2);
      expect(anchors[1]).toBe(container.querySelector(".vx-home__feet"));
    } finally { window.removeEventListener("vx:world-anchor", listener); }
  });
  it("offers one shared animation selector with three real pose choices", async () => {
    await render();
    const selector = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="动画模式"]')!;
    expect(selector).not.toBeNull();
    await act(async () => selector.click());
    const list = document.querySelector('[role="listbox"][aria-label="动画模式"]')!;
    expect([...list.querySelectorAll('[role="option"]')].map(option => option.getAttribute("data-value"))).toEqual(["idle", "walk", "run"]);
    await act(async () => list.querySelector<HTMLElement>('[data-value="run"]')!.click());
    expect(selector.textContent).toContain("奔跑");
    mockLauncher.preparing = true; await render();
    expect(selector.disabled).toBe(true); expect(selector.textContent).toContain("行走");
  });

  it("honors system reduced motion even when full effects are selected", async () => {
    mockReducedMotion = true;
    await render();
    expect(container.querySelector('.vx-home')?.getAttribute('data-motion')).toBe('reduced');
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute('data-paused')).toBe('true');
  });

  it("keeps the character static when high contrast takes priority over full effects", async () => {
    mockHighContrast = true;
    await render();
    expect(container.querySelector('.vx-home')?.getAttribute('data-motion')).toBe('reduced');
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute('data-paused')).toBe('true');
  });

  it("puts the real instance and launch action first", async () => {
    await render();
    expect(container.querySelector(".vx-home__console-name")?.textContent).toBe("合成测试世界");
    expect(container.querySelector('[data-testid="character-canvas"]')).not.toBeNull();
    const launch = container.querySelector<HTMLButtonElement>('[data-launch-primary]')!;
    expect(launch.textContent).toContain("启动游戏");
    expect(container.textContent).not.toContain("YOUR NEXT ADVENTURE");
    await act(async () => launch.click());
    expect(mockLauncher.launch).toHaveBeenCalledTimes(1);
  });

  it("surfaces deduced instance summary tokens and Java metadata while keeping the one-line picker", async () => {
    mockLauncher.data.instances[0].loader = "fabric";
    await render();
    const metadata = container.querySelector(".vx-home__meta")!;
    expect([...metadata.querySelectorAll("li")].map((item) => item.textContent)).toEqual(["1.21.1", "Fabric", "Java 21"]);
    expect(metadata.getAttribute("aria-label")).toContain("合成测试世界");
    const picker = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="当前实例"]')!;
    // The closed picker shows what will launch; "切换实例" is its tooltip.
    expect(picker.textContent).toContain("1.21.1 Fabric");
    expect(picker.title).toBe("切换实例");
    await act(async () => picker.click());
    const listbox = document.querySelector('[role="listbox"]')!;
    expect(listbox.textContent).toContain("合成测试世界");
    expect(listbox.textContent).toContain("1.21.1、Fabric");
  });

  it.each(["Escape", "outside", "selection", "trigger"])("hides the identity only while its picker is open and restores it after %s", async (dismissal) => {
    await render();
    const picker = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="当前实例"]')!;
    const identity = container.querySelector<HTMLElement>(".vx-home__identity")!;
    const console = container.querySelector<HTMLElement>(".vx-launch-console")!;
    expect(Number(getComputedStyle(identity).opacity || 1)).toBe(1);
    await act(async () => picker.click());
    expect(console.dataset.pickerOpen).toBe("true");
    expect(Number(getComputedStyle(identity).opacity)).toBe(0);
    await act(async () => {
      if (dismissal === "Escape") picker.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      else if (dismissal === "outside") document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      else if (dismissal === "selection") document.querySelector<HTMLElement>('[role="option"][data-instance-id="fixture-world"]')!.click();
      else picker.click();
    });
    // The outside click leaves the surface visible for its CSS exit.
    if (dismissal === "outside") {
      await vi.waitFor(() => expect(console.dataset.pickerOpen).toBe("false"));
    }
    expect(console.dataset.pickerOpen).toBe("false");
    expect(Number(getComputedStyle(identity).opacity || 1)).toBe(1);
  });

  it("restores the identity when an open instance picker unmounts into the empty state", async () => {
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="当前实例"]')!.click());
    expect(Number(getComputedStyle(container.querySelector(".vx-home__identity")!).opacity)).toBe(0);
    mockLauncher.data.instances = [];
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersion = undefined;
    mockLauncher.selectedVersionId = "";
    await render();
    expect(container.querySelector(".vx-launch-console")).toBeNull();
    expect(Number(getComputedStyle(container.querySelector(".vx-home__identity")!).opacity || 1)).toBe(1);
    expect(container.querySelector("h1")?.textContent).toBe("暂无实例");
  });

  it("keeps one progress live region and announces no more than five times for 100 updates in a stage", async () => {
    vi.useFakeTimers();
    await render();
    const region = container.querySelector<HTMLElement>("[data-launch-announcement]");
    expect(region).not.toBeNull(); expect(region?.getAttribute("role")).toBe("status");
    expect(region?.textContent).toBe("");
    mockLauncher.preparing = true;
    let previous = "", changes = 0;
    for (let completed = 1; completed <= 100; completed++) {
      mockLauncher.progress = { taskId: "launch-fixture", operation: "launch", stage: "assets", completed, total: 100,
        bytesCompleted: completed, bytesTotal: 100, message: "fixture", versionId: "1.21.1" };
      await render();
      expect(container.querySelector("[data-launch-announcement]")).toBe(region);
      if (region!.textContent !== previous) { changes++; previous = region!.textContent!; }
    }
    expect(changes).toBeGreaterThan(0); expect(changes).toBeLessThanOrEqual(5);
    expect(previous).toContain("100%");
    expect(container.querySelector('.vx-launch-console__status[aria-live]')).toBeNull();
    expect(region!.querySelector("button,[role='progressbar']")).toBeNull();
  }, 15000);

  it("shows a real preparation state and cancels it", async () => {
    vi.useFakeTimers();
    mockLauncher.preparing = true;
    mockLauncher.progress = {
      taskId: "launch-fixture", operation: "launch",
      stage: "assets",
      completed: 37,
      total: 100,
      bytesCompleted: 37,
      bytesTotal: 100,
      message: "fixture progress",
      versionId: "1.21.1",
    };
    await render();
    expect(container.textContent).toContain("37%");
    const cancel = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("取消准备"))!;
    expect(cancel.disabled).toBe(false);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(249));
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(1));
    expect(cancel.getAttribute("aria-disabled")).toBe("false");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).toHaveBeenCalledTimes(1);
  });

  it("rearms cancellation availability when another preparation starts before the old guard expires", async () => {
    vi.useFakeTimers();
    mockLauncher.preparing = true;
    await render();
    await act(async () => vi.advanceTimersByTime(100));
    mockLauncher.preparing = false; mockLauncher.busy = ""; await render();
    await act(async () => vi.advanceTimersByTime(50));
    mockLauncher.preparing = true; await render();
    const cancel = Array.from(container.querySelectorAll("button")).find(button => button.textContent?.includes("取消准备"))!;
    await act(async () => vi.advanceTimersByTime(100));
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(149));
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    await act(async () => vi.advanceTimersByTime(1));
    expect(cancel.getAttribute("aria-disabled")).toBe("false");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).toHaveBeenCalledOnce();
    await act(async () => root.render(null));
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each(["full", "lite", "reduced"] as const)("hands keyboard focus through launch states in %s mode and keeps the cancellation guard", async mode => {
    vi.useFakeTimers();
    mockEffects = mode === "lite" ? "lite" : "full";
    mockReducedMotion = mode === "reduced";
    await render();
    const currentAction = () => container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) button')!;
    const launch = currentAction(); launch.focus();
    // jsdom does not perform a native button's Enter default action; detail=0
    // delivers its keyboard activation click to the real handler.
    await act(async () => launch.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    expect(mockLauncher.launch).toHaveBeenCalledOnce();
    mockLauncher.preparing = true; await render();
    const cancel = currentAction();
    expect(cancel.textContent).toContain("取消准备");
    expect(document.activeElement).toBe(cancel);
    expect(cancel.disabled).toBe(false);
    await act(async () => cancel.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    await act(async () => vi.advanceTimersByTime(249));
    await act(async () => cancel.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();
    mockLauncher.preparing = false; mockLauncher.busy = ""; mockLauncher.gamePid = 42; await render();
    const stop = currentAction();
    expect(stop.textContent).toContain("停止");
    expect(document.activeElement).toBe(stop);
    await act(async () => stop.click());
    expect(mockLauncher.stop).toHaveBeenCalledOnce();
    mockLauncher.gamePid = undefined; await render();
    expect(currentAction().textContent).toContain("启动游戏");
    expect(document.activeElement).toBe(currentAction());
  });

  it("keeps the preparing action focused when the running event arrives before the launch call returns", async () => {
    vi.useFakeTimers();
    await render();
    const currentAction = () => container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) button')!;
    const launch = currentAction(); launch.focus();
    await act(async () => launch.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    mockLauncher.preparing = true;
    await render();
    const cancel = currentAction();
    expect(cancel.textContent).toContain("取消准备");
    expect(document.activeElement).toBe(cancel);

    // The backend may announce the game before the launch promise settles.
    // The in-flight preparation keeps the action (and the cancel guard), so a
    // second Enter still lands on the disabled cancel instead of Stop.
    mockLauncher.gamePid = 42; await render();
    expect(currentAction()).toBe(cancel);
    expect(document.activeElement).toBe(cancel);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    await act(async () => cancel.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(250));
    expect(cancel.getAttribute("aria-disabled")).toBe("false");

    mockLauncher.preparing = false; mockLauncher.busy = ""; await render();
    expect(currentAction()).not.toBe(cancel);
    expect(currentAction().textContent).toContain("停止");
    expect(document.activeElement).toBe(currentAction());
    mockLauncher.gamePid = undefined; await render();
    expect(currentAction().textContent).toContain("启动游戏");
    expect(document.activeElement).toBe(currentAction());
  });

  it("allows Stop during an unrelated instance installation while retaining keyboard focus", async () => {
    mockLauncher.gamePid = 42;
    mockLauncher.busy = "instance.install";
    await render();
    const stop = container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) [data-launch-action="running"]')!;
    stop.focus();
    expect(stop.disabled).toBe(false);
    expect(stop.getAttribute("aria-disabled")).toBe("false");
    await act(async () => stop.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    expect(mockLauncher.stop).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(stop);
  });

  it("allows only one pending Stop while an unrelated installation keeps the global busy label", async () => {
    mockLauncher.gamePid = 42;
    mockLauncher.busy = "instance.install";
    let finish!: () => void;
    vi.mocked(mockLauncher.stop).mockImplementation(() => new Promise<void>(resolve => { finish = resolve; }));
    await render();
    const stop = container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) [data-launch-action="running"]')!;
    stop.focus();
    await act(async () => { stop.click(); stop.click(); });
    expect(mockLauncher.stop).toHaveBeenCalledTimes(1);
    expect(stop.getAttribute("aria-disabled")).toBe("true");
    expect(stop.disabled).toBe(false);
    expect(document.activeElement).toBe(stop);
    expect(mockLauncher.busy).toBe("instance.install");
    await act(async () => finish());
    expect(stop.getAttribute("aria-disabled")).toBe("false");
    await act(async () => stop.click());
    expect(mockLauncher.stop).toHaveBeenCalledTimes(2);
    await act(async () => finish());
  });

  it("returns focus to launch after cancellation and retains focus on busy actions", async () => {
    vi.useFakeTimers();
    await render();
    const action = () => container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) button')!;
    action().focus();
    mockLauncher.busy = "config.save"; await render();
    expect(action().disabled).toBe(false);
    expect(action().getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(action());
    await act(async () => action().click());
    expect(mockLauncher.launch).not.toHaveBeenCalled();
    mockLauncher.preparing = true; await render();
    expect(document.activeElement).toBe(action());
    await act(async () => vi.advanceTimersByTime(250));
    await act(async () => action().click());
    expect(mockLauncher.cancelPreparation).toHaveBeenCalledOnce();
    mockLauncher.preparing = false; mockLauncher.busy = ""; await render();
    expect(document.activeElement).toBe(action());
    mockLauncher.gamePid = 42; await render();
    mockLauncher.busy = "game.stop"; await render();
    expect(action().disabled).toBe(false);
    expect(document.activeElement).toBe(action());
    await act(async () => action().click());
    expect(mockLauncher.stop).not.toHaveBeenCalled();
  });

  it("leaves focus outside the console during unsolicited and asynchronous launch state changes", async () => {
    const outside = document.createElement("button"); document.body.append(outside);
    try {
      await render(); outside.focus();
      mockLauncher.preparing = true; await render();
      expect(document.activeElement).toBe(outside);
      const cancel = container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) button')!;
      cancel.focus(); outside.focus();
      mockLauncher.preparing = false; mockLauncher.busy = ""; mockLauncher.gamePid = 42; await render();
      expect(document.activeElement).toBe(outside);
      mockLauncher.gamePid = undefined; await render();
      expect(document.activeElement).toBe(outside);
    } finally { outside.remove(); }
  });

  it("keeps the same 56 px action surface across idle, preparing, starting, and running with state-specific fills", async () => {
    await render();
    const surface = container.querySelector<HTMLElement>(".vx-launch-console__launch");
    expect(surface).not.toBeNull();
    expect(surface!.classList.contains("vx-glass-surface")).toBe(false);
    expect(surface!.closest("[data-visual-owner='lens']")).toBeNull();
    expect(surface!.dataset.surfaceState).toBe("idle");
    const content = container.querySelector(".vx-launch-console__launch-wrap")!;
    expect(surface!.contains(content.querySelector("button"))).toBe(false);
    expect(getComputedStyle(surface!).height).toBe("56px");

    mockLauncher.preparing = true;
    mockLauncher.progress = {
      taskId: "launch-fixture", operation: "launch", versionId: "1.21.1", stage: "assets",
      completed: 4, total: 10, bytesCompleted: 0, bytesTotal: 0, message: "",
    };
    await render();
    expect(container.querySelector(".vx-launch-console__launch")).toBe(surface);
    expect(surface!.dataset.surfaceState).toBe("track");
    expect(content.textContent).toContain("取消准备");
    expect(surface!.contains(content.querySelector("button"))).toBe(false);

    mockLauncher.progress = { ...mockLauncher.progress, completed: 10, total: 10 };
    await render();
    expect(container.querySelector(".vx-launch-console__launch")).toBe(surface);
    expect(surface!.dataset.surfaceState).toBe("track");
    expect(content.textContent).toContain("正在启动游戏");

    mockLauncher.preparing = false; mockLauncher.busy = ""; mockLauncher.gamePid = 42;
    await render();
    expect(container.querySelector(".vx-launch-console__launch")).toBe(surface);
    expect(surface!.dataset.surfaceState).toBe("running");
    expect(content.textContent).toContain("停止");
    expect(surface!.contains(content.querySelector("button"))).toBe(false);
  });

  it("rests the character after a real launch and resumes it after the game ends", async () => {
    vi.useFakeTimers();
    await render();
    mockLauncher.preparing = true; await render();
    mockLauncher.preparing = false; mockLauncher.busy = ""; mockLauncher.gamePid = 42; await render();
    const character = () => container.querySelector('[data-testid="character-canvas"]')!;
    expect(character().getAttribute("data-animation")).toBe("run");
    await act(async () => vi.advanceTimersByTime(1499));
    expect(character().getAttribute("data-paused")).toBe("false");
    await act(async () => vi.advanceTimersByTime(1));
    expect(character().getAttribute("data-animation")).toBe("idle");
    expect(character().getAttribute("data-paused")).toBe("true");
    mockLauncher.gamePid = undefined; await render();
    expect(character().getAttribute("data-paused")).toBe("false");
  });

  it("does not replay launch feedback or run the character for an already running game", async () => {
    mockLauncher.gamePid = 42;
    await render();
    expect(overturePlay).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-paused")).toBe("true");
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-animation")).toBe("idle");
  });

  it("plays optional launch feedback only after preparation becomes running", async () => {
    await render();
    mockLauncher.preparing = true; await render();
    mockLauncher.preparing = false; mockLauncher.busy = ""; mockLauncher.gamePid = 42; await render();
    expect(overturePlay).toHaveBeenCalledExactlyOnceWith({ id: "game-launched-42", kind: "game-launched" });
    await render();
    expect(overturePlay).toHaveBeenCalledTimes(1);
  });

  it("hides redundant recent instances when only one exists", async () => {
    await render();
    expect(container.querySelector(".vx-recent")).toBeNull();
  });

  it("keeps account identity accessible without a redundant online preview capsule", async () => {
    await render();
    expect(container.querySelector(".vx-home__preview-source")).toBeNull();
    expect(container.querySelector(".vx-home__character-panel")?.getAttribute("aria-label")).toBe("CyanFixture 的角色预览");
  });

  it("lists only instances in the home picker", async () => {
    mockLauncher.data.instances = [
      ...mockLauncher.data.instances,
      { ...mockLauncher.data.instances[0], id: "fixture-second", name: "第二个测试世界" },
    ];
    await render();
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="当前实例"]')!;
    await act(async () => trigger.click());
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(options.length).toBeGreaterThan(1);
    expect(options.every((option) => option.hasAttribute("data-instance-id"))).toBe(true);
    expect(document.querySelector("[data-version-directory]")).toBeNull();
    expect(document.body.textContent).not.toContain("使用版本目录");
  });

  it("does not show a completed or unrelated transfer as game preparation", async () => {
    mockLauncher.progress = {
      taskId: "launch-fixture", operation: "launch", stage: "assets", completed: 37, total: 100,
      bytesCompleted: 37, bytesTotal: 100, message: "old transfer", versionId: "1.20.1",
    };
    await render();
    expect(container.querySelector('[data-launch-primary]')?.textContent).toContain("启动游戏");
    expect(container.querySelector('[role="progressbar"]')).toBeNull();
  });

  it("keeps instance selection in the launch console and excludes the current instance from recent instances", async () => {
    mockLauncher.data.instances = [
      ...mockLauncher.data.instances,
      { ...mockLauncher.data.instances[0], id: "fixture-second", name: "第二个测试世界" },
    ];
    await render();
    expect(container.querySelector(".vx-recent")).not.toBeNull();
    expect(container.querySelectorAll(".vx-recent-card")).toHaveLength(1);
    expect(container.querySelector('.vx-recent-card[data-instance-id="fixture-world"]')).toBeNull();
    const recent = container.querySelector(".vx-home__recent")!, controls = container.querySelector(".vx-home__animation-controls")!;
    expect(recent.compareDocumentPosition(controls) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(controls.hasAttribute("role")).toBe(false);
    expect(controls.hasAttribute("aria-label")).toBe(false);
    expect(container.querySelectorAll('[role="combobox"][aria-label="当前实例"]')).toHaveLength(1);
    await chooseHomeInstance("fixture-second");
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("fixture-second");
  });

  it("limits the recent row to four instances", async () => {
    mockLauncher.data.instances = Array.from({ length: 6 }, (_, index) => ({
      ...mockLauncher.data.instances[0],
      id: `fixture-recent-${index}`,
      name: `最近世界 ${index}`,
    }));
    await render();
    expect(container.querySelectorAll(".vx-recent-card")).toHaveLength(4);
  });

  it("opens the create flow from a useful empty state", async () => {
    mockLauncher.data.instances = [];
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersion = undefined;
    mockLauncher.selectedVersionId = "";
    await render();
    expect(container.textContent).toContain("暂无实例");
    const create = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("创建实例"))!;
    await act(async () => create.click());
    expect(container.querySelector("dialog")!.open).toBe(true);
    expect(container.querySelector("dialog")?.textContent).toContain("创建实例");
  });

  describe("empty home: import from another launcher", () => {
    const officialFolder = {
      path: "E:\\Fixture\\Other\\.minecraft",
      kind: "gameFolder" as const,
      label: ".minecraft",
      gameDataPath: "E:\\Fixture\\Other\\.minecraft",
      gameVersion: null,
      loader: null,
      loaderVersion: null,
      versionCount: 3,
      empty: false,
      requiresVersion: false,
      importable: false,
      warnings: [],
    };
    const prismInstance = {
      ...officialFolder,
      path: "E:\\Fixture\\Prism\\instances\\Adopted",
      kind: "prism" as const,
      label: "Adopted",
      gameDataPath: "E:\\Fixture\\Prism\\instances\\Adopted\\.minecraft",
      gameVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.16.9",
      versionCount: 0,
      importable: true,
    };
    const importedInstance = { ...fixture().data.instances[0], id: "adopted-instance", name: "Adopted", versionId: "Adopted" };

    function setEmpty() {
      mockLauncher.data.instances = [];
      mockLauncher.selectedInstance = undefined;
      mockLauncher.selectedVersion = undefined;
      mockLauncher.selectedVersionId = "";
      mockLauncher.config = { ...defaults, gameDirectory: "E:\\Fixture\\Voxelight", gameFolders: [] };
    }
    async function renderConfirmed() {
      const i18n = createLauncherI18n("zh-CN", "zh-CN");
      await i18n.initPromise;
      await act(async () => {
        root.render(createElement(I18nextProvider, { i18n },
          createElement(ConfirmContext.Provider, { value: async () => true }, createElement(HomePage))));
      });
    }
    const settle = async () => act(async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); });
    const emptyActions = () => [...container.querySelectorAll<HTMLButtonElement>(".vx-home__empty .vx-empty__actions button")];
    const launcherDialog = () => container.querySelector<HTMLDialogElement>(".vx-launcher-import-dialog")!;
    const dialogButton = (label: string) => [...launcherDialog().querySelectorAll<HTMLButtonElement>("button")]
      .find((button) => button.textContent?.trim() === label)!;

    it("offers create, modpack and launcher import in that order and opens the launcher import", async () => {
      setEmpty();
      await render();
      const actions = emptyActions();
      expect(actions.map((button) => button.textContent?.trim())).toEqual(["创建实例", "导入整合包", "从其他启动器导入…"]);
      expect(actions.map((button) => button.dataset.variant)).toEqual(["primary", "secondary", "ghost"]);
      expect(launcherDialog().open).toBe(false);
      await act(async () => actions[2].click());
      await settle();
      expect(launcherDialog().open).toBe(true);
      expect(launcherDialog().textContent).toContain("从其他启动器带入实例");
      expect(commandMock).toHaveBeenCalledWith("list_launcher_sources");
    });

    it("adds a found game folder, makes it active and closes", async () => {
      setEmpty();
      commandMock.mockImplementation(async (name) => {
        if (name === "list_launcher_sources") return [{ source: officialFolder, origin: "official" }];
        return null;
      });
      await render();
      await act(async () => emptyActions()[2].click());
      await settle();
      await act(async () => dialogButton("添加游戏文件夹").click());
      await settle();
      expect(mockLauncher.saveConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          gameFolders: [
            { path: "E:\\Fixture\\Voxelight", label: "", active: true },
            { path: officialFolder.path, label: "", active: false },
          ],
        }),
        { preserveAppearance: true },
      );
      expect(commandMock).toHaveBeenCalledWith("set_active_game_folder", { path: officialFolder.path });
      expect(mockLauncher.reload).toHaveBeenCalled();
      expect(launcherDialog().open).toBe(false);
    });

    it("keeps the dialog open when saving the folder fails", async () => {
      setEmpty();
      commandMock.mockImplementation(async (name) => {
        if (name === "list_launcher_sources") return [{ source: officialFolder, origin: "official" }];
        return null;
      });
      mockLauncher.saveConfig = vi.fn(async () => { throw new Error("disk full"); });
      mockLauncher.run = vi.fn(async (_key, action) => {
        try { return await action(); } catch { return undefined; }
      }) as LauncherContextValue["run"];
      await render();
      await act(async () => emptyActions()[2].click());
      await settle();
      await act(async () => dialogButton("添加游戏文件夹").click());
      await settle();
      expect(commandMock).not.toHaveBeenCalledWith("set_active_game_folder", expect.anything());
      expect(launcherDialog().open).toBe(true);
    });

    it("selects an imported instance and closes, but keeps a result with warnings on screen", async () => {
      for (const warnings of [[], ["unsupportedComponents"]]) {
        setEmpty();
        vi.mocked(mockLauncher.selectInstance).mockClear();
        commandMock.mockReset();
        commandMock.mockImplementation(async (name) => {
          if (name === "list_launcher_sources") return [{ source: prismInstance, origin: "prism" }];
          if (name === "import_launcher_instance") return { instance: importedInstance, copiedFiles: 4, copiedBytes: 2048, warnings };
          return null;
        });
        await renderConfirmed();
        await act(async () => emptyActions()[2].click());
        await settle();
        await act(async () => dialogButton("导入…").click());
        await settle();
        await act(async () => dialogButton("复制导入").click());
        await settle();
        expect(commandMock).toHaveBeenCalledWith("import_launcher_instance", expect.objectContaining({ path: prismInstance.path }));
        expect(mockLauncher.reload).toHaveBeenCalled();
        expect(mockLauncher.selectInstance).toHaveBeenCalledWith("adopted-instance");
        if (warnings.length) {
          expect(launcherDialog().open).toBe(true);
          expect(launcherDialog().textContent).toContain("部分加载器组件无法识别");
        } else {
          expect(launcherDialog().open).toBe(false);
        }
        act(() => root.unmount());
        root = createRoot(container);
      }
    });
  });

  it("labels the default character as a preview when no account is selected", async () => {
    mockLauncher.activeAccount = undefined;
    mockLauncher.accountAppearance = {
      ...mockLauncher.accountAppearance,
      skinUrl: undefined,
      capeUrl: undefined,
      hasAccountSkin: false,
    };
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')).not.toBeNull();
    expect(container.textContent).toContain("默认角色预览");
    expect(container.textContent).not.toContain("CyanFixture 的角色预览");
  });

  it("keeps the scene and character static in lite effects mode", async () => {
    mockEffects = "lite";
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-paused")).toBe("true");
    // OvertureScene removed; staticness is conveyed through CharacterCanvas data-paused
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-paused")).toBe("true");
  });

  it("shows an honest empty default preview and retries after a failure", async () => {
    mockLauncher.activeAccount = undefined;
    mockLauncher.accountAppearance = {
      ...mockLauncher.accountAppearance,
      skinUrl: undefined,
      capeUrl: undefined,
      hasAccountSkin: false,
    };
    const refresh = vi.fn();
    defaultSkinMock.mockReturnValue({
      skin: { id: "steve", name: "Steve", dataUrl: "", model: "classic", isFallback: true },
      loading: false,
      error: "renderer.unavailable",
      refresh,
    });
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')).toBeNull();
    expect(container.textContent).toContain("默认预览暂不可用");
    const live = container.querySelector('.vx-character-placeholder [role="status"]');
    expect(live).not.toBeNull();
    expect(live!.textContent).not.toContain("重试默认预览");
    expect(live!.querySelector("button")).toBeNull();
    const retry = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("重试默认预览"))!;
    await act(async () => retry.click());
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("does not substitute a character when the online profile is unavailable", async () => {
    mockLauncher.accountAppearance = {
      ...mockLauncher.accountAppearance,
      skinUrl: undefined,
      capeUrl: undefined,
      hasAccountSkin: false,
      error: "fixture diagnostic",
      errorCode: "auth.profileUnavailable",
    };
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')).toBeNull();
    expect(container.textContent).toContain("账号外观暂不可用");
    const retry = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("重试账号外观"))!;
    await act(async () => retry.click());
    expect(mockLauncher.accountAppearance.refresh).toHaveBeenCalledTimes(1);
  });

  it("keeps the console group inert during cold intro pending/word/world and interactive from console/skip/off/replay", async () => {
    const { publishIntroStage } = await import("../../components/world/introStage");
    mockLauncher.data.instances = [
      ...mockLauncher.data.instances,
      { ...mockLauncher.data.instances[0], id: "fixture-second", name: "第二个测试世界" },
    ];
    try {
      for (const stage of ["pending", "word", "world"] as const) {
        await act(async () => publishIntroStage(stage, "cold"));
        await render();
        expect(container.querySelector(".vx-home__identity")?.hasAttribute("inert")).toBe(true);
        expect(container.querySelector(".vx-home__console-wrap")?.hasAttribute("inert")).toBe(true);
        expect(container.querySelector(".vx-home__recent")?.hasAttribute("inert")).toBe(true);
      }
      for (const [stage, mode] of [["console", "cold"], ["skip", "cold"], ["off", null], ["word", "replay"]] as const) {
        await act(async () => publishIntroStage(stage, mode));
        await render();
        expect(container.querySelector(".vx-home__identity")?.hasAttribute("inert")).toBe(false);
        expect(container.querySelector(".vx-home__console-wrap")?.hasAttribute("inert")).toBe(false);
        expect(container.querySelector(".vx-home__recent")?.hasAttribute("inert")).toBe(false);
      }
    } finally {
      await act(async () => publishIntroStage("off", null));
    }
  });

  it("reveals the animation pill only after 120 ms dwell inside the character panel and hides after 400 ms", async () => {
    vi.useFakeTimers();
    await render();
    const pill = () => container.querySelector<HTMLElement>(".vx-home-animation-selector")!;
    const charCol = () => container.querySelector<HTMLElement>(".vx-home__char-col")!;
    const panel = () => container.querySelector<HTMLElement>(".vx-home__character-panel")!;

    expect(pill().dataset.visible).toBe("false");

    // Hovering empty column outside panel never reveals the pill; neither does moving within 1000 ms of mount.
    await act(async () => charCol().dispatchEvent(new MouseEvent("pointermove", { bubbles: true })));
    await act(async () => vi.advanceTimersByTime(500));
    expect(pill().dataset.visible).toBe("false");

    await act(async () => panel().dispatchEvent(new MouseEvent("pointermove", { bubbles: true })));
    await act(async () => vi.advanceTimersByTime(200));
    expect(pill().dataset.visible).toBe("false");

    // After 1000 ms post-mount suppression expires, 120 ms dwell reveals the pill.
    await act(async () => vi.advanceTimersByTime(400));
    await act(async () => panel().dispatchEvent(new MouseEvent("pointermove", { bubbles: true })));
    await act(async () => vi.advanceTimersByTime(119));
    expect(pill().dataset.visible).toBe("false");
    await act(async () => vi.advanceTimersByTime(1));
    expect(pill().dataset.visible).toBe("true");

    // Leaving holds for 400 ms before hiding.
    await act(async () => panel().dispatchEvent(new MouseEvent("pointerout", { bubbles: true, relatedTarget: document.body })));
    await act(async () => vi.advanceTimersByTime(399));
    expect(pill().dataset.visible).toBe("true");
    await act(async () => vi.advanceTimersByTime(1));
    expect(pill().dataset.visible).toBe("false");
  });

  it("dispatches vx:world-glyph only when confirming a different instance in the home InstancePicker, keeping identity visible", async () => {
    const { WORLD_GLYPH_EVENT, WORLD_GLYPH_INTERRUPT_EVENT } = await import("../../components/world/glyphConstellation");
    mockLauncher.data.instances = [
      { ...mockLauncher.data.instances[0], id: "inst-vanilla", name: "Vanilla", loader: "vanilla", versionId: "1.21.1" },
      { ...mockLauncher.data.instances[0], id: "inst-neoforge", name: "NeoForge Pack", loader: "neoforge", versionId: "1.21.1", iconPath: "pack.png" },
      { ...mockLauncher.data.instances[0], id: "inst-recent", name: "Recent Fabric", loader: "fabric", versionId: "1.21.1" },
    ];
    mockLauncher.selectedInstance = mockLauncher.data.instances[0];

    const glyphs: string[] = [];
    let interrupts = 0;
    const onGlyph = (event: Event) => glyphs.push((event as CustomEvent<{ family: string }>).detail.family);
    const onInterrupt = () => { interrupts++; };
    window.addEventListener(WORLD_GLYPH_EVENT, onGlyph);
    window.addEventListener(WORLD_GLYPH_INTERRUPT_EVENT, onInterrupt);

    try {
      await render();
      const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="当前实例"]')!;

      // Arrow-key browsing inside the open picker must NOT trigger the constellation.
      await act(async () => trigger.click());
      await act(async () => trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })));
      expect(glyphs).toEqual([]);

      // Confirming a different instance (even with custom iconPath) triggers its loader glyph without hiding identity.
      const option = document.querySelector<HTMLElement>('[role="option"][data-instance-id="inst-neoforge"]')!;
      await act(async () => option.click());
      expect(glyphs).toEqual(["neoforge"]);
      expect(Number(getComputedStyle(container.querySelector(".vx-home__identity")!).opacity || 1)).toBe(1);

      // Re-selecting the same instance does not trigger; clicking Launch interrupts immediately.
      await act(async () => trigger.click());
      await act(async () => document.querySelector<HTMLElement>('[role="option"][data-instance-id="inst-vanilla"]')!.click());
      expect(glyphs).toEqual(["neoforge"]);
      await act(async () => container.querySelector<HTMLButtonElement>("[data-launch-primary]")!.click());
      expect(interrupts).toBeGreaterThanOrEqual(1);

      // Clicking a RecentInstances card does NOT trigger a glyph constellation (only interrupts).
      await act(async () => container.querySelector<HTMLButtonElement>('.vx-recent-card[data-instance-id="inst-recent"]')!.click());
      expect(glyphs).toEqual(["neoforge"]);

      // Lite / reducedMotion / highContrast / preparing skip glyph triggers.
      mockEffects = "lite";
      await render();
      await chooseHomeInstance("inst-neoforge");
      expect(glyphs).toEqual(["neoforge"]);

      mockEffects = "full";
      mockReducedMotion = true;
      await render();
      await chooseHomeInstance("inst-neoforge");
      expect(glyphs).toEqual(["neoforge"]);

      mockReducedMotion = false;
      mockLauncher.preparing = true;
      await render();
      await chooseHomeInstance("inst-neoforge");
      expect(glyphs).toEqual(["neoforge"]);
    } finally {
      window.removeEventListener(WORLD_GLYPH_EVENT, onGlyph);
      window.removeEventListener(WORLD_GLYPH_INTERRUPT_EVENT, onInterrupt);
    }
  });
});
