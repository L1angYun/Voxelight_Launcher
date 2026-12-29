// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { GlassProvider } from "../../visual/glass/GlassSystem";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Bootstrap, type ResourceProject } from "../../lib/launcher";
import type { LauncherContextValue } from "../../app/controller/types";
import { recheckInstanceGameVersions } from "../../lib/useInstanceGameVersion";
import { DiscoverPage } from "./DiscoverPage";
import { ToastProvider } from "../../components/ui/ToastProvider";
import { openUrl } from "@tauri-apps/plugin-opener";
import { MOTION } from "../../design/motion";
import type { ResourceContext, ResourceProjectDetails, ResourceTargetPlan } from "./types";

const commandMock = vi.mocked(command);
/** The combobox whose accessible name comes from its visible label (aria-labelledby) or aria-label. */
function combobox(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>('[role="combobox"]')].find((button) => {
    const labelledBy = button.getAttribute("aria-labelledby");
    return (labelledBy ? document.getElementById(labelledBy)?.textContent : undefined) === label
      || button.getAttribute("aria-label") === label;
  });
  if (!found) throw new Error(`Missing combobox: ${label}`);
  return found;
}
interface SearchPage { hits: ResourceProject[]; totalHits?: number; nextOffset?: number }
const searchMock = vi.fn<(name: string, args: Record<string, unknown>) => Promise<SearchPage>>();
function searchPage(hits: ResourceProject[], totalHits?: number, nextOffset?: number): SearchPage { return { hits, totalHits, nextOffset }; }
let mockLauncher: LauncherContextValue;
let root: Root;
let container: HTMLDivElement;
let resourcePlan: ResourceTargetPlan;
const fabricVersion = "fabric-loader-0.16.9-1.21.1";
const forgeVersion = "1.20.1-forge-47.2.0";
const neoforgeVersion = "neoforge-21.1.77";
const quiltVersion = "quilt-loader-0.27.0-1.21.1";
let instanceContexts: Record<string, { versionId: string; context: ResourceContext }>;
const profileContexts: Record<string, ResourceContext> = {
  "1.21.1": { gameVersion: "1.21.1", loader: null },
  [fabricVersion]: { gameVersion: "1.21.1", loader: "fabric" },
  [forgeVersion]: { gameVersion: "1.20.1", loader: "forge" },
  [neoforgeVersion]: { gameVersion: "1.21.1", loader: "neoforge" },
  [quiltVersion]: { gameVersion: "1.21.1", loader: "quilt" },
};
function plan(compatible = true): ResourceTargetPlan {
  return { projectId: "sodium", title: "Sodium", projectType: "mod", manifestUnavailable: false, targets: [{ kind: "instance", instanceId: "fixture-world", versionId: "1.21.1", name: "合成测试世界", gameVersion: "1.21.1", loader: null, compatible, reason: compatible ? undefined : "vanilla" }], suggestion: { loader: "fabric", gameVersion: "1.21.1", name: "Sodium", matrix: [{ loader: "fabric", gameVersions: ["1.21.1", "1.20.1"] }, { loader: "neoforge", gameVersions: ["1.21.1"] }] }, unsupportedReason: undefined };
}
async function installCard() {
  await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label*="安装"]')!.click());
}
function dialogButton(text: string) {
  return [...container.querySelectorAll<HTMLButtonElement>(".vx-install-target button")].find(button => button.textContent === text)!;
}
const manualDownload = { reason: "distributionForbidden" as const, url: "https://www.curseforge.com/minecraft/mc-mods/sodium/files/8675309",
  displayName: "Sodium 0.6.0", fileName: "sodium-fabric-0.6.0.jar" };
async function chooseSource(label: "Modrinth" | "CurseForge") {
  const button = [...container.querySelectorAll<HTMLButtonElement>(".vx-discover-source button")]
    .find(item => item.textContent === label);
  if (!button) throw new Error(`Missing source: ${label}`);
  await act(async () => button.click());
}
async function chooseCurseForge() {
  await chooseSource("CurseForge");
}

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => mockLauncher,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/overture/OvertureProvider", () => ({
  useOverture: () => ({ current: null, playing: false, reducedMotion: false, soundEnabled: false, play: vi.fn(), dismiss: vi.fn() }),
}));

const project: ResourceProject = {
  project_id: "sodium",
  slug: "sodium",
  title: "Sodium",
  description: "Rendering optimization",
  icon_url: null,
  downloads: 1200,
  author: "Author",
  project_type: "mod",
  versions: ["1.21.1"],
  external_url: undefined,
};
const details: ResourceProjectDetails = {
  project,
  versions: [{ id: "v1", name: "1.0", versionNumber: "1.0", datePublished: "2026-01-01", gameVersions: ["1.21.1"], loaders: ["fabric"], compatible: true }],
  dependencies: [{ projectId: "dep", kind: "unknown", name: null }],
};

function fixture(): LauncherContextValue {
  const data: Bootstrap = {
    config: { ...defaults },
    accounts: [],
    instances: [{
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
    }],
    installedVersions: [{ id: "1.21.1", type: "release", installed: true, launchable: true, reason: undefined, javaMajor: 21 }],
    capabilities: {},
  };
  return {
    bootstrapped: true,
    data,
    config: data.config,
    manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [] },
    activeAccount: undefined,
    accountAppearance: { profile: null, setProfile: vi.fn(), skinUrl: undefined, model: "auto", capeUrl: undefined, hasAccountSkin: false, loading: false, error: "", refresh: vi.fn() },
    selectedInstance: data.instances[0],
    selectedVersion: data.installedVersions[0],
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
    refresh: vi.fn(() => mockLauncher.reload().then(() => true, () => false)),
    watchSelection: () => () => true,
  };
}

async function render(showDiscover = true, language = "zh-CN", props: {
  boundInstanceId?: string;
  onOpenInstance?: (instanceId: string, tab?: "overview" | "content" | "worlds" | "logs" | "settings") => void;
  onOpenSettings?: () => void;
  onDownloads?: () => void;
} = {}) {
  const i18n = createLauncherI18n(language, language);
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(GlassProvider, { effects: "lite", reducedMotion: true }, createElement(ToastProvider, null, showDiscover ? createElement(DiscoverPage, props) : createElement("div"))))));
}

async function submitSearch(query: string) {
  const input = container.querySelector<HTMLInputElement>('input[type="search"]')!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => container.querySelector<HTMLFormElement>('form[role="search"]')!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.getAttribute("role") === "combobox" ? new DOMRect(24, 200, 260, 44) : new DOMRect();
  });
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mockLauncher = fixture();
  resourcePlan = plan();
  instanceContexts = {};
  project.project_type = "mod";
  commandMock.mockReset();
  commandMock.mockImplementation(async (name, args) => {
    if (name === "get_service_status") return { curseforgeConfigured: true, microsoftConfigured: false };
    if (name === "search_modrinth" || name === "search_curseforge") {
      return searchMock(name, (args ?? {}) as Record<string, unknown>);
    }
    if (name === "get_modrinth_project_details" || name === "get_curseforge_project_details") return details;
    if (name === "get_resource_context") {
      const versionId = typeof args?.versionId === "string" ? args.versionId : "";
      const instanceId = typeof args?.instanceId === "string" ? args.instanceId : "";
      const entry = instanceContexts[instanceId];
      if (entry && entry.versionId === versionId) return entry.context;
      const resolved = profileContexts[versionId];
      if (resolved) return resolved;
      throw { code: "resource.versionMissing" };
    }
    if (name === "resolve_resource_targets") return resourcePlan;
    if (name === "list_loader_versions") return [{ id: "0.16.9", stable: true, recommended: true }];
    if (name === "list_download_tasks") return { revision: 0, tasks: [] };
    if (name === "reserve_resource_task") return "resource-task";
    if (name === "create_instance_for_resource") return { instance: { ...mockLauncher.data.instances[0], id: "new", versionId: fabricVersion, name: "Sodium" }, install: {} };
    if (name === "search_curseforge") return { hits: [project] };
    if (name === "install_resource" || name === "install_curseforge_resource") return { name: "Sodium", fileName: "sodium.jar", path: "fixture/sodium.jar" };
    if (name === "list_modpack_versions") return [];
    return null;
  });
  searchMock.mockReset();
  searchMock.mockResolvedValue(searchPage([project], 1));
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.clearAllMocks();
});

async function chooseFilter(label: string, value: string) {
  await act(async () => combobox(label).click());
  await act(async () => document.querySelector<HTMLElement>(`[role="option"][data-value="${value}"]`)!.click());
}

describe("Discover mod support", () => {
  const modal = () => container.querySelector<HTMLDialogElement>(".vx-mod-support[open]")!;
  const row = (game: string) => modal().querySelector<HTMLElement>('[data-game-version="' + game + '"]')!;
  async function openSupport() {
    const button = container.querySelector<HTMLButtonElement>('[data-mod-support="card"]');
    expect(button).toBeTruthy();
    await act(async () => button!.click());
    expect(modal()).toBeTruthy();
  }
  const page = {
    versions: [
      { gameVersion: "1.21.1", loaders: ["fabric", "quilt"] },
      { gameVersion: "1.20.4", loaders: ["forge"] },
      { gameVersion: "24w14a", loaders: [] },
    ],
    nextOffset: null, limited: false,
  };

  it("shows every declared combination before changing filters and never guesses a local match", async () => {
    mockLauncher.selectedVersionId = fabricVersion;
    mockLauncher.data.instances[0].versionId = fabricVersion;
    await render();
    await submitSearch("sodium");
    const searches = searchMock.mock.calls.length;
    expect(commandMock.mock.calls.some(([name]) => name === "get_mod_support")).toBe(false);
    commandMock.mockResolvedValueOnce(page);
    await openSupport();
    expect(commandMock).toHaveBeenCalledWith("get_mod_support", { source: "modrinth", projectId: "sodium", offset: 0 });
    expect(row("1.21.1").textContent).toContain("本机有匹配实例");
    expect(row("1.20.4").textContent).not.toContain("本机有匹配实例");
    expect(row("24w14a").textContent).toContain("未标注加载器");
    await act(async () => modal().querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="quilt"]')!.click());
    expect(row("1.21.1").textContent).not.toContain("本机有匹配实例");
    expect(row("1.20.4")).toBeNull();
    expect(searchMock).toHaveBeenCalledTimes(searches);
    await act(async () => row("1.21.1").querySelector<HTMLButtonElement>("[data-apply-version]")!.click());
    expect(searchMock).toHaveBeenCalledTimes(searches + 1);
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      query: "sodium", offset: 0, gameVersion: "1.21.1", loader: "quilt",
    }));
    expect(mockLauncher.selectInstance).not.toHaveBeenCalled();
    expect(mockLauncher.selectVersion).not.toHaveBeenCalled();
  });

  it("keeps an unlisted snapshot selected even before choosing a target", async () => {
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersionId = "";
    await render();
    commandMock.mockResolvedValueOnce(page);
    await openSupport();
    await act(async () => row("24w14a").querySelector<HTMLButtonElement>("[data-apply-version]")!.click());
    expect(combobox("游戏版本").textContent).toBe("24w14a");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      gameVersion: "24w14a", loader: undefined, offset: 0,
    }));
    expect(commandMock.mock.calls.some(([name]) => name === "resolve_resource_targets")).toBe(false);
  });

  it("keeps a favorite found through older files visible without inferring another loader", async () => {
    mockLauncher.selectedVersionId = fabricVersion;
    searchMock.mockResolvedValue(searchPage([{ ...project, loaders: ["fabric"] }]));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Star Sodium"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-queue-favorites")!.click());
    searchMock.mockClear();
    commandMock.mockResolvedValueOnce(page);
    await openSupport();
    await act(async () => modal().querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="forge"]')!.click());
    await act(async () => row("1.20.4").querySelector<HTMLButtonElement>("[data-apply-version]")!.click());
    const saved = () => container.querySelector('[data-project-id="sodium"]');
    expect(saved()).toBeTruthy();
    expect(saved()?.querySelector(".vx-project-card__support-preview")?.textContent).toContain("1.20.4");
    await chooseFilter("Loader", "fabric");
    expect(saved()).toBeNull();
    await chooseFilter("Game version", "1.21.1");
    expect(saved()).toBeTruthy();
    expect(searchMock).not.toHaveBeenCalled();
  });

  it("lets a bound instance inspect other versions without unlocking the target", async () => {
    await render(true, "zh-CN", { boundInstanceId: "fixture-world" });
    commandMock.mockResolvedValueOnce(page);
    await openSupport();
    expect(row("1.20.4").textContent).toContain("Forge");
    expect(modal().querySelector("[data-apply-version]")).toBeNull();
    expect(container.querySelector("[data-mod-browse-all]")).toBeNull();
    expect(combobox("游戏版本").disabled).toBe(true);
  });

  it("retries first and subsequent pages, including an empty file page, with an explicit partial state", async () => {
    await render();
    commandMock.mockRejectedValueOnce({ code: "resource.versionMissing" })
      .mockResolvedValueOnce({ versions: [], nextOffset: 50, limited: false })
      .mockRejectedValueOnce({ code: "resource.versionMissing" })
      .mockResolvedValueOnce({ ...page, limited: true });
    await openSupport();
    const retry = () => [...modal().querySelectorAll("button")].find(button => button.textContent === "重试")!;
    await act(async () => retry().click());
    expect(modal().textContent).toContain("当前列表可能不完整");
    expect(modal().querySelector("[data-support-more]")?.textContent).toBe("加载更多版本信息");
    expect(modal().textContent).not.toContain("来源没有提供游戏版本信息");
    await act(async () => modal().querySelector<HTMLButtonElement>("[data-support-more]")!.click());
    await act(async () => retry().click());
    expect(row("1.20.4").textContent).toContain("Forge");
    expect(modal().textContent).toContain("来源只返回了部分文件，可到项目页核对支持的版本。");
    expect(commandMock.mock.calls.filter(([name]) => name === "get_mod_support").map(([, args]) => args?.offset))
      .toEqual([0, 0, 50, 50]);
  });
});

