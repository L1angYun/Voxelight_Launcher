// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi, type Mock } from "vitest";
import { I18nextProvider } from "react-i18next";
import { command, defaults, type Bootstrap, type Config, type Instance } from "../../lib/launcher";
import { LauncherError } from "../../lib/errors";
import { readAmbientDaylightEnabled } from "../../design/daylightAmbient";
import type { LauncherContextValue } from "../../app/controller/types";
import { useLauncherController } from "../../app/controller/useLauncherController";
import { ConfirmProvider } from "../../components/ui/ConfirmDialog";
import { LeaveGuardProvider, useLeaveGuardController } from "../../app/leaveGuard";
import { resetViewState } from "../../app/viewState";
import { settingsSectionRegistry } from "../../app/registry";
import { createLauncherI18n } from "../../i18n";
import { ToastProvider } from "../../components/ui/ToastProvider";
import { LumenProvider, useLumen } from "../../app/controller/LumenProvider";
import { AssistantDialog } from "../assistant/AssistantDialog";
import { SettingsPage } from "./SettingsPage";
import { searchSettings, settingsIndex } from "./settingsIndex";
import type { LauncherUpdates } from "../updates/LauncherUpdates";

const mocks = vi.hoisted(() => ({ open: vi.fn(), save: vi.fn(), openUrl: vi.fn() }));
const updates = vi.hoisted(() => ({ current: null as unknown as LauncherUpdates }));
const commandMock = vi.mocked(command);
let mockLauncher: LauncherContextValue;
let saveConfigMock: Mock<LauncherContextValue["saveConfig"]>;
let appearance: { effects: string; accentColor: string; resolvedTheme: string };
let root: Root;
let container: HTMLDivElement;
let scrollIntoView: ReturnType<typeof vi.fn>;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => mockLauncher,
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => appearance,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.open, save: mocks.save }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: mocks.openUrl }));
vi.mock("../updates/LauncherUpdates", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../updates/LauncherUpdates")>()),
  useLauncherUpdates: () => updates.current,
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className }, children),
}));

function fixture(): LauncherContextValue {
  const config: Config = {
    ...defaults,
    gameDirectory: "C:\\SyntheticFixture",
    language: "en-US",
    theme: "dark",
    effects: "full",
    accentSource: "system",
    soundEnabled: false,
    microsoftClientId: "11111111-1111-1111-1111-111111111111",
  };
  const data: Bootstrap = { config, accounts: [], instances: [], installedVersions: [], capabilities: {} };
  return {
    bootstrapped: true,
    data,
    config,
    manifest: null,
    activeAccount: undefined,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined, hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: undefined,
    selectedVersion: undefined,
    selectedVersionId: "1.21.1",
    selectedRunningGame: undefined,
    running: [],
    preparing: false, progress: null, resourceProgress: null,
    logs: [],
    busy: "",
    notice: null,
    gamePid: undefined,
    reload: vi.fn(async () => {}),
    saveConfig: saveConfigMock,
    setTourCompleted: vi.fn(async (completed) => ({ ...defaults, tourCompleted: completed })),
    setConfig: vi.fn((next) => {
      mockLauncher.config = next;
      appearance.effects = next.effects;
      appearance.accentColor = next.accentSource === "system" ? "#system" : next.accentColor;
      appearance.resolvedTheme = next.theme;
    }),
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

/** The origin the saved Lumen key was entered for, as the backend reports it. */
let savedKeyEndpoint: string | null = null;
let savedKeyUnconfirmed = false;
let savedKeyUnreadable = false;
/** What the service on screen lists, or why it could not. */
let modelListResult: { endpoint: string; models: { id: string; name: string | null; ownedBy: string | null }[] } | object = { endpoint: "", models: [] };
let connectionReport: object = {};
/** Status fields of the profile Lumen uses: its thinking levels and why it is not ready. */
let statusExtra: object = {};

async function render(props: Parameters<typeof SettingsPage>[0] = {}, language: "en-US" | "zh-CN" = "en-US") {
  const i18n = createLauncherI18n(language, language);
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, createElement(
    ToastProvider,
    null,
    createElement(LeaveGuardProvider, null, createElement(ConfirmProvider, null, createElement(SettingsPage, props))),
  ))));
}

/** `keepMounted` leaves Settings on screen after leaving, so Discard's own effect is visible. */
function LeaveHarness({ keepMounted = false }: { keepMounted?: boolean }) {
  const { requestLeave } = useLeaveGuardController();
  const [left, setLeft] = useState(false);
  return createElement("div", null,
    left && !keepMounted ? null : createElement(SettingsPage),
    left ? createElement("p", { "data-testid": "left-settings" }, "Left settings") : null,
    createElement("button", {
      type: "button",
      "data-testid": "attempt-leave",
      onClick: () => {
        void requestLeave().then((allowed) => {
          if (allowed) setLeft(true);
        });
      },
    }, "Leave settings"),
  );
}

async function renderWithLeave(options: { keepMounted?: boolean } = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, createElement(
    ToastProvider,
    null,
    createElement(LeaveGuardProvider, null, createElement(LeaveHarness, options)),
  ))));
}

async function attemptLeave() {
  await act(async () => container.querySelector<HTMLButtonElement>('[data-testid="attempt-leave"]')!.click());
}

function leaveDialog(): HTMLDialogElement | null {
  return document.querySelector<HTMLDialogElement>("dialog[open]");
}

function dialogButton(label: string): HTMLButtonElement {
  const found = [...(leaveDialog()?.querySelectorAll<HTMLButtonElement>("button") ?? [])]
    .find((candidate) => candidate.textContent?.trim() === label);
  if (!found) throw new Error(`Missing dialog button: ${label}`);
  return found;
}

function leftSettings(): boolean {
  return container.querySelector('[data-testid="left-settings"]') !== null;
}

function inputValue(label: string): string | undefined {
  return container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)?.value;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((settleResolve, settleReject) => {
    resolve = settleResolve;
    reject = settleReject;
  });
  return { promise, resolve, reject };
}

function button(label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

async function click(label: string) {
  await act(async () => button(label).click());
}

async function fill(label: string, value: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing input: ${label}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function toggle(label: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing checkbox: ${label}`);
  await act(async () => input.click());
}

async function blurField(label: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing input: ${label}`);
  await act(async () => {
    input.focus();
    input.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  });
}

async function pressEnter(label: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing input: ${label}`);
  await act(async () => {
    input.focus();
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });
}

function searchInput(): HTMLInputElement {
  const input = container.querySelector<HTMLInputElement>('input[type="search"]');
  if (!input) throw new Error("Missing settings search input");
  return input;
}

async function search(value: string) {
  const input = searchInput();
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function searchResults(): HTMLButtonElement[] {
  return [...container.querySelectorAll<HTMLButtonElement>('[role="listbox"] [role="option"]')];
}

function searchResult(target: string): HTMLButtonElement {
  const found = searchResults().find((candidate) => candidate.dataset.settingsResult === target);
  if (!found) throw new Error(`Missing search result: ${target}`);
  return found;
}

async function select(label: string, value: string) {
  const trigger = container.querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${label}"]`);
  if (!trigger) throw new Error(`Missing combobox: ${label}`);
  await act(async () => trigger.click());
  const option = [...document.querySelectorAll<HTMLElement>(`[role="option"][data-value="${value}"]`)]
    .find((item) => !item.closest('[aria-hidden="true"]'));
  if (!option) throw new Error(`Missing option: ${label} / ${value}`);
  await act(async () => option.click());
}

async function settle() {
  await act(async () => {
    for (let index = 0; index < 12; index += 1) await Promise.resolve();
  });
}

async function wait(ms: number) {
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
}

/** The debounce is 400 ms; wait past it and let the save microtasks settle. */
async function settleSave() {
  await wait(480);
  await settle();
}

function saveStatus(): string {
  return container.querySelector<HTMLElement>(".vx-settings-save-status__label")?.textContent?.trim() ?? "";
}

function saveHint(): string {
  return container.querySelector<HTMLElement>(".vx-settings-save-status__hint")?.textContent?.trim() ?? "";
}

function saveDetail(): string {
  return container.querySelector<HTMLElement>(".vx-settings-save-status__detail")?.textContent?.trim() ?? "";
}

function savedPatch(): Record<string, unknown> | undefined {
  const calls = saveConfigMock.mock.calls;
  const last = calls.at(-1);
  const options = last?.[1];
  if (options && "appearancePatch" in options) return options.appearancePatch as unknown as Record<string, unknown>;
  return last?.[0] as unknown as Record<string, unknown>;
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetViewState();
  appearance = { effects: "full", accentColor: "#0078d4", resolvedTheme: "dark" };
  saveConfigMock = vi.fn(async (next) => next);
  mockLauncher = fixture();
  updates.current = {
    result: null,
    status: { key: "notChecked" },
    progress: 0,
    checking: false,
    installing: false,
    notice: null,
    check: vi.fn(async () => {}),
    install: vi.fn(async () => {}),
    cancel: vi.fn(),
    sourceChanged: vi.fn(),
    dismissNotice: vi.fn(),
    guardInstall: vi.fn(),
  };
  commandMock.mockReset();
  modelListResult = { endpoint: "https://api.deepseek.com", models: [
    { id: "deepseek-flash", name: null, ownedBy: "deepseek" },
    { id: "deepseek-v4-pro", name: null, ownedBy: "deepseek" },
  ] };
  connectionReport = {};
  commandMock.mockImplementation(async (name, args) => {
    if (name === "choose_launcher_path") {
      const picked = args?.purpose === "presetWrite" ? await mocks.save() : await mocks.open();
      return typeof picked === "string" ? [picked] : picked;
    }
    if (name === "get_service_status") return { curseforgeConfigured: false };
    if (name === "list_launcher_sources") return [];
    if (name === "set_service_secret") return Boolean(args?.secret);
    if (name === "get_assistant_status") return {
      profileId: "p", revision: 7,
      apiKeyConfigured: false,
      apiKeyEndpoint: savedKeyEndpoint,
      apiKeyUnconfirmed: savedKeyUnconfirmed,
      legacyRecovery: savedKeyUnconfirmed,
      apiKeyUnreadable: savedKeyUnreadable,
      provider: mockLauncher.config.assistantProvider,
      baseUrl: mockLauncher.config.assistantBaseUrl,
      effectiveBaseUrl: "https://api.openai.com/v1",
      model: mockLauncher.config.assistantModel,
      permission: mockLauncher.config.assistantPermission,
      proactive: mockLauncher.config.assistantProactive,
      loopbackEndpoint: false,
      ready: false,
      mcp: { running: false, port: mockLauncher.config.assistantMcpPort, url: null, tokenMasked: null },
      tools: [],
      ...statusExtra,
    };
    if (name === "list_assistant_profiles" && mockLauncher.config.assistant) {
      return { config: mockLauncher.config.assistant, statuses: [] };
    }
    if (name === "edit_assistant_profile") {
      const change = args?.change as { kind: string; id: string };
      if (change.kind === "setDefault") {
        return { config: { ...mockLauncher.config.assistant, defaultProfileId: change.id }, statuses: [] };
      }
      if ((args?.change as { kind: string }).kind === "confirmLegacy") savedKeyEndpoint = "https://api.openai.com";
      savedKeyUnconfirmed = false;
      savedKeyUnreadable = false;
      return { config: mockLauncher.config.assistant };
    }
    if (name === "list_assistant_models") {
      if ("code" in modelListResult) throw modelListResult;
      return modelListResult;
    }
    if (name === "test_assistant_connection") return connectionReport;
    if (name === "detect_local_proxies") return { systemProxy: null, autoConfigUrl: null, candidates: [] };
    if (name === "reset_launcher_state") return { ...defaults, tourCompleted: false };
    if (name === "start_mcp_server") return { running: true, port: 25590, url: "http://127.0.0.1:25590/mcp", tokenMasked: "********abcdef" };
    if (name === "stop_mcp_server") return { running: false, port: 25590, url: null, tokenMasked: null };
    if (name === "rotate_mcp_token") return { running: true, port: 25590, url: "http://127.0.0.1:25590/mcp", tokenMasked: "********999999" };
    if (name === "get_mcp_token") return "synthetic-mcp-token-abcdef";
    if (name === "detect_java") return [{ path: "C:\\SyntheticFixture\\java.exe", version: "21.0.1", major: 21 }];
    if (name === "get_memory_overview") return { totalMb: 16384, availableMb: 10240, recommendedMb: 4096 };
    if (name === "set_launcher_update_preferences") return {
      ...mockLauncher.config,
      checkForUpdates: args?.checkForUpdates === true,
      updateSource: String(args?.updateSource ?? mockLauncher.config.updateSource),
      updateChannel: String(args?.updateChannel ?? mockLauncher.config.updateChannel),
    };
    if (name === "set_launcher_background") return { ...mockLauncher.config, customBackground: args?.path ?? null };
    if (name === "export_launcher_config") return args?.path;
    if (name === "import_launcher_config") return { config: { ...mockLauncher.config, effects: "lite", accentSource: "system" }, heapArgumentsRemoved: false };
    return null;
  });
  mocks.open.mockReset();
  mocks.save.mockReset();
  mocks.openUrl.mockReset();
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    // The model field's list opens from the whole field, not only its input.
    return this.getAttribute("role") === "combobox" || this.classList.contains("vx-model-picker") ? new DOMRect(24, 200, 320, 44) : new DOMRect();
  });
  scrollIntoView = vi.fn();
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
    configurable: true,
    writable: true,
    value: scrollIntoView,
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
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  savedKeyEndpoint = null;
  statusExtra = {};
  savedKeyUnconfirmed = false;
  savedKeyUnreadable = false;
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

