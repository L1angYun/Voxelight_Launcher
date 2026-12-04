// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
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
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => ({ effects: fullMotion ? "full" : "lite", reducedMotion: !fullMotion, reducedTransparency: false, highContrast: false }) }));
vi.mock("../../visual/glass/GlassSystem", () => ({ GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => <div className={`vx-glass-surface ${className ?? ""}`}>{children}</div> }));
vi.mock("../../visual/overture/OvertureProvider", () => ({ useOverture: () => ({ play: vi.fn() }) }));

const css = ["src/features/library/library-grid.css", "src/features/library/instance-detail.css"]
  .map(path => isolatedStylesheetCss(readFileSync(path, "utf8"), ["features", "overrides"])).join("\n");
const commandMock = vi.mocked(command);
const fixtureIcon = "data:image/png;base64,fixture";
let launcher: LauncherContextValue;
let root: Root;
let main: HTMLElement;
let container: HTMLDivElement;
let style: HTMLStyleElement;
let fullMotion = false;

function makeInstance(id: string, name: string): Instance {
  return { id, name, versionId: "1.21.1", gameDirectory: `C:\\Fixtures\\${id}`, createdAt: "2026-11-03T08:00:00Z",
    category: "", iconPath: null, notes: "", maxMemoryMb: null, javaPath: null, jvmArguments: null,
    screenWidth: null, screenHeight: null, totalPlayTime: 0, loader: "vanilla", loaderVersion: "" };
}
const first = makeInstance("first-world", "第一个世界");
const second = makeInstance("second-world", "第二个世界");
const created = makeInstance("created-world", "新建世界");

function fixture(): LauncherContextValue {
  const data = { config: { ...defaults }, accounts: [], instances: [{ ...first }, { ...second }],
    installedVersions: [{ id: "1.21.1", type: "release", installed: true, launchable: true, javaMajor: 21 }], capabilities: {} };
  return {
    bootstrapped: true, data, config: data.config, manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [] },
    activeAccount: undefined,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined,
      hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: data.instances[0], selectedVersion: data.installedVersions[0], selectedVersionId: "1.21.1",
    selectedRunningGame: undefined, running: [], preparing: false, progress: null, resourceProgress: null, logs: [], busy: "", notice: null, gamePid: undefined,
    reload: vi.fn(async () => {}), saveConfig: vi.fn(async (next) => next),
    setTourCompleted: vi.fn(async (completed) => ({ ...defaults, tourCompleted: completed })),
    setConfig: vi.fn(), selectInstance: vi.fn(), selectVersion: vi.fn(),
    launch: vi.fn(async () => {}), launchMultiplayer: vi.fn(async () => {}), stop: vi.fn(async () => {}), cancelPreparation: vi.fn(async () => {}),
    run: vi.fn(async (_key, action) => action()), dismissNotice: vi.fn(),
  };
}

async function render(navResetTick = 0) {
  const i18n = createLauncherI18n("zh-CN", "zh-CN");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}><ConfirmProvider>
    <InstanceIconCacheProvider><LibraryPage navResetTick={navResetTick} /></InstanceIconCacheProvider>
  </ConfirmProvider></I18nextProvider>));
}
function button(label: string) {
  const found = [...main.querySelectorAll<HTMLButtonElement>("button")].find((element) => element.textContent?.trim() === label || element.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}
async function click(label: string) { await act(async () => button(label).click()); }
function card(id = first.id) { return container.querySelector<HTMLButtonElement>(`[data-instance-id="${id}"] .vx-instance-card__select`)!; }
async function openCard(id = first.id) {
  const trigger = card(id);
  await act(async () => { trigger.focus(); trigger.click(); });
}
async function back() { await act(async () => container.querySelector<HTMLButtonElement>(".vx-detail-header button")!.click()); }

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetViewState();
  launcher = fixture();
  fullMotion = false;
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
    if (name === "read_instance_icon") return fixtureIcon;
    if (["list_local_resources", "list_worlds", "list_screenshots"].includes(name)) return [];
    if (name === "list_versions") return { latestRelease: "1.21.1", latestSnapshot: "", versions: [] };
    if (name === "install_version") return { versionId: "1.21.1", downloaded: 0, reused: 1 };
    if (name === "create_instance") return created;
    if (name === "create_game_instance") return created;
    if (name === "suggest_instance_name") return created.name;
    return null;
  });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.matches(".vx-detail-manage > summary") ? new DOMRect(900, 160, 38, 38) : new DOMRect();
  });
  main = document.createElement("main"); main.className = "vx-app-main vx-glass-provider"; main.id = "main-content";
  container = document.createElement("div"); main.append(container); document.body.append(main); root = createRoot(container);
  style = document.createElement("style"); style.textContent = css; document.head.append(style);
});
afterEach(() => {
  act(() => root.unmount()); main.remove(); style.remove(); vi.restoreAllMocks(); vi.useRealTimers();
});

