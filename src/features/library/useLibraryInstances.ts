import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useToast } from "../../components/ui/ToastProvider";
import { useViewState } from "../../app/viewState";
import type { LauncherContextValue } from "../../app/controller/types";
import {
  command,
  type Config,
  type Instance,
  type RunningGame,
} from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import { errorText } from "../../lib/formatters";
import { instancesInGameFolder, sameGameFolderPath } from "../../lib/gameFolders";
import { loaderFamily, loaderFamilyForVersionDirectory } from "../../lib/instanceLoader";
import { baseGameVersion } from "../../lib/instanceVersion";
import { APRIL_FOOLS_IDS, compareVersionIds } from "../../lib/versionCatalog";

/** How many cards a folder lists before "Show more". */
export const LIBRARY_BATCH = 48;

export type LibraryView = "grid" | "list";
export type LibrarySort = "recent" | "name" | "version";
export type LibraryGroupBy = "category" | "loader" | "none";
/** In the rail's order. */
export const LIBRARY_FILTERS = ["all", "running", "attention", "recent"] as const;
export type LibraryFilter = typeof LIBRARY_FILTERS[number];

export interface GameFolderCount {
  path: string;
  instances: number;
  available: boolean;
}

export interface LibraryFolderRow {
  path: string;
  label: string;
  name: string;
  /** The path as shown under the name, one line. */
  detail: string;
  count?: number;
  available: boolean;
  current: boolean;
  builtIn: boolean;
  official: boolean;
}

export interface LibraryGroup {
  id: string;
  label: string;
  instances: Instance[];
}

export interface LibraryStrip {
  kind: "preparing" | "running";
  instance?: Instance;
  name: string;
  startedAt?: string;
}

const OFFICIAL_FOLDER = /[\\/]appdata[\\/]roaming[\\/]\.minecraft[\\/]?$/i;
/** Session memory of rows first seen as built-ins, so a rename can offer "Restore name". */
const builtInPaths = new Set<string>();

export function normalizeFolderKey(path: string): string {
  return path.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
}

export function isOfficialFolderPath(path: string): boolean {
  return OFFICIAL_FOLDER.test(path.trim());
}

export function folderNameFromPath(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

/** The display name of a configured folder, before the user renames it. */
export function folderDisplayName(path: string, label: string, t: TFunction): string {
  const named = label.trim();
  if (named) return named;
  return isOfficialFolderPath(path)
    ? t("library:folderBuiltIn.official")
    : t("library:folderBuiltIn.voxelight");
}

/**
 * One row per configured folder, in saved order. The count comes from the
 * backend because bootstrap only returns the current folder's instances.
 * A row whose label is empty (or that was first seen that way) is built in and
 * offers "Restore name" after a rename. The active folder is marked, not moved.
 */
export function buildLibraryFolders(
  config: Pick<Config, "gameDirectory" | "gameFolders">,
  counts: ReadonlyMap<string, GameFolderCount>,
  instances: readonly Instance[],
  t: TFunction,
): LibraryFolderRow[] {
  const configured = (config.gameFolders ?? []).filter((folder) => folder.path.trim());
  const rows: LibraryFolderRow[] = [];
  for (const folder of configured) {
    const key = normalizeFolderKey(folder.path);
    if (rows.some((row) => normalizeFolderKey(row.path) === key)) continue;
    const official = isOfficialFolderPath(folder.path);
    const current = sameGameFolderPath(folder.path, config.gameDirectory);
    const builtIn = official || folder.label.trim() === "" || builtInPaths.has(key);
    if (official || folder.label.trim() === "") builtInPaths.add(key);
    rows.push({
      path: folder.path,
      label: folder.label,
      name: folderDisplayName(folder.path, folder.label, t),
      detail: folder.path,
      count: counts.get(key)?.instances,
      // The open folder's list was read with it: while that says the drive is
      // away, a newer count alone would show an empty folder.
      available: current && folder.available === false ? false : counts.get(key)?.available ?? folder.available ?? true,
      current,
      builtIn,
      official,
    });
  }
  if (
    config.gameDirectory &&
    !rows.some((row) => sameGameFolderPath(row.path, config.gameDirectory))
  ) {
    const path = config.gameDirectory;
    rows.push({
      path,
      label: "",
      name: folderDisplayName(path, "", t),
      detail: path,
      count: instances.length,
      available: counts.get(normalizeFolderKey(path))?.available ?? true,
      current: true,
      builtIn: true,
      official: isOfficialFolderPath(path),
    });
  }
  // Bootstrap is authoritative for the folder that is actually open.
  return rows.map((row) =>
    row.current && row.count === undefined ? { ...row, count: instances.length } : row,
  );
}

/** The folder that becomes active when `removedPath` leaves a non-empty list. */
export function nextActiveFolder(
  folders: readonly { path: string }[],
  removedPath: string,
): string | undefined {
  const index = folders.findIndex((folder) => sameGameFolderPath(folder.path, removedPath));
  if (index < 0) return folders[0]?.path;
  return folders[index + 1]?.path ?? folders[index - 1]?.path;
}

export function moveFolder<T>(folders: readonly T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= folders.length || to >= folders.length) {
    return [...folders];
  }
  const next = [...folders];
  const [moved] = next.splice(from, 1);
  next.splice(to, 0, moved);
  return next;
}

