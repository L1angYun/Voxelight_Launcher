import { invoke, isTauri } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import type { WorldMaterial, WorldSceneId, WorldWeather } from "../components/world/types";
import { DEFAULT_ACCENT } from "../design/accent";
import { LauncherError, normalizeError } from "./errors";
import type { WeatherPlace } from "./localWeather";

export type DefaultSkinId = "steve" | "alex";
export type EffectsLevel = "lite" | "full";
export type AccentSource = "voxelight" | "system" | "custom";
export type ResourceSource = "modrinth" | "curseforge";

export interface SystemAppearance {
  accentColor: string;
  animationsEnabled: boolean;
  advancedEffectsEnabled: boolean;
  locale: string;
}

export interface MemoryOverview {
  totalMb: number | null;
  availableMb: number | null;
  /** Null when automatic memory cannot read the mods folder or system memory; the launch then uses `fallbackMb`. */
  recommendedMb: number | null;
  effectiveMode: string;
  modCount: number | null;
  automaticInputsReadable?: boolean;
  fallbackMb?: number;
}

export interface DetectedProxy {
  scheme: "http" | "https";
  host: string;
  port: number;
  source: "windowsSystem" | "environment" | "localPort";
  label: string;
  url: string;
}

export interface LocalProxyReport {
  systemProxy: DetectedProxy | null;
  autoConfigUrl: string | null;
  candidates: DetectedProxy[];
}

export interface GameFolder {
  path: string;
  label: string;
  active: boolean;
  available?: boolean;
}

export interface Config {
  gameDirectory: string;
  gameFolders: GameFolder[];
  javaPath: string;
  maxMemoryMb: number;
  memoryMode: "auto" | "manual";
  minMemoryMb?: number | null;
  jvmArguments: string;
  versionIsolation: boolean;
  theme: "dark" | "light" | "system";
  downloadConcurrency: number;
  microsoftClientId: string;
  downloadLimitKib: number;
  downloadSource: string;
  proxyMode: string;
  proxyScheme: string;
  proxyHost: string;
  proxyPort: number;
  gameProxyMode: string;
  screenWidth: number;
  screenHeight: number;
  language: string;
  accentColor: string;
  effects: EffectsLevel;
  worldScene: WorldSceneId;
  worldMaterial: WorldMaterial;
  /** "local" follows the weather outside. */
  worldWeather?: WorldWeather | "local";
  /** The town whose weather "local" shows. Without one, Windows says where this computer is. */
  weatherPlace?: WeatherPlace | null;
  accentSource: AccentSource;
  soundEnabled: boolean;
  notificationsEnabled: boolean;
  customBackground?: string | null;
  ambientLightEnabled: boolean;
  ambientLightIntensity: number;
  backgroundBlur: number;
  backgroundDim: number;
  backgroundDrift: boolean;
  /** Keep the 3D world running over a chosen background image. */
  backgroundWorld: boolean;
  javaAutoDownload: boolean;
  usePatchedLwjgl: boolean;
  /** Set only by markPatchedLwjglNoticeShown after the disclosure is displayed. */
  patchedLwjglNoticeShown: boolean;
  defaultSkin: DefaultSkinId;
  checkForUpdates: boolean;
  updateSource: "auto" | "github" | "gitee";
  updateChannel: "auto" | "stable" | "beta";
  tourCompleted?: boolean;
  /** Missing on 0.7 profiles. Only the dedicated tour command advances this value. */
  tourVersion?: string | null;
  assistant?: import("./assistantTypes").AssistantConfigV2;
  assistantProvider: "openai" | "anthropic";
  assistantBaseUrl: string;
  assistantModel: string;
  assistantPermission: "readOnly" | "controlled" | "fullAccess";
  assistantMcpPort: number;
  assistantProactive: boolean;
}
type AppearanceField = typeof appearanceFields[number];
export const appearanceFields = [
  "theme", "language", "effects", "worldScene", "worldMaterial", "worldWeather", "weatherPlace",
  "accentSource", "accentColor", "soundEnabled", "notificationsEnabled", "defaultSkin",
  "ambientLightEnabled", "ambientLightIntensity", "backgroundBlur",
  "backgroundDim", "backgroundDrift", "backgroundWorld",
] as const satisfies ReadonlyArray<keyof Config>;
export type AppearancePatch = Partial<Pick<Config, AppearanceField>>;