describe("library drill focus and scroll", () => {
  it("portals the glass management menu outside a fading page and anchors it to its disclosure", async () => {
    await render(); await openCard();
    container.dataset.pageStage = "library"; container.style.opacity = ".4";
    const disclosure = container.querySelector<HTMLDetailsElement>(".vx-detail-manage")!;
    const summary = disclosure.querySelector<HTMLElement>("summary")!;
    vi.spyOn(summary, "getBoundingClientRect").mockReturnValue(new DOMRect(900, 160, 38, 38));
    await act(async () => { summary.click(); disclosure.dispatchEvent(new Event("toggle")); });
    const menu = main.querySelector<HTMLElement>(".vx-detail-manage__menu")!;
    const popup = menu?.parentElement;
    expect(disclosure.open).toBe(true);
    expect(menu?.classList.contains("vx-glass-surface")).toBe(true);
    expect(popup?.parentElement).toBe(main);
    expect(popup?.closest("[data-page-stage]")).toBeNull();
    expect(popup?.style.position).toBe("fixed");
    expect(popup?.style.left).toBe("770px");
    expect(popup?.style.top).toBe("205px");
    expect(popup?.style.opacity).toBe("1");
    await act(async () => summary.click());
    expect(disclosure.open).toBe(false);
  });

  it("keeps the management popup inside its closest open dialog and Escape closes only the disclosure", async () => {
    const dialog = document.createElement("dialog"); dialog.open = true;
    main.append(dialog); dialog.append(container);
    await render(); await openCard();
    const disclosure = container.querySelector<HTMLDetailsElement>(".vx-detail-manage")!;
    const summary = disclosure.querySelector<HTMLElement>("summary")!;
    await act(async () => { summary.click(); disclosure.dispatchEvent(new Event("toggle")); });
    const menu = dialog.querySelector<HTMLElement>(".vx-detail-manage__menu")!;
    expect(menu?.parentElement?.parentElement).toBe(dialog);
    const action = menu?.querySelector("button");
    await act(async () => { action?.focus(); action?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(disclosure.open).toBe(false);
    expect(dialog.open).toBe(true);
    expect(document.activeElement).toBe(summary);
    expect(dialog.querySelector(".vx-detail-manage__menu")).toBeNull();
  });

  it("closes the management disclosure on an outside pointer while preserving its native Tab access", async () => {
    await render(); await openCard();
    const disclosure = container.querySelector<HTMLDetailsElement>(".vx-detail-manage")!;
    const summary = disclosure.querySelector<HTMLElement>("summary")!;
    await act(async () => { summary.focus(); summary.click(); disclosure.dispatchEvent(new Event("toggle")); });
    const action = main.querySelector<HTMLButtonElement>(".vx-detail-manage__menu button")!;
    await act(async () => summary.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(action);
    await act(async () => action.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(summary);
    await act(async () => main.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })));
    expect(disclosure.open).toBe(false);
    expect(main.querySelector(".vx-detail-manage__menu")).toBeNull();
  });

  it("continues forward Tab navigation from the portalled action into the detail content", async () => {
    await render(); await openCard();
    const disclosure = container.querySelector<HTMLDetailsElement>(".vx-detail-manage")!;
    await act(async () => disclosure.querySelector<HTMLElement>("summary")!.click());
    const action = main.querySelector<HTMLButtonElement>(".vx-detail-manage__menu button")!;
    await act(async () => { action.focus(); action.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })); });
    expect(disclosure.open).toBe(false);
    // The Library's own dialogs stay mounted beside the drawer, so look for the
    // selected tab inside the instance detail only.
    expect(document.activeElement).toBe(container.querySelector('.vx-detail-layout [role="tab"][aria-selected="true"]'));
  });

  it("keeps the glass owner mounted for its fade and cancels stale removal when reopened", async () => {
    fullMotion = true; vi.useFakeTimers();
    await render(); await openCard();
    const disclosure = container.querySelector<HTMLDetailsElement>(".vx-detail-manage")!;
    const summary = disclosure.querySelector<HTMLElement>("summary")!;
    await act(async () => summary.click());
    const menu = main.querySelector<HTMLElement>(".vx-detail-manage__menu")!;
    const popup = menu.parentElement!;
    await act(async () => main.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })));
    expect(disclosure.open).toBe(false);
    expect(main.querySelector(".vx-detail-manage__menu")).toBe(menu);
    expect(popup.dataset.open).toBe("false");
    expect(popup.hasAttribute("inert")).toBe(true);
    expect(popup.style.opacity).toBe("1");
    expect(getComputedStyle(menu).opacity).toBe("0");
    await act(async () => vi.advanceTimersByTimeAsync(50));
    await act(async () => summary.click());
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(disclosure.open).toBe(true);
    expect(main.querySelector(".vx-detail-manage__menu")).toBe(menu);
    expect(popup.dataset.open).toBe("true");
    await act(async () => main.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })));
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(main.querySelector(".vx-detail-manage__menu")).toBeNull();
  });

  it.each(["grid", "list"])("opens a %s card in the drawer with the background inert, scroll kept, and a focused detail title", async (view) => {
    await render();
    if (view === "list") await click("列表视图");
    main.scrollTop = 420;
    await openCard();
    const heading = container.querySelector<HTMLElement>(".vx-detail-header h1")!;
    const stage = container.querySelector<HTMLElement>(".vx-library-stage")!;
    expect(container.querySelector(".vx-instance-sheet")).not.toBeNull();
    expect(stage.hasAttribute("inert")).toBe(true);
    expect(main.scrollTop).toBe(420);
    expect(heading.getAttribute("tabindex")).toBe("-1");
    expect(document.activeElement).toBe(heading);
  });

  it.each(["grid", "list"])("restores the exact %s listing scroll and original card on normal Back", async (view) => {
    await render();
    if (view === "list") await click("列表视图");
    main.scrollTop = 420;
    await openCard(second.id);
    main.scrollTop = 90;
    await back();
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(false);
    expect(main.scrollTop).toBe(420);
    expect(document.activeElement).toBe(card(second.id));
  });

  it("same-nav reset leaves detail at the list top even when the origin card exists", async () => {
    await render(); main.scrollTop = 420; await openCard(); main.scrollTop = 60;
    await render(1);
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(false);
    expect(main.scrollTop).toBe(0);
    expect(document.activeElement).toBe(card());
  });

  it("resolves a vanished instance detail to a visible fallback title even when selected IDs never change", async () => {
    await render(); main.scrollTop = 420; await openCard(); main.scrollTop = 180;
    launcher.data.instances = [{ ...second }];
    await render();
    const heading = container.querySelector<HTMLElement>(".vx-library-page h1")!;
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(false);
    expect(heading.getAttribute("tabindex")).toBe("-1");
    expect(document.activeElement).toBe(heading);
    expect(main.scrollTop).toBe(0);
  });

  it("does not resurrect an invalid detail after a later reload restores the entity", async () => {
    await render(); await openCard();
    launcher.data.instances = [{ ...second }]; await render();
    launcher.data.instances = [{ ...first }, { ...second }]; await render();
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(false);
    expect(card()).not.toBeNull();
  });

  it("restores the list after instance reload invalidation without resurrecting the stale detail", async () => {
    await render(); main.scrollTop = 360;
    await openCard();
    launcher.data.instances = []; await render();
    expect(main.scrollTop).toBe(0);
    expect(document.activeElement).toBe(container.querySelector(".vx-library-page h1"));
    launcher.data.instances = [{ ...first }, { ...second }]; await render();
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(false);
  });

  it("closes the manage menu before confirming, so Escape declines the confirmation and returns to the menu button", async () => {
    await render(); await openCard();
    const summary = container.querySelector<HTMLElement>(".vx-detail-manage summary")!;
    await act(async () => summary.click());
    await click("移除实例");
    const confirmation = container.querySelector<HTMLDialogElement>("dialog.vx-confirm-dialog")!;
    expect(confirmation.open).toBe(true);
    expect(container.querySelector<HTMLDetailsElement>(".vx-detail-manage")!.open).toBe(false);
    const cancel = confirmation.querySelector<HTMLButtonElement>("[data-confirm-cancel]")!;
    expect(document.activeElement).toBe(cancel);
    await act(async () => { cancel.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(confirmation.open).toBe(false);
    expect(commandMock).not.toHaveBeenCalledWith("remove_instance", expect.anything());
    expect(document.activeElement).toBe(summary);
  });

  it("delete returns to a visible library title instead of restoring an invisible deleted card", async () => {
    vi.mocked(launcher.reload).mockImplementation(async () => { launcher.data.instances = [{ ...second }]; });
    await render(); main.scrollTop = 420; await openCard(); main.scrollTop = 110;
    const confirmation = () => container.querySelector<HTMLDialogElement>("dialog.vx-confirm-dialog")!;
    // The real confirmation dialog: Cancel keeps the instance and its detail.
    await act(async () => container.querySelector<HTMLElement>(".vx-detail-manage summary")!.click());
    await click("移除实例");
    expect(confirmation().open).toBe(true);
    expect(confirmation().textContent).toContain(first.name);
    expect(document.activeElement).toBe(confirmation().querySelector("[data-confirm-cancel]"));
    expect(commandMock).not.toHaveBeenCalledWith("remove_instance", expect.anything());
    await act(async () => confirmation().querySelector<HTMLButtonElement>("[data-confirm-cancel]")!.click());
    expect(confirmation().open).toBe(false);
    expect(commandMock).not.toHaveBeenCalledWith("remove_instance", expect.anything());
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(true);

    if (!container.querySelector(".vx-detail-manage[open]")) await act(async () => container.querySelector<HTMLElement>(".vx-detail-manage summary")!.click());
    await click("移除实例");
    await act(async () => confirmation().querySelector<HTMLButtonElement>("[data-confirm-accept]")!.click());
    expect(commandMock).toHaveBeenCalledWith("remove_instance", { instanceId: first.id });
    expect(Boolean(container.querySelector(".vx-detail-page"))).toBe(false);
    expect(main.scrollTop).toBe(0);
    expect(document.activeElement).toBe(container.querySelector(".vx-library-page h1"));
  });

  it("focuses a newly installed instance selected directly by the create callback", async () => {
    vi.mocked(launcher.reload).mockImplementation(async () => {
      if (!launcher.data.instances.some((instance) => instance.id === created.id)) launcher.data.instances = [...launcher.data.instances, { ...created }];
    });
    await render(); main.scrollTop = 420; await click("创建实例");
    const input = container.querySelector<HTMLInputElement>('dialog[open] [id$="-create-instance-name"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, created.name);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click("安装并准备游戏");
    const heading = container.querySelector<HTMLElement>(".vx-detail-header h1")!;
    expect(heading.textContent).toBe(created.name);
    expect(main.scrollTop).toBe(420);
    expect(document.activeElement).toBe(heading);
  });
});

describe("library drill identity continuity", () => {
  function identitySnapshot(element: Element) {
    return {
      identity: element.getAttribute("data-identity"),
      kind: element.getAttribute("data-identity-kind"),
      layoutId: element.getAttribute("data-layout-id"),
      family: element.querySelector(".vx-instance-icon-tile")?.getAttribute("data-family") ?? null,
      icon: element.querySelector("img")?.getAttribute("src") ?? null,
    };
  }

  it.each([false, true])("preserves the instance identity key, kind and artwork across drill and back (full motion=%s)", async (full) => {
    fullMotion = full;
    await render();
    const expected = { identity: "first-world", kind: "instance",
      layoutId: full ? "instance-identity-first-world" : null, family: "vanilla", icon: null };
    expect(identitySnapshot(card().querySelector(".vx-instance-identity")!)).toEqual(expected);
    await openCard();
    expect(identitySnapshot(container.querySelector(".vx-detail-header .vx-instance-identity")!)).toEqual(expected);
    await back();
    expect(identitySnapshot(card().querySelector(".vx-instance-identity")!)).toEqual(expected);
  });

  it("preserves the chosen icon and shared identity key when drilling an icon-backed instance", async () => {
    fullMotion = true;
    launcher.data.instances[0].iconPath = "first-world.png";
    await render();
    const expected = { identity: "first-world", kind: "instance", layoutId: "instance-identity-first-world",
      family: null, icon: fixtureIcon };
    expect(identitySnapshot(card().querySelector(".vx-instance-identity")!)).toEqual(expected);
    await openCard();
    expect(identitySnapshot(container.querySelector(".vx-detail-header .vx-instance-identity")!)).toEqual(expected);
    await back();
    expect(identitySnapshot(card().querySelector(".vx-instance-identity")!)).toEqual(expected);
  });

  it("keeps a version-folder instance's identity in its detail header", async () => {
    fullMotion = true;
    launcher.data.instances[0].kind = "version";
    launcher.data.instances[0].versionId = "1.21.1";
    await render();
    const expected = { identity: "first-world", kind: "instance", layoutId: "instance-identity-first-world",
      family: "vanilla", icon: null };
    expect(identitySnapshot(card().querySelector(".vx-instance-identity")!)).toEqual(expected);
    await openCard();
    expect(identitySnapshot(container.querySelector(".vx-detail-header .vx-instance-identity")!)).toEqual(expected);
  });

  it("keeps a failed icon fallback through card-detail-card subtree replacement", async () => {
    launcher.data.instances[0].iconPath = "damaged-icon.png";
    await render();
    const image = card().querySelector("img")!;
    expect(image).not.toBeNull();
    await act(async () => image.dispatchEvent(new Event("error")));
    expect(card().querySelector("img")).toBeNull();
    await openCard();
    expect(Boolean(container.querySelector(".vx-detail-header .vx-instance-identity img"))).toBe(false);
    await back();
    expect(card().querySelector("img")).toBeNull();
  });
});
