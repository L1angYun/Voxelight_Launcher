// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Instance } from "../../lib/launcher";
import type { LauncherContextValue } from "../../app/controller/types";
import { resetViewState } from "../../app/viewState";
import { ConfirmProvider } from "../../components/ui/ConfirmDialog";
import { InstanceIconCacheProvider } from "../../components/InstanceIcon";
import { LibraryPage } from "./LibraryPage";
import { isolatedStylesheetCss } from "../../test/isolatedStylesheetCss";

vi.mock("../../lib/launcher", async (original) => ({ ...await original<typeof import("../../lib/launcher")>(), command: vi.fn(), desktop: true }));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({
    effects: appearanceState.effects,
    reducedMotion: appearanceState.reducedMotion,
    reducedTransparency: appearanceState.reducedTransparency,
    highContrast: appearanceState.highContrast,
  }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => (
    <div className={`vx-glass-surface ${className ?? ""}`}>{children}</div>
  ),
}));
vi.mock("../../visual/overture/OvertureProvider", () => ({ useOverture: () => ({ play: vi.fn() }) }));

const drawerCssRaw = readFileSync(join(process.cwd(), "src/features/library/instance-detail-drawer.css"), "utf8");
const css = [
  "src/features/library/library-grid.css",
  "src/features/library/instance-detail.css",
  "src/features/library/instance-detail-drawer.css",
].map((path) => isolatedStylesheetCss(readFileSync(path, "utf8"), ["features", "overrides"])).join("\n");

const commandMock = vi.mocked(command);
let launcher: LauncherContextValue;
let root: Root;
let main: HTMLElement;
let container: HTMLDivElement;
let style: HTMLStyleElement;
let appearanceState: {
  effects: "full" | "lite";
  reducedMotion: boolean;
  reducedTransparency: boolean;
  highContrast: boolean;
};

function makeInstance(id: string, name: string, lastPlayed?: string): Instance {
  return {
    id,
    name,
    versionId: "1.21.1",
    gameDirectory: `C:\\Fixtures\\${id}`,
    createdAt: "2026-11-03T08:00:00Z",
    lastPlayed,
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
  };
}

const alpha = makeInstance("alpha", "Alpha World", "2026-11-05T08:00:00Z");
const beta = makeInstance("beta", "Beta World", "2026-11-04T08:00:00Z");
const gamma = makeInstance("gamma", "Gamma World", "2026-11-03T08:00:00Z");

function fixture(): LauncherContextValue {
  const data = {
    config: { ...defaults },
    accounts: [],
    instances: [{ ...alpha }, { ...beta }, { ...gamma }],
    installedVersions: [{ id: "1.21.1", type: "release", installed: true, launchable: true, javaMajor: 21 }],
    capabilities: {},
  };
  return {
    bootstrapped: true,
    data,
    config: data.config,
    manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [] },
    activeAccount: undefined,
    accountAppearance: {
      profile: null,
      setProfile: vi.fn(),
      skinUrl: undefined,
      model: "auto",
      capeUrl: undefined,
      hasAccountSkin: false,
      loading: false,
      error: "",
      refresh: vi.fn(),
    },
    selectedInstance: data.instances[0],
    selectedVersion: data.installedVersions[0],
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

async function render(props: { navResetTick?: number; detailPresentation?: "drawer" | "page" } = {}) {
  const i18n = createLauncherI18n("zh-CN", "zh-CN");
  await i18n.initPromise;
  await act(async () =>
    root.render(
      <I18nextProvider i18n={i18n}>
        <ConfirmProvider>
          <InstanceIconCacheProvider>
            <LibraryPage navResetTick={props.navResetTick} detailPresentation={props.detailPresentation} />
          </InstanceIconCacheProvider>
        </ConfirmProvider>
      </I18nextProvider>,
    ),
  );
}

function cardButton(id: string) {
  return container.querySelector<HTMLButtonElement>(`[data-instance-id="${id}"] .vx-instance-card__select`)!;
}

async function openCard(id: string) {
  const trigger = cardButton(id);
  await act(async () => {
    trigger.focus();
    trigger.click();
  });
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetViewState();
  launcher = fixture();
  appearanceState = {
    effects: "full",
    reducedMotion: false,
    reducedTransparency: false,
    highContrast: false,
  };
  window.history.replaceState(null, "", "/");
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
    if (["list_local_resources", "list_worlds", "list_screenshots"].includes(name)) return [];
    if (name === "get_resource_context") return { gameVersion: "1.21.1", loader: null };
    return null;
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
  main = document.createElement("main");
  main.className = "vx-app-main vx-glass-provider";
  main.id = "main-content";
  container = document.createElement("div");
  main.append(container);
  document.body.append(main);
  root = createRoot(container);
  style = document.createElement("style");
  style.textContent = css;
  document.head.append(style);
});