function sameGameFolders(left: GameFolder[] | undefined, right: GameFolder[] | undefined): boolean {
  if (left === right) return true;
  if (!left || !right || left.length !== right.length) return false;
  return left.every((folder, index) => {
    const other = right[index];
    return folder.path === other.path && folder.label === other.label && folder.active === other.active;
  });
}

function samePlace(left: Config["weatherPlace"], right: Config["weatherPlace"]): boolean {
  return left === right || Boolean(left && right
    && left.name === right.name && left.latitude === right.latitude && left.longitude === right.longitude);
}

/**
 * Compare editable config fields. Editors rebuild gameFolders on every
 * change and every save answers with a new weatherPlace, so compare what is in them.
 */
export function sameConfigValue<Key extends keyof Config>(key: Key, left: Config[Key], right: Config[Key]): boolean {
  if (key === "gameFolders") return sameGameFolders(left as GameFolder[] | undefined, right as GameFolder[] | undefined);
  if (key === "weatherPlace") return samePlace(left as Config["weatherPlace"], right as Config["weatherPlace"]);
  return Object.is(left, right);
}

export function configChanges(base: Config, next: Config): Partial<Config> {
  // Profile revisions come from Rust. Overlaying the old snapshot after a
  // save would send a stale revision on the next edit or key operation.
  return Object.fromEntries((Object.keys(next) as (keyof Config)[])
    .filter(key => key !== "assistant" && key !== "tourCompleted" && key !== "tourVersion"
      && !sameConfigValue(key, base[key], next[key]))
    .map(key => [key, next[key]]));
}

export interface Account {
  id: string;
  username: string;
  uuid: string;
  type: string;
  isSelected: boolean;
  expiresAt?: number | null;
  skinUrl?: string | null;
  skinModel?: string | null;
  authlibServer?: string | null;
}
export interface Instance {
  id: string;
  name: string;
  versionId: string;
  gameDirectory: string;
  createdAt: string;
  lastPlayed?: string;
  lastPatchedLwjgl?: PatchedLwjgl;
  failedPatchedLwjglSha256?: string;
  category: string;
  iconPath?: string | null;
  notes: string;
  maxMemoryMb?: number | null;
  memoryMode?: "auto" | "manual" | null;
  minMemoryMb?: number | null;
  javaPath?: string | null;
  jvmArguments?: string | null;
  gameProxyMode?: string | null;
  screenWidth?: number | null;
  screenHeight?: number | null;
  totalPlayTime: number;
  /** Seconds played per local date (`YYYY-MM-DD`); the launcher keeps 56 days. */
  playDays?: Record<string, number>;
  loader: string;
  loaderVersion: string;
  /** "version" for a standard folder under <game folder>/versions/<name>/; empty for legacy managed records. */
  kind?: "version" | "managed" | "";
  gameFolder?: string;
  isolated?: boolean;
  hidden?: boolean;
  folderMissingSince?: string | null;
  /** Stable reason code when the folder exists but cannot launch. */
  issue?: string | null;
  derivedFrom?: string | null;
}
export interface InstalledVersion {
  id: string;
  type: string;
  installed: boolean;
  launchable: boolean;
  reason?: string;
  reasonCode?: string;
  javaMajor?: number;
}
export interface LaunchResult {
  gameId: string;
  pid: number;
}
export interface GameStopResult {
  status: "stopped" | "forceRequired" | "declined";
}
export interface PatchedLwjgl {
  version: string;
  sha256: string;
}
export interface PatchedLwjglInfo {
  dataFolder: string;
  sourceUrl: string;
  versions: {
    version: string;
    minecraft: string[];
    originalSha256: string;
    patchedSha256: string;
  }[];
}
export interface PatchedLwjglFailureNotice {
  code: "patchedLwjglLoadFailed";
  params: PatchedLwjgl & { instanceId: string; persisted: boolean };
}
/** Payload of launcher://game-exit. */
export interface GameExitEvent {
  gameId: string;
  pid: number;
  code: number | null;
  requestedStop: boolean;
  hint?: string;
  notice?: PatchedLwjglFailureNotice;
  output?: GameOutputStatus;
}
/** Included in a running-game record and in crash analysis for that launch. */
export interface PatchedLwjglDisclosure {
  patchedLwjgl?: PatchedLwjgl;
}
export interface RunningGame extends PatchedLwjglDisclosure {
  gameId: string;
  pid: number;
  versionId: string;
  instanceId?: string | null;
  gameDirectory?: string;
  startedAt?: string;
}
export interface RemoteVersion {
  id: string;
  type: string;
  releaseTime: string;
  url: string;
}
export interface VersionManifest {
  latestRelease: string;
  latestSnapshot: string;
  versions: RemoteVersion[];
}
export interface JavaRuntime {
  path: string;
  version: string;
  major: number;
  is64bit: boolean;
}
export interface Bootstrap {
  config: Config;
  accounts: Account[];
  instances: Instance[];
  installedVersions: InstalledVersion[];
  capabilities: Record<string, unknown>;
  storage?: {
    activeDirectory: string;
    recovery: null | {
      reason: "unavailable" | "corrupt" | "newerSchema";
      primaryDirectory: string | null;
      primaryStatePath: string | null;
      primaryStateRetained: boolean;
    };
  };
}
export interface Progress {
  taskId: string;
  operation: string;
  stage: string;
  completed: number;
  total: number;
  bytesCompleted: number;
  bytesTotal: number;
  message: string;
  versionId: string;
}
export interface GameOutputStatus {
  skipped?: number;
  pageFailed?: boolean;
  fileFailed?: boolean;
  truncated?: boolean;
}
export interface GameLogBatch {
  gameId: string;
  sequence: number;
  lines: LogEntry[];
  skipped: number;
  gap?: boolean;
  discard?: boolean;
}