function selectedInstance(): Instance {
  return {
    id: "fixture-instance",
    name: "Fixture World",
    versionId: "1.21.1",
    gameDirectory: "C:\\SyntheticFixture\\instances\\fixture",
    createdAt: "2026-01-01T00:00:00Z",
    category: "",
    notes: "",
    totalPlayTime: 0,
    loader: "fabric",
    loaderVersion: "0.16.9",
  };
}

describe("settings shell", () => {
  it("renders the workspace rail and panel without a save bar", async () => {
    await render();
    expect(container.querySelector(".vx-workspace.vx-settings-workspace")).not.toBeNull();
    expect(container.querySelector("aside.vx-rail.vx-settings-rail")).not.toBeNull();
    expect(container.querySelector("input[type='search']")).not.toBeNull();
    expect(container.querySelector(".vx-rail-nav")?.querySelectorAll("button")).toHaveLength(7);
    expect(container.querySelector(".vx-settings-content.vx-panel")).not.toBeNull();
    expect(container.querySelector(".vx-settings-rail .vx-settings-save-status")).not.toBeNull();
    expect(container.querySelector(".vx-page-header .vx-settings-save-status")).toBeNull();
    expect(container.querySelector(".vx-settings-sticky-save")).toBeNull();
    const idle = container.querySelector<HTMLElement>(".vx-settings-rail .vx-settings-save-status")!;
    expect(idle.getAttribute("data-state")).toBe("idle");
    expect(idle.querySelector(".vx-settings-save-status__hint")?.textContent).toBe("Changes save automatically");
    expect(idle.querySelector('[role="status"]')?.textContent).toBe("");
    expect([...container.querySelectorAll("button")].some((item) => item.textContent?.trim() === "Save settings")).toBe(false);
    expect(container.textContent).toContain("Launcher defaults. Each instance can override them.");
    expect(container.textContent).toContain("Create an instance to override these settings for it.");
  });

  it("groups search results by section and jumps to the setting with a 1.5 second ring", async () => {
    await render();
    await search("memory");
    const listbox = container.querySelector('[role="listbox"]');
    expect(listbox).not.toBeNull();
    expect(listbox!.textContent).toContain("Java");
    expect(searchResult("java-memory-mode")).toBeTruthy();
    expect(searchResult("java-memory-mode").textContent?.trim()).toBe("Memory allocation");
    await act(async () => searchInput().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })));
    expect(document.activeElement).toBe(searchResults()[0]);
    await act(async () => searchResult("java-memory-mode").click());
    await wait(60);
    await settle();
    const target = container.querySelector<HTMLElement>('[data-settings-target="java-memory-mode"]')!;
    expect(target.contains(document.activeElement)).toBe(true);
    expect(target.classList.contains("vx-settings-target-revealed")).toBe(true);
    expect(scrollIntoView).toHaveBeenCalledWith({ block: "center" });
    await wait(1600);
    expect(target.classList.contains("vx-settings-target-revealed")).toBe(false);
  });

  it("returns focus to the search field when Escape leaves the results", async () => {
    await render();
    await search("theme");
    const result = searchResults()[0];
    result.focus();
    await act(async () => result.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(searchInput().value).toBe("");
    expect(document.activeElement).toBe(searchInput());
  });

  it("links the header to the selected instance and shows the return bar", async () => {
    mockLauncher.selectedInstance = selectedInstance();
    const onOpenInstance = vi.fn();
    const onBack = vi.fn();
    await render({ onOpenInstance, fromInstance: "Fixture World", onBackToInstance: onBack });
    expect(container.textContent).not.toContain("Create an instance to override these settings for it.");
    const link = container.querySelector<HTMLButtonElement>(".vx-settings-header-actions .vx-button")!;
    expect(link.textContent).toBe("Open Fixture World settings");
    expect(link.classList.contains("vx-button--ghost")).toBe(true);
    expect(link.getAttribute("aria-label")).toBe("Open Fixture World settings");
    expect(link.getAttribute("title")).toBe("Fixture World");
    expect(link.querySelector("svg.lucide-arrow-up-right")).not.toBeNull();
    await click("Open Fixture World settings");
    expect(onOpenInstance).toHaveBeenCalledWith("fixture-instance", "settings");
    const back = container.querySelector('[data-testid="settings-return-bar"]')!;
    expect(back.textContent).toContain("From Fixture World");
    await act(async () => back.querySelector("button")!.click());
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("shows the Game scope sentence and the instance override list", async () => {
    mockLauncher.selectedInstance = selectedInstance();
    const withOverride = { ...selectedInstance(), id: "override-instance", name: "Overridden", maxMemoryMb: 8192 };
    mockLauncher.data.instances = [selectedInstance(), withOverride];
    const onOpenInstance = vi.fn();
    await render({ onOpenInstance, onOpenLibrary: vi.fn() });
    await click("Game");
    expect(container.textContent).toContain("Game folders are managed in Library. Fixture World can override these defaults in its own settings.");
    expect(container.querySelector(".vx-settings-scope-line")).toBeNull();
    expect(container.textContent).toContain("Overridden");
    expect(container.textContent).toContain("Memory");
    await click("Open");
    expect(onOpenInstance).toHaveBeenCalledWith("override-instance", "settings");
    const open = [...container.querySelectorAll<HTMLButtonElement>(".vx-settings-overrides button")]
      .find((candidate) => candidate.getAttribute("aria-label") === "Open Overridden settings")!;
    expect(open.querySelector("svg.lucide-arrow-up-right")).not.toBeNull();
  });

  it("titles the four Appearance groups and keeps the replay action in 3D world", async () => {
    await render();
    await click("Appearance");
    const groups = [...container.querySelectorAll<HTMLElement>(".vx-settings-section .vx-settings-group")];
    expect(groups.map((group) => group.querySelector("h3")?.textContent)).toEqual([
      "Interface and theme",
      "Background and ambient light",
      "3D world",
      "Accent color",
    ]);
    expect(container.querySelector(".vx-settings-section > header button")).toBeNull();
    const background = groups[1];
    expect(background.querySelector("p")?.textContent).toContain("Show soft ambient light");
    const targets = [...background.querySelectorAll<HTMLElement>("[data-settings-target]")]
      .map((item) => item.dataset.settingsTarget);
    expect(targets).toContain("appearance-background");
    expect(targets.indexOf("appearance-ambient-daylight")).toBeLessThan(targets.indexOf("appearance-ambient-intensity"));
    expect(targets.indexOf("appearance-ambient-intensity")).toBeLessThan(targets.indexOf("appearance-background"));
    expect(targets.indexOf("appearance-background")).toBeLessThan(targets.indexOf("appearance-background-blur"));
    expect(targets.indexOf("appearance-background")).toBeLessThan(targets.indexOf("appearance-background-dim"));
    expect(targets.indexOf("appearance-background")).toBeLessThan(targets.indexOf("appearance-background-drift"));
    const imageFields = background.querySelector<HTMLElement>(".vx-settings-fields")!;
    expect([...imageFields.querySelectorAll<HTMLElement>("[data-settings-target]")]
      .map((item) => item.dataset.settingsTarget)).toEqual([
      "appearance-background-blur",
      "appearance-background-dim",
    ]);
    const world = groups[2];
    expect(world.querySelector('[data-world-intro-replay]')?.textContent).toBe("Replay entrance animation");
    expect(groups[3].querySelector(".vx-settings-swatches")).not.toBeNull();
  });

  it("shows the custom accent picker only for the Custom card and keeps a twelve-cell preset grid", async () => {
    await render();
    await click("Appearance");
    expect(container.querySelector('[data-settings-target="appearance-accent-color"]')).toBeNull();
    const cards = [...container.querySelectorAll<HTMLElement>(".vx-settings-swatches [role='radio']")];
    expect(cards).toHaveLength(13);
    expect(cards.slice(0, 12).map((card) => card.classList.contains("vx-settings-swatch--custom"))).not.toContain(true);
    expect(cards[11].getAttribute("aria-label")).toBe("Follow system");
    expect(cards[12].getAttribute("aria-label")).toBe("Custom");
    const systemCard = () => container.querySelector<HTMLElement>('.vx-settings-swatches [role="radio"][aria-label="Follow system"]');
    expect(container.querySelector(".vx-settings-system-accent")).not.toBeNull();
    expect(systemCard()?.getAttribute("aria-describedby")).not.toBeNull();

    await click("Custom");
    expect(container.querySelector('[data-settings-target="appearance-accent-color"]')).not.toBeNull();
    await click("Indigo");
    expect(container.querySelector('[data-settings-target="appearance-accent-color"]')).toBeNull();
    // The system line keeps its slot for every source; only the selected
    // System cell points at it.
    expect(container.querySelector(".vx-settings-system-accent")).not.toBeNull();
    expect(systemCard()?.getAttribute("aria-describedby")).toBeNull();
  });

  it("titles the Java runtime and memory groups and both download groups", async () => {
    await render();
    await click("Game");
    expect(container.querySelector(".vx-settings-section .vx-settings-group--untitled")).toBeNull();
    expect(container.querySelector(".vx-settings-folder-band .vx-settings-folder-line")).not.toBeNull();
    await click("Java");
    const javaGroups = [...container.querySelectorAll<HTMLElement>(".vx-settings-section .vx-settings-group")];
    expect(javaGroups).toHaveLength(2);
    expect(javaGroups[0].querySelector("h3")?.textContent).toBe("Runtime environment");
    expect(javaGroups[0].querySelector('[data-settings-target="java-jvm-arguments"] input.vx-mono')).not.toBeNull();
    expect(javaGroups[1].querySelector("h3")?.textContent).toBe("Memory");
    expect(javaGroups[1].querySelector('[data-settings-target="java-memory-mode"] > span')?.textContent).toBe("Memory allocation");
    await settle();
    expect(javaGroups[1].querySelector(".vx-action-row")?.textContent).toContain("recommended: 4096 MB");

    await click("Downloads");
    const downloadGroups = [...container.querySelectorAll<HTMLElement>(".vx-settings-section .vx-settings-group")];
    expect(downloadGroups).toHaveLength(2);
    expect(downloadGroups[0].classList.contains("vx-settings-group--untitled")).toBe(false);
    expect(downloadGroups[0].querySelector("h3")?.textContent).toBe("Source and speed");
    expect(downloadGroups[0].querySelector('[data-settings-target="downloads-source"]')).not.toBeNull();
    expect(downloadGroups[1].querySelector("h3")?.textContent).toBe("Network proxy");
  });
});

describe("auto-save", () => {
  it("saves a select change at once and confirms Saved within 700 ms", async () => {
    await render();
    await click("Appearance");
    // Fake timers: a real 300 ms wait could outlast the 400 ms debounce on a
    // loaded machine (the gate builds Rust beside these tests).
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await select("Theme", "light");
      expect(saveHint()).toBe("Changes save automatically");
      expect(saveStatus()).toBe("");
      await act(async () => { vi.advanceTimersByTime(399); });
      expect(saveConfigMock).not.toHaveBeenCalled();
      await act(async () => { vi.advanceTimersByTime(81); });
      await settle();
    } finally {
      vi.useRealTimers();
    }
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ theme: "light" }),
      { appearancePatch: expect.objectContaining({ theme: "light" }) },
    );
    expect(saveStatus()).toBe("Saved");
    expect(container.querySelector(".vx-settings-save-status__mark > svg"), "a check signs the save off").not.toBeNull();
    expect(container.querySelector(".vx-settings-sticky-save")).toBeNull();
  });

  it("auto-saves a segment after a locally saved key", async () => {
    await render();
    await fill("CurseForge API Key", "fixture-secret");
    await click("Save key");
    await click("Java");
    await click("Manual memory");
    await settleSave();
    expect(saveConfigMock).toHaveBeenCalledWith(expect.objectContaining({ memoryMode: "manual" }), { preserveAppearance: true });
  });

  it("keeps focus in a different field when Java detection finishes late", async () => {
    const pending = deferred<{ path: string; major: number }[]>();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name === "detect_java" ? pending.promise : normal(name, args));
    await render();
    await click("Java");
    const field = container.querySelector<HTMLInputElement>('[aria-label="JVM arguments"]')!;
    await act(async () => button("Detect Java").focus());
    await click("Detect Java");
    await act(async () => field.focus());
    await fill("JVM arguments", "-X");
    await act(async () => pending.resolve([{ path: "java", major: 21 }]));
    expect(document.activeElement).toBe(field);
    expect(button("Detect Java").getAttribute("aria-expanded")).toBe("false");
    await act(async () => button("Detect Java").focus());
    await click("Detect Java");
    expect(document.activeElement?.getAttribute("role")).toBe("option");
  });

  it("coalesces rapid immediate changes into one save", async () => {
    await render();
    await click("Appearance");
    expect(container.querySelector(".vx-settings-section header p")?.textContent)
      .toContain("previewed immediately and saved automatically");
    await select("Theme", "light");
    await select("Effects level", "lite");
    await settleSave();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    expect(savedPatch()).toEqual(expect.objectContaining({ theme: "light", effects: "lite" }));
    expect(saveStatus()).toBe("Saved");
  });

  it("defers text fields until blur and then writes the new value", async () => {
    await render();
    const clientId = "22222222-2222-2222-2222-222222222222";
    await fill("Microsoft application Client ID", clientId);
    expect(saveConfigMock).not.toHaveBeenCalled();
    await blurField("Microsoft application Client ID");
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ microsoftClientId: clientId }),
      { preserveAppearance: true },
    );
    expect(saveStatus()).toBe("Saved");
  });

  it("saves a text field on Enter without waiting for blur", async () => {
    await render();
    await click("Java");
    await fill("Java executable", "C:\\SyntheticFixture\\java.exe");
    expect(saveConfigMock).not.toHaveBeenCalled();
    await pressEnter("Java executable");
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ javaPath: "C:\\SyntheticFixture\\java.exe" }),
      { preserveAppearance: true },
    );
  });

  it("keeps an invalid number in its field with a red edge and a message under the field", async () => {
    await render();
    await click("Game");
    const width = () => container.querySelector<HTMLInputElement>('input[aria-label="Game window width"]')!;
    await fill("Game window width", "99999");
    await blurField("Game window width");
    await settle();
    expect(saveConfigMock).not.toHaveBeenCalled();
    expect(width().value).toBe("99999");
    expect(width().getAttribute("aria-invalid")).toBe("true");
    expect(width().getAttribute("aria-describedby")).toContain("vx-settings-field-error");
    const errorLine = container.querySelector<HTMLElement>(".vx-field__error");
    expect(errorLine?.textContent).toContain("between 320 and 16384");
    expect(errorLine?.textContent).not.toContain("Game window width");
    expect(errorLine?.id).toBe("vx-settings-field-error");
    expect(container.querySelector(".vx-settings-notices")).toBeNull();
    expect(saveStatus()).toBe("Not saved");
    expect(saveDetail()).toContain("between 320 and 16384");
    expect(container.querySelector(".vx-settings-reset-slot button")).not.toBeNull();

    await fill("Game window width", "1600");
    expect(width().getAttribute("aria-invalid")).toBeNull();
    expect(width().getAttribute("aria-describedby")).toBeNull();
    expect(container.querySelector(".vx-field__error")).toBeNull();
    await blurField("Game window width");
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ screenWidth: 1600 }),
      { preserveAppearance: true },
    );
  });

  it("moves the single error back to width when height is corrected and still guards the section", async () => {
    await renderWithLeave();
    await click("Game");
    await fill("Game window width", "100");
    await pressEnter("Game window width");
    await fill("Game window height", "100");
    await pressEnter("Game window height");
    expect(saveDetail()).toContain("Game window height");

    await fill("Game window height", "900");
    await pressEnter("Game window height");
    expect(saveDetail()).toContain("Game window width");
    expect(saveStatus()).toBe("Not saved");
    expect(container.querySelectorAll(".vx-field__error")).toHaveLength(1);
    const marked = container.querySelector('[aria-invalid="true"]');
    expect(marked?.getAttribute("aria-label")).toBe("Game window width");
    expect(marked?.getAttribute("aria-describedby")).toContain("vx-settings-field-error");
    expect(savedPatch()).toMatchObject({ screenWidth: defaults.screenWidth, screenHeight: 900 });

    await click("Java");
    expect(leaveDialog()?.textContent).toContain("switching to another section");
    await act(async () => dialogButton("Save").click());
    expect(leaveDialog()?.textContent).toContain("Game window width");
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    await act(async () => dialogButton("Stay").click());
    await fill("Game window width", "1600");
    await blurField("Game window width");
    expect(saveDetail()).toBe("");
    await click("Java");
    expect(container.querySelector(".vx-settings-section h2")?.textContent).toBe("Java");
  });

  it("keeps the invalid field and its guard when reselecting the current section", async () => {
    await renderWithLeave();
    await click("Game");
    await fill("Game window width", "100");
    await blurField("Game window width");
    await click("Game");
    expect(leaveDialog()).toBeNull();
    expect(saveDetail()).toContain("Game window width");
    expect(container.querySelector('[aria-invalid="true"]')?.getAttribute("aria-label")).toBe("Game window width");
    await click("Java");
    expect(leaveDialog()?.textContent).toContain("switching to another section");
  });

  it("checks unconfirmed fields on a section switch even before blur", async () => {
    await renderWithLeave();
    await click("Game");
    await fill("Game window height", "100");
    await click("Java");
    expect(leaveDialog()).not.toBeNull();
    expect(container.querySelector('[aria-invalid="true"]')?.getAttribute("aria-label")).toBe("Game window height");
    await act(async () => dialogButton("Discard").click());
    await click("Game");
    expect(inputValue("Game window height")).toBe(String(defaults.screenHeight));
  });

  it("saves another change without the field that is still being typed in", async () => {
    await render();
    await click("Java");
    await toggle("Prepare Java automatically");
    await fill("Java executable", "C:\\Synth");
    await settleSave();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    expect(saveConfigMock.mock.calls[0][0]).toMatchObject({ javaAutoDownload: !defaults.javaAutoDownload, javaPath: mockLauncher.data.config.javaPath });
    expect(inputValue("Java executable")).toBe("C:\\Synth");
    await blurField("Java executable");
    await settle();
    expect(saveConfigMock).toHaveBeenCalledTimes(2);
    expect(saveConfigMock.mock.calls[1][0]).toMatchObject({ javaPath: "C:\\Synth" });
  });

  it("keeps an invalid field out of other saves and asks before its section is left", async () => {
    await renderWithLeave();
    await click("Game");
    await fill("Game window width", "99999");
    await blurField("Game window width");
    await toggle("Version isolation");
    await settleSave();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    expect(saveConfigMock.mock.calls[0][0]).toMatchObject({ screenWidth: defaults.screenWidth, versionIsolation: !defaults.versionIsolation });
    expect(container.querySelector(".vx-field__error")).not.toBeNull();

    await click("Java");
    expect(leaveDialog()?.textContent).toContain("switching to another section");
    await act(async () => dialogButton("Save").click());
    expect(leaveDialog()?.textContent).toContain("between 320 and 16384");
    await act(async () => dialogButton("Discard").click());
    expect(container.querySelector(".vx-settings-section h2")?.textContent).toBe("Java");
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    await click("Game");
    expect(inputValue("Game window width")).toBe(String(defaults.screenWidth));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Version isolation"]')!.checked).toBe(!defaults.versionIsolation);
  });

  it("takes any whole number of megabytes in range, as the launcher does", async () => {
    mockLauncher.config.memoryMode = "manual";
    mockLauncher.data.config.memoryMode = "manual";
    await render();
    await click("Java");
    await fill("Maximum memory (MB)", "6000");
    await blurField("Maximum memory (MB)");
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(expect.objectContaining({ maxMemoryMb: 6000 }), { preserveAppearance: true });
    saveConfigMock.mockClear();
    await fill("Maximum memory (MB)", "6000.5");
    await blurField("Maximum memory (MB)");
    await settle();
    expect(saveConfigMock).not.toHaveBeenCalled();
    expect(container.querySelector(".vx-field__error")).not.toBeNull();
  });

  it("previews a range while dragging and saves it on release", async () => {
    await render();
    await click("Appearance");
    await fill("Ambient light intensity", "80");
    await wait(450);
    expect(saveConfigMock).not.toHaveBeenCalled();
    const range = container.querySelector<HTMLInputElement>('input[aria-label="Ambient light intensity"]')!;
    await act(async () => range.dispatchEvent(new MouseEvent("mouseup", { bubbles: true })));
    await wait(20);
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ ambientLightIntensity: 80 }),
      { appearancePatch: expect.objectContaining({ ambientLightIntensity: 80 }) },
    );
  });

  it("keeps the draft, shows the rail failure with Retry and blocks leaving after a failure", async () => {
    saveConfigMock.mockRejectedValue(new LauncherError("config.busy"));
    await renderWithLeave();
    await click("Appearance");
    await toggle("Sound effects");
    await settleSave();
    expect(saveStatus()).toBe("Not saved");
    expect(saveDetail()).toContain("Couldn't save this change");
    expect(saveDetail()).toContain("Wait for the current installation");
    expect(container.querySelector(".vx-settings-notices")).toBeNull();
    expect(container.querySelector(".vx-settings-reset-slot button")).not.toBeNull();
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Sound effects"]')!.checked).toBe(true);
    const retry = container.querySelector<HTMLButtonElement>(".vx-settings-rail .vx-settings-save-status button")!;
    expect(retry.textContent).toContain("Retry");

    await attemptLeave();
    expect(leaveDialog()).not.toBeNull();
    await act(async () => dialogButton("Stay").click());
    expect(leftSettings()).toBe(false);

    saveConfigMock.mockImplementation(async (next) => next);
    await act(async () => retry.click());
    await settle();
    expect(saveStatus()).toBe("Saved");
    expect(saveDetail()).toBe("");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Sound effects"]')!.checked).toBe(true);

    await attemptLeave();
    expect(leaveDialog()).toBeNull();
    expect(leftSettings()).toBe(true);
  });

  it("flushes a coalesced save before leaving without asking", async () => {
    const running = deferred<Config>();
    saveConfigMock.mockImplementationOnce(async (next) => {
      await running.promise;
      return next;
    });
    await renderWithLeave();
    await click("Appearance");
    await toggle("Sound effects");
    await attemptLeave();
    // The 400 ms coalesce had not run yet: the leave guard starts it silently.
    expect(leaveDialog()).toBeNull();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    expect(leftSettings()).toBe(false);
    await act(async () => running.resolve(mockLauncher.config));
    await settle();
    expect(leaveDialog()).toBeNull();
    expect(leftSettings()).toBe(true);
  });

  it("discarding a failed draft restores the saved value without another write", async () => {
    saveConfigMock.mockRejectedValueOnce(new LauncherError("config.busy"));
    await renderWithLeave({ keepMounted: true });
    await click("Appearance");
    await toggle("Sound effects");
    await settleSave();
    await attemptLeave();
    await act(async () => dialogButton("Discard").click());
    expect(leftSettings()).toBe(true);
    expect(container.querySelector(".vx-settings-page")).not.toBeNull();
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Sound effects"]')!.checked).toBe(false);
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
  });
});