describe("Aurora Discover filters", () => {
  const match = () => container.querySelector<HTMLInputElement>(".vx-discover-match input")!;
  const badge = () => container.querySelector<HTMLElement>(".vx-project-card__compatibility");

  it("leaves previous rows unlabelled while Aurora changes filters and ignores a late page", async () => {
    mockLauncher.selectedVersionId = fabricVersion;
    searchMock.mockResolvedValue(searchPage([{ ...project, loaders: ["fabric"] }], 40, 20));
    await render(true, "en-US");
    let finishPage!: (page: SearchPage) => void;
    searchMock.mockImplementationOnce(() => new Promise(resolve => { finishPage = resolve; }));
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!.click());
    let finishSearch!: (page: SearchPage) => void;
    searchMock.mockImplementationOnce(() => new Promise(resolve => { finishSearch = resolve; }));
    await act(async () => match().click());
    expect(container.querySelector(".vx-project-grid")?.hasAttribute("inert")).toBe(true);
    expect(badge()).toBeNull();
    searchMock.mockResolvedValue(searchPage([{ ...project, project_id: "aurora", loaders: ["quilt"] }], 1));
    await chooseFilter("Loader", "quilt");
    await act(async () => {
      finishPage(searchPage([{ ...project, project_id: "late" }], 40, 40));
      finishSearch(searchPage([project], 40, 20));
    });
    expect([...container.querySelectorAll<HTMLElement>("article[data-project-id]")].map(row => row.dataset.projectId)).toEqual(["aurora"]);
    expect(badge()?.textContent).toContain("Quilt");
    expect(container.querySelector(".vx-discover-load-more button")).toBeNull();
  });

  it.each(["resourcepack", "shader", "modpack"])("omits the saved mod loader for %s in both the request and the rows", async type => {
    mockLauncher.selectedVersionId = forgeVersion;
    await render(true, "en-US");
    await act(async () => match().click());
    searchMock.mockResolvedValue(searchPage([{ ...project, project_type: type, versions: ["1.20.1"] }]));
    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-" + type)!.click());
    for (const source of ["Modrinth", "CurseForge"] as const) {
      await chooseSource(source);
      expect(searchMock).toHaveBeenLastCalledWith("search_" + source.toLowerCase(), expect.objectContaining({
        resourceType: type, gameVersion: type === "modpack" ? undefined : "1.20.1", loader: undefined,
      }));
      if (type === "modpack") expect(badge()).toBeNull();
      else {
        expect(badge()?.textContent).toContain("1.20.1");
        expect(badge()?.textContent).not.toContain("Forge");
        expect(badge()?.dataset.compatible).not.toBe("true");
      }
    }
  });

  it("names the active filters even when Aurora needs another loader or game version", async () => {
    mockLauncher.selectedVersionId = fabricVersion;
    searchMock.mockResolvedValue(searchPage([{ ...project, loaders: ["forge"] }, {
      ...project, project_id: "older", versions: ["1.20.4"], loaders: ["fabric"],
    }]));
    await render(true, "en-US");
    const warnings = [...container.querySelectorAll<HTMLElement>(".vx-project-card__compatibility")];
    expect(warnings).toHaveLength(2);
    expect(warnings[0].textContent).toContain("Needs Forge");
    expect(warnings[1].textContent).toContain("No file for 1.21.1");
    for (const warning of warnings) {
      expect(warning.textContent).toContain("1.21.1");
      expect(warning.textContent).toContain("Fabric");
      expect(warning.dataset.compatible).toBe("false");
    }
  });

  it("offers only working loader choices when Aurora has no mod loader", async () => {
    await render(true, "en-US");
    await act(async () => match().click());
    expect(combobox("Loader").textContent).toBe("Any loader");
    expect(container.querySelector(".vx-discover-heading__chips")?.textContent).toBe("Version: 1.21.1");
    await act(async () => combobox("Loader").click());
    expect([...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.dataset.value))
      .toEqual(["", "fabric", "forge", "neoforge", "quilt"]);
  });

  it("clears the keyword and filters when browsing all mods from an empty vanilla search", async () => {
    searchMock.mockResolvedValue(searchPage([]));
    await render(true, "en-US");
    await submitSearch("Aurora missing");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ query: "Aurora missing" }));
    const browse = [...container.querySelectorAll("button")].find(button => button.textContent === "Browse all mods")!;
    await act(async () => browse.click());
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      query: "", gameVersion: undefined, loader: undefined, offset: 0,
    }));
    expect(container.querySelector<HTMLInputElement>('input[type="search"]')!.value).toBe("");
    expect(combobox("Game version").textContent).toBe("Any game version");
    expect(combobox("Loader").textContent).toBe("Any loader");
    expect(container.querySelector(".vx-discover-heading__chips")).toBeNull();
  });

  it("keeps filters editable without a target and keeps manual choices when a target appears", async () => {
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersionId = "";
    await render(true, "en-US");
    expect(match().checked).toBe(false);
    expect(match().disabled).toBe(true);
    expect(combobox("Game version").disabled).toBe(false);
    expect(combobox("Loader").disabled).toBe(false);
    await chooseFilter("Loader", "neoforge");
    mockLauncher.selectedInstance = mockLauncher.data.instances[0];
    mockLauncher.selectedVersionId = fabricVersion;
    await render(true, "en-US");
    expect(match().disabled).toBe(false);
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      gameVersion: undefined, loader: "neoforge",
    }));
    expect(badge()?.textContent).toContain("NeoForge");
    expect(badge()?.textContent).not.toContain("Fits");
    await act(async () => match().click());
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      gameVersion: "1.21.1", loader: "fabric",
    }));
  });

  it("restores matching on return and names the version folder when no instance is selected", async () => {
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersionId = fabricVersion;
    await render(true, "en-US");
    await act(async () => match().click());
    await chooseFilter("Loader", "quilt");
    await chooseCurseForge();
    await render(false);
    await render(true, "en-US");
    expect(match().checked).toBe(true);
    expect(match().closest("label")?.textContent).toBe("Match selected version");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      gameVersion: "1.21.1", loader: "fabric", offset: 0, sort: "relevance",
    }));
    expect(badge()?.textContent).toContain("1.21.1 + Fabric");
    expect(badge()?.textContent).not.toContain("Fits");
  });

  it("uses the latest loader when the search text settles and ignores the earlier response", async () => {
    await render(true, "en-US");
    await act(async () => match().click());
    vi.useFakeTimers();
    try {
      const input = container.querySelector<HTMLInputElement>('input[type="search"]')!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, " Aurora ");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      let finish!: (page: SearchPage) => void;
      searchMock.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
      await chooseFilter("Loader", "quilt");
      await act(async () => vi.advanceTimersByTimeAsync(299));
      expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ query: "", loader: "quilt" }));
      searchMock.mockResolvedValue(searchPage([{ ...project, project_id: "aurora", loaders: ["quilt"] }], 1));
      await act(async () => vi.advanceTimersByTimeAsync(1));
      expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
        query: "Aurora", gameVersion: "1.21.1", loader: "quilt", offset: 0,
      }));
      await act(async () => finish(searchPage([project], 35)));
      expect(container.querySelector('[data-project-id="aurora"]')).not.toBeNull();
      expect(container.querySelector('[data-project-id="sodium"]')).toBeNull();
      expect(badge()?.textContent).toContain("1.21.1 + Quilt");
    } finally {
      vi.useRealTimers();
    }
  });

  it("distinguishes filtered-out favorites from an empty Aurora shelf", async () => {
    searchMock.mockResolvedValue(searchPage([{ ...project, loaders: ["fabric"] }]));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Star Sodium"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-queue-favorites")!.click());
    await submitSearch("Aurora");
    const results = container.querySelector(".vx-discover-results")!;
    expect(results.textContent).toContain("No results for");
    expect(results.textContent).not.toContain("No favorites here");
    const clear = [...results.querySelectorAll("button")].find(button => button.textContent === "Clear filters")!;
    await act(async () => clear.click());
    expect(results.querySelector('[data-project-id="sodium"]')).not.toBeNull();
    await act(async () => combobox("Sort by").click());
    expect([...document.querySelectorAll('[role="option"]')].map(item => item.textContent)).toEqual(["Downloads", "Name"]);
  });

  it("does not offer to remove version filters that never applied to modpacks", async () => {
    searchMock.mockResolvedValue(searchPage([]));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-modpack")!.click());
    const results = container.querySelector(".vx-discover-results")!;
    expect(results.textContent).toContain("No resources found");
    expect(results.textContent).not.toContain("Show every version and loader");
    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-mod")!.click());
    await act(async () => match().click());
    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-modpack")!.click());
    expect(results.textContent).not.toContain("Clear filters");
  });

  it("offers the next page after CurseForge skips a whole page for a vanilla Aurora target", async () => {
    searchMock.mockResolvedValue(searchPage([], 40, 20));
    await render(true, "en-US");
    await chooseCurseForge();
    expect(container.textContent).not.toContain("This instance has no mod loader");
    expect(container.textContent).not.toContain("No resources found");
    searchMock.mockResolvedValue(searchPage([project], 40, 40));
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!.click());
    expect(searchMock).toHaveBeenLastCalledWith("search_curseforge", expect.objectContaining({
      offset: 20, gameVersion: "1.21.1", loader: undefined,
    }));
    expect(container.querySelector('[data-project-id="sodium"]')).not.toBeNull();
  });

  it("offers Retry or manual browsing when Aurora cannot read a matched profile", async () => {
    mockLauncher.selectedVersionId = "Aurora-unavailable";
    await render(true, "en-US");
    expect(searchMock).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Version information is unavailable");
    expect(container.querySelector(".vx-discover-error")?.textContent).toContain("Retry");
    expect(match().checked).toBe(true);
    await act(async () => match().click());
    expect(combobox("Game version").disabled).toBe(false);
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ gameVersion: undefined, loader: undefined }));
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("removes the Aurora fit label and paging if the same search fails on a changed profile", async () => {
    const id = "fixture-world";
    instanceContexts[id] = { versionId: "1.21.1", context: { gameVersion: "1.20.4", loader: "fabric" } };
    searchMock.mockResolvedValueOnce(searchPage([{ ...project, versions: ["1.20.4"], loaders: ["fabric"] }], 40, 20));
    await render(true, "en-US");
    expect(badge()?.textContent).toContain("1.20.4 + Fabric");
    instanceContexts[id].context = { gameVersion: "26.4.1", loader: "forge" };
    searchMock.mockRejectedValueOnce(new Error("Aurora offline"));
    await submitSearch("");
    expect(combobox("Game version").textContent).toBe("26.4.1");
    expect(combobox("Loader").textContent).toBe("Forge");
    expect(badge()).toBeNull();
    expect(container.querySelector(".vx-project-grid")?.hasAttribute("inert")).toBe(true);
    expect(container.querySelector(".vx-discover-load-more button")).toBeNull();
  });

  it.each(["Modrinth", "CurseForge"] as const)("keeps a %s mod with missing loader data visible and unverified in favorites", async source => {
    mockLauncher.selectedVersionId = fabricVersion;
    searchMock.mockResolvedValue(searchPage([project]));
    await render(true, "en-US");
    await chooseSource(source);
    const checkUnknown = () => {
      expect(container.querySelector('[data-project-id="sodium"]')).not.toBeNull();
      expect(badge()?.textContent).toContain("1.21.1 + Fabric");
      expect(badge()?.dataset.compatible).toBeUndefined();
      expect(badge()?.textContent).not.toContain("Fits");
    };
    checkUnknown();
    await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Star Sodium"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-queue-favorites")!.click());
    checkUnknown();
    expect(container.querySelector(".vx-discover-heading")?.textContent).toContain("1 of 1");
  });

  it("filters Aurora favorites by file pairs and leaves unpaired combinations unverified", async () => {
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.20.4", loader: "forge" } };
    const unpaired = { ...project, versions: ["1.20.4", "26.4.1"], loaders: ["fabric", "forge"] };
    const paired = { ...unpaired, project_id: "paired", title: "Aurora",
      loaders_by_version: { "1.20.4": ["fabric"], "26.4.1": ["forge"] } };
    searchMock.mockResolvedValue(searchPage([paired, unpaired]));
    await render(true, "en-US");
    await chooseCurseForge();
    await act(async () => match().click());
    await chooseFilter("Loader", "fabric");
    for (const name of ["Aurora", "Sodium"]) {
      await act(async () => container.querySelector<HTMLButtonElement>(`button[aria-label="Star ${name}"]`)!.click());
    }
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-queue-favorites")!.click());
    expect(container.querySelector('[data-project-id="paired"]')).not.toBeNull();
    await act(async () => match().click());
    expect(container.querySelector('[data-project-id="paired"]')).toBeNull();
    expect(container.querySelector('[data-project-id="sodium"]')).not.toBeNull();
    expect(badge()?.textContent).toContain("1.20.4 + Forge");
    expect(badge()?.dataset.compatible).toBeUndefined();
  });

  it("shows 26.4.1 on the rows when the version folder still uses 1.20.4", async () => {
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersionId = "fabric-1.20.4";
    instanceContexts[""] = { versionId: "fabric-1.20.4", context: { gameVersion: "1.20.4", loader: "fabric" } };
    mockLauncher.manifest!.versions = [{ id: "26.4.1", type: "release", releaseTime: "", url: "" }];
    searchMock.mockResolvedValue(searchPage([{ ...project, versions: ["1.20.4", "26.4.1"], loaders: ["fabric"] }], 5094));
    await render();
    await act(async () => match().click());
    await chooseFilter("加载器", "");
    await chooseFilter("游戏版本", "26.4.1");

    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      query: "", resourceType: "mod", gameVersion: "26.4.1", loader: undefined, sort: "relevance", offset: 0, limit: 20,
    }));
    expect(container.querySelector(".vx-discover-heading__chips")?.textContent).toContain("26.4.1");
    expect(container.querySelector(".vx-discover-heading")?.textContent).toContain("5,094");
    expect(badge()?.textContent).toContain("26.4.1");
    expect(badge()?.textContent).not.toContain("1.20.4");
    expect(badge()?.dataset.compatible).not.toBe("true");
    expect(badge()?.title).not.toContain("1.20.4");
  });

  it("requires a version for remote CurseForge loader filters across sources and pages", async () => {
    searchMock.mockResolvedValue(searchPage([project], 40, 20));
    await render(true, "en-US");
    await act(async () => match().click());
    await chooseFilter("Game version", "");
    await chooseFilter("Loader", "forge");
    await chooseCurseForge();
    expect(searchMock).toHaveBeenLastCalledWith("search_curseforge", expect.objectContaining({
      gameVersion: undefined, loader: undefined, offset: 0,
    }));
    expect(combobox("Loader").disabled).toBe(true);
    expect(combobox("Loader").textContent).toBe("Any loader");
    expect(badge()).toBeNull();
    expect(container.querySelector(".vx-discover-heading__chips")).toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!.click());
    expect(searchMock).toHaveBeenLastCalledWith("search_curseforge", expect.objectContaining({
      gameVersion: undefined, loader: undefined, offset: 20,
    }));
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-queue-favorites")!.click());
    expect(combobox("Loader").disabled).toBe(false);
    expect(combobox("Loader").textContent).toBe("Forge");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-queue-favorites")!.click());
    expect(combobox("Loader").disabled).toBe(true);
    await chooseSource("Modrinth");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ gameVersion: undefined, loader: "forge" }));
    expect(badge()?.textContent).toContain("Forge");
    await chooseCurseForge();
    await chooseFilter("Game version", "1.21.1");
    expect(combobox("Loader").disabled).toBe(false);
    expect(searchMock).toHaveBeenLastCalledWith("search_curseforge", expect.objectContaining({ gameVersion: "1.21.1", loader: "forge" }));
  });

  it.each(["Modrinth", "CurseForge"] as const)("keeps a manual loader separate from the install target on %s", async source => {
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.21.1", loader: "fabric" } };
    searchMock.mockResolvedValue(searchPage([{ ...project, loaders: ["fabric", "forge"] }]));
    await render(true, "en-US");
    await chooseSource(source);
    await act(async () => match().click());
    await chooseFilter("Loader", "forge");
    expect(searchMock).toHaveBeenLastCalledWith("search_" + source.toLowerCase(), expect.objectContaining({
      gameVersion: "1.21.1", loader: "forge",
    }));
    expect(badge()?.textContent).toContain("1.21.1");
    expect(badge()?.textContent).toContain("Forge");
    expect(badge()?.textContent).not.toContain("Fits");
    expect(badge()?.dataset.compatible).not.toBe("true");
    expect(badge()?.title).not.toContain(mockLauncher.selectedInstance!.name);

    await chooseFilter("Game version", "");
    if (source === "CurseForge") {
      expect(combobox("Loader").disabled).toBe(true);
      expect(searchMock).toHaveBeenLastCalledWith("search_curseforge", expect.objectContaining({ gameVersion: undefined, loader: undefined }));
      expect(container.querySelector(".vx-discover-heading__chips")).toBeNull();
    } else {
      expect(badge()?.textContent).toContain("Forge");
      expect(badge()?.textContent).not.toContain("1.21.1");
      await chooseFilter("Loader", "");
    }
    expect(badge()).toBeNull();
    await act(async () => match().click());
    expect(badge()?.textContent).toContain("Fits " + mockLauncher.selectedInstance!.name);
    expect(badge()?.textContent).toContain("1.21.1");
    expect(badge()?.textContent).toContain("Fabric");
    expect(badge()?.dataset.compatible).toBe("true");
  });
});