export function pclVersionKind(versionId: string): "release" | "snapshot" | "old" | "aprilFools" {
  const id = versionId.trim();
  if (APRIL_FOOLS_IDS.has(id)) return "aprilFools";
  if (/^(?:rd-|c|inf-|a|b)\d/i.test(id) || /^old[_-]?(?:alpha|beta)/i.test(id)) return "old";
  if (/^\d{2}w\d{2}[a-z]$/i.test(id) || /(?:^|[-_])(?:snapshot|pre|prerelease|rc)(?:[-_]|$)/i.test(id)) {
    return "snapshot";
  }
  return "release";
}

export { baseGameVersion };

/** PCL's version line: version type and game version, then the loader. */
export function pclVersionLine(instance: Pick<Instance, "versionId" | "loader" | "loaderVersion">, t: TFunction): string {
  const kind = pclVersionKind(instance.versionId);
  const version = baseGameVersion(instance);
  const type = t(`library:pclVersion.${kind}`);
  const loader = !instance.loader || instance.loader === "vanilla"
    ? t("library:vanilla")
    : `${instance.loader}${instance.loaderVersion ? ` ${instance.loaderVersion}` : ""}`;
  return `${type} ${version} ${loader}`;
}

export function instanceGroupId(instance: Instance): string {
  const category = instance.category.trim().toLowerCase();
  if (["favorite", "favorites", "favourite", "收藏", "收藏夹"].includes(category)) return "favorites";
  if (pclVersionKind(instance.versionId) === "aprilFools") return "aprilFools";
  if (instance.issue) return "problems";
  const family = instance.loader
    ? loaderFamily(instance.loader)
    : loaderFamilyForVersionDirectory(instance.versionId);
  if (["fabric", "forge", "neoforge", "quilt", "optifine"].includes(family)) return family;
  const lastPlayed = instance.lastPlayed ? Date.parse(instance.lastPlayed) : Number.NaN;
  const stale = Number.isFinite(lastPlayed) && Date.now() - lastPlayed > 30 * 86_400_000;
  if (stale && instance.totalPlayTime > 0) return "lessUsed";
  return "regular";
}

export function matchesLibraryQuery(instance: Instance, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return [instance.name, instance.versionId, instance.loader, instance.category]
    .some((value) => value.toLowerCase().includes(needle));
}

const RECENT_WINDOW_MS = 14 * 86_400_000;

export function applyLibraryFilter(
  instances: readonly Instance[],
  filter: LibraryFilter,
  runningIds: ReadonlySet<string>,
  now = Date.now(),
): Instance[] {
  switch (filter) {
    case "running":
      return instances.filter((instance) => runningIds.has(instance.id));
    case "attention":
      return instances.filter((instance) => Boolean(instance.issue));
    case "recent":
      return instances.filter((instance) => {
        const played = instance.lastPlayed ? Date.parse(instance.lastPlayed) : Number.NaN;
        return Number.isFinite(played) && now - played <= RECENT_WINDOW_MS;
      });
    default:
      return [...instances];
  }
}

