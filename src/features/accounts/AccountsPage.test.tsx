// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { GlassProvider } from "../../visual/glass/GlassSystem";
import { command, defaults, events, type Account, type Bootstrap } from "../../lib/launcher";
import { useDefaultSkin } from "../../lib/defaultSkin";
import type { PlayerProfile } from "../../lib/playerProfile";
import type { LauncherContextValue } from "../../app/controller/types";
import { createLauncherI18n } from "../../i18n";
import { ConfirmContext, ConfirmProvider, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { AccountsPage } from "./AccountsPage";
import { LoginDialog } from "./LoginDialog";

const mocks = vi.hoisted(() => ({
  character: vi.fn(),
  open: vi.fn(),
  openUrl: vi.fn(),
}));
const commandMock = vi.mocked(command);
const defaultSkinMock = vi.mocked(useDefaultSkin);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let mockLauncher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;
let reducedMotion = false;
let highContrast = false;
let reducedTransparency = false;
let effects: "full" | "lite" = "full";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  events: vi.fn(async () => () => {}),
  desktop: true,
}));
vi.mock("../../lib/defaultSkin", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/defaultSkin")>()),
  useDefaultSkin: vi.fn(),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => mockLauncher,
}));
let dropSkins = (_paths: string[]) => {};
vi.mock("../../app/FileDropContext", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../app/FileDropContext")>()),
  useFileDrop: (handle: (files: { skins: string[] }) => unknown) => { dropSkins = (skins) => { handle({ skins }); }; },
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects, reducedMotion, reducedTransparency, highContrast }),
  useOptionalAppearance: () => ({ effects, reducedMotion, reducedTransparency, highContrast }),
}));
vi.mock("../../visual/character/CharacterCanvas", () => ({
  CharacterCanvas: (props: unknown) => {
    mocks.character(props);
    return null;
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.open }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: mocks.openUrl }));

const microsoft: Account = {
  id: "fixture-classic",
  username: "CyanFixture",
  uuid: "11111111111111111111111111111111",
  type: "microsoft",
  isSelected: true,
  skinUrl: "fixture-skin",
  skinModel: "slim",
};
const authlib: Account = {
  id: "fixture-authlib",
  username: "AmberFixture",
  uuid: "22222222222222222222222222222222",
  type: "authlib",
  isSelected: false,
  skinUrl: null,
  skinModel: "classic",
  authlibServer: "https://auth.example.invalid/api/",
};
const offline: Account = {
  id: "fixture-offline",
  username: "OfflineFixture",
  uuid: "33333333333333333333333333333333",
  type: "offline",
  isSelected: false,
  skinUrl: null,
  skinModel: "classic",
};
const profile: PlayerProfile = {
  id: microsoft.uuid,
  name: microsoft.username,
  skins: [{ id: "skin", state: "ACTIVE", url: "fixture-skin", variant: "slim" }],
  capes: [{ id: "cape", state: "ACTIVE", url: "fixture-cape", alias: "Fixture cape" }],
};
const device = {
  sessionId: "device-fixture",
  userCode: "TEST-CODE",
  verificationUri: "https://microsoft.com/devicelogin",
  expiresIn: 30,
  interval: 5,
  message: "Fixture authorization",
};

function fixture(): LauncherContextValue {
  const config = { ...defaults, microsoftClientId: "fixture-client-id", defaultSkin: "steve" as const };
  const data: Bootstrap = {
    config,
    accounts: [microsoft, authlib, offline],
    instances: [],
    installedVersions: [],
    capabilities: {},
  };
  return {
    bootstrapped: true,
    data,
    config,
    manifest: null,
    activeAccount: microsoft,
    accountAppearance: {
      profile,
      setProfile: vi.fn(),
      skinUrl: "fixture-skin",
      model: "slim",
      capeUrl: "fixture-cape",
      hasAccountSkin: true,
      loading: false,
      error: "",
      refresh: vi.fn(),
    },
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

function setAccounts(accounts: Account[]) {
  mockLauncher.data.accounts = accounts;
  mockLauncher.activeAccount = accounts.find((account) => account.isSelected);
}

function setMicrosoftClient(builtin: boolean, clientId: string) {
  mockLauncher.config.microsoftClientId = clientId;
  mockLauncher.data.capabilities.microsoftBuiltinClientId = builtin;
}

function setAppearance(patch: Partial<LauncherContextValue["accountAppearance"]>) {
  mockLauncher.accountAppearance = { ...mockLauncher.accountAppearance, ...patch };
}

async function render(language: "en-US" | "zh-CN" = "en-US") {
  const i18n = createLauncherI18n(language, language);
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock },
      createElement(GlassProvider, { effects: "lite", reducedMotion: true }, createElement(AccountsPage))))));
}