describe("DiscoverPage", () => {

  it.each(["modrinth", "curseforge"] as const)("pins the selected historical %s file in both IPC calls", async (source) => {
    const dispatched = commandMock.getMockImplementation()!;
    const historical = source === "modrinth" ? "older-release" : "8675309";
    const pinned = source === "modrinth" ? { resourceVersionId: historical } : { fileId: Number(historical) };
    const chosen = { ...details.versions[0], id: historical, name: "Historical version" };
    const incompatible = { ...chosen, id: source === "modrinth" ? "incompatible" : "8675310", name: "Incompatible version", compatible: false };
    commandMock.mockImplementation(async (name, args) => {
      if (name === "get_modrinth_project_details" || name === "get_curseforge_project_details") {
        return { ...details, versions: [chosen, incompatible] };
      }
      return dispatched(name, args);
    });

    await render();
    if (source === "curseforge") await chooseCurseForge();
    await act(async () => [...container.querySelectorAll("button")].find(button => button.textContent?.includes("查看详情"))!.click());
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-project-details .vx-resource-row")];
    const rejected = rows.find(row => row.textContent?.includes("Incompatible version"))?.querySelector("button");
    const accepted = rows.find(row => row.textContent?.includes("Historical version"))?.querySelector("button");
    expect(rejected?.disabled).toBe(true);
    expect(accepted?.disabled).toBe(false);
    await act(async () => accepted!.click());

    expect(commandMock).toHaveBeenCalledWith("reserve_resource_task", { request: {
      source, projectId: "sodium", resourceType: "mod",
      target: { mode: "existing", versionId: "1.21.1", instanceId: "fixture-world", ...pinned },
    } });
    expect(commandMock).toHaveBeenCalledWith(source === "modrinth" ? "install_resource" : "install_curseforge_resource", {
      projectId: "sodium", versionId: "1.21.1", instanceId: "fixture-world", resourceType: "mod", taskId: "resource-task", ...pinned,
    });
    if (source === "modrinth") {
      expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", {
        source, projectId: "sodium", resourceType: "mod", ...pinned,
      });
    }
  });



  it("uses the selected CurseForge file when creating a compatible new instance", async () => {
    mockLauncher.selectedVersionId = "";
    mockLauncher.selectedInstance = undefined;
    const cf = { ...project, project_id: "90210" };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "search_curseforge") return { hits: [cf] };
      if (name === "get_curseforge_project_details") return { ...details, project: cf,
        versions: [{ ...details.versions[0], id: "8675309", compatible: false, loaders: ["quilt"], gameVersions: ["1.20.1"] }] };
      if (name === "resolve_resource_targets" && args?.fileId === 8675309) return { ...plan(false), projectId: "90210",
        suggestion: { loader: "quilt", gameVersion: "1.20.1", name: "Sodium", matrix: [{ loader: "quilt", gameVersions: ["1.20.1"] }] } };
      if (name === "list_loader_versions") return [{ id: "0.26.0", stable: true, recommended: true }];
      return dispatch(name, args);
    });
    await render();
    await chooseCurseForge();
    await act(async () => [...container.querySelectorAll("button")].find(button => button.textContent?.includes("查看详情"))!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-details .vx-resource-row button")!.click());
    expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", { source: "curseforge", projectId: "90210", resourceType: "mod", fileId: 8675309 });
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog.querySelector('[aria-label="加载器"]')?.textContent).toBe("Quilt");
    expect(dialog.querySelector('[aria-label="游戏版本"]')?.textContent).toContain("1.20.1");
    await act(async () => dialogButton("创建并安装").click());
    const exact = { gameVersion: "1.20.1", loader: "quilt", loaderVersion: "0.26.0", name: "Sodium", fileId: 8675309 };
    expect(commandMock).toHaveBeenCalledWith("reserve_resource_task", { request: {
      source: "curseforge", projectId: "90210", resourceType: "mod", target: { mode: "create", ...exact },
    } });
    expect(commandMock).toHaveBeenCalledWith("create_instance_for_resource", {
      source: "curseforge", projectId: "90210", resourceType: "mod", taskId: "resource-task", ...exact,
    });
    expect(commandMock.mock.calls.some(([name]) => name === "install_curseforge_resource")).toBe(false);
  });

  it("retains a historical file through new-instance planning, reserve, and install", async () => {
    mockLauncher.selectedVersionId = "";
    mockLauncher.selectedInstance = undefined;
    const pinnedSuggestion = { loader: "quilt" as const, gameVersion: "1.20.1", name: "Sodium",
      matrix: [{ loader: "quilt" as const, gameVersions: ["1.20.1"] }] };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "get_modrinth_project_details") return {
        ...details, versions: [{ ...details.versions[0], id: "older", compatible: false,
          loaders: ["quilt"], gameVersions: ["1.20.1"] }],
      };
      if (name === "list_loader_versions") return [{ id: "0.26.0", stable: true, recommended: true }];
      if (name === "resolve_resource_targets" && args?.resourceVersionId === "older") {
        return { ...plan(false), suggestion: pinnedSuggestion };
      }
      return dispatch(name, args);
    });
    await render();
    await act(async () => [...container.querySelectorAll("button")].find(button => button.textContent?.includes("查看详情"))!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-details .vx-resource-row button")!.click());

    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog.open).toBe(true);
    expect(dialog.querySelector('[aria-label="加载器"]')?.textContent).toBe("Quilt");
    expect(dialog.querySelector('[aria-label="游戏版本"]')?.textContent).toContain("1.20.1");
    expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", {
      source: "modrinth", projectId: "sodium", resourceType: "mod", resourceVersionId: "older",
    });

    await act(async () => dialogButton("创建并安装").click());
    expect(commandMock).toHaveBeenCalledWith("reserve_resource_task", { request: {
      source: "modrinth", projectId: "sodium", resourceType: "mod",
      target: expect.objectContaining({ mode: "create", loader: "quilt", loaderVersion: "0.26.0", gameVersion: "1.20.1", resourceVersionId: "older" }),
    } });
    expect(commandMock).toHaveBeenCalledWith("create_instance_for_resource", expect.objectContaining({
      source: "modrinth", projectId: "sodium", resourceType: "mod", taskId: "resource-task",
      loader: "quilt", loaderVersion: "0.26.0", gameVersion: "1.20.1", resourceVersionId: "older",
    }));
  });

  it("opens a Modrinth target picker for the historical version without a selected instance or game version", async () => {
    mockLauncher.selectedVersionId = "";
    mockLauncher.selectedInstance = undefined;
    const dispatched = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "get_modrinth_project_details") {
        return { ...details, versions: [{ ...details.versions[0], id: "older", compatible: false }] };
      }
      return dispatched(name, args);
    });
    await render();
    await act(async () => [...container.querySelectorAll("button")].find(button => button.textContent?.includes("查看详情"))!.click());
    const install = container.querySelector<HTMLButtonElement>(".vx-project-details .vx-resource-row button");
    expect(install?.disabled).toBe(false);
    await act(async () => install!.click());
    expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", {
      source: "modrinth", projectId: "sodium", resourceType: "mod", resourceVersionId: "older",
    });
    expect(commandMock).not.toHaveBeenCalledWith("reserve_resource_task", expect.anything());
    expect(container.querySelector<HTMLDialogElement>(".vx-install-target")?.open).toBe(true);
  });


  const curseforgePackRelease = { id: "123456", name: "Example release", versionNumber: "1.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01" };
  async function openCurseforgeModpackDialog(pack: ResourceProject) {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "search_curseforge") return { hits: [pack] };
      return dispatch(name, args);
    });
    await render();
    await chooseCurseForge();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-modpack')!.click());
    const card = container.querySelector(`[data-project-id="${pack.project_id}"]`)!;
    await act(async () => (card.querySelector('.vx-project-card__actions button:first-child') as HTMLButtonElement).click());
    return container.querySelector<HTMLDialogElement>('.vx-create-dialog[open]')!;
  }

  it.each(["card", "details"] as const)("installs a CurseForge modpack online from %s", async (entry) => {
    const pack = { ...project, project_type: "modpack", project_id: "90210", title: "Example CurseForge pack" };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "search_curseforge") return { hits: [pack] };
      if (name === "get_curseforge_project_details") return { ...details, project: pack, versions: [curseforgePackRelease], dependencies: [] };
      if (name === "list_curseforge_modpack_versions") return [curseforgePackRelease];
      if (name === "install_curseforge_modpack") return { instance: mockLauncher.data.instances[0], warnings: [] };
      return dispatch(name, args);
    });
    await render();
    await chooseCurseForge();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-modpack')!.click());
    const card = container.querySelector('[data-project-id="90210"]')!;
    if (entry === "details") {
      await act(async () => (card.querySelector('.vx-project-card__actions button:last-child') as HTMLButtonElement).click());
      const drawer = container.querySelector('.vx-project-details')!;
      const action = [...drawer.querySelectorAll<HTMLButtonElement>('.vx-dialog__footer button')].find(button => button.textContent === "安装最新兼容版")!;
      await act(async () => action.click());
    } else {
      await act(async () => (card.querySelector('.vx-project-card__actions button:first-child') as HTMLButtonElement).click());
    }
    expect(commandMock).toHaveBeenCalledWith("list_curseforge_modpack_versions", { projectId: "90210" });
    const dialog = container.querySelector<HTMLDialogElement>('.vx-create-dialog[open]')!;
    expect(dialog.textContent).toContain("只列出正式版。整合包里有作者不允许其他应用下载的文件时，安装会停止并列出这些文件。");
    const install = [...dialog.querySelectorAll<HTMLButtonElement>('.vx-dialog__footer button')].find(button => button.textContent === "安装整合包")!;
    await act(async () => install.click());
    expect(commandMock).toHaveBeenCalledWith("install_curseforge_modpack", {
      projectId: "90210",
      fileId: 123456,
      name: "Example CurseForge pack",
      includeOptional: false,
    });
    expect(commandMock.mock.calls.some(([name]) => name === "list_modpack_versions" || name === "install_modrinth_modpack")).toBe(false);
  });

  it("keeps the CurseForge local ZIP import on a secondary button", async () => {
    const pack = { ...project, project_type: "modpack", project_id: "90210", title: "Example CurseForge pack" };
    const localPath = "C:\\SyntheticFixture\\CurseForgePack.zip";
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_curseforge_modpack_versions") return [curseforgePackRelease];
      if (name === "choose_launcher_path") return [localPath];
      if (name === "import_modpack") return { instance: mockLauncher.data.instances[0], warnings: [] };
      return dispatch(name, args);
    });
    const dialog = await openCurseforgeModpackDialog(pack);
    const importZip = [...dialog.querySelectorAll<HTMLButtonElement>('.vx-dialog__footer button')].find(button => button.textContent === "改为导入 CurseForge ZIP")!;
    expect(importZip).toBeDefined();
    expect(importZip.classList.contains("vx-button--secondary")).toBe(true);
    // The visible optional-files choice applies to the ZIP import too, unticked and ticked.
    const imports = () => commandMock.mock.calls.filter(([name]) => name === "import_modpack").map(([, args]) => args as Record<string, unknown>);
    await act(async () => importZip.click());
    expect(commandMock).toHaveBeenCalledWith("choose_launcher_path", expect.objectContaining({ purpose: "packRead" }));
    expect(imports()[0]).toEqual(expect.objectContaining({ path: localPath, includeOptional: false }));
    const again = await openCurseforgeModpackDialog(pack);
    await act(async () => again.querySelector<HTMLInputElement>('.vx-check-row input[type="checkbox"]')!.click());
    const importAgain = [...again.querySelectorAll<HTMLButtonElement>('.vx-dialog__footer button')].find(button => button.textContent === "改为导入 CurseForge ZIP")!;
    await act(async () => importAgain.click());
    expect(imports()[1]).toEqual(expect.objectContaining({ path: localPath, includeOptional: true }));
    expect(commandMock.mock.calls.some(([name]) => name === "install_curseforge_modpack" || name === "install_modrinth_modpack")).toBe(false);
  });

  it("never sends a key typed for a Library-style import from the modpack dialog", async () => {
    // Discover keeps one dialog: "create instance" opens it without a project
    // (with the key field), a modpack opens it with one (without the field).
    const { CreateInstanceDialog } = await import("../library/CreateInstanceDialog");
    const pack = { ...project, project_type: "modpack", project_id: "90213", title: "Key pack" };
    const localPath = "C:\\SyntheticFixture\\KeyPack.zip";
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_curseforge_modpack_versions") return [curseforgePackRelease];
      if (name === "choose_launcher_path") return [localPath];
      if (name === "import_modpack") return { instance: mockLauncher.data.instances[0], warnings: [] };
      return dispatch(name, args);
    });
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    const show = (props: Record<string, unknown>) => act(async () => root.render(createElement(I18nextProvider, { i18n },
      createElement(GlassProvider, { effects: "lite", reducedMotion: true }, createElement(ToastProvider, null,
        createElement(CreateInstanceDialog, { open: true, onOpenChange: () => {}, onInstalled: () => {}, ...props }))))));
    await show({ initialMode: "import" });
    const key = document.querySelector<HTMLInputElement>('.vx-create-dialog[open] input[type="password"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(key, "typed-key-fixture");
      key.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const footer = () => [...document.querySelectorAll<HTMLButtonElement>('.vx-create-dialog[open] .vx-dialog__footer button')];
    await act(async () => footer().find(button => button.textContent === "导入整合包")!.click());
    const imports = () => commandMock.mock.calls.filter(([name]) => name === "import_modpack").map(([, args]) => args as Record<string, unknown>);
    expect(imports()[0].curseforgeApiKey).toBe("typed-key-fixture");
    await show({ project: pack, source: "curseforge" });
    await act(async () => footer().find(button => button.textContent === "改为导入 CurseForge ZIP")!.click());
    expect(imports()).toHaveLength(2);
    expect(imports()[1].curseforgeApiKey).toBeUndefined();
  });

  it.each(["pack-latest", "0", "01", "4294967296"])("refuses an invalid CurseForge file id %s", async (id) => {
    const pack = { ...project, project_type: "modpack", project_id: "90212", title: "Invalid version pack" };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_curseforge_modpack_versions") return [{ ...curseforgePackRelease, id }];
      return dispatch(name, args);
    });
    const dialog = await openCurseforgeModpackDialog(pack);
    const version = dialog.querySelector<HTMLButtonElement>('[role="combobox"][id$="-create-pack-version"]')!;
    expect(version.disabled).toBe(false);
    expect(version.textContent).toContain("Example release");
    const install = [...dialog.querySelectorAll<HTMLButtonElement>('.vx-dialog__footer button')].find(button => button.textContent === "安装整合包")!;
    expect(install.disabled).toBe(true);
    await act(async () => {
      install.click();
      dialog.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(commandMock.mock.calls.some(([name]) => name === "install_curseforge_modpack")).toBe(false);
  });

  it.each([[null, false], [["C:\SyntheticFixture\WrongPack.mrpack"], true]] as const)("keeps the CurseForge ZIP dialogue open for %s", async (response, wrongExtension) => {
    const pack = { ...project, project_type: "modpack", project_id: "90211", title: "Example local pack" };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_curseforge_modpack_versions") return [curseforgePackRelease];
      if (name === "choose_launcher_path") return response;
      return dispatch(name, args);
    });
    const dialog = await openCurseforgeModpackDialog(pack);
    const importZip = [...dialog.querySelectorAll<HTMLButtonElement>('.vx-dialog__footer button')].find(button => button.textContent === "改为导入 CurseForge ZIP")!;
    await act(async () => importZip.click());
    expect(container.querySelector('.vx-create-dialog[open]')).not.toBeNull();
    expect(commandMock.mock.calls.some(([name]) => name === "list_modpack_versions" || name === "import_modpack" || name === "install_modrinth_modpack")).toBe(false);
    if (wrongExtension) expect(container.querySelector('.vx-create-dialog [role="alert"]')?.textContent).toContain('请选择 CurseForge 整合包 ZIP 文件');
    else expect(container.querySelector('.vx-create-dialog [role="alert"]')).toBeNull();
  });

  it("keeps the Modrinth search-to-online-install command scoped to Modrinth packs", async () => {
    const pack = { ...project, project_type: "modpack", project_id: "pack-fixture", title: "Example Modrinth pack" };
    searchMock.mockResolvedValue(searchPage([pack], 1));
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_modpack_versions") return [{ id: "online-v1", name: "Version 1", versionNumber: "1.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01" }];
      if (name === "install_modrinth_modpack") return { instance: mockLauncher.data.instances[0], warnings: [] };
      if (name === "list_versions") return mockLauncher.manifest;
      return dispatch(name, args);
    });
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-modpack')!.click());
    const card = container.querySelector('[data-project-id="pack-fixture"]')!;
    await act(async () => (card.querySelector('.vx-project-card__actions button:first-child') as HTMLButtonElement).click());
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ query: "", offset: 0, sort: "relevance" }));
    expect(commandMock).toHaveBeenCalledWith("list_modpack_versions", { projectId: "pack-fixture" });
    await act(async () => container.querySelector<HTMLButtonElement>('.vx-create-dialog .vx-dialog__footer [data-create-primary]')!.click());
    expect(commandMock).toHaveBeenCalledWith("install_modrinth_modpack", expect.objectContaining({ projectId: "pack-fixture", modpackVersionId: "online-v1" }));
    expect(commandMock.mock.calls.some(([name]) => name === "import_modpack")).toBe(false);
  });

  it("closes the modpack dialog as soon as the install starts and points to Downloads", async () => {
    const pack = { ...project, project_type: "modpack", project_id: "pack-fixture", title: "Example Modrinth pack" };
    searchMock.mockResolvedValue(searchPage([pack], 1));
    let finish!: (value: unknown) => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_modpack_versions") return [{ id: "online-v1", name: "Version 1", versionNumber: "1.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01" }];
      if (name === "install_modrinth_modpack") return new Promise((resolve) => { finish = resolve; });
      if (name === "list_versions") return mockLauncher.manifest;
      return dispatch(name, args);
    });
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-modpack')!.click());
    const card = container.querySelector('[data-project-id="pack-fixture"]')!;
    await act(async () => (card.querySelector('.vx-project-card__actions button:first-child') as HTMLButtonElement).click());
    await act(async () => container.querySelector<HTMLButtonElement>('.vx-create-dialog .vx-dialog__footer [data-create-primary]')!.click());
    // The pack is still downloading, but the dialog has closed and says where to follow it.
    expect(commandMock).toHaveBeenCalledWith("install_modrinth_modpack", expect.objectContaining({ projectId: "pack-fixture" }));
    expect(container.querySelector(".vx-create-dialog")?.hasAttribute("open")).toBe(false);
    expect(document.body.textContent).toContain("正在安装 Example Modrinth pack");
    await act(async () => finish({ instance: mockLauncher.data.instances[0], warnings: [] }));
    expect(container.querySelector(".vx-create-dialog")?.hasAttribute("open")).toBe(false);
  });

  it("treats a modpack as a new instance and installs it into the chosen game folder", async () => {
    const pack = { ...project, project_type: "modpack", project_id: "pack-fixture", title: "Example Modrinth pack" };
    searchMock.mockResolvedValue(searchPage([pack], 1));
    const active = "C:/Games/Main/.minecraft";
    mockLauncher.data.config.gameDirectory = active;
    mockLauncher.data.config.gameFolders = [
      { path: active, label: "Main", active: true },
      { path: "D:/Games/Second/.minecraft", label: "Second", active: false },
    ];
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_modpack_versions") return [{ id: "online-v1", name: "Version 1", versionNumber: "1.0", gameVersions: ["1.20.1"], loaders: ["fabric"], datePublished: "2026-01-01" }];
      if (name === "install_modrinth_modpack") return { instance: mockLauncher.data.instances[0], warnings: [] };
      if (name === "set_active_game_folder") return { ...mockLauncher.data.config, gameDirectory: "D:/Games/Second/.minecraft" };
      if (name === "list_versions") return mockLauncher.manifest;
      return dispatch(name, args);
    });
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-modpack')!.click());
    // No install target applies: the rail explains that a modpack becomes its own instance.
    expect(container.querySelector(".vx-discover-target")).toBeNull();
    expect(container.querySelector(".vx-discover-modpack-target")?.textContent).toContain("安装为新的实例");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ resourceType: "modpack", gameVersion: undefined }));
    const card = container.querySelector('[data-project-id="pack-fixture"]')!;
    await act(async () => (card.querySelector('.vx-project-card__actions button:first-child') as HTMLButtonElement).click());
    const folder = document.querySelector<HTMLButtonElement>('.vx-create-dialog [id$="-create-folder"]')!;
    expect(folder).not.toBeNull();
    await act(async () => folder.click());
    const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((node) => node.textContent?.includes("Second"))!;
    expect(option).not.toBeUndefined();
    await act(async () => option.click());
    await act(async () => container.querySelector<HTMLButtonElement>('.vx-create-dialog .vx-dialog__footer [data-create-primary]')!.click());
    const names = commandMock.mock.calls.map(([name]) => name);
    expect(commandMock).toHaveBeenCalledWith("set_active_game_folder", { path: "D:/Games/Second/.minecraft" });
    expect(names.indexOf("set_active_game_folder")).toBeLessThan(names.indexOf("install_modrinth_modpack"));
  });

  it("introduces discovery with its localized page description and matching flat destination/source controls", async () => {
    await render();
    expect(container.querySelector(".vx-page-header__text p")?.textContent).toBe("为你的实例查找模组、整合包、光影和资源包。");
    expect(container.querySelector(".vx-discover-target .vx-select")?.classList.contains("vx-select--flat")).toBe(true);
    expect(container.querySelector(".vx-discover-target .vx-select__surface")).not.toBeNull();
    expect(container.querySelector(".vx-discover-target .vx-select--embedded")).toBeNull();
    expect(container.querySelector(".vx-discover-source")?.classList.contains("vx-segmented")).toBe(true);
  });
  it("keeps earlier rows after a new search fails and lets the same query retry restore usable results", async () => {
    await render();
    await submitSearch("sodium");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ query: "sodium", offset: 0 }));
    expect(container.querySelector('[data-project-id="sodium"]')).not.toBeNull();

    let rejectSearch!: (cause: Error) => void;
    searchMock.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectSearch = reject; }));
    await submitSearch("iris");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ query: "iris", offset: 0 }));
    expect(container.querySelector('.vx-project-grid')?.hasAttribute("inert")).toBe(true);
    await act(async () => rejectSearch(new Error("offline")));
    expect(container.querySelectorAll('.vx-project-grid [data-project-id]')).toHaveLength(1);
    expect(container.querySelector('.vx-project-grid')?.hasAttribute("inert")).toBe(true);
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(container.querySelector(".vx-discover-earlier")?.textContent).toBe("正在显示之前的结果");

    let resolveRetry!: (value: SearchPage) => void;
    searchMock.mockImplementationOnce(() => new Promise((resolve) => { resolveRetry = resolve; }));
    await submitSearch("iris");
    expect(searchMock).toHaveBeenCalledTimes(4);
    expect(searchMock).toHaveBeenNthCalledWith(4, "search_modrinth", expect.objectContaining({ query: "iris", offset: 0 }));
    expect(container.querySelector('.vx-project-grid')?.getAttribute("aria-busy")).toBe("true");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    await act(async () => resolveRetry(searchPage([{ ...project, project_id: "iris", title: "Iris" }])));
    const freshCard = container.querySelector('[data-project-id="iris"]')!;
    expect(freshCard).not.toBeNull();
    expect(container.querySelector('.vx-project-grid')?.hasAttribute("inert")).toBe(false);
    expect(container.querySelector('.vx-project-grid')?.getAttribute("aria-busy")).toBe("false");
    const install = freshCard.querySelector<HTMLButtonElement>('button[aria-label*="安装"]')!;
    expect(install.disabled).toBe(false);
    await act(async () => install.click());
    expect(commandMock).toHaveBeenCalledWith("install_resource", { projectId: "iris", versionId: "1.21.1", instanceId: "fixture-world", resourceType: "mod", taskId: "resource-task" });
  });

  it("keeps same-source results visible but inert until the new type finishes loading", async () => {
    await render();
    let resolveSearch!: (value: SearchPage) => void;
    searchMock.mockImplementationOnce(() => new Promise((resolve) => { resolveSearch = resolve; }));
    const previousCard = container.querySelector('[data-project-id="sodium"]')!;
    const install = previousCard.querySelector<HTMLButtonElement>('button[aria-label*="安装"]')!;
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-resourcepack')!.click());
    expect(previousCard.isConnected).toBe(true);
    expect(container.querySelector('.vx-project-grid')?.hasAttribute("inert")).toBe(true);
    expect(container.querySelector('.vx-project-grid')?.getAttribute("aria-busy")).toBe("true");
    await act(async () => install.click());
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
    await act(async () => resolveSearch(searchPage([{ ...project, project_id: "fresh-pack", title: "Fresh pack", project_type: "resourcepack" }])));
    expect(container.querySelector('[data-project-id="fresh-pack"]')).not.toBeNull();
    expect(container.querySelector('.vx-project-grid')?.hasAttribute("inert")).toBe(false);
  });

  it("hides old results immediately when a different source is requested", async () => {
    await render();
    searchMock.mockImplementationOnce(() => new Promise(() => {}));
    await chooseCurseForge();
    expect(container.querySelector('[data-project-id="sodium"]')).toBeNull();
    expect(container.querySelector('.vx-project-grid')?.getAttribute("aria-busy")).toBe("true");
  });

  it("keeps the complete drawer content mounted through its native close transition", async () => {
    await render();
    await act(async () => [...container.querySelectorAll("button")].find((button) => button.textContent?.includes("查看详情"))!.click());
    const drawer = container.querySelector<HTMLDialogElement>(".vx-project-details")!;
    expect(drawer.open).toBe(true);
    expect(drawer.textContent).toContain("1.0");
    expect(drawer.textContent).toContain("未知关系");
    await act(async () => drawer.querySelector<HTMLButtonElement>("[data-dialog-close]")!.click());
    expect(drawer.isConnected).toBe(true);
    expect(drawer.open).toBe(false);
    expect(drawer.textContent).toContain("Sodium");
    expect(drawer.textContent).toContain("1.0");
    expect(drawer.textContent).toContain("未知关系");
  });

  it("loads real compatible versions and keeps unknown dependency types distinct", async () => {
    await render();
    await act(async () => Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("查看详情"))!.click());
    expect(commandMock).toHaveBeenCalledWith("get_modrinth_project_details", { projectId: "sodium", versionId: "1.21.1", instanceId: "fixture-world", resourceType: "mod" });
    expect(container.textContent).toContain("1.0");
    expect(container.textContent).toContain("未知关系");
    expect([...container.querySelectorAll(".vx-dependency-kind")].map(node => node.textContent)).toEqual(["未知关系"]);
  });

  it("keeps the description above the loading versions and holds the install until the details arrive", async () => {
    let resolveDetails!: (value: ResourceProjectDetails) => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_modrinth_project_details"
      ? new Promise<ResourceProjectDetails>((resolve) => { resolveDetails = resolve; })
      : dispatch(name, args));
    await render();
    await act(async () => [...container.querySelectorAll("button")].find((button) => button.textContent?.includes("查看详情"))!.click());
    const drawer = container.querySelector<HTMLDialogElement>(".vx-project-details")!;
    // The description block sits above the versions, so only the versions below it are a placeholder.
    const description = drawer.querySelector<HTMLElement>(".vx-project-details__description")!;
    const versionSection = drawer.querySelector<HTMLElement>(".vx-project-details__section")!;
    expect(description.closest(".vx-project-details__description-block")!
      .compareDocumentPosition(versionSection) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const install = [...drawer.querySelectorAll<HTMLButtonElement>(".vx-dialog__footer button")]
      .find((button) => button.getAttribute("aria-label") === "安装最新兼容版到“合成测试世界”")!;
    expect(install.disabled).toBe(true);
    await act(async () => resolveDetails({ ...details, dependencies: [
      { projectId: "P7dR8mSH", kind: "required", name: "Fabric API" },
      { projectId: "anonymous-dependency", kind: "optional", name: null },
    ] }));
    expect(install.disabled).toBe(false);
    expect(drawer.querySelector(".vx-project-details__description")).toBe(description);
    // A named dependency shows its name only; a nameless one gets a stable generic name, never its id.
    const dependencies = [...drawer.querySelectorAll<HTMLElement>(".vx-resource-row")].filter((row) => row.querySelector(".vx-dependency-kind"));
    expect(dependencies.map((row) => [row.querySelector("strong")?.textContent, row.querySelector("small")?.textContent])).toEqual([
      ["Fabric API", undefined],
      ["未命名项目", undefined],
    ]);
    expect(drawer.textContent).not.toContain("P7dR8mSH");
  });

  it("offers Retry when the details cannot be read, and claims nothing about the versions", async () => {
    let failing = true;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "get_modrinth_project_details" && failing) throw { code: "discover.modrinthUnreachable", params: {} };
      return dispatch(name, args);
    });
    await render();
    await act(async () => [...container.querySelectorAll("button")].find((button) => button.textContent?.includes("查看详情"))!.click());
    const drawer = container.querySelector<HTMLDialogElement>(".vx-project-details")!;
    const notice = () => drawer.querySelector<HTMLElement>(".vx-project-details__error");
    expect(notice()).not.toBeNull();
    expect(drawer.querySelector(".vx-project-details__section")).toBeNull();

    failing = false;
    await act(async () => [...notice()!.querySelectorAll("button")].find((button) => button.textContent === "重试")!.click());
    expect(notice()).toBeNull();
    expect(drawer.querySelector(".vx-project-details__section")?.textContent).toContain("1.0");
  });

  it("switches source without losing the selected instance", async () => {
    await render();
    await chooseSource("CurseForge");
    expect(commandMock).toHaveBeenCalledWith("search_curseforge", { query: "", resourceType: "mod", gameVersion: "1.21.1", loader: undefined, offset: 0, limit: 20, sort: "downloads" });
    const target = combobox("安装到");
    expect(target?.textContent).toContain("合成测试世界");
  });

  it("does not reselect the current Aurora target", async () => {
    await render();
    const target = combobox("安装到");
    await act(async () => target.click());
    const popup = document.getElementById(target.getAttribute("aria-controls")!)!;
    await act(async () => popup.querySelector<HTMLElement>('[role="option"][aria-selected="true"]')!.click());
    expect(mockLauncher.selectInstance).not.toHaveBeenCalled();
  });

  it("names the target list by its visible heading and the source control by its group label", async () => {
    await render();
    const target = combobox("安装到");
    const labelId = target.getAttribute("aria-labelledby")!;
    expect(document.getElementById(labelId)?.textContent).toBe("安装到");
    // The popup listbox keeps the same name.
    await act(async () => target.click());
    const popup = document.getElementById(target.getAttribute("aria-controls")!);
    expect(popup?.getAttribute("role")).toBe("listbox");
    expect(popup?.getAttribute("aria-label")).toBe("安装到");
    await act(async () => target.click());
    const source = container.querySelector<HTMLElement>(".vx-discover-source")!;
    expect(source.closest("label")).toBeNull();
    expect(source.getAttribute("aria-label")).toBe("来源");
    expect(source.querySelectorAll("button")).toHaveLength(2);
  });

  it("installs the selected project into the selected instance", async () => {
    await render();
    const projectCard = container.querySelector('[data-project-id="sodium"]')!;
    expect(projectCard.querySelector('button[aria-label*="合成测试世界"]')).not.toBeNull();
    await act(async () => Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("安装"))!.click());
    expect(commandMock).toHaveBeenCalledWith("install_resource", { projectId: "sodium", versionId: "1.21.1", instanceId: "fixture-world", resourceType: "mod", taskId: "resource-task" });
    expect(container.textContent).toContain("资源已安装");
  });

  it("offers target selection without a selected version", async () => {
    mockLauncher.selectedVersionId = "";
    mockLauncher.selectedInstance = undefined;
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] .vx-project-card__install')!.click());
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
    expect(container.querySelector<HTMLDialogElement>(".vx-install-target")?.open).toBe(true);
  });

  it("routes modpacks through the shared create flow instead of resource install", async () => {
    project.project_type = "modpack";
    searchMock.mockResolvedValue(searchPage([project], 1));
    await render();
    await act(async () => Array.from(container.querySelectorAll("button")).find((button) => button.textContent === "整合包")!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] .vx-project-card__actions button:first-child')!.click());
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
    expect(container.querySelector("dialog")!.open).toBe(true);
  });

  it("shows an error instead of fabricated results when search fails", async () => {
    searchMock.mockRejectedValue(new Error("offline"));
    await render();
    expect(container.textContent).toContain("发生未预期错误");
    expect(container.textContent).not.toContain("没有找到相关资源");
  });

  it("searches without a version or loader when asked to show every version and loader", async () => {
    mockLauncher.selectedVersionId = fabricVersion;
    searchMock.mockResolvedValue(searchPage([]));
    await render(true, "en-US");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ gameVersion: "1.21.1", loader: "fabric" }));

    const showAll = [...container.querySelectorAll("button")].find(button => button.textContent === "Show every version and loader")!;
    await act(async () => showAll.click());
    expect(container.querySelector<HTMLInputElement>(".vx-discover-match input")!.checked).toBe(false);
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ gameVersion: undefined, loader: undefined }));
    expect(combobox("Game version").textContent).toBe("Any game version");
    expect(combobox("Loader").textContent).toBe("Any loader");
  });

  it.each(["rail", "results"])("clears matching and both filters from the %s", async area => {
    mockLauncher.selectedVersionId = fabricVersion;
    searchMock.mockResolvedValue(searchPage([]));
    await render(true, "en-US");
    await submitSearch("older");
    const rail = container.querySelector<HTMLElement>(".vx-discover-rail")!;
    expect(rail.querySelector("[data-mod-browse-all]")?.textContent).toBe("Browse all versions");
    expect(rail.textContent).not.toContain("Clear filters");
    const clear = [...container.querySelectorAll<HTMLButtonElement>(`.vx-discover-${area} button`)]
      .find(button => button.textContent === (area === "rail" ? "Browse all versions" : "Clear filters"))!;
    await act(async () => clear.click());
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({
      query: area === "results" ? "" : "older", gameVersion: undefined, loader: undefined,
    }));
    expect(rail.querySelector("[data-mod-browse-all]")).toBeNull();
    expect([...rail.querySelectorAll("button")].find(button => button.textContent === "Clear filters")?.disabled).toBe(true);
    expect(container.querySelector<HTMLInputElement>(".vx-discover-match input")!.checked).toBe(false);
    expect(combobox("Game version").textContent).toBe("Any game version");
    expect(combobox("Loader").textContent).toBe("Any loader");
  });

  it.each(["resourcepack", "shader"])("disables the loader for %s and restores the choice for mods", async type => {
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLInputElement>(".vx-discover-match input")!.click());
    await act(async () => combobox("Loader").click());
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="forge"]')!.click());
    expect(container.querySelector(".vx-discover-heading__chips")?.textContent).toContain("Loader: Forge");

    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-" + type)!.click());
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ resourceType: type, loader: undefined }));
    expect(combobox("Loader").disabled).toBe(true);
    expect(combobox("Loader").textContent).toBe("Any loader");
    expect(container.querySelector(".vx-discover-heading__chips")?.textContent).toBe("Version: 1.21.1");

    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-mod")!.click());
    expect(combobox("Loader").disabled).toBe(false);
    expect(combobox("Loader").textContent).toBe("Forge");
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ resourceType: "mod", loader: "forge" }));
  });

  it("shows how many results are visible, the source total, and the non-default filter chips", async () => {
    mockLauncher.selectedVersionId = fabricVersion;
    mockLauncher.selectedInstance!.loader = "fabric";
    searchMock.mockResolvedValue(searchPage([project, { ...project, project_id: "iris", title: "Iris" }], 57));
    await render(true, "en-US");
    const count = container.querySelector(".vx-discover-heading .vx-section-heading__count")!;
    expect(count.textContent).toBe("2 of 57");
    expect(container.querySelector(".vx-discover-heading__chips")).toBeNull();
    const match = container.querySelector<HTMLInputElement>(".vx-discover-match input")!;
    await act(async () => match.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const chips = container.querySelector(".vx-discover-heading__chips")!;
    expect(chips.textContent).toContain("Version: 1.21.1");
    expect(chips.textContent).toContain("Loader: Fabric");
    expect(chips.textContent).not.toContain("Type:");
    expect(chips.textContent).not.toContain("Sort:");
  });

  it("keeps the target compatibility mark separate from the two-version support preview", async () => {
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.21.1", loader: "fabric" } };
    searchMock.mockResolvedValue(searchPage([{ ...project, versions: ["1.21.1", "1.20.1", "1.19.4", "1.18.2"], loaders: ["fabric"] }]));
    await render(true, "en-US");
    const card = container.querySelector('[data-project-id="sodium"]')!;
    const badge = card.querySelector('.vx-project-card__compatibility')!;
    expect(badge.textContent).toContain("Fits 合成测试世界");
    expect(badge.getAttribute("data-compatible")).toBe("true");
    expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("ok");
    expect(badge.textContent).not.toContain("1.20.1");
    expect(card.querySelector(".vx-project-card__support-preview")?.textContent).toBe("1.21.1, 1.20.1…");
    expect(card.textContent).not.toContain("1.19.4");
    expect(card.querySelector(".vx-project-card__versions")).toBeNull();
    expect(card.querySelector(".lucide-arrow-down-to-line")).not.toBeNull();
    expect(card.querySelector(".vx-project-card__details .lucide-info")).not.toBeNull();
  });

  it("names the missing target version when a project has no compatible files", async () => {
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.21.1", loader: "fabric" } };
    searchMock.mockResolvedValue(searchPage([{ ...project, versions: ["1.20.1", "1.19.4"] }]));
    await render(true, "en-US");
    const badge = container.querySelector('[data-project-id="sodium"] .vx-project-card__compatibility')!;
    expect(badge.textContent).toContain("No file for 1.21.1");
    expect(badge.getAttribute("data-compatible")).toBe("false");
    expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("unknown");
  });

  it("browses both sources by game only for an OptiFine instance without a mod loader", async () => {
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.21.1", loader: "optifine" } };
    searchMock.mockResolvedValue(searchPage([{ ...project, versions: ["1.21.1"] }]));
    await render(true, "en-US");
    for (const source of ["modrinth", "curseforge"]) {
      if (source === "curseforge") await chooseSource("CurseForge");
      expect(searchMock).toHaveBeenLastCalledWith(`search_${source}`, expect.objectContaining({
        gameVersion: "1.21.1", loader: undefined,
        ...(source === "modrinth" ? { gameVersionOnly: true } : {}),
      }));
      expect(container.querySelector(".vx-discover-vanilla")?.textContent).toContain("No mod loader");
      expect(container.querySelector(".vx-project-card__compatibility")?.textContent).toBe("1.21.1 — Needs a mod loader");
    }
  });

  it("does not claim a fit on mods when the target is vanilla", async () => {
    // The default fixture world is vanilla 1.21.1, which the install dialog lists as incompatible for mods.
    searchMock.mockResolvedValue(searchPage([{ ...project, versions: ["1.21.1"] }]));
    await render(true, "en-US");
    const badge = container.querySelector('[data-project-id="sodium"] .vx-project-card__compatibility')!;
    expect(badge.textContent).toBe("1.21.1 — Needs a mod loader");
    expect(badge.getAttribute("data-compatible")).toBe("false");
    expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("warning");
    // The warning is one Notice above the results, not a line on every card.
    expect(container.querySelector(".vx-discover-vanilla")?.textContent).toContain("No mod loader");
  });

  it("offers the next page when every project of the first one was filtered out", async () => {
    searchMock.mockImplementation(async (_, args) => Number(args.offset) > 0
      ? searchPage([project], 40, 40)
      : searchPage([], 40, 20));
    await render(true, "en-US");
    await submitSearch("sodium");
    const more = () => Array.from(container.querySelectorAll<HTMLButtonElement>(".vx-discover-load-more button"))[0];
    expect(more()).toBeDefined();
    await act(async () => more().click());
    expect(container.querySelector(".vx-project-grid")?.textContent).toContain("Sodium");
  });

  it("explains an empty mod list on a vanilla instance and offers every mod instead", async () => {
    searchMock.mockResolvedValue(searchPage([]));
    await render(true, "en-US");
    const empty = container.querySelector(".vx-discover-results .vx-empty-state, .vx-discover-results [class*='empty']");
    expect(container.textContent).toContain("This instance has no mod loader");
    expect(container.textContent).not.toContain("No results");
    // One explanation: the heading notice steps aside while the empty state says it.
    expect(container.querySelector(".vx-discover-vanilla")).toBeNull();
    expect(empty).not.toBeNull();
    const browse = [...container.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === "Browse all mods")!;
    await act(async () => browse.click());
    const match = [...container.querySelectorAll("label")].find(label => label.textContent?.includes("Match this instance"));
    expect(match?.querySelector<HTMLInputElement>("input[type='checkbox']")?.checked).toBe(false);
  });

  it("says only what is shown when the source gives no total", async () => {
    searchMock.mockResolvedValue(searchPage([project]));
    await render(true, "en-US");
    const count = container.querySelector(".vx-discover-heading .vx-section-heading__count")!;
    expect(count.textContent).toBe("Showing 1");
    expect(count.textContent).not.toContain(" of ");
  });

  it("appends the next page, focuses the first new card, and then hides load more", async () => {
    const iris = { ...project, project_id: "iris", title: "Iris" };
    searchMock.mockResolvedValueOnce(searchPage([project], 2, 1)).mockResolvedValueOnce(searchPage([iris], 2, 2));
    await render(true, "en-US");
    const loadMore = [...container.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === "Show 20 more")!;
    expect(loadMore).toBeDefined();
    expect(loadMore.disabled).toBe(false);
    await act(async () => loadMore.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(container.querySelectorAll(".vx-project-card")).toHaveLength(2);
    const focused = document.activeElement as HTMLElement;
    expect(focused).toBe(container.querySelector('[data-project-id="iris"]'));
    const title = focused.querySelector("h3")!;
    expect(focused.getAttribute("aria-labelledby")).toBe(title.id);
    expect(title.textContent).toBe("Iris");
    expect(container.querySelector(".vx-discover-heading .vx-section-heading__count")?.textContent).toBe("2 of 2");
    expect(container.querySelector(".vx-discover-load-more button")).toBeNull();
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ offset: 1, limit: 20 }));
  });

  it("drops a repeated project from the next page and focuses the first card that was really added", async () => {
    const iris = { ...project, project_id: "iris", title: "Iris" };
    searchMock.mockResolvedValueOnce(searchPage([project], 3, 1)).mockResolvedValueOnce(searchPage([project, iris], 3, 2));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    const cards = [...container.querySelectorAll<HTMLElement>(".vx-project-card")];
    expect(cards.map(card => card.dataset.projectId)).toEqual(["sodium", "iris"]);
    expect(document.activeElement).toBe(cards[1]);
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ offset: 1, limit: 20 }));
  });

  it("hides load more at the 10000 result window", async () => {
    const iris = { ...project, project_id: "iris", title: "Iris" };
    searchMock.mockResolvedValueOnce(searchPage([project], 20_000, 9_984)).mockResolvedValueOnce(searchPage([iris], 20_000, 10_000));
    await render(true, "en-US");
    expect(container.querySelector(".vx-discover-heading .vx-section-heading__count")?.textContent).toBe("1 of 10,000");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ offset: 9_984, limit: 16 }));
    expect(container.querySelector(".vx-discover-load-more button")).toBeNull();
  });

  it("disables load more while its page is loading", async () => {
    let resolveMore!: (value: SearchPage) => void;
    searchMock.mockResolvedValueOnce(searchPage([project], 3))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveMore = resolve; }));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!.click());
    const pending = container.querySelector<HTMLButtonElement>(".vx-discover-load-more button")!;
    expect(pending.disabled).toBe(true);
    expect(pending.textContent).toBe("Loading…");
    await act(async () => resolveMore(searchPage([{ ...project, project_id: "iris" }], 3)));
  });

  it("changes sort, resets paging, and offers only the source's sort options", async () => {
    searchMock.mockResolvedValueOnce(searchPage([project], 8)).mockResolvedValueOnce(searchPage([{ ...project, project_id: "iris" }], 1));
    await render(true, "en-US");
    const sort = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Sort by"]')!;
    await act(async () => sort.click());
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.textContent);
    expect(options).toEqual(["Relevance", "Downloads", "Followers", "Newest", "Recently updated"]);
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="downloads"]')!.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ offset: 0, sort: "downloads" }));
    expect(container.querySelector('[data-project-id="iris"]')).not.toBeNull();
  });

  it("offers CurseForge only its own sort options", async () => {
    await render(true, "en-US");
    await chooseCurseForge();
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const sort = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Sort by"]')!;
    expect(sort.textContent).toContain("Downloads");
    await act(async () => sort.click());
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.textContent);
    expect(options).toEqual(["Downloads", "Recently updated", "Featured", "Popularity", "Name"]);
  });
});