export function sortLibraryInstances(instances: readonly Instance[], sort: LibrarySort): Instance[] {
  return [...instances].sort((a, b) => {
    if (sort === "name") return a.name.localeCompare(b.name);
    if (sort === "version") {
      // Releases first, by the game version under a loader's profile id. Snapshots
      // and folder names do not compare with them, so they follow by their own id.
      const release = /^\d+(?:\.\d+)+$/;
      const left = baseGameVersion(a), right = baseGameVersion(b);
      const dotted = [left, right].map((id) => release.test(id));
      if (dotted[0] !== dotted[1]) return dotted[0] ? -1 : 1;
      return (dotted[0] ? compareVersionIds(left, right) : 0)
        || a.versionId.localeCompare(b.versionId, undefined, { numeric: true });
    }
    return (b.lastPlayed ?? b.createdAt).localeCompare(a.lastPlayed ?? a.createdAt);
  });
}

const CATEGORY_ORDER = [
  "favorites", "fabric", "forge", "neoforge", "quilt", "optifine",
  "regular", "lessUsed", "aprilFools", "problems",
] as const;

export function groupLabel(id: string, t: TFunction): string {
  switch (id) {
    case "favorites": return t("library:group.heading.favorites");
    case "fabric": return t("library:group.heading.fabric");
    case "forge": return t("library:group.heading.forge");
    case "neoforge": return t("library:group.heading.neoforge");
    case "quilt": return t("library:group.heading.quilt");
    case "optifine": return t("library:group.heading.optifine");
    case "regular": return t("library:group.heading.regular");
    case "lessUsed": return t("library:group.heading.lessUsed");
    case "aprilFools": return t("library:group.heading.aprilFools");
    case "problems": return t("library:group.heading.problems");
    default: return id;
  }
}

/** PCL order, empty groups hidden; "loader" keeps one group per loader and none merges all. */
export function groupLibraryInstances(
  instances: readonly Instance[],
  groupBy: LibraryGroupBy,
  t: TFunction,
): LibraryGroup[] {
  if (groupBy === "none") return [{ id: "all", label: "", instances: [...instances] }];
  const groups = new Map<string, Instance[]>();
  for (const instance of instances) {
    const id = groupBy === "loader"
      ? (instance.issue
          ? "problems"
          : loaderFamily(instance.loader || instance.versionId))
      : instanceGroupId(instance);
    const bucket = groups.get(id);
    if (bucket) bucket.push(instance);
    else groups.set(id, [instance]);
  }
  const loaderIds = ["fabric", "forge", "neoforge", "quilt", "optifine", "vanilla", "unknown", "problems"];
  const ordered = groupBy === "loader"
    ? loaderIds.flatMap((id) => {
        const bucket = groups.get(id);
        return bucket ? [[id, bucket] as const] : [];
      })
    : CATEGORY_ORDER.flatMap((id) => {
        const bucket = groups.get(id);
        return bucket ? [[id, bucket] as const] : [];
      });
  return ordered.map(([id, bucket]) => ({
    id,
    label: groupBy === "loader"
      ? (id === "vanilla" ? t("library:group.heading.regular")
        : id === "unknown" ? t("library:group.heading.other")
          : groupLabel(id, t))
      : groupLabel(id, t),
    instances: bucket,
  }));
}