function button(label: string, scope: ParentNode = container): HTMLButtonElement {
  const found = Array.from(scope.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

function buttonContaining(label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.includes(label));
  if (!found) throw new Error(`Missing button containing: ${label}`);
  return found;
}

async function click(label: string) {
  await act(async () => button(label).click());
}

async function clickElement(element: HTMLElement) {
  await act(async () => element.click());
}

async function fill(label: string, value: string) {
  const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!input) throw new Error(`Missing input: ${label}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function main() {
  const element = container.querySelector<HTMLElement>(".vx-accounts-main");
  if (!element) throw new Error("Missing workshop main column");
  return element;
}

function stage() {
  const element = container.querySelector<HTMLElement>(".vx-appearance-preview");
  if (!element) throw new Error("Missing skin stage");
  return element;
}

function accountsCss() {
  return readFileSync(join(dirname(fileURLToPath(import.meta.url)), "accounts.css"), "utf8").replace(/\s+/g, " ");
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.getAttribute("role") === "combobox" ? new DOMRect(24, 200, 280, 44) : new DOMRect();
  });
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mockLauncher = fixture();
  reducedMotion = false;
  highContrast = false;
  reducedTransparency = false;
  effects = "full";
  mocks.character.mockReset();
  mocks.open.mockReset();
  mocks.openUrl.mockReset();
  commandMock.mockReset();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  commandMock.mockImplementation(async (name, args) => {
    if (name === "choose_launcher_path") {
      const picked = await mocks.open();
      return typeof picked === "string" ? [picked] : picked;
    }
    if (name === "begin_microsoft_login") return device;
    if (name === "login_authlib") return {
      status: "selectProfile",
      sessionId: "authlib-session",
      profiles: [{ id: "profile-one", name: "First" }, { id: "profile-two", name: "Second" }],
      account: null,
    };
    if (name === "save_config") return args?.config;
    if (name === "save_appearance_config") return mockLauncher.config;
    if (["upload_account_skin", "reset_account_skin", "select_account_cape", "get_player_profile"].includes(name)) return profile;
    if (name === "poll_microsoft_login") return { status: "pending", retryAfterSeconds: 5, account: null };
    if (name === "read_skin_preview") return "data:image/png;base64,fixture-local";
    return null;
  });
  defaultSkinMock.mockReturnValue({
    skin: { id: "steve", name: "Steve", dataUrl: "fixture-steve", model: "classic" },
    loading: false,
    error: "",
    refresh: vi.fn(),
  });
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: vi.fn(() => "blob:fixture-local") });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: vi.fn() });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("players page", () => {
  it("introduces accounts and the skin workshop with one page title", async () => {
    await render();
    expect(container.querySelector("h1")?.textContent).toBe("Players");
    expect(container.querySelector(".vx-page-header__text p")?.textContent).toBe("Accounts and skin workshop.");
  });

  it("uses account terminology and localized model names while retaining the Players page title", async () => {
    await render("zh-CN");
    expect(container.querySelector("h1")?.textContent).toBe("角色");
    expect(button("添加账号").textContent?.trim()).toBe("添加");
    expect(container.textContent).not.toContain("添加角色");
    expect(container.textContent).not.toMatch(/Classic|Slim/);
  });

  it("builds the accounts rail from one section heading, a count and a text Add action", async () => {
    await render();
    const rail = container.querySelector<HTMLElement>(".vx-account-list")!;
    expect(rail.classList.contains("vx-rail")).toBe(true);
    expect(rail.getAttribute("aria-label")).toBe("Accounts");
    expect(rail.querySelector("h2")?.textContent).toBe("Accounts");
    expect(rail.querySelector(".vx-section-heading__count")?.textContent).toBe("3");
    const add = button("Add account", rail);
    expect(add.textContent?.trim()).toBe("Add");
    expect(add.classList.contains("vx-button--icon")).toBe(false);
    expect(add.classList.contains("vx-button--secondary")).toBe(true);
    expect(rail.querySelectorAll('[role="option"]')).toHaveLength(3);
  });

  it("marks the current account with aria-current and one neutral selection fill", async () => {
    await render();
    const current = container.querySelector<HTMLButtonElement>('.vx-account-choice[aria-current="true"]')!;
    expect(current.getAttribute("aria-label")).toBe("Current CyanFixture");
    expect(current.closest(".vx-account-row")?.getAttribute("data-selected")).toBe("true");
    expect(current.closest(".vx-rail-list__item")?.getAttribute("data-selected")).toBe("true");
    expect(current.querySelector(".vx-account-row__avatar")?.getAttribute("aria-hidden")).toBe("true");
  });

  it("roves the rail with arrow keys and makes activating the current row a no-op", async () => {
    await render();
    const current = container.querySelector<HTMLButtonElement>('.vx-account-choice[aria-current="true"]')!;
    current.focus();
    expect(document.activeElement).toBe(current);
    commandMock.mockClear();
    await clickElement(current);
    expect(commandMock).not.toHaveBeenCalled();
    await act(async () => current.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(button("Select AmberFixture"));
    expect(current.tabIndex).toBe(-1);
    expect(button("Select AmberFixture").tabIndex).toBe(0);
  });

  it("shows the selected account name once in the main column and keeps its type in a badge", async () => {
    await render();
    expect(main().querySelector(".vx-account-identity h2")?.textContent).toBe("CyanFixture");
    expect(main().querySelector(".vx-account-identity .vx-badge")?.textContent).toBe("Microsoft");
    const occurrences = main().textContent?.match(/CyanFixture/g) ?? [];
    expect(occurrences).toHaveLength(1);
  });

  it("keeps one solid primary in account mode, local mode and the empty state", async () => {
    await render();
    const primaries = () => container.querySelectorAll(".vx-accounts-workspace .vx-button--primary").length;
    expect(primaries()).toBe(1);
    expect(button("Upload skin").classList.contains("vx-button--primary")).toBe(true);

    await click("Local preview");
    expect(primaries()).toBe(1);
    expect(button("Import PNG").classList.contains("vx-button--primary")).toBe(true);

    setAccounts([]);
    await render();
    expect(container.querySelectorAll(".vx-accounts-workspace .vx-button--primary")).toHaveLength(1);
    expect(container.querySelector(".vx-account-list .vx-button--primary")?.textContent).toContain("Add account");
  });

  it("rests the Aurora preview while a game is running in another window", async () => {
    mockLauncher.running = [{ gameId: "Aurora" }] as typeof mockLauncher.running;
    await render();
    vi.useFakeTimers();
    await act(async () => { window.dispatchEvent(new Event("blur")); });
    await act(async () => vi.advanceTimersByTimeAsync(2000));
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ paused: true }));
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ paused: false }));
  });

  it("renders the two stage tools in account and local modes and exposes the pressed visual", async () => {
    await render();
    const tools = stage().querySelector<HTMLElement>(".vx-appearance-stage-tools")!;
    expect(tools.querySelectorAll("button")).toHaveLength(2);
    const rotate = tools.querySelector<HTMLButtonElement>('[aria-label="Auto-rotate"]')!;
    expect(rotate.getAttribute("aria-pressed")).toBe("true");
    await clickElement(rotate);
    expect(rotate.getAttribute("aria-pressed")).toBe("false");
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ autoRotate: false }));
    await click("Local preview");
    expect(stage().querySelector(".vx-appearance-stage-tools")).not.toBeNull();
    expect(mocks.character).toHaveBeenCalledWith(expect.objectContaining({ animation: "idle" }));

    const css = accountsCss();
    expect(css).toContain('.vx-appearance-stage-tools .vx-button[aria-pressed="true"] { background: var(--fill-pressed);');
    expect(css).toContain("color: var(--accent-ink);");
  });

  it("keeps the pedestal in the stage and stops its dial in calm tiers", async () => {
    await render();
    let pedestal = container.querySelector<HTMLElement>(".vx-skin-pedestal")!;
    expect(pedestal.getAttribute("data-rotating")).toBe("true");
    expect(pedestal.getAttribute("data-lighting")).toBe("celadon");
    // The lighting segmented uses the short label; the long one lives in the tooltip.
    expect(button("Hearth").querySelector("span[title]")?.getAttribute("title")).toBe("Hearth amber");
    await click("Hearth");
    expect(pedestal.getAttribute("data-lighting")).toBe("hearth");
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ lighting: "hearth" }));

    effects = "lite";
    await render();
    pedestal = container.querySelector<HTMLElement>(".vx-skin-pedestal")!;
    expect(pedestal.getAttribute("data-rotating")).toBe("false");
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ freeze: true, autoRotate: false }));
    expect(button("Auto-rotate").disabled).toBe(true);

    effects = "full";
    reducedMotion = true;
    await render();
    expect(container.querySelector(".vx-skin-pedestal")?.getAttribute("data-rotating")).toBe("false");
    expect(button("Auto-rotate").disabled).toBe(true);

    reducedMotion = false;
    highContrast = true;
    await render();
    expect(container.querySelector(".vx-skin-pedestal")?.getAttribute("data-rotating")).toBe("false");
    expect(button("Auto-rotate").disabled).toBe(true);

    highContrast = false;
    setAppearance({ profile: { ...profile, skins: [], capes: [] }, skinUrl: undefined, capeUrl: undefined, hasAccountSkin: false });
    await render();
    expect(container.querySelector(".vx-skin-pedestal")).toBeNull();
  });

  it("keeps the stage tools disabled in Lite, where the character is a frozen still", async () => {
    effects = "lite";
    await render();
    expect(button("Reset view").disabled).toBe(true);
    expect(button("Auto-rotate").disabled).toBe(true);
    expect(button("Auto-rotate").getAttribute("aria-pressed")).toBe("false");
  });

  it("draws the contact shadow only under a rendered skin and never in high contrast or forced colors", () => {
    const css = accountsCss();
    const shadow = '.vx-appearance-preview__viewport[data-has-skin="true"]::after';
    expect(css).toContain(`${shadow} { content: "";`);
    expect(css).not.toMatch(/\.vx-appearance-preview__viewport::after/);
    expect(css).toContain(`[data-high-contrast="true"] ${shadow} { display: none; }`);
    expect(css).toMatch(new RegExp(`@media \\(forced-colors: active\\) \\{[^@]*${shadow.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\{ display: none; \\}`));
  });

  it("sizes the stage 560 at reading width and 336 at 1050 from the role values", () => {
    const css = accountsCss();
    expect(css).toContain("--accounts-stage-size: calc(var(--space-8) * 8 + var(--space-7));");
    expect(css).toContain("--accounts-pedestal-width: 220px;");
    expect(css).toContain("--accounts-cape-width: calc(var(--space-8) + var(--space-2));");
    expect(css).toContain("--accounts-cape-height: calc(var(--space-8) + var(--space-6));");
    expect(css).toContain("@container (max-width: 1140px) { .vx-accounts-main { --accounts-stage-size: calc(var(--space-8) * 5 + var(--space-4)); --accounts-pedestal-width: 180px; gap: var(--space-3); } }");
    expect(css).toMatch(/\.vx-appearance-preview \{[^}]*block-size: var\(--accounts-stage-size\);/);
    expect(css).toContain(".vx-appearance-preview { position: relative; overflow: hidden; padding: var(--space-6);");
    expect(css).toContain(".vx-appearance-preview__viewport { position: absolute; inset: var(--space-6); overflow: hidden; isolation: isolate; border-radius: var(--radius-md); background: var(--surface-sunken); }");
    expect(css).toContain(".vx-appearance-preview .vx-skin-pedestal__svg { width: min(var(--accounts-pedestal-width), 86%); }");
    expect(css).toContain(".vx-appearance-lighting .vx-selection { min-height: var(--control-sm);");
  });

  it("uses the shared rail action reveal on hover and keyboard focus", () => {
    const workspace = readFileSync("src/components/ui/workspace.css", "utf8").replace(/\s+/g, " ");
    expect(workspace).toContain(".vx-rail-list__item:hover .vx-rail-list__actions");
    expect(workspace).toContain(".vx-rail-list__item:focus-within .vx-rail-list__actions");
    expect(workspace).toMatch(/\.vx-rail-list__actions \{[^}]*opacity: 0;[^}]*pointer-events: none;/);
  });

  it("does not claim there are no capes while the profile is loading and disables the wardrobe", async () => {
    setAppearance({ profile: null, loading: true });
    await render();
    expect(container.textContent).not.toContain("No capes are available");
    expect(container.textContent).toContain("Loading appearance…");
    expect(button("Upload skin").disabled).toBe(true);
    expect(button("Restore default skin").disabled).toBe(true);
    expect(container.querySelector<HTMLFieldSetElement>(".vx-cape-field")?.disabled).toBe(true);
    expect(container.querySelector(".vx-appearance-preview .vx-character-canvas")).toBeNull();
  });

  it("renders the empty workshop with one primary and no dead mode switch", async () => {
    setAccounts([]);
    await render();
    expect(container.querySelector(".vx-account-list .vx-empty h2")?.textContent).toBe("No accounts yet");
    expect(main().textContent).toContain("No account selected");
    expect(main().textContent).toContain("Preview a skin locally without signing in.");
    expect(main().querySelector(".vx-accounts-mode")).toBeNull();
    expect(main().querySelector(".vx-appearance-stage-tools")).toBeNull();
    expect(container.querySelector(".vx-account-list .vx-button--primary")?.textContent).toContain("Add account");
    expect(button("Import PNG").classList.contains("vx-button--secondary")).toBe(true);
  });

  it("draws the cape grid at 72 by 96 with a None tile and selects capes through radios", async () => {
    await render();
    expect(container.querySelectorAll<HTMLElement>(".vx-cape-choice")).toHaveLength(2);
    const none = container.querySelector<HTMLInputElement>('input[type="radio"][aria-label="None"]')!;
    const cape = container.querySelector<HTMLInputElement>('input[type="radio"][aria-label="Fixture cape"]')!;
    expect(none.checked).toBe(false);
    expect(cape.checked).toBe(true);
    await clickElement(none);
    expect(commandMock).toHaveBeenCalledWith("select_account_cape", { accountId: microsoft.id, capeId: null });
    expect(container.textContent).toContain("Cape hidden.");

    // A profile whose cape is not active yet starts on the None tile and can
    // select the swatch.
    setAppearance({ profile: { ...profile, capes: [{ ...profile.capes[0], state: "INACTIVE" }] } });
    await render();
    commandMock.mockClear();
    const inactiveNone = container.querySelector<HTMLInputElement>('input[type="radio"][aria-label="None"]')!;
    expect(inactiveNone.checked).toBe(true);
    await act(async () => container.querySelector<HTMLInputElement>('input[type="radio"][aria-label="Fixture cape"]')!.click());
    expect(commandMock).toHaveBeenCalledWith("select_account_cape", { accountId: microsoft.id, capeId: "cape" });
    expect(container.textContent).toContain("Cape changed.");
  });

  it("shows the no-cape line only after a loaded profile without capes", async () => {
    setAppearance({ profile: { ...profile, capes: [] } });
    await render();
    expect(container.textContent).toContain("No capes are available for this account.");
    expect(container.querySelectorAll(".vx-cape-choice")).toHaveLength(0);
  });

  it("uploads and restores the skin only after explicit online-account actions", async () => {
    mocks.open.mockResolvedValue("C:\\SyntheticFixture\\skin.png");
    await render();
    expect(commandMock).not.toHaveBeenCalledWith("upload_account_skin", expect.anything());
    await click("Slim");
    await click("Upload skin");
    expect(commandMock).toHaveBeenCalledWith("upload_account_skin", { accountId: microsoft.id, path: "C:\\SyntheticFixture\\skin.png", model: "slim" });
    expect(container.textContent).toContain("Microsoft skin updated.");
    await click("Restore default skin");
    expect(commandMock).toHaveBeenCalledWith("reset_account_skin", { accountId: microsoft.id });
    expect(mockLauncher.accountAppearance.setProfile).toHaveBeenCalledWith(profile);
  });

  it("does not upload when the native skin picker is cancelled", async () => {
    mocks.open.mockResolvedValue(null);
    await render();
    await click("Upload skin");
    expect(commandMock).not.toHaveBeenCalledWith("upload_account_skin", expect.anything());
    expect(mockLauncher.reload).not.toHaveBeenCalled();
  });

  it("shows a profile failure with a retry while a cached skin stays on the stage", async () => {
    setAppearance({
      profile: null,
      skinUrl: "fixture-cached",
      capeUrl: undefined,
      error: "fixture diagnostic",
      errorCode: "auth.profileUnavailable",
    });
    await render();
    const notice = container.querySelector<HTMLElement>(".vx-skin-controls .vx-notice");
    expect(notice?.textContent).toContain("We couldn't load this account's appearance.");
    expect(notice?.querySelectorAll("button")).toHaveLength(1);
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ skinUrl: "fixture-cached" }));
    await act(async () => notice!.querySelector("button")!.click());
    expect(mockLauncher.accountAppearance.refresh).toHaveBeenCalledTimes(1);
  });

  it("shows the empty-skin state without a character and without inventing capes", async () => {
    setAppearance({
      profile: { ...profile, skins: [], capes: [] },
      skinUrl: undefined,
      capeUrl: undefined,
      hasAccountSkin: false,
    });
    await render();
    expect(container.textContent).toContain("No account skin is available");
    expect(container.textContent).toContain("No capes are available for this account.");
    expect(container.querySelector(".vx-character-canvas")).toBeNull();
    expect(container.querySelector(".vx-appearance-stage-tools")).toBeNull();
    expect(mocks.character).not.toHaveBeenCalled();
  });

  it("imports a PNG into the local preview without calling an account mutation", async () => {
    await render();
    await click("Local preview");
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Import local PNG"]')!;
    const file = new File(["fixture"], "local.png", { type: "image/png" });
    Object.defineProperty(input, "files", { configurable: true, value: [file] });
    await act(async () => input.dispatchEvent(new Event("change", { bubbles: true })));
    expect(mocks.character).toHaveBeenCalledWith(expect.objectContaining({ skinUrl: "blob:fixture-local", model: "auto" }));
    expect(container.querySelector(".vx-appearance-preview__source")?.textContent).toContain("local.png");
    expect(container.querySelector(".vx-appearance-preview__source")?.textContent).toContain("Local preview only");
    expect(commandMock).not.toHaveBeenCalledWith("upload_account_skin", expect.anything());
  });

  it("offers to upload only the skin that is shown", async () => {
    await render();
    const slow = { resolve: (_value: string) => {} };
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation((name, args) => name === "read_skin_preview" && args?.path === "C:\\skins\\slow.png"
      ? new Promise((resolve) => { slow.resolve = resolve; }) as never : normal(name, args));
    await act(async () => { dropSkins(["C:\\skins\\dropped.png"]); });
    expect(container.querySelector(".vx-skin-dropped")?.textContent).toContain("dropped.png");

    // A drop that is still being read, then another choice: the later one stays.
    await act(async () => { dropSkins(["C:\\skins\\slow.png"]); });
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Import local PNG"]')!;
    const file = new File(["fixture"], "picked.png", { type: "image/png" });
    Object.defineProperty(input, "files", { configurable: true, value: [file] });
    await act(async () => input.dispatchEvent(new Event("change", { bubbles: true })));
    await act(async () => slow.resolve("data:image/png;base64,slow"));
    expect(container.querySelector(".vx-appearance-preview__source")?.textContent).toContain("picked.png");
    expect(container.querySelector(".vx-skin-dropped")).toBeNull();
    expect(commandMock).not.toHaveBeenCalledWith("upload_account_skin", expect.anything());
  });

  it("loads a URL only into the local preview and never claims an online update", async () => {
    await render();
    expect(container.querySelector(".vx-appearance-preview__source")?.textContent).toContain("Shown from your online account.");
    await click("Local preview");
    expect(container.querySelector(".vx-appearance-preview__source")?.textContent).toContain("Local preview only. It does not change your account.");
    await fill("Online skin URL", "https://example.invalid/skin.png");
    await click("Load URL");
    expect(mocks.character).toHaveBeenCalledWith(expect.objectContaining({ skinUrl: "https://example.invalid/skin.png" }));
    expect(container.textContent).toContain("Local preview only");
    expect(container.textContent).not.toContain("Microsoft skin updated");
    expect(commandMock).not.toHaveBeenCalledWith("upload_account_skin", expect.anything());
  });

  it("asks for an https skin URL, the only kind the window may load", async () => {
    await render();
    await click("Local preview");
    await fill("Online skin URL", "http://example.invalid/skin.png");
    await click("Load URL");
    expect(mocks.character).not.toHaveBeenCalledWith(expect.objectContaining({ skinUrl: "http://example.invalid/skin.png" }));
    expect(container.textContent).toContain("Enter a complete https:// PNG skin URL.");
  });

  it("saves the default preview character separately from the online account", async () => {
    await render();
    await click("Local preview");
    const alex = container.querySelector<HTMLInputElement>('input[aria-label="Alex"]')!;
    await act(async () => alex.click());
    expect(commandMock).toHaveBeenCalledWith("save_appearance_config", { patch: { defaultSkin: "alex" } });
    expect(container.textContent).toContain("Default preview character saved.");
  });

  it("offers only Steve and Alex as default preview characters", async () => {
    setAccounts([]);
    await render();
    expect(container.querySelector('input[aria-label="Lumen"]')).toBeNull();
    expect(container.querySelector('input[aria-label="Steve"]')).not.toBeNull();
    expect(container.querySelector('input[aria-label="Alex"]')).not.toBeNull();
    const steve = container.querySelector<HTMLInputElement>('input[aria-label="Steve"]')!;
    expect(steve.checked).toBe(false);
    await act(async () => steve.click());
    expect(steve.checked).toBe(true);
    expect(mocks.character).toHaveBeenCalledWith(expect.objectContaining({ skinUrl: "fixture-steve" }));
  });

  it("shows reduced-motion controls without claiming automatic motion is active", async () => {
    reducedMotion = true;
    await render();
    await click("Local preview");
    const rotate = button("Auto-rotate");
    expect(rotate.disabled).toBe(true);
    expect(rotate.getAttribute("aria-pressed")).toBe("false");
    const animation = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Preview animation"]')!;
    expect(animation.textContent).toContain("Still");
    expect(animation.disabled).toBe(true);
    expect(container.textContent).toContain("Reduced motion is enabled");
    expect(mocks.character).toHaveBeenLastCalledWith(expect.objectContaining({ animation: "none", autoRotate: false }));
  });

  it("renders long account names without clipping the identity line", async () => {
    const long = { ...microsoft, username: "LongPlayer_12345" };
    setAccounts([long]);
    mockLauncher.activeAccount = long;
    await render();
    const heading = container.querySelector<HTMLElement>(".vx-account-identity h2")!;
    expect(heading.textContent).toBe("LongPlayer_12345");
    expect(accountsCss()).toContain(".vx-account-identity h2 { margin: 0; color: var(--text-primary); font: var(--type-title); overflow-wrap: anywhere; }");
  });

  it("keeps account feedback in the rail and appearance feedback in the controls", async () => {
    commandMock.mockImplementationOnce(async () => { throw { code: "auth.credentialsRejected", params: {} }; });
    await render();
    await click("Refresh CyanFixture’s session");
    const rail = container.querySelector<HTMLElement>(".vx-account-list")!;
    expect(rail.querySelector("[role=alert]")?.textContent).toContain("username, password, or session was rejected");
    expect(rail.querySelector(".vx-account-row[data-status='sessionUnverified']")).not.toBeNull();
    expect(rail.querySelector(".vx-account-row__warning")?.textContent).toContain("Session not verified");
    expect(rail.querySelector(".vx-account-row__warning .vx-status-mark[data-state='warn']")).not.toBeNull();
  });
});

describe("login dialog", () => {
  async function openLogin() {
    await render();
    await click("Add account");
    return container.querySelector<HTMLDialogElement>("dialog[open]")!;
  }

  it("keeps every login action in the footer and none in the body", async () => {
    const dialog = await openLogin();
    const footer = dialog.querySelector(".vx-dialog__footer")!;
    expect(footer.querySelector(".vx-button--primary")?.textContent).toBe("Sign in with Microsoft");
    expect(dialog.querySelector(".vx-dialog__body .vx-button--primary")).toBeNull();
    await click("Offline");
    expect(dialog.querySelector(".vx-dialog__footer .vx-button--primary")?.textContent).toBe("Add offline account");
    await click("Authlib");
    expect(dialog.querySelector(".vx-dialog__footer .vx-button--primary")?.textContent).toBe("Sign in with Authlib");
    expect(dialog.querySelector(".vx-dialog__body .vx-button--primary")).toBeNull();
  });

  it("uses automatic login tabs with labelled panels before a device flow", async () => {
    const dialog = await openLogin();
    const microsoftTab = dialog.querySelector<HTMLButtonElement>('[role="tab"][data-tab="microsoft"]')!;
    const offlineTab = dialog.querySelector<HTMLButtonElement>('[role="tab"][data-tab="offline"]')!;
    microsoftTab.focus();
    await act(async () => microsoftTab.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(offlineTab);
    expect(offlineTab.getAttribute("aria-selected")).toBe("true");
    const panel = dialog.querySelector('[role="tabpanel"]')!;
    expect(panel.getAttribute("aria-labelledby")).toBe(offlineTab.id);
    expect(offlineTab.id).not.toBe("");
  });

  it("preserves the required Client ID field and disabled Start in a public build", async () => {
    setMicrosoftClient(false, "");
    const dialog = await openLogin();
    expect(dialog.querySelector('input[aria-label="Microsoft Client ID for this project"]')).not.toBeNull();
    expect(button("Sign in with Microsoft").disabled).toBe(true);
    expect(dialog.textContent).toContain("Register your own public client app");
    expect(dialog.querySelector("details")).toBeNull();
    expect(dialog.querySelector(".vx-dialog__footer .vx-button--secondary")?.textContent).toBe("Save Client ID");
  });

  it("starts with the built-in app without exposing or saving a Client ID", async () => {
    setMicrosoftClient(true, "");
    const dialog = await openLogin();
    const details = dialog.querySelector<HTMLDetailsElement>("details");
    expect(details).not.toBeNull();
    expect(details?.open).toBe(false);
    expect(dialog.querySelector('input[aria-label="Microsoft Client ID for this project"]')).toBeNull();
    expect(details?.querySelector<HTMLInputElement>("input")?.value).toBe("");
    expect(dialog.textContent).toContain("Using the built-in Microsoft app.");
    expect(dialog.textContent).not.toContain("Register your own public client app");
    expect(button("Sign in with Microsoft").disabled).toBe(false);
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    expect(commandMock).toHaveBeenCalledWith("begin_microsoft_login");
    expect(commandMock).not.toHaveBeenCalledWith("save_config", expect.anything());
    expect(commandMock.mock.calls.filter(([name]) => name === "begin_microsoft_login")).toHaveLength(1);
    expect(dialog.textContent).toContain("TEST-CODE");
  });

  it("shows a persisted override and restores the built-in app by saving an empty override", async () => {
    setMicrosoftClient(true, "22222222-2222-2222-2222-222222222222");
    const dialog = await openLogin();
    expect(dialog.querySelector<HTMLDetailsElement>("details")?.open).toBe(true);
    expect(dialog.textContent).toContain("Using your saved custom Microsoft Client ID.");
    await click("Restore built-in app");
    expect(commandMock).toHaveBeenCalledWith("save_config", {
      preserveAppearance: true,
      config: expect.objectContaining({ microsoftClientId: "" }),
    });
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
    expect(dialog.textContent).toContain("Restored the built-in Microsoft app.");
    expect(dialog.textContent).toContain("Using the built-in Microsoft app.");
    expect(dialog.querySelector<HTMLInputElement>('input[aria-label="Custom Microsoft Client ID (optional)"]')?.value).toBe("");
  });

  it("keeps restore available for the persisted override after its draft is cleared", async () => {
    setMicrosoftClient(true, "22222222-2222-2222-2222-222222222222");
    const dialog = await openLogin();
    await fill("Custom Microsoft Client ID (optional)", "");
    expect(dialog.textContent).toContain("Using your saved custom Microsoft Client ID.");
    expect(button("Restore built-in app").disabled).toBe(false);
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    expect(commandMock.mock.calls[0]).toEqual(["save_config", { preserveAppearance: true, config: expect.objectContaining({ microsoftClientId: "" }) }]);
    expect(commandMock.mock.calls[1]?.[0]).toBe("begin_microsoft_login");
  });

  it("saves a custom override before starting built-in-capable Microsoft login", async () => {
    setMicrosoftClient(true, "");
    const dialog = await openLogin();
    const details = dialog.querySelector<HTMLDetailsElement>("details")!;
    await act(async () => { details.open = true; });
    await fill("Custom Microsoft Client ID (optional)", "22222222-2222-2222-2222-222222222222");
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    expect(commandMock.mock.calls[0]).toEqual(["save_config", {
      preserveAppearance: true,
      config: expect.objectContaining({ microsoftClientId: "22222222-2222-2222-2222-222222222222" }),
    }]);
    expect(commandMock.mock.calls[1]?.[0]).toBe("begin_microsoft_login");
  });

  it("marks a newly saved custom Client ID as the active persisted override", async () => {
    setMicrosoftClient(true, "");
    const dialog = await openLogin();
    const details = dialog.querySelector<HTMLDetailsElement>("details")!;
    await act(async () => { details.open = true; });
    await fill("Custom Microsoft Client ID (optional)", "22222222-2222-2222-2222-222222222222");
    expect(dialog.textContent).toContain("Using the built-in Microsoft app.");
    await click("Save Client ID");
    expect(commandMock).toHaveBeenCalledWith("save_config", {
      preserveAppearance: true,
      config: expect.objectContaining({ microsoftClientId: "22222222-2222-2222-2222-222222222222" }),
    });
    expect(dialog.textContent).toContain("Using your saved custom Microsoft Client ID.");
    expect(button("Restore built-in app").disabled).toBe(false);
  });

  it("disables override editing and restore while Microsoft login is starting", async () => {
    setMicrosoftClient(true, "22222222-2222-2222-2222-222222222222");
    const dialog = await openLogin();
    let complete!: (value: typeof device) => void;
    commandMock.mockImplementationOnce(() => new Promise((resolve) => { complete = resolve; }));
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    expect(button("Restore built-in app").disabled).toBe(true);
    expect(button("Save Client ID").disabled).toBe(true);
    expect(dialog.querySelector<HTMLInputElement>('input[aria-label="Custom Microsoft Client ID (optional)"]')?.disabled).toBe(true);
    await click("Restore built-in app");
    expect(commandMock).not.toHaveBeenCalledWith("save_config", expect.anything());
    await act(async () => complete(device));
    expect(dialog.textContent).toContain("TEST-CODE");
  });

  it.each([
    ["en-US", "proxy.authentication", "The proxy requires valid credentials"],
    ["en-US", "auth.clientRejected", "Enable public client flows and personal Microsoft accounts"],
    ["en-US", "auth.appNotApproved", "Your Microsoft login succeeded, but this app has not passed Mojang's Minecraft API review"],
    ["en-US", "auth.rateLimited", "Too many authentication requests"],
    ["en-US", "auth.gameNotOwned", "Minecraft: Java Edition"],
    ["en-US", "auth.grantExpired", "Sign in again"],
    ["en-US", "auth.xboxProfileMissing", "Create an Xbox profile"],
    ["en-US", "auth.xboxRegionUnsupported", "unavailable in your region"],
    ["en-US", "auth.xboxAgeCheck", "verify your age"],
    ["en-US", "auth.xboxFamilyRequired", "Microsoft family"],
    ["en-US", "auth.minecraftExchangeFailed", "Minecraft could not complete sign-in"],
    ["en-US", "auth.xboxFailed", "Xbox authentication failed"],
    ["zh-CN", "auth.clientRejected", "允许公共客户端流"],
    ["zh-CN", "auth.appNotApproved", "Microsoft 账号已登录成功，但此应用尚未通过 Mojang 的 Minecraft API 审核"],
    ["zh-CN", "auth.rateLimited", "认证请求过于频繁"],
    ["zh-CN", "auth.minecraftExchangeFailed", "未能完成 Minecraft 登录"],
    ["zh-CN", "auth.xboxFailed", "Xbox 认证失败"],
  ] as const)("localizes %s Microsoft login error %s", async (language, code, message) => {
    await render(language); await click(language === "zh-CN" ? "添加账号" : "Add account");
    commandMock.mockRejectedValueOnce({ code });
    await click(language === "zh-CN" ? "使用 Microsoft 登录" : "Sign in with Microsoft");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(message);
    expect(container.querySelector('[role="alert"]')?.textContent).not.toContain("Something went wrong");
  });

  it("does not cancel a device flow when arrow keys move login-tab focus", async () => {
    await openLogin(); vi.useFakeTimers();
    await click("Sign in with Microsoft");
    const microsoftTab = button("Microsoft"), offlineTab = button("Offline");
    microsoftTab.focus(); commandMock.mockClear();
    await act(async () => microsoftTab.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(offlineTab);
    expect(microsoftTab.getAttribute("aria-selected")).toBe("true");
    expect(microsoftTab.tabIndex).toBe(0);
    expect(offlineTab.tabIndex).toBe(-1);
    expect(container.textContent).toContain("TEST-CODE");
    expect(commandMock).not.toHaveBeenCalledWith("cancel_auth_login", expect.anything());
    await act(async () => offlineTab.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(microsoftTab);
    await act(async () => microsoftTab.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    await act(async () => microsoftTab.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 })));
    expect(container.textContent).toContain("TEST-CODE");
    expect(commandMock).not.toHaveBeenCalledWith("cancel_auth_login", expect.anything());
    await act(async () => offlineTab.click());
    expect(offlineTab.getAttribute("aria-selected")).toBe("true");
    expect(commandMock).toHaveBeenCalledWith("cancel_auth_login", { sessionId: device.sessionId });
    expect(commandMock.mock.calls.filter(([name]) => name === "cancel_auth_login")).toHaveLength(1);
  });

  it("points to the Minecraft store from the offline method until a Microsoft account is added", async () => {
    const purchase = () => container.querySelector<HTMLElement>(".vx-purchase-note");
    setAccounts([{ ...offline, isSelected: true }, authlib]);
    await openLogin();
    await click("Offline");
    expect(purchase()?.textContent).toContain("Don't own Minecraft yet?");
    const link = purchase()?.querySelector<HTMLAnchorElement>("a");
    expect(link?.getAttribute("href")).toBe("https://www.minecraft.net/store/minecraft-java-bedrock-edition-pc");
    expect(link?.textContent).toBe("Buy on minecraft.net");
    expect(purchase()?.getAttribute("role")).toBeNull();
    await click("Microsoft");
    expect(purchase()).toBeNull();
  });

  it("does not suggest buying the game once a Microsoft account is in the list", async () => {
    await openLogin();
    await click("Offline");
    expect(container.querySelector(".vx-purchase-note")).toBeNull();
  });

  it("explains how to select a duplicate offline player", async () => {
    await openLogin();
    await click("Offline");
    await fill("Player name", "Aurora");
    commandMock.mockRejectedValueOnce({ code: "auth.offlineAccountExists" });
    await click("Add offline account");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("This offline account already exists. Choose it from the account list.");
  });

  it("creates an offline account through the footer action", async () => {
    await openLogin();
    await click("Offline");
    await fill("Player name", "Fixture_Player");
    await click("Add offline account");
    expect(commandMock).toHaveBeenCalledWith("add_offline_account", { username: "Fixture_Player" });
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
    expect(container.querySelector("dialog")?.open).toBe(false);
  });

  it("cancels the active Microsoft device session without polling or adding an account", async () => {
    await openLogin();
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    expect(container.textContent).toContain("TEST-CODE");
    await click("Cancel authorization");
    expect(commandMock).toHaveBeenCalledWith("cancel_auth_login", { sessionId: device.sessionId });
    await act(async () => vi.advanceTimersByTimeAsync(10000));
    expect(commandMock).not.toHaveBeenCalledWith("poll_microsoft_login", expect.anything());
    expect(mockLauncher.reload).not.toHaveBeenCalled();
  });

  it("ignores a second Aurora form submission during Authlib sign-in", async () => {
    await openLogin();
    await click("Authlib");
    await fill("Authlib API URL", "https://auth.example.invalid/api/");
    await fill("Username or email", "Aurora");
    await fill("Password", "example");
    commandMock.mockReturnValueOnce(new Promise(() => {}));
    await click("Sign in with Authlib");
    const form = container.querySelector<HTMLInputElement>('input[aria-label="Password"]')!.form!;
    await act(async () => form.requestSubmit());
    expect(commandMock.mock.calls.filter(([name]) => name === "login_authlib")).toHaveLength(1);
    expect(form.querySelector<HTMLButtonElement>("button[type=submit]")!.disabled).toBe(true);
  });

  it("selects an Authlib profile and clears the password immediately", async () => {
    await openLogin();
    await click("Authlib");
    await fill("Authlib API URL", "https://auth.example.invalid/api/");
    await fill("Username or email", "fixture-user");
    await fill("Password", "fixture-password");
    await click("Sign in with Authlib");
    expect(commandMock).toHaveBeenCalledWith("login_authlib", {
      server: "https://auth.example.invalid/api/",
      username: "fixture-user",
      password: "fixture-password",
      profileId: null,
      attemptId: expect.stringMatching(/^[0-9a-f-]{36}$/),
    });
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Password"]')).toBeNull();
    await act(async () => buttonContaining("Second").click());
    expect(commandMock).toHaveBeenCalledWith("select_authlib_profile", { sessionId: "authlib-session", profileId: "profile-two" });
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
  });

  it("opens without the name an earlier sign-in used", async () => {
    const name = () => container.querySelector<HTMLInputElement>('input[aria-label="Username or email"]')!;
    await openLogin();
    await click("Authlib");
    await fill("Authlib API URL", "https://auth.example.invalid/api/");
    await fill("Username or email", "fixture-user");
    await fill("Password", "fixture-password");
    await click("Sign in with Authlib");
    await act(async () => buttonContaining("Second").click());
    expect(container.querySelector("dialog[open]")).toBeNull();
    await click("Add account");
    await click("Authlib");
    expect(name().value).toBe("");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="Authlib API URL"]')!.value).toBe("https://auth.example.invalid/api/");
  });

  it("cancels an Authlib request that is still running when the sign-in method changes", async () => {
    await openLogin();
    await click("Authlib");
    await fill("Authlib API URL", "https://auth.example.invalid/api/");
    await fill("Username or email", "fixture-user");
    await fill("Password", "fixture-password");
    const previous = commandMock.getMockImplementation()!;
    let answer: (value: unknown) => void = () => {};
    commandMock.mockImplementation((name: string, args?: Record<string, unknown>) =>
      name === "login_authlib" ? new Promise((resolve) => { answer = resolve; }) : previous(name, args));
    await click("Sign in with Authlib");
    const attemptId = commandMock.mock.calls.find(([name]) => name === "login_authlib")![1]!.attemptId;
    await click("Offline");
    expect(commandMock).toHaveBeenCalledWith("cancel_auth_login", { sessionId: attemptId });
    // The launcher saved that account before the cancel reached it: the list
    // shows it, and the method chosen meanwhile stays open.
    await act(async () => answer({ status: "complete", sessionId: null, profiles: [], account: { id: "late" } }));
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
    expect(container.querySelector("dialog")?.open).toBe(true);
  });

  it("lists an offline account that was saved after its dialog was closed", async () => {
    await openLogin();
    await click("Offline");
    await fill("Player name", "Fixture_Player");
    const previous = commandMock.getMockImplementation()!;
    let saved: (value: unknown) => void = () => {};
    commandMock.mockImplementation((name: string, args?: Record<string, unknown>) =>
      name === "add_offline_account" ? new Promise((resolve) => { saved = resolve; }) : previous(name, args));
    await click("Add offline account");
    await click("Close");
    expect(container.querySelector("dialog")?.open).toBe(false);
    await act(async () => saved(null));
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
  });

  it("keeps the dialog busy until the new list is read, and leaves a later attempt alone", async () => {
    const lists: (() => void)[] = [];
    mockLauncher.reload = vi.fn(() => new Promise<void>((resolve) => { lists.push(resolve); }));
    await openLogin();
    await click("Offline");
    await fill("Player name", "Fixture_Player");
    await click("Add offline account");
    expect(button("Add offline account").disabled).toBe(true);

    // Changing the method gives this attempt up; its late list must not close the next one.
    await click("Microsoft");
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    expect(container.textContent).toContain("TEST-CODE");
    commandMock.mockClear();
    await act(async () => lists[0]());
    expect(container.querySelector("dialog")?.open).toBe(true);
    expect(container.textContent).toContain("TEST-CODE");
    expect(commandMock).not.toHaveBeenCalledWith("cancel_auth_login", expect.anything());
  });

  it("counts down without speaking every second", async () => {
    await openLogin();
    vi.useFakeTimers();
    commandMock.mockImplementation(async (name) => name === "begin_microsoft_login" ? { ...device, expiresIn: 90 }
      : { status: "pending", retryAfterSeconds: 5, account: null });
    await click("Sign in with Microsoft");
    const live = () => [...container.querySelectorAll(".vx-account-device [role=status]")].map((node) => node.textContent);
    const timer = container.querySelector(".vx-account-device [role=timer]")!;
    expect(timer.textContent).toContain("1:30");
    expect(live()).toEqual(["Waiting for authorization."]);
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(timer.textContent).toContain("1:20");
    expect(live()).toEqual(["Waiting for authorization."]);
    await act(async () => vi.advanceTimersByTimeAsync(25_000));
    expect(live()).toEqual(["The code expires in less than a minute."]);
  });

  it("gives two login dialogs in one page ids of their own", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    const dialog = (key: string) => createElement(LoginDialog, {
      key, open: key === "a", onOpenChange: () => {}, config: mockLauncher.config, builtinClientId: true, hasMicrosoftAccount: true, onChanged: async () => {},
    });
    await act(async () => root.render(createElement(I18nextProvider, { i18n },
      createElement(GlassProvider, { effects: "lite", reducedMotion: true }, dialog("a"), dialog("b")))));
    const named = [...container.querySelectorAll('[role="tab"], [role="tabpanel"]')].map((node) => node.id);
    expect(named).toHaveLength(8);
    expect(new Set(named).size).toBe(8);
  });

  it("keeps the Authlib profile rows as their own choice list and puts the cancel action in the footer", async () => {
    await openLogin();
    await click("Authlib");
    await fill("Authlib API URL", "https://auth.example.invalid/api/");
    await fill("Username or email", "fixture-user");
    await fill("Password", "fixture-password");
    await click("Sign in with Authlib");
    expect(container.querySelectorAll(".vx-account-profiles button")).toHaveLength(2);
    const footer = container.querySelector(".vx-dialog__footer")!;
    expect(footer.textContent).toContain("Cancel player selection");
    expect(footer.querySelector(".vx-button--primary")).toBeNull();
  });
});

describe("account list actions", () => {
  it("selects, refreshes and removes accounts with their existing IPC arguments", async () => {
    await render();
    await click("Select AmberFixture");
    expect(commandMock).toHaveBeenCalledWith("select_account", { accountId: authlib.id });
    await click("Refresh CyanFixture’s session");
    expect(commandMock).toHaveBeenCalledWith("refresh_account", { accountId: microsoft.id });
    await click("Remove AmberFixture");
    expect(confirmMock).toHaveBeenCalledWith("Remove AmberFixture", expect.objectContaining({
      tone: "danger",
      title: "Remove AmberFixture?",
      confirmLabel: "Remove",
    }));
    expect(commandMock).toHaveBeenCalledWith("remove_account", { accountId: authlib.id });
    expect(mockLauncher.reload).toHaveBeenCalledTimes(3);
  });

  it("moves the keyboard to the next account when the removed row leaves", async () => {
    mockLauncher.reload = vi.fn(async () => {
      mockLauncher.data = { ...mockLauncher.data!, accounts: mockLauncher.data!.accounts.filter((item) => item.id !== authlib.id) };
      await render();
    });
    await render();
    const remove = container.querySelector<HTMLButtonElement>('button[aria-label="Remove AmberFixture"]')!;
    await act(async () => { remove.focus(); remove.click(); });
    await act(async () => vi.waitFor(() => {
      expect(document.activeElement?.classList.contains("vx-account-choice")).toBe(true);
    }));
    expect(container.querySelector('button[aria-label="Remove AmberFixture"]')).toBeNull();
  });

  it("keeps the account when removing it is not confirmed", async () => {
    confirmMock.mockResolvedValueOnce(false);
    await render();
    await click("Remove AmberFixture");
    expect(confirmMock).toHaveBeenCalledWith("Remove AmberFixture", expect.objectContaining({
      tone: "danger",
      title: "Remove AmberFixture?",
      confirmLabel: "Remove",
    }));
    expect(commandMock).not.toHaveBeenCalledWith("remove_account", expect.anything());
    expect(mockLauncher.reload).not.toHaveBeenCalled();
  });

  it("names the account in the remove confirmation heading", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(createElement(I18nextProvider, { i18n },
      createElement(ConfirmProvider, null,
        createElement(GlassProvider, { effects: "lite", reducedMotion: true }, createElement(AccountsPage))))));
    await click("Remove AmberFixture");
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]");
    expect(dialog?.querySelector(".vx-dialog__header h2")?.textContent).toBe("Remove AmberFixture?");
    expect(dialog?.querySelector("[data-confirm-accept]")?.textContent?.trim()).toBe("Remove");
  });

  it("keeps a verified Aurora session after a failed library reload", async () => {
    await render();
    vi.mocked(mockLauncher.reload).mockRejectedValueOnce({ code: "storage.unavailable" });
    await click("Refresh CyanFixture’s session");
    expect(mockLauncher.reload).toHaveBeenCalledOnce();
    expect(container.textContent).not.toContain("Session not verified");
  });

  it("flags a row whose session refresh failed until a later refresh succeeds", async () => {
    commandMock.mockImplementationOnce(async () => {
      throw { code: "auth.credentialsRejected", params: {} };
    });
    await render();
    await click("Refresh CyanFixture’s session");
    const row = container.querySelector<HTMLElement>('.vx-account-row[data-status="sessionUnverified"]');
    const warning = row?.querySelector<HTMLElement>(".vx-account-row__warning");
    expect(warning?.textContent).toBe("Session not verified");
    expect(warning?.querySelector('.vx-status-mark[data-state="warn"]')).not.toBeNull();
    expect(row?.querySelector(".vx-account-choice")?.getAttribute("aria-describedby")).toBe(warning?.id);
    expect(row?.querySelectorAll(".vx-account-row__meta")).toHaveLength(1);

    await click("Refresh CyanFixture’s session");
    expect(container.querySelector(".vx-account-row[data-status]")).toBeNull();
    expect(container.textContent).toContain("Microsoft");
  });

  it("clears a failed session check after automatic renewal", async () => {
    let renewed: ((id: string) => void) | undefined;
    vi.mocked(events).mockImplementationOnce(async (name, callback) => {
      if (name === "launcher://accounts-changed") renewed = callback;
      return () => {};
    });
    const player = { ...microsoft, username: "Aurora" };
    setAccounts([player]);
    commandMock.mockRejectedValueOnce({ code: "auth.credentialsRejected" });
    await render();
    await click("Refresh Aurora’s session");
    expect(container.querySelector(".vx-account-row[data-status]")).not.toBeNull();
    act(() => renewed?.(player.id));
    expect(container.querySelector(".vx-account-row[data-status]")).toBeNull();
  });

  it("clears the session warning when the same account signs in again", async () => {
    const base = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "refresh_account") throw { code: "auth.credentialsRejected", params: {} };
      if (name === "poll_microsoft_login") return { status: "complete", retryAfterSeconds: 0, account: { ...microsoft } };
      return base(name, args);
    });
    const rowOf = (name: string) => [...container.querySelectorAll<HTMLElement>(".vx-account-row")]
      .find((row) => row.textContent?.includes(name));
    await render();
    await click("Refresh CyanFixture’s session");
    await click("Refresh AmberFixture’s session");
    expect(rowOf("CyanFixture")?.dataset.status).toBe("sessionUnverified");
    expect(rowOf("AmberFixture")?.dataset.status).toBe("sessionUnverified");

    await click("Add account");
    vi.useFakeTimers();
    await click("Sign in with Microsoft");
    await act(async () => vi.advanceTimersByTimeAsync(device.interval * 1000));
    expect(commandMock).toHaveBeenCalledWith("poll_microsoft_login", { sessionId: device.sessionId });
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
    expect(container.querySelector("dialog")?.open).toBe(false);
    expect(rowOf("CyanFixture")?.dataset.status).toBeUndefined();
    expect(rowOf("CyanFixture")?.querySelector(".vx-account-row__warning")).toBeNull();
    expect(rowOf("AmberFixture")?.dataset.status).toBe("sessionUnverified");
  });

  it("reloads the removed row and explains when credential cleanup must be retried", async () => {
    commandMock.mockImplementationOnce(async () => {
      throw { code: "auth.credentialCleanupPending", params: {} };
    });
    await render();
    await click("Remove AmberFixture");
    expect(mockLauncher.reload).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "The account was removed, but its saved credentials could not be cleared",
    );
  });

  it("does not flag a row when a refresh is only rate limited", async () => {
    commandMock.mockImplementationOnce(async () => {
      throw { code: "auth.rateLimited", params: {} };
    });
    await render();
    await click("Refresh CyanFixture’s session");
    expect(container.querySelector("[role=alert]")?.textContent).toContain("Too many authentication requests");
    expect(container.querySelector(".vx-account-row[data-status]")).toBeNull();
  });

  it("warns on the current row when its account appearance cannot be loaded", async () => {
    setAppearance({ profile: null, error: "Synthetic profile failure" });
    await render();
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-account-row")];
    const current = rows.find((row) => row.textContent?.includes("CyanFixture"));
    const other = rows.find((row) => row.textContent?.includes("AmberFixture"));
    expect(current?.dataset.status).toBe("profileUnavailable");
    expect(current?.querySelector(".vx-account-row__warning")?.textContent).toBe("Appearance unavailable");
    expect(other?.dataset.status).toBeUndefined();
  });

  it("marks a session that has already expired as unverified", async () => {
    const expired = { ...microsoft, expiresAt: Math.floor(Date.now() / 1000) - 60 };
    setAccounts([expired]);
    mockLauncher.activeAccount = expired;
    await render();
    expect(container.querySelector(".vx-account-row__warning")?.textContent).toBe("Session not verified");
    expect(container.querySelector(".vx-account-identity__warning")?.textContent).toBe("Session not verified");
    expect(button("Sign in again").classList.contains("vx-button--secondary")).toBe(true);
  });
});