describe("project version fitting", () => {
  function addInstance(
    id: string,
    name: string,
    versionId: string,
    gameVersion: string,
    loader: string | null,
    storedLoader: string = loader ?? "vanilla",
  ) {
    const base = mockLauncher.data.instances[0];
    mockLauncher.data.instances = [...mockLauncher.data.instances, { ...base, id, name, versionId, loader: storedLoader }];
    instanceContexts[id] = { versionId, context: { gameVersion, loader } };
  }

  function useVersionDetails(versions: ResourceProjectDetails["versions"]) {
    const dispatched = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_modrinth_project_details"
      ? { ...details, versions }
      : dispatched(name, args));
  }

  function versionRows(drawer: HTMLElement) {
    const sections = drawer.querySelectorAll<HTMLElement>(".vx-project-details__section");
    return [...sections[0].querySelectorAll<HTMLElement>(".vx-resource-row")];
  }

  async function flush() {
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  }

  async function openDrawer() {
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__actions button:last-child")!.click());
    await flush();
    return container.querySelector<HTMLDialogElement>(".vx-project-details")!;
  }

  it("offers another instance when the matched target has no releases", async () => {
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.21.1", loader: "fabric" } };
    useVersionDetails([]);
    resourcePlan = plan(false);
    const drawer = await openDrawer();
    const action = drawer.querySelector<HTMLButtonElement>('.vx-dialog__footer button[data-variant="primary"]')!;
    expect([action.textContent, action.getAttribute("aria-label")]).toEqual(["Choose another instance", "Choose another instance"]);
    await act(async () => action.click());
    expect(container.querySelector<HTMLDialogElement>(".vx-install-target")?.open).toBe(true);
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
  });

  it("offers nothing to install when every release is incompatible with the bound instance", async () => {
    mockLauncher.selectedInstance = undefined;
    mockLauncher.selectedVersionId = "";
    useVersionDetails([{ ...details.versions[0], compatible: false }]);
    await render(true, "en-US", { boundInstanceId: "fixture-world" });
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__details")!.click());
    const action = [...container.querySelectorAll<HTMLButtonElement>(".vx-project-details .vx-dialog__footer button")].at(-1)!;
    expect([action.textContent, action.disabled]).toEqual(["No compatible version", true]);
    expect(action.title).toContain("no resource version");
  });

  it("does not ask to switch instances when only a version is selected", async () => {
    mockLauncher.selectedInstance = undefined;
    useVersionDetails([{ ...details.versions[0], compatible: false }]);
    const drawer = await openDrawer();
    expect(drawer.querySelector('.vx-dialog__footer button[data-variant="primary"]')?.textContent).toBe("Install latest compatible");
  });

  it("filters versions by the resolved context of every local instance", async () => {
    addInstance("fabric-a", "Fabric Alpha", fabricVersion, "1.21.1", "fabric");
    addInstance("fabric-b", "Fabric Beta", fabricVersion, "1.21.1", "fabric");
    addInstance("fabric-c", "Fabric Gamma", fabricVersion, "1.21.1", "fabric");
    addInstance("fabric-d", "Fabric Delta", fabricVersion, "1.21.1", "fabric");
    addInstance("fabric-e", "Fabric Epsilon", fabricVersion, "1.21.1", "fabric");
    // The stored loader is stale; the resolved context must win.
    addInstance("fabric-f", "Fabric Zeta", fabricVersion, "1.21.1", "fabric", "");
    addInstance("quilt-world", "Quilt World", quiltVersion, "1.21.1", "quilt");
    addInstance("neo-world", "Neo World", neoforgeVersion, "1.21.1", "neoforge");
    addInstance("old-world", "Old World", forgeVersion, "1.20.1", "forge");
    const fitting = { ...details.versions[0], name: "Fitting version" };
    const single = { ...details.versions[0], id: "single", name: "Single version", loaders: ["quilt"] };
    const forge = { ...details.versions[0], id: "forge", name: "Forge version", gameVersions: ["1.20.1"], loaders: ["forge"] };
    const loose = { ...details.versions[0], id: "loose", name: "Loose version", gameVersions: ["1.19.4"] };
    useVersionDetails([fitting, single, forge, loose]);

    const drawer = await openDrawer();
    expect(versionRows(drawer)).toHaveLength(4);
    const toggle = drawer.querySelector<HTMLInputElement>('.vx-project-details__version-filter input')!;
    await act(async () => toggle.click());
    const names = versionRows(drawer).map(row => row.querySelector("strong")?.textContent);
    expect(names).toContain("Fitting version");
    expect(names).toContain("Single version");
    expect(names).toContain("Forge version");
    expect(names).not.toContain("Loose version");
    expect(commandMock).toHaveBeenCalledWith("get_resource_context", { versionId: fabricVersion, instanceId: "fabric-a" });
    expect(commandMock).toHaveBeenCalledWith("get_resource_context", { versionId: forgeVersion, instanceId: "old-world" });
  });

  it("hides versions that fit none of my instances when the toggle is on", async () => {
    addInstance("fabric-home", "Fabric Home", fabricVersion, "1.21.1", "fabric");
    const fitting = { ...details.versions[0], name: "Fitting version" };
    const loose = { ...details.versions[0], id: "loose", name: "Loose version", gameVersions: ["1.19.4"] };
    useVersionDetails([fitting, loose]);

    const drawer = await openDrawer();
    const toggle = drawer.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    expect(toggle.checked).toBe(false);
    expect(drawer.textContent).toContain("Only versions for my instances");
    expect(versionRows(drawer)).toHaveLength(2);

    await act(async () => toggle.click());

    expect(toggle.checked).toBe(true);
    expect(versionRows(drawer).map(row => row.textContent).some(text => text?.includes("Fitting version"))).toBe(true);
    expect(versionRows(drawer).map(row => row.textContent).some(text => text?.includes("Loose version"))).toBe(false);
    expect(drawer.textContent).not.toContain("No versions fit your instances.");
  });

  it("explains when the filter hides every version", async () => {
    const loose = { ...details.versions[0], name: "Loose version", gameVersions: ["1.18.2"] };
    useVersionDetails([loose]);
    const drawer = await openDrawer();
    const toggle = drawer.querySelector<HTMLInputElement>('input[type="checkbox"]')!;

    await act(async () => toggle.click());

    expect(versionRows(drawer)).toHaveLength(0);
    expect(drawer.textContent).toContain("No versions fit your instances.");
  });

  it("keeps the version install button working while the filter is on", async () => {
    addInstance("fabric-home", "Fabric Home", fabricVersion, "1.21.1", "fabric");
    const drawer = await openDrawer();
    const toggle = drawer.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    await act(async () => toggle.click());

    const row = versionRows(drawer)[0];
    const install = row.querySelector<HTMLButtonElement>("button")!;
    await act(async () => install.click());

    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.objectContaining({
      projectId: "sodium", instanceId: "fixture-world", resourceType: "mod",
    }));
  });

  it("resets the filter when the parent closes and reopens the drawer", async () => {
    addInstance("fabric-home", "Fabric Home", fabricVersion, "1.21.1", "fabric");
    mockLauncher.selectInstance = vi.fn((id?: string) => {
      const found = id ? mockLauncher.data.instances.find(instance => instance.id === id) : undefined;
      mockLauncher.selectedInstance = found;
      mockLauncher.selectedVersionId = found?.versionId ?? "";
    });
    const fitting = { ...details.versions[0], name: "Fitting version" };
    useVersionDetails([fitting]);
    resourcePlan = { ...plan(false), targets: [{
      kind: "instance", instanceId: "fabric-home", versionId: fabricVersion,
      name: "Fabric Home", gameVersion: "1.21.1", loader: "fabric", compatible: true,
    }] };

    const drawer = await openDrawer();
    const toggle = drawer.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    await act(async () => toggle.click());
    expect(toggle.checked).toBe(true);

    const install = versionRows(drawer)[0].querySelector<HTMLButtonElement>("button")!;
    await act(async () => install.click());
    await act(async () => dialogButton("Install into Fabric Home").click());
    await flush();

    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("fabric-home");
    expect(drawer.open).toBe(false);

    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__actions button:last-child")!.click());
    await flush();
    expect(drawer.open).toBe(true);
    const reopened = drawer.querySelector<HTMLInputElement>(".vx-project-details__version-filter input")!;
    expect(reopened.checked).toBe(false);
    expect(versionRows(drawer)).toHaveLength(1);
  });

  it("announces a new instance for the modpack details install action", async () => {
    const pack = { ...project, project_type: "modpack", title: "Example pack" };
    searchMock.mockResolvedValue(searchPage([pack], 1));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>("#discover-type-modpack")!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__actions button:last-child")!.click());
    const install = [...container.querySelectorAll<HTMLButtonElement>(".vx-project-details .vx-dialog__footer button")]
      .find(button => button.textContent === "Install latest compatible")!;
    expect(install.getAttribute("aria-label")).toContain("Create a new instance for Example pack");
    expect(install.getAttribute("aria-label")).not.toContain(mockLauncher.selectedInstance!.name);
    await act(async () => install.click());
    expect(container.querySelector(".vx-create-dialog[open]")).not.toBeNull();
  });

  it("shows no fit text and no filter for modpacks", async () => {
    addInstance("fabric-a", "Fabric Alpha", fabricVersion, "1.21.1", "fabric");
    const pack = { ...project, project_type: "modpack", title: "Example pack" };
    const packVersion = { ...details.versions[0], id: "pack-v1", name: "Pack version" };
    searchMock.mockResolvedValue(searchPage([pack], 1));
    const dispatched = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_modrinth_project_details"
      ? { ...details, project: pack, versions: [packVersion], dependencies: [] }
      : dispatched(name, args));

    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__actions button:last-child")!.click());
    await flush();
    const drawer = container.querySelector<HTMLDialogElement>(".vx-project-details")!;

    expect(versionRows(drawer)).toHaveLength(1);
    expect(drawer.querySelector(".vx-project-details__fits")).toBeNull();
    expect(drawer.querySelector(".vx-project-details__version-filter")).toBeNull();
    expect(drawer.textContent).not.toContain("Fits");
  });

  it("appends older versions at the end and keeps their fit text and install action", async () => {
    addInstance("fabric-home", "Fabric Home", fabricVersion, "1.21.1", "fabric");
    const first = { ...details.versions[0], id: "v1", name: "1.0" };
    const older = { ...details.versions[0], id: "v0", name: "0.9", versionNumber: "0.9" };
    const dispatched = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "get_modrinth_project_details") return { ...details, versions: [first], hasMoreVersions: true };
      if (name === "get_modrinth_project_versions") return { versions: [older], hasMore: false };
      return dispatched(name, args);
    });

    const drawer = await openDrawer();
    expect(versionRows(drawer)).toHaveLength(1);
    const more = drawer.querySelector<HTMLButtonElement>(".vx-project-details__more button")!;
    expect(more.textContent).toBe("Load more versions");
    await act(async () => more.click());
    await flush();

    expect(versionRows(drawer)).toHaveLength(2);
    expect(versionRows(drawer)[1].textContent).toContain("0.9");
    expect(commandMock).toHaveBeenCalledWith("get_modrinth_project_versions", {
      projectId: "sodium", versionId: "1.21.1", instanceId: "fixture-world", resourceType: "mod", offset: 1,
    });
    expect(drawer.querySelector(".vx-project-details__more button")).toBeNull();
    const install = versionRows(drawer)[1].querySelector<HTMLButtonElement>("button")!;
    expect(install.disabled).toBe(false);
    await act(async () => install.click());
    await flush();
    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.objectContaining({
      projectId: "sodium", resourceVersionId: "v0",
    }));
  });
});


