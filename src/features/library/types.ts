import type { Instance, PatchedLwjglDisclosure } from "../../lib/launcher";
import type { Loader, LoaderVersion } from "../../lib/loaderTypes";

export type { Loader, LoaderVersion };

export type InstanceTab = "overview" | "content" | "worlds" | "logs" | "settings";
export type ResourceKind = "mod" | "resourcepack" | "shader";
export type ResourceView = "files" | "updates" | "history";

export interface LocalModMetadata {
  loader: "fabric" | "quilt" | "forge" | "neoforge" | "legacyForge";
  modId: string;
  name: string;
  version: string;
  description: string;
  authors: string[];
  hasIcon: boolean;
  dependencies: { id: string; kind: "required" | "optional" | "incompatible"; range: string }[];
  additionalMods: number;
}

export interface LocalResource {
  /** Set when the workspace loads several resource folders at once. */
  kind?: ResourceKind;
  metadata?: LocalModMetadata;
  name: string;
  fileName: string;
  path: string;
  enabled: boolean;
  size: number;
  modifiedMs?: number;
}
export interface ResourceUpdate {
  /** The folder the update belongs to when all three are checked together. */
  kind?: ResourceKind;
  fileName: string;
  name: string;
  currentVersion: string;
  newVersion: string;
  projectId: string;
  newVersionId: string;
  enabled: boolean;
  source: "modrinth" | "curseforge";
  /** CurseForge file id of the new version (CurseForge rows only). */
  newFileId?: number;
  /** The author forbids third-party downloads: the user must download it by hand. */
  manualOnly?: boolean;
  /** https://www.curseforge.com/... project page, present on manualOnly rows. */
  projectUrl?: string;
}
export interface ResourceUpdateCheck {
  updates: ResourceUpdate[];
  /** True when no CurseForge API key is configured, so CurseForge files were not checked. */
  curseforgeSkipped: boolean;
  /** CurseForge could not be checked (network or service failure); `updates` still holds the Modrinth rows. */
  curseforgeError?: string;
  /** At least one project reached the file page limit before the scan could conclude. */
  curseforgeIncomplete?: boolean;
  /** Modrinth could not be checked in full; CurseForge still checked every file Modrinth did not identify. */
  modrinthError?: string;
}
export interface ResourceHistoryItem {
  name: string;
  fileName: string;
  undone: boolean;
  shared: boolean;
}
export interface ResourceHistory {
  items?: ResourceHistoryItem[];
  /** The folder the history entry belongs to when all three are loaded together. */
  kind?: ResourceKind;
  updateId: string;
  name: string;
  createdAt: string;
  status: string;
  projects: string[];
  canRecover: boolean;
  /** What the files kept for undoing it take. */
  sizeBytes?: number;
}
export interface ClearedHistory {
  removed: number;
  freedBytes: number;
}
export interface RollbackResult {
  updateId: string;
  restoredFiles: number;
  status: string;
}
export interface World {
  folderName: string;
  name: string;
  lastPlayed?: number | null;
  gameMode?: string | null;
  hardcore: boolean;
  versionName?: string | null;
  dataVersion?: number | null;
  sizeBytes: number;
  iconDataUrl?: string | null;
  error?: string | null;
  warning?: string | null;
}
export interface Screenshot {
  fileName: string;
  sizeBytes: number;
  modifiedAt?: string | null;
}
export interface Preview {
  fileName: string;
  dataUrl: string;
}
export interface InstanceBackup {
  id: string;
  loaderSwitch?: boolean;
  instanceId: string;
  versionId: string;
  createdAt: string;
  path: string;
  size: number;
}
export interface BackupRecoveryPaths {
  currentDirectory: string;
  previousDirectory?: string | null;
  restoredDirectory?: string | null;
  previousBackupId?: string | null;
  /** Which operation left the pending recovery record; absent old records are backup restores. */
  kind?: "backup" | "packUpdate";
}
export interface InstanceBackupList {
  backups: InstanceBackup[];
  warnings: { fileName: string; reason: "invalid" | "wrongInstance" | "unreadable" }[];
  recovery: BackupRecoveryPaths | null;
}
export interface RestoreInstanceBackupResult {
  instance: Instance;
  previousBackup: InstanceBackup | null;
  previousDirectory: string | null;
}
export interface RecoverInstanceRestoreResult {
  instance: Instance;
  preservedDirectory: string | null;
  previousBackup: InstanceBackup | null;
}
export type DiagnosisKind = "memory" | "java" | "mods" | "graphics" | "directory" | "unknown" | "empty";