describe("credentials and section guards", () => {
  it("keeps the CurseForge key explicit and out of the config draft", async () => {
    await render();
    await fill("CurseForge API Key", "fixture-secret");
    expect(saveConfigMock).not.toHaveBeenCalled();
    await click("Save key");
    expect(commandMock).toHaveBeenCalledWith("set_service_secret", { service: "curseforge", secret: "fixture-secret" });
    expect(saveConfigMock).not.toHaveBeenCalled();
    expect(inputValue("CurseForge API Key")).toBe("");
  });

  it("keeps a newer key that was typed while the earlier one was being saved", async () => {
    const saving = deferred<boolean>();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name === "set_service_secret" ? saving.promise : normal(name, args));
    await renderWithLeave();
    await fill("CurseForge API Key", "first-key");
    await click("Save key");
    await fill("CurseForge API Key", "second-key");
    await act(async () => saving.resolve(true));
    await settle();
    expect(inputValue("CurseForge API Key")).toBe("second-key");
    await click("Java");
    expect(leaveDialog()).not.toBeNull();
  });

  it("guards a typed key when switching sections and saves it only from the prompt", async () => {
    await renderWithLeave();
    await fill("CurseForge API Key", "fixture-secret");
    await click("Java");
    expect(leaveDialog()).not.toBeNull();
    expect(leaveDialog()?.textContent).toContain("switching to another section");
    await act(async () => dialogButton("Stay").click());
    expect(container.querySelector(".vx-settings-section h2")?.textContent).toBe("General");
    expect(inputValue("CurseForge API Key")).toBe("fixture-secret");

    await click("Java");
    await act(async () => dialogButton("Discard").click());
    expect(container.querySelector(".vx-settings-section h2")?.textContent).toBe("Java");
    expect(commandMock).not.toHaveBeenCalledWith("set_service_secret", expect.anything());
  });

  it("keeps labels and buttons outside the credential and path inputs", async () => {
    const fieldFor = (label: string) => {
      const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
      if (!input) throw new Error(`Missing input: ${label}`);
      expect(input.closest("label")).toBeNull();
      const field = input.closest<HTMLElement>(".vx-settings-labelled");
      if (!field) throw new Error(`Missing labelled field: ${label}`);
      const caption = field.querySelector<HTMLLabelElement>("label");
      expect(caption?.htmlFor).toBe(input.id);
      expect(caption?.querySelectorAll("input")).toHaveLength(0);
      expect(field.querySelectorAll("input")).toHaveLength(1);
      expect(field.querySelectorAll("button")).toHaveLength(1);
    };
    await render();
    fieldFor("CurseForge API Key");
    await click("Java");
    fieldFor("Java executable");
    await click("Lumen & MCP");
    fieldFor("Lumen API key");
  });

  it("can clear an unreadable CurseForge key while other service status stays visible", async () => {
    commandMock.mockImplementationOnce(async () => ({
      curseforgeConfigured: false, curseforgeUnreadable: true, curseforgeBuiltin: true, microsoftBuiltin: true,
    }));
    await render();
    expect(container.textContent).toContain("A built-in Microsoft app is available");
    expect(container.textContent).toContain("Saved key is unreadable");
    await click("Clear saved key");
    expect(commandMock).toHaveBeenCalledWith("set_service_secret", { service: "curseforge", secret: "" });
    expect(container.textContent).not.toContain("Saved key is unreadable");
  });

  it("shows the direct Lumen shortcut on the button and in settings search", async () => {
    await render({ onOpenAssistant: vi.fn() });
    const status = await command<object>("get_assistant_status");
    commandMock.mockResolvedValueOnce({ ...status, ready: true });
    await click("Lumen & MCP");
    const label = "Open Lumen (Ctrl+Shift+K)";
    expect.soft(container.querySelector('[data-settings-target="assistant-status"] button')?.textContent).toBe(label);
    await search("Open Lumen");
    expect(searchResult("assistant-status").textContent).toContain(label);
  });

  it("keeps an unrelated profile key editable during unresolved legacy recovery", async () => {
    withTwoProfiles();
    savedKeyEndpoint = "https://api.deepseek.com";
    statusExtra = { retirementNeedsReview: true, retirementProfileId: "p", cleanupPending: true };
    await render();
    await click("Lumen & MCP");
    expect.soft(container.querySelector<HTMLInputElement>('input[aria-label="Lumen API key"]')?.disabled).toBe(true);
    expect.soft(container.querySelector<HTMLButtonElement>('[data-settings-target="assistant-clear-key"]')?.disabled).toBe(true);
    statusExtra = { ...statusExtra, profileId: "b" };
    await selectOtherProfile();
    expect(button("Remove old key").disabled).toBe(false);
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Lumen API key"]')?.disabled).toBe(false);
    commandMock.mockClear();
    await click("Clear saved key");
    expect(commandMock.mock.calls.filter(([name]) => name === "edit_assistant_profile"))
      .toEqual([["edit_assistant_profile", { change: { kind: "clearKey", id: "b", revision: 7 } }]]);
  });

  it("requires confirmation before removing only the legacy key from an unresolved migration", async () => {
    withProfile();
    statusExtra = { retirementNeedsReview: true, cleanupPending: true };
    await render();
    await click("Lumen & MCP");
    commandMock.mockClear();
    await click("Remove old key");
    expect(leaveDialog()?.textContent).toContain("Profile keys will stay in place.");
    await act(async () => dialogButton("Cancel").click());
    expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
    await click("Remove old key");
    statusExtra = { retirementNeedsReview: false, cleanupPending: false };
    await act(async () => dialogButton("Remove old key").click());
    expect(commandMock.mock.calls.filter(([name]) => name === "edit_assistant_profile"))
      .toEqual([["edit_assistant_profile", { change: { kind: "clearLegacy" } }]]);
    expect(commandMock).toHaveBeenCalledWith("list_assistant_profiles");
    expect(commandMock).toHaveBeenCalledWith("get_assistant_status");
    expect(container.querySelector(".vx-settings-section")?.textContent).not.toContain("Remove old key");
  });

  it("can clear an unreadable Lumen key without confirming it", async () => {
    savedKeyUnreadable = true;
    await render();
    await click("Lumen & MCP");
    expect(container.textContent).toContain("Saved key is unreadable");
    expect(container.textContent).not.toContain("Use it for this address");
    await click("Clear saved key");
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: { kind: "clearKey", id: "p", revision: 7 } });
    expect(container.textContent).not.toContain("Saved key is unreadable");
  });

  it("offers a saved Lumen key only for the address it was entered for", async () => {
    savedKeyEndpoint = "https://api.openai.com";
    await render();
    await click("Lumen & MCP");
    const keyInput = () => container.querySelector<HTMLInputElement>('input[aria-label="Lumen API key"]')!;
    expect(keyInput().placeholder).toContain("Encrypted key saved");
    expect(container.textContent).not.toContain("is not sent to any other address");

    // The address on screen decides, before the settings are saved.
    await fill("API address", "https://relay.example.invalid/v1");
    expect(keyInput().placeholder).not.toContain("Encrypted key saved");
    expect(container.textContent).toContain("The saved key is for https://api.openai.com and is not sent to any other address.");
    await fill("Lumen API key", "fixture-relay-key");
    await act(async () => keyInput().parentElement!.querySelector("button")!.click());
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: expect.objectContaining({
      kind: "saveKey", id: "p", revision: 7, secret: "fixture-relay-key",
      expectedOrigin: "https://relay.example.invalid",
      route: { kind: "custom", style: "openai", baseUrl: "https://relay.example.invalid/v1" },
    }) });
  });

  it("asks before a key saved without its address is used, and names the saved address", async () => {
    savedKeyUnconfirmed = true;
    await render();
    await click("Lumen & MCP");
    const field = () => container.querySelector<HTMLInputElement>('input[aria-label="Lumen API key"]')!;
    const actions = () => [...container.querySelectorAll("button")].map((item) => item.textContent);
    expect(field().placeholder).not.toContain("Encrypted key saved");
    // The unsaved address on screen is not the one a confirmation uses.
    await fill("API address", "https://relay.example.invalid/v1");
    expect(container.textContent).toContain("Confirm to send it only to https://api.openai.com, or clear it.");
    expect(button("Use it for this address").disabled).toBe(true);
    await fill("API address", "");
    await click("Use it for this address");
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: { kind: "confirmLegacy", id: "p", revision: 7, expectedOrigin: "https://api.openai.com" } });
    expect(field().placeholder).toContain("Encrypted key saved");
    expect(actions()).not.toContain("Use it for this address");
  });

  it("refreshes Lumen status when the saved address changed during confirmation", async () => {
    savedKeyUnconfirmed = true;
    await render();
    await click("Lumen & MCP");
    mockLauncher.config = { ...mockLauncher.config, assistantBaseUrl: "https://relay.example.invalid:8443/v1" };
    commandMock.mockRejectedValueOnce({ code: "assistant.apiKeyUnconfirmed" });
    await click("Use it for this address");
    expect(commandMock).toHaveBeenLastCalledWith("get_assistant_status");
    expect(container.textContent).toContain("Confirm to send it only to https://relay.example.invalid:8443, or clear it.");
  });

  it("clears a key saved without its address", async () => {
    savedKeyUnconfirmed = true;
    await render();
    await click("Lumen & MCP");
    await click("Clear saved key");
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: { kind: "clearLegacy" } });
    expect(container.textContent).not.toContain("was saved by an earlier version");
  });

  it("fills in a known service's API format, address and model, and asks for the format only for another one", async () => {
    await render();
    await click("Lumen & MCP");
    await select("Service", "deepseek");
    expect(inputValue("API address")).toBe("https://api.deepseek.com");
    expect(inputValue("Model")).toBe("deepseek-flash");
    expect(container.querySelector('[data-settings-target="assistant-api-style"]')).toBeNull();
    await select("Service", "custom");
    expect(container.querySelector('[data-settings-target="assistant-api-style"]')).not.toBeNull();
    expect(inputValue("API address")).toBe("https://api.deepseek.com");
    // Another spelling of a known address still names its service.
    await fill("API address", "https://api.deepseek.com/v1/");
    await select("Service", "deepseek");
    expect(inputValue("Model")).toBe("deepseek-flash");
    expect(container.querySelector('[role="combobox"][aria-label="Service"]')?.textContent).toContain("DeepSeek");
  });

  it("groups the services by kind, with no country headings", async () => {
    await render();
    await click("Lumen & MCP");
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Service"]')!;
    await act(async () => trigger.click());
    const list = [...document.querySelectorAll<HTMLElement>('[role="listbox"]')].find((item) => !item.closest('[aria-hidden="true"]'))!;
    expect([...list.querySelectorAll(".vx-select__group")].map((item) => item.textContent))
      .toEqual(["Model makers", "Model platforms", "On this computer", "Other"]);
    const first = list.querySelector('[role="option"]')!;
    expect(first.getAttribute("data-value")).toBe("openai");
  });

  it("switches a service between pay-as-you-go and its plan, each on its own address", async () => {
    await render();
    await click("Lumen & MCP");
    await select("Service", "deepseek");
    // A service without a plan offers no choice of billing.
    expect(container.querySelector('[data-settings-target="assistant-billing"]')).toBeNull();
    await select("Service", "moonshot");
    expect(inputValue("API address")).toBe("https://api.moonshot.cn/v1");
    const billing = () => container.querySelector<HTMLElement>('[data-settings-target="assistant-billing"]')!;
    const option = (name: string) => [...billing().querySelectorAll<HTMLButtonElement>("button")].find((item) => item.textContent === name)!;
    expect(option("Pay as you go").getAttribute("aria-pressed")).toBe("true");
    expect(container.textContent).toContain("billed by usage and don’t count toward your plan’s quota");
    await act(async () => option("Kimi Code").click());
    expect(inputValue("API address")).toBe("https://api.kimi.com/coding/v1");
    expect(inputValue("Model")).toBe("kimi-for-coding");
    expect(option("Kimi Code").getAttribute("aria-pressed")).toBe("true");
    expect(container.textContent).toContain("Requests to the dedicated Kimi Code address count toward your plan’s quota");
    // Someone on a plan most likely wants the next service's plan too.
    await select("Service", "zhipu");
    expect(inputValue("API address")).toBe("https://open.bigmodel.cn/api/coding/paas/v4");
    await fill("Model", "glm-5");
    await act(async () => option("Pay as you go").click());
    expect(inputValue("API address")).toBe("https://open.bigmodel.cn/api/paas/v4");
    // The same service names its models alike on both addresses.
    expect(inputValue("Model")).toBe("glm-5");
    // A plan address typed by hand still counts as that service's plan.
    await fill("API address", "https://token-plan-sgp.xiaomimimo.com/v1");
    expect(container.querySelector('[role="combobox"][aria-label="Service"]')?.textContent).toContain("Xiaomi MiMo");
    expect(option("Token Plan").getAttribute("aria-pressed")).toBe("true");
  });

  it("shows the address an empty field uses instead of calling it optional", async () => {
    mockLauncher.config.assistantBaseUrl = "";
    await render();
    await click("Lumen & MCP");
    expect(inputValue("API address")).toBe("https://api.openai.com/v1");
    expect(container.querySelector('[role="combobox"][aria-label="Service"]')?.textContent).toContain("OpenAI");
  });

  async function pendingModelSave() {
    withProfile("high");
    savedKeyEndpoint = "https://api.deepseek.com";
    const write = deferred<Config>();
    saveConfigMock.mockImplementationOnce(() => write.promise);
    await render();
    await click("Lumen & MCP");
    await fill("Model", "deepseek-v4-pro");
    await blurField("Model");
    const saved = structuredClone(saveConfigMock.mock.calls[0][0]);
    Object.assign(saved.assistant!.profiles[0], { revision: 8, model: saved.assistantModel, thinking: "auto" });
    return {
      finish: () => act(async () => write.resolve(saved)),
      fail: () => act(async () => write.reject(new LauncherError("storage.stateChanged"))),
    };
  }

  it.each([true, false])("keeps the connection result when the model save finishes after the click (success %s)", async (ok) => {
    const save = await pendingModelSave();
    const probe = deferred<object>();
    connectionReport = probe.promise;
    await click("Test connection");
    expect.soft(commandMock).not.toHaveBeenCalledWith("test_assistant_connection", expect.anything());
    await save.finish();
    expect.soft(commandMock).toHaveBeenCalledWith("test_assistant_connection", {
      target: expect.objectContaining({ id: "p", revision: 8, model: "deepseek-v4-pro" }),
    });
    expect.soft(container.querySelector<HTMLButtonElement>(".vx-assistant-test button")?.disabled).toBe(true);
    await act(async () => probe.resolve({
      ok, model: "deepseek-v4-pro", latencyMs: 23, reachable: true, fieldAccepted: null,
      failure: ok ? null : { kind: "balance", status: 402 },
    }));
    expect(container.querySelector(".vx-assistant-test__result")?.textContent)
      .toContain(ok ? "Connected" : "Insufficient credit");
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
  });

  it("clears only the saved key at the new revision after an address edit", async () => {
    withProfile();
    savedKeyEndpoint = "https://api.deepseek.com";
    const write = deferred<Config>();
    saveConfigMock.mockImplementationOnce(() => write.promise);
    await render();
    await click("Lumen & MCP");
    const baseUrl = "https://relay.example.invalid/v1";
    await fill("API address", baseUrl);
    await blurField("API address");
    await click("Clear saved key");
    expect.soft(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
    const saved = structuredClone(saveConfigMock.mock.calls[0][0]);
    Object.assign(saved.assistant!.profiles[0], { revision: 8, route: { kind: "custom", style: "openai", baseUrl } });
    await act(async () => write.resolve(saved));
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: { kind: "clearKey", id: "p", revision: 8 } });
  });

  it("does not send the old probe if the model changes again during the save", async () => {
    const save = await pendingModelSave();
    await click("Test connection");
    await fill("Model", "another-model");
    await save.finish();
    expect(commandMock).not.toHaveBeenCalledWith("test_assistant_connection", expect.anything());
    expect(inputValue("Model")).toBe("another-model");
    expect(button("Test connection").disabled).toBe(false);
  });

  it("saves a key against the revision returned by the pending model save", async () => {
    const save = await pendingModelSave();
    await fill("Lumen API key", "replacement");
    await click("Save key");
    expect.soft(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
    await save.finish();
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", {
      change: expect.objectContaining({ kind: "saveKey", id: "p", revision: 8, model: "deepseek-v4-pro", secret: "replacement" }),
    });
    expect(inputValue("Lumen API key")).toBe("");
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
  });

  it("keeps the key draft and skips the key write if the pending model save fails", async () => {
    const save = await pendingModelSave();
    await fill("Lumen API key", "replacement");
    await click("Save key");
    await save.fail();
    expect(inputValue("Lumen API key")).toBe("replacement");
    expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
  });

  it("uses the saved revision even when the connection reply arrives before the next render", async () => {
    const save = await pendingModelSave();
    connectionReport = { ok: true, model: "deepseek-v4-pro", latencyMs: 5, reachable: true, fieldAccepted: null };
    await click("Test connection");
    await save.finish();
    expect(container.querySelector(".vx-assistant-test__result")?.textContent).toContain("Connected");
  });

  it("does not save an old value again that changed elsewhere under an unsaved edit", async () => {
    mockLauncher.config = { ...mockLauncher.config, worldWeather: "clouds" };
    mockLauncher.data.config = mockLauncher.config;
    await render();
    await click("Appearance");
    await select("Theme", "light");
    mockLauncher.data = { ...mockLauncher.data, config: { ...mockLauncher.data.config, worldWeather: "rain" } };
    await render();
    await settleSave();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    expect(savedPatch()).toEqual({ theme: "light" });
  });

  it("adopts a cloned profile revision before saving a key without resubmitting the old draft", async () => {
    const baseUrl = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: baseUrl,
      assistantModel: "deepseek-flash", assistant: { schemaVersion: 2, defaultProfileId: "p", profiles: [{
        name: "Lumen", id: "p", revision: 7, model: "deepseek-flash", thinking: "auto",
        route: { kind: "preset", presetId: "deepseek", plan: false, style: "openai", baseUrl },
      }] } };
    mockLauncher.data.config = mockLauncher.config;
    saveConfigMock.mockImplementation(async (next) => {
      if (saveConfigMock.mock.calls.length > 1) throw new Error("stale profile");
      const saved = structuredClone(next);
      const profile = saved.assistant!.profiles[0];
      profile.revision += 1;
      profile.model = saved.assistantModel;
      return saved;
    });
    await render();
    await click("Lumen & MCP");
    await fill("Model", "deepseek-v4-pro");
    await blurField("Model");
    await settleSave();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    await fill("Lumen API key", "synthetic");
    await click("Save key");
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", {
      change: expect.objectContaining({ kind: "saveKey", revision: 8, model: "deepseek-v4-pro" }),
    });
  });

  it("asks for the key before it lists models or tests", async () => {
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: "https://api.deepseek.com", assistantModel: "" };
    await render();
    await click("Lumen & MCP");
    await wait(500);
    expect(commandMock).not.toHaveBeenCalledWith("list_assistant_models", expect.anything());
    expect(container.textContent).toContain("Once the key is saved, the service's model list is fetched.");
    expect(button("Test connection").disabled).toBe(true);
  });

  it("lists the service's models when its key is saved, and a model picked there is used", async () => {
    savedKeyEndpoint = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: "https://api.deepseek.com", assistantModel: "" };
    await render();
    await click("Lumen & MCP");
    await wait(500);
    await settle();
    expect(commandMock).toHaveBeenCalledWith("list_assistant_models", { target: expect.objectContaining({ id: "p", revision: 7, route: { kind: "preset", presetId: "deepseek", style: "openai", plan: false, baseUrl: "https://api.deepseek.com" } }) });
    expect(container.textContent).toContain("Available models: 2");
    await click("Show the model list");
    const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((item) => item.textContent?.includes("deepseek-v4-pro"));
    expect(option).toBeDefined();
    await act(async () => option!.click());
    expect(inputValue("Model")).toBe("deepseek-v4-pro");
  });

  it.each(["pro", "deepseek-v4-pro"])("saves only the highlighted model on Enter without blurring the query %s", async (selection) => {
    withProfile("high");
    savedKeyEndpoint = "https://api.deepseek.com";
    await render();
    await click("Lumen & MCP");
    await wait(500);
    await settle();
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Model"]')!;
    for (const query of ["flash", selection]) {
      await fill("Model", query);
      expect(input.getAttribute("aria-activedescendant")).toBeTruthy();
      await act(async () => {
        input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      });
      await settleSave();
    }
    expect(document.activeElement).toBe(input);
    expect(saveConfigMock.mock.calls.map(([config]) => config.assistantModel)).toEqual(["deepseek-v4-pro"]);
  });

  it("picks a model with the keyboard, narrows the list by what is typed, and closes it on Escape", async () => {
    savedKeyEndpoint = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: "https://api.deepseek.com", assistantModel: "" };
    await render();
    await click("Lumen & MCP");
    await wait(500);
    await settle();
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Model"]')!;
    const key = (name: string) => act(async () => {
      input.focus();
      input.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
    });
    const shown = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')]
      .filter((item) => !item.closest('[aria-hidden="true"]')).map((item) => item.textContent);
    await key("ArrowDown");
    expect(input.getAttribute("aria-expanded")).toBe("true");
    expect(shown()).toHaveLength(2);
    await key("ArrowDown");
    await key("Enter");
    expect(inputValue("Model")).toBe("deepseek-v4-pro");
    expect(input.getAttribute("aria-expanded")).toBe("false");
    await fill("Model", "flash");
    expect(shown()).toEqual(["deepseekdeepseek-flash"].map((text) => expect.stringContaining("deepseek-flash")));
    await key("Escape");
    expect(input.getAttribute("aria-expanded")).toBe("false");
    expect(inputValue("Model")).toBe("flash");
  });

  it("does not call an address wrong only because it has no model list", async () => {
    savedKeyEndpoint = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "anthropic", assistantBaseUrl: "https://api.deepseek.com/anthropic", assistantModel: "deepseek-flash" };
    modelListResult = { code: "assistant.providerError", params: { kind: "address", status: 404 }, detail: "Not Found" };
    await render();
    await click("Lumen & MCP");
    await wait(500);
    await settle();
    expect(container.textContent).toContain("This service doesn’t provide a model list. Enter the model name");
    expect(container.textContent).not.toContain("No AI API at this address");
  });

  it("says why there is no model list and still takes a typed name", async () => {
    savedKeyEndpoint = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: "https://api.deepseek.com", assistantModel: "" };
    modelListResult = { code: "assistant.providerError", params: { kind: "unauthorized", status: 401 }, detail: "Authentication Fails" };
    await render();
    await click("Lumen & MCP");
    await wait(500);
    await settle();
    expect(container.textContent).toContain("No model list: The key was refused.");
    expect(container.querySelector('button[aria-label="Show the model list"]')).toBeNull();
    await fill("Model", "typed-model");
    expect(inputValue("Model")).toBe("typed-model");
  });

  it("tests the service on screen and says what failed in plain words", async () => {
    savedKeyEndpoint = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: "https://api.deepseek.com", assistantModel: "deepseek-flash" };
    connectionReport = { ok: true, endpoint: "https://api.deepseek.com", model: "deepseek-flash", answeredModel: "deepseek-flash", latencyMs: 412, listed: true, tools: true, failure: null };
    await render();
    await click("Lumen & MCP");
    await click("Test connection");
    await settle();
    expect(commandMock).toHaveBeenCalledWith("test_assistant_connection", { target: expect.objectContaining({ id: "p", revision: 7, route: { kind: "preset", presetId: "deepseek", style: "openai", plan: false, baseUrl: "https://api.deepseek.com" } }) });
    const result = () => container.querySelector('[data-settings-target="assistant-test"] [role="status"]')?.textContent ?? "";
    expect(result()).toContain("Connected");
    expect(result()).toContain("deepseek-flash responded in 412 ms.");

    connectionReport = { ok: false, endpoint: "https://api.deepseek.com", model: "deepseek-flash", answeredModel: null, latencyMs: 90, listed: null, tools: false,
      failure: { kind: "balance", status: 402, message: "Insufficient Balance (request_id: 9c1e-04)" } };
    await click("Test connection");
    await settle();
    expect(result()).toContain("Insufficient credit. Add funds with your provider and try again.");
    expect(result()).toContain("The service said: Insufficient Balance");
    expect(result()).not.toContain("request_id");

    // A result belongs to the model it was made for.
    await fill("Model", "deepseek-v4-pro");
    expect(result()).not.toContain("Insufficient credit");
    expect(result()).toContain("Up to two requests");
  });

  function withProfile(thinking = "auto") {
    const baseUrl = "https://api.deepseek.com";
    mockLauncher.config = { ...mockLauncher.config, assistantProvider: "openai", assistantBaseUrl: baseUrl,
      assistantModel: "deepseek-flash", assistant: { schemaVersion: 2, defaultProfileId: "p", profiles: [{
        name: "Lumen", id: "p", revision: 7, model: "deepseek-flash", thinking,
        route: { kind: "preset", presetId: "deepseek", plan: false, style: "openai", baseUrl },
      }] } } as typeof mockLauncher.config;
    mockLauncher.data.config = mockLauncher.config;
  }

  function withTwoProfiles() {
    withProfile();
    const profiles = mockLauncher.config.assistant!.profiles;
    profiles.push({ ...profiles[0], id: "b", name: "Other" });
  }

  async function selectOtherProfile() {
    await act(async () => container.querySelectorAll<HTMLElement>('.vx-lumen-profiles [role="radio"]')[1].click());
  }

  it.each(["Save", "Discard"])("resolves a draft key before switching profiles with %s", async (choice) => {
    withTwoProfiles();
    await render();
    await click("Lumen & MCP");
    await fill("Lumen API key", "replacement");
    await selectOtherProfile();
    expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
    await act(async () => dialogButton(choice).click());
    const edits = commandMock.mock.calls.filter(([name]) => name === "edit_assistant_profile").map(([, args]) => args?.change);
    expect(edits).toEqual([
      ...(choice === "Save" ? [expect.objectContaining({ kind: "saveKey", id: "p" })] : []),
      { kind: "setDefault", id: "b", revision: 7 },
    ]);
    expect(inputValue("Lumen API key")).toBe("");
  });

  it("asks about the Settings key draft before a profile switch in chat", async () => {
    withTwoProfiles();
    statusExtra = { ready: true };
    const original = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_assistant_profiles") return {
        config: mockLauncher.config.assistant,
        statuses: mockLauncher.config.assistant!.profiles.map(({ id }) => ({ id, ready: true })),
      };
      return original(name, args);
    });
    function WithChat() {
      const lumen = useLumen();
      return <>
        <SettingsPage focusAssistant={1} onOpenAssistant={lumen.openLumen} />
        <AssistantDialog open={lumen.open} onOpenChange={lumen.closeLumen} onConfigure={vi.fn()}
          profiles={mockLauncher.config.assistant!.profiles} onMutated={mockLauncher.reload} />
      </>;
    }
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      <I18nextProvider i18n={i18n}><ToastProvider><ConfirmProvider><LumenProvider>
        <LeaveGuardProvider><WithChat /></LeaveGuardProvider>
      </LumenProvider></ConfirmProvider></ToastProvider></I18nextProvider>,
    ));
    await fill("Lumen API key", "replacement");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-settings-target="assistant-status"] button')!.click());
    const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
    onTestFinished(() => layout.mockRestore());
    await act(async () => document.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Profile"]')!.click());
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="b"]')!.click());
    expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
    const stay = [...document.querySelectorAll<HTMLButtonElement>("dialog[open] button")].find((item) => item.textContent === "Stay");
    await act(async () => stay!.click());
    expect(inputValue("Lumen API key")).toBe("replacement");
    expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
  });

  it("keeps the original key destination when the user stays", async () => {
    withProfile();
    await render();
    await click("Lumen & MCP");
    await fill("Lumen API key", "replacement");
    await fill("API address", "https://api.deepseek.com/other");
    expect(inputValue("API address")).toBe("https://api.deepseek.com");
    await act(async () => dialogButton("Stay").click());
    await click("Save key");
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", {
      change: expect.objectContaining({ id: "p", route: expect.objectContaining({ baseUrl: "https://api.deepseek.com" }) }),
    });
  });

  it("releases the test button when a probe finishes while another profile is selected", async () => {
    withTwoProfiles();
    savedKeyEndpoint = "https://api.deepseek.com";
    await render();
    await click("Lumen & MCP");
    const probe = deferred<object>();
    commandMock.mockImplementationOnce(() => probe.promise);
    await click("Test connection");
    await selectOtherProfile();
    await act(async () => probe.resolve({ reachable: true, ok: true }));
    await act(async () => container.querySelectorAll<HTMLElement>('.vx-lumen-profiles [role="radio"]')[0].click());
    expect(inputValue("Model")).toBe("deepseek-flash");
    expect(button("Test connection").disabled).toBe(false);
    expect(container.querySelector(".vx-assistant-checks")).toBeNull();
    expect(container.querySelector(".vx-assistant-test__result")?.textContent).not.toContain("Connected");
  });

  it("uses the saved coding plan after choosing Custom on another profile", async () => {
    withTwoProfiles();
    const other = mockLauncher.config.assistant!.profiles[1];
    other.route = { kind: "preset", presetId: "zhipu", style: "openai", plan: true, baseUrl: "https://open.bigmodel.cn/api/coding/paas/v4" };
    other.model = "glm-5";
    savedKeyEndpoint = "https://open.bigmodel.cn";
    await render();
    await click("Lumen & MCP");
    await select("Service", "custom");
    await selectOtherProfile();
    await click("Test connection");
    expect(commandMock).toHaveBeenCalledWith("test_assistant_connection", {
      target: { id: "b", revision: 7, route: other.route, model: "glm-5" },
    });
    expect(container.querySelector('[data-settings-target="assistant-api-style"]')).toBeNull();
  });

  it("offers only the thinking levels the model takes, names Auto's default, and saves a choice to the profile", async () => {
    withProfile();
    statusExtra = { allowed: ["auto", "off", "low", "high", "max"], defaultLabel: "high" };
    await render();
    await click("Lumen & MCP");
    await settle();
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Thinking"]')!;
    expect(trigger.textContent).toContain("Auto (High)");
    await act(async () => trigger.click());
    const labels = [...document.querySelectorAll<HTMLElement>('[role="option"]')]
      .filter((item) => !item.closest('[aria-hidden="true"]')).map((item) => item.dataset.value);
    expect(labels).toEqual(["auto", "off", "low", "high", "max"]);
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="max"]')!.click());
    await settle();
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: {
      kind: "update", id: "p", revision: 7, thinking: "max", model: "deepseek-flash", reuseKey: false,
      route: { kind: "preset", presetId: "deepseek", plan: false, style: "openai", baseUrl: "https://api.deepseek.com" },
    } });
  });

  it("says when a model works only with thinking off", async () => {
    withProfile("off");
    statusExtra = { allowed: ["off"], defaultLabel: "on" };
    await render();
    await click("Lumen & MCP");
    await settle();
    expect(container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Thinking"]')!.disabled).toBe(true);
    expect(container.textContent).toContain("this model works only with thinking off");
  });

  it("offers the level the service takes when it refuses the saved one", async () => {
    withProfile("max");
    statusExtra = { allowed: ["off"], defaultLabel: "on", notReadyReason: "unsupportedEffort", recoveryEffort: "off" };
    await render();
    await click("Lumen & MCP");
    await settle();
    expect(container.textContent).toContain("The service doesn’t accept “Max” for this model.");
    await click("Use Off");
    await settle();
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: expect.objectContaining({ kind: "update", thinking: "off" }) });
  });

  it("shows each part of the connection test on its own line and offers Auto when only Auto works", async () => {
    withProfile("max");
    savedKeyEndpoint = "https://api.deepseek.com";
    statusExtra = { allowed: ["auto", "off", "max"], defaultLabel: "high" };
    connectionReport = { reachable: true, fieldAccepted: false, signalObserved: false, toolExchangeVerified: false, baselineAccepted: true,
      ok: false, endpoint: "https://api.deepseek.com", model: "deepseek-flash", answeredModel: null, latencyMs: 300, listed: true, tools: false,
      failure: { kind: "unsupportedEffort", status: 400, message: "" } };
    await render();
    await click("Lumen & MCP");
    await click("Test connection");
    await settle();
    const lines = [...container.querySelectorAll<HTMLElement>(".vx-assistant-checks li")].map((item) => item.textContent?.trim());
    expect(lines).toEqual([
      "Reached the service",
      "Refused the thinking setting",
      "Reasoning not checked",
      "Tool exchange not tested",
    ]);
    expect(container.textContent).toContain("The service accepted the first request on Auto.");
    await click("Use Auto");
    await settle();
    expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: expect.objectContaining({ kind: "update", thinking: "auto" }) });
  });

  it("distinguishes local refusal from a failed connection attempt", async () => {
    withProfile("high");
    savedKeyEndpoint = "https://api.deepseek.com";
    await render();
    await click("Lumen & MCP");
    const checks = () => [...container.querySelectorAll(".vx-assistant-checks li")].map((item) => item.textContent);
    commandMock.mockRejectedValueOnce(new LauncherError("assistant.unsupportedEffort"));
    await click("Test connection");
    expect(container.querySelector(".vx-assistant-test__result")?.textContent).toContain("cannot use the selected thinking setting");
    expect.soft(checks()).toEqual(["Connection not checked"]);
    connectionReport = { reachable: null, ok: false, latencyMs: null, failure: { kind: "keyMissing" } };
    await click("Test connection");
    expect.soft(checks()).toEqual(["Connection not checked"]);
    connectionReport = { reachable: false, ok: false, latencyMs: 0, failure: { kind: "network" } };
    await click("Test connection");
    expect(checks()).toEqual(["Didn’t reach the service"]);
  });

  it("distinguishes skipped checks, text-only models and failed tool submissions", async () => {
    withProfile("high");
    savedKeyEndpoint = "https://api.deepseek.com";
    await render();
    await click("Lumen & MCP");
    const check = async (extra: object) => {
      connectionReport = { reachable: true, fieldAccepted: null, signalObserved: false, latencyMs: null,
        toolResultSubmitted: false, toolExchangeVerified: false, tools: false, ok: false, ...extra };
      await click("Test connection");
      await settle();
      return [...container.querySelectorAll(".vx-assistant-checks li")].map((item) => item.textContent);
    };
    expect(await check({ failure: { kind: "unauthorized", status: 401 } })).toEqual([
      "Reached the service", "Thinking setting not checked", "Reasoning not checked", "Tool exchange not tested",
    ]);
    const text = { ok: true, fieldAccepted: true, latencyMs: 12, model: "demo" };
    expect((await check({ ...text, tools: true })).at(-1)).toBe("Tool exchange not tested");
    expect((await check(text)).at(-1)).toBe("This model doesn’t support tools");
    expect((await check({ ...text, ok: false, tools: true, toolResultSubmitted: true })).at(-1))
      .toBe("Didn’t answer after a tool result");
  });

  it.each(["model edit", "section remount"])("refreshes readiness after a probe outlives a %s", async (change) => {
    withProfile("high");
    savedKeyEndpoint = "https://api.deepseek.com";
    statusExtra = { ready: true };
    await render();
    await click("Lumen & MCP");
    const probe = deferred<object>();
    commandMock.mockImplementationOnce(() => probe.promise);
    await click("Test connection");
    if (change === "model edit") await fill("Model", "frag");
    else {
      await click("Game");
      await click("Lumen & MCP");
    }
    expect(container.querySelector(".vx-settings-ready")).not.toBeNull();
    commandMock.mockClear();
    statusExtra = { ready: false, notReadyReason: "unsupportedEffort" };
    await act(async () => probe.resolve({ ok: false, reachable: true, fieldAccepted: false }));
    if (change === "model edit") await fill("Model", "deepseek-flash");
    expect(container.querySelector(".vx-settings-ready")).toBeNull();
    expect(commandMock).toHaveBeenCalledWith("list_assistant_profiles");
    expect(container.querySelector(".vx-assistant-checks")).toBeNull();
  });

  it("refreshes the active status and profile list after a thinking refusal and a successful retest", async () => {
    withProfile("high");
    savedKeyEndpoint = "https://api.deepseek.com";
    await render();
    await click("Lumen & MCP");
    for (const ready of [false, true]) {
      commandMock.mockClear();
      statusExtra = { ready, notReadyReason: ready ? null : "unsupportedEffort" };
      connectionReport = { ok: ready, reachable: true, fieldAccepted: ready, baselineAccepted: null };
      await click("Test connection");
      await settle();
      expect(commandMock).toHaveBeenCalledWith("get_assistant_status");
      expect(commandMock).toHaveBeenCalledWith("list_assistant_profiles");
      expect(Boolean(container.querySelector(".vx-settings-ready"))).toBe(ready);
    }
  });

  it("does not count a refused tool round trip as connected", async () => {
    withProfile();
    savedKeyEndpoint = "https://api.deepseek.com";
    statusExtra = { allowed: ["auto"], defaultLabel: "high" };
    connectionReport = { reachable: true, fieldAccepted: null, signalObserved: true, toolExchangeVerified: true, baselineAccepted: null,
      ok: true, endpoint: "https://api.deepseek.com", model: "deepseek-flash", answeredModel: "deepseek-flash", latencyMs: 300, listed: true, tools: true, failure: null };
    await render();
    await click("Lumen & MCP");
    await click("Test connection");
    await settle();
    const lines = [...container.querySelectorAll<HTMLElement>(".vx-assistant-checks li")].map((item) => item.textContent?.trim());
    expect(lines).toEqual([
      "Reached the service",
      "Thinking is on Auto, nothing to check",
      "Reasoning came back with the reply",
      "Answered after a tool result",
    ]);
    expect(container.querySelectorAll('.vx-assistant-checks [data-state="ok"]').length).toBe(3);
  });

  it("names the Client ID field in the interface language", async () => {
    mockLauncher.config.microsoftClientId = "";
    await render({}, "zh-CN");
    const field = container.querySelector<HTMLElement>('[data-settings-target="general-client-id"]')!;
    expect(field.querySelector("input")!.getAttribute("aria-label")).toBe("Microsoft 应用 Client ID");
  });

  it("labels the Client ID as optional when a built-in Microsoft app is available", async () => {
    mockLauncher.config.microsoftClientId = "";
    commandMock.mockImplementationOnce(async () => ({ curseforgeConfigured: false, microsoftBuiltin: true }));
    await render();
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Microsoft Client ID (optional)"]')!;
    expect(input.closest("label")?.textContent).toContain("Microsoft Client ID (optional)");
    expect(input.placeholder).toBe("Leave empty to use the built-in app");
    expect(container.textContent).toContain("A built-in Microsoft app is available. Leave this field empty to use it.");
  });
});