export function formatElapsed(startedAt: string | undefined, now: number): string {
  if (!startedAt) return "";
  const started = Date.parse(startedAt);
  if (!Number.isFinite(started)) return "";
  const total = Math.max(0, Math.floor((now - started) / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const pad = (value: number) => String(value).padStart(2, "0");
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds)}` : `${pad(minutes)}:${pad(seconds)}`;
}

/** A download that is writing into the folder the launcher will install into. */
const FOLDER_WRITING_KINDS = new Set(["install", "loader", "instance-create", "modpack", "resource", "launch"]);
const LIVE_STATUSES = new Set(["queued", "running", "paused"]);

async function folderDownloadActive(): Promise<boolean> {
  try {
    const snapshot = await command<{
      tasks?: { kind?: string; status?: string }[];
    }>("list_download_tasks");
    return Boolean(snapshot?.tasks?.some((task) =>
      LIVE_STATUSES.has(task.status ?? "") && FOLDER_WRITING_KINDS.has(task.kind ?? "")));
  } catch {
    // The rail is never withheld because the queue could not be read.
    return false;
  }
}

export interface LibraryInstancesModel {
  folders: LibraryFolderRow[];
  countsKnown: boolean;
  busyPath: string | null;
  folderError: string | null;
  folderInstances: Instance[];
  visibleInstances: Instance[];
  groups: LibraryGroup[];
  filteredCount: number;
  totalCount: number;
  runningCount: number;
  runningIds: ReadonlySet<string>;
  strip: LibraryStrip | null;
  query: string;
  setQuery: (value: string) => void;
  sort: LibrarySort;
  setSort: (value: LibrarySort) => void;
  groupBy: LibraryGroupBy;
  setGroupBy: (value: LibraryGroupBy) => void;
  view: LibraryView;
  setView: (value: LibraryView) => void;
  filter: LibraryFilter;
  setFilter: (value: LibraryFilter) => void;
  hasMore: boolean;
  showMore: () => void;
  selectionMode: boolean;
  selectedIds: ReadonlySet<string>;
  selectedInstances: Instance[];
  selectedCount: number;
  beginSelection: () => void;
  enterSelection: (id: string) => void;
  toggleSelected: (id: string, index: number, range?: boolean) => void;
  selectAllVisible: () => void;
  clearSelection: () => void;
  exitSelection: () => void;
  switchFolder: (path: string) => Promise<boolean>;
  renameFolder: (path: string, name: string) => Promise<boolean>;
  restoreName: (path: string) => Promise<boolean>;
  reorderFolder: (from: number, to: number) => Promise<boolean>;
  removeFolder: (path: string, cleanup: boolean) => Promise<boolean>;
  addFolder: (path: string, name: string) => Promise<boolean>;
  openFolder: (path: string) => Promise<void>;
  rescan: (path: string) => Promise<void>;
  retryFolderAction: () => Promise<void>;
}

export function useLibraryInstances({
  config,
  instances,
  running,
  preparing,
  activeInstanceId,
  preparingInstanceId,
  reload,
  saveConfig,
}: {
  config: Config;
  instances: Instance[];
  running: RunningGame[];
  preparing: boolean;
  activeInstanceId?: string;
  preparingInstanceId?: string | null;
  reload: LauncherContextValue["reload"];
  saveConfig: LauncherContextValue["saveConfig"];
}): LibraryInstancesModel {
  const { t } = useTranslation();
  const toast = useToast();
  const [counts, setCounts] = useState<{ instances: Instance[]; rows: Map<string, GameFolderCount> }>();
  const [countsKnown, setCountsKnown] = useState(false);
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [query, setQueryValue] = useViewState("library.query", "");
  const [sort, setSortValue] = useViewState<LibrarySort>("library.sort", "recent");
  const [groupBy, setGroupByValue] = useViewState<LibraryGroupBy>("library.group", "category");
  const [view, setViewValue] = useViewState<LibraryView>("library.view", "grid");
  const [filter, setFilterValue] = useViewState<LibraryFilter>("library.filter", "all");
  const [visibleLimit, setVisibleLimit] = useState(LIBRARY_BATCH);
  const [selectionMode, setSelectionMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<ReadonlySet<string>>(() => new Set());
  const [recentRevision, setRecentRevision] = useState(0);
  const lastSelectedId = useRef<string | null>(null);
  // What the folder error's Retry repeats.
  const failedFolderAction = useRef<(() => Promise<unknown>) | null>(null);

  const currentPath = config.gameDirectory;
  const runningIds = useMemo(
    () => new Set(running.map((game) => game.instanceId).filter((id): id is string => Boolean(id))),
    [running],
  );
  const listedInstances = useMemo(
    () => instancesInGameFolder(instances, currentPath).filter(
      (instance) => !instance.hidden && instance.folderMissingSince == null,
    ),
    [currentPath, instances],
  );
  const folders = useMemo(
    () => buildLibraryFolders(config, counts?.instances === instances ? counts.rows : new Map(), listedInstances, t),
    [config, counts, instances, listedInstances, t],
  );
  const disconnected = folders.some((folder) => folder.current && !folder.available);
  const folderInstances = useMemo(() => disconnected ? [] : listedInstances, [disconnected, listedInstances]);
  const folderCountsKey = useMemo(
    () => (config.gameFolders ?? []).map((folder) => folder.path).join("\u0000"),
    [config.gameFolders],
  );

  const listedWithoutDrive = (config.gameFolders ?? []).some(
    (folder) => folder.available === false && sameGameFolderPath(folder.path, currentPath));
  const askedForReturnedDrive = useRef(false);
  if (!listedWithoutDrive) askedForReturnedDrive.current = false;

  // The count response also checks drives for folders outside the current listing.
  useEffect(() => {
    let active = true;
    void command<GameFolderCount[]>("list_game_folder_counts").then(
      (value) => {
        if (!active) return;
        if (!Array.isArray(value)) return;
        const map = new Map<string, GameFolderCount>();
        for (const row of value) {
          if (typeof row?.path === "string" && typeof row.instances === "number") {
            map.set(normalizeFolderKey(row.path), row);
          }
        }
        setCounts({ instances, rows: map });
        setCountsKnown(true);
        // The drive of the open folder is back: its instances are read again, once.
        if (listedWithoutDrive && map.get(normalizeFolderKey(currentPath))?.available && !askedForReturnedDrive.current) {
          askedForReturnedDrive.current = true;
          void reload();
        }
      },
      () => {
        if (active) setCountsKnown(false);
      },
    );
    return () => { active = false; };
  }, [currentPath, folderCountsKey, instances, listedWithoutDrive, reload]);

  const runningInFolder = useMemo(
    () => running.filter((game) => folderInstances.some((instance) => instance.id === game.instanceId)),
    [folderInstances, running],
  );
  const strip = useMemo<LibraryStrip | null>(() => {
    if (preparing) {
      const targetId = preparingInstanceId ?? activeInstanceId;
      const instance = targetId
        ? folderInstances.find((candidate) => candidate.id === targetId)
        : undefined;
      if (!instance) return null;
      return {
        kind: "preparing",
        instance,
        name: instance.name,
      };
    }
    const game = runningInFolder[0];
    if (!game) return null;
    const instance = folderInstances.find((candidate) => candidate.id === game.instanceId);
    return {
      kind: "running",
      instance,
      name: instance?.name ?? game.versionId,
      startedAt: game.startedAt,
    };
  }, [activeInstanceId, folderInstances, preparing, preparingInstanceId, runningInFolder]);

  const filtered = useMemo(() => {
    const byQuery = folderInstances.filter((instance) => matchesLibraryQuery(instance, query));
    return sortLibraryInstances(applyLibraryFilter(byQuery, filter, runningIds), sort);
  }, [filter, folderInstances, recentRevision, query, runningIds, sort]);

  // The page owns the elapsed-time display. Only the Recent view needs a
  // clock here, at the first millisecond a listed instance stops qualifying.
  useEffect(() => {
    if (filter !== "recent" || !filtered.length) return;
    const oldest = filtered.reduce((time, row) => Math.min(time, Date.parse(row.lastPlayed!)), Infinity);
    const delay = Math.max(0, oldest + RECENT_WINDOW_MS + 1 - Date.now());
    const timer = window.setTimeout(() => setRecentRevision(value => value + 1), Math.min(delay, 2_147_483_647));
    return () => window.clearTimeout(timer);
  }, [filter, filtered]);

  const groups = useMemo(
    () => groupLibraryInstances(filtered.slice(0, visibleLimit), groupBy, t),
    [filtered, groupBy, t, visibleLimit],
  );
  // In the order the groups draw them: arrow keys, a Shift range and the
  // drawer's previous and next all walk this list.
  const visibleInstances = useMemo(() => groups.flatMap((group) => group.instances), [groups]);
  const selectedInstances = useMemo(
    () => visibleInstances.filter((instance) => selectedIds.has(instance.id)),
    [selectedIds, visibleInstances],
  );

  const resetListing = useCallback(() => setVisibleLimit(LIBRARY_BATCH), []);
  const setQuery = useCallback((value: string) => {
    setQueryValue(value);
    resetListing();
  }, [resetListing, setQueryValue]);
  const setSort = useCallback((value: LibrarySort) => setSortValue(value), [setSortValue]);
  const setGroupBy = useCallback((value: LibraryGroupBy) => {
    setGroupByValue(value);
    resetListing();
  }, [resetListing, setGroupByValue]);
  const setView = useCallback((value: LibraryView) => setViewValue(value), [setViewValue]);
  const setFilter = useCallback((value: LibraryFilter) => {
    setFilterValue(value);
    resetListing();
  }, [resetListing, setFilterValue]);

  const toggleSelected = useCallback((id: string, index: number, range = false) => {
    setSelectionMode(true);
    // By ID: sorting, grouping or a filter can move the first one since.
    const anchor = range ? visibleInstances.findIndex((instance) => instance.id === lastSelectedId.current) : -1;
    setSelectedIds((current) => {
      const next = new Set(current);
      if (anchor >= 0) {
        const [from, to] = [Math.min(anchor, index), Math.max(anchor, index)];
        for (const instance of visibleInstances.slice(from, to + 1)) next.add(instance.id);
      } else if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
    lastSelectedId.current = id;
  }, [visibleInstances]);

  const beginSelection = useCallback(() => setSelectionMode(true), []);

  const enterSelection = useCallback((id: string) => {
    setSelectionMode(true);
    setSelectedIds((current) => new Set(current).add(id));
    lastSelectedId.current = id;
  }, []);

  const selectAllVisible = useCallback(() => {
    setSelectionMode(true);
    setSelectedIds(new Set(visibleInstances.map((instance) => instance.id)));
  }, [visibleInstances]);

  const clearSelection = useCallback(() => {
    setSelectedIds(new Set());
    lastSelectedId.current = null;
  }, []);
  const exitSelection = useCallback(() => {
    setSelectedIds(new Set());
    lastSelectedId.current = null;
    setSelectionMode(false);
  }, []);

  const showMore = useCallback(() => {
    setVisibleLimit((current) => current + LIBRARY_BATCH);
  }, []);

  const report = useCallback((cause: unknown, again: () => Promise<unknown>) => {
    const normalized = normalizeError(cause);
    const message = errorText(normalized.code, t, normalized.params);
    failedFolderAction.current = again;
    setFolderError(message);
    toast.notify({ message, kind: "error", id: "library-folder" });
  }, [t, toast]);

  const readAgain = useCallback(async () => {
    try {
      await reload();
    } catch (cause) {
      report(cause, () => readAgainRef.current());
    }
  }, [reload, report]);
  const readAgainRef = useRef(readAgain);
  readAgainRef.current = readAgain;

  const clearFolderError = useCallback(() => {
    failedFolderAction.current = null;
    setFolderError(null);
  }, []);

  const retryFolderAction = useCallback(async () => {
    const again = failedFolderAction.current ?? readAgain;
    clearFolderError();
    await again();
  }, [clearFolderError, readAgain]);

  const switchFolder = useCallback(async (path: string) => {
    if (sameGameFolderPath(path, currentPath) || busyPath) return false;
    setBusyPath(path);
    clearFolderError();
    try {
      if (await folderDownloadActive()) {
        toast.notify({
          message: t("library:switchBlocked"),
          kind: "warning",
          id: "library-folder-switch-blocked",
        });
        return false;
      }
      await command<Config>("set_active_game_folder", { path });
      await reload();
      setVisibleLimit(LIBRARY_BATCH);
      clearSelection();
      setSelectionMode(false);
      return true;
    } catch (cause) {
      report(cause, () => latest.current.switchFolder(path));
      return false;
    } finally {
      setBusyPath(null);
    }
  }, [busyPath, clearFolderError, clearSelection, currentPath, reload, report, t, toast]);

  const persistFolders = useCallback(async (
    folders: Config["gameFolders"],
    gameDirectory: string,
    retry: () => Promise<boolean>,
  ): Promise<boolean> => {
    try {
      await saveConfig(
        { ...config, gameFolders: folders, gameDirectory },
        { preserveAppearance: true },
      );
    } catch (cause) {
      report(cause, retry);
      return false;
    }
    clearFolderError();
    // A saved config is the result; a failed rescan must not report it as not
    // saved (the folder row is gone either way and the page keeps the last list).
    await readAgain();
    return true;
  }, [clearFolderError, config, readAgain, report, saveConfig]);

  const setFolderLabel = useCallback(async (path: string, label: string): Promise<boolean> => {
    const next = (config.gameFolders ?? []).map((folder) =>
      sameGameFolderPath(folder.path, path) ? { ...folder, label } : folder);
    if (next.every((folder, index) => folder === config.gameFolders[index])) return false;
    return persistFolders(next, config.gameDirectory, () => latest.current.setFolderLabel(path, label));
  }, [config.gameDirectory, config.gameFolders, persistFolders]);

  const renameFolder = useCallback(async (path: string, name: string) => {
    const label = name.trim();
    return label ? setFolderLabel(path, label) : false;
  }, [setFolderLabel]);

  const restoreName = useCallback((path: string) => setFolderLabel(path, ""), [setFolderLabel]);

  const moveByPath = useCallback(async (path: string, anchor: string, after: boolean): Promise<boolean> => {
    const current = config.gameFolders ?? [];
    const from = current.findIndex(folder => sameGameFolderPath(folder.path, path));
    const target = current.findIndex(folder => sameGameFolderPath(folder.path, anchor));
    if (from < 0 || target < 0 || from === target) return false;
    // Removing the source shifts the anchor left when the source was above it.
    const to = target - Number(from < target) + Number(after);
    if (from === to) return false;
    const next = moveFolder(current, from, to);
    return persistFolders(next, config.gameDirectory, () => latest.current.moveByPath(path, anchor, after));
  }, [config.gameDirectory, config.gameFolders, persistFolders]);

  const reorderFolder = useCallback(async (from: number, to: number) => {
    if (!folders[from] || !folders[to]) return false;
    return moveByPath(folders[from].path, folders[to].path, from < to);
  }, [folders, moveByPath]);

  const removeFolder = useCallback(async (path: string, cleanup: boolean) => {
    const preferred = sameGameFolderPath(path, currentPath)
      ? nextActiveFolder(folders, path)
      : undefined;
    const remaining = (config.gameFolders ?? []).filter(
      (folder) => !sameGameFolderPath(folder.path, path),
    );
    if (remaining.length === config.gameFolders.length) return false;
    if (!remaining.length) {
      toast.notify({ message: t("library:removeFolder.lastBlocked"), kind: "warning" });
      return false;
    }
    setBusyPath(path);
    clearFolderError();
    try {
      const active = preferred && remaining.some((folder) => sameGameFolderPath(folder.path, preferred))
        ? preferred
        : remaining.find((folder) => folder.active)?.path ?? remaining[0].path;
      const nextDirectory = sameGameFolderPath(path, config.gameDirectory)
        ? active
        : config.gameDirectory;
      if (cleanup) {
        // The folder and its instances' settings leave in one native write, so
        // neither can be lost while the other stays.
        await command("remove_game_folder_settings", { path, nextActive: nextDirectory });
        await readAgain();
        clearSelection();
        setSelectionMode(false);
        return true;
      }
      const nextFolders = remaining.map((folder) => ({
        ...folder,
        active: sameGameFolderPath(folder.path, nextDirectory),
      }));
      const saved = await persistFolders(nextFolders, nextDirectory, () => latest.current.removeFolder(path, cleanup));
      if (saved) {
        clearSelection();
        setSelectionMode(false);
      }
      return saved;
    } catch (cause) {
      report(cause, () => latest.current.removeFolder(path, cleanup));
      return false;
    } finally {
      setBusyPath(null);
    }
  }, [clearFolderError, clearSelection, config.gameDirectory, config.gameFolders, currentPath, folders, persistFolders, readAgain, report, t, toast]);

  const addFolder = useCallback(async (path: string, name: string, activate = folderInstances.length === 0): Promise<boolean> => {
    const label = name.trim();
    if (!path || !label) return false;
    if ((config.gameFolders ?? []).some((folder) => sameGameFolderPath(folder.path, path))) {
      return switchFolder(path);
    }
    const current = config.gameFolders?.length
      ? config.gameFolders
      : [{ path: config.gameDirectory, label: "", active: true }];
    const next = [
      ...current.map((folder) => ({
        ...folder,
        active: sameGameFolderPath(folder.path, config.gameDirectory),
      })),
      { path, label, active: false },
    ];
    const saved = await persistFolders(next, config.gameDirectory, () => latest.current.addFolder(path, label, activate));
    if (saved && activate) {
      // The saved config already mirrors this; the explicit command keeps the
      // backend's active-folder state authoritative after an import.
      try {
        await command("set_active_game_folder", { path });
        await reload();
      } catch (cause) {
        report(cause, () => latest.current.switchFolder(path));
      }
    }
    return saved;
  }, [config.gameDirectory, config.gameFolders, folderInstances.length, persistFolders, reload, report, switchFolder]);

  const openFolder = useCallback(async (path: string) => {
    try {
      await command("open_game_folder", { path });
    } catch (cause) {
      report(cause, () => latest.current.openFolder(path));
    }
  }, [report]);

  const rescan = useCallback(async (path: string) => {
    setBusyPath(path);
    clearFolderError();
    try {
      if (!disconnected) await command("scan_versions");
      await reload();
    } catch (cause) {
      report(cause, () => latest.current.rescan(path));
    } finally {
      setBusyPath(null);
    }
  }, [clearFolderError, disconnected, reload, report]);
  // A retry runs against the folders as they are by then.
  const actions = { switchFolder, setFolderLabel, moveByPath, addFolder, removeFolder, openFolder, rescan };
  const latest = useRef(actions);
  latest.current = actions;

  return {
    folders,
    countsKnown,
    busyPath,
    folderError,
    folderInstances,
    visibleInstances,
    groups,
    filteredCount: filtered.length,
    totalCount: folderInstances.length,
    runningCount: runningInFolder.length,
    runningIds,
    strip,
    query,
    setQuery,
    sort,
    setSort,
    groupBy,
    setGroupBy,
    view,
    setView,
    filter,
    setFilter,
    hasMore: filtered.length > visibleInstances.length,
    showMore,
    selectionMode,
    selectedIds,
    selectedInstances,
    selectedCount: selectedInstances.length,
    beginSelection,
    enterSelection,
    toggleSelected,
    selectAllVisible,
    clearSelection,
    exitSelection,
    switchFolder,
    renameFolder,
    restoreName,
    reorderFolder,
    removeFolder,
    addFolder,
    openFolder,
    rescan,
    retryFolderAction,
  };
}

/** Ask the shell for the Multiplayer › Managed import dialog, from the Import menu. */
export function requestServerFolderImport(t: TFunction): void {
  const label = t("multiplayer:importServer");
  window.dispatchEvent(new CustomEvent("voxelight:import-server-folder"));
  document.querySelector<HTMLElement>('[data-page="multiplayer"]')?.click();
  let frames = 0;
  const open = () => {
    const tab = document.getElementById("multiplayer-tab-managed");
    if (!tab) {
      if (++frames < 180) requestAnimationFrame(open);
      return;
    }
    tab.click();
    requestAnimationFrame(() => {
      const stage = document.querySelector<HTMLElement>('[data-page-stage="multiplayer"]');
      const button = [...(stage?.querySelectorAll<HTMLButtonElement>("button") ?? [])]
        .find((candidate) => candidate.textContent?.trim() === label);
      button?.click();
    });
  };
  requestAnimationFrame(open);
}