afterEach(() => {
  act(() => root.unmount());
  main.remove();
  style.remove();
  window.history.replaceState(null, "", "/");
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("InstanceDetailDrawer (FX-14)", () => {
  it("opens as a right-side spatial depth drawer, makes the background list inert, and preserves list scroll", async () => {
    await render();
    main.scrollTop = 360;
    await openCard("alpha");

    const stage = container.querySelector<HTMLElement>(".vx-library-stage")!;
    const layer = container.querySelector<HTMLElement>(".vx-detail-drawer-layer")!;
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const heading = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;

    expect(stage.hasAttribute("inert")).toBe(true);
    expect(stage.dataset.drawerRecessed).toBe("true");
    expect(main.scrollTop).toBe(360);
    expect(layer.dataset.state).toBe("open");
    expect(drawer.getAttribute("role")).toBe("dialog");
    expect(drawer.getAttribute("aria-modal")).toBe("true");
    expect(drawer.getAttribute("aria-labelledby")).toBe(heading.id);
    expect(heading.textContent).toBe("Alpha World");
    expect(document.activeElement).toBe(heading);
  });

  it("switches instances seamlessly with ArrowDown and ArrowUp in the same mounted drawer and resets drawer scroll", async () => {
    await render();
    await openCard("alpha");

    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const scrollBox = container.querySelector<HTMLElement>(".vx-detail-drawer__scroll")!;
    const heading = () => drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
    const live = drawer.querySelector<HTMLElement>('[aria-live="polite"]')!;

    scrollBox.scrollTop = 280;
    await act(async () => {
      heading().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(container.querySelector(".vx-detail-drawer")).toBe(drawer);
    expect(heading().textContent).toBe("Beta World");
    expect(scrollBox.scrollTop).toBe(0);
    expect(live.textContent).toContain("Beta World");

    await act(async () => {
      heading().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(heading().textContent).toBe("Gamma World");

    // Clamped at the last item.
    await act(async () => {
      heading().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(heading().textContent).toBe("Gamma World");

    await act(async () => {
      heading().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(heading().textContent).toBe("Beta World");
  });

  it("ignores ArrowUp/ArrowDown when focus is in the horizontal tab strip or a text input", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;

    const firstTab = drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="overview"]')!;
    await act(async () => {
      firstTab.focus();
      firstTab.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(drawer.querySelector(".vx-detail-header h1")?.textContent).toBe("Alpha World");

    await act(async () => {
      drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!.click();
    });
    const nameInput = drawer.querySelector<HTMLInputElement>("#instance-name")!;
    await act(async () => {
      nameInput.focus();
      nameInput.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(drawer.querySelector(".vx-detail-header h1")?.textContent).toBe("Alpha World");
  });

  it("closes on Escape and returns focus to the triggering card even after switching instances inside the drawer", async () => {
    vi.useFakeTimers();
    await render();
    main.scrollTop = 240;
    await openCard("alpha");

    const heading = () => container.querySelector<HTMLElement>(".vx-detail-header h1")!;
    await act(async () => {
      heading().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(heading().textContent).toBe("Beta World");

    await act(async () => {
      heading().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });

    const stage = container.querySelector<HTMLElement>(".vx-library-stage")!;
    expect(stage.hasAttribute("inert")).toBe(false);
    expect(main.scrollTop).toBe(240);
    expect(document.activeElement).toBe(cardButton("alpha"));
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).toBe("closing");

    // Without a transitionend (jsdom), the exit fallback unmounts two frames
    // after the exit duration.
    await act(async () => vi.advanceTimersByTimeAsync(60));
    expect(container.querySelector(".vx-detail-drawer-layer")).not.toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(140));
    expect(container.querySelector(".vx-detail-drawer-layer")).toBeNull();
  });

  it("keeps a closing drawer through slow frames until its fade ends, within a limit", async () => {
    vi.useFakeTimers();
    await render();
    for (const ends of [true, false]) {
      await openCard("alpha");
      const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
      let end!: () => void;
      const fade = { playState: "running", currentTime: 0, finished: new Promise<void>((resolve) => { end = resolve; }) };
      Object.assign(drawer, { getAnimations: () => [fade] });
      await act(async () => {
        drawer.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      });
      // Stalled frames stretch the 80 ms fade far past its wall-clock time.
      await act(async () => vi.advanceTimersByTimeAsync(900));
      expect(container.querySelector(".vx-detail-drawer-layer")).not.toBeNull();
      if (ends) {
        await act(async () => { end(); await vi.advanceTimersByTimeAsync(0); });
      } else {
        // A fade that never ends (a hidden window) still lets the drawer go.
        await act(async () => vi.advanceTimersByTimeAsync(700));
      }
      expect(container.querySelector(".vx-detail-drawer-layer")).toBeNull();
    }
  });

  it("keeps the closing drawer until its own exit transition ends", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => {
      drawer.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).toBe("closing");

    // A child's transition does not end the drawer's exit.
    const child = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
    await act(async () => child.dispatchEvent(Object.assign(new Event("transitionend", { bubbles: true }), { propertyName: "transform" })));
    expect(container.querySelector(".vx-detail-drawer-layer")).not.toBeNull();

    await act(async () => drawer.dispatchEvent(Object.assign(new Event("transitionend", { bubbles: true }), { propertyName: "transform" })));
    expect(container.querySelector(".vx-detail-drawer-layer")).toBeNull();
  });

  it("keeps the header, switcher and panel mounted across a switch, so focus never drops to the body", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const heading = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
    const panel = drawer.querySelector<HTMLElement>(".vx-detail-workspace")!;
    const overview = drawer.querySelector(".vx-overview")!;
    const next = drawer.querySelector<HTMLButtonElement>('button[aria-label="下一个实例"]')!;
    expect(document.activeElement).toBe(heading);

    await act(async () => {
      heading.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(heading.textContent).toBe("Beta World");
    expect(drawer.querySelector(".vx-detail-header h1")).toBe(heading);
    expect(drawer.querySelector(".vx-detail-workspace")).toBe(panel);
    expect(drawer.querySelector(".vx-overview")).toBe(overview);
    expect(document.activeElement).toBe(heading);

    // The chevron keeps focus while it stays enabled...
    await act(async () => {
      next.focus();
      next.click();
    });
    expect(heading.textContent).toBe("Gamma World");
    expect(drawer.querySelector('button[aria-label="下一个实例"]')).toBe(next);
    // ...and hands it to the title once it is disabled at the end of the list.
    expect(next.disabled).toBe(true);
    expect(document.activeElement).toBe(heading);
  });

  it("keeps the open tab while switching instances", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="logs"]')!.click());
    const heading = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
    await act(async () => {
      heading.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(heading.textContent).toBe("Beta World");
    expect(drawer.querySelector('[role="tab"][aria-selected="true"]')?.getAttribute("data-tab")).toBe("logs");
  });

  it.each(["content", "logs"])("keeps the %s tab when expanding to the full page", async (tab) => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => drawer.querySelector<HTMLButtonElement>(`[role="tab"][data-tab="${tab}"]`)!.click());
    await act(async () => drawer.querySelector<HTMLButtonElement>('[aria-label="打开完整页面"]')!.click());
    const page = container.querySelector(".vx-detail-page--page")!;
    expect(page.querySelector('[role="tab"][aria-selected="true"]')?.getAttribute("data-tab")).toBe(tab);
  });

  it("asks before unsaved instance settings are discarded by a switch or a close", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!.click());
    const name = drawer.querySelector<HTMLInputElement>("#instance-name")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, "Alpha Edited");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const heading = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
    const confirmDialog = () => main.querySelector<HTMLDialogElement>("dialog.vx-confirm-dialog");

    await act(async () => {
      heading.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(confirmDialog()?.open).toBe(true);
    await act(async () => confirmDialog()!.querySelector<HTMLButtonElement>("[data-confirm-cancel]")!.click());
    expect(heading.textContent).toBe("Alpha World");

    await act(async () => drawer.querySelector<HTMLElement>(".vx-detail-drawer__scrim, .vx-detail-header > button")!.click());
    expect(confirmDialog()?.open).toBe(true);
    await act(async () => confirmDialog()!.querySelector<HTMLButtonElement>("[data-confirm-cancel]")!.click());
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).toBe("open");

    await act(async () => {
      heading.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    await act(async () => confirmDialog()!.querySelector<HTMLButtonElement>("[data-confirm-accept]")!.click());
    expect(heading.textContent).toBe("Beta World");
  });

  it("drops discarded settings at once, while their section still fades out", async () => {
    Element.prototype.animate = vi.fn(() => ({ cancel: vi.fn(), finished: new Promise(() => {}) })) as never;
    try {
      await render();
      await openCard("alpha");
      const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
      await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!.click());
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 120)); });
      const name = drawer.querySelector<HTMLInputElement>("#instance-name")!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, "Alpha Edited");
        name.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="overview"]')!.click());
      await act(async () => main.querySelector<HTMLButtonElement>("dialog.vx-confirm-dialog [data-confirm-accept]")!.click());
      expect(name.isConnected, "the form is still on its way out").toBe(true);
      await act(async () => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true })); });
      expect(commandMock.mock.calls.filter(([command]) => command === "update_instance")).toEqual([]);
      expect(name.value).toBe("Alpha World");
    } finally { delete (Element.prototype as { animate?: unknown }).animate; }
  });

  it("discards back to what a save stored while the question was open", async () => {
    Element.prototype.animate = vi.fn(() => ({ cancel: vi.fn(), finished: new Promise(() => {}) })) as never;
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "update_instance") return dispatch(name, args);
      await new Promise<void>((resolve) => { finish = resolve; });
      return { ...alpha, name: "Alpha Saved" };
    });
    const updates = () => commandMock.mock.calls.filter(([name]) => name === "update_instance").length;
    const save = () => act(async () => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true })); });
    try {
      await render();
      await openCard("alpha");
      const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
      await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!.click());
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 120)); });
      const name = drawer.querySelector<HTMLInputElement>("#instance-name")!;
      const type = (value: string) => act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, value);
        name.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await type("Alpha Saved");
      await save();
      expect(updates()).toBe(1);
      await type("Alpha Later");
      await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="overview"]')!.click());
      await act(async () => finish());
      await act(async () => main.querySelector<HTMLButtonElement>("dialog.vx-confirm-dialog [data-confirm-accept]")!.click());
      expect(name.isConnected, "the form is still on its way out").toBe(true);
      expect(name.value).toBe("Alpha Saved");
      await save();
      expect(updates(), "the old values are not written over the saved ones").toBe(1);
    } finally { delete (Element.prototype as { animate?: unknown }).animate; }
  });

  it.each([true, false])("drops what was typed during a save and takes what the save stored (stored: %s)", async (stored) => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "update_instance") return dispatch(name, args);
      await new Promise<void>((resolve) => { finish = resolve; });
      if (!stored) throw { code: "internal.unexpected", params: {} };
      return { ...alpha, name: "Alpha Saved" };
    });
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!.click());
    const name = drawer.querySelector<HTMLInputElement>("#instance-name")!, before = name.value;
    const type = (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, value);
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await type("Alpha Saved");
    await act(async () => drawer.querySelector<HTMLFormElement>("form")!.requestSubmit());
    await type("Alpha Later");
    await act(async () => [...drawer.querySelectorAll<HTMLButtonElement>(".vx-detail-savebar button")].find((button) => button.type === "button")!.click());
    await act(async () => finish());
    expect(name.value).toBe(stored ? "Alpha Saved" : before);
    expect(drawer.querySelector(".vx-detail-savebar"), "nothing is left to save").toBeNull();
  });

  it("keeps a reset that follows a discard during a save", async () => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "update_instance") return dispatch(name, args);
      await new Promise<void>((resolve) => { finish = resolve; });
      return { ...alpha, screenWidth: 1280, screenHeight: 900 };
    });
    launcher.data.instances[0].screenWidth = 1280;
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!.click());
    const width = drawer.querySelector<HTMLInputElement>("#instance-width")!, height = drawer.querySelector<HTMLInputElement>("#instance-height")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(height, "900");
      height.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const press = (label: string) => act(async () => [...drawer.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === label)!.click());
    await act(async () => drawer.querySelector<HTMLFormElement>("form")!.requestSubmit());
    await press("放弃更改");
    await press("恢复启动器默认值");
    await act(async () => finish());
    expect([width.value, height.value]).toEqual(["", ""]);
  });

  it("lets a running save finish before the settings leave, and asks about what came after it", async () => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name !== "update_instance") return dispatch(name, args);
      await new Promise<void>((resolve) => { finish = resolve; });
      return { ...alpha, name: (args as { name: string }).name };
    });
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const open = (tab: string) => act(async () => drawer.querySelector<HTMLButtonElement>(`[role="tab"][data-tab="${tab}"]`)!.click());
    const name = () => drawer.querySelector<HTMLInputElement>("#instance-name");
    const type = (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name(), value);
      name()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const save = () => act(async () => drawer.querySelector<HTMLFormElement>("form")!.requestSubmit());
    const question = () => main.querySelector("dialog.vx-confirm-dialog[open]");

    await open("settings");
    await type("Alpha Saved");
    await save();
    await open("overview");
    expect(question(), "what is being saved is no loss").toBeNull();
    expect(name(), "the form waits for its save").not.toBeNull();
    await act(async () => finish());
    expect(name()).toBeNull();

    // Back to the old value during the save: still an edit that nobody saved.
    await open("settings");
    await type("Alpha Later");
    await save();
    await type("Alpha Saved");
    await open("overview");
    await act(async () => finish());
    expect(question()).not.toBeNull();
    await act(async () => main.querySelector<HTMLButtonElement>("dialog.vx-confirm-dialog [data-confirm-accept]")!.click());
    expect(name()).toBeNull();
  });

  it("builds on a saved value although the list could not be read again", async () => {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) =>
      name === "update_instance" ? { ...alpha, name: "Alpha Saved", notes: (args as { notes: string }).notes } : dispatch(name, args));
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const open = (tab: string) => act(async () => drawer.querySelector<HTMLButtonElement>(`[role="tab"][data-tab="${tab}"]`)!.click());
    const type = (selector: string, value: string) => act(async () => {
      const field = drawer.querySelector<HTMLInputElement | HTMLTextAreaElement>(selector)!;
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const save = () => act(async () => drawer.querySelector<HTMLFormElement>("form")!.requestSubmit());
    await open("settings");
    await type("#instance-name", "Alpha Saved");
    await save();
    await open("overview");
    await open("settings");
    expect(drawer.querySelector<HTMLInputElement>("#instance-name")!.value).toBe("Alpha Saved");
    await type("#instance-notes", "Aurora's world");
    await save();
    const last = commandMock.mock.calls.filter(([name]) => name === "update_instance").at(-1)![1];
    expect(last).toMatchObject({ name: "Alpha Saved", notes: "Aurora's world" });

    // Read again, the list has the last word.
    launcher.data.instances[0] = { ...alpha, name: "Alpha Elsewhere" };
    await open("overview");
    await render();
    await open("settings");
    expect(drawer.querySelector<HTMLInputElement>("#instance-name")!.value).toBe("Alpha Elsewhere");
  });

  it("stops the swap of an instance when the motion is turned off", async () => {
    const cancel = vi.fn();
    Element.prototype.animate = vi.fn(() => ({ cancel, finished: new Promise(() => {}) })) as never;
    try {
      await render();
      await openCard("alpha");
      await act(async () => {
        container.querySelector<HTMLElement>(".vx-detail-header h1")!
          .dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
      });
      expect(container.querySelector<HTMLElement>(".vx-detail-header h1")!.textContent).toBe("Beta World");
      const before = cancel.mock.calls.length;
      appearanceState.reducedMotion = true;
      await render();
      expect(cancel.mock.calls.length).toBeGreaterThan(before);
    } finally { delete (Element.prototype as { animate?: unknown }).animate; }
  });

  it("lets Tab wait for the section that a tab has just opened", async () => {
    // Keep the second press inside the same transition, even on a busy
    // runner. React must commit the new panel before the focus retry runs.
    vi.useFakeTimers();
    const finishSwitch = async () => {
      await act(async () => vi.advanceTimersByTimeAsync(100));
      await act(async () => vi.advanceTimersByTimeAsync(100));
    };
    Element.prototype.animate = vi.fn(() => ({ cancel: vi.fn(), finished: new Promise(() => {}) })) as never;
    const ownCheck = Object.getOwnPropertyDescriptor(Element.prototype, "checkVisibility");
    Element.prototype.checkVisibility = function visible() { return !this.closest("dialog:not([open])"); };
    try {
      await render();
      await openCard("alpha");
      const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
      const tab = drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="settings"]')!;
      tab.focus();
      await act(async () => tab.click());
      const press = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
      await act(async () => { tab.dispatchEvent(press); });
      expect(press.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(tab);
      // Two steps: the section changes when the first one ends.
      await finishSwitch();
      expect(drawer.querySelector('[role="tabpanel"]')!.contains(document.activeElement)).toBe(true);
      const first = document.activeElement;

      // Every press counts: two of them reach the second control.
      const overview = drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="overview"]')!;
      await act(async () => overview.click());
      await finishSwitch();
      tab.focus();
      await act(async () => tab.click());
      for (let press = 0; press < 2; press += 1) await act(async () => { tab.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })); });
      await finishSwitch();
      const panel = drawer.querySelector('[role="tabpanel"]')!;
      expect(panel.contains(document.activeElement)).toBe(true);
      expect(document.activeElement).not.toBe(first);

      // The section can be there before the first press was carried out.
      await act(async () => overview.click());
      await finishSwitch();
      const steps: (Element | null)[] = [];
      const step = () => act(async () => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })); });
      tab.focus();
      for (let press = 0; press < 2; press += 1) { await step(); steps.push(document.activeElement); }
      tab.focus();
      await act(async () => tab.click());
      await step();
      expect(document.activeElement).toBe(tab);
      drawer.querySelector(".vx-detail-workspace[inert]")!.removeAttribute("inert");
      await step();
      expect(document.activeElement).toBe(steps[1]);
    } finally {
      // Unmount may schedule a history traversal that outlives this test.
      vi.useRealTimers();
      delete (Element.prototype as { animate?: unknown }).animate;
      if (ownCheck) Object.defineProperty(Element.prototype, "checkVisibility", ownCheck);
      else delete (Element.prototype as { checkVisibility?: unknown }).checkVisibility;
    }
  });

  it("recedes the listing around its visible centre and marks the card the drawer shows", async () => {
    await render();
    await openCard("alpha");
    const stage = container.querySelector<HTMLElement>(".vx-library-stage")!;
    expect(stage.classList.contains("vx-library-page")).toBe(true);
    expect(stage.style.getPropertyValue("--vx-recess-origin")).toMatch(/^-?\d+px$/);
    expect(container.querySelector('[data-instance-id="alpha"]')?.hasAttribute("data-drawer-current")).toBe(true);

    await act(async () => {
      container.querySelector<HTMLElement>(".vx-detail-header h1")!
        .dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(container.querySelector('[data-instance-id="alpha"]')?.hasAttribute("data-drawer-current")).toBe(false);
    expect(container.querySelector('[data-instance-id="beta"]')?.hasAttribute("data-drawer-current")).toBe(true);
  });

  it("keeps Tab focus trapped inside the drawer and lets Shift+Tab from h1 return to Back", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const heading = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
    const back = drawer.querySelector<HTMLButtonElement>(".vx-detail-header > button:first-child")!;

    await act(async () => {
      heading.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(back);

    await act(async () => {
      back.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(drawer.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).not.toBe(back);
  });

  it("wraps Tab from the last menu trigger to the first drawer control", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    await act(async () => drawer.querySelector<HTMLButtonElement>('[role="tab"][data-tab="content"]')!.click());
    const trigger = drawer.querySelector<HTMLButtonElement>('.vx-content-toolbar [aria-haspopup="menu"]')!;
    vi.spyOn(trigger, "getBoundingClientRect").mockReturnValue(new DOMRect(900, 160, 120, 38));
    await act(async () => trigger.click());
    const items = () => [...document.querySelectorAll<HTMLButtonElement>(".vx-content-menu [role=menuitem]")];
    await act(async () => items().find(item => item.textContent === "更新")!.click());
    await act(async () => trigger.click());
    const tab = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    await act(async () => { items()[0].dispatchEvent(tab); });
    expect(tab.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(drawer.querySelector(".vx-detail-header > button:first-child"));
  });

  it("brings the control that Tab reaches into the drawer's view", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const revealed: Element[] = [];
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = function () { revealed.push(this); };
    try {
      const heading = drawer.querySelector<HTMLElement>(".vx-detail-header h1")!;
      heading.focus();
      for (let i = 0; i < 12 && !revealed.length; i += 1) {
        await act(async () => document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
      }
      expect(revealed.at(-1)).toBe(document.activeElement);
      expect(drawer.contains(document.activeElement)).toBe(true);
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
    }
  });

  it("leaves Escape to the setup that is open above it", async () => {
    await render();
    await openCard("alpha");
    const tour = document.createElement("div");
    tour.className = "vx-tour";
    tour.dataset.present = "true";
    document.body.append(tour);
    const escape = () => act(async () => {
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await escape();
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).toBe("open");
    tour.remove();
    await escape();
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).not.toBe("open");
  });

  it("lets Escape close an inner confirm dialog or manage menu before closing the drawer", async () => {
    await render();
    await openCard("alpha");
    const drawer = container.querySelector<HTMLElement>(".vx-detail-drawer")!;
    const summary = drawer.querySelector<HTMLButtonElement>(".vx-detail-header .vx-menu__trigger")!;
    vi.spyOn(summary, "getBoundingClientRect").mockReturnValue(new DOMRect(900, 160, 38, 38));

    await act(async () => summary.click());
    const removeBtn = [...main.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((btn) => btn.textContent?.includes("移除实例"))!;
    await act(async () => removeBtn.click());

    const confirmDialog = container.querySelector<HTMLDialogElement>("dialog.vx-confirm-dialog")!;
    expect(confirmDialog.open).toBe(true);

    await act(async () => {
      (document.activeElement as HTMLElement).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(confirmDialog.open).toBe(false);
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).toBe("open");
  });

  it("pushes a single history entry on open, replaces on switch, and closes on browser popstate", async () => {
    const pushSpy = vi.spyOn(window.history, "pushState");
    const replaceSpy = vi.spyOn(window.history, "replaceState");

    await render();
    await openCard("alpha");
    expect(pushSpy).toHaveBeenCalledTimes(1);
    expect(pushSpy.mock.calls[0][0]).toMatchObject({ vxLibraryDrawer: "alpha" });

    await act(async () => {
      container.querySelector<HTMLElement>(".vx-detail-header h1")!
        .dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(pushSpy).toHaveBeenCalledTimes(1);
    expect(replaceSpy).toHaveBeenCalled();
    expect(replaceSpy.mock.calls.at(-1)?.[0]).toMatchObject({ vxLibraryDrawer: "beta" });

    await act(async () => {
      window.dispatchEvent(new PopStateEvent("popstate", { state: null }));
    });
    expect(container.querySelector(".vx-library-stage")?.hasAttribute("inert")).toBe(false);
    expect(document.activeElement).toBe(cardButton("alpha"));
  });

  it("closes from the UI by removing its own history entry, with a new session id for every opening", async () => {
    const pushSpy = vi.spyOn(window.history, "pushState");
    const backSpy = vi.spyOn(window.history, "back").mockImplementation(() => {
      window.dispatchEvent(new PopStateEvent("popstate", { state: null }));
    });

    await render();
    await openCard("alpha");
    const firstSession = (pushSpy.mock.calls[0][0] as { vxDrawerSession: string }).vxDrawerSession;
    await act(async () => {
      container.querySelector<HTMLElement>(".vx-detail-header h1")!
        .dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(backSpy).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(cardButton("alpha"));

    // A fresh Library mount never reuses an earlier session id.
    act(() => root.unmount());
    root = createRoot(container);
    await render();
    await openCard("beta");
    const secondSession = (pushSpy.mock.calls.at(-1)![0] as { vxDrawerSession: string }).vxDrawerSession;
    expect(secondSession).not.toBe(firstSession);
    // An old entry popped into view does not match the open drawer's session.
    await act(async () => {
      window.dispatchEvent(new PopStateEvent("popstate", { state: { vxLibraryDrawer: "alpha", vxDrawerSession: firstSession } }));
    });
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.state).toBe("closing");
    expect(document.activeElement).toBe(cardButton("beta"));
  });

  it("keeps the full-page presentation for callers that ask for it, and compare mode usable", async () => {
    await render({ detailPresentation: "page" });
    await openCard("beta");
    expect(container.querySelector(".vx-detail-page")).not.toBeNull();
    expect(container.querySelector(".vx-detail-drawer")).toBeNull();
    expect(container.querySelector(".vx-library-page")).toBeNull();
    expect(container.querySelector(".vx-detail-header h1")?.textContent).toBe("Beta World");

    await act(async () => {
      container.querySelector<HTMLButtonElement>(".vx-detail-header > button:first-child")!.click();
    });
    expect(container.querySelector(".vx-detail-page")).toBeNull();
    expect(container.querySelector(".vx-library-page")).not.toBeNull();

    // Compare is the selection tray's 2-3 instance action, never a toolbar
    // menu item, and its sheet still opens outside the library stage.
    const selectMode = container.querySelector<HTMLButtonElement>("button[aria-label='批量选择']")!;
    await act(async () => selectMode.click());
    const cards = [...container.querySelectorAll<HTMLButtonElement>(".vx-instance-card__select")];
    await act(async () => {
      cards[0].click();
      cards[1].click();
    });
    const compareBtn = [...main.querySelectorAll<HTMLButtonElement>("button")]
      .find((button) => button.textContent === "比较")!;
    expect(compareBtn.disabled).toBe(false);
    await act(async () => compareBtn.click());
    const compareDialog = container.querySelector<HTMLDialogElement>(".vx-compare-dialog")!;
    expect(compareDialog.open).toBe(true);
    expect(compareDialog.querySelectorAll(".vx-compare-chip[aria-pressed='true']")).toHaveLength(2);
    expect(compareDialog.closest("[inert]")).toBeNull();
  });

  it("unmounts immediately in reduced-motion / high-contrast tiers and keeps stylesheets layer-clean", async () => {
    appearanceState = {
      effects: "lite",
      reducedMotion: true,
      reducedTransparency: false,
      highContrast: true,
    };
    await render();
    await openCard("alpha");
    expect(container.querySelector<HTMLElement>(".vx-detail-drawer-layer")?.dataset.motionTier).toBe("none");

    await act(async () => {
      container.querySelector<HTMLElement>(".vx-detail-drawer__scrim")!.click();
    });
    expect(container.querySelector(".vx-detail-drawer-layer")).toBeNull();
    expect(document.activeElement).toBe(cardButton("alpha"));

    expect(drawerCssRaw).not.toMatch(/backdrop-filter/i);
    expect(drawerCssRaw).not.toMatch(/color-mix\(/i);
    expect(drawerCssRaw).not.toMatch(/@layer\s+(?:visual|components)\b/);
    expect(drawerCssRaw).not.toContain('data-motion="static"');
  });
});