describe("section actions", () => {
  it.each([
    ["choose Stable", "auto", "stable"],
    ["reset About", "stable", "auto"],
  ] as const)("keeps the saved channel after a failed refresh and Settings remount (%s)", async (action, before, after) => {
    const initial = mockLauncher.data;
    initial.config.updateChannel = before;
    initial.capabilities.launcherPrerelease = true;
    const normal = commandMock.getMockImplementation()!;
    let reads = 0;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "bootstrap") {
        if (++reads === 1) return initial;
        throw new LauncherError("config.busy");
      }
      if (name === "list_running_games") return [];
      return normal(name, args);
    });
    // Keep the real controller alive while the player leaves and reopens Settings.
    function Controller({ visible }: { visible: boolean }) {
      mockLauncher = useLauncherController();
      return visible && mockLauncher.bootstrapped ? createElement(SettingsPage, { reviewUpdates: 1 }) : null;
    }
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    const show = (visible: boolean) => act(async () => root.render(
      createElement(I18nextProvider, { i18n }, createElement(ToastProvider, null,
        createElement(LeaveGuardProvider, null, createElement(Controller, { visible })))),
    ));
    await show(true);
    if (action === "choose Stable") {
      await select("Update channel", "stable");
    } else {
      await click("Reset section");
      await act(async () => dialogButton("Reset section").click());
    }
    await settle();
    expect(reads).toBe(2);
    expect.soft(mockLauncher.data.config.updateChannel).toBe(after);
    await show(false);
    await show(true);
    expect.soft(mockLauncher.config.updateChannel).toBe(after);
    await toggle("Check for updates on startup");
    expect(commandMock).toHaveBeenCalledWith("set_launcher_update_preferences", {
      checkForUpdates: false, updateSource: "auto", updateChannel: after,
    });
  });

  it.each(["stable", "beta"] as const)("resets About from %s to auto and clears only an incompatible result", async (previous) => {
    mockLauncher.config.updateChannel = previous;
    mockLauncher.data.capabilities.launcherPrerelease = true;
    vi.mocked(mockLauncher.reload).mockRejectedValueOnce(new LauncherError("config.busy"));
    await render();
    await click("About");
    await click("Reset section");
    await act(async () => dialogButton("Reset section").click());
    await settle();
    expect.soft(commandMock).toHaveBeenCalledWith("set_launcher_update_preferences", {
      checkForUpdates: defaults.checkForUpdates, updateSource: defaults.updateSource, updateChannel: "auto",
    });
    expect.soft(mockLauncher.config.updateChannel).toBe("auto");
    expect(updates.current.sourceChanged).toHaveBeenCalledTimes(previous === "stable" ? 1 : 0);
  });

  it("resets daylight and the custom background without changing the Players default", async () => {
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
      removeItem: (key: string) => storage.delete(key),
    });
    mockLauncher.config.defaultSkin = "alex";
    mockLauncher.config.customBackground = "C:\\SyntheticFixture\\background.png";
    try {
      await render();
      await click("Appearance");
      const daylight = container.querySelector<HTMLInputElement>('[data-settings-target="appearance-ambient-daylight"] input')!;
      await act(async () => daylight.click());
      expect(readAmbientDaylightEnabled()).toBe(true);
      await click("Reset section");
      await act(async () => dialogButton("Reset section").click());
      expect.soft(mockLauncher.config.defaultSkin).toBe("alex");
      expect.soft(savedPatch()).not.toHaveProperty("defaultSkin");
      expect.soft(readAmbientDaylightEnabled()).toBe(false);
      expect.soft(commandMock).toHaveBeenCalledWith("set_launcher_background", { path: null });
      expect.soft(mockLauncher.config.customBackground).toBeNull();
      expect(daylight.checked).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("resets the current section to defaults after confirmation", async () => {
    await render();
    await click("Game");
    await fill("Game window width", "1600");
    await blurField("Game window width");
    await settle();
    expect(saveConfigMock).toHaveBeenCalledTimes(1);
    saveConfigMock.mockClear();
    const reset = container.querySelector<HTMLButtonElement>(".vx-settings-reset-slot button")!;
    await act(async () => reset.click());
    const dialog = leaveDialog()!;
    expect(dialog.textContent).toContain("Reset Game to defaults?");
    const confirm = [...dialog.querySelectorAll<HTMLButtonElement>("button")]
      .find((candidate) => candidate.textContent?.trim() === "Reset section")!;
    await act(async () => confirm.click());
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ screenWidth: defaults.screenWidth, versionIsolation: defaults.versionIsolation }),
      { preserveAppearance: true },
    );
  });

  it("turns the patched LWJGL library off with its own switch and resets it with Java, never the note's flag", async () => {
    mockLauncher.config.patchedLwjglNoticeShown = true;
    mockLauncher.data.config.patchedLwjglNoticeShown = true;
    await render();
    await click("Java");
    const row = container.querySelector<HTMLElement>('[data-settings-target="java-patched-lwjgl"]')!;
    const input = row.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    expect(input.checked).toBe(true);
    expect(input.labels?.[0]?.textContent).toBe("Use the patched LWJGL core library");
    expect(document.getElementById(input.getAttribute("aria-describedby")!)?.textContent)
      .toContain("On some PCs, keeps Minecraft 1.14 to 1.21.x from crashing right at start by using a fixed lwjgl.dll.");
    expect(row.querySelector("button.vx-learn-more")?.textContent).toBe("Learn more");

    await toggle("Use the patched LWJGL core library");
    await settleSave();
    expect(saveConfigMock.mock.calls.at(-1)?.[0]).toMatchObject({ usePatchedLwjgl: false });
    saveConfigMock.mockClear();

    await click("Reset section");
    await act(async () => dialogButton("Reset section").click());
    await settle();
    expect(saveConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ usePatchedLwjgl: true, patchedLwjglNoticeShown: true }),
      { preserveAppearance: true },
    );
  });

  it("names LWJGL and its license on About, with the explanation one click away", async () => {
    await render();
    await click("About");
    const plate = container.querySelector<HTMLElement>(".vx-settings-about dl")!;
    const row = plate.querySelector<HTMLElement>('[data-settings-target="about-lwjgl"]')!;
    expect(row.previousElementSibling?.textContent).toBe("LWJGL");
    expect(row.textContent).toContain("BSD-3-Clause, for the patched lwjgl.dll");
    expect(row.querySelector("button.vx-learn-more")?.textContent).toBe("Learn more");
  });

  it.each(["success", "reset.credentialsPending", "reset.secretsLocked", "deleteFailed"])(
    "clears Aurora image history only after a committed launcher reset (%s)", async outcome => {
      const remove = vi.fn(() => {
        const request = {} as IDBOpenDBRequest;
        queueMicrotask(() => request[outcome === "deleteFailed" ? "onerror" : "onsuccess"]?.call(request, new Event("done")));
        return request;
      });
      vi.stubGlobal("indexedDB", { deleteDatabase: remove });
      onTestFinished(() => { vi.unstubAllGlobals(); });
      const original = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "reset_launcher_state" && outcome.startsWith("reset.")) throw new LauncherError(outcome);
        if (name === "get_config") return defaults;
        return original(name, args);
      });
      await render();
      await click("Restore initial state");
      await act(async () => dialogButton("Restore now").click());
      await settle();
      if (outcome === "reset.secretsLocked") expect(remove).not.toHaveBeenCalled();
      else expect(remove).toHaveBeenCalledWith("voxelight-lumen-images");
      if (outcome === "deleteFailed") expect(document.body.textContent).toContain("couldn’t erase saved Lumen chats");
    },
  );

  it("imports a preset and adopts the committed configuration", async () => {
    mocks.open.mockResolvedValue("C:\\SyntheticFixture\\preset.json");
    await render();
    await click("Import preset");
    await settle();
    expect(commandMock).toHaveBeenCalledWith("import_launcher_config", { path: "C:\\SyntheticFixture\\preset.json" });
    expect(mockLauncher.config.effects).toBe("lite");
    expect(container.textContent).toContain("Preset imported.");
  });

  it("says that a preset is in although the launcher could not refresh, and retries only that", async () => {
    mocks.open.mockResolvedValue("C:\\SyntheticFixture\\preset.json");
    vi.mocked(mockLauncher.reload).mockRejectedValueOnce(new LauncherError("config.busy"));
    await render();
    await click("Import preset");
    await settle();
    const messages = container.querySelector<HTMLElement>(".vx-settings-rail-messages")!;
    expect(messages.textContent).toContain("Preset imported.");
    expect(messages.querySelector("[role=alert]")?.textContent).toContain("could not refresh");
    await act(async () => messages.querySelector("button")!.click());
    await settle();
    expect(mockLauncher.reload).toHaveBeenCalledTimes(2);
    expect(commandMock.mock.calls.filter(([name]) => name === "import_launcher_config")).toHaveLength(1);
    expect(container.querySelector(".vx-settings-rail-messages [role=alert]")).toBeNull();
  });

  it("persists a custom background through its own command and patches the draft", async () => {
    mocks.open.mockResolvedValue("C:\\SyntheticFixture\\background.png");
    await render();
    await click("Appearance");
    await click("Choose background");
    await settle();
    expect(commandMock).toHaveBeenCalledWith("set_launcher_background", { path: "C:\\SyntheticFixture\\background.png" });
    expect(saveConfigMock).not.toHaveBeenCalled();
  });

  it("reopens the section that was active before leaving", async () => {
    await render();
    await click("Appearance");
    expect(container.querySelector(".vx-settings-section h2")?.textContent).toBe("Appearance");
    await act(async () => root.render(null));
    await render();
    expect(container.querySelector(".vx-settings-section h2")?.textContent).toBe("Appearance");
  });

  it("starts a newly opened section at its top", async () => {
    container.classList.add("vx-app-main");
    const scrollTo = vi.fn();
    container.scrollTo = scrollTo as unknown as typeof container.scrollTo;
    await render();
    expect(scrollTo).not.toHaveBeenCalled();
    await click("Appearance");
    expect(scrollTo).toHaveBeenCalledTimes(1);
    expect(scrollTo).toHaveBeenCalledWith(expect.objectContaining({ top: 0 }));
  });

  it("uses only seven section rail entries with the registry order", async () => {
    await render();
    const labels = [...container.querySelectorAll(".vx-rail-nav button")].map((item) => item.textContent?.trim());
    expect(labels).toEqual(["General", "Appearance", "Game", "Java", "Downloads", "Lumen & MCP", "About"]);
  });
});

