import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { pickLauncherPaths, pickLauncherPath } from "../../lib/nativePaths";
import { command, desktop } from "../../lib/launcher";
import { normalizeError, type LauncherError } from "../../lib/errors";
import { displayName } from "./localContentFilter";
import type {
  ClearedHistory,
  InstanceBackupList,
  LocalResource,
  Preview,
  ResourceHistory,
  ResourceKind,
  ResourceUpdate,
  ResourceUpdateCheck,
  ResourceView,
  RollbackResult,
  Screenshot,
  World,
} from "./types";

/**
 * A fresh result is reused when the Content tab opens again so switching tabs
 * does not hit Modrinth and CurseForge every time; five minutes keeps it recent
 * without checking the same unchanged instance in a loop.
 */
export const UPDATE_CHECK_TTL_MS = 5 * 60 * 1000;

interface CachedUpdateCheck {
  checkedAt: number;
  /** What the instance held when the check finished, so a changed folder is never served stale rows. */
  signature: string;
  updates: ResourceUpdate[];
  curseforgeSkipped: boolean;
  curseforgeFailed: boolean;
  updatesIncomplete: boolean;
}

const updateCheckCache = new Map<string, CachedUpdateCheck>();
const updateCheckKey = (versionId: string, instanceId: string | undefined, scope: string) => `${versionId}:${instanceId ?? ""}:${scope}`;
const updateCheckPrefix = (versionId: string, instanceId?: string) => `${versionId}:${instanceId ?? ""}:`;

/** The files that decide whether an update result still describes this folder. */
function resourceSignature(files: readonly LocalResource[]) {
  return files.map((file) => [
    file.kind ?? "", file.fileName, file.enabled ? "1" : "0", file.size, file.modifiedMs ?? "", file.metadata?.version ?? "",
  ].join(":")).sort().join("|");
}

function readFreshUpdateCheck(versionId: string, instanceId: string | undefined, scope: string): CachedUpdateCheck | null {
  const key = updateCheckKey(versionId, instanceId, scope);
  const entry = updateCheckCache.get(key);
  if (!entry) return null;
  if (Date.now() - entry.checkedAt >= UPDATE_CHECK_TTL_MS) {
    updateCheckCache.delete(key);
    return null;
  }
  return entry;
}

function writeUpdateCheck(versionId: string, instanceId: string | undefined, scope: string, entry: CachedUpdateCheck) {
  updateCheckCache.set(updateCheckKey(versionId, instanceId, scope), entry);
}

/** A write or a changed directory invalidates every cached view of that instance. */
function dropUpdateCheck(versionId: string, instanceId?: string) {
  const prefix = updateCheckPrefix(versionId, instanceId);
  for (const key of updateCheckCache.keys()) if (key.startsWith(prefix)) updateCheckCache.delete(key);
}

/** Tests start each case from an unchecked instance. */
export function clearUpdateCheckCache() {
  updateCheckCache.clear();
}

function isOffline() {
  return typeof navigator !== "undefined" && navigator.onLine === false;
}

