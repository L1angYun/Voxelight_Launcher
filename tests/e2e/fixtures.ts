import type { Page } from "@playwright/test";
import type { WorldMaterial, WorldSceneId, WorldWeather } from "../../src/components/world/types";
import { appearanceFields, type Instance, type ResourceProject } from "../../src/lib/launcher";
import type { FoundPlace, LocalWeather, WeatherPlace } from "../../src/lib/localWeather";
import type { DownloadTask } from "../../src/features/downloads/useDownloadTasks";
import type { Diagnosis, LocalResource } from "../../src/features/library/types";
import type { ModSupportPage, ResourceProjectDetails, ResourceSource, ResourceVersionPage } from "../../src/features/discover/types";
import { ASSISTANT_PRESETS, DEFAULT_BASE_URL } from "../../src/features/settings/assistantPresets";
import type {
  AssistantConfigV2, AssistantConnectionReport, AssistantModelList, AssistantPermission, AssistantProvider,
  AssistantStatus, AssistantTurnRequest, AssistantTurnResponse, AssistantTurnResume, Effort, ModelProfile,
  PendingToolCall, ProfileList, ProfileRef, ProfileStatus, ProfileTarget, Route,
} from "../../src/lib/assistantTypes";
import packageJson from "../../package.json" with { type: "json" };

type ProfileChange =
  | { kind: "create"; name: string }
  | { kind: "clearLegacy" }
  | (ProfileRef & (
    | { kind: "rename" | "duplicate"; name: string }
    | { kind: "delete"; replacement?: string }
    | { kind: "setDefault" | "clearKey" }
    | { kind: "update"; route: Route; model: string; thinking: Effort; reuseKey: boolean }
    | { kind: "saveKey"; secret: string; expectedOrigin: string; route?: Route; model?: string }
    | { kind: "confirmLegacy"; expectedOrigin: string }
  ));

export const fixtureInstanceIcon = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";

const supportProject: ResourceProject = {
  project_id: "sodium", slug: "sodium", title: "Sodium", description: "Rendering optimization",
  icon_url: null, downloads: 1200, author: "Author", project_type: "mod",
  versions: ["1.21.1", "1.20.4", "24w14a"],
};
const curseforgeSupportProject = { ...supportProject, project_id: "900001", versions: [] };

/** Synthetic file declarations, deliberately distinct from the search preview and install target. */
export const modSupportFixture = {
  modrinthSearch: { hits: [supportProject], totalHits: 1 },
  curseforgeSearch: { hits: [curseforgeSupportProject], totalHits: 1 },
  curseforgeConfigured: true,
  modSupportPages: [
    {
      source: "modrinth", projectId: supportProject.project_id, offset: 0,
      page: {
        versions: [
          { gameVersion: "1.21.1", loaders: ["fabric", "quilt"] },
          { gameVersion: "1.20.4", loaders: ["forge"] },
          { gameVersion: "24w14a", loaders: [] },
        ],
        nextOffset: null, limited: false,
      },
    },
    {
      source: "curseforge", projectId: curseforgeSupportProject.project_id, offset: 0,
      page: {
        versions: [
          { gameVersion: "1.21.1", loaders: ["fabric"] },
          { gameVersion: "1.20.4", loaders: ["forge"] },
        ],
        // CurseForge advances by raw files, not by the number of distinct games.
        nextOffset: 50, limited: false,
      },
    },
    {
      source: "curseforge", projectId: curseforgeSupportProject.project_id, offset: 50,
      page: {
        versions: [
          { gameVersion: "1.21.1", loaders: ["neoforge"] },
          { gameVersion: "1.19.2", loaders: ["forge"] },
        ],
        nextOffset: null, limited: false,
      },
    },
  ],
} satisfies NonNullable<Parameters<typeof installLauncherFixture>[1]>;

