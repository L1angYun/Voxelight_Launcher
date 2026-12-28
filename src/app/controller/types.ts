import type { LaunchProgress } from "../../lib/launchProgress";
import type {
  Account,
  AppearancePatch,
  Bootstrap,
  Config,
  InstalledVersion,
  Instance,
  LogEntry,
  Progress,
  RunningGame,
  VersionManifest,
} from "../../lib/launcher";
import type { LauncherError } from "../../lib/errors";
import type { useAccountSkin } from "../../lib/accountSkin";

export interface LauncherNotice {
  kind: "info" | "success" | "warning" | "error";
  code: string;
  params?: Record<string, unknown>;
  error?: LauncherError;
  /** A successful retry may withdraw only the error with this same key. */
  retryKey?: string;
}

export interface LauncherContextValue {
  /** A native bootstrap snapshot has arrived; defaults alone are not user preferences. */
  bootstrapped: boolean;
  /** Only the initial bootstrap has failed; regular reloads keep usable pages. */
  bootstrapFailed?: boolean;
  data: Bootstrap;
  config: Config;
  manifest: VersionManifest | null;
  activeAccount?: Account;
  accountAppearance: ReturnType<typeof useAccountSkin>;
  selectedInstance?: Instance;
  selectedVersion?: InstalledVersion;
  selectedVersionId: string;
  selectedRunningGame?: RunningGame;
  running: RunningGame[];
  /** An empty list is inconclusive until the initial game snapshot arrives. */
  loadingGames?: boolean;
  /** The last game seen for this log, even if it has already exited. */
  lastGameId?(versionId: string, instanceId?: string): string | undefined;
  preparing: boolean;
  startingAgain?: boolean;
  /** The instance whose launch is being prepared, whatever is selected meanwhile. */
  preparingInstanceId?: string;
  /** The last preparation error survives progress cleanup until the next attempt. */
  failedLaunch?: { instanceId: string; stage: string };
  progress: LaunchProgress | null;
  resourceProgress: Progress | null;
  logs: LogEntry[];
  busy: string;
  notice: LauncherNotice | null;
  /** The last game this launcher started, whichever instance it belongs to. */
  gamePid?: number;
  lastLaunchedGameId?: string;
  /** A clean game exit, distinct from a stop or a temporarily empty game list. */
  lastCleanExit?: { gameId: string; instanceId: string };
  /** The last started game's pid only while it belongs to the selected instance, so
      switching to another instance while one runs offers Launch for that one. */
  selectedGamePid?: number;
  reload(): Promise<void>;
  /**
   * Reads everything again after a change that already succeeded. A failure
   * becomes a notice with Retry and resolves false, so it never reads as a
   * failure of the change itself.
   */
  refresh(): Promise<boolean>;
  saveConfig(next: Config, options?: { appearancePatch: AppearancePatch } | { preserveAppearance: true }): Promise<Config>;
  /** Records the completed tour release without touching the rest of the config. */
  setTourCompleted(completed: boolean): Promise<Config>;
  /** Records that the player was told about the patched lwjgl.dll, and nothing else. */
  markPatchedLwjglNoticeShown?(): Promise<Config>;
  /** Preview appearance and optionally publish update preferences already saved by the backend. */
  setConfig(next: Config, options?: { persistedUpdates: true }): void;
  selectInstance(id?: string): void;
  /** Selects a game version for non-launch surfaces such as resource targets. */
  selectVersion(id: string): void;
  /** Call before long work; the returned check is true while nobody picked something else. */
  watchSelection(): () => boolean;
  launch(instanceId?: string, world?: { folderName: string; snapshot: string }): Promise<void>;
  /** Joins a server with exactly this instance (the one whose server list was shown). */
  launchMultiplayer(instanceId: string, serverAddress: string): Promise<void>;
  /** Stops this instance's game, or without one the selected instance's (else the last launched) game. */
  stop(instanceId?: string): Promise<void>;
  cancelPreparation(): Promise<void>;
  run<T>(labelKey: string, action: () => Promise<T>, retryKey?: string): Promise<T | undefined>;
  dismissNotice(): void;
}