/** What the launcher's own rules read out of the log, the crash report or Java's output. */
export interface CrashFinding {
  cause: string;
  /** The mod, file, option or library to look at. */
  subject?: string;
  /** Its file in the mods folder, or a path inside the game folder. */
  file?: string;
  /** A version or another short value. */
  detail?: string;
  /** Lines copied from the loader. */
  items?: string[];
}

/** The start it read used Voxelight's patched lwjgl.dll when patchedLwjgl is set. */
export interface Diagnosis extends PatchedLwjglDisclosure {
  kind: DiagnosisKind;
  /** The text that explains it, in `library:diagnosis`. */
  topic: string;
  /** Missing when no rule is sure of the cause. */
  finding?: CrashFinding;
  reviewHash: string;
  logPath?: string | null;
  excerpt: string;
}
export type GameLogLevel = "error" | "warn" | "info" | "debug" | "other";
export interface GameLogLine {
  time: string | null;
  thread: string | null;
  level: GameLogLevel;
  message: string;
}
export interface GameLog {
  path: string | null;
  lines: GameLogLine[];
  truncated: boolean;
}
export interface LoaderResult {
  versionId: string;
  loader: string;
  loaderVersion: string;
  /** The backup taken before an OptiFine import switched an instance. */
  backupId?: string | null;
}
export interface PackResult {
  instance: Instance;
  warnings: string[];
}
export interface ModpackVersion {
  id: string;
  name: string;
  versionNumber: string;
  gameVersions: string[];
  loaders: string[];
  datePublished: string;
}
export interface ModpackUpdateCheck {
  managed: boolean;
  /** Why it is not managed: no lock file, an old lock, a lock without its source, or a lock that cannot be read. */
  reason?: "noLock" | "legacyLock" | "noSource" | "invalidLock";
  current?: { versionId: string; versionNumber: string };
  /** Newer versions of the same pack, newest first (the existing ModpackVersion type above). */
  newer: ModpackVersion[];
  /** The installed version is no longer listed on its platform. */
  currentMissing: boolean;
  /** Whether the installed version included optional files (from its lock; false when not managed). */
  includeOptional: boolean;
}
export type PackConflictReason = "userModified" | "userDeleted" | "userAdded" | "userModifiedRemovedUpstream";
export interface PackUpdatePlan {
  from: { versionId: string; versionNumber: string };
  to: { versionId: string; versionNumber: string };
  add: number;
  replace: number;
  remove: number;
  unchanged: number;
  /** Paths where the user's change and the new version disagree; the default is to keep the user's file. */
  conflicts: { path: string; reason: PackConflictReason; action: "add" | "replace" | "remove"; downloadBytes: number }[];
  /** Files the new version dropped that the user had disabled or deleted: that choice does not carry over to renamed files. */
  droppedIntents: string[];
  /** Files the user changed or deleted that the new version leaves as the installed version had them; kept as the user has them. Sorted paths. */
  kept: string[];
  /** Optional files on disk that the plan removes because optional files are not included. Sorted paths. */
  optionalRemoved: string[];
  /** Files the new version needs that CurseForge does not let the launcher download. Absent on older plans. */
  /** `target` is where to put the file (`.disabled` kept); `path` is the plan path. */
  manual?: { path: string; target: string; projectUrl: string; conflict: boolean }[];
  /** Paths left alone on purpose (saves, logs, screenshots, launcher files). */
  skipped: string[];
  dependencyChange: { from: Record<string, string>; to: Record<string, string> } | null;
  downloadBytes: number;
  includeOptional: boolean;
  fingerprint: string;
}
export interface PackUpdateResult {
  instance: Instance;
  previousBackup: InstanceBackup | null;
  /** The old directory, kept because it changed while the update ran. */
  previousDirectory?: string | null;
}