export function useResourceManager(versionId: string, instanceId?: string) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const [kind, setKindState] = useState<ResourceKind>("resourcepack");
  const [view, setView] = useState<ResourceView>("files");
  const [files, setFiles] = useState<LocalResource[]>([]);
  const [selectedFileNames, setSelectedFileNames] = useState<ReadonlySet<string>>(() => new Set());
  const [updates, setUpdates] = useState<ResourceUpdate[] | null>(null);
  const [curseforgeSkipped, setCurseforgeSkipped] = useState(false);
  const [curseforgeFailed, setCurseforgeFailed] = useState(false);
  const [history, setHistory] = useState<ResourceHistory[] | null>(null);
  const [busy, setBusy] = useState(versionId && desktop ? "files" : "");
  const [error, setError] = useState<LauncherError | null>(null);
  const [notice, setNotice] = useState("");
  const [noticeParams, setNoticeParams] = useState<Record<string, unknown> | undefined>(undefined);
  const generation = useRef(0);
  const preservedNotice = useRef<string | null>(null);

  const selectionArgs = useCallback(() => ({ versionId, instanceId, resourceType: kind }), [instanceId, kind, versionId]);
  const report = useCallback((request: number, cause: unknown) => {
    if (request === generation.current) setError(normalizeError(cause));
  }, []);

  // Selection is keyed by fileName: `name` strips the `.disabled` suffix, so an
  // enabled file and its disabled twin can legitimately share it.
  const selectedFiles = files.filter((file) => selectedFileNames.has(file.fileName));
  const setKind = useCallback((next: ResourceKind) => {
    setSelectedFileNames(new Set());
    setKindState(next);
  }, []);
  const selectFile = useCallback((file: LocalResource, selected: boolean) => {
    setSelectedFileNames((previous) => {
      const next = new Set(previous);
      if (selected) next.add(file.fileName);
      else next.delete(file.fileName);
      return next;
    });
  }, []);
  const selectVisible = useCallback((visible: readonly LocalResource[], selected: boolean) => {
    setSelectedFileNames((previous) => {
      const next = new Set(previous);
      for (const file of visible) {
        if (selected) next.add(file.fileName);
        else next.delete(file.fileName);
      }
      return next;
    });
  }, []);
  const clearSelection = useCallback(() => setSelectedFileNames(new Set()), []);

  const refresh = useCallback(async (importError: LauncherError | null = null) => {
    if (!versionId || !desktop) return;
    const request = ++generation.current;
    setBusy("files");
    setError(importError);
    try {
      const result = await command<LocalResource[]>("list_local_resources", selectionArgs());
      if (request === generation.current) setFiles(result);
    } catch (cause) {
      if (request === generation.current) setFiles([]);
      if (!importError) report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [report, selectionArgs, versionId]);

  useEffect(() => {
    ++generation.current;
    setFiles([]);
    setSelectedFileNames(new Set());
    setUpdates(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setHistory(null);
    setView("files");
    setBusy("");
    setError(null);
    const carry = preservedNotice.current;
    preservedNotice.current = null;
    setNotice(carry ?? "");
    setNoticeParams(undefined);
    if (versionId && desktop) void refresh();
    return () => {
      ++generation.current;
    };
  }, [refresh, versionId]);

  const checkUpdates = useCallback(async () => {
    if (!versionId || !desktop || busy) return;
    const request = ++generation.current;
    setView("updates");
    setUpdates(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setBusy("updates");
    setError(null);
    setNotice("");
    try {
      const result = await command<ResourceUpdateCheck>("check_resource_updates", selectionArgs());
      if (request === generation.current) {
        setUpdates(result.updates);
        setCurseforgeSkipped(result.curseforgeSkipped);
        setCurseforgeFailed(Boolean(result.curseforgeError));
      }
    } catch (cause) {
      if (request === generation.current) {
        setUpdates(null);
        setCurseforgeSkipped(false);
        setCurseforgeFailed(false);
      }
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, report, selectionArgs, versionId]);

  const showHistory = useCallback(async () => {
    if (!versionId || !desktop || busy) return;
    const request = ++generation.current;
    setView("history");
    setHistory(null);
    setBusy("history");
    setError(null);
    setNotice("");
    try {
      const result = await command<ResourceHistory[]>("list_resource_update_history", selectionArgs());
      if (request === generation.current) setHistory(result);
    } catch (cause) {
      if (request === generation.current) setHistory(null);
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, report, selectionArgs, versionId]);

  const toggle = useCallback(async (file: LocalResource) => {
    if (!desktop || busy) return;
    const request = ++generation.current;
    setBusy(`toggle:${file.fileName}`);
    setError(null);
    setNotice("");
    try {
      await command("toggle_resource", { ...selectionArgs(), fileName: file.fileName });
      if (request !== generation.current) return;
      // The backend renames the file when it is enabled or disabled. Keep the
      // selected file selected across that rename, like a batch toggle does.
      const renamed = file.enabled
        ? `${file.fileName}.disabled`
        : file.fileName.replace(/\.disabled$/, "");
      if (renamed !== file.fileName) {
        setSelectedFileNames((previous) => {
          if (!previous.has(file.fileName)) return previous;
          const next = new Set(previous);
          next.delete(file.fileName);
          next.add(renamed);
          return next;
        });
      }
      setNoticeParams(undefined);
      setNotice("resourceToggled");
      await refresh();
    } catch (cause) {
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, refresh, report, selectionArgs]);

  const toggleMany = useCallback(async (targets: LocalResource[], enabled: boolean) => {
    if (!desktop || busy) return;
    const pending = targets.filter((file) => file.enabled !== enabled);
    if (!pending.length) return;
    const request = ++generation.current;
    const target = selectionArgs();
    setBusy("toggle:batch");
    setError(null);
    setNotice("");
    let failed = false;
    try {
      for (const file of pending) {
        // The user committed the whole batch. A generation bump (unmount or a
        // tab change) only invalidates this component's state updates; it must
        // not leave the remaining files silently untoggled.
        await command("toggle_resource", { ...target, fileName: file.fileName });
      }
      setNotice("resourceToggled");
    } catch (cause) {
      failed = true;
      report(request, cause);
    }
    if (request !== generation.current) return;
    try {
      // Refresh once for the whole batch, without clearing an error already
      // reported for the failed command.
      const nextFiles = await command<LocalResource[]>("list_local_resources", target);
      if (request !== generation.current) return;
      setFiles(nextFiles);
      const present = new Set(nextFiles.map((file) => file.fileName));
      const toggled = new Set(pending.map((file) => file.fileName));
      const renamed = (fileName: string) => enabled
        ? fileName.replace(/\.disabled$/, "")
        : fileName.endsWith(".disabled") ? fileName : `${fileName}.disabled`;
      setSelectedFileNames((previous) => {
        const next = new Set<string>();
        let changed = false;
        for (const fileName of previous) {
          if (present.has(fileName)) {
            next.add(fileName);
          } else if (toggled.has(fileName) && present.has(renamed(fileName))) {
            // Keep the selection on a file that was renamed by this batch.
            next.add(renamed(fileName));
            changed = true;
          } else {
            changed = true;
          }
        }
        return changed ? next : previous;
      });
    } catch (cause) {
      if (request === generation.current) {
        setFiles([]);
        setSelectedFileNames(new Set());
        if (!failed) report(request, cause);
      }
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, report, selectionArgs]);

  const deleteMany = useCallback(async (targets: LocalResource[], confirmation: string) => {
    if (!desktop || busy || !targets.length || !await confirm(confirmation, { tone: "danger" })) return false;
    const request = ++generation.current;
    const target = selectionArgs();
    setBusy("delete:batch");
    setError(null);
    setNotice("");
    try {
      const result = await command<{ deleted: string[] }>("delete_local_resources", {
        versionId, instanceId,
        groups: [{ resourceType: target.resourceType, fileNames: targets.map((file) => file.fileName) }],
      });
      if (request !== generation.current) return true;
      const deleted = new Set(result.deleted);
      setNoticeParams({ count: result.deleted.length });
      setNotice("resourceDeleted");
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      // The deletion normally empties the selection. Drop the reported names
      // immediately so they stay gone even if the folder cannot be listed.
      setSelectedFileNames((previous) => {
        const next = new Set([...previous].filter((name) => !deleted.has(name)));
        return next.size === previous.size ? previous : next;
      });
      try {
        const nextFiles = await command<LocalResource[]>("list_local_resources", target);
        if (request !== generation.current) return true;
        setFiles(nextFiles);
        const present = new Set(nextFiles.map((file) => file.fileName));
        setSelectedFileNames((previous) => {
          const next = new Set([...previous].filter((name) => present.has(name)));
          return next.size === previous.size ? previous : next;
        });
      } catch (cause) {
        report(request, cause);
      }
      return true;
    } catch (cause) {
      report(request, cause);
      if (request === generation.current) {
        try {
          const nextFiles = await command<LocalResource[]>("list_local_resources", target);
          if (request === generation.current) {
            setFiles(nextFiles);
            const present = new Set(nextFiles.map((file) => file.fileName));
            setSelectedFileNames((previous) => {
              const next = new Set([...previous].filter((name) => present.has(name)));
              return next.size === previous.size ? previous : next;
            });
          }
        } catch {
          // Keep the deletion error visible; the list refresh is best effort.
        }
      }
      return false;
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, confirm, instanceId, report, selectionArgs, versionId]);

  const applyUpdate = useCallback(async (update: ResourceUpdate) => {
    if (!desktop || busy || update.manualOnly) return;
    const request = ++generation.current;
    const target = selectionArgs();
    setBusy(`update:${update.fileName}`);
    setError(null);
    setNotice("");
    try {
      await command("update_resource", {
        ...target,
        fileName: update.fileName,
        newVersionId: update.newVersionId,
        source: update.source,
        newFileId: update.newFileId ?? null,
      });
      if (request !== generation.current) return;
      setUpdates((previous) => previous?.filter((item) => item.fileName !== update.fileName) ?? previous);
      setHistory(null);
      setNotice("resourceUpdated");
      let newFiles: LocalResource[];
      try {
        newFiles = await command<LocalResource[]>("list_local_resources", target);
      } catch (cause) {
        // The update happened but the folder could not be read again: nothing
        // listed from before it is shown as still there.
        if (request === generation.current) {
          setFiles([]);
          setUpdates(null);
          setCurseforgeSkipped(false);
          setCurseforgeFailed(false);
        }
        throw cause;
      }
      if (request !== generation.current) return;
      setFiles(newFiles);
      setUpdates((previous) => previous?.filter((item) => newFiles.some((file) => file.fileName === item.fileName)) ?? previous);
    } catch (cause) {
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, report, selectionArgs]);

  const rollback = useCallback(async (entry: ResourceHistory, confirmation = entry.name) => {
    if (!desktop || busy || entry.canRecover || entry.status !== "committed"
      || !await confirm(confirmation, { tone: "danger" })) return;
    const request = ++generation.current;
    setBusy(`rollback:${entry.updateId}`);
    setError(null);
    setNotice("");
    try {
      const result = await command<RollbackResult>("rollback_resource_update", { ...selectionArgs(), updateId: entry.updateId });
      if (request !== generation.current) return;
      setHistory((previous) => previous?.map((item) => item.updateId === result.updateId ? { ...item, status: result.status } : item) ?? previous);
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      setNotice("resourceRolledBack");
      await refresh();
    } catch (cause) {
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, confirm, refresh, report, selectionArgs]);

  const recover = useCallback(async (entry: ResourceHistory, confirmation: string) => {
    if (!desktop || busy || !entry.canRecover || !await confirm(confirmation)) return;
    const request = ++generation.current;
    const target = selectionArgs();
    setBusy(`recover:${entry.updateId}`);
    setError(null);
    setNotice("");
    try {
      const result = await command<RollbackResult>("recover_resource_update", { ...target, updateId: entry.updateId });
      if (request !== generation.current) return;
      setHistory((previous) => previous?.map((item) => item.updateId === result.updateId
        ? { ...item, status: result.status, canRecover: false } : item) ?? previous);
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      setNotice("resourceRecovered");
      const [newHistory, newFiles] = await Promise.all([
        command<ResourceHistory[]>("list_resource_update_history", target),
        command<LocalResource[]>("list_local_resources", target),
      ]);
      if (request !== generation.current) return;
      setHistory(newHistory);
      setFiles(newFiles);
    } catch (cause) {
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, confirm, report, selectionArgs]);

  const importPaths = useCallback(async (paths: string[], targetKind?: ResourceKind) => {
    if (!desktop || busy || !paths.length) return;
    const effectiveKind = targetKind ?? kind;
    const request = ++generation.current;
    setBusy("import");
    setError(null);
    setNotice("");
    setNoticeParams(undefined);
    try {
      await command("import_local_resources", { versionId, instanceId, resourceType: effectiveKind, paths });
      if (request !== generation.current) return;
      if (effectiveKind !== kind) {
        preservedNotice.current = "resourceImported";
        setKind(effectiveKind);
        return;
      }
      setNotice("resourceImported");
      await refresh();
    } catch (cause) {
      if (request === generation.current) await refresh(normalizeError(cause));
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, kind, refresh, setKind, versionId]);

  const importFiles = useCallback(async () => {
    if (!desktop || busy) return;
    let paths: string[] | null = null;
    try { paths = await pickLauncherPaths("localResources"); }
    catch (cause) { setError(normalizeError(cause)); return; }
    if (!paths?.length) return;
    await importPaths(paths);
  }, [busy, importPaths]);

  return {
    kind, setKind, view, setView, files, updates, curseforgeSkipped, curseforgeFailed, history, busy, error, notice, noticeParams,
    selectedFiles, selectedFileNames, selectFile, selectVisible, clearSelection, toggleMany, deleteMany,
    refresh, checkUpdates, showHistory, toggle, applyUpdate, rollback, recover, importFiles, importPaths,
  };
}

export type WorkspaceResourceKind = ResourceKind | "all";

const WORKSPACE_KINDS: readonly ResourceKind[] = ["mod", "resourcepack", "shader"];

/** One history entry is one transaction; loading three folders may return it more than once. */
function uniqueHistory(entries: readonly ResourceHistory[]): ResourceHistory[] {
  const unique = new Map<string, ResourceHistory>();
  for (const entry of entries) {
    // Keep the first occurrence: the folder reads resolve in a fixed order, so
    // the surviving entry has a stable resource type for recovery instead of
    // whichever folder happened to be listed last.
    if (!unique.has(entry.updateId)) unique.set(entry.updateId, entry);
  }
  return [...unique.values()].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
}

/** One stable key across folders: the same file name can exist in two of them. */
export function workspaceFileKey(file: LocalResource | ResourceUpdate): string {
  return `${file.kind ?? "resourcepack"}:${file.fileName}`;
}

/** Names each file's row. Turning a file off only adds a suffix to its name, so
    its row stays the same one, unless both forms lie side by side. */
export function workspaceRowKeys(files: readonly LocalResource[]): (file: LocalResource) => string {
  const enabled = new Set(files.filter((file) => file.enabled).map(workspaceFileKey));
  return (file) => {
    const key = workspaceFileKey(file);
    const shared = file.enabled ? key : key.replace(/\.disabled$/i, "");
    return !file.enabled && enabled.has(shared) ? key : shared;
  };
}

/** What a batch left as it was, beside the error that says why. */
export interface UnfinishedBatch {
  done: number;
  total: number;
  names: string[];
  completed?: { action: "removed" | "imported"; names: string[] };
}

/** A failed toggle leaves the rest of the selection as it was. */
async function runBatch<T>(items: readonly T[], change: (item: T) => Promise<unknown>) {
  const done: T[] = [];
  const left: T[] = [];
  let failure: LauncherError | undefined;
  for (const [index, item] of items.entries()) {
    try {
      await change(item);
      done.push(item);
    } catch (cause) {
      failure = normalizeError(cause);
      left.push(...items.slice(index));
      break;
    }
  }
  return { done, left, failure };
}

/**
 * The Content tab's data: it loads the three resource folders together so the
 * type filter can show real counts and "All" is a real list, not a promise.
 */
export interface WorkspaceContentOptions {
  /** The instance's game is running: leave the automatic check for later. */
  autoCheckBlocked?: boolean;
  /** The loader decides which files the check can identify. */
  loader?: string;
  /** Bumped when a backup restore or an instance change replaces the folder. */
  directoryRevision?: number;
}

export function useWorkspaceContent(versionId: string, instanceId?: string, options: WorkspaceContentOptions = {}) {
  const confirm = useConfirm();
  const autoCheckBlockedRef = useRef(Boolean(options.autoCheckBlocked));
  autoCheckBlockedRef.current = Boolean(options.autoCheckBlocked);
  const cacheScope = `${options.loader ?? ""}:${options.directoryRevision ?? 0}`;
  const [kind, setKindState] = useState<WorkspaceResourceKind>("all");
  const [view, setView] = useState<ResourceView>("files");
  const [files, setFiles] = useState<LocalResource[]>([]);
  // Files on their way out: asked to be deleted, and deleted but still in view.
  const [deletingKeys, setDeletingKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [leavingFiles, setLeavingFiles] = useState<readonly LocalResource[]>([]);
  const [selectedKeys, setSelectedKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [updates, setUpdates] = useState<ResourceUpdate[] | null>(null);
  const [history, setHistory] = useState<ResourceHistory[] | null>(null);
  const [curseforgeSkipped, setCurseforgeSkipped] = useState(false);
  const [curseforgeFailed, setCurseforgeFailed] = useState(false);
  const [updatesIncomplete, setUpdatesIncomplete] = useState(false);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [busy, setBusy] = useState(versionId && desktop ? "files" : "");
  const [error, setError] = useState<{ cause: LauncherError; action: string } | null>(null);
  const [readError, setReadError] = useState<LauncherError | null>(null);
  const [notice, setNotice] = useState("");
  const [noticeParams, setNoticeParams] = useState<Record<string, unknown> | undefined>(undefined);
  const [unfinished, setUnfinished] = useState<UnfinishedBatch | null>(null);
  const owner = useRef<symbol | null>(null);
  const shown = useRef(0);
  const currentSignature = useRef("");
  const checkGeneration = useRef(0);
  const checking = useRef(false);
  const cancelChecks = useCallback(() => {
    checkGeneration.current += 1;
    if (!checking.current) return;
    checking.current = false;
    void command("cancel_resource_checks", { versionId, instanceId }).catch(() => {});
  }, [versionId, instanceId]);

  // A write owns its follow-up scan too. A previous instance may still be finishing a batch.
  // A read-only update check yields to it: its late answer is ignored.
  const run = useCallback(async <T>(action: string, work: (current: () => boolean) => Promise<T>) => {
    if (!desktop || !versionId || owner.current) return;
    const request = Symbol();
    owner.current = request;
    const current = () => owner.current === request;
    cancelChecks();
    setCheckingUpdates(false);
    setBusy(action);
    setError(null);
    setReadError(null);
    setUnfinished(null);
    setNotice("");
    setNoticeParams(undefined);
    try {
      return await work(current);
    } catch (cause) {
      if (current()) setError({ cause: normalizeError(cause), action });
    } finally {
      if (current()) {
        owner.current = null;
        setBusy("");
        setDeletingKeys(new Set());
      }
    }
  }, [cancelChecks, versionId]);

  const loadAll = useCallback(async (current: () => boolean) => {
    try {
      const lists = await Promise.all(WORKSPACE_KINDS.map(async (resourceType) => {
        const result = await command<LocalResource[]>("list_local_resources", { versionId, instanceId, resourceType });
        return (Array.isArray(result) ? result : []).map((file) => ({ ...file, kind: resourceType }));
      }));
      if (!current()) return null;
      const next = lists.flat();
      const present = new Set(next.map(workspaceFileKey));
      const signature = resourceSignature(next);
      currentSignature.current = signature;
      const key = updateCheckKey(versionId, instanceId, cacheScope);
      const cached = updateCheckCache.get(key);
      if (cached && cached.signature !== signature) {
        // Restore, Lumen or another program changed the folder behind this tab: drop the old rows.
        updateCheckCache.delete(key);
        setUpdates(null);
        setCurseforgeSkipped(false);
        setCurseforgeFailed(false);
        setUpdatesIncomplete(false);
      } else {
        setUpdates((previous) => previous?.filter((item) => present.has(workspaceFileKey(item))) ?? previous);
      }
      setFiles(next);
      setSelectedKeys((previous) => new Set([...previous].filter((key) => present.has(key))));
      return present;
    } catch (cause) {
      if (current()) setReadError(normalizeError(cause));
      return null;
    }
  }, [cacheScope, instanceId, versionId]);
  const refresh = useCallback(() => run("files", loadAll), [loadAll, run]);

  // Keep rows usable during a read-only check. Starting a write advances the generation
  // so a late result cannot replace the new list.
  const checkUpdatesFor = useCallback(async (reveal: boolean) => {
    if (!versionId || !desktop || owner.current) return;
    const request = ++checkGeneration.current;
    const current = () => request === checkGeneration.current;
    if (reveal) setView("updates");
    dropUpdateCheck(versionId, instanceId);
    setUpdates(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setUpdatesIncomplete(false);
    checking.current = true;
    setCheckingUpdates(true);
    setError(null);
    setReadError(null);
    setUnfinished(null);
    setNotice("");
    setNoticeParams(undefined);
    try {
      const results = await Promise.all(WORKSPACE_KINDS.map(async (resourceType) => {
        const result = await command<ResourceUpdateCheck>("check_resource_updates", { versionId, instanceId, resourceType })
          .catch((cause) => {
            if (resourceType === "mod" && normalizeError(cause).code === "resource.loaderRequired") return;
            throw cause;
          });
        return { resourceType, result };
      }));
      if (!current()) return;
      const nextUpdates = results.flatMap(({ resourceType, result }) =>
        (result?.updates ?? []).map((update) => ({ ...update, kind: resourceType })));
      const nextSkipped = results.some(({ result }) => Boolean(result?.curseforgeSkipped));
      const nextFailed = results.some(({ result }) => Boolean(result?.curseforgeError));
      const nextIncomplete = results.some(({ result }) => Boolean(result?.modrinthError || result?.curseforgeIncomplete));
      setUpdates(nextUpdates);
      setCurseforgeSkipped(nextSkipped);
      setCurseforgeFailed(nextFailed);
      setUpdatesIncomplete(nextIncomplete);
      writeUpdateCheck(versionId, instanceId, cacheScope, {
        checkedAt: Date.now(), signature: currentSignature.current, updates: nextUpdates,
        curseforgeSkipped: nextSkipped, curseforgeFailed: nextFailed, updatesIncomplete: nextIncomplete,
      });
    } catch (cause) {
      if (!current()) return;
      const error = normalizeError(cause);
      if (error.code !== "download.cancelled") setError({ cause: error, action: "updates" });
      // Promise.all can reject while the other kinds are still waiting.
      cancelChecks();
      setCheckingUpdates(false);
    } finally {
      if (current()) {
        checking.current = false;
        setCheckingUpdates(false);
      }
    }
  }, [cacheScope, cancelChecks, instanceId, versionId]);
  const checkUpdates = useCallback((options?: { reveal?: boolean }) =>
    checkUpdatesFor(options?.reveal !== false), [checkUpdatesFor]);

  useEffect(() => {
    checkGeneration.current += 1;
    setCheckingUpdates(false);
    setView("files");
    setFiles([]);
    setDeletingKeys(new Set());
    setLeavingFiles([]);
    setSelectedKeys(new Set());
    setUpdates(null);
    setHistory(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setUpdatesIncomplete(false);
    currentSignature.current = "";
    let cancelled = false;
    void (async () => {
      const present = await refresh();
      if (cancelled || !present?.size) return;
      // The cached rows are only reusable if the folder now holds the same files.
      const cached = readFreshUpdateCheck(versionId, instanceId, cacheScope);
      if (cached && cached.signature === currentSignature.current) {
        setUpdates(cached.updates);
        setCurseforgeSkipped(cached.curseforgeSkipped);
        setCurseforgeFailed(cached.curseforgeFailed);
        setUpdatesIncomplete(cached.updatesIncomplete);
        return;
      }
      if (autoCheckBlockedRef.current || isOffline()) return;
      await checkUpdatesFor(false);
    })();
    return () => { cancelled = true; cancelChecks(); owner.current = null; shown.current += 1; };
  }, [cacheScope, cancelChecks, checkUpdatesFor, instanceId, refresh, versionId]);

  // Nothing is busy while the question is open. The answer counts only for the instance it was asked about.
  const ask = useCallback<typeof confirm>(async (message, details) => {
    const asked = shown.current;
    return !owner.current && await confirm(message, details) && asked === shown.current;
  }, [confirm]);

  const setKind = useCallback((next: WorkspaceResourceKind) => {
    setSelectedKeys(new Set());
    setKindState(next);
  }, []);

  const selectedFiles = files.filter((file) => selectedKeys.has(workspaceFileKey(file)));

  const selectFile = useCallback((file: LocalResource, selected: boolean) => {
    const key = workspaceFileKey(file);
    setSelectedKeys((previous) => {
      const next = new Set(previous);
      if (selected) next.add(key);
      else next.delete(key);
      return next;
    });
  }, []);

  const selectVisible = useCallback((visible: readonly LocalResource[], selected: boolean) => {
    setSelectedKeys((previous) => {
      const next = new Set(previous);
      for (const file of visible) {
        const key = workspaceFileKey(file);
        if (selected) next.add(key);
        else next.delete(key);
      }
      return next;
    });
  }, []);

  const clearSelection = useCallback(() => setSelectedKeys(new Set()), []);

  const toggleMany = useCallback((targets: LocalResource[], enabled: boolean) => {
    const pending = targets.filter((file) => file.enabled !== enabled);
    if (!pending.length) return;
    return run("toggle", async (current) => {
      dropUpdateCheck(versionId, instanceId);
      const renamed = new Map<string, LocalResource>();
      const { done, left, failure } = await runBatch(pending, async (file) => {
        const resourceType = file.kind ?? "resourcepack";
        const result = await command<LocalResource>("toggle_resource", {
          versionId, instanceId, resourceType, fileName: file.fileName,
        });
        renamed.set(workspaceFileKey(file), { ...result, kind: resourceType });
      });
      if (!current()) return;
      setFiles((previous) => previous.map((file) => renamed.get(workspaceFileKey(file)) ?? file));
      setSelectedKeys((previous) => new Set([...previous].map((key) => {
        const next = renamed.get(key);
        return next ? workspaceFileKey(next) : key;
      })));
      setUpdates((previous) => previous?.map((item) => {
        const next = renamed.get(workspaceFileKey(item));
        return next ? { ...item, fileName: next.fileName, enabled: next.enabled } : item;
      }) ?? previous);
      if (!failure) setNotice("resourceToggled");
      await loadAll(current);
      if (current() && failure) {
        if (pending.length > 1) setUnfinished({ done: done.length, total: pending.length, names: left.map(displayName) });
        throw failure;
      }
    });
  }, [instanceId, loadAll, run, versionId]);
  const toggle = useCallback((file: LocalResource) => toggleMany([file], !file.enabled), [toggleMany]);

  const deleteMany = useCallback(async (targets: LocalResource[], confirmation: string) => targets.length > 0
    && await ask(confirmation, { tone: "danger" }) && run("delete", async (current) => {
    // The answer shows at once: a download elsewhere can keep the files waiting.
    setDeletingKeys(new Set(targets.map(workspaceFileKey)));
    dropUpdateCheck(versionId, instanceId);
    const groups = WORKSPACE_KINDS.map((resourceType) => ({
      resourceType,
      fileNames: targets.filter((file) => (file.kind ?? "resourcepack") === resourceType).map((file) => file.fileName),
    })).filter((group) => group.fileNames.length);
    try {
      const result = await command<{ deleted: string[] }>("delete_local_resources", { versionId, instanceId, groups });
      if (!current()) return true;
      const removed = new Set(targets.map(workspaceFileKey));
      setLeavingFiles(targets);
      setFiles((previous) => previous.filter((file) => !removed.has(workspaceFileKey(file))));
      setSelectedKeys((previous) => new Set([...previous].filter((key) => !removed.has(key))));
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      setUpdatesIncomplete(false);
      setNoticeParams({ count: result.deleted.length });
      setNotice("resourceDeleted");
      await loadAll(current);
      return true;
    } catch (cause) {
      if (!current()) return false;
      const present = await loadAll(current);
      if (!current()) return false;
      const { removed } = normalizeError(cause).params;
      // Only native rollback knows which originals were moved out of the instance.
      const missing = new Set(Array.isArray(removed) ? removed : []);
      if (missing.size) {
        const kept = (file: LocalResource | ResourceUpdate) => !missing.has(workspaceFileKey(file));
        if (!present) setFiles((previous) => previous.filter(kept));
        setSelectedKeys((previous) => new Set([...previous].filter((key) => !missing.has(key))));
        setUpdates((previous) => previous?.filter(kept) ?? previous);
      }
      if (targets.length > 1 || missing.size) {
        const folders = { mod: "mods", resourcepack: "resourcepacks", shader: "shaderpacks" };
        const label = (file: LocalResource) => folders[file.kind ?? "resourcepack"] + "/" + file.fileName;
        const done = targets.filter((file) => missing.has(workspaceFileKey(file)));
        setUnfinished({
          done: done.length, total: targets.length,
          names: targets.filter((file) => !missing.has(workspaceFileKey(file))).map(label),
          completed: { action: "removed", names: done.map(label) },
        });
      }
      throw cause;
    }
  }), [ask, instanceId, loadAll, run, versionId]);

  const forgetLeaving = useCallback(() => setLeavingFiles([]), []);

  const readHistory = useCallback(async (current: () => boolean) => {
    const lists = await Promise.all(WORKSPACE_KINDS.map(async (resourceType) => {
      const result = await command<ResourceHistory[]>("list_resource_update_history", { versionId, instanceId, resourceType });
      return (Array.isArray(result) ? result : []).map((entry) => ({ ...entry, kind: resourceType }));
    }));
    if (current()) setHistory(uniqueHistory(lists.flat()));
  }, [instanceId, versionId]);
  const showHistory = useCallback(() => run("history", async (current) => {
    setView("history");
    setHistory(null);
    if (readError) await loadAll(current);
    if (current()) await readHistory(current);
  }), [loadAll, readError, readHistory, run]);

  const rollback = useCallback(async (entry: ResourceHistory, confirmation = entry.name, itemIndex?: number) => !entry.canRecover
    && entry.status === "committed" && await ask(confirmation, { tone: "danger" }) && run("rollback", async (current) => {
    dropUpdateCheck(versionId, instanceId);
    const resourceType = entry.kind ?? "resourcepack";
    const result = await command<RollbackResult>("rollback_resource_update", {
      versionId, instanceId, resourceType, updateId: entry.updateId,
      ...(itemIndex === undefined ? {} : { itemIndex }),
    });
    if (!current()) return;
    setHistory((previous) => previous?.map((item) => item.updateId === result.updateId && item.kind === entry.kind
      ? { ...item, status: result.status } : item) ?? previous);
    setUpdates(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setUpdatesIncomplete(false);
    setNotice("resourceRolledBack");
    await loadAll(current);
    if (entry.items && current()) await readHistory(current);
  }), [ask, instanceId, loadAll, readHistory, run, versionId]);

  const recover = useCallback(async (entry: ResourceHistory, confirmation: string) => entry.canRecover
    && await ask(confirmation) && run("recover", async (current) => {
    dropUpdateCheck(versionId, instanceId);
    const resourceType = entry.kind ?? "resourcepack";
    await command("recover_resource_update", {
      versionId, instanceId, resourceType, updateId: entry.updateId,
    });
    if (!current()) return;
    setUpdates(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setUpdatesIncomplete(false);
    setNotice(entry.updateId.startsWith("batch/") && ["committed", "rolledBack", "recovered"].includes(entry.status)
      ? "resourceCleanupDone" : "resourceRecovered");
    setHistory((previous) => previous?.filter((item) => item.updateId !== entry.updateId) ?? previous);
    await loadAll(current);
    if (!current()) return;
    try {
      await readHistory(current);
    } catch (cause) {
      if (current()) setError({ cause: normalizeError(cause), action: "history" });
    }
  }), [ask, instanceId, loadAll, readHistory, run, versionId]);

  const clearHistory = useCallback(async (confirmation: string) => await ask(confirmation, { tone: "danger" })
    && run("history.clear", async (current) => {
      let freed = 0;
      try {
        for (const resourceType of WORKSPACE_KINDS) {
          const cleared = await command<ClearedHistory>("clear_resource_update_history", { versionId, instanceId, resourceType });
          freed += cleared.freedBytes;
        }
      } finally {
        if (current()) await readHistory(current);
      }
      if (!current()) return;
      setNoticeParams({ bytes: freed });
      setNotice("historyCleared");
    }), [ask, instanceId, readHistory, run, versionId]);

  const applyUpdates = useCallback((targets: readonly ResourceUpdate[]) => run("update", async (current) => {
    const pending = targets.filter((update) => !update.manualOnly);
    if (!pending.length) return false;
    dropUpdateCheck(versionId, instanceId);
    const updates = pending.map((update) => ({
      resourceType: update.kind ?? (kind === "all" ? "mod" : kind),
      fileName: update.fileName,
      newVersionId: update.newVersionId,
      source: update.source,
      newFileId: update.newFileId ?? null,
    }));
    const failed = new Set<number>();
    let failure: LauncherError | undefined;
    let cleanupPending = false;
    if (updates.length === 1) {
      await command("update_resource", { versionId, instanceId, ...updates[0] });
    } else {
      const result = await command<{ failed: number[]; failure?: LauncherError; cleanupPending?: boolean }>("update_resources", {
        versionId, instanceId, updates,
      });
      cleanupPending = Boolean(result.cleanupPending);
      for (const index of result.failed) failed.add(index);
      if (result.failure) failure = normalizeError(result.failure);
    }
    const done = pending.filter((_, index) => !failed.has(index));
    const left = pending.filter((_, index) => failed.has(index));
    if (!current()) return;
    if (done.length) {
      const applied = new Set(done.map(workspaceFileKey));
      setUpdates((previous) => previous?.filter((item) => !applied.has(workspaceFileKey(item))) ?? previous);
      setNotice(cleanupPending ? "resourceCleanupPending" : "resourceUpdated");
      const present = await loadAll(current);
      if (!current()) return;
      // The scan controls retry buttons. Only the backend has version proof.
      if (!present) {
        setFiles([]);
        setUpdates(left.length ? left : null);
        setCurseforgeSkipped(false);
        setCurseforgeFailed(false);
        setUpdatesIncomplete(false);
      }
    }
    if (left.length && failure) {
      if (pending.length > 1) {
        setUnfinished({ done: done.length, total: pending.length, names: left.map((item) => item.name) });
      }
      throw failure;
    }
    return true;
  }), [instanceId, kind, loadAll, run, versionId]);
  const applyUpdate = useCallback((update: ResourceUpdate) => applyUpdates([update]), [applyUpdates]);

  const importPaths = useCallback((dropped?: string[], skipped = 0) => run("import", async (current) => {
    const paths = dropped ?? await pickLauncherPaths("localResources");
    if (!paths?.length || !current()) return;
    dropUpdateCheck(versionId, instanceId);
    // Keep the whole selection in one command, including files outside the shown type.
    const fits = (path: string) => kind !== "all" && path.toLowerCase().endsWith(kind === "mod" ? ".jar" : ".zip");
    const resourceType = paths.some(fits) ? kind : "auto";
    try {
      await command("import_local_resources", { versionId, instanceId, resourceType, paths });
    } catch (cause) {
      if (current() && paths.length > 1) {
        const copied = normalizeError(cause).params.imported;
        const imported = Array.isArray(copied) ? copied : [];
        const names = paths.map((path) => path.split(/[\\/]/).at(-1) ?? path);
        setUnfinished({
          // Files flagged for inspection have no confirmed completion count.
          done: 0, total: paths.length, names: imported.length ? [] : names,
          completed: { action: "imported", names: imported },
        });
      }
      throw cause;
    } finally {
      if (current()) await loadAll(current);
    }
    if (!current()) return;
    setNoticeParams(skipped ? { count: skipped } : undefined);
    setNotice(skipped ? "resourceImportedOthersSkipped" : "resourceImported");
  }), [instanceId, kind, loadAll, run, versionId]);
  const importFiles = useCallback(() => importPaths(), [importPaths]);

  return {
    kind, setKind, view, setView, files, updates, history, curseforgeSkipped, curseforgeFailed, updatesIncomplete, checkingUpdates,
    busy, error, readError, notice, noticeParams, selectedFiles, selectedKeys, selectFile, selectVisible,
    clearSelection, refresh, toggle, toggleMany, deleteMany, deletingKeys, leavingFiles, forgetLeaving, checkUpdates, showHistory,
    rollback, recover, clearHistory, applyUpdate, applyUpdates, importFiles, importPaths, unfinished,
  };
}

interface WorldBackup {
  request: number;
  folderName: string;
  saved: boolean;
}

export function useWorlds(versionId: string, instanceId?: string) {
  const [worlds, setWorlds] = useState<World[]>([]);
  const [screenshots, setScreenshots] = useState<Screenshot[]>([]);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [worldName, setWorldName] = useState("");
  const [backup, setBackup] = useState<WorldBackup | null>(null);
  const [busy, setBusy] = useState(versionId && desktop ? "worlds" : "");
  const [error, setError] = useState<
    string | { code: string; fileName: string } | { code: string; world: World } | { code: string; importName: string }
  >("");
  const [notice, setNotice] = useState("");
  const generation = useRef(0);

  const refresh = useCallback(async () => {
    if (!versionId || !desktop) return;
    const request = ++generation.current;
    setBusy("worlds");
    setError("");
    // Two separate folders: one that cannot be read does not empty the other.
    const [nextWorlds, nextScreenshots] = await Promise.allSettled([
      command<World[]>("list_worlds", { versionId, instanceId }),
      command<Screenshot[]>("list_screenshots", { versionId, instanceId }),
    ]);
    if (request !== generation.current) return;
    setWorlds(nextWorlds.status === "fulfilled" ? nextWorlds.value : []);
    setScreenshots(nextScreenshots.status === "fulfilled" ? nextScreenshots.value : []);
    const failed = [nextWorlds, nextScreenshots].find((result) => result.status === "rejected");
    if (failed) setError(normalizeError(failed.reason).code);
    setBusy("");
  }, [instanceId, versionId]);

  useEffect(() => {
    ++generation.current;
    setWorlds([]);
    setWorldName("");
    setScreenshots([]);
    setBackup(null);
    setPreview(null);
    setError("");
    setNotice("");
    if (versionId && desktop) void refresh();
    return () => {
      ++generation.current;
    };
  }, [refresh, versionId]);

  const importWorld = useCallback(async (name = worldName) => {
    if (!desktop || busy) return;
    const request = ++generation.current;
    setBusy("import");
    setError("");
    try {
      const path = await pickLauncherPath("worldRead");
      if (typeof path !== "string" || request !== generation.current) return;
      await command("import_world", { versionId, instanceId, path, name: name.trim() || undefined });
      if (request !== generation.current) return;
      setWorldName("");
      setNotice("worldImported");
      await refresh();
    } catch (cause) {
      if (request === generation.current) setError({ code: normalizeError(cause).code, importName: name });
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, refresh, versionId, worldName]);

  const clearBackup = useCallback((request: number) => {
    setBackup((current) => current?.request === request ? null : current);
  }, []);

  const backupWorld = useCallback(async (world: World) => {
    if (!desktop || busy) return;
    const request = ++generation.current;
    setBackup(null);
    setNotice((current) => current === "worldBackedUp" ? "" : current);
    setBusy("picker");
    setError("");
    try {
      const outputPath = await pickLauncherPath("worldWrite", `${world.folderName}.zip`);
      if (!outputPath || request !== generation.current) return;
      const pending = { request, folderName: world.folderName, saved: false };
      setBackup(pending);
      setBusy(`backup:${world.folderName}`);
      await command("backup_world", { versionId, instanceId, worldFolder: world.folderName, outputPath });
      if (request !== generation.current) return;
      setBackup({ ...pending, saved: true });
      setNotice("worldBackedUp");
    } catch (cause) {
      if (request === generation.current) {
        setError({ code: normalizeError(cause).code, world });
        setBackup(null);
      }
    } finally {
      if (request === generation.current) setBusy("");
      else clearBackup(request);
    }
  }, [busy, clearBackup, instanceId, versionId]);

  const readScreenshot = useCallback(async (fileName: string) => {
    if (!desktop || busy) return;
    const request = ++generation.current;
    setBusy("preview");
    setError("");
    try {
      const result = await command<Preview>("read_screenshot", { versionId, instanceId, fileName });
      if (request === generation.current) setPreview(result);
    } catch (cause) {
      if (request !== generation.current) return;
      setError({ code: normalizeError(cause).code, fileName });
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, versionId]);

  return {
    worlds, screenshots, preview, worldName, setWorldName, busy, notice, importWorld, backupWorld, backup, clearBackup, readScreenshot,
    error: typeof error === "string" ? error : error.code,
    retry: () => {
      if (typeof error === "string") return refresh();
      if ("world" in error) return backupWorld(error.world);
      if ("importName" in error) return importWorld(error.importName);
      return readScreenshot(error.fileName);
    },
    clearPreview: () => setPreview(null),
  };
}

export function useInstanceBackups(instanceId: string) {
  const [snapshot, setSnapshot] = useState<InstanceBackupList>({ backups: [], warnings: [], recovery: null });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const generation = useRef(0);
  const shown = useRef(instanceId);
  const refresh = useCallback(async () => {
    // A refresh kept from before an instance switch must not list its own backups here.
    if (!desktop || shown.current !== instanceId) return;
    const request = ++generation.current;
    setBusy(true);
    setError("");
    try {
      const next = await command<InstanceBackupList>("list_instance_backups", { instanceId });
      if (request === generation.current) setSnapshot(next);
    } catch (cause) {
      if (request === generation.current) setError(normalizeError(cause).code);
    } finally {
      if (request === generation.current) setBusy(false);
    }
  }, [instanceId]);
  useEffect(() => {
    shown.current = instanceId;
    // Listing reads archive manifests. Wait for an explicit dialog request.
    setSnapshot({ backups: [], warnings: [], recovery: null });
    setBusy(false);
    setError("");
    return () => { generation.current++; };
  }, [instanceId]);
  return { ...snapshot, busy, error, refresh };
}