describe("resource target installation", () => {
  it.each([
    ["en-US", "resource-download", "Downloading content", "5 / 8 files"],
    ["en-US", "loader-libraries", "Verifying loader libraries", "5 / 8 files"],
    ["zh-CN", "resource-download", "下载资源", "5 / 8 个文件"],
    ["zh-CN", "loader-libraries", "校验加载器依赖", "5 / 8 个文件"],
  ])("localizes %s creation progress from %s and preserves actual counts", async (language, stage, label, count) => {
    resourcePlan = plan(false);
    mockLauncher.resourceProgress = { taskId: "resource-task", operation: stage.startsWith("resource-") ? "resource" : "install", stage,
      completed: 5, total: 8, bytesCompleted: 0, bytesTotal: 0, message: "后端中文诊断，不应直接显示", versionId: fabricVersion };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "create_instance_for_resource" ? await new Promise(() => {}) : dispatch(name, args));
    await render(true, language);
    const install = container.querySelector<HTMLButtonElement>(`[data-project-id="sodium"] button[aria-label^="${language === "en-US" ? "Install into" : "安装到"}"]`)!;
    await act(async () => install.click());
    await act(async () => dialogButton(language === "en-US" ? "Create and install" : "创建并安装").click());
    await act(async () => { await new Promise(resolve => setTimeout(resolve, MOTION.delay.loadingMs + 10)); });
    const status = container.querySelector('.vx-install-target .vx-loading-status:not(.sr-only)')?.textContent;
    expect(status).toContain(label);
    expect(status).toContain(count);
    expect(status).not.toContain("后端中文诊断");
    expect(status).not.toContain("Unknown stage");
  });

  it.each([
    ["resource-preflight", "Checking required dependencies"],
    ["future-resource-stage", "Creating the instance and installing the resource…"],
  ])("uses localized zero-total progress for %s without leaking diagnostic messages", async (stage, label) => {
    resourcePlan = plan(false);
    mockLauncher.resourceProgress = { taskId: "resource-task", operation: "resource", stage, completed: 0, total: 0, bytesCompleted: 0, bytesTotal: 0,
      message: "检查资源及必需前置", versionId: fabricVersion };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "create_instance_for_resource" ? await new Promise(() => {}) : dispatch(name, args));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label^="Install into"]')!.click());
    await act(async () => dialogButton("Create and install").click());
    await act(async () => { await new Promise(resolve => setTimeout(resolve, MOTION.delay.loadingMs + 10)); });
    const status = container.querySelector('.vx-install-target .vx-loading-status:not(.sr-only)')?.textContent;
    expect(status).toContain(label);
    expect(status).not.toContain("检查资源及必需前置");
    expect(status).not.toContain("0 / 0");
    expect(status).not.toContain("Unknown stage");
  });

  it.each([
    { completed: 12, expected: "8 / 8 files" },
    { completed: -3, expected: "0 / 8 files" },
    { completed: Number.NaN, expected: "0 / 8 files" },
  ])("clamps invalid creation progress $completed to $expected", async ({ completed, expected }) => {
    resourcePlan = plan(false);
    mockLauncher.resourceProgress = { taskId: "resource-task", operation: "resource", stage: "resource-download", completed, total: 8,
      bytesCompleted: 0, bytesTotal: 0, message: "资源下载诊断", versionId: fabricVersion };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "create_instance_for_resource" ? await new Promise(() => {}) : dispatch(name, args));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label^="Install into"]')!.click());
    await act(async () => dialogButton("Create and install").click());
    await act(async () => { await new Promise(resolve => setTimeout(resolve, MOTION.delay.loadingMs + 10)); });
    const status = container.querySelector('.vx-install-target .vx-loading-status:not(.sr-only)')?.textContent;
    expect(status).toContain(expected);
    expect(status).not.toMatch(/NaN|资源下载诊断/);
  });

  it("offers a prefilled Fabric instance instead of attempting installation into vanilla", async () => {
    resourcePlan = plan(false);
    await render(); await installCard();
    expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", { source: "modrinth", projectId: "sodium", resourceType: "mod" });
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog?.open).toBe(true);
    expect(dialog?.textContent).toContain("新建实例");
    expect(dialog?.querySelector('[aria-label="加载器"] [aria-pressed="true"]')?.textContent).toBe("Fabric");
    expect(dialog?.querySelector('[aria-label="游戏版本"]')?.textContent).toContain("1.21.1");
    expect(dialog?.querySelector<HTMLInputElement>('input[name="resource-instance-name"]')?.value).toBe("Sodium");
  });
  it("creates and installs with the selected supported pair, then selects the new instance", async () => {
    resourcePlan = plan(false);
    await render(); await installCard();
    await act(async () => dialogButton("创建并安装")?.click());
    expect(commandMock).toHaveBeenCalledWith("create_instance_for_resource", { source: "modrinth", projectId: "sodium", resourceType: "mod", loader: "fabric", gameVersion: "1.21.1", loaderVersion: "0.16.9", name: "Sodium", taskId: "resource-task" });
    expect(mockLauncher.reload).toHaveBeenCalled();
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("new");
    expect(vi.mocked(mockLauncher.reload)).toHaveBeenCalledBefore(vi.mocked(mockLauncher.selectInstance));
    expect(container.textContent).toContain("资源已安装到新实例");
  });
  it("offers a compatible existing Fabric instance with disabled reasons folded away", async () => {
    resourcePlan = plan(false);
    resourcePlan.targets.push({ ...resourcePlan.targets[0], instanceId: "fabric", versionId: fabricVersion, name: "Fabric 世界", loader: "fabric", compatible: true, reason: undefined });
    await render(); await installCard();
    expect(container.querySelector('.vx-install-target [role="radio"][aria-checked="true"]')?.textContent).toContain("Fabric 世界");
    expect(container.querySelector('.vx-install-target details')?.textContent).toContain("原版，无法加载模组");
    await act(async () => dialogButton("安装到 Fabric 世界")?.click());
    expect(commandMock).toHaveBeenCalledWith("install_resource", { projectId: "sodium", versionId: fabricVersion, instanceId: "fabric", resourceType: "mod", taskId: "resource-task" });
  });
  it("keeps compatible selected targets as one-click installation", async () => {
    await render(); await installCard();
    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.objectContaining({ instanceId: "fixture-world" }));
    expect(container.querySelector<HTMLDialogElement>('.vx-install-target')?.open).not.toBe(true);
  });
  it("puts New instance inside the target radiogroup and marks the selected row with a lattice frame", async () => {
    resourcePlan = plan(false);
    resourcePlan.targets.push(
      { ...resourcePlan.targets[0], instanceId: "fabric", versionId: fabricVersion, name: "Fabric 世界", loader: "fabric", compatible: true, reason: undefined },
      { ...resourcePlan.targets[0], instanceId: "fabric-two", versionId: fabricVersion, name: "Fabric 二号", loader: "fabric", compatible: true, reason: undefined },
    );
    await render(); await installCard();
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    const radios = [...dialog.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(radios).toHaveLength(3);
    expect(radios[2].textContent).toContain("新建实例");
    expect(radios[0].getAttribute("aria-checked")).toBe("true");
    expect(radios[0].querySelector(".vx-lattice-frame")?.getAttribute("data-selected")).toBe("true");
    expect(radios[2].querySelector(".vx-lattice-frame")?.getAttribute("data-selected")).toBe("false");
    expect(dialog.querySelector('input[name="resource-instance-name"]')).toBeNull();

    await act(async () => radios[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true })));
    expect(radios[2].getAttribute("aria-checked")).toBe("true");
    expect(radios[2].querySelector(".vx-lattice-frame")?.getAttribute("data-selected")).toBe("true");
    expect(dialog.querySelector<HTMLInputElement>('input[name="resource-instance-name"]')?.value).toBe("Sodium");
    expect([...dialog.querySelectorAll<HTMLButtonElement>(".vx-dialog__footer button")].map(button => button.textContent)).toContain("创建并安装");
  });
  it("gives New instance the same version-then-loader meta as the instance rows and follows the chosen loader", async () => {
    resourcePlan = plan(false);
    resourcePlan.targets.push({ ...resourcePlan.targets[0], instanceId: "fabric", versionId: fabricVersion, name: "Fabric 世界", loader: "fabric", compatible: true, reason: undefined });
    await render(); await installCard();
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    const radios = [...dialog.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    const meta = (radio: Element) => [...radio.querySelectorAll(".vx-install-target__meta > span")].map(span => span.textContent);
    expect(meta(radios[0])).toEqual(["1.21.1", "Fabric"]);
    expect(meta(radios[1])).toEqual(["1.21.1", "Fabric"]);
    // A neutral check (not an accent border or fill) sits in every option; CSS shows the checked one.
    expect(radios.every(radio => radio.querySelector("svg.vx-install-target__check"))).toBe(true);
    expect(dialog.querySelector(".vx-install-target details > summary svg.lucide-chevron-right")).not.toBeNull();

    await act(async () => radios[1].click());
    const neoforge = [...dialog.querySelectorAll<HTMLButtonElement>(".vx-install-target__create button")].find(button => button.textContent === "NeoForge")!;
    await act(async () => neoforge.click());
    expect(meta(radios[1])).toEqual(["1.21.1", "NeoForge"]);
  });
  it("heads the details drawer with its icon, author and downloads, and caps each version row at three game versions", async () => {
    const sixVersions = { ...details.versions[0], gameVersions: ["1.21.1", "1.21", "1.20.6", "1.20.4", "1.20.1", "1.19.4"] };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_modrinth_project_details"
      ? { ...details, versions: [sixVersions] } : dispatch(name, args));
    searchMock.mockResolvedValue(searchPage([{ ...project, icon_url: "https://cdn.example/sodium.png" }], 1));
    await render(true, "en-US");
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__actions button:last-child")!.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const drawer = container.querySelector<HTMLDialogElement>(".vx-project-details")!;
    const art = drawer.querySelector<HTMLElement>(".vx-project-details__art")!;
    expect(art.querySelector("svg.lucide-package")).not.toBeNull();
    // The glyph stays while the icon loads and is marked for hiding once it has loaded.
    expect(art.hasAttribute("data-loaded")).toBe(false);
    await act(async () => art.querySelector("img")!.dispatchEvent(new Event("load")));
    expect(art.dataset.loaded).toBe("true");
    expect(drawer.querySelector(".vx-project-details__author")?.textContent).toBe("Author");
    expect(drawer.querySelector(".vx-project-details__downloads")?.textContent).toContain("1.2K");
    const row = drawer.querySelector(".vx-resource-row")!;
    const gameVersions = row.querySelector(".vx-project-details__game-versions")!;
    expect(gameVersions.textContent).toBe("1.21.1, 1.21, 1.20.6 +3");
    expect(gameVersions.getAttribute("title")).toBe("1.21.1, 1.21, 1.20.6, 1.20.4, 1.20.1, 1.19.4");
    // Game versions and loader names share one meta line; loaders use their product names.
    expect(gameVersions.parentElement?.classList.contains("vx-project-details__version-meta")).toBe(true);
    expect(row.querySelector(".vx-project-details__loaders")?.textContent).toBe("Fabric");
    const action = drawer.querySelector<HTMLButtonElement>('.vx-dialog__footer button[data-variant="primary"]')!;
    expect(action.textContent).toBe("Install latest compatible");
    // The accessible name starts with the visible label (WCAG 2.5.3) and still names the target.
    expect(action.getAttribute("aria-label")).toBe("Install the latest compatible version in 合成测试世界");
  });
  it("explains a manual-only CurseForge file instead of installing it into the selected compatible instance", async () => {
    resourcePlan = { ...plan(), manualOnly: true, manualDownload };
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_curseforge_project_details"
      ? { ...details, versions: [{ ...details.versions[0], id: "8675309", name: "Sodium 0.6.0" }] } : dispatch(name, args));
    await render();
    await chooseCurseForge();
    await act(async () => [...container.querySelectorAll("button")].find(button => button.textContent?.includes("查看详情"))!.click());
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-details .vx-resource-row button")!.click());
    expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", { source: "curseforge", projectId: "sodium", resourceType: "mod", fileId: 8675309 });
    const called = commandMock.mock.calls.map(([name]) => name);
    expect(called).not.toContain("reserve_resource_task");
    expect(called).not.toContain("install_curseforge_resource");
    expect(called).not.toContain("list_loader_versions");
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog.open).toBe(true);
    const note = dialog.querySelector('[role="note"]')!;
    expect(note.textContent).toContain("需要手动下载");
    expect(note.textContent).toContain("作者不允许其他应用下载此文件。");
    expect(note.textContent).toContain("文件：Sodium 0.6.0（sodium-fabric-0.6.0.jar）");
    expect(note.textContent).toContain("然后放入“合成测试世界”的 mods 文件夹。");
    // Only the manual section: no target picker, creation form or install action.
    expect(dialog.querySelector('[role="radiogroup"]')).toBeNull();
    expect(dialog.querySelector('input[name="resource-instance-name"]')).toBeNull();
    expect(dialogButton("新建实例")).toBeUndefined();
    expect(dialogButton("安装到 合成测试世界")).toBeUndefined();
    const open = dialogButton("在 CurseForge 打开文件页面");
    // Enter right after opening must not run a body action: the dialog starts
    // on its heading, then Tab reaches the close button and the manual link.
    expect(document.activeElement).toBe(dialog.querySelector(".vx-dialog__header h2"));
    await act(async () => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(dialog.querySelector("[data-dialog-close]"));
    await act(async () => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(open);
    await act(async () => open.click());
    expect(openUrl).toHaveBeenCalledWith(manualDownload.url);
  });
  it("shows the manual section when a CurseForge install without a chosen file finds one to download by hand", async () => {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_curseforge_resource") throw { code: "resource.manualDownload", params: { fileId: "8675309" } };
      if (name === "resolve_resource_targets") return { ...plan(), manualOnly: true, manualDownload: { ...manualDownload, reason: "noDownloadUrl" } };
      return dispatch(name, args);
    });
    await render();
    await chooseCurseForge();
    await installCard();
    expect(commandMock).toHaveBeenCalledWith("resolve_resource_targets", { source: "curseforge", projectId: "sodium", resourceType: "mod", fileId: 8675309 });
    expect(commandMock.mock.calls.filter(([name]) => name === "install_curseforge_resource")).toHaveLength(1);
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog.open).toBe(true);
    expect(dialog.querySelector('[role="note"]')?.textContent).toContain("CurseForge 未向其他应用提供此文件的下载。");
    expect(dialogButton("在 CurseForge 打开文件页面")).toBeDefined();
    expect(container.textContent).not.toContain("发生未预期错误");
  });
  it.each([
    { type: "resourcepack", folder: "resourcepacks", reason: "untrustedUrl", text: "CurseForge 给出的此文件下载地址不在其官方下载服务器上，启动器不会使用。", shader: false },
    { type: "shader", folder: "shaderpacks", reason: "noDownloadUrl", text: "CurseForge 未向其他应用提供此文件的下载。", shader: true },
  ] as const)("names the $folder folder and the $reason reason without a single target", async ({ type, folder, reason, text, shader }) => {
    // No compatible target, a creation suggestion and an unsupported reason:
    // none of them may show next to the manual note.
    resourcePlan = { ...plan(false), unsupportedReason: "noVersions", manualOnly: true,
      manualDownload: { ...manualDownload, reason, displayName: "", fileName: "fixture-pack.zip" } };
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>(`#discover-type-${type}`)!.click());
    await installCard();
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog.open).toBe(true);
    const note = dialog.querySelector('[role="note"]')!.textContent;
    expect(note).toContain(text);
    expect(note).toContain("文件：fixture-pack.zip");
    expect(note).toContain(`再将它放入目标实例的 ${folder} 文件夹。`);
    expect(dialog.textContent).not.toContain("mods 文件夹");
    expect(dialog.textContent).not.toContain("该实例");
    expect(dialog.textContent).not.toContain("此 CurseForge 文件需要额外前置资源");
    expect(dialog.querySelector('input[name="resource-instance-name"]')).toBeNull();
    expect(dialogButton("新建实例")).toBeUndefined();
    expect(dialogButton("创建并安装")).toBeUndefined();
    expect(commandMock.mock.calls.map(([name]) => name)).not.toContain("list_loader_versions");
    expect(dialog.textContent?.includes("光影需要兼容的渲染加载器")).toBe(shader);
    expect(document.activeElement).toBe(dialog.querySelector(".vx-dialog__header h2"));
    await act(async () => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(dialog.querySelector("[data-dialog-close]"));
    await act(async () => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
    expect(document.activeElement).toBe(dialogButton("在 CurseForge 打开文件页面"));
  });
  it("still installs into a compatible selected target when only the Mojang manifest is unavailable", async () => {
    resourcePlan = { ...plan(), suggestion: null, manifestUnavailable: true };
    await render(); await installCard();
    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.objectContaining({ instanceId: "fixture-world" }));
    expect(commandMock).not.toHaveBeenCalledWith("create_instance_for_resource", expect.anything());
    expect(container.querySelector<HTMLDialogElement>('.vx-install-target')?.open).not.toBe(true);
  });
  it.each([
    { reason: "noReleaseVersions" as const, manifestUnavailable: false, text: "该项目没有可安装的正式版游戏版本。" },
    { reason: "manifestUnavailable" as const, manifestUnavailable: true, text: "暂时无法获取游戏版本清单，无法建议新实例。" },
    { reason: undefined, manifestUnavailable: false, text: "该项目没有可安装的正式版游戏版本。" },
  ])("explains an empty target plan and offers the project page ($reason)", async ({ reason, manifestUnavailable, text }) => {
    resourcePlan = { ...plan(false), targets: [], suggestion: null, unsupportedReason: reason, manifestUnavailable };
    await render(); await installCard();
    const dialog = container.querySelector<HTMLDialogElement>('.vx-install-target')!;
    expect(dialog.open).toBe(true);
    expect(dialog.textContent).toContain(text);
    expect(dialogButton("创建并安装")).toBeUndefined();
    const external = dialogButton("打开项目页面");
    expect(external).toBeDefined();
    await act(async () => external.click());
    expect(openUrl).toHaveBeenCalledWith("https://modrinth.com/mod/sodium");
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
  });
  it("retains a created instance after resource failure and offers an error toast retry even when run swallows errors", async () => {
    resourcePlan = plan(false);
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "create_instance_for_resource") throw { code: "resource.installAfterCreate", params: { instanceId: "new", instanceName: "Sodium", versionId: fabricVersion } };
      return dispatch(name, args);
    });
    mockLauncher.run = vi.fn(async (_key, action) => { try { return await action(); } catch { return undefined; } });
    await render(); await installCard();
    await act(async () => dialogButton("创建并安装")?.click());
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("new");
    const toast = container.querySelector('.vx-toast[role="alert"]')!;
    expect(toast?.textContent).toContain("实例已创建");
    const retry = [...toast.querySelectorAll('button')].find(button => button.textContent === "重试")!;
    await act(async () => retry.click());
    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.objectContaining({ instanceId: "new", versionId: fabricVersion }));
  });
  it("shows unsupported datapacks with an external page and no create action", async () => {
    resourcePlan = { ...plan(false), unsupportedReason: "datapack" };
    await render(); await installCard();
    expect(container.querySelector('.vx-install-target')?.textContent).toContain("“探索”暂不支持直接安装数据包。请在实例的“世界”页为目标世界导入数据包。");
    expect(dialogButton("创建并安装")).toBeUndefined();
    expect(dialogButton("打开项目页面")).toBeDefined();
    await act(async () => dialogButton("打开项目页面").click());
    expect(openUrl).toHaveBeenCalledWith("https://modrinth.com/datapack/sodium");
  });
  it("reports a partial creation failure with Retry after navigating away from Discover", async () => {
    resourcePlan = plan(false);
    let reject!: (cause: unknown) => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "create_instance_for_resource" ? await new Promise((_resolve, rejectPromise) => { reject = rejectPromise; }) : dispatch(name, args));
    await render(); await installCard();
    await act(async () => dialogButton("创建并安装")?.click());
    await render(false);
    await act(async () => reject({ code: "resource.installAfterCreate", params: { instanceId: "new", instanceName: "Sodium", versionId: fabricVersion } }));
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("new");
    expect(document.querySelector('.vx-toast[role="alert"]')?.textContent).toContain("重试");
  });
  it("opens modpack creation without a selected version", async () => {
    mockLauncher.selectedVersionId = ""; mockLauncher.selectedInstance = undefined; mockLauncher.data.instances = [];
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-modpack')!.click());
    await installCard();
    expect(container.querySelector<HTMLDialogElement>('.vx-create-instance')?.open ?? [...container.querySelectorAll('dialog')].some(dialog => dialog.open)).toBe(true);
    expect(commandMock).not.toHaveBeenCalledWith("resolve_resource_targets", expect.anything());
  });
  it("uses resolved game version and loader for searches instead of the selected profile id", async () => {
    mockLauncher.selectedVersionId = fabricVersion; mockLauncher.selectedInstance!.loader = "fabric";
    await render();
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ query: "", gameVersion: "1.21.1", loader: "fabric" }));
  });
  it("invalidates pending target plans when the resource type changes", async () => {
    let finish!: (value: ReturnType<typeof plan>) => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "resolve_resource_targets" ? await new Promise(resolve => { finish = resolve; }) : dispatch(name, args));
    await render(); await installCard();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-resourcepack')!.click());
    await act(async () => finish(plan(false)));
    expect(container.querySelector<HTMLDialogElement>('.vx-install-target')?.open).not.toBe(true);
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
  });
  it("cancels its queued creation without cancelling another installation of the same project", async () => {
    resourcePlan = plan(false);
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_resource_task") return "owned-next-install";
      if (name === "create_instance_for_resource") return await new Promise(() => {});
      if (name === "list_download_tasks") return { revision: 2, tasks: [
        { id: "other-current-install", kind: "resource", target: "sodium", status: "paused" },
        { id: "owned-next-install", kind: "resource", target: "sodium", status: "queued" },
      ] };
      return dispatch(name, args);
    });
    await render(); await installCard();
    await act(async () => dialogButton("创建并安装")?.click());
    const cancel = dialogButton("取消安装")!;
    expect(cancel.dataset.variant).toBe("ghost");
    expect(cancel.dataset.tone).toBe("default");
    await act(async () => cancel.click());
    expect(commandMock.mock.calls.filter(([name]) => name === "cancel_download_task")).toEqual([
      ["cancel_download_task", { taskId: "owned-next-install" }],
    ]);
    expect(commandMock).not.toHaveBeenCalledWith("list_download_tasks", expect.anything());
    expect(commandMock).toHaveBeenCalledWith("create_instance_for_resource", expect.objectContaining({ taskId: "owned-next-install" }));
  });
  it("cancels a pending reservation before dispatching the existing-target installation", async () => {
    resourcePlan = plan(false);
    resourcePlan.targets.push({ ...resourcePlan.targets[0], instanceId: "fabric", versionId: fabricVersion,
      name: "Fabric 世界", loader: "fabric", compatible: true, reason: undefined });
    const dispatch = commandMock.getMockImplementation()!;
    let release!: (id: string) => void;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "reserve_resource_task") return await new Promise<string>(resolve => { release = resolve; });
      if (name === "install_resource") return await new Promise(() => {});
      if (name === "list_download_tasks") return { revision: 1, tasks: [
        { id: "other-active-install", kind: "resource", target: "sodium", status: "running" },
      ] };
      return dispatch(name, args);
    });
    await render(); await installCard();
    await act(async () => dialogButton("安装到 Fabric 世界")?.click());
    await act(async () => dialogButton("取消安装")?.click());
    expect(commandMock.mock.calls.some(([name]) => name === "install_resource" || name === "cancel_download_task")).toBe(false);
    await act(async () => release("cancel-before-dispatch"));
    expect(commandMock.mock.calls.filter(([name]) => name === "cancel_download_task")).toEqual([
      ["cancel_download_task", { taskId: "cancel-before-dispatch" }],
    ]);
    expect(commandMock).not.toHaveBeenCalledWith("install_resource", expect.anything());
  });
  it("loads details without requiring an installed target", async () => {
    mockLauncher.selectedVersionId = ""; mockLauncher.selectedInstance = undefined;
    await render();
    await act(async () => [...container.querySelectorAll('button')].find(button => button.textContent === "查看详情")!.click());
    expect(commandMock).toHaveBeenCalledWith("get_modrinth_project_details", expect.objectContaining({ versionId: undefined }));
  });
  it("keeps a compatibility race from reopening a chooser for a superseded resource type", async () => {
    let reject!: (cause: unknown) => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "install_resource" ? await new Promise((_resolve, rejectPromise) => { reject = rejectPromise; }) : dispatch(name, args));
    await render(); await installCard();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-resourcepack')!.click());
    await act(async () => reject({ code: "resource.noCompatibleVersion" }));
    expect(commandMock.mock.calls.filter(([name]) => name === "resolve_resource_targets")).toHaveLength(1);
    expect(container.querySelector<HTMLDialogElement>('.vx-install-target')?.open).not.toBe(true);
  });
  it("resolves a retained instance before Retry when an older backend omits its profile id", async () => {
    resourcePlan = plan(false);
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "create_instance_for_resource") throw { code: "resource.installAfterCreate", params: { instanceId: "new" } };
      return dispatch(name, args);
    });
    await render(); await installCard();
    await act(async () => dialogButton("创建并安装")?.click());
    resourcePlan.targets.push({ ...resourcePlan.targets[0], instanceId: "new", versionId: fabricVersion, name: "Sodium", loader: "fabric", compatible: true, reason: undefined });
    await act(async () => [...container.querySelectorAll<HTMLButtonElement>('.vx-toast button')].find(button => button.textContent === "重试")!.click());
    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.objectContaining({ instanceId: "new", versionId: fabricVersion }));
  });
  it("ignores a failed fallback plan after its resource context was superseded", async () => {
    let rejectPlan!: (cause: unknown) => void;
    let plans = 0;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_resource") throw { code: "resource.loaderRequired" };
      if (name === "resolve_resource_targets" && ++plans > 1) return await new Promise((_resolve, rejectPromise) => { rejectPlan = rejectPromise; });
      return dispatch(name, args);
    });
    await render(); await installCard();
    await act(async () => container.querySelector<HTMLButtonElement>('#discover-type-resourcepack')!.click());
    await act(async () => rejectPlan(new Error("late metadata failure")));
    expect(container.querySelector<HTMLDialogElement>('.vx-install-target')?.open).not.toBe(true);
  });
  it("gives CurseForge a clear loader error and create entry without calling Modrinth planning", async () => {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_curseforge_resource") throw { code: "resource.loaderRequired", params: { versionId: "1.21.1" } };
      return dispatch(name, args);
    });
    await render();
    await chooseCurseForge();
    await installCard();
    expect(commandMock).not.toHaveBeenCalledWith("resolve_resource_targets", expect.anything());
    expect(container.querySelector('.vx-install-target')?.textContent).toContain("需要模组加载器");
    expect(dialogButton("新建实例")).toBeDefined();
  });

  it.each(["modrinth", "curseforge"] as const)("shows the dependency summary notice for %s installs when required dependencies were resolved", async (source) => {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_resource" || name === "install_curseforge_resource") {
        return { name: "Sodium", fileName: "sodium.jar", path: "fixture/sodium.jar", dependencyCount: 2, changedCount: 3 };
      }
      return dispatch(name, args);
    });
    await render(true, "en-US");
    if (source === "curseforge") await chooseCurseForge();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label^="Install into"]')!.click());
    const toast = container.querySelector('.vx-toast[role="status"]')?.textContent ?? "";
    expect(toast).toContain("2 required dependencies verified");
    expect(toast).toContain("3 added or updated");
  });

  it("shows the already-installed notice and dependency notice on new-instance creation", async () => {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_curseforge_resource") {
        return { name: "Sodium", fileName: "sodium.jar", path: "fixture/sodium.jar", alreadyInstalled: true };
      }
      return dispatch(name, args);
    });
    await render(true, "en-US");
    await chooseCurseForge();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label^="Install into"]')!.click());
    expect(container.querySelector('.vx-toast[role="status"]')?.textContent).toContain("already at the selected version");

    resourcePlan = plan(false);
    commandMock.mockImplementation(async (name, args) => {
      if (name === "create_instance_for_resource") {
        return {
          instance: { ...mockLauncher.data.instances[0], id: "new", versionId: fabricVersion, name: "Sodium" },
          install: { name: "Sodium", fileName: "sodium.jar", path: "fixture/sodium.jar", dependencyCount: 1, changedCount: 2 },
        };
      }
      return dispatch(name, args);
    });
    await chooseSource("Modrinth");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label^="Install into"]')!.click());
    await act(async () => dialogButton("Create and install").click());
    const createdToast = container.querySelector('.vx-toast[role="status"]')?.textContent ?? "";
    expect(createdToast).toContain("1 required dependency verified");
    expect(createdToast).toContain("2 added or updated");
  });

  it("interpolates backend error params for CurseForge dependency refusals in Discover feedback toasts", async () => {
    const cases = [
      {
        error: {
          code: "resource.dependencyManualDownload",
          params: {
            name: "Restricted Dep",
            file: "restricted-1.0.zip",
            url: "https://www.curseforge.com/minecraft/texture-packs/restricted",
            folder: "resourcepacks",
          },
        },
        expected: ["Restricted Dep", "restricted-1.0.zip", "https://www.curseforge.com/minecraft/texture-packs/restricted", "resourcepacks"],
      },
      {
        error: {
          code: "resource.dependencyInstallFirst",
          params: { name: "Entity Model Features", folder: "mods" },
        },
        expected: ["Entity Model Features"],
      },
      {
        error: {
          code: "resource.dependencyIncompatible",
          params: { project: "OptiFine (optifine.jar)" },
        },
        expected: ["OptiFine (optifine.jar)"],
      },
      {
        error: {
          code: "resource.dependencyUnavailable",
          params: { name: "Forge Only Library" },
        },
        expected: ["Forge Only Library"],
      },
    ];
    for (const item of cases) {
      const dispatch = commandMock.getMockImplementation()!;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "install_curseforge_resource") throw item.error;
        return dispatch(name, args);
      });
      await render(true, "en-US");
      await chooseCurseForge();
      await act(async () => container.querySelector<HTMLButtonElement>('[data-project-id="sodium"] button[aria-label^="Install into"]')!.click());
      const toast = container.querySelector('.vx-toast[role="alert"]')?.textContent ?? "";
      for (const fragment of item.expected) expect(toast).toContain(fragment);
      expect(toast).not.toMatch(/\{\{.+?\}\}/);
    }
  });
});

