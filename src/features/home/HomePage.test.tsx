// @vitest-environment jsdom
import { act, createElement, type HTMLAttributes } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Bootstrap, type Config } from "../../lib/launcher";
import type { LauncherContextValue } from "../../app/controller/types";
import { HomePage } from "./HomePage";
import { readFileSync } from "node:fs";
import { isolatedStylesheetCss } from "../../test/isolatedStylesheetCss";
import { MOTION } from "../../design/motion";

const homeStyles = isolatedStylesheetCss(readFileSync("src/features/home/home.css", "utf8"), ["features", "overrides"]);

const lumen = vi.hoisted(() => ({ configured: false, openLumen: vi.fn() }));
vi.mock("../../app/controller/LumenProvider", () => ({ useLumen: () => lumen }));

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
const resizeObservers: {
  callback: ResizeObserverCallback;
  observe: ReturnType<typeof vi.fn>;
  unobserve: ReturnType<typeof vi.fn>;
  disconnect: ReturnType<typeof vi.fn>;
}[] = [];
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
    resolvedTheme: "dark",
  }),
  useOptionalAppearance: () => ({
    effects: mockEffects,
    reducedMotion: mockReducedMotion,
    reducedTransparency: mockReducedTransparency,
    highContrast: mockHighContrast,
    resolvedTheme: "dark",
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
  CharacterCanvas: ({ paused, deferMs, animation, freeze }: { paused: boolean; deferMs?: number; animation?: string; freeze?: boolean }) => createElement("div", {
    "data-testid": "character-canvas", className: "vx-character-canvas", "data-paused": paused,
    "data-defer-ms": deferMs, "data-character-state": mockCharacterState, "data-animation": animation,
    "data-freeze": freeze,
  }),
}));
const notify = vi.hoisted(() => vi.fn());
vi.mock("../../components/ui/ToastProvider", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../components/ui/ToastProvider")>()),
  useToast: () => ({ notify, dismiss: vi.fn() }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className, style: inline, variant: _variant, ...rest }: HTMLAttributes<HTMLDivElement> & { variant?: string }) =>
    createElement("div", { className: `vx-glass-surface ${className ?? ""}`, style: inline, ...rest }, children),
}));
const defaultSkinMock = vi.hoisted(() => vi.fn());
vi.mock("../../lib/defaultSkin", () => ({
  useDefaultSkin: defaultSkinMock,
}));

function instance(id: string, name: string, patch: Partial<Bootstrap["instances"][number]> = {}) {
  return {
    id,
    name,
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
    ...patch,
  };
}

function fixture(): LauncherContextValue {
  const config: Config = { ...defaults, gameDirectory: "C:\\SyntheticFixture" };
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
    instances: [instance("fixture-world", "合成测试世界")],
    installedVersions: [
      { id: "1.21.1", type: "release", installed: true, launchable: true, reason: undefined, javaMajor: 21 },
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
    preparing: false,
    progress: null,
    resourceProgress: null,
    logs: [],
    busy: "",
    notice: null,
    gamePid: undefined,
    selectedGamePid: undefined,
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

async function render(props: {
  returning?: boolean;
  onOpenAccounts?: () => void;
  onOpenLibrary?: () => void;
  onOpenInstance?: (id: string, tab?: "logs", report?: boolean) => void;
} = {}) {
  const i18n = createLauncherI18n("zh-CN", "zh-CN");
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n }, createElement(HomePage, props)));
  });
}

const pickerButton = () => container.querySelector<HTMLButtonElement>("[data-home-picker]")!;
const accountButton = () => container.querySelector<HTMLButtonElement>("[data-home-account]")!;
const dock = () => container.querySelector<HTMLElement>("[data-home-dock]")!;
const switcher = () => document.querySelector<HTMLElement>('[role="dialog"][aria-label="切换实例"]');
const home = () => container.querySelector<HTMLElement>(".vx-home")!;

async function openPicker() {
  await act(async () => pickerButton().click());
}