describe("settings layout styles", () => {
  const css = () => readFileSync(join(dirname(fileURLToPath(import.meta.url)), "settings.css"), "utf8").replace(/\s+/g, " ");

  it("puts the title column at 200 px and caps controls at 640 px", () => {
    expect(css()).toContain(".vx-settings-section .vx-settings-group { display: grid; grid-template-columns: 200px minmax(0, 1fr);");
    expect(css()).toContain("grid-template-columns: 200px minmax(0, 1fr);");
    expect(css()).toContain(".vx-settings-fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); column-gap: var(--space-5); row-gap: var(--space-5); max-width: 640px; }");
    expect(css()).toContain("@container (max-width: 720px)");
  });

  it("keeps the search popover below the field and caps it at 320 px", () => {
    const source = css();
    expect(source).toContain(".vx-settings-search-results { position: absolute;");
    expect(source).toContain("max-block-size: 320px;");
    expect(source).toContain("inset-block-start: calc(100% + var(--space-1));");
  });

  it("holds the reveal outline for the 1.5 second highlight", () => {
    const source = css();
    expect(source).toContain("animation: vx-settings-target-reveal var(--duration-highlight) linear forwards;");
    expect(source).toContain("0%, 65% { outline-color: var(--accent-indicator); }");
  });

  it("pins the save status in the rail and keeps every group on the title grid", () => {
    const source = css();
    expect(source).toContain(".vx-settings-rail > .vx-settings-save-status { position: sticky; inset-block-start: var(--space-4);");
    expect(source).not.toContain(".vx-settings-group--untitled");
  });

  it("uses one-line search rows without repeating the section name", () => {
    const source = css();
    expect(source).toContain("min-block-size: var(--row-sm);");
    expect(source).not.toContain(".vx-settings-search-result__section");
  });

  it("keeps override rows at 44 px on one ellipsised line and the slider label on the control edge", () => {
    const source = css();
    expect(source).toContain(".vx-settings-overrides .vx-list-row { min-block-size: var(--row-md); padding-block: 0; padding-inline: 0; }");
    expect(source).toContain(".vx-settings-overrides .vx-list-row__title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }");
    expect(source).toContain(".vx-settings-range { display: grid; gap: var(--space-2); min-width: 0; color: var(--text-primary); font: var(--type-label); }");
    expect(source).toContain('.vx-settings-range input[type="range"] { width: 100%; margin-inline: 0; accent-color: var(--accent-indicator); }');
    expect(source).not.toContain("padding-inline: var(--space-2); color: var(--text-primary); font: var(--type-label);");
  });

  it("keeps the folder line on one row and gives the number fields their spec widths", () => {
    const source = css();
    expect(source).toContain(".vx-settings-folder-band { padding-block: var(--space-4); border-top: var(--rule); }");
    expect(source).toContain(".vx-settings-section > header + .vx-settings-folder-band { border-top: 0; }");
    expect(source).toContain(".vx-settings-folder-line { display: flex; flex-wrap: nowrap; align-items: center; gap: var(--space-2) var(--space-3); min-width: 0; }");
    expect(source).toContain(".vx-settings-folder-line > svg { flex: none; }");
    expect(source).toContain(".vx-settings-folder-line p { flex: 1 1 0; min-width: 0;");
    expect(source).toContain(".vx-settings-folder-line .vx-button { flex: none; }");
    expect(source).not.toContain("margin-inline-start: auto;");
    for (const target of ["java-max-memory", "java-initial-memory", "downloads-concurrency", "downloads-limit"]) {
      expect(source, target).toContain(`[data-settings-target="${target}"] input`);
    }
    for (const target of ["game-window-width", "game-window-height", "downloads-proxy-port", "assistant-mcp-port"]) {
      expect(source, target).toContain(`[data-settings-target="${target}"] input`);
    }
    expect(source).toContain("inline-size: var(--field-width-sm);");
    expect(source).toContain("inline-size: var(--field-width-number);");
    expect(source).not.toContain('[data-settings-target="java-jvm-arguments"] { grid-column: 1 / -1; }');
    expect(source).toContain('[data-settings-target="java-jvm-arguments"] input { font-family: var(--font-mono); }');
  });

  it("gives the idle save slot, field hints and the system accent the shared meta type", () => {
    const source = css();
    expect(source).toContain(".vx-settings-save-status__hint { display: flex; align-items: center; min-block-size: var(--lh-body); margin: 0; padding-inline-start: calc(var(--icon-sm) + var(--space-2)); color: var(--text-tertiary); font: var(--type-meta); overflow-wrap: anywhere; }");
    expect(source).toContain(".vx-settings-check small, .vx-settings-fields small { color: var(--text-tertiary); font: var(--type-meta); }");
    expect(source).toContain(".vx-settings-system-accent { display: inline-flex; align-items: center; gap: var(--space-2); min-width: 0; color: var(--text-tertiary); font: var(--type-meta); overflow-wrap: anywhere; }");
  });

  it("wraps long pseudo-locale copy inside the reading column", () => {
    const source = css();
    expect(source).toMatch(/\.vx-settings-section > header p \{[^}]*overflow-wrap: anywhere;/);
    expect(source).toMatch(/\.vx-settings-group > p \{[^}]*overflow-wrap: anywhere;/);
    expect(source).toMatch(/\.vx-settings-reset-well__body p \{[^}]*overflow-wrap: anywhere;/);
  });

  it("gives invalid inputs a red edge and the field error line the meta danger type", () => {
    const controls = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../design/controls.css"), "utf8")
      .replace(/\s+/g, " ");
    expect(controls).toContain(':is(input, select, textarea)[aria-invalid="true"] { border-color: var(--danger); }');
    expect(controls).toContain(".vx-field__error { display: block; margin: 0; color: var(--danger); font: var(--type-meta); overflow-wrap: anywhere; }");
  });
});