describe("Discover page states", () => {
  it("shows no solid primary action in the results view", async () => {
    await render();
    const results = container.querySelector(".vx-discover-results")!;
    expect(results.querySelectorAll(".vx-button--primary")).toHaveLength(0);
    expect(results.querySelector(".vx-project-card__install")?.getAttribute("data-variant")).toBe("secondary");
    expect(results.querySelector(".vx-project-card__details")?.getAttribute("data-variant")).toBe("ghost");
  });

  it("disables CurseForge without a key, explains why, and opens settings", async () => {
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_service_status"
      ? { curseforgeConfigured: false, microsoftConfigured: false }
      : dispatch(name, args));
    const onOpenSettings = vi.fn();
    await render(true, "zh-CN", { onOpenSettings });
    const curseforge = [...container.querySelectorAll<HTMLButtonElement>(".vx-discover-source button")]
      .find(button => button.textContent === "CurseForge")!;
    expect(curseforge.disabled).toBe(true);
    expect(container.querySelector(".vx-discover-source-hint")?.textContent)
      .toContain("在设置中添加 CurseForge API 密钥后即可搜索 CurseForge。");
    const open = [...container.querySelectorAll<HTMLButtonElement>(".vx-discover-source-hint button")]
      .find(button => button.textContent === "打开设置")!;
    await act(async () => open.click());
    expect(onOpenSettings).toHaveBeenCalledOnce();
  });

  it("offers CurseForge with the built-in key when the user saved none", async () => {
    // Official builds carry a CurseForge key; `curseforgeConfigured` only reports
    // the user's own saved key, so the built-in key must keep the source enabled.
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "get_service_status"
      ? { curseforgeConfigured: false, curseforgeBuiltin: true, microsoftConfigured: true }
      : dispatch(name, args));
    await render(true, "zh-CN");
    const curseforge = [...container.querySelectorAll<HTMLButtonElement>(".vx-discover-source button")]
      .find(button => button.textContent === "CurseForge")!;
    expect(curseforge.disabled).toBe(false);
    expect(container.querySelector(".vx-discover-source-hint")).toBeNull();
  });

  it("browses one bound instance with Add/Added rows and returns to its Content tab", async () => {
    const onOpenInstance = vi.fn();
    await render(true, "zh-CN", { boundInstanceId: "fixture-world", onOpenInstance });
    const banner = container.querySelector(".vx-discover-bound")!;
    expect(banner.textContent).toContain("正在为 合成测试世界 浏览内容");
    expect(banner.textContent).toContain("筛选已锁定到此实例。");
    expect(container.querySelector(".vx-discover-target")).toBeNull();
    expect(container.querySelector(".vx-discover-current")?.textContent).toContain("合成测试世界");
    expect(container.querySelector("#discover-type-modpack")).toBeNull();
    const back = banner.querySelector<HTMLButtonElement>("button")!;
    expect(back.textContent).toContain("返回 合成测试世界");
    await act(async () => back.click());
    expect(onOpenInstance).toHaveBeenCalledWith("fixture-world", "content");

    // A compatible target installs straight from the row, with no target picker.
    const add = container.querySelector<HTMLButtonElement>(".vx-project-card__install")!;
    expect(add.textContent).toBe("添加");
    await act(async () => add.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(commandMock).toHaveBeenCalledWith("install_resource", {
      projectId: "sodium", versionId: "1.21.1", instanceId: "fixture-world", resourceType: "mod", taskId: "resource-task",
    });
    expect(container.querySelector<HTMLButtonElement>(".vx-project-card__install")?.textContent).toBe("已添加");
    expect(container.querySelector<HTMLButtonElement>(".vx-project-card__install")?.disabled).toBe(true);
  });

  it.each([true, false])("keeps a newer pick while resolving install targets (left Discover: %s)", async left => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "resolve_resource_targets") await new Promise<void>(resolve => { finish = resolve; });
      return dispatch(name, args);
    });
    let picks = 0;
    mockLauncher.watchSelection = () => { const before = picks; return () => picks === before; };
    await render();
    await installCard();
    if (left) await render(false);
    picks += 1;
    await act(async () => finish());
    // Leaving the page does not take back the click on Install.
    expect(commandMock).toHaveBeenCalledWith("install_resource", expect.anything());
    expect(mockLauncher.selectInstance).not.toHaveBeenCalled();
  });

  it.each(["loader", "profile"])("refreshes compatibility for a bound instance after a %s change", async change => {
    const id = "fixture-world";
    const instance = { ...mockLauncher.data.instances[0], loader: "fabric" };
    mockLauncher.data.instances = [instance];
    instanceContexts[id] = { versionId: instance.versionId, context: { gameVersion: "1.21.1", loader: "fabric" } };
    await render(true, "en-US", { boundInstanceId: id });
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ loader: "fabric" }));
    instanceContexts[id].context = { gameVersion: "1.21.1", loader: null };
    commandMock.mockClear();
    if (change === "loader") {
      mockLauncher.data.instances = [{ ...instance, loader: "vanilla" }];
      await render(true, "en-US", { boundInstanceId: id });
    } else {
      await act(async () => recheckInstanceGameVersions());
    }
    expect(searchMock).toHaveBeenLastCalledWith("search_modrinth", expect.objectContaining({ loader: undefined }));
    expect(container.querySelector(".vx-project-card__compatibility")?.textContent).toContain("Needs a mod loader");
    expect(commandMock.mock.calls.filter(([name]) => name === "get_resource_context")).toHaveLength(2);
  });

  it("keeps the instance picked while an install was running", async () => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_resource") await new Promise<void>(resolve => { finish = resolve; });
      return dispatch(name, args);
    });
    let picks = 0;
    mockLauncher.watchSelection = () => { const before = picks; return () => picks === before; };
    await render(); await installCard();
    picks += 1;
    await act(async () => finish());
    expect(mockLauncher.selectInstance).not.toHaveBeenCalled();
    expect(container.querySelector('.vx-toast[role="status"]')?.textContent).toContain("资源已安装");
  });

  it("marks the project whose install just finished, for a moment", async () => {
    await render(); await installCard();
    expect(container.querySelector('[data-project-id="sodium"] .vx-project-card__landed')).not.toBeNull();
    expect(container.querySelectorAll(".vx-project-card__landed")).toHaveLength(1);
    await vi.waitFor(() => expect(container.querySelector(".vx-project-card__landed")).toBeNull(), { timeout: 4000 });
  });

  it("shows no check in the rows of an instance picked while the install ran", async () => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_resource") await new Promise<void>(resolve => { finish = resolve; });
      return dispatch(name, args);
    });
    let picked = false;
    mockLauncher.watchSelection = () => () => !picked;
    await render(); await installCard();
    picked = true;
    const other = { ...mockLauncher.selectedInstance!, id: "other", name: "Other" };
    mockLauncher.data.instances = [...mockLauncher.data.instances, other];
    mockLauncher.selectedInstance = other;
    await render();
    await act(async () => finish());
    expect(container.querySelector('.vx-toast[role="status"]')?.textContent).toContain("资源已安装");
    expect(container.querySelector(".vx-project-card__landed")).toBeNull();
  });

  it("shows no check for another version folder picked while the install ran", async () => {
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_resource") await new Promise<void>(resolve => { finish = resolve; });
      return dispatch(name, args);
    });
    let picked = false;
    mockLauncher.watchSelection = () => () => !picked;
    mockLauncher.selectedInstance = undefined;
    resourcePlan = { ...plan(), targets: [{ kind: "version", instanceId: null, versionId: "1.21.1", name: "1.21.1", gameVersion: "1.21.1", loader: null, compatible: true }] };
    await render(); await installCard();
    await act(async () => dialogButton("安装到 1.21.1").click());
    picked = true;
    mockLauncher.selectedVersionId = fabricVersion;
    await render();
    await act(async () => finish());
    expect(container.querySelector('.vx-toast[role="status"]')?.textContent).toContain("资源已安装");
    expect(container.querySelector(".vx-project-card__landed")).toBeNull();

    mockLauncher.selectedVersionId = "1.21.1";
    await render();
    expect(container.querySelector(".vx-project-card__landed"), "the folder it went to shows it").not.toBeNull();
  });

  it("reports a created instance as created when the read after it fails", async () => {
    resourcePlan = plan(false);
    vi.mocked(mockLauncher.reload).mockRejectedValue({ code: "internal.unexpected" });
    await render(); await installCard();
    await act(async () => dialogButton("创建并安装")?.click());
    expect(container.textContent).toContain("资源已安装到新实例");
    expect(mockLauncher.selectInstance).toHaveBeenCalledWith("new");
    expect(commandMock).not.toHaveBeenCalledWith("cancel_download_task", expect.anything());
    expect(container.querySelector<HTMLDialogElement>(".vx-install-target")?.open).toBe(false);
  });

  it("asks for the destination of a CurseForge project when none is chosen", async () => {
    mockLauncher.data.instances = [
      { ...mockLauncher.data.instances[0], id: "fabric", versionId: fabricVersion, name: "Fabric 世界", loader: "fabric" },
      mockLauncher.data.instances[0],
    ];
    instanceContexts.fabric = { versionId: fabricVersion, context: { gameVersion: "1.21.1", loader: "fabric" } };
    instanceContexts["fixture-world"] = { versionId: "1.21.1", context: { gameVersion: "1.21.1", loader: "vanilla" } };
    mockLauncher.selectedInstance = undefined;
    await render(); await chooseCurseForge(); await installCard();
    expect(commandMock).not.toHaveBeenCalledWith("reserve_resource_task", expect.anything());
    const dialog = container.querySelector<HTMLDialogElement>(".vx-install-target")!;
    expect(dialog.open).toBe(true);
    expect(dialog.querySelector('[role="radio"][aria-checked="true"]')?.textContent).toContain("Fabric 世界");
    expect(dialog.querySelector("details")?.textContent).toContain("合成测试世界");
    await act(async () => dialogButton("安装到 Fabric 世界").click());
    expect(commandMock).toHaveBeenCalledWith("install_curseforge_resource", {
      projectId: "sodium", versionId: fabricVersion, instanceId: "fabric", resourceType: "mod", taskId: "resource-task",
    });
  });

  it("holds the other install buttons and says why while one install runs", async () => {
    const other = { ...project, project_id: "lithium", slug: "lithium", title: "Lithium" };
    searchMock.mockResolvedValue(searchPage([project, other], 2));
    let finish!: () => void;
    const dispatch = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "install_resource") await new Promise<void>(resolve => { finish = resolve; });
      return dispatch(name, args);
    });
    await render(); await installCard();
    const held = container.querySelector<HTMLButtonElement>('[data-project-id="lithium"] .vx-project-card__install')!;
    expect(held.disabled).toBe(true);
    expect(held.title).toContain("正在安装另一个项目");
    await act(async () => finish());
    expect(held.disabled).toBe(false);
    expect(held.title).toBe("");
  });

  it("says a manual download does not fit the instance being browsed for", async () => {
    mockLauncher.data.instances = [
      { ...mockLauncher.data.instances[0], id: "global", name: "全局实例" }, mockLauncher.data.instances[0],
    ];
    mockLauncher.selectedInstance = mockLauncher.data.instances[0];
    resourcePlan = { ...plan(false), manualOnly: true, manualDownload };
    resourcePlan.targets.push({ ...resourcePlan.targets[0], instanceId: "global", name: "全局实例", compatible: true, reason: undefined });
    await render(true, "zh-CN", { boundInstanceId: "fixture-world" });
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-project-card__install")!.click());
    expect(container.querySelector<HTMLDialogElement>(".vx-install-target")?.open).not.toBe(true);
    expect(container.querySelector(".vx-toast")?.textContent).toContain("没有适用于该游戏版本");
  });
});