export async function installLauncherFixture(
  page: Page,
  options: {
    assistant?: {
      provider?: AssistantProvider; baseUrl?: string; model?: string;
      legacyKey?: boolean; failFirstAnswer?: boolean;
    };
    profileFailure?: boolean;
    profileDelay?: number;
    emptyProfile?: boolean;
    noAccount?: boolean;
    noInstances?: boolean;
    instanceCount?: number;
    instances?: Partial<Instance>[];
    /** Image data returned by read_instance_icon for an icon path, or for `folder:<instance id>` without one. */
    instanceIcons?: Record<string, string>;
    /** Extra/alternate game folders; the first active entry becomes `gameDirectory`. */
    gameFolders?: { path: string; label?: string; active?: boolean }[];
    /** Delay before set_active_game_folder answers, for the folder-switch skeleton. */
    folderSwitchDelay?: number;
    /** An active install task in list_download_tasks, so the rail refuses to switch. */
    gameFolderDownloadActive?: boolean;
    /** Path returned by the gameDirectory native picker when adding a folder. */
    chosenGameFolder?: string;
    /** The cleanup command's answer; a code makes it fail instead. */
    removeFolderSettings?: { deleted?: string[]; fail?: "gameFolder.notFound" | "config.busy" };
    instanceLoader?: "fabric";
    resourceCreateDelay?: number;
    queuedResourceBehindSameProject?: boolean;
    resourceManifestUnavailable?: boolean;
    resourceGameVersions?: string[];
    firstInstanceName?: string;
    language?: import("../../src/i18n").SupportedLocale;
    /** Installed versions exposed through bootstrap for Home's Java label, multiplayer and discover; the library lists instances only. */
    versionDirectoryCount?: number;
    defaultModel?: "classic" | "slim";
    theme?: "dark" | "light" | "system";
    effects?: "lite" | "full";
    worldScene?: WorldSceneId;
    worldMaterial?: WorldMaterial;
    worldWeather?: WorldWeather | "local";
    weatherPlace?: WeatherPlace | null;
    /** The answer of local_weather, or the code it and weather_position fail with. */
    localWeather?: Partial<LocalWeather> | string;
    /** The towns find_weather_places knows. */
    weatherPlaces?: FoundPlace[];
    stress?: boolean;
    /** Seeds this many completed download rows (no active tasks). */
    completedDownloads?: number;
    launchDelay?: number;
    launchProgress?: number[];
    launchStartingMs?: number;
    manualLaunchCompletion?: boolean;
    settingsOperationLocked?: boolean;
    /** Omit both tour fields for a current profile. Explicit true alone models 0.7. */
    tourCompleted?: boolean;
    tourVersion?: string;
    /** A configured home image path; the fixture answers with a 1×1 PNG, or with this value when it is an image itself. */
    customBackground?: string;
    backgroundDim?: number;
    backgroundWorld?: boolean;
    /** Files returned by list_local_resources for the first instance's resourcepacks. */
    localResources?: Partial<LocalResource>[];
    /** A newer stable release the update check finds (none: this build is the newest). */
    launcherUpdate?: { latestVersion: string; notes?: string; pauseDownloadAt?: number };
    /** Discover search pages answered through the Tauri command. */
    modrinthSearch?: { hits: ResourceProject[]; totalHits?: number; nextOffset?: number };
    curseforgeSearch?: { hits: ResourceProject[]; totalHits?: number; nextOffset?: number };
    curseforgeConfigured?: boolean;
    /** Support is independent of the selected instance and of the details drawer's pagination. */
    modSupportPages?: { source: ResourceSource; projectId: string; offset: number; page: ModSupportPage }[];
    /** Answers Discover searches after this many milliseconds, like a real network round trip. */
    searchDelayMs?: number;
    /** Fail Discover searches from one source with a mapped network code. */
    searchFailure?: "modrinth" | "curseforge";
    /** Drawer details and appended version pages for the Discover commands. */
    modrinthDetails?: ResourceProjectDetails;
    curseforgeDetails?: ResourceProjectDetails;
    modrinthVersionPages?: ResourceVersionPage[];
    curseforgeVersionPages?: ResourceVersionPage[];
    /**
     * Give the first generated instance a real-looking eight-week local play
     * ledger (with matching playtime and today as its last play) for the play
     * weekly chart. Off by default, so every other spec keeps a never-played instance.
     */
    playHistory?: boolean;
    /**
     * Starts use Voxelight's patched lwjgl.dll of this build: the running game
     * reports it, and the game log and the diagnosis name it.
     * `__appearanceFixtures.exitGame(code, notice)` can say that it failed to load.
     */
    patchedLwjgl?: { version: string; sha256: string };
    /** What `diagnose_instance` answers. Without it there is no log. */
    diagnosis?: Diagnosis;
    /** The player was already told about the patched lwjgl.dll. */
    patchedLwjglNoticeShown?: boolean;
  } = {},
) {
  const routes = ASSISTANT_PRESETS.flatMap(p => [p, p.plan].flatMap(endpoint => endpoint
    ? [endpoint, ...(endpoint.aliases ?? [])].map(({ provider: style, baseUrl }) =>
      ({ kind: "preset" as const, presetId: p.id, plan: endpoint === p.plan, style, baseUrl }))
    : []));
  await page.addInitScript(({ options, appearanceKeys, appVersion, routes, defaults }) => {
    // The size of the real 0.7.0-beta.4 installer, so update screens read like a real release.
    const UPDATE_INSTALLER_BYTES = 40_004_096;
    const texture = (color: string, cape = false) => {
      const canvas = document.createElement("canvas");
      canvas.width = 64;
      canvas.height = cape ? 32 : 64;
      const context = canvas.getContext("2d")!;
      context.fillStyle = color;
      context.fillRect(0, 0, 64, canvas.height);
      if (!cape) {
        context.clearRect(32, 0, 32, 16);
        context.fillStyle = "#122638";
        context.fillRect(9, 10, 2, 2);
        context.fillRect(13, 10, 2, 2);
      }
      return canvas.toDataURL("image/png");
    };
    const skins = {
      classic: texture("#18d8ed"),
      slim: texture("#f68024"),
      saved: texture("#8e42db"),
      cape: texture("#ec29b7", true),
      default: texture("#478b48"),
    };
    const accounts = [
      {
        id: "fixture-classic",
        username: "CyanFixture",
        uuid: "11111111111111111111111111111111",
        type: "microsoft",
        isSelected: true,
        skinUrl: skins.saved,
        skinModel: "slim",
      },
      {
        id: "fixture-slim",
        username: "AmberFixture",
        uuid: "22222222222222222222222222222222",
        type: "authlib",
        isSelected: false,
        skinUrl: null,
        skinModel: "classic",
      },
      {
        id: "fixture-unavailable",
        username: "UnavailableFixture",
        uuid: "33333333333333333333333333333333",
        type: "microsoft",
        isSelected: false,
        skinUrl: null,
        skinModel: "classic",
      },
    ];
    if (options.profileFailure) accounts[0].skinUrl = null as unknown as string;
    if (options.stress) {
      accounts[0].username = "LongPlayer_12345";
      accounts[1].username = "Jox";
      accounts[1].skinUrl = "data:image/png;base64,YnJva2Vu";
    }
    const fixtureGameDirectory = "C:\\SyntheticFixture";
    const loaderLabels: Record<string, string> = {
      fabric: "Fabric", quilt: "Quilt", forge: "Forge", neoforge: "NeoForge", optifine: "OptiFine",
    };
    const gameFolders = (options.gameFolders?.length
      ? options.gameFolders
      : [{ path: fixtureGameDirectory, label: "SyntheticFixture", active: true }]
    ).map((folder) => ({
      path: folder.path,
      label: folder.label ?? folder.path,
      active: folder.active === true,
    }));
    const activeGameFolder =
      gameFolders.find((folder) => folder.active)?.path ??
      gameFolders[0]?.path ??
      fixtureGameDirectory;
    for (const folder of gameFolders) folder.active = folder.path === activeGameFolder;
    const sameFolder = (left: string, right: string) =>
      left.replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase() ===
      right.replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
    const flatConfig = {
      gameDirectory: activeGameFolder,
      gameFolders,
      javaPath: "",
      maxMemoryMb: 4096,
      jvmArguments: "",
      versionIsolation: true,
      theme: options.theme ?? "dark",
      downloadConcurrency: 6,
      microsoftClientId: "",
      proxyMode: "system", proxyScheme: "http", proxyHost: "", proxyPort: 0,
      gameProxyMode: "system",
      downloadLimitKib: 0,
      downloadSource: "official",
      screenWidth: 1280,
      screenHeight: 720,
      language: options.language ?? (options.stress ? "en-US" : "zh-CN"),
      accentColor: "#0078d4",
      effects: options.effects ?? "full",
      worldScene: options.worldScene ?? "horizon",
      worldMaterial: options.worldMaterial ?? "lattice",
      worldWeather: options.worldWeather ?? "clouds",
      weatherPlace: options.weatherPlace ?? null,
      accentSource: "system",
      soundEnabled: false,
      notificationsEnabled: true,
      customBackground: options.customBackground ?? null,
      ambientLightEnabled: true,
      ambientLightIntensity: 60,
      backgroundBlur: 8,
      backgroundDim: options.backgroundDim ?? 35,
      backgroundDrift: false,
      backgroundWorld: options.backgroundWorld ?? true,
      javaAutoDownload: true,
      defaultSkin: options.defaultModel === "slim" ? "alex" : "steve",
      checkForUpdates: true,
      updateSource: "auto",
      updateChannel: "stable",
      tourCompleted: options.tourCompleted ?? true,
      tourVersion: options.tourVersion ?? (options.tourCompleted === undefined ? "0.8" : undefined),
      assistantProvider: options.assistant?.provider ?? "openai",
      assistantBaseUrl: options.assistant?.baseUrl ?? "",
      assistantModel: options.assistant?.model ?? "",
      assistantPermission: "readOnly" as AssistantPermission,
      assistantProactive: true,
      assistantMcpPort: 25590,
      usePatchedLwjgl: true,
      patchedLwjglNoticeShown: options.patchedLwjglNoticeShown ?? false,
    };
    // The bridge keeps only destinations, never API key values. Each page starts
    // with the same flat settings migration as bootstrap, including after reset.
    const bindings = new Map<string, Route>();
    let legacy = options.assistant?.legacyKey ?? false;
    let sequence = 0;
    const next = (kind: string) => `${kind}-${++sequence}`;
    const fail = (code: string): never => { throw { code: "assistant." + code, params: {} }; };
    const normalize = (base: string) => new URL(base).href.replace(/\/+$/, "");
    const origin = (route: Route) => new URL(route.baseUrl).origin;
    const local = (route: Route) => ["127.0.0.1", "localhost", "[::1]"].includes(new URL(route.baseUrl).hostname);
    const sameRoute = (a: Route, b: Route) => a.style === b.style && normalize(a.baseUrl) === normalize(b.baseUrl)
      && (a.kind === "preset" && a.plan) === (b.kind === "preset" && b.plan);
    function routeFor(style: AssistantProvider, base: string): Route {
      const baseUrl = base.trim() || defaults[style];
      const preset = routes.find(r => r.style === style && normalize(r.baseUrl) === normalize(baseUrl));
      return preset ? { ...preset, baseUrl } : { kind: "custom", style, baseUrl };
    }
    function fresh(name: string, route = routeFor("openai", ""), model = ""): ModelProfile {
      return { name, route, model, thinking: "auto", revision: 1, id: next("profile") };
    }
    function migrate(flat: typeof flatConfig): AssistantConfigV2 {
      const p = fresh("Lumen", routeFor(flat.assistantProvider, flat.assistantBaseUrl), flat.assistantModel);
      return { schemaVersion: 2, profiles: [p], defaultProfileId: p.id };
    }
    const config = { ...flatConfig, assistant: migrate(flatConfig) };
    // What get_patched_lwjgl_info reports in a release (patched_lwjgl.rs), in a synthetic profile.
    const patchedLwjglSource = "https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl";
    const patchedLwjglInfo = {
      dataFolder: "C:\\Users\\User\\AppData\\Local\\dev.voxelight.launcher\\patched-lwjgl",
      sourceUrl: patchedLwjglSource,
      versions: [
        { version: "3.2.1", minecraft: ["1.14", "1.14.1", "1.14.2"],
          originalSha256: "9e5ba709813b0dba6f4d7c799bbed35a67b8dcec3a27be897affbdc12744aad7",
          patchedSha256: "9698279d19f8926b83b3dcc8d28ddccbab1e9e95e6ed0fd1340da96fb17b444a" },
        { version: "3.2.2", minecraft: ["1.14.3", "1.14.4", "1.15", "1.15.1", "1.15.2", "1.16", "1.16.1", "1.16.2", "1.16.3",
          "1.16.4", "1.16.5", "1.17", "1.17.1", "1.18", "1.18.1", "1.18.2"],
          originalSha256: "207fcf6f27e60600772d202f52ba00edcd085048da30523d3ac03092dd30f873",
          patchedSha256: "026011e7eee28439773bbefa4bdc6976b159c8d691dfca9cf21742fcec6299ea" },
        { version: "3.3.1", minecraft: ["1.19", "1.19.1", "1.19.2", "1.19.3", "1.19.4", "1.20", "1.20.1"],
          originalSha256: "1cbc8a197aea7eee710735a57a8cae6c0953ad1fe2cb6e17c2e5afebeb93b5ec",
          patchedSha256: "e8d8f305a1c302876306301ce82a4b406945bfb35da198e76e7122d4963a562b" },
        { version: "3.3.2", minecraft: ["1.20.2", "1.20.3", "1.20.4"],
          originalSha256: "4cab9ece5a2c7ec73a4ddb1c6980c5acb337aeccc470858c632bc23bfb26a698",
          patchedSha256: "a2ac6bd68c9b2b8af3a69186316efe7f7ad9a1485e1c345f8d6d27a914b2318d" },
        { version: "3.3.3", minecraft: ["1.20.5", "1.20.6", "1.21", "1.21.1", "1.21.2", "1.21.3", "1.21.4", "1.21.5", "1.21.6",
          "1.21.7", "1.21.8", "1.21.9", "1.21.10", "1.21.11"],
          originalSha256: "a39adf52947fafd954c2a86ce031abb8c59825f7ee50337ac8c41e4280abe82d",
          patchedSha256: "c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149" },
      ],
    };
    const patchedLwjglDisclosure = options.patchedLwjgl
      ? `Using Voxelight patched lwjgl.dll (LWJGL ${options.patchedLwjgl.version}, SHA-256 ${options.patchedLwjgl.sha256}). Source: ${patchedLwjglSource}`
      : "";
    let mcpRunning = false;
    let mcpPort = 25590;
    let mcpToken = "synthetic-mcp-token-000001";
    const installedVersions = Array.from(
      { length: Math.max(0, Math.floor(options.versionDirectoryCount ?? 1)) },
      (_, index) => ({
        id: index === 0 ? "1.21.1" : `fixture-version-${String(index + 1).padStart(3, "0")}`,
        type: "release",
        installed: true,
        launchable: true,
        javaMajor: 21,
      }),
    );
    // Built in the page, so the dates follow the browser's own local calendar
    // exactly as the launcher writes them. Totals derive from the same entries.
    const playLedger = options.playHistory ? (() => {
      const sessions: [number, number][] = [
        [0, 5400], [1, 1800], [3, 3600], [5, 1800], [6, 2700], [8, 1800],
        [10, 3600], [13, 900], [15, 2700], [17, 1800], [20, 1800], [22, 3600],
        [24, 900], [27, 1800], [29, 1800], [32, 900], [34, 1800], [37, 900],
        [40, 1800], [43, 900], [46, 1800], [49, 900], [52, 900], [55, 900],
      ];
      const today = new Date();
      const playDays: Record<string, number> = {};
      for (const [daysAgo, seconds] of sessions) {
        const date = new Date(today.getFullYear(), today.getMonth(), today.getDate() - daysAgo);
        const key = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
        playDays[key] = (playDays[key] ?? 0) + seconds;
      }
      return {
        playDays,
        totalPlayTime: Object.values(playDays).reduce((sum, seconds) => sum + seconds, 0),
        lastPlayed: today.toISOString(),
      };
    })() : null;
    const originalInstances = options.noInstances ? [] : options.stress ? [
      {
        id: "long-instance",
        name: "Christopher Alexander Montgomery III's Shared Fabric Survival World With An Exceptionally Long But Plausible Name",
        versionId: "1.21.1",
        gameDirectory: "C:\\SyntheticFixture\\instances\\christopher-alexander-montgomery-shared-survival-world-with-a-long-directory-name",
        createdAt: "2026-10-25T08:00:00Z",
        category: "Long-term multiplayer building and automation",
        notes: "",
        totalPlayTime: 0,
        loader: "fabric",
        loaderVersion: "0.16.9",
      },
      {
        id: "short-instance",
        name: "Jo",
        versionId: "1.21.1",
        gameDirectory: "C:\\SyntheticFixture\\jo",
        createdAt: "2026-10-24T08:00:00Z",
        category: "",
        notes: "",
        totalPlayTime: 0,
        loader: "vanilla",
        loaderVersion: "",
      },
    ] : Array.from(
      { length: Math.max(0, Math.floor(options.instanceCount ?? 1)) },
      (_, index) => ({
        id: index === 0 ? "fixture-world" : `fixture-world-${String(index + 1).padStart(3, "0")}`,
        name: index === 0 ? options.firstInstanceName ?? "合成测试世界" : `合成测试世界 ${String(index + 1).padStart(3, "0")}`,
        versionId: "1.21.1",
        gameDirectory: index === 0 ? "C:\\SyntheticFixture\\world" : `C:\\SyntheticFixture\\world-${index + 1}`,
        createdAt: "2026-10-25T08:00:00Z",
        category: "",
        notes: "",
        totalPlayTime: 0,
        ...(index === 0 && playLedger ? playLedger : {}),
      }),
    );
    const instances: Instance[] = (options.noInstances ? [] : options.instances ?? originalInstances).map((instance, index) => ({
      id: index === 0 ? "fixture-world" : `fixture-world-${index + 1}`,
      name: index === 0 ? "合成测试世界" : `合成测试世界 ${index + 1}`,
      versionId: "1.21.1", gameDirectory: `C:\\SyntheticFixture\\world-${index + 1}`,
      createdAt: "2026-01-01T00:00:00Z", category: "", notes: "", totalPlayTime: 0,
      loader: "", loaderVersion: "",
      kind: "version" as const, gameFolder: activeGameFolder, isolated: true, hidden: false,
      ...instance,
      ...(options.instanceLoader ? { loader: "fabric", loaderVersion: "0.16.9", versionId: "fabric-loader-0.16.9-1.21.1" } : {}),
    }));
    for (const instance of instances) {
      if (!installedVersions.some(version => version.id === instance.versionId)) {
        installedVersions.push({ id: instance.versionId, type: "release", installed: true, launchable: true, javaMajor: 21 });
      }
    }
    function current(data = config.assistant): ModelProfile {
      return data.profiles.find(p => p.id === data.defaultProfileId) ?? fail("invalidProfile");
    }
    function checked(ref: ProfileRef) {
      return config.assistant.profiles.find(p => p.id === ref.id && p.revision === ref.revision) ?? fail("staleProfile");
    }
    function mirror() {
      const p = current();
      config.assistantProvider = p.route.style;
      config.assistantBaseUrl = p.route.baseUrl;
      config.assistantModel = p.model;
    }
    mirror();
    function draft(profile: ModelProfile, { route = profile.route, model = profile.model }: Partial<ProfileTarget>) {
      const changed = !sameRoute(route, profile.route) || route.baseUrl !== profile.route.baseUrl || model !== profile.model;
      return { ...profile, route, model, thinking: changed ? "auto" as const : profile.thinking };
    }
    // Whole-config autosaves can carry an older V2 snapshot. Only an explicit
    // edit of its flat service fields should revise the current default.
    function mergeSettings(incoming: typeof config) {
      const snapshot = incoming.assistant && current(incoming.assistant);
      const { assistantProvider: style, assistantBaseUrl: base, assistantModel: model } = incoming;
      if (snapshot && (style !== snapshot.route.style || base !== snapshot.route.baseUrl || model !== snapshot.model)) {
        const live = checked(snapshot);
        if (live !== current() || !sameRoute(live.route, snapshot.route) || live.model !== snapshot.model) fail("staleProfile");
        Object.assign(live, draft(live, { route: routeFor(style, base), model }), { revision: live.revision + 1 });
      }
      Object.assign(config, incoming, { assistant: config.assistant });
      mirror();
    }
    const deepseekModels = ["deepseek-flash", "deepseek-v4-pro"];
    function status(p: ModelProfile): ProfileStatus {
      const { route, model, id, thinking } = p;
      const deepseek = route.kind === "preset" && route.presetId === "deepseek" && !route.plan && deepseekModels.includes(model);
      const allowed: Effort[] = deepseek ? ["auto", "off", "low", "high", "max"] : ["auto"];
      const binding = local(route) ? undefined : bindings.get(id);
      const keyOrigin = binding ? origin(binding) : null;
      const keyState = local(route) ? "local" : !binding ? "missing" : keyOrigin !== origin(route) ? "elsewhere"
        : sameRoute(binding, route) ? "bound" : "unconfirmed";
      const incompatible = !allowed.includes(thinking);
      const notReadyReason = !model.trim() ? "modelMissing" : incompatible ? "unsupportedEffort"
        : keyState === "missing" ? "keyMissing" : keyState === "elsewhere" ? "keyElsewhere"
        : keyState === "unconfirmed" ? "keyUnconfirmed" : null;
      return { id, origin: origin(route), keyOrigin, keyState, allowed, defaultLabel: deepseek ? "high" : "provider",
        ready: !notReadyReason, notReadyReason, recoveryEffort: incompatible ? allowed[0] : null };
    }
    function profiles(): ProfileList {
      const statuses = config.assistant.profiles.map(status);
      return { config: structuredClone(config.assistant), statuses, defaultConfirmation: null,
        cleanupPending: false, retirementNeedsReview: false,
        legacy: legacy && statuses.some(s => s.keyState !== "local") ? { keyState: "unconfirmed", keyOrigin: null } : null };
    }
    function editProfile(c: ProfileChange) {
      const data = config.assistant;
      if ("name" in c && (!c.name.trim() || c.name.trim().length > 80)) fail("invalidProfile");
      if (c.kind === "create") data.profiles.push(fresh(c.name.trim()));
      else if (c.kind === "clearLegacy") legacy = false;
      else {
        const p = checked(c);
        switch (c.kind) {
          case "rename": p.name = c.name.trim(); break;
          case "duplicate":
            data.profiles.push({ ...structuredClone(p), id: next("profile"), name: c.name.trim(), revision: 1 });
            break;
          case "setDefault": data.defaultProfileId = p.id; break;
          case "delete":
            if (current() === p) {
              data.defaultProfileId = data.profiles.find(q => q !== p && q.id === c.replacement)?.id ?? fail("defaultReplacement");
            }
            data.profiles = data.profiles.filter(q => q !== p);
            bindings.delete(p.id);
            break;
          case "update": {
            const candidate = { ...draft(p, c), thinking: c.thinking };
            if (!status(candidate).allowed.includes(c.thinking)) fail("unsupportedEffort");
            if (c.reuseKey) {
              const binding = bindings.get(p.id);
              if (!binding || local(c.route) || origin(binding) !== origin(c.route)) fail("apiKeyUnconfirmed");
              bindings.set(p.id, c.route);
            }
            if (c.reuseKey || p.thinking !== c.thinking || p.model !== c.model || p.route.baseUrl !== c.route.baseUrl || !sameRoute(p.route, c.route))
              Object.assign(p, candidate, { revision: p.revision + 1 });
            break;
          }
          case "confirmLegacy":
          case "saveKey": {
            const candidate = c.kind === "saveKey" ? draft(p, c) : p;
            if (local(candidate.route) || origin(candidate.route) !== c.expectedOrigin) fail("apiKeyUnconfirmed");
            if (c.kind === "confirmLegacy") {
              if (!legacy || bindings.has(p.id)) fail("apiKeyUnconfirmed");
              legacy = false;
            } else if (!c.secret.trim()) fail("invalidProfile");
            bindings.set(p.id, candidate.route);
            Object.assign(p, candidate, { revision: p.revision + 1 });
            break;
          }
          case "clearKey":
            if (local(p.route)) fail("invalidProfile");
            bindings.delete(p.id);
            p.revision++;
            break;
          default: fail("invalidProfile");
        }
      }
      mirror();
      return profiles();
    }

    type Session = ProfileRef & {
      wake: boolean; useAuto: boolean; turnId?: string; handle?: string; approval?: PendingToolCall; steps: Set<string>;
    };
    const sessions = new Map<string, Session>();
    let failAnswer = options.assistant?.failFirstAnswer;
    function lumen(name: string, args: Record<string, unknown> = {}) {
      if (name === "list_assistant_profiles") return profiles();
      if (name === "edit_assistant_profile") return editProfile(structuredClone(args.change) as ProfileChange);
      if (name === "get_assistant_status") {
        const p = current();
        const s = status(p);
        const recovery = legacy && s.keyState === "missing";
        return {
          profileId: p.id, revision: p.revision, allowed: s.allowed, defaultLabel: s.defaultLabel,
          notReadyReason: s.notReadyReason, recoveryEffort: s.recoveryEffort, ready: s.ready,
          cleanupPending: false, retirementNeedsReview: false, defaultConfirmation: null,
          legacyRecovery: recovery, legacyKeyOrigin: null, apiKeyUnconfirmed: recovery || s.keyState === "unconfirmed",
          apiKeyConfigured: s.keyState === "bound", apiKeyEndpoint: s.keyOrigin, loopbackEndpoint: local(p.route),
          provider: p.route.style, baseUrl: p.route.baseUrl, effectiveBaseUrl: p.route.baseUrl, model: p.model,
          permission: config.assistantPermission, proactive: config.assistantProactive,
          mcp: { running: mcpRunning, port: mcpRunning ? mcpPort : config.assistantMcpPort,
            url: mcpRunning ? `http://127.0.0.1:${mcpPort}/mcp` : null,
            tokenMasked: mcpRunning ? `********${mcpToken.slice(-6)}` : null },
          tools: [
            { name: "list_instances", tier: "readOnly", description: "List registered instances." },
            { name: "update_instance_notes", tier: "controlled", description: "Update instance notes." },
          ],
        } satisfies AssistantStatus;
      }
      if (name === "list_assistant_models" || name === "test_assistant_connection") {
        const target = args.target as ProfileTarget;
        const saved = checked(target);
        const p = draft(saved, target);
        const s = status(p);
        const ids = p.route.kind === "preset" && p.route.presetId === "deepseek" ? deepseekModels
          : local(p.route) ? ["local-chat"] : ["gpt-4o-mini"];
        if (!local(p.route) && (s.keyState !== "bound" || !sameRoute(saved.route, p.route))) fail("apiKeyRequired");
        if (name === "list_assistant_models")
          return { endpoint: s.origin, models: ids.map(id => ({ id, name: null, ownedBy: null })) } satisfies AssistantModelList;
        return {
          ok: s.ready, reachable: s.ready ? true : null, fieldAccepted: s.ready && p.thinking !== "auto" ? true : null,
          signalObserved: s.ready && s.allowed.length > 1 && p.thinking !== "off",
          toolResultSubmitted: s.ready, toolExchangeVerified: s.ready,
          baselineAccepted: null, endpoint: s.origin, model: p.model, answeredModel: s.ready ? p.model : null,
          latencyMs: s.ready ? 42 : null, listed: ids.includes(p.model), tools: s.ready,
          failure: s.ready ? null : { kind: s.notReadyReason!, status: null, message: "" },
        } satisfies AssistantConnectionReport;
      }
      if (name === "open_assistant_session") {
        const p = checked({ id: String(args.profileId), revision: Number(args.revision) });
        if (!status(p).ready || (args.wake && p !== current())) fail("invalidSession");
        const id = next("session");
        sessions.set(id, { id: p.id, revision: p.revision, wake: !!args.wake, useAuto: !!args.useAuto, steps: new Set() });
        return id;
      }
      if (name === "cancel_assistant_session") {
        sessions.delete(String(args.sessionId));
        return null;
      }
      if (name === "get_assistant_reasoning") {
        return sessions.get(String(args.sessionId))?.steps.has(String(args.stepId)) ? "Checked the instance list." : null;
      }
      const req = args.request as AssistantTurnRequest & AssistantTurnResume;
      const sessionId = req.sessionId;
      const session = sessions.get(sessionId) ?? fail("invalidSession");
      const p = checked(session);
      const { wake } = session;
      const start = name === "assistant_chat" || name === "assistant_wake";
      if (wake !== (name === "assistant_wake") || (wake && session.turnId)) fail("invalidSession");
      if (start) {
        if (session.handle || (!req.prompt?.trim() && !req.images?.length)) fail("invalidSession");
        if (req.afterWake) {
          const source = sessions.get(req.afterWake);
          if (session.turnId || wake || !source?.wake || !source.turnId || source.id !== p.id || source.revision !== p.revision)
            fail("invalidSession");
          sessions.delete(req.afterWake);
        }
        session.turnId = next("turn");
      } else if (!session.handle || req.handle !== session.handle || !!session.approval !== (name === "resume_assistant_turn")) {
        fail("invalidHandle");
      }
      const response: AssistantTurnResponse = {
        sessionId, turnId: session.turnId!, profileLabel: p.name, model: p.model, provider: p.route.style,
        reply: `当前共有 ${instances.length} 个实例。`, traces: [], pendingApprovals: [], steps: [],
        handle: null, sessionEnded: false, wakeContextAvailable: wake,
      };
      if (start) {
        response.traces.push({ id: next("call"), name: "list_instances", arguments: {}, tier: "readOnly",
          status: "executed", summary: JSON.stringify({ count: instances.length }) });
        if (wake) response.reply = "已检查最近一次启动记录。";
        else if (config.assistantPermission === "controlled" && /备注|notes/i.test(req.prompt)) {
          const instance = instances[0];
          session.approval = {
            id: next("call"), name: "update_instance_notes", reason: "controlled",
            arguments: { instanceId: instance?.id, notes: "测试备注" }, description: "Update instance notes.",
            details: [{ field: "instance", value: instance?.name ?? "", unresolved: !instance },
              { field: "notes", value: "测试备注", unresolved: false }], unresolved: !instance,
          };
          response.pendingApprovals.push(structuredClone(session.approval));
          response.reply = "我已检查你的实例，准备写入备注。";
          response.handle = session.handle = next("approval");
        }
      } else {
        const call = session.approval;
        if (call) {
          const approved = req.approved.includes(call.id);
          if (req.approved.length + req.denied.length !== 1 || (!approved && !req.denied.includes(call.id))) fail("invalidHandle");
          if (approved && instances[0]) instances[0].notes = "测试备注";
          response.traces.push({ id: call.id, name: call.name, arguments: call.arguments, tier: "controlled",
            status: approved ? "approved" : "denied", summary: approved ? "测试备注" : "User denied this action." });
          response.reply = approved ? "已更新实例备注。" : "已按你的要求取消该写入操作。";
        }
        session.handle = undefined;
        session.approval = undefined;
      }
      if (!wake && failAnswer && !session.approval && response.traces.length) {
        failAnswer = false;
        response.handle = session.handle = next("retry");
        response.reply = "";
        response.error = { code: "assistant.providerError", params: {} };
      }
      const stepId = next("step");
      if (status(p).allowed.length > 1 && (session.useAuto || p.thinking !== "off")) {
        session.steps.add(stepId);
        response.steps.push({ stepId, kind: "full", hasText: true, tokens: 5, durationMs: 12 });
      } else response.steps.push({ stepId, kind: "none", hasText: false });
      return response;
    }

    const localResourceKey = (args?: Record<string, unknown>) =>
      `${String(args?.resourceType ?? "resourcepack")}\u0000${String(args?.instanceId ?? "")}\u0000${String(args?.versionId ?? "")}`;
    const localResourceSets = new Map<string, LocalResource[]>();
    if (options.localResources?.length) {
      const first = instances[0];
      const resourceType = "resourcepack";
      const files = options.localResources.map((resource, index) => {
        const fileName = resource.fileName ?? `fixture-resource-${index + 1}.zip`;
        return {
          ...resource,
          name: resource.name ?? fileName.replace(/\.disabled$/, "").replace(/\.[^.]+$/, ""),
          fileName,
          path: resource.path ?? `C:\\SyntheticFixture\\resourcepacks\\${fileName}`,
          enabled: resource.enabled ?? true,
          size: resource.size ?? 1024,
        };
      });
      localResourceSets.set(localResourceKey({
        resourceType,
        instanceId: first?.id ?? "fixture-world",
        versionId: first?.versionId ?? "1.21.1",
      }), files);
    }
    const history = Array.from({ length: 198 }, (_, index) => ({
      id: `history-${index}`,
      kind: "install",
      target: `1.20.${(index % 4) + 1}`,
      label: "Legacy task label",
      status: "completed",
      stage: "complete",
      completed: 64,
      total: 64,
      bytesCompleted: 81000000,
      bytesTotal: 81000000,
      message: "等待执行",
      createdAt: "2026-01-01T00:00:00Z",
      updatedAt: new Date(Date.UTC(2026, 0, 1, 0, index)).toISOString(),
    }));
    const downloadTasks: DownloadTask[] = options.stress ? [
      {
        id: "task-long",
        kind: "resource",
        target: "Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf",
        label: "Legacy task label",
        status: "running",
        stage: "download",
        completed: 642,
        total: 1284,
        bytesCompleted: 6172839,
        bytesTotal: 12345678,
        message: "等待执行",
        createdAt: "2026-10-25T08:00:00Z",
        updatedAt: "2026-10-25T08:12:00Z",
      },
      {
        id: "task-failed",
        kind: "install",
        target: "fabric-loader-0.16.9-1.21.1",
        label: "Legacy task label",
        status: "failed",
        stage: "failed",
        completed: 0,
        total: 0,
        bytesCompleted: 0,
        bytesTotal: 0,
        message: "等待执行",
        error: "Synthetic diagnostic",
        createdAt: "2026-10-24T08:00:00Z",
        updatedAt: "2026-10-24T08:18:00Z",
        // As the backend computes it for an install row without a payload.
        retryable: true,
      },
      ...history,
    ] : Array.from({ length: options.completedDownloads ?? 0 }, (_, index) => ({
      id: `completed-${index + 1}`, kind: "modpack", target: "Fabulously Optimized", label: "Fabulously Optimized",
      status: "completed", stage: "complete", completed: 1, total: 1, bytesCompleted: 1048576, bytesTotal: 1048576,
      createdAt: `2026-12-10T08:0${index}:00Z`, updatedAt: `2026-12-10T08:0${index}:30Z`,
    } as DownloadTask));
    const calls: { name: string; args?: Record<string, unknown> }[] = [];
    let settingsOperationLocked = options.settingsOperationLocked ?? false;
    let modrinthVersionPage = 0;
    let curseforgeVersionPage = 0;
    const callbacks = new Map<number, (value: unknown) => void>();
    const listeners = new Map<string, Map<number, number>>();
    const cancelledTasks = new Set<string>();
    let finishFixtureLaunch = () => {};
    let failFixtureLaunch = () => {};
    const manualLaunchCompletion = options.manualLaunchCompletion
      ? new Promise<void>((resolve, reject) => {
        finishFixtureLaunch = resolve;
        failFixtureLaunch = () => reject({ code: "auth.sessionChanged", params: {} });
      })
      : null;
    if (manualLaunchCompletion) {
      Object.defineProperty(window, "__completeFixtureLaunch", { value: finishFixtureLaunch });
    }
    const runningGames = new Map<string, {
      gameId: string; pid: number; versionId: string; instanceId: string | null;
      gameDirectory: string; startedAt: string;
    }>();
    const exportPreviews = new Map<string, { instanceId: string; options: Record<string, boolean> }>();
    let previewSequence = 0;
    const resourceReservations = new Map<string, Record<string, unknown>>();
    let nextResourceId = 0;
    let importedManagedSequence = 0;
    const importedManagedServers: Record<string, unknown>[] = [];
    const managedSettings = {
      port: 25565,
      maxPlayers: 20,
      onlineMode: true,
      whitelist: false,
      motd: "Synthetic server",
      difficulty: "normal",
      gamemode: "survival",
      viewDistance: 10,
      maxMemoryMb: 2048,
      bindAddress: "",
    };
    const launchReservations = new Map<string, { versionId: string; instanceId?: string }>();
    const cancelLaunches = new Map<string, () => void>();
    let taskRevision = 0, nextLaunchId = 0;
    const taskSnapshot = () => ({ revision: taskRevision, tasks: structuredClone(downloadTasks) });
    const publishTasks = () => { ++taskRevision; emit("launcher://tasks", taskSnapshot()); };
    const emit = (event: string, payload: unknown) => {
      for (const [id, callbackId] of listeners.get(event) ?? []) {
        callbacks.get(callbackId)?.({ event, id, payload: structuredClone(payload) });
      }
    };
    (window as unknown as { __VX_EMIT__?: (event: string, payload: unknown) => void }).__VX_EMIT__ = emit;
    const resourceTask = (id: string, project: string, status: DownloadTask["status"]): DownloadTask => ({
      id, kind: "resource", target: project, label: "合成安装资源", status, stage: "queued",
      completed: 0, total: 0, bytesCompleted: 0, bytesTotal: 0, message: "",
      createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z",
    });
    const claimResource = (args: Record<string, unknown> | undefined, source: string, mode: "existing" | "create") => {
      const taskId = String(args?.taskId);
      if (cancelledTasks.has(taskId)) throw { code: "download.cancelled", params: {} };
      const request = resourceReservations.get(taskId);
      const target = request?.target as Record<string, unknown> | undefined;
      const fields = mode === "create" ? ["gameVersion", "loader", "loaderVersion", "name", "resourceVersionId", "fileId"] : ["versionId", "instanceId", "fileId", "resourceVersionId"];
      if (request?.source !== source || request?.projectId !== args?.projectId ||
        request?.resourceType !== args?.resourceType || target?.mode !== mode ||
        fields.some(field => target?.[field] !== args?.[field])) throw { code: "download.notFound", params: {} };
      resourceReservations.delete(taskId);
      return downloadTasks.find(item => item.id === taskId)!;
    };
    const finishResource = (task: DownloadTask, status: "completed" | "failed") => {
      task.status = status;
      task.stage = status === "completed" ? "complete" : "failed";
      publishTasks();
    };
    const resourceContext = (versionId: string, instanceId?: string) => {
      const instance = instances.find(item => item.id === instanceId);
      const loader = versionId.startsWith("fabric-loader-") || instance?.loader === "fabric" ? "fabric" : null;
      return { gameVersion: versionId.startsWith("fabric-loader-") ? versionId.split("-").at(-1)! : versionId, loader };
    };
    let nextCallback = 0, nextListener = 0;
    const profile = (id: string) => {
      const account = accounts.find((item) => item.id === id)!;
      return {
        id: account.uuid,
        name: account.username,
        skins: [
          {
            id: "inactive",
            state: "INACTIVE",
            url: skins.saved,
            variant: "slim",
          },
          {
            id: "active",
            state: "ACTIVE",
            url: id === "fixture-slim" ? skins.slim : skins.classic,
            variant: id === "fixture-slim" ? "slim" : "classic",
          },
        ],
        capes: [
          { id: "inactive", state: "INACTIVE", url: skins.saved },
          {
            id: "fixture-cape",
            state: "ACTIVE",
            url: skins.cape,
            alias: "Synthetic cape",
          },
        ],
      };
    };
    Object.assign(window, {
      __appearanceFixtures: {
        skins,
        calls,
        emit,
        releaseSettingsOperation: () => { settingsOperationLocked = false; },
        exitGame: (code: number | null = 0, notice?: unknown) => {
          const games = [...runningGames.values()];
          runningGames.clear();
          emit("launcher://games", []);
          for (const game of games) {
            emit("launcher://game-exit", { gameId: game.gameId, pid: game.pid, code, ...(notice ? { notice } : {}) });
          }
        },
      },
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        transformCallback: (callback: (value: unknown) => void) => {
          callbacks.set(++nextCallback, callback);
          return nextCallback;
        },
        unregisterCallback: (id: number) => callbacks.delete(id),
        convertFileSrc: (path: string) => path,
        invoke: async (name: string, args?: Record<string, unknown>) => {
          if (name === "edit_assistant_profile") {
            const { secret: _discard, ...change } = args?.change as Record<string, unknown>;
            calls.push({ name, args: { change } });
          } else calls.push({ name, args });
          if (name === "plugin:window|show" || name === "plugin:window|set_focus") {
            return null;
          }
          if (name === "plugin:event|listen") {
            const event = String(args?.event), handler = Number(args?.handler);
            if (!callbacks.has(handler)) throw new Error("Unregistered fixture callback");
            const id = ++nextListener;
            const handlers = listeners.get(event) ?? new Map<number, number>();
            handlers.set(id, handler);
            listeners.set(event, handlers);
            return id;
          }
          if (name === "plugin:event|unlisten") {
            const event = String(args?.event);
            const handlers = listeners.get(event);
            const id = Number(args?.eventId);
            const handler = handlers?.get(id);
            if (handler !== undefined) callbacks.delete(handler);
            handlers?.delete(id);
            if (!handlers?.size) listeners.delete(event);
            return null;
          }
          if (name === "choose_launcher_path") {
            const files: Record<string, string> = {
              gameDirectory: options.chosenGameFolder ?? "C:\\SyntheticFixture\\game", java: "C:\\SyntheticFixture\\java.exe",
              instanceIcon: "C:\\SyntheticFixture\\icon.png", skin: "C:\\SyntheticFixture\\skin.png",
              background: "C:\\SyntheticFixture\\background.png", presetRead: "C:\\SyntheticFixture\\preset.json",
              presetWrite: "C:\\SyntheticFixture\\preset.json", localResources: "C:\\SyntheticFixture\\example.jar",
              worldRead: "C:\\SyntheticFixture\\fixture-world.zip", worldWrite: "C:\\SyntheticFixture\\fixture-world.zip",
              packRead: "C:\\SyntheticFixture\\fixture-pack.zip", packWrite: "C:\\SyntheticFixture\\fixture-pack.mrpack",
              instanceArchive: "C:\\SyntheticFixture\\backup.zip", diagnostics: "C:\\SyntheticFixture\\diagnostic.txt",
              serverJar: "C:\\SyntheticFixture\\paper.jar", serverFolder: "C:\\SyntheticFixture\\server-folder",
            };
            const path = files[String(args?.purpose)];
            if (!path) throw new Error("Fixture received an unknown native path purpose");
            return [path];
          }
          if (name === "plan_modrinth_export") {
            const instanceId = String(args?.instanceId);
            if (!instances.some(instance => instance.id === instanceId)) throw new Error("Fixture instance does not exist");
            const options = (args?.options ?? {}) as Record<string, boolean>;
            const fingerprint = `synthetic-share-${++previewSequence}`;
            exportPreviews.set(fingerprint, { instanceId, options: structuredClone(options) });
            return {
              downloadReferences: ["mods/synthetic.jar"],
              bundledFiles: options.includeConfigs ? ["modrinth.index.json", "overrides/config/example.toml"] : ["modrinth.index.json"],
              excludedFiles: options.includeConfigs ? [] : [{ path: "config/example.toml", reason: "notSelected" }],
              fingerprint,
            };
          }
          if (name === "export_modrinth_modpack") {
            const plan = exportPreviews.get(String(args?.confirmedFingerprint));
            const options = (args?.options ?? {}) as Record<string, boolean>;
            const keys = new Set([...Object.keys(options), ...Object.keys(plan?.options ?? {})]);
            if (!plan || plan.instanceId !== args?.instanceId || [...keys].some(key => options[key] !== plan.options[key])) {
              throw { code: "instance.exportPreviewChanged", params: {}, detail: "instance.exportPreviewChanged" };
            }
            return { path: String(args?.outputPath), downloadFiles: 1, overrideFiles: plan.options.includeConfigs ? 1 : 0, warnings: [] };
          }
          if (name === "bootstrap")
            return {
              config: structuredClone(config),
              accounts: options.noAccount ? [] : structuredClone(accounts),
              installedVersions: structuredClone(installedVersions),
              // Bootstrap returns only the current folder's instances, like the backend.
              instances: structuredClone(instances.filter((instance) =>
                !instance.gameFolder || sameFolder(instance.gameFolder, config.gameDirectory))),
              capabilities: { launcherPrerelease: appVersion.includes("-") },
            };
          if (name === "search_modrinth" || name === "search_curseforge") {
            const source = name === "search_modrinth" ? "modrinth" : "curseforge";
            if (options.searchFailure === source) {
              throw { code: source === "modrinth" ? "discover.modrinthUnreachable" : "discover.curseforgeUnreachable" };
            }
            if (options.searchDelayMs) await new Promise(resolve => setTimeout(resolve, options.searchDelayMs));
            const page = source === "modrinth" ? options.modrinthSearch : options.curseforgeSearch;
            const hits = page?.hits ?? [];
            const offset = Number(args?.offset ?? 0);
            // The configured hits are the first page; a later request gets the
            // source's end instead of replaying the same rows forever.
            if (offset > 0 && page?.nextOffset === undefined) {
              return {
                hits: [],
                ...(page?.totalHits === undefined ? {} : { totalHits: page.totalHits }),
                nextOffset: page?.totalHits ?? offset,
              };
            }
            return {
              hits: structuredClone(hits),
              ...(page?.totalHits === undefined ? {} : { totalHits: page.totalHits }),
              nextOffset: page?.nextOffset ?? hits.length,
            };
          }
          if (name === "get_mod_support") {
            const { source, projectId, offset } = args ?? {};
            if ((source !== "modrinth" && source !== "curseforge") || typeof projectId !== "string" ||
              typeof offset !== "number" || !Number.isSafeInteger(offset) || offset < 0 ||
              Object.keys(args ?? {}).some(key => !["source", "projectId", "offset"].includes(key))) {
              throw new Error("get_mod_support expects only source, projectId and a raw file offset");
            }
            const match = options.modSupportPages?.find(item =>
              item.source === source && item.projectId === projectId && item.offset === offset);
            if (!match) throw { code: "discover.projectNotFound" };
            return structuredClone(match.page);
          }
          const projectFallback = (resourceType: unknown, projectId: unknown): ResourceProject => ({
            project_id: String(projectId ?? ""),
            slug: String(projectId ?? ""),
            title: String(projectId ?? ""),
            description: "",
            icon_url: null,
            downloads: 0,
            author: "",
            project_type: String(resourceType ?? "mod"),
            versions: [],
          });
          if (name === "get_modrinth_project_details" || name === "get_curseforge_project_details") {
            const source = name === "get_modrinth_project_details" ? "modrinth" : "curseforge";
            const configured = source === "modrinth" ? options.modrinthDetails : options.curseforgeDetails;
            if (configured) return structuredClone(configured);
            const hits = (source === "modrinth" ? options.modrinthSearch : options.curseforgeSearch)?.hits ?? [];
            const project = hits.find(hit => hit.project_id === args?.projectId) ?? hits[0]
              ?? projectFallback(args?.resourceType, args?.projectId);
            return { project: structuredClone(project), versions: [], dependencies: [] };
          }
          if (name === "get_modrinth_project_versions" || name === "get_curseforge_project_versions") {
            const source = name === "get_modrinth_project_versions" ? "modrinth" : "curseforge";
            const pages = source === "modrinth" ? options.modrinthVersionPages : options.curseforgeVersionPages;
            if (!pages?.length) return { versions: [], hasMore: false };
            const index = source === "modrinth"
              ? Math.min(modrinthVersionPage++, pages.length - 1)
              : Math.min(curseforgeVersionPage++, pages.length - 1);
            return structuredClone(pages[index]);
          }
          if (name === "get_default_skin") {
            const id = args?.skin === "alex" ? "alex" : "steve";
            return {
              id,
              name: id === "alex" ? "Alex" : "Steve",
              dataUrl: skins.default,
              model: id === "alex" ? "slim" : "classic",
              description: "程序生成的测试默认预览，不是官方角色素材。",
            };
          }
          if (name === "get_player_profile") {
            if (options.profileDelay)
              await new Promise((resolve) =>
                setTimeout(resolve, options.profileDelay),
              );
            if (
              options.profileFailure ||
              args?.accountId === "fixture-unavailable"
            )
              throw new Error("Synthetic profile service unavailable");
            const value = profile(String(args?.accountId));
            return options.emptyProfile
              ? { ...value, skins: [], capes: [] }
              : value;
          }
          if (name === "select_account") {
            if (!accounts.some((account) => account.id === args?.accountId)) throw new Error("Fixture account does not exist");
            for (const account of accounts)
              account.isSelected = account.id === args?.accountId;
            return structuredClone(accounts);
          }
          if (name === "save_appearance_config") {
            Object.assign(config, args?.patch);
            return structuredClone(config);
          }
          // Self-update (updates::*): the check finds options.launcherUpdate, else this build.
          if (name === "get_launcher_update_state") return { currentVersion: appVersion, check: null, download: "idle", staged: null };
          if (name === "check_launcher_update") {
            const latest = options.launcherUpdate?.latestVersion ?? appVersion;
            const newer = latest !== appVersion;
            return {
              currentVersion: appVersion, latestVersion: latest, status: newer ? "newer" : "current", source: "github",
              releaseUrl: `https://github.com/L1angYun/Voxelight_Launcher/releases/tag/v${latest}`,
              notes: newer ? (options.launcherUpdate?.notes ?? `Synthetic notes for ${latest}`) : null, installerSize: newer ? UPDATE_INSTALLER_BYTES : null,
            };
          }
          if (name === "set_launcher_update_preferences") {
            Object.assign(config, {
              checkForUpdates: args?.checkForUpdates === true,
              updateSource: String(args?.updateSource),
              ...(typeof args?.updateChannel === "string" ? { updateChannel: args.updateChannel } : {}),
            });
            return structuredClone(config);
          }
          if (name === "download_launcher_update") {
            const latest = options.launcherUpdate?.latestVersion ?? appVersion;
            const fraction = options.launcherUpdate?.pauseDownloadAt;
            if (fraction !== undefined) {
              emit("launcher://update-progress", { downloaded: Math.round(UPDATE_INSTALLER_BYTES * fraction), total: UPDATE_INSTALLER_BYTES });
              return new Promise(() => {});
            }
            emit("launcher://update-progress", { downloaded: UPDATE_INSTALLER_BYTES, total: UPDATE_INSTALLER_BYTES });
            return { version: latest, fileName: `VoxelightLauncher-${latest}-x64-setup.exe`, size: UPDATE_INSTALLER_BYTES };
          }
          // The real launcher exits here and the helper runs the installer.
          if (name === "install_launcher_update_and_exit") return new Promise(() => {});
          if (name === "cancel_launcher_update") return null;
          if (name === "set_active_game_folder") {
            if (options.folderSwitchDelay) {
              await new Promise((resolve) => setTimeout(resolve, options.folderSwitchDelay));
            }
            const path = String(args?.path ?? "");
            const folder = config.gameFolders.find((item) => sameFolder(item.path, path));
            if (!folder) throw { code: "game.folderNotFound", params: {} };
            config.gameDirectory = folder.path;
            for (const item of config.gameFolders) item.active = item === folder;
            return structuredClone(config);
          }
          if (name === "list_game_folder_counts") {
            return config.gameFolders.map((folder) => ({
              path: folder.path,
              instances: instances.filter((instance) =>
                !instance.hidden && instance.folderMissingSince == null && (
                  instance.gameFolder
                    ? sameFolder(instance.gameFolder, folder.path)
                    : sameFolder(config.gameDirectory, folder.path)
                )).length,
            }));
          }
          if (name === "open_game_folder") return null;
          if (name === "scan_versions") return structuredClone(installedVersions);
          if (name === "remove_game_folder_settings") {
            if (options.removeFolderSettings?.fail) {
              throw { code: options.removeFolderSettings.fail, params: {} };
            }
            const path = String(args?.path ?? "");
            // With a successor, the folder leaves in the same write as its settings.
            const next = config.gameFolders.find((item) => sameFolder(item.path, String(args?.nextActive ?? "")));
            if (args?.nextActive) {
              if (!next) throw { code: "game.folderNotFound", params: {} };
              config.gameFolders = config.gameFolders.filter((item) => !sameFolder(item.path, path));
              if (sameFolder(config.gameDirectory, path)) config.gameDirectory = next.path;
              for (const item of config.gameFolders) item.active = sameFolder(item.path, config.gameDirectory);
            }
            const before = instances.length;
            for (let index = instances.length - 1; index >= 0; index--) {
              if (instances[index].gameFolder && sameFolder(instances[index].gameFolder!, path)) {
                instances.splice(index, 1);
              }
            }
            return { deleted: options.removeFolderSettings?.deleted ?? [], instances: before - instances.length };
          }
          if (name === "remove_instance") {
            const target = instances.find((item) => item.id === args?.instanceId);
            if (!target) throw { code: "instance.notFound", params: {} };
            if (args?.hide || target.kind === "version") target.hidden = true;
            else instances.splice(instances.indexOf(target), 1);
            return structuredClone(instances);
          }
          if (name === "suggest_instance_name") {
            const gameVersion = String(args?.gameVersion ?? "1.21.1");
            const loader = String(args?.loader ?? "vanilla");
            return loader === "vanilla" ? gameVersion : `${gameVersion}-${loaderLabels[loader] ?? loader}`;
          }
          if (name === "create_game_instance") {
            const gameVersion = String(args?.gameVersion ?? "1.21.1");
            const loader = String(args?.loader ?? "vanilla");
            const loaderVersion = loader === "vanilla" ? "" : String(args?.loaderVersion ?? "0.16.9");
            const versionId = loader === "vanilla" ? gameVersion : `${loader}-loader-${loaderVersion}-${gameVersion}`;
            const defaultName = loader === "vanilla" ? gameVersion : `${gameVersion}-${loaderLabels[loader] ?? loader}`;
            const name = String(args?.name ?? "").trim() || defaultName;
            const created: Instance = {
              id: `fixture-created-${instances.length + 1}`, name, versionId,
              gameDirectory: `C:\\SyntheticFixture\\instances\\fixture-created-${instances.length + 1}`,
              createdAt: new Date().toISOString(), category: "normal", notes: "", totalPlayTime: 0,
              loader, loaderVersion, kind: "version", gameFolder: config.gameDirectory, isolated: true, hidden: false,
            };
            instances.push(created);
            if (!installedVersions.some((item) => item.id === versionId)) {
              installedVersions.push({ id: versionId, type: "release", installed: true, launchable: true, javaMajor: 21 });
            }
            return structuredClone(created);
          }
          if (name === "create_instance_from_version") {
            const versionId = String(args?.versionId ?? "1.21.1");
            const name = String(args?.name ?? "").trim() || versionId;
            const created: Instance = {
              id: `fixture-created-${instances.length + 1}`, name, versionId,
              gameDirectory: `C:\\SyntheticFixture\\versions\\${name.replace(/[\\\\/:*?"<>|]/g, "-")}`,
              createdAt: new Date().toISOString(), category: "normal", notes: "", totalPlayTime: 0,
              loader: "optifine", loaderVersion: "HD_U_J1", kind: "version",
              gameFolder: config.gameDirectory, isolated: true, hidden: false,
            };
            instances.push(created);
            if (!installedVersions.some((item) => item.id === versionId)) {
              installedVersions.push({ id: versionId, type: "release", installed: true, launchable: true, javaMajor: 21 });
            }
            return structuredClone(created);
          }
          if (name === "copy_instance") {
            const source = instances.find((item) => item.id === args?.instanceId);
            if (!source) throw { code: "instance.notFound", params: {} };
            const copy: Instance = {
              ...structuredClone(source),
              id: `fixture-copy-${instances.length + 1}`,
              name: String(args?.name ?? `${source.name} Copy`),
              gameDirectory: `${source.gameDirectory}-copy`,
              createdAt: new Date().toISOString(),
            };
            instances.push(copy);
            return structuredClone(copy);
          }
          if (name === "list_instance_dependants") {
            return [] as string[];
          }
          if (name === "list_hidden_instances") {
            return structuredClone(instances.filter((item) =>
              item.hidden && (!item.gameFolder || sameFolder(item.gameFolder, config.gameDirectory))));
          }
          if (name === "list_interrupted_instances") {
            return [];
          }
          if (name === "restore_instance") {
            const target = instances.find((item) => item.id === args?.instanceId);
            if (!target) throw { code: "instance.notFound", params: {} };
            target.hidden = false;
            target.folderMissingSince = null;
            return structuredClone(target);
          }
          if (name === "delete_instance") {
            const id = String(args?.instanceId ?? "");
            if (args?.confirmed !== true) throw { code: "instance.deleteConfirmRequired", params: {} };
            const index = instances.findIndex((item) => item.id === id);
            if (index < 0) throw { code: "instance.folderUnsafe", params: {} };
            instances.splice(index, 1);
            return structuredClone(instances);
          }
          if (name === "set_instance_isolation") {
            const target = instances.find((item) => item.id === args?.instanceId);
            if (!target) throw { code: "instance.notFound", params: {} };
            target.isolated = args?.isolated === true;
            return structuredClone(target);
          }
          if (name === "convert_managed_instance") {
            const target = instances.find((item) => item.id === args?.instanceId);
            if (!target) throw { code: "instance.notFound", params: {} };
            target.kind = "version";
            target.gameFolder = config.gameDirectory;
            target.isolated = true;
            target.hidden = false;
            return structuredClone(target);
          }
          if (name === "get_config") return structuredClone(config);
          if (name === "save_config") {
            if (settingsOperationLocked) throw { code: "config.busy", params: {} };
            const appearance = args?.preserveAppearance === true
              ? Object.fromEntries(appearanceKeys.map((key) => [key, config[key]]))
              : {};
            const { tourCompleted, tourVersion } = config;
            mergeSettings(args?.config as typeof config);
            Object.assign(config, appearance);
            // Like the backend, only the tour command can acknowledge a release.
            Object.assign(config, { tourCompleted, tourVersion });
            return structuredClone(config);
          }
          if (name === "set_tour_completed") {
            config.tourCompleted = args?.completed === true;
            if (!config.tourCompleted) config.tourVersion = undefined;
            else if (!config.tourVersion || /^0\.7(?:[.+-]|$)/.test(config.tourVersion)) config.tourVersion = "0.8";
            return structuredClone(config);
          }
          if (name === "mark_patched_lwjgl_notice_shown") {
            config.patchedLwjglNoticeShown = true;
            return structuredClone(config);
          }
          if (name === "get_patched_lwjgl_info") return structuredClone(patchedLwjglInfo);
          if (name === "reset_launcher_state") {
            Object.assign(config, {
              javaPath: "",
              maxMemoryMb: 4096,
              jvmArguments: "",
              versionIsolation: true,
              theme: "system",
              downloadConcurrency: 6,
              microsoftClientId: "",
              proxyMode: "system",
              proxyScheme: "http",
              proxyHost: "",
              proxyPort: 0,
              gameProxyMode: "system",
              downloadLimitKib: 0,
              downloadSource: "official",
              screenWidth: 1280,
              screenHeight: 720,
              language: "system",
              accentColor: "#0078d4",
              effects: "full",
              worldScene: "horizon",
              worldMaterial: "lattice",
              worldWeather: "clouds",
              weatherPlace: null,
              accentSource: "system",
              soundEnabled: false,
              notificationsEnabled: true,
              customBackground: null,
              ambientLightEnabled: true,
              ambientLightIntensity: 60,
              backgroundBlur: 8,
              backgroundDim: 35,
              backgroundDrift: false,
              backgroundWorld: true,
              javaAutoDownload: true,
              defaultSkin: "steve",
              checkForUpdates: true,
              updateSource: "auto",
              updateChannel: "auto",
              tourCompleted: false,
              tourVersion: undefined,
              assistantProvider: "openai",
              assistantBaseUrl: "",
              assistantModel: "",
              assistantPermission: "readOnly",
              assistantProactive: true,
              assistantMcpPort: 25590,
            });
            accounts.length = 0;
            instances.length = 0;
            downloadTasks.length = 0;
            bindings.clear();
            sessions.clear();
            legacy = false;
            config.assistant = migrate(config);
            mirror();
            mcpRunning = false;
            return structuredClone(config);
          }
          if (name === "detect_java") {
            return [{ path: "C:\\SyntheticFixture\\java.exe", version: "21.0.5", major: 21 }];
          }
          if (name === "detect_local_proxies") {
            return { systemProxy: null, autoConfigUrl: null, candidates: [] };
          }
          if (name === "get_memory_overview") {
            return { totalMb: 16384, availableMb: 10240, recommendedMb: 4096, effectiveMaxMb: 4096, mode: "auto" };
          }
          if (name === "add_offline_account") {
            const username = String(args?.username ?? "Player");
            const added = {
              id: `offline-${accounts.length + 1}`,
              username,
              uuid: "44444444444444444444444444444444",
              type: "offline",
              isSelected: true,
              skinUrl: null,
              skinModel: "classic",
            };
            for (const a of accounts) a.isSelected = false;
            accounts.push(added);
            return structuredClone(added);
          }
          if (name === "list_versions")
            return {
              latestRelease: "1.21.1",
              latestSnapshot: "",
              versions: [],
            };
          if (name === "get_service_status")
            return { curseforgeConfigured: options.curseforgeConfigured ?? false, microsoftConfigured: false };
          if (name === "get_launcher_background")
            return config.customBackground?.startsWith("data:") ? config.customBackground : config.customBackground ? "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==" : null;
          if (name === "read_instance_icon") {
            const instance = instances.find(item => item.id === args?.instanceId);
            return (instance?.iconPath || null) === (args?.iconPath ?? null)
              ? options.instanceIcons?.[instance?.iconPath || `folder:${instance?.id}`] ?? null
              : null;
          }
          if (name === "get_resource_context")
            return resourceContext(String(args?.versionId ?? ""), args?.instanceId as string | undefined);
          if (name === "list_loader_versions")
            return [{ id: "0.16.9", stable: true, recommended: true }];
          if (name === "install_optifine_installer") {
            const id = String(args?.instanceId ?? "");
            const versionId = "1.21.1-OptiFine_HD_U_J1";
            if (!installedVersions.some((v) => v.id === versionId)) {
              installedVersions.push({ id: versionId, type: "release", installed: true, launchable: true, javaMajor: 21 });
            }
            if (id) {
              const target = instances.find((item) => item.id === id);
              if (target) {
                target.loader = "optifine";
                target.loaderVersion = "HD_U_J1";
                target.versionId = versionId;
              }
            }
            return { versionId, loader: "optifine", loaderVersion: "HD_U_J1" };
          }
          if (name === "change_instance_loader") {
            const id = String(args?.instanceId ?? "");
            const targetLoader = String(args?.loader ?? "vanilla");
            const targetLoaderVersion = targetLoader === "vanilla" ? "" : String(args?.loaderVersion ?? "0.16.9");
            const target = instances.find((item) => item.id === id);
            if (!target) throw { code: "instance.notFound", params: {} };
            const ctx = resourceContext(target.versionId, target.id);
            const nextVersionId = targetLoader === "vanilla"
              ? ctx.gameVersion
              : `${targetLoader}-loader-${targetLoaderVersion}-${ctx.gameVersion}`;
            target.loader = targetLoader;
            target.loaderVersion = targetLoaderVersion;
            target.versionId = nextVersionId;
            if (!installedVersions.some((v) => v.id === nextVersionId)) {
              installedVersions.push({ id: nextVersionId, type: "release", installed: true, launchable: true, javaMajor: 21 });
            }
            return structuredClone(target);
          }
          if (name === "resolve_resource_targets") {
            const title = args?.projectId === "P7dR8mSH" ? "Fabric API" : args?.projectId === "sodium" ? "Sodium" : String(args?.projectId);
            const kind = String(args?.resourceType ?? "mod");
            const supportedGames = options.resourceGameVersions ?? ["1.21.1"];
            const manifestUnavailable = Boolean(options.resourceManifestUnavailable);
            const releaseGames = supportedGames.filter(game => game === "1.21.1");
            const candidates = [
              ...instances.map(item => ({ kind: "instance", instanceId: item.id, versionId: item.versionId, name: item.name })),
              // Planner A2: an instance owns its version directory; it is not a
              // second bare-version target with a different install directory.
              ...installedVersions.filter(item => !instances.some(instance => instance.versionId === item.id))
                .map(item => ({ kind: "version", versionId: item.id, name: item.id, instanceId: undefined })),
            ];
            const targets = candidates.map(item => {
              const context = resourceContext(item.versionId, item.instanceId);
              const compatible = supportedGames.includes(context.gameVersion) && (kind !== "mod" || context.loader === "fabric");
              return { ...item, ...context, compatible, reason: compatible ? undefined : !context.loader && kind === "mod" ? "vanilla" : "gameVersionMismatch",
                resourceVersionId: compatible ? "fixture-resource-version" : undefined };
            });
            return {
              projectId: args?.projectId, title, projectType: kind, manifestUnavailable, targets,
              suggestion: !manifestUnavailable && releaseGames.length ? { loader: kind === "resourcepack" ? "vanilla" : "fabric", gameVersion: releaseGames[0], name: title,
                matrix: [{ loader: kind === "resourcepack" ? "vanilla" : "fabric", gameVersions: releaseGames }] } : null,
              unsupportedReason: !targets.some(target => target.compatible)
                ? manifestUnavailable ? "manifestUnavailable" : !releaseGames.length ? "noReleaseVersions" : undefined
                : undefined,
            };
          }
          if (name === "reserve_resource_task") {
            const request = args?.request as Record<string, unknown>;
            const id = "fixture-resource-" + ++nextResourceId;
            const projectId = String(request.projectId);
            if (options.queuedResourceBehindSameProject && !downloadTasks.some(task => task.id === "fixture-other-resource")) {
              downloadTasks.unshift(resourceTask("fixture-other-resource", projectId, "running"));
            }
            resourceReservations.set(id, structuredClone(request));
            downloadTasks.unshift(resourceTask(id, projectId, "queued"));
            publishTasks();
            return id;
          }
          if (name === "install_resource" || name === "install_curseforge_resource") {
            const task = claimResource(args, name === "install_resource" ? "modrinth" : "curseforge", "existing");
            task.status = "running";
            publishTasks();
            try {
              const context = resourceContext(String(args?.versionId), args?.instanceId as string | undefined);
              if (args?.resourceType === "mod" && !context.loader) throw { code: "resource.loaderRequired", params: { versionId: args?.versionId } };
              if (!(options.resourceGameVersions ?? ["1.21.1"]).includes(context.gameVersion)) throw { code: "resource.noCompatibleVersion", params: context };
              const target = instances.find(item => item.id === args?.instanceId)?.gameDirectory ?? "C:\\SyntheticFixture";
              finishResource(task, "completed");
              return { name: String(args?.projectId), fileName: "fabric-api-fixture.jar", path: target + "\\mods\\fabric-api-fixture.jar" };
            } catch (error) {
              finishResource(task, "failed");
              throw error;
            }
          }
          if (name === "create_instance_for_resource") {
            const task = claimResource(args, "modrinth", "create");
            const cancellation = new Promise<never>((_resolve, reject) => {
              cancelLaunches.set(task.id, () => reject({ code: "download.cancelled", params: {} }));
            });
            try {
              if (options.queuedResourceBehindSameProject) await cancellation;
              Object.assign(task, { status: "running", stage: "loader-libraries", completed: 1, total: 3, message: "合成加载器安装进度" });
              publishTasks();
              emit("launcher://progress", { taskId: task.id, operation: task.kind, versionId: "fixture-new", stage: task.stage, completed: 1, total: 3, bytesCompleted: 0, bytesTotal: 0, message: task.message });
              await Promise.race([cancellation, new Promise(resolve => setTimeout(resolve, options.resourceCreateDelay ?? 100))]);
            } finally {
              cancelLaunches.delete(task.id);
            }
            const loader = String(args?.loader ?? "fabric"), game = String(args?.gameVersion);
            const versionId = loader === "vanilla" ? game : `${loader}-loader-${String(args?.loaderVersion ?? "0.16.9")}-${game}`;
            const instance: Instance = { id: "fixture-created-for-resource", name: String(args?.name), versionId, loader,
              loaderVersion: loader === "vanilla" ? "" : String(args?.loaderVersion ?? "0.16.9"), gameDirectory: "C:\\SyntheticFixture\\instances\\fixture-created-for-resource",
              createdAt: "2026-01-01T00:00:00Z", category: "normal", notes: "", totalPlayTime: 0,
              kind: "version", gameFolder: config.gameDirectory, isolated: true, hidden: false };
            instances.push(instance);
            if (!installedVersions.some(item => item.id === versionId)) installedVersions.push({ id: versionId, type: "release", installed: true, launchable: true, javaMajor: 21 });
            task.stage = "resource"; task.completed = 2; task.message = "合成模组安装";
            emit("launcher://progress", { taskId: task.id, operation: task.kind, versionId, stage: task.stage, completed: 2, total: 3, bytesCompleted: 0, bytesTotal: 0, message: task.message });
            task.stage = "complete"; task.completed = 3; task.status = "completed"; task.message = "合成安装完成";
            publishTasks();
            return { instance, install: { name: String(args?.name), fileName: "fabric-api-fixture.jar",
              path: instance.gameDirectory + "\\mods\\fabric-api-fixture.jar" } };
          }
          if (name === "cancel_download_task" || name === "set_download_paused") {
            const taskId = args?.taskId;
            if (typeof taskId !== "string" || !taskId) throw { code: "download.notFound", params: {} };
            const task = downloadTasks.find(item => item.id === taskId);
            if (!task) throw { code: "download.notFound", params: {} };
            if (name === "cancel_download_task" && ["queued", "running", "paused"].includes(task.status)) {
              cancelledTasks.add(taskId);
              resourceReservations.delete(taskId);
              task.status = "cancelled";
              task.stage = "cancelled";
              cancelLaunches.get(taskId)?.();
              publishTasks();
            } else if (name === "set_download_paused" && ["running", "paused"].includes(task.status)) {
              task.status = args?.paused ? "paused" : "running";
              publishTasks();
            }
            return taskSnapshot();
          }
          if (name === "list_download_tasks") {
            if (options.gameFolderDownloadActive && !downloadTasks.some((task) => task.id === "fixture-folder-install")) {
              const time = new Date().toISOString();
              return {
                revision: taskRevision,
                tasks: [...structuredClone(downloadTasks), {
                  id: "fixture-folder-install", kind: "install", target: "1.21.1",
                  label: "Minecraft 1.21.1", status: "running", stage: "download",
                  completed: 3, total: 10, bytesCompleted: 0, bytesTotal: 0, message: "",
                  createdAt: time, updatedAt: time,
                }],
              };
            }
            return taskSnapshot();
          }
          if (name === "retry_failed_downloads") {
            const ids: string[] = [];
            let skipped = 0;
            for (const task of [...downloadTasks]) {
              if (task.status !== "failed") continue;
              if (!task.retryable) { skipped += 1; continue; }
              const id = `retry-${downloadTasks.length + 1}`;
              ids.push(id);
              downloadTasks.push({ ...task, id, status: "queued", stage: "queued", retryable: false });
            }
            publishTasks();
            return { ids, skipped };
          }
          if (name === "clear_unfinished_downloads" || name === "clear_download_history") {
            if (downloadTasks.some(item => item.status === "running" || item.status === "queued")) {
              throw { code: "download.busy", params: {} };
            }
            const before = downloadTasks.length;
            for (let i = downloadTasks.length - 1; i >= 0; i--) {
              if (downloadTasks[i].status === "failed" || downloadTasks[i].status === "cancelled" || (name === "clear_download_history" && downloadTasks[i].status === "completed")) {
                downloadTasks.splice(i, 1);
              }
            }
            publishTasks();
            return { tasks: before - downloadTasks.length, bytes: 0 };
          }
          if (name === "list_servers" && options.stress)
            return [{
              index: 0,
              name: "Community Survival & Creative Building Server — Europe West With A Very Long But Valid Name",
              address: "ops@sub.department.region.example.co.uk:25565",
              hideAddress: false,
              snapshot: "stress-server-0",
            }];
          if (name === "inspect_server_import") {
            const kind = args?.kind === "folder" ? "folder" : "jar";
            const path = String(args?.path ?? "");
            const fileName = path.split(/[\\/]/).filter(Boolean).at(-1) ?? "server.jar";
            if (kind === "jar") return {
              kind,
              software: "Paper",
              minecraftVersion: "1.21.1",
              jars: [fileName],
              details: [{ jar: fileName, software: "Paper", minecraftVersion: "1.21.1" }],
              defaultJar: fileName,
              totalBytes: 8388608,
              fileCount: 1,
              unsupported: null,
            };
            return {
              kind,
              software: "Paper",
              minecraftVersion: "1.21.1",
              jars: ["paper.jar", "paper-original.jar"],
              details: [
                { jar: "paper.jar", software: "Paper", minecraftVersion: "1.21.1" },
                { jar: "paper-original.jar", software: "Paper", minecraftVersion: "1.21.1" },
              ],
              defaultJar: "paper.jar",
              totalBytes: 16777216,
              fileCount: 3,
              unsupported: null,
            };
          }
          if (name === "import_managed_server") {
            const request = (args?.request ?? {}) as Record<string, unknown>;
            const imported = {
              id: `fixture-imported-server-${++importedManagedSequence}`,
              name: String(request.name ?? "Imported fixture server"),
              versionId: String(request.versionId ?? "1.21.1"),
              createdAt: "2026-01-01T00:00:00Z",
              directory: `C:\\SyntheticFixture\\servers\\fixture-imported-server-${importedManagedSequence}`,
              settings: { ...managedSettings },
              eulaAccepted: false,
              eulaUrl: "https://aka.ms/MinecraftEULA",
              installed: true,
              status: "stopped",
              pid: null,
              exitCode: null,
              error: null,
              javaMajor: 21,
              source: "imported",
              software: "Paper",
              jar: String(request.jar ?? "paper.jar"),
              argsFile: (request.argsFile as string | null | undefined) ?? null,
            };
            importedManagedServers.unshift(imported);
            return structuredClone(imported);
          }
          if (name === "list_managed_servers") {
            const vanilla = {
              id: "fixture-server",
              name: options.stress ? "Community Survival & Creative Building Server — Europe West With A Very Long But Valid Name" : "合成测试服务端",
              versionId: "1.21.1",
              createdAt: "2026-01-01T00:00:00Z",
              directory: "C:\\SyntheticFixture\\server",
              settings: { ...managedSettings },
              eulaAccepted: false,
              eulaUrl: "https://aka.ms/MinecraftEULA",
              installed: true,
              status: "stopped",
              pid: null,
              exitCode: null,
              error: null,
              javaMajor: 21,
              source: "vanilla",
              software: null,
              jar: null,
              argsFile: null,
            };
            return structuredClone([...importedManagedServers, vanilla]);
          }
          if (name === "check_resource_updates") return { updates: [], curseforgeSkipped: false };
          if (name === "diagnose_instance") return options.patchedLwjgl
            ? { kind: "unknown", topic: "unknown", logPath: null, excerpt: patchedLwjglDisclosure, patchedLwjgl: structuredClone(options.patchedLwjgl) }
            : options.diagnosis ? structuredClone(options.diagnosis) : { kind: "empty", topic: "empty", logPath: null, excerpt: "" };
          // Minecraft never opened its log: only the launcher's own header line.
          if (name === "read_game_log") return options.patchedLwjgl
            ? { path: null, lines: [{ time: null, thread: null, level: "info", message: patchedLwjglDisclosure }], truncated: false }
            : { path: null, lines: [], truncated: false };
          if (name === "notifications_disabled") return null;
          if (name === "show_notification") return false;
          if (name === "weather_position") {
            if (typeof options.localWeather === "string") throw { code: options.localWeather, params: {} };
            return { latitude: 45.8, longitude: 126.7 };
          }
          if (name === "local_weather") {
            if (typeof options.localWeather === "string") throw { code: options.localWeather, params: {} };
            return { kind: "clouds", temperature: 18, wind: 8, day: true, sunrise: null, sunset: null, zone: null, change: null, ...options.localWeather };
          }
          if (name === "find_weather_places") {
            const wanted = String(args?.name ?? "").toLowerCase();
            return (options.weatherPlaces ?? []).filter(place => place.name.toLowerCase().startsWith(wanted));
          }
          if (name === "get_system_appearance") return {
            accentColor: "#0078d4", animationsEnabled: true, advancedEffectsEnabled: true, locale: options.language ?? "zh-CN",
          };
          if (name === "cancel_auth_login") return null;
          if (name === "list_running_games") return structuredClone([...runningGames.values()]);
          if (name === "reserve_launch_task") {
            const id = `fixture-launch-${++nextLaunchId}`;
            const versionId = String(args?.versionId), instanceId = args?.instanceId as string | undefined;
            const time = new Date().toISOString();
            launchReservations.set(id, { versionId, instanceId });
            downloadTasks.unshift({ id, kind: "launch", target: versionId,
              label: "合成启动", status: "queued", stage: "queued", completed: 0, total: 0, bytesCompleted: 0, bytesTotal: 0,
              message: "", createdAt: time, updatedAt: time });
            publishTasks();
            return id;
          }
          if (name === "launch_game") {
            const taskId = String(args?.taskId);
            const reservation = launchReservations.get(taskId);
            if (cancelledTasks.has(taskId)) throw { code: "download.cancelled", params: {} };
            if (!reservation || reservation.versionId !== args?.versionId || reservation.instanceId !== args?.instanceId) {
              throw { code: "download.notFound", params: {} };
            }
            launchReservations.delete(taskId);
            const task = downloadTasks.find(item => item.id === taskId)!;
            const progressTimers: ReturnType<typeof setTimeout>[] = [];
            const delayMs = options.launchDelay ?? 1600;
            const progressFractions = options.launchProgress;
            if (progressFractions && progressFractions.length > 0) {
              const firstFraction = Math.max(0, Math.min(1, progressFractions[0]!));
              const bytesTotal = 446_000_000;
              task.status = "running";
              task.stage = firstFraction >= 1 ? "complete" : "download";
              task.completed = Math.round(firstFraction * 100);
              task.total = 100;
              task.bytesCompleted = Math.round(bytesTotal * firstFraction);
              task.bytesTotal = bytesTotal;
              publishTasks();
              emit("launcher://progress", {
                taskId,
                operation: "launch",
                versionId: reservation.versionId,
                stage: task.stage,
                completed: task.completed,
                total: task.total,
                bytesCompleted: task.bytesCompleted,
                bytesTotal,
                message: task.message,
              });
              const rest = progressFractions.slice(1);
              rest.forEach((rawFraction, idx) => {
                const atMs = Math.round(((idx + 1) / Math.max(1, rest.length)) * delayMs);
                progressTimers.push(setTimeout(() => {
                  if (cancelledTasks.has(taskId)) return;
                  const fraction = Math.max(0, Math.min(1, rawFraction));
                  task.stage = fraction >= 1 ? "complete" : "download";
                  task.completed = Math.round(fraction * 100);
                  task.total = 100;
                  task.bytesCompleted = Math.round(bytesTotal * fraction);
                  task.bytesTotal = bytesTotal;
                  publishTasks();
                  emit("launcher://progress", {
                    taskId,
                    operation: "launch",
                    versionId: reservation.versionId,
                    stage: task.stage,
                    completed: task.completed,
                    total: task.total,
                    bytesCompleted: task.bytesCompleted,
                    bytesTotal,
                    message: task.message,
                  });
                }, atMs));
              });
            } else {
              task.status = "running"; task.stage = "assets"; task.completed = 37; task.total = 100;
              publishTasks();
              emit("launcher://progress", { taskId, operation: "launch", versionId: reservation.versionId, stage: task.stage,
                completed: task.completed, total: task.total, bytesCompleted: 0, bytesTotal: 0, message: task.message });
            }
            if (manualLaunchCompletion) {
              Object.defineProperty(window, "__fixtureLaunchStep", {
                configurable: true,
                value: (stage: string, fail: boolean, fraction?: number) => {
                  emit("launcher://progress", {
                    taskId, operation: "launch", versionId: reservation.versionId, stage,
                    completed: Math.round((fraction ?? 0) * 100), total: fraction === undefined ? 0 : 100,
                    bytesCompleted: 0, bytesTotal: 0, message: "",
                  });
                  if (fail) failFixtureLaunch();
                },
              });
            }
            const startingMs = Math.max(0, options.launchStartingMs ?? 0);
            // Retain the original timer even after cancel to ensure its late resolve has no launch effect.
            const work = manualLaunchCompletion ?? new Promise<void>(resolve => setTimeout(resolve, delayMs + startingMs));
            const cancellation = new Promise<never>((_resolve, reject) => {
              cancelLaunches.set(taskId, () => reject({ code: "download.cancelled", params: {} }));
            });
            try { await Promise.race([work, cancellation]); }
            finally {
              for (const timer of progressTimers) clearTimeout(timer);
              cancelLaunches.delete(taskId);
            }
            task.status = "completed"; task.stage = "complete"; task.completed = task.total;
            publishTasks();
            const gameId = `fixture-game-${taskId}`;
            const instance = instances.find(candidate => candidate.id === reservation.instanceId);
            const gameDirectory = instance?.gameDirectory ?? (config.versionIsolation
              ? `${config.gameDirectory}\\versions\\${reservation.versionId}` : config.gameDirectory);
            const game = { gameId, pid: 12345, versionId: reservation.versionId,
              instanceId: reservation.instanceId ?? null, gameDirectory, startedAt: new Date().toISOString(),
              ...(options.patchedLwjgl && config.usePatchedLwjgl ? { patchedLwjgl: structuredClone(options.patchedLwjgl) } : {}) };
            runningGames.set(gameId, game);
            emit("launcher://games", [...runningGames.values()]);
            return { gameId, pid: game.pid, versionId: game.versionId, gameDirectory };
          }
          if (name === "stop_game") {
            const gameId = String(args?.gameId);
            const game = runningGames.get(gameId);
            if (!game) throw { code: "game.notRunning", params: {} };
            runningGames.delete(gameId);
            emit("launcher://games", [...runningGames.values()]);
            // Match native: controller processes the successful Stop response before the exit notification.
            setTimeout(() => emit("launcher://game-exit", { gameId, pid: game.pid, code: 0 }), 0);
            return { status: "stopped" };
          }
          if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
          if (name === "list_local_resources") return structuredClone(localResourceSets.get(localResourceKey(args)) ?? []);
          if (name === "toggle_resource") {
            const key = localResourceKey(args);
            const files = localResourceSets.get(key) ?? [];
            const fileName = String(args?.fileName ?? "");
            const index = files.findIndex(file => file.fileName === fileName);
            if (index < 0) throw { code: "resource.unavailable", params: {} };
            const file = files[index];
            const nextName = file.enabled
              ? `${file.fileName}.disabled`
              : file.fileName.replace(/\.disabled$/, "");
            const toggled: LocalResource = {
              ...file,
              enabled: !file.enabled,
              fileName: nextName,
              path: file.path.slice(0, file.path.length - file.fileName.length) + nextName,
            };
            localResourceSets.set(key, files.map((item, itemIndex) => itemIndex === index ? toggled : item));
            return structuredClone(toggled);
          }
          if (name === "delete_local_resources") {
            const deleted: string[] = [];
            for (const group of args?.groups as { resourceType: string; fileNames: string[] }[]) {
              const key = localResourceKey({ ...args, resourceType: group.resourceType });
              const files = localResourceSets.get(key) ?? [];
              const removeSet = new Set(group.fileNames);
              deleted.push(...files.filter(file => removeSet.has(file.fileName)).map(file => file.fileName));
              localResourceSets.set(key, files.filter(file => !removeSet.has(file.fileName)));
            }
            return { deleted };
          }
          if (name === "import_local_resources") {
            const paths = Array.isArray(args?.paths) ? args.paths.map(String) : [];
            const added: LocalResource[] = paths.map((rawPath) => {
              const fileName = rawPath.split(/[\\/]/).filter(Boolean).pop() ?? rawPath;
              const nameOnly = fileName.replace(/\.(jar|zip)$/i, "");
              return { name: nameOnly, fileName, path: rawPath, enabled: true, size: 4096, modifiedMs: Date.now() };
            });
            for (const item of added) {
              // "auto" sorts each file by what it is, as the launcher does.
              const resourceType = args?.resourceType === "auto"
                ? /\.jar$/i.test(item.fileName) ? "mod" : "resourcepack" : args?.resourceType;
              const key = localResourceKey({ ...args, resourceType });
              localResourceSets.set(key, [...(localResourceSets.get(key) ?? []), item]);
            }
            return added.map((item) => ({ fileName: item.fileName, path: item.path, sizeBytes: item.size }));
          }
          if (name === "import_modpack") {
            const name = String(args?.name || "Dropped Pack");
            const imported = {
              ...instances[0],
              id: `fixture-pack-${instances.length + 1}`,
              name,
              versionId: "1.21.1",
              loader: "fabric",
              loaderVersion: "0.16.10",
              kind: "version" as const,
              gameFolder: config.gameDirectory,
              isolated: true,
              hidden: false,
            };
            instances.push(imported);
            return { instance: structuredClone(imported), warnings: [] };
          }
          if (name === "read_skin_preview") {
            return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
          }
          if (name === "check_network_environment") {
            return {
              checkedAt: "2026-11-25T08:00:00Z",
              ipv4: {
                available: true,
                localIp: "192.168.1.25",
                publicIp: "198.51.100.42",
                localPort: 50000,
                mappedPort: 61234,
                probesSucceeded: 2,
                rttMs: 22,
              },
              ipv6: {
                status: "globalPublic",
                localIp: "2409:8a00:1234::42",
                publicIp: "2409:8a00:1234::42",
                mappedPort: 50001,
                probesSucceeded: 2,
                rttMs: 18,
              },
              natType: "endpointIndependent",
              cgnatSuspected: false,
              directConnectIpv4: "198.51.100.42:25565",
              directConnectIpv6: "[2409:8a00:1234::42]:25565",
              stunHostsQueried: ["stun.cloudflare.com:3478", "stun.miwifi.com:3478"],
              advice: [
                { code: "ipv6DirectReady", severity: "good" },
                { code: "ipv4ConeForward", severity: "info" },
              ],
            };
          }
          if ([
            "get_assistant_status", "list_assistant_profiles", "edit_assistant_profile",
            "list_assistant_models", "test_assistant_connection", "open_assistant_session",
            "assistant_chat", "assistant_wake", "resume_assistant_turn", "retry_assistant_answer",
            "get_assistant_reasoning", "cancel_assistant_session",
          ].includes(name)) return lumen(name, args);
          if (name === "start_mcp_server") {
            mcpPort = Number(args?.port ?? config.assistantMcpPort) || 25590;
            mcpRunning = true;
            return {
              running: true,
              port: mcpPort,
              url: `http://127.0.0.1:${mcpPort}/mcp`,
              tokenMasked: `********${mcpToken.slice(-6)}`,
            };
          }
          if (name === "stop_mcp_server") {
            mcpRunning = false;
            return { running: false, port: config.assistantMcpPort, url: null, tokenMasked: null };
          }
          if (name === "rotate_mcp_token") {
            mcpToken = `synthetic-mcp-token-${Date.now().toString().slice(-6)}`;
            return {
              running: mcpRunning,
              port: mcpPort,
              url: mcpRunning ? `http://127.0.0.1:${mcpPort}/mcp` : null,
              tokenMasked: mcpRunning ? `********${mcpToken.slice(-6)}` : null,
            };
          }
          if (name === "get_mcp_token") {
            return mcpRunning ? mcpToken : null;
          }
          if (name === "inspect_launcher_source") {
            const path = String(args?.path ?? "");
            const label = path.split(/[\\/]/).filter(Boolean).pop() ?? path;
            return {
              path,
              kind: "gameFolder",
              label,
              gameDataPath: path,
              gameVersion: null,
              loader: null,
              loaderVersion: null,
              versionCount: 1,
              empty: false,
              requiresVersion: false,
              importable: true,
              warnings: [],
            };
          }
          if (name === "check_modpack_update") {
            return { managed: false, reason: "noLock", newer: [], currentMissing: false, includeOptional: false };
          }
          // These concrete query fixtures deliberately represent empty records.
          if ([
            "list_launcher_sources", "list_modpack_versions", "list_resource_update_history",
            "list_screenshots", "list_servers", "list_worlds", "list_quick_play_worlds", "list_world_datapacks", "read_managed_server_logs",
          ].includes(name)) return [];
          throw new Error(`Unhandled launcher fixture IPC: ${name}`);
        },
      },
    });
  }, { options, routes, defaults: DEFAULT_BASE_URL, appearanceKeys: [...appearanceFields, "customBackground"] as const, appVersion: packageJson.version });
}