export function acknowledgeGameLog(gameId: string, sequence: number) {
  if (desktop) void emitTo("main", "launcher://log-ack", { gameId, sequence }).catch(error => {
    console.error("[voxelight] could not acknowledge game output", error);
  });
}

export interface LogEntry {
  output?: GameOutputStatus;
  gameId?: string;
  level: string;
  message: string;
  timestamp: string;
}

export const desktop = isTauri();
/**
 * Commands whose backend wrapper takes a requestId and runs once per id.
 * Keep this list in step with the commands that take `request_id` in Rust.
 */
export const requestGuardedCommands: ReadonlySet<string> = new Set([
  "apply_modpack_update",
  "assistant_chat",
  "assistant_wake",
  "backup_instance",
  "backup_world",
  "begin_microsoft_login",
  "bootstrap",
  "change_instance_loader",
  "check_launcher_update",
  "check_resource_updates",
  "clear_download_history",
  "clear_resource_update_history",
  "clear_unfinished_downloads",
  "convert_managed_instance",
  "copy_instance",
  "create_game_instance",
  "create_instance_for_resource",
  "create_managed_server",
  "delete_instance",
  "delete_local_resources",
  "delete_world_datapack",
  "dismiss_launcher_suggestion",
  "download_launcher_update",
  "export_instance_zip",
  "export_modrinth_modpack",
  "get_default_skin",
  "get_player_profile",
  "import_launcher_config",
  "import_launcher_instance",
  "import_local_resources",
  "import_managed_server",
  "import_modpack",
  "import_world",
  "import_world_datapacks",
  "install_curseforge_modpack",
  "install_curseforge_resource",
  "install_java",
  "install_launcher_update_and_exit",
  "install_loader",
  "install_modrinth_modpack",
  "install_optifine_installer",
  "install_resource",
  "install_version",
  "launch_game",
  "list_loader_versions",
  "list_versions",
  "login_authlib",
  "open_folder",
  "open_game_folder",
  "plan_modpack_update",
  "plan_modrinth_export",
  "poll_microsoft_login",
  "queue_install",
  "recover_instance_restore",
  "recover_resource_update",
  "refresh_account",
  "remove_game_folder_settings",
  "remove_server",
  "reset_account_skin",
  "reset_launcher_state",
  "reserve_launch_task",
  "reserve_resource_task",
  "resolve_resource_targets",
  "restore_instance_backup",
  "resume_assistant_turn",
  "retry_assistant_answer",
  "retry_download_task",
  "retry_failed_downloads",
  "rollback_resource_update",
  "save_config",
  "save_server",
  "scan_versions",
  "select_account_cape",
  "select_authlib_profile",
  "send_managed_server_command",
  "set_instance_isolation",
  "set_managed_server_eula",
  "start_managed_server",
  "start_mcp_server",
  "start_microsoft_login",
  "stop_game",
  "stop_managed_server",
  "toggle_resource",
  "toggle_world_datapack",
  "update_instance",
  "update_managed_server",
  "update_resource",
  "update_resources",
  "upload_account_skin",
]);
export async function command<T>(
  name: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (!desktop)
    throw new LauncherError(
      "desktop.required",
      {},
      "请使用桌面版执行此操作。浏览器预览无法访问本地游戏文件。",
    );
  try {
    const payload = requestGuardedCommands.has(name)
      ? { ...args, requestId: crypto.randomUUID() }
      : args;
    return await invoke<T>(name, payload);
  } catch (error) {
    throw normalizeError(error);
  }
}
export const getPatchedLwjglInfo = () => command<PatchedLwjglInfo>("get_patched_lwjgl_info");
export const markPatchedLwjglNoticeShown = () => command<Config>("mark_patched_lwjgl_notice_shown");
/** Subscribe to a native event. A failed registration is logged and resolves to a no-op disposer. */
export function events<T>(name: string, callback: (value: T) => void): Promise<() => void> {
  return desktop
    ? listen<T>(name, (event) => callback(event.payload)).catch((error) => {
        console.error(`[voxelight] could not listen to ${name}`, error);
        return () => {};
      })
    : Promise.resolve(() => {});
}
export const defaults: Config = {
  gameDirectory: "",
  gameFolders: [],
  javaPath: "",
  maxMemoryMb: 4096,
  memoryMode: "auto",
  minMemoryMb: null,
  jvmArguments: "-XX:+UseG1GC",
  versionIsolation: true,
  theme: "system",
  downloadConcurrency: 8,
  microsoftClientId: "",
  downloadLimitKib: 0,
  downloadSource: "official",
  proxyMode: "system",
  proxyScheme: "http",
  proxyHost: "",
  proxyPort: 0,
  gameProxyMode: "system",
  screenWidth: 1280,
  screenHeight: 720,
  language: "system",
  accentColor: DEFAULT_ACCENT,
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
  usePatchedLwjgl: true,
  patchedLwjglNoticeShown: false,
  defaultSkin: "steve",
  checkForUpdates: true,
  updateSource: "auto",
  updateChannel: "auto",
  tourCompleted: false,
  tourVersion: null,
  assistantProvider: "openai",
  assistantBaseUrl: "",
  assistantModel: "",
  assistantPermission: "readOnly",
  assistantMcpPort: 25590,
  assistantProactive: true,
};

/**
 * Fills the fields a config snapshot leaves out with their defaults. A snapshot
 * without `memoryMode` predates automatic memory: the backend reads it as manual
 * (`legacy_memory_mode`), so it stays manual here too instead of taking the
 * fresh-install `auto` default, which would also lock its maximum memory.
 */
export function withConfigDefaults(config: Partial<Config>): Config {
  return { ...defaults, ...config, memoryMode: config.memoryMode ?? "manual" };
}

export interface ResourceProject {
  project_id: string;
  slug: string;
  title: string;
  description: string;
  icon_url: string | null;
  downloads: number;
  author: string;
  project_type: string;
  versions: string[];
  categories?: string[];
  loaders?: string[];
  /** Loader declarations grouped by game version when the source supplies file data. */
  loaders_by_version?: Record<string, string[]>;
  /** Index-only pairs without an available client file in the search response. */
  indexed_loaders_by_version?: Record<string, string[]>;
  external_url?: string;
}