describe("settings search index coverage", () => {
  it("finds every rendered target and control label in its own section", async () => {
    Object.assign(mockLauncher.config, {
      accentSource: "custom", accentColor: "#123456", customBackground: "background.png",
      proxyMode: "custom", proxyHost: "localhost", proxyPort: 8080, downloadSource: "auto",
    });
    savedKeyUnconfirmed = true;
    updates.current.result = {
      currentVersion: "1.0", latestVersion: "1.1", status: "newer", installerSize: 1024,
      source: "github", releaseUrl: "https://example.invalid", notes: null,
    };
    await render();
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    const t = (key: string) => i18n.t(key);
    for (const { id } of settingsSectionRegistry.enabled({})) {
      await click(t(`settings:section.${id}`));
      if (id === "assistant") await click("Start MCP server");
      const section = container.querySelector<HTMLElement>(".vx-settings-section")!;
      const indexed = new Set(settingsIndex.filter((entry) => entry.section === id).map((entry) => entry.target));
      const targets = [...section.querySelectorAll<HTMLElement>("[data-settings-target]")];
      expect.soft(targets.map((row) => row.dataset.settingsTarget!).filter((target) => !indexed.has(target)), id).toEqual([]);

      const controls = section.querySelectorAll<HTMLElement>('input, button, a[href], [role="radiogroup"], [role="group"][aria-label]');
      for (const control of controls) {
        const label = control.getAttribute("aria-label") ?? control.closest("dd")?.previousElementSibling?.textContent ?? control.textContent!.trim();
        const target = control.closest<HTMLElement>("[data-settings-target]")?.dataset.settingsTarget;
        const matches = searchSettings(label, t).filter(({ entry }) => entry.section === id);
        expect.soft(matches.map(({ entry }) => entry.target), `${id} / ${label}`).toContain(target);
      }
    }
  });

  it.each([
    ["General", "CurseForge API Key"],
    ["Lumen & MCP", "Lumen API key"],
  ])("focuses the Save key action in %s when enabled", async (section, label) => {
    await render();
    await click(section);
    await fill(label, "fixture-key");
    await search("Save key");
    const result = searchResults().find((option) => option.closest('[role="group"]')?.getAttribute("aria-label") === section);
    await act(async () => result!.click());
    await wait(60);
    expect(document.activeElement).toBe(button("Save key"));
  });

  it("focuses the proxy username while Save proxy credentials is disabled", async () => {
    Object.assign(mockLauncher.config, { proxyMode: "custom", proxyHost: "localhost", proxyPort: 8080 });
    await render();
    commandMock.mockImplementationOnce(async () => ({ proxyCredentialsConfigured: true }));
    await click("Downloads");
    await search("Save proxy credentials");
    await act(async () => searchResults()[0].click());
    await wait(60);
    expect(button("Save proxy credentials").disabled).toBe(true);
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Proxy username");
  });

  it("lists a detected proxy by its address and source without naming Windows twice", async () => {
    await render();
    commandMock.mockImplementation(async (name: string) => name === "detect_local_proxies" ? {
      systemProxy: null, autoConfigUrl: null, candidates: [
        { source: "windowsSystem", url: "http://127.0.0.1:7897", host: "127.0.0.1", port: 7897, label: "Windows" },
        { source: "environment", url: "http://corp.example:8080", host: "corp.example", port: 8080, label: "HTTPS_PROXY" },
        { source: "localPort", url: "http://127.0.0.1:3128", host: "127.0.0.1", port: 3128, label: "" },
      ],
    } : null);
    await click("Downloads");
    await click("Detect local proxy");
    await wait(60);
    const rows = [...document.querySelectorAll(".vx-proxy-detected__meta")].map((row) => row.textContent?.replace(/\s+/g, " ").trim());
    expect(rows).toEqual(["Windows system proxy", "Environment variable HTTPS_PROXY", "Local proxy port"]);
  });

  it("reveals proxy mode when the credentials section is hidden", async () => {
    await render();
    await search("Save proxy credentials");
    await act(async () => searchResults()[0].click());
    await wait(60);
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Launcher proxy mode");
  });

  it("returns every indexed label in the search popover", async () => {
    await render();
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    for (const entry of settingsIndex) {
      await search(i18n.t(entry.labelKey, { shortcut: "Ctrl+Shift+K" }));
      expect(searchResult(entry.target), `${entry.target}`).toBeTruthy();
    }
  }, 30000);
});