async function chooseViaPicker(id: string) {
  await openPicker();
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
    unobserve = vi.fn();
    disconnect = vi.fn();
    constructor(public callback: ResizeObserverCallback) { resizeObservers.push(this); }
  });
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: false,
    media: query,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
  }));
  Object.defineProperty(globalThis, "Animation", { configurable: true, value: undefined });
  defaultSkinMock.mockReset();
  defaultSkinMock.mockReturnValue({
    skin: { id: "steve", name: "Steve", dataUrl: "steve.png", model: "classic" },
    loading: false,
    error: "",
    refresh: vi.fn(),
  });
  commandMock.mockReset();
  commandMock.mockResolvedValue(null);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute("data-home-picker")) return new DOMRect(24, 500, 208, 48);
    if (this.hasAttribute("data-home-account")) return new DOMRect(24, 560, 304, 48);
    return new DOMRect();
  });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    value: function (this: HTMLDialogElement) { this.open = true; },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    value: function (this: HTMLDialogElement) {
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

describe("HomePage stage", () => {
  it("skips character creation delay and reveal on the first home mount", async () => {
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-defer-ms")).toBe("0");
    expect(Number(getComputedStyle(container.querySelector(".vx-home__character-panel")!).opacity || 1)).toBe(1);
  });

  it("defers a returning character and reveals only its non-glass panel after ready", async () => {
    await render({ returning: true });
    const panel = container.querySelector<HTMLElement>(".vx-home__character-panel")!;
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-defer-ms")).toBe(String(MOTION.delay.characterMs));
    expect(Number(getComputedStyle(panel).opacity || 1)).toBe(0);
    mockCharacterState = "ready";
    await render({ returning: true });
    expect(Number(getComputedStyle(panel).opacity || 1)).toBe(1);
  });

  it("keeps transparent-mode character motion independent from the UI fade tier", async () => {
    mockReducedTransparency = true;
    await render({ returning: true });
    expect(home().getAttribute("data-motion-tier")).toBe("fade");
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
    } finally { window.removeEventListener("vx:world-anchor", listener); }
  });

  it("puts the character's feet on the island-top point published by the world", async () => {
    await render();
    const home = container.querySelector<HTMLElement>(".vx-home")!;
    const column = container.querySelector<HTMLElement>(".vx-home__char-col")!;
    column.getBoundingClientRect = () => new DOMRect(100, 200, 500, 600);
    await act(async () => {
      window.dispatchEvent(new CustomEvent("vx:island-top", { detail: { x: 350, y: 210 } }));
    });
    expect(home.style.getPropertyValue("--home-feet-x")).toBe("250.00px");
    expect(home.style.getPropertyValue("--home-feet-y")).toBe("10.00px");
    // The seat is independent of the feet marker; the world measures that.
    expect(container.querySelector("[data-island-seat]")).not.toBeNull();
  });

  it("puts the instance heading before the character and reserves its own animation controls", async () => {
    await render();
    const heading = container.querySelector("h1");
    const character = container.querySelector(".vx-home__char-col")!;
    expect(heading?.textContent).toBe("合成测试世界");
    expect(Boolean(heading!.compareDocumentPosition(character) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(container.querySelector('.vx-home__animation-controls:not([role])')).not.toBeNull();
    expect(container.querySelector('[role="group"][aria-label="动画模式"]')).not.toBeNull();
    // The dock and the hotbar are the two stage surfaces, not recent cards.
    expect(dock()).not.toBeNull();
    const hotbar = container.querySelector("[data-home-hotbar]")!;
    expect(hotbar).not.toBeNull();
    // A slot more or less widens the bar instead of snapping it.
    expect(hotbar.querySelector(".vx-size-glide[data-axis='width'] > .vx-size-glide__content > .vx-home-hotbar__slots")).not.toBeNull();
    // §4.2: the hotbar slots sit before the animation pill in tab order.
    expect(Boolean(hotbar.compareDocumentPosition(container.querySelector(".vx-home__animation-controls")!) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
  });

  it("keeps the title on the world and moves meta, picker and account into the dock", async () => {
    mockLauncher.data.instances[0].loader = "fabric";
    await render();
    const metadata = container.querySelector(".vx-home__meta")!;
    expect([...metadata.querySelectorAll("li")].map((item) => item.textContent)).toEqual(["1.21.1", "Fabric", "Java 21"]);
    expect(metadata.closest("[data-home-dock]")).toBe(dock());
    expect(container.querySelector(".vx-home__identity .vx-home__meta")).toBeNull();
    expect(pickerButton().textContent).toContain("1.21.1 Fabric");
    expect(accountButton().textContent).toContain("CyanFixture");
    expect(accountButton().textContent).toContain("Microsoft");
  });

  // The dock's top line already names Java; the running line said it again.
  it("says only the memory under a running game, leaving Java to the line above", async () => {
    const game = { gameId: "aurora", pid: 7, versionId: "1.21.1", instanceId: "fixture-world" };
    mockLauncher.running = [game];
    mockLauncher.selectedRunningGame = game;
    await render();
    const status = dock().querySelector(".vx-launch-console__status-text[data-kind='running']");
    expect(status?.textContent).toContain("内存");
    expect(status?.textContent).not.toContain("Java");
    expect(container.querySelector(".vx-home__meta")?.textContent).toContain("Java 21");
  });

  it("opens the shared InstanceSwitcher upward and keeps a compact one-line picker", async () => {
    mockLauncher.data.instances.push(instance("fixture-second", "第二个测试世界", { loader: "fabric" }));
    await render();
    await openPicker();
    const dialog = switcher()!;
    expect(dialog).not.toBeNull();
    const options = [...dialog.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(options).toHaveLength(2);
    expect(new Set(options.map(option => option.dataset.instanceId))).toEqual(new Set(["fixture-second", "fixture-world"]));
    expect(dialog.querySelector(".vx-instance-switcher__glyph")).not.toBeNull();
    await act(async () => options.find(option => option.dataset.instanceId === "fixture-second")!.click());
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("fixture-second");
  });

  it("hides the identity while the switcher is open and restores it after Escape", async () => {
    await render();
    const identity = container.querySelector<HTMLElement>(".vx-home__identity")!;
    expect(Number(getComputedStyle(identity).opacity || 1)).toBe(1);
    await openPicker();
    expect(identity.dataset.pickerOpen).toBe("true");
    expect(Number(getComputedStyle(identity).opacity)).toBe(0);
    await act(async () => switcher()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(identity.dataset.pickerOpen).toBe("false");
    expect(Number(getComputedStyle(identity).opacity || 1)).toBe(1);
    expect(document.activeElement).toBe(pickerButton());
  });

  it("holds the title's return until the picker's slow exit has faded", () => {
    // The switcher surface leaves on --ease-exit; the title must not become
    // legible under the still-opaque menu (S2 review).
    expect(homeStyles).toContain('.vx-home__identity[data-picker-open="false"]');
    expect(homeStyles).toContain("transition-delay: calc(var(--duration-exit) * .75)");
  });

  it("closes the switcher on an outside pointer and on a second trigger press", async () => {
    await render();
    await openPicker();
    await act(async () => document.body.dispatchEvent(new Event("pointerdown", { bubbles: true })));
    await vi.waitFor(() => expect(pickerButton().getAttribute("aria-expanded")).toBe("false"));
    await openPicker();
    expect(pickerButton().getAttribute("aria-expanded")).toBe("true");
    await act(async () => pickerButton().click());
    expect(pickerButton().getAttribute("aria-expanded")).toBe("false");
  });

  it("opens L-02's AccountPopover above the account row", async () => {
    await render();
    expect(accountButton().getAttribute("aria-haspopup")).toBe("dialog");
    await act(async () => accountButton().click());
    const popup = await vi.waitFor(() => {
      const node = document.querySelector<HTMLElement>(".vx-account-popup");
      expect(node).not.toBeNull();
      return node!;
    });
    expect(popup.textContent).toContain("CyanFixture");
    expect(accountButton().getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector<HTMLElement>(".vx-home__identity")?.dataset.pickerOpen).toBe("true");
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
    await act(async () => dialog?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    await vi.waitFor(() => expect(accountButton().getAttribute("aria-expanded")).toBe("false"));
    expect(document.activeElement).toBe(accountButton());
    expect(container.querySelector<HTMLElement>(".vx-home__identity")?.dataset.pickerOpen).toBe("false");
  });

  it("follows Aurora's live stages and leaves out the account check for offline play", async () => {
    mockLauncher.preparing = true;
    mockLauncher.progress = {
      taskId: "aurora", operation: "launch", stage: "metadata", completed: 0, total: 0,
      bytesCompleted: 0, bytesTotal: 0, message: "", versionId: "1.21.1",
    };
    await render();
    const current = () => dock().querySelector('[aria-current="step"]')?.getAttribute("data-launch-step");
    expect(current()).toBe("metadata");
    expect(dock().querySelector('[data-launch-step="account"]')).not.toBeNull();
    mockLauncher.activeAccount = { ...mockLauncher.activeAccount!, type: "offline" };
    mockLauncher.progress = { ...mockLauncher.progress, stage: "java-runtime" };
    await render();
    expect(current()).toBe("java");
    expect(dock().querySelector('[data-launch-step="account"]')).toBeNull();
    mockLauncher.progress = { ...mockLauncher.progress, stage: "complete" };
    await render();
    expect(current()).toBe("starting");
  });

  it("Aurora keeps a different instance's preparation out of the dock on the same version", async () => {
    mockReducedMotion = true;
    const owner = mockLauncher.selectedInstance!;
    const other = instance("aurora-other", "Aurora");
    mockLauncher.data.instances.push(other);
    mockLauncher.preparing = true;
    mockLauncher.preparingInstanceId = owner.id;
    mockLauncher.startingAgain = true;
    mockLauncher.busy = "game.prepare";
    mockLauncher.progress = {
      taskId: "aurora", operation: "launch", stage: "assets", completed: 37, total: 100,
      bytesCompleted: 37, bytesTotal: 100, message: "", versionId: "1.21.1",
    };
    mockLauncher.selectedInstance = other;
    await render();
    expect(home().dataset.state).toBe("ready");
    expect(dock().querySelector("[data-launch-step]")).toBeNull();
    expect(dock().querySelector('[data-launch-action="preparing"], [role="progressbar"], .vx-quick-play__trigger')).toBeNull();
    expect(dock().querySelector(".vx-launch-console__status-text")?.textContent).toContain(owner.name);
    const button = dock().querySelector<HTMLButtonElement>("[data-launch-primary]")!;
    expect(button.getAttribute("aria-disabled")).toBe("true");
    await act(async () => button.click());
    expect(mockLauncher.launch).not.toHaveBeenCalled();
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();

    mockLauncher.selectedRunningGame = { gameId: "aurora", pid: 7, versionId: "1.21.1", instanceId: other.id };
    await render();
    expect(dock().querySelector('[data-launch-action="running"]')).not.toBeNull();
    expect(dock().querySelector('[data-launch-action="preparing"]')).toBeNull();

    mockLauncher.selectedRunningGame = undefined;
    mockLauncher.selectedInstance = owner;
    await render();
    expect(home().dataset.state).toBe("preparing");
    expect(dock().querySelector('[aria-current="step"]')?.getAttribute("data-launch-step")).toBe("files");
    expect(dock().querySelector('[data-launch-action="preparing"]')).not.toBeNull();
  });

  it.each(["java-check", "complete"])("Aurora restores quick play after %s fails without losing advice", async stage => {
    mockReducedMotion = true;
    const onOpenInstance = vi.fn();
    mockLauncher.failedLaunch = { instanceId: "fixture-world", stage };
    mockLauncher.busy = "game.prepare";
    await render({ onOpenInstance });
    expect(dock().querySelector(".vx-quick-play__trigger")).toBeNull();
    mockLauncher.busy = "";
    await render({ onOpenInstance });
    const advice = dock().querySelector(".vx-launch-console__status-text");
    expect(advice?.getAttribute("role")).toBe("status");
    expect(advice?.textContent).toContain(stage === "complete" ? "打开实例日志查看启动错误" : "检查 Java 路径和版本");
    expect(Boolean(dock().querySelector(".vx-launch-console__status-link"))).toBe(stage === "complete");
    expect(dock().querySelector(".vx-quick-play__trigger")).not.toBeNull();
  });

  it("keeps Aurora's failed step and advice on its own instance only", async () => {
    mockLauncher.failedLaunch = { instanceId: "fixture-world", stage: "java-check" };
    await render();
    expect(dock().querySelector('[data-launch-step="java"]')?.getAttribute("data-state")).toBe("failed");
    expect(dock().textContent).toContain("检查 Java 路径和版本");
    mockLauncher.failedLaunch = { instanceId: "elsewhere", stage: "java-check" };
    await render();
    expect(dock().querySelector("[data-launch-step]")).toBeNull();
    expect(dock().textContent).not.toContain("检查 Java 路径和版本");
  });

  it("shows a real preparation state and cancels it after the guard", async () => {
    vi.useFakeTimers();
    mockLauncher.preparing = true;
    mockLauncher.progress = {
      taskId: "launch-fixture", operation: "launch", stage: "assets", completed: 37, total: 100,
      bytesCompleted: 37, bytesTotal: 100, message: "fixture progress", versionId: "1.21.1",
    };
    await render();
    expect(container.textContent).toContain("27%");
    expect(container.textContent).toContain("37 B / 100 B");
    const cancel = container.querySelector<HTMLButtonElement>('[data-launch-action="preparing"]')!;
    expect(cancel.disabled).toBe(false);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(250));
    expect(cancel.getAttribute("aria-disabled")).toBe("false");
    await act(async () => cancel.click());
    expect(mockLauncher.cancelPreparation).toHaveBeenCalledTimes(1);
  });

  it.each(["full", "lite", "reduced"] as const)("hands keyboard focus through launch states in %s mode", async mode => {
    vi.useFakeTimers();
    mockEffects = mode === "lite" ? "lite" : "full";
    mockReducedMotion = mode === "reduced";
    await render();
    const currentAction = () => container.querySelector<HTMLButtonElement>('.vx-launch-console__content:not([inert]) button')!;
    const launch = currentAction();
    launch.focus();
    await act(async () => launch.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    expect(mockLauncher.launch).toHaveBeenCalledOnce();
    mockLauncher.preparing = true;
    await render();
    const cancel = currentAction();
    expect(cancel.textContent).toContain("取消准备");
    expect(document.activeElement).toBe(cancel);
    mockLauncher.preparing = false;
    mockLauncher.busy = "";
    mockLauncher.gamePid = mockLauncher.selectedGamePid = 42;
    await render();
    const stop = currentAction();
    expect(stop.textContent).toContain("停止");
    expect(document.activeElement).toBe(stop);
    await act(async () => stop.click());
    expect(mockLauncher.stop).toHaveBeenCalledOnce();
    mockLauncher.gamePid = mockLauncher.selectedGamePid = undefined;
    await render();
    expect(currentAction().textContent).toContain("启动游戏");
    expect(document.activeElement).toBe(currentAction());
  });

  it("keeps one glass capsule surface across idle, preparing, starting and running", async () => {
    vi.useFakeTimers();
    await render();
    const surface = container.querySelector<HTMLElement>(".vx-launch-console__launch")!;
    expect(surface).not.toBeNull();
    expect(surface.classList.contains("vx-glass-surface")).toBe(true);
    expect(surface.dataset.surfaceState).toBe("idle");
    expect(surface.querySelector("button")).toBeNull();
    expect(container.querySelector(".vx-launch-console__launch-wrap")?.contains(surface)).toBe(true);

    mockLauncher.preparing = true;
    mockLauncher.progress = {
      taskId: "launch-fixture", operation: "launch", versionId: "1.21.1", stage: "assets",
      completed: 4, total: 10, bytesCompleted: 0, bytesTotal: 0, message: "",
    };
    await render();
    expect(container.querySelector(".vx-launch-console__launch")).toBe(surface);
    expect(surface.dataset.surfaceState).toBe("track");
    expect(container.querySelector(".vx-launch-console__content:not([inert])")?.textContent).toContain("取消准备");

    mockLauncher.progress = { ...mockLauncher.progress, completed: 10, total: 10 };
    await render();
    expect(surface.dataset.surfaceState).toBe("track");
    expect(container.querySelector(".vx-launch-console__content:not([inert])")?.textContent).toContain("40%");
    expect(container.querySelector('[aria-current="step"]')?.getAttribute("data-launch-step")).toBe("files");
    mockLauncher.progress = { ...mockLauncher.progress, stage: "complete" };
    await render();
    expect(container.querySelector(".vx-launch-console__content:not([inert])")?.textContent).toContain("100%");
    await act(async () => vi.advanceTimersByTime(400));
    await act(async () => vi.advanceTimersByTime(300));
    expect(container.querySelector(".vx-launch-console__content:not([inert])")?.textContent).toContain("正在启动游戏");

    mockLauncher.preparing = false;
    mockLauncher.busy = "";
    mockLauncher.gamePid = mockLauncher.selectedGamePid = 42;
    await render();
    expect(container.querySelector(".vx-launch-console__launch")).toBe(surface);
    expect(surface.dataset.surfaceState).toBe("running");
    expect(container.querySelector(".vx-launch-console__content:not([inert])")?.textContent).toContain("停止");
  });

  it("lets the last-played time wrap beside Quick Play for Aurora", async () => {
    const status = () => dock().querySelector<HTMLElement>(".vx-launch-console__status-line")!;
    await render();
    expect(status().dataset.wrap).toBeUndefined();
    mockLauncher.selectedInstance = instance("fixture-world", "Aurora", { lastPlayed: new Date(Date.now() - 65_000).toISOString() });
    mockLauncher.data.instances = [mockLauncher.selectedInstance];
    await render();
    expect(status().dataset.wrap).toBe("true");
  });

  it("Aurora sends one directional FX-12 request per committed hotbar change", async () => {
    const { WORLD_GLYPH_EVENT } = await import("../../components/world/glyphConstellation");
    const glyphs: unknown[] = [];
    const onGlyph = (event: Event) => glyphs.push((event as CustomEvent).detail);
    window.addEventListener(WORLD_GLYPH_EVENT, onGlyph);
    try {
      mockLauncher.data.instances = [
        instance("fixture-world", "Aurora", { lastPlayed: "2026-12-01T18:00:00Z" }),
        instance("fixture-b", "Aurora B", { loader: "fabric", lastPlayed: "2026-12-02T12:00:00Z" }),
        instance("fixture-c", "Aurora C", { loader: "forge", lastPlayed: "2026-12-01T12:00:00Z" }),
      ];
      mockLauncher.selectedInstance = mockLauncher.data.instances[0];
      await render();
      const hotbar = container.querySelector<HTMLElement>("[data-home-hotbar]")!;
      expect(hotbar).not.toBeNull();
      expect(hotbar.querySelectorAll(".vx-home-hotbar__slot:not(.vx-home-hotbar__slot--create)")).toHaveLength(3);
      expect(hotbar.querySelector('.vx-home-hotbar__slot[data-instance-id="fixture-world"]')?.getAttribute("data-current")).toBe("true");
      await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "2", bubbles: true })));
      expect(mockLauncher.selectInstance).toHaveBeenCalledWith("fixture-b");
      expect(glyphs).toEqual([]);
      mockLauncher.selectedInstance = mockLauncher.data.instances[1];
      await render();
      expect(glyphs).toEqual([{ family: "fabric", direction: 1 }]);
      await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "3", bubbles: true })));
      expect(mockLauncher.selectInstance).toHaveBeenCalledWith("fixture-c");
      mockLauncher.selectedInstance = mockLauncher.data.instances[2];
      await render();
      expect(glyphs).toEqual([{ family: "fabric", direction: 1 }, { family: "forge", direction: 1 }]);

      const input = document.createElement("input");
      document.body.append(input);
      input.focus();
      await act(async () => input.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true })));
      expect(mockLauncher.selectInstance).not.toHaveBeenCalledWith("fixture-world");
      input.remove();

      await act(async () => hotbar.querySelector<HTMLButtonElement>('[data-instance-id="fixture-world"]')!.click());
      mockLauncher.selectedInstance = mockLauncher.data.instances[0];
      await render();
      expect(glyphs).toHaveLength(3);
      expect(glyphs.at(-1)).toEqual({ family: "vanilla", direction: -1 });
    } finally {
      window.removeEventListener(WORLD_GLYPH_EVENT, onGlyph);
    }
  });

  it.each([false, true])("keeps the hotbar tip, shortcut and tab stop with the focused instance after selection (hovered %s)", async hovered => {
    mockLauncher.data.accounts[0].username = "Aurora";
    mockLauncher.data.instances = [instance("pine", "Pine"), instance("cedar", "Cedar")];
    mockLauncher.selectedInstance = mockLauncher.data.instances[0];
    await render();
    const hotbar = container.querySelector<HTMLElement>("[data-home-hotbar]")!;
    const first = hotbar.querySelector<HTMLButtonElement>('[data-instance-id="pine"]')!;
    const second = hotbar.querySelector<HTMLButtonElement>('[data-instance-id="cedar"]')!;
    await act(async () => first.focus());
    await act(async () => { first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true })); });
    expect(document.activeElement).toBe(second);
    if (hovered) await act(async () => { second.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })); });
    await act(async () => second.click());
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("cedar");
    mockLauncher.selectedInstance = mockLauncher.data.instances[1];
    await render();
    expect(document.activeElement).toBe(second);
    expect(hotbar.querySelector(".vx-home-hotbar__tip-name")?.textContent).toBe("Cedar");
    expect(hotbar.querySelector("kbd")?.textContent).toBe("1");
    expect(hotbar.querySelector('[tabindex="0"]')).toBe(second);
    expect(second.getAttribute("aria-describedby")).toBe("home-hotbar-tip");
  });

  it("points the hotbar tip at the hovered slot, keeps it between slots and lets it fade when the pointer leaves", async () => {
    mockLauncher.data.instances = [instance("pine", "Pine"), instance("cedar", "Cedar")];
    mockLauncher.selectedInstance = mockLauncher.data.instances[0];
    await render();
    const hotbar = container.querySelector<HTMLElement>("[data-home-hotbar]")!;
    const first = hotbar.querySelector<HTMLButtonElement>('[data-instance-id="pine"]')!;
    const second = hotbar.querySelector<HTMLButtonElement>('[data-instance-id="cedar"]')!;
    const create = hotbar.querySelector<HTMLButtonElement>(".vx-home-hotbar__slot--create")!;
    const bar = hotbar.querySelector<HTMLElement>(".vx-home-hotbar__slots")!;
    hotbar.getBoundingClientRect = () => new DOMRect(500, 700, 200, 70);
    first.getBoundingClientRect = () => new DOMRect(507, 707, 56, 56);
    second.getBoundingClientRect = () => new DOMRect(569, 707, 56, 56);
    const tip = () => hotbar.querySelector<HTMLElement>(".vx-home-hotbar__tip");
    const over = (element: Element, from: Element | null) => act(async () => {
      if (from) from.dispatchEvent(new MouseEvent("mouseout", { bubbles: true, relatedTarget: element }));
      element.dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: from }));
    });
    // Where the tip is placed and whether it may glide there, in the order React writes them.
    const writes: string[] = [];
    const setAttribute = Element.prototype.setAttribute;
    const setProperty = CSSStyleDeclaration.prototype.setProperty;
    const attributes = vi.spyOn(Element.prototype, "setAttribute").mockImplementation(function (this: Element, name: string, value: string) {
      if (name === "data-glide" && this.classList.contains("vx-home-hotbar__tip")) writes.push(`glide:${value}`);
      setAttribute.call(this, name, value);
    });
    const properties = vi.spyOn(CSSStyleDeclaration.prototype, "setProperty").mockImplementation(function (this: CSSStyleDeclaration, name: string, value: string | null, priority?: string) {
      if (name === "--home-hotbar-tip-x") writes.push(`x:${value}`);
      setProperty.call(this, name, value, priority);
    });
    const glideWhenPlaced = (x: string) => writes.slice(0, writes.indexOf(`x:${x}`)).reverse().find((write) => write.startsWith("glide:"));
    try {
      await over(first, null);
      expect(tip()?.dataset.open).toBe("true");
      expect(tip()?.style.getPropertyValue("--home-hotbar-tip-x")).toBe("35px");
      expect(glideWhenPlaced("35px"), "the first tip appears in place").toBe("glide:false");
      // Through the gap between two slots the tip stays with the slot it named.
      await over(bar, first);
      expect(tip()?.dataset.open).toBe("true");
      expect(hotbar.querySelector(".vx-home-hotbar__tip-name")?.textContent).toBe("Pine");
      await over(second, bar);
      expect(hotbar.querySelector(".vx-home-hotbar__tip-name")?.textContent).toBe("Cedar");
      expect(tip()?.style.getPropertyValue("--home-hotbar-tip-x")).toBe("97px");
      expect(glideWhenPlaced("97px"), "an open tip glides to the next slot").toBe("glide:true");
    } finally {
      attributes.mockRestore();
      properties.mockRestore();
    }
    // The create button has no tip of its own: the tip fades and keeps its words while it goes.
    await over(create, second);
    expect(tip()?.dataset.open).toBe("false");
    expect(hotbar.querySelector(".vx-home-hotbar__tip-name")?.textContent).toBe("Cedar");
    await over(second, create);
    expect(tip()?.dataset.open).toBe("true");
    await act(async () => {
      second.dispatchEvent(new MouseEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
    });
    expect(tip()?.dataset.open).toBe("false");
    expect(second.hasAttribute("aria-describedby")).toBe(false);
  });

  // It used to leave for the whole preparation and come back once the game
  // ran, while the picker beside it only dimmed: now both stay and dim.
  it("keeps the hotbar in place while preparing, dimmed, and refuses presses and keys there", async () => {
    mockLauncher.data.instances = [
      instance("fixture-world", "合成测试世界"),
      instance("fixture-b", "最近 B", { lastPlayed: "2026-12-02T12:00:00Z" }),
    ];
    mockLauncher.selectedInstance = mockLauncher.data.instances[0];
    await render();
    const hotbar = container.querySelector<HTMLElement>("[data-home-hotbar]")!;
    expect(hotbar.dataset.visible).toBe("true");
    const select = mockLauncher.selectInstance;
    mockLauncher.preparing = true;
    await render();
    expect(hotbar.dataset.visible).toBe("true");
    expect(hotbar.dataset.disabled).toBe("true");
    expect(hotbar.hasAttribute("inert")).toBe(false);
    const slots = [...hotbar.querySelectorAll<HTMLButtonElement>(".vx-home-hotbar__slot")];
    expect(slots.length).toBe(3);
    for (const slot of slots) expect(slot.getAttribute("aria-disabled")).toBe("true");
    await act(async () => slots[1].click());
    await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "2", bubbles: true })));
    expect(select).not.toHaveBeenCalled();
    await act(async () => { slots[1].dispatchEvent(new MouseEvent("mouseover", { bubbles: true })); });
    expect(hotbar.querySelector(".vx-home-hotbar__tip[data-open='true']")).toBeNull();
    mockLauncher.preparing = false;
    await render();
    expect(hotbar.dataset.disabled).toBeUndefined();
    for (const slot of slots) expect(slot.hasAttribute("aria-disabled")).toBe(false);
  });

  it("crossfades the title when the instance changes", async () => {
    vi.useFakeTimers();
    await render();
    const first = container.querySelector(".vx-home__title-line[data-swap='in']")!;
    expect(first.textContent).toBe("合成测试世界");
    mockLauncher.data.instances.push(instance("fixture-b", "第二个测试世界"));
    mockLauncher.selectedInstance = mockLauncher.data.instances[1];
    await render();
    const outgoing = container.querySelector(".vx-home__title-line[data-swap='out']");
    const incoming = container.querySelector(".vx-home__title-line[data-swap='in']");
    expect(outgoing?.textContent).toBe("合成测试世界");
    expect(incoming?.textContent).toBe("第二个测试世界");
    // Both stand on the last line, so a name of another length moves neither.
    expect(getComputedStyle(incoming!).alignSelf).toBe("end");
    // Both CSS fades have ended, but the first pair of spans still exists.
    await act(async () => vi.advanceTimersByTime(220));
    mockLauncher.data.instances.push(instance("fixture-c", "C"));
    mockLauncher.selectedInstance = mockLauncher.data.instances[2];
    await render();
    const nextOut = container.querySelector(".vx-home__title-line[data-swap='out']");
    const nextIn = container.querySelector(".vx-home__title-line[data-swap='in']");
    expect(nextOut?.textContent).toBe("第二个测试世界");
    expect(nextIn?.textContent).toBe("C");
    expect(nextOut).not.toBe(outgoing);
    expect(nextIn).not.toBe(incoming);
    await act(async () => vi.advanceTimersByTime(100));
    expect(nextOut?.isConnected).toBe(true);
    await act(async () => vi.advanceTimersByTime(200));
    expect(container.querySelector(".vx-home__title-line[data-swap='out']")).toBeNull();
  });

  it("lets the visible title finish fading before the next swap starts", async () => {
    vi.useFakeTimers();
    await render();
    mockLauncher.selectedInstance = instance("fixture-b", "B");
    await render();
    const outgoing = container.querySelector(".vx-home__title-line[data-swap='out']");
    await act(async () => vi.advanceTimersByTime(20));
    mockLauncher.selectedInstance = instance("fixture-c", "C");
    await render();
    expect(outgoing?.isConnected).toBe(true);
    expect(outgoing?.textContent).toBe("合成测试世界");
    expect(container.querySelector(".vx-home__title-line[data-swap='in']")?.textContent).toBe("B");
    await act(async () => vi.advanceTimersByTime(160));
    expect(container.querySelector(".vx-home__title-line[data-swap='out']")?.textContent).toBe("B");
    expect(container.querySelector(".vx-home__title-line[data-swap='in']")?.textContent).toBe("C");
  });

  it("marks only the details that another instance changes", async () => {
    const marked = () => [...container.querySelectorAll(".vx-home__meta > li[data-changed]")].map((item) => item.textContent);
    const details = () => [...container.querySelectorAll(".vx-home__meta > li")].map((item) => item.textContent);
    await render();
    expect(marked(), "opening Home marks nothing").toEqual([]);
    const before = details();
    mockLauncher.data.instances.push(instance("fixture-b", "第二个测试世界", { loader: "quilt" }));
    mockLauncher.selectedInstance = mockLauncher.data.instances[1];
    await render();
    expect(marked()).toEqual(details().filter((detail) => !before.includes(detail)));
    expect(marked()).toEqual(["Quilt"]);
  });

  it("keeps the hotbar while a game runs and offers Launch after switching to another instance", async () => {
    const other = instance("fixture-other", "其他世界");
    mockLauncher.data.instances.push(other);
    // The other instance was the last one launched; the current one is idle.
    mockLauncher.running = [{ gameId: "other", pid: 9, versionId: "1.21.1", instanceId: "fixture-other" }];
    mockLauncher.gamePid = 9;
    mockLauncher.selectedGamePid = undefined;
    await render();
    const hotbar = container.querySelector<HTMLElement>("[data-home-hotbar]")!;
    expect(hotbar.dataset.visible).toBe("true");
    expect(hotbar.hasAttribute("inert")).toBe(false);
    expect(container.querySelector(".vx-launch-console__content:not([inert])")?.textContent).toContain("启动游戏");
    expect(container.textContent).toContain("另一个实例正在运行");
  });

  it("shows another running instance with a Show action instead of launching it", async () => {
    const other = instance("fixture-other", "其他世界");
    mockLauncher.data.instances.push(other);
    mockLauncher.running = [{ gameId: "other", pid: 9, versionId: "1.21.1", instanceId: "fixture-other" }];
    const onOpenInstance = vi.fn();
    await render({ onOpenInstance });
    expect(container.textContent).toContain("另一个实例正在运行");
    const show = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(button => button.textContent === "查看")!;
    await act(async () => show.click());
    expect(onOpenInstance).toHaveBeenCalledWith("fixture-other");
  });

  it("opens the folder of a running instance that is not in the shown one before its details", async () => {
    mockLauncher.config = { ...mockLauncher.config, gameDirectory: "C:\\Games\\Main", gameFolders: [
      { path: "C:\\Games\\Main", label: "Main", active: true }, { path: "D:\\Games\\Packs", label: "Packs", active: false },
    ] };
    mockLauncher.running = [{ gameId: "other", pid: 9, versionId: "Pack", instanceId: "elsewhere", gameDirectory: "D:\\Games\\Packs\\versions\\Pack" }];
    const onOpenInstance = vi.fn();
    await render({ onOpenInstance });
    const show = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(button => button.textContent === "查看")!;
    await act(async () => show.click());
    expect(command).toHaveBeenCalledWith("set_active_game_folder", { path: "D:\\Games\\Packs" });
    expect(mockLauncher.reload).toHaveBeenCalledBefore(onOpenInstance);
    expect(onOpenInstance).toHaveBeenCalledWith("elsewhere");
  });

  it("drafts a question about the instance that crashed without granting a repair", async ({ onTestFinished }) => {
    lumen.configured = true;
    onTestFinished(() => { lumen.configured = false; });
    const other = instance("aurora", "Aurora");
    mockLauncher.data.instances.push(other);
    mockLauncher.selectedInstance = other;
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: other.id } };
    await render();
    const ask = [...container.querySelectorAll<HTMLButtonElement>(".vx-home__dock-notice button")]
      .find(button => button.textContent === "让 Lumen 分析");
    await act(async () => ask!.click());
    expect(lumen.openLumen.mock.calls[0][0]).toMatchObject({ instanceId: other.id, instanceName: "Aurora" });
    for (const field of ["autoSend", "crashInstanceId"]) expect(lumen.openLumen.mock.calls[0][0]).not.toHaveProperty(field);
  });

  it("shows another instance's crash in the dock only once the dock shows that instance", async () => {
    const other = instance("fixture-other", "其他世界");
    mockLauncher.data.instances.push(other);
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-other", name: "其他世界" } };
    const onOpenInstance = vi.fn();
    await render({ onOpenInstance });
    // The card does not name the game, so the dock of another instance leaves it to the notification.
    expect(container.querySelector(".vx-home__dock-notice")).toBeNull();
    mockLauncher.selectedInstance = other;
    await render({ onOpenInstance });
    const button = (text: string) => Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-home__dock-notice button")).find(item => item.textContent === text);
    await act(async () => button("打开崩溃报告")!.click());
    expect(onOpenInstance).toHaveBeenCalledWith("fixture-other", "logs", true);
  });

  it("shows no crash card for a crash that names no instance", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, name: "合成测试世界" } };
    await render();
    expect(container.querySelector(".vx-home__dock-notice")).toBeNull();
  });

  it("announces an automatic restart in the Home status line without a crash notice", async () => {
    mockLauncher.preparing = true;
    mockLauncher.startingAgain = true;
    await render();
    expect(container.querySelector(".vx-launch-console__status-line [role=status]")?.textContent).toBe("正在重新启动游戏…");
    expect(container.querySelector(".vx-home__dock-notice")).toBeNull();
  });

  it("explains a crash while the graphics library loads and starts the same instance again", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: -1073741819, instanceId: "fixture-world", hint: "graphicsLibraryRace" } };
    mockLauncher.logs = [{ level: "error", message: "java.lang.Exception: fixture", timestamp: "2026-12-05T12:00:00Z" }];
    await render();
    const notice = container.querySelector<HTMLElement>(".vx-home__dock-notice")!;
    expect(notice.textContent).toContain("游戏在加载图形库时停止了");
    expect(notice.textContent).not.toContain("java.lang.Exception: fixture");
    const again = Array.from(notice.querySelectorAll<HTMLButtonElement>("button")).find(item => item.textContent === "重新启动")!;
    await act(async () => again.click());
    expect(mockLauncher.launch).toHaveBeenCalledTimes(1);
  });

  it.each(["重新启动", "启动游戏"])("retires the dock crash on %s and hands focus to Cancel", async label => {
    vi.useFakeTimers();
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { instanceId: "fixture-world", hint: "graphicsLibraryRace" } };
    mockLauncher.dismissNotice = vi.fn(() => { mockLauncher.notice = null; });
    await render();
    const start = [...dock().querySelectorAll("button")].find(button => button.textContent === label)!;
    await act(async () => { start.focus(); start.click(); });
    expect(mockLauncher.launch).toHaveBeenCalledOnce();
    // The new launch can issue its own notice before it returns.
    expect(mockLauncher.dismissNotice).toHaveBeenCalledBefore(vi.mocked(mockLauncher.launch));
    mockLauncher.preparing = true;
    await render();
    expect.soft(dock().querySelector(".vx-home__dock-notice")).toBeNull();
    expect(document.activeElement).toBe(dock().querySelector('[data-launch-action="preparing"]'));
  });

  it("leaves other crashes alone when launching the docked instance", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { instanceId: "fixture-other" } };
    await render();
    await act(async () => dock().querySelector<HTMLButtonElement>("[data-launch-primary]")!.click());
    expect(mockLauncher.launch).toHaveBeenCalledOnce();
    expect(mockLauncher.dismissNotice).not.toHaveBeenCalled();
  });

  it("offers no new start from the notice while a game runs", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: -1073741819, instanceId: "fixture-world", hint: "graphicsLibraryRace" } };
    mockLauncher.running = [{ gameId: "other", pid: 9, versionId: "1.21.1", instanceId: "fixture-other", gameDirectory: "C:\\SyntheticFixture\\other" }];
    await render();
    const labels = () => Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-home__dock-notice button")).map(item => item.textContent);
    expect(container.querySelector(".vx-home__dock-notice")?.textContent).toContain("游戏在加载图形库时停止了");
    expect(labels()).not.toContain("重新启动");
  });

  it("copies the localized Aurora output loss count with the crash tail", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    mockLauncher.logs = [
      { level: "warn", message: "", timestamp: "", output: { skipped: 7, pageFailed: true } },
      { level: "game", message: "Aurora", timestamp: "" },
    ];
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    await render();
    const copy = Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-home__dock-notice button")).find(item => item.textContent === "复制日志")!;
    await act(async () => copy.click());
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining("跳过了 7 行"));
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining("不完整"));
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining("[game] Aurora"));
  });

  it("says whether the crash log reached the clipboard", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    mockLauncher.logs = [{ level: "game", message: "[main/ERROR]: Stock failure", timestamp: "2026-12-05T12:00:00Z" }];
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    await render();
    const copy = Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-home__dock-notice button")).find(item => item.textContent === "复制日志")!;
    expect(container.querySelector(".vx-home__dock-notice")?.textContent).toContain("Stock failure");
    await act(async () => copy.click());
    expect(writeText).toHaveBeenCalledWith("[game] [main/ERROR]: Stock failure");
    expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "success", message: "日志已复制。" }));
    writeText.mockRejectedValueOnce(new Error("denied"));
    await act(async () => copy.click());
    expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "error", message: expect.stringContaining("剪贴板不可用") }));
  });

  it("shows the crash Notice inside the dock and opens the log tab", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    mockLauncher.logs = [{ level: "error", message: "java.lang.Exception: fixture", timestamp: "2026-12-05T12:00:00Z" }];
    const onOpenInstance = vi.fn();
    await render({ onOpenInstance });
    const notice = container.querySelector<HTMLElement>(".vx-home__dock-notice")!;
    expect(notice.closest("[data-home-dock]")).toBe(dock());
    expect(notice.textContent).toContain("游戏异常退出（退出码 1）");
    expect(notice.textContent).toContain("java.lang.Exception: fixture");
    const open = Array.from(notice.querySelectorAll<HTMLButtonElement>("button")).find(button => button.textContent === "打开崩溃报告")!;
    await act(async () => open.click());
    expect(onOpenInstance).toHaveBeenCalledWith("fixture-world", "logs", true);
  });

  it("lets the player close the crash card, which ends its notice and leaves through the collapse", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    await render();
    const card = container.querySelector<HTMLElement>(".vx-home__dock-notice")!;
    // The collapse plays the card's exit, so the dock below glides instead of jumping.
    expect(card.closest(".vx-collapse")?.closest("[data-home-dock]")).toBe(dock());
    const close = card.querySelector<HTMLButtonElement>("button[aria-label='关闭崩溃提示']")!;
    await act(async () => close.focus());
    await act(async () => close.click());
    expect(mockLauncher.dismissNotice).toHaveBeenCalledTimes(1);
    mockLauncher.notice = null;
    await render();
    expect(container.querySelector(".vx-home__dock-notice")).toBeNull();
    // Focus does not fall to the page when its control leaves.
    expect(document.activeElement).toBe(container.querySelector("[data-launch-primary]"));
  });

  describe("patched lwjgl.dll", () => {
    const patchedGame = {
      gameId: "lwjgl-game", pid: 7, versionId: "1.21.1", instanceId: "fixture-world", gameDirectory: "C:\\SyntheticFixture\\world",
      patchedLwjgl: { version: "3.3.3", sha256: "c6e89cb7" },
    };
    const failed = (persisted: boolean) => ({
      kind: "error" as const, code: "game.crashed",
      params: { name: "合成测试世界", code: 1, instanceId: "fixture-world", requestedStop: false, patchedLwjgl: { version: "3.3.3", sha256: "c6e89cb7", persisted } },
    });
    const card = () => container.querySelector<HTMLElement>(".vx-home__dock-notice");
    const cardButtons = () => [...card()!.querySelectorAll<HTMLButtonElement>("button")];

    async function renderWithNote() {
      const { PatchedLwjglProvider } = await import("../lwjgl/PatchedLwjgl");
      const i18n = createLauncherI18n("zh-CN", "zh-CN");
      await i18n.initPromise;
      await act(async () => {
        root.render(createElement(I18nextProvider, { i18n }, createElement(PatchedLwjglProvider, null,
          createElement(HomePage, { onOpenInstance: vi.fn() }))));
      });
    }

    beforeEach(() => {
      mockLauncher.markPatchedLwjglNoticeShown = vi.fn(async () => ({ ...mockLauncher.config, patchedLwjglNoticeShown: true }));
      Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function (this: HTMLDialogElement) { this.open = true; } });
      commandMock.mockImplementation(async (name) => name === "get_patched_lwjgl_info"
        ? { dataFolder: "C:\\Fixture\\patched-lwjgl", sourceUrl: "https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl", versions: [] }
        : null);
    });

    it("tells in the dock, once, that the docked instance's start used the patched file", async () => {
      mockLauncher.running = [patchedGame];
      await renderWithNote();
      expect(card()?.closest("[data-home-dock]")).toBe(dock());
      expect(card()?.textContent).toContain("这次启动用了修补的 lwjgl.dll");
      expect(card()?.textContent).toContain("游戏本身没有被修改");
      expect(card()?.getAttribute("role")).toBe("status");

      await act(async () => cardButtons().find(button => button.textContent === "了解详情")!.click());
      expect(document.querySelector("dialog[open] h2")?.textContent).toBe("Voxelight 修补的 lwjgl.dll");

      await act(async () => card()!.querySelector<HTMLButtonElement>("button[aria-label='关闭这条说明']")!.click());
      expect(card()).toBeNull();
    });

    it.each(["running", "preparing"])("returns focus to the live %s action after closing the note", async phase => {
      vi.useFakeTimers();
      if (phase === "preparing") await renderWithNote();
      mockLauncher.running = [patchedGame];
      mockLauncher.selectedRunningGame = patchedGame;
      mockLauncher.preparing = phase === "preparing";
      await renderWithNote();
      if (mockLauncher.preparing) expect(dock().querySelector("[inert] [data-launch-primary]")).not.toBeNull();
      const close = card()!.querySelector<HTMLButtonElement>("button[aria-label='关闭这条说明']")!;
      await act(async () => { close.focus(); close.click(); });
      expect(card()).toBeNull();
      expect(document.activeElement).toBe(dock().querySelector(`[data-launch-action="${phase}"]`));
    });

    it("leaves another instance's patched start to its toast", async () => {
      mockLauncher.running = [{ ...patchedGame, instanceId: "fixture-other" }];
      await renderWithNote();
      expect(card()).toBeNull();
      expect(mockLauncher.markPatchedLwjglNoticeShown).not.toHaveBeenCalled();
    });

    it("explains a failed load in the crash card and starts again when the instance now keeps the original", async () => {
      mockLauncher.notice = failed(true);
      mockLauncher.logs = [{ level: "error", message: "java.lang.UnsatisfiedLinkError: fixture", timestamp: "2026-12-16T12:00:00Z" }];
      await renderWithNote();
      expect(card()?.textContent).toContain("游戏异常退出（退出码 1）");
      expect(card()?.textContent).toContain("Voxelight 修补的 lwjgl.dll 似乎没能加载，之后启动这个实例会改用原版文件。");
      expect(card()?.textContent).not.toContain("UnsatisfiedLinkError");
      const labels = cardButtons().map(button => button.textContent);
      expect(labels).toEqual(expect.arrayContaining(["重新启动", "打开崩溃报告", "了解详情"]));
      await act(async () => cardButtons().find(button => button.textContent === "重新启动")!.click());
      expect(mockLauncher.launch).toHaveBeenCalledTimes(1);
    });

    it("promises no saved change when the launcher saved none", async () => {
      mockLauncher.notice = failed(false);
      mockLauncher.running = [{ ...patchedGame, gameId: "next-game" }];
      await renderWithNote();
      expect(card()?.textContent).toContain("Voxelight 修补的 lwjgl.dll 似乎没能加载；如果再次发生，可以在“设置 → Java”中关闭它。");
      expect(card()?.textContent).not.toContain("这次启动用了");
      expect(cardButtons().map(button => button.textContent)).not.toContain("重新启动");
    });
  });

  it("names the cause on the crash card once the launcher's own rules found one", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    mockLauncher.logs = [{ level: "error", message: "java.lang.Exception: fixture", timestamp: "2026-12-05T12:00:00Z" }];
    const answers: ((value: unknown) => void)[] = [];
    const answer = (value: unknown) => answers.at(-1)!(value);
    commandMock.mockImplementation(name => name === "diagnose_instance" ? new Promise(resolve => { answers.push(resolve); }) : Promise.resolve(null));
    await render();
    const notice = () => container.querySelector<HTMLElement>(".vx-home__dock-notice")!;
    expect(notice().textContent).toContain("java.lang.Exception: fixture");
    await act(async () => answer({ kind: "mods", topic: "modFailed", excerpt: "", reviewHash: "x", finding: { cause: "modFailed", subject: "Iris" } }));
    expect(notice().querySelector(".vx-home__crash-cause")?.textContent).toBe("Iris 出错");
    expect(notice().textContent).toContain("更新 Iris");
    expect(notice().textContent).not.toContain("java.lang.Exception");
    // A new crash starts over: the earlier cause must not stand in for it.
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 2, instanceId: "fixture-world" } };
    await render();
    expect(notice().textContent).not.toContain("Iris");
    await act(async () => answer({ kind: "unknown", topic: "unknown", excerpt: "", reviewHash: "x" }));
    expect(notice().querySelector(".vx-home__crash-cause")).toBeNull();
    // The check of an earlier crash can take longer than the next crash.
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 3, instanceId: "fixture-world" } };
    await render();
    const late = answers.at(-1)!;
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 4, instanceId: "fixture-world" } };
    await render();
    await act(async () => late({ kind: "mods", topic: "modFailed", excerpt: "", reviewHash: "x", finding: { cause: "modFailed", subject: "Iris" } }));
    expect(notice().querySelector(".vx-home__crash-cause")).toBeNull();
  });

  it("names the file or option that the crash card asks to change", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    for (const [topic, subject] of [["brokenJar", "half.jar"], ["javaOption", "-XX:+UseShenandoahGC"], ["brokenConfig", "sodium-options.json"]]) {
      commandMock.mockImplementation(async name => name === "diagnose_instance"
        ? { kind: "mods", topic, excerpt: "", reviewHash: "x", finding: { cause: topic, subject, file: subject, detail: "Sodium" } } : null);
      mockLauncher.notice = { ...mockLauncher.notice! };
      await render();
      expect(container.querySelector(".vx-home__dock-notice")!.textContent!.split(subject)).toHaveLength(2);
    }
  });

  it("leaves the launcher's own exit line out of the crash Notice", async () => {
    mockLauncher.notice = { kind: "error", code: "game.crashed", params: { code: 1, instanceId: "fixture-world" } };
    const exitLine = { level: "error" as const, message: "Minecraft PID 4812 已退出，退出码 Some(1)", timestamp: "2026-12-05T12:00:01Z" };
    mockLauncher.logs = [{ level: "error", message: "java.lang.Exception: fixture", timestamp: "2026-12-05T12:00:00Z" }, exitLine];
    await render();
    const notice = () => container.querySelector<HTMLElement>(".vx-home__dock-notice")!;
    expect(notice().textContent).toContain("java.lang.Exception: fixture");
    mockLauncher.logs = [exitLine];
    await render();
    expect(notice().textContent).not.toContain("PID");
  });

  it("shows an honest empty state and opens the create dialog", async () => {
    mockLauncher.data.instances = [];
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersion = undefined;
    mockLauncher.selectedVersionId = "";
    await render();
    expect(container.querySelector("h1")?.textContent).toBe("开始");
    // The two create/import dialogs and the launcher import dialog stay mounted
    // while closed, each with its own heading. This assertion is about the one
    // heading of the empty state itself, not every heading in the container.
    expect(container.querySelectorAll(".vx-home__empty h2")).toHaveLength(1);
    expect(container.textContent).toContain("暂无实例");
    const emptyDescription = container.querySelector<HTMLElement>(".vx-home__empty > p");
    expect(emptyDescription?.textContent).toContain("创建实例后才能启动游戏。");
    const emptyActions = container.querySelector<HTMLElement>(".vx-home__empty-actions")!;
    expect(emptyDescription!.compareDocumentPosition(emptyActions) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const create = Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-home__empty-actions button"))
      .find((button) => button.textContent?.includes("创建实例"))!;
    await act(async () => create.click());
    expect(container.querySelector("dialog")!.open).toBe(true);
  });

  it("offers the three empty actions in primary, secondary and ghost order and opens the launcher import", async () => {
    mockLauncher.data.instances = [];
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersion = undefined;
    mockLauncher.selectedVersionId = "";
    mockLauncher.config = { ...defaults, gameDirectory: "E:\\Fixture\\Voxelight", gameFolders: [] };
    mockLauncher.data.config = mockLauncher.config;
    await render();
    const actions = [...container.querySelectorAll<HTMLButtonElement>(".vx-home__empty-actions button")];
    expect(actions.map(button => button.textContent?.trim())).toEqual(["创建实例", "导入整合包", "导入已有游戏…"]);
    expect(actions.map(button => button.dataset.variant)).toEqual(["primary", "secondary", "ghost"]);
    await act(async () => actions[2].click());
    await act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve(); });
    expect(container.querySelector<HTMLDialogElement>(".vx-launcher-import-dialog")?.open).toBe(true);
    expect(commandMock).toHaveBeenCalledWith("list_launcher_sources");
  });

  it("offers Open Library in an empty active folder instead of the launcher import", async () => {
    mockLauncher.data.instances = [];
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersion = undefined;
    mockLauncher.selectedVersionId = "";
    mockLauncher.config = {
      ...defaults,
      gameDirectory: "C:\\Library\\Empty",
      gameFolders: [
        { path: "C:\\Library\\Empty", label: "Empty", active: true },
        { path: "C:\\Library\\Full", label: "Full", active: false },
      ],
    };
    mockLauncher.data.config = mockLauncher.config;
    const onOpenLibrary = vi.fn();
    await render({ onOpenLibrary });
    expect(container.textContent).toContain("这个游戏文件夹还是空的");
    const open = Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-home__empty-actions button"))
      .find(button => button.textContent === "打开游戏库")!;
    await act(async () => open.click());
    expect(onOpenLibrary).toHaveBeenCalledOnce();
  });

  it("offers Refresh, not an install, while the folder's drive is disconnected", async () => {
    mockLauncher.config = {
      ...defaults,
      gameDirectory: "E:\\Games",
      gameFolders: [
        { path: "E:\\Games", label: "Portable", active: true, available: false },
        { path: "C:\\Library\\Full", label: "Full", active: false, available: true },
      ],
    };
    mockLauncher.data.config = mockLauncher.config;
    const onOpenLibrary = vi.fn();
    await render({ onOpenLibrary });
    const empty = container.querySelector(".vx-home__empty")!;
    expect(empty.textContent).toContain("驱动器未连接");
    expect(empty.textContent).not.toContain("创建实例");
    const buttons = Array.from(empty.querySelectorAll<HTMLButtonElement>("button"));
    expect(buttons.map(button => button.textContent)).toEqual(["刷新", "打开游戏库"]);
    const reloads = vi.mocked(mockLauncher.reload).mock.calls.length;
    await act(async () => buttons[0].click());
    expect(mockLauncher.reload).toHaveBeenCalledTimes(reloads + 1);
    await act(async () => buttons[1].click());
    expect(onOpenLibrary).toHaveBeenCalledOnce();
  });

  it("shows the default character without a visible caption when no account is selected", async () => {
    mockLauncher.activeAccount = undefined;
    mockLauncher.accountAppearance = {
      ...mockLauncher.accountAppearance,
      skinUrl: undefined,
      capeUrl: undefined,
      hasAccountSkin: false,
    };
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')).not.toBeNull();
    expect(container.querySelector(".vx-home__preview-source")).toBeNull();
    expect(container.textContent).not.toContain("默认角色预览");
    expect(container.querySelector(".vx-home__character-panel")?.getAttribute("aria-label")).toBe("默认角色预览");
  });

  it("says which character it is reading when no account is selected", async () => {
    mockLauncher.activeAccount = undefined;
    mockLauncher.accountAppearance = { ...mockLauncher.accountAppearance, skinUrl: undefined, capeUrl: undefined, hasAccountSkin: false };
    defaultSkinMock.mockReturnValue({
      skin: { id: "steve", name: "Steve", dataUrl: "", model: "classic", isFallback: true },
      loading: true,
      error: "",
      refresh: vi.fn(),
    });
    await render();
    const placeholder = container.querySelector(".vx-character-placeholder")!;
    expect(placeholder.textContent).toBe("正在读取默认角色…");
    expect(placeholder.hasAttribute("data-loading")).toBe(true);
  });

  it("keeps the scene and character static in lite effects mode", async () => {
    mockEffects = "lite";
    await render();
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-paused")).toBe("true");
    expect(container.querySelector('[data-testid="character-canvas"]')?.getAttribute("data-freeze")).toBe("true");
    // The Lite dock is opaque rather than glass.
    const css = readFileSync("src/features/home/home.css", "utf8");
    expect(css).toContain('[data-effects="lite"] .vx-home__dock');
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
    expect(live!.querySelector("button")).toBeNull();
    const retry = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("重试默认预览"))!;
    await act(async () => retry.click());
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("keeps the console and hotbar inert during cold intro pending/word/world", async () => {
    const { publishIntroStage } = await import("../../components/world/introStage");
    try {
      for (const stage of ["pending", "word", "world"] as const) {
        await act(async () => publishIntroStage(stage, "cold"));
        await render();
        expect(container.querySelector(".vx-home__identity")?.hasAttribute("inert")).toBe(true);
        expect(container.querySelector(".vx-home__dock-wrap")?.hasAttribute("inert")).toBe(true);
        expect(container.querySelector("[data-home-hotbar]")?.hasAttribute("inert")).toBe(true);
      }
      for (const [stage, mode] of [["console", "cold"], ["skip", "cold"], ["off", null], ["word", "replay"]] as const) {
        await act(async () => publishIntroStage(stage, mode));
        await render();
        expect(container.querySelector(".vx-home__identity")?.hasAttribute("inert")).toBe(false);
        expect(container.querySelector(".vx-home__dock-wrap")?.hasAttribute("inert")).toBe(false);
      }
    } finally {
      await act(async () => publishIntroStage("off", null));
    }
  });

  it("reveals the animation pill only after a 120 ms dwell inside the character panel", async () => {
    vi.useFakeTimers();
    await render();
    const pill = () => container.querySelector<HTMLElement>(".vx-home-animation-selector")!;
    const charCol = () => container.querySelector<HTMLElement>(".vx-home__char-col")!;
    const panel = () => container.querySelector<HTMLElement>(".vx-home__character-panel")!;
    expect(pill().dataset.visible).toBe("false");
    await act(async () => charCol().dispatchEvent(new MouseEvent("pointermove", { bubbles: true })));
    await act(async () => vi.advanceTimersByTime(500));
    expect(pill().dataset.visible).toBe("false");
    await act(async () => vi.advanceTimersByTime(600));
    await act(async () => panel().dispatchEvent(new MouseEvent("pointermove", { bubbles: true })));
    await act(async () => vi.advanceTimersByTime(119));
    expect(pill().dataset.visible).toBe("false");
    await act(async () => vi.advanceTimersByTime(1));
    expect(pill().dataset.visible).toBe("true");
    await act(async () => panel().dispatchEvent(new MouseEvent("pointerout", { bubbles: true, relatedTarget: document.body })));
    await act(async () => vi.advanceTimersByTime(400));
    expect(pill().dataset.visible).toBe("false");
  });

  it("Aurora dispatches FX-12 only for a confirmed different instance and never in lite or reduced motion", async () => {
    const { WORLD_GLYPH_EVENT, WORLD_GLYPH_INTERRUPT_EVENT } = await import("../../components/world/glyphConstellation");
    mockLauncher.data.instances = [
      instance("inst-vanilla", "Vanilla", { loader: "vanilla" }),
      instance("inst-neoforge", "NeoForge Pack", { loader: "neoforge", iconPath: "pack.png" }),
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
      await chooseViaPicker("inst-neoforge");
      expect(glyphs).toEqual([]);
      mockLauncher.selectedInstance = mockLauncher.data.instances[1];
      await render();
      expect(glyphs).toEqual(["neoforge"]);
      // Re-selecting the current instance does not trigger.
      await chooseViaPicker("inst-neoforge");
      expect(glyphs).toEqual(["neoforge"]);
      // Launching interrupts the constellation immediately.
      await act(async () => container.querySelector<HTMLButtonElement>("[data-launch-primary]")!.click());
      expect(interrupts).toBeGreaterThanOrEqual(1);

      mockEffects = "lite";
      await render();
      await chooseViaPicker("inst-vanilla");
      mockLauncher.selectedInstance = mockLauncher.data.instances[0];
      await render();
      expect(glyphs).toEqual(["neoforge"]);

      mockEffects = "full";
      mockReducedMotion = true;
      await render();
      await chooseViaPicker("inst-neoforge");
      mockLauncher.selectedInstance = mockLauncher.data.instances[1];
      await render();
      expect(glyphs).toEqual(["neoforge"]);
    } finally {
      window.removeEventListener(WORLD_GLYPH_EVENT, onGlyph);
      window.removeEventListener(WORLD_GLYPH_INTERRUPT_EVENT, onInterrupt);
    }
  });

  it("keeps the platform busy label out of a completed or unrelated transfer", async () => {
    mockLauncher.progress = {
      taskId: "launch-fixture", operation: "launch", stage: "assets", completed: 37, total: 100,
      bytesCompleted: 37, bytesTotal: 100, message: "old transfer", versionId: "1.20.1",
    };
    await render();
    expect(container.querySelector("[data-launch-primary]")?.textContent).toContain("启动游戏");
    expect(container.querySelector('[role="progressbar"]')).toBeNull();
  });

  it("rests on return to Home while a game runs, walks for a second launch and cues only that launch", async () => {
    vi.useFakeTimers();
    mockLauncher.running = [{ gameId: "other", pid: 9, versionId: "1.21.1", instanceId: "other" }];
    mockLauncher.gamePid = 9;
    mockLauncher.lastLaunchedGameId = "other";
    await render();
    const character = () => container.querySelector<HTMLElement>('[data-testid="character-canvas"]')!;
    // A running game keeps the GPU: the character rests instead of walking.
    expect(character().dataset.animation).toBe("idle");
    expect(character().dataset.paused).toBe("true");
    mockLauncher.preparing = true;
    await render();
    expect(character().dataset.animation).toBe("walk");
    expect(character().dataset.paused).toBe("false");
    await act(async () => vi.advanceTimersByTime(3000));
    expect(character().dataset.animation).toBe("walk");
    expect(overturePlay).not.toHaveBeenCalled();
    mockLauncher.preparing = false;
    mockLauncher.gamePid = mockLauncher.selectedGamePid = 42;
    mockLauncher.lastLaunchedGameId = "new-game";
    await render();
    expect(overturePlay).toHaveBeenCalledExactlyOnceWith({ id: "game-launched-new-game", kind: "game-launched", soundDelayMs: 0 });
    expect(character().dataset.animation).toBe("walk");
    await act(async () => vi.advanceTimersByTime(1499));
    expect(character().dataset.paused).toBe("false");
    await act(async () => vi.advanceTimersByTime(1));
    expect(character().dataset.animation).toBe("idle");
    expect(character().dataset.paused).toBe("true");
  });

  it("walks the character through a real launch and rests it after the idle delay", async () => {
    vi.useFakeTimers();
    await render();
    mockLauncher.preparing = true;
    await render();
    const character = () => container.querySelector('[data-testid="character-canvas"]')!;
    expect(character().getAttribute("data-animation")).toBe("walk");
    mockLauncher.preparing = false;
    mockLauncher.busy = "";
    mockLauncher.gamePid = mockLauncher.selectedGamePid = 42;
    await render();
    // The game starting keeps the same calm walk: no change of gait on screen.
    expect(character().getAttribute("data-animation")).toBe("walk");
    await act(async () => vi.advanceTimersByTime(1499));
    expect(character().getAttribute("data-paused")).toBe("false");
    await act(async () => vi.advanceTimersByTime(1));
    expect(character().getAttribute("data-animation")).toBe("idle");
    expect(character().getAttribute("data-paused")).toBe("true");
    mockLauncher.gamePid = mockLauncher.selectedGamePid = undefined;
    await render();
    expect(character().getAttribute("data-paused")).toBe("false");
  });
});
