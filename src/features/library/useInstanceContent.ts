import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { pickLauncherPaths, pickLauncherPath } from "../../lib/nativePaths";
import { command, desktop } from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import { displayName } from "./localContentFilter";
import type {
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
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [noticeParams, setNoticeParams] = useState<Record<string, unknown> | undefined>(undefined);
  const generation = useRef(0);
  const preservedNotice = useRef<string | null>(null);

  const selectionArgs = useCallback(() => ({ versionId, instanceId, resourceType: kind }), [instanceId, kind, versionId]);
  const report = useCallback((request: number, cause: unknown) => {
    if (request === generation.current) setError(normalizeError(cause).code);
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

  const refresh = useCallback(async () => {
    if (!versionId || !desktop) return;
    const request = ++generation.current;
    setBusy("files");
    setError("");
    try {
      const result = await command<LocalResource[]>("list_local_resources", selectionArgs());
      if (request === generation.current) setFiles(result);
    } catch (cause) {
      if (request === generation.current) setFiles([]);
      report(request, cause);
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
    setError("");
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
    setError("");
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
    setError("");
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
    setError("");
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
    setError("");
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
    setError("");
    setNotice("");
    try {
      const result = await command<{ deleted: string[] }>("delete_local_resources", {
        ...target,
        fileNames: targets.map((file) => file.fileName),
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
  }, [busy, confirm, report, selectionArgs]);

  const applyUpdate = useCallback(async (update: ResourceUpdate) => {
    if (!desktop || busy || update.manualOnly) return;
    const request = ++generation.current;
    const target = selectionArgs();
    setBusy(`update:${update.fileName}`);
    setError("");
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
    setError("");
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
    setError("");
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
    setError("");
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
      report(request, cause);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, kind, refresh, report, setKind, versionId]);

  const importFiles = useCallback(async () => {
    if (!desktop || busy) return;
    let paths: string[] | null = null;
    try { paths = await pickLauncherPaths("localResources"); }
    catch (cause) { setError(normalizeError(cause).code); return; }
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
  return [...unique.values()];
}

/** One stable key across folders: the same file name can exist in two of them. */
export function workspaceFileKey(file: LocalResource): string {
  return `${file.kind ?? "resourcepack"}:${file.fileName}`;
}

/** What a batch left as it was, beside the error that says why. */
export interface UnfinishedBatch {
  done: number;
  total: number;
  names: string[];
}

/** Applies one change per item and reports what worked, what did not and the
 * first reason. A batch that goes on after a failure still ends when its first
 * two items fail alike: a running game or a lost connection stops them all. */
async function runBatch<T>(items: readonly T[], stopAtFailure: boolean, change: (item: T) => Promise<unknown>) {
  const done: T[] = [];
  const left: T[] = [];
  const codes: string[] = [];
  for (const [index, item] of items.entries()) {
    try {
      await change(item);
      done.push(item);
    } catch (cause) {
      left.push(item);
      codes.push(normalizeError(cause).code);
      if (stopAtFailure || (!done.length && codes.length === 2 && codes[0] === codes[1])) {
        left.push(...items.slice(index + 1));
        break;
      }
    }
  }
  return { done, left, failure: codes[0] ?? "" };
}

/**
 * The Content tab's data: it loads the three resource folders together so the
 * type filter can show real counts and "All" is a real list, not a promise.
 * Commands stay per folder because the backend owns `.disabled` renames.
 */
export function useWorkspaceContent(versionId: string, instanceId?: string) {
  const confirm = useConfirm();
  const [kind, setKindState] = useState<WorkspaceResourceKind>("all");
  const [view, setView] = useState<ResourceView>("files");
  const [files, setFiles] = useState<LocalResource[]>([]);
  const [selectedKeys, setSelectedKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [updates, setUpdates] = useState<ResourceUpdate[] | null>(null);
  const [history, setHistory] = useState<ResourceHistory[] | null>(null);
  const [curseforgeSkipped, setCurseforgeSkipped] = useState(false);
  const [curseforgeFailed, setCurseforgeFailed] = useState(false);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [busy, setBusy] = useState(versionId && desktop ? "files" : "");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [noticeParams, setNoticeParams] = useState<Record<string, unknown> | undefined>(undefined);
  const [unfinished, setUnfinished] = useState<UnfinishedBatch | null>(null);
  const generation = useRef(0);

  // It explains the error shown with it; every action clears that one first.
  useEffect(() => { if (!error) setUnfinished(null); }, [error]);

  const readAllFiles = useCallback(async (): Promise<LocalResource[]> => {
    const lists = await Promise.all(WORKSPACE_KINDS.map(async (resourceType) => {
      const result = await command<LocalResource[]>("list_local_resources", { versionId, instanceId, resourceType });
      return (Array.isArray(result) ? result : []).map((file) => ({ ...file, kind: resourceType }));
    }));
    return lists.flat();
  }, [instanceId, versionId]);

  const loadAll = useCallback(async (): Promise<LocalResource[] | null> => {
    if (!versionId || !desktop) return null;
    const request = ++generation.current;
    setBusy("files");
    setError("");
    try {
      const next = await readAllFiles();
      if (request === generation.current) setFiles(next);
      return request === generation.current ? next : null;
    } catch (cause) {
      if (request === generation.current) setError(normalizeError(cause).code);
      return null;
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [readAllFiles, versionId]);

  useEffect(() => {
    ++generation.current;
    setView("files");
    setFiles([]);
    setSelectedKeys(new Set());
    setUpdates(null);
    setHistory(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setCheckingUpdates(false);
    setError("");
    setNotice("");
    setNoticeParams(undefined);
    if (versionId && desktop) void loadAll();
    return () => { ++generation.current; };
  }, [loadAll, versionId]);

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

  const toggle = useCallback(async (file: LocalResource) => {
    if (!desktop || busy) return;
    const resourceType = file.kind ?? "resourcepack";
    const request = ++generation.current;
    setBusy(`toggle:${file.fileName}`);
    setError("");
    setNotice("");
    try {
      await command("toggle_resource", { versionId, instanceId, resourceType, fileName: file.fileName });
      if (request !== generation.current) return;
      const renamed = file.enabled
        ? `${file.fileName}.disabled`
        : file.fileName.replace(/\.disabled$/, "");
      setSelectedKeys((previous) => {
        const from = workspaceFileKey(file);
        if (!previous.has(from)) return previous;
        const next = new Set(previous);
        next.delete(from);
        next.add(`${resourceType}:${renamed}`);
        return next;
      });
      setNoticeParams(undefined);
      setNotice("resourceToggled");
      await loadAll();
    } catch (cause) {
      if (request === generation.current) setError(normalizeError(cause).code);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, loadAll, versionId]);

  const toggleMany = useCallback(async (targets: LocalResource[], enabled: boolean) => {
    if (!desktop || busy) return;
    const pending = targets.filter((file) => file.enabled !== enabled);
    if (!pending.length) return;
    const request = ++generation.current;
    setBusy("toggle:batch");
    setError("");
    setNotice("");
    const { done, left, failure } = await runBatch(pending, true, (file) => command("toggle_resource", {
      versionId,
      instanceId,
      resourceType: file.kind ?? "resourcepack",
      fileName: file.fileName,
    }));
    if (request !== generation.current) return;
    const renames = new Map(done.map((file) => {
      const renamed = enabled
        ? file.fileName.replace(/\.disabled$/, "")
        : file.fileName.endsWith(".disabled") ? file.fileName : `${file.fileName}.disabled`;
      return [workspaceFileKey(file), `${file.kind ?? "resourcepack"}:${renamed}`];
    }));
    setNoticeParams(undefined);
    if (!failure) setNotice("resourceToggled");
    // Read the folder after a failure as well: what was renamed before it has
    // its new name on disk, and the next action must address that one.
    const nextFiles = await loadAll();
    if (!nextFiles) return;
    if (failure) {
      setError(failure);
      setUnfinished({ done: done.length, total: pending.length, names: left.map(displayName) });
    }
    // The backend owns the `.disabled` rename, so move the selection to a
    // renamed file only when the refreshed folder actually contains it.
    // Guessing the name would strand the selection and hide the batch tray
    // when a command leaves the file name unchanged.
    const present = new Set(nextFiles.map(workspaceFileKey));
    setSelectedKeys((previous) => {
      let changed = false;
      const next = new Set<string>();
      for (const key of previous) {
        if (present.has(key)) {
          next.add(key);
          continue;
        }
        const renamed = renames.get(key);
        if (renamed && present.has(renamed)) {
          next.add(renamed);
        }
        changed = true;
      }
      return changed ? next : previous;
    });
  }, [busy, instanceId, loadAll, versionId]);

  const deleteMany = useCallback(async (targets: LocalResource[], confirmation: string) => {
    if (!desktop || busy || !targets.length || !await confirm(confirmation, { tone: "danger" })) return false;
    const request = ++generation.current;
    setBusy("delete:batch");
    setError("");
    setNotice("");
    const byKind = new Map<ResourceKind, string[]>();
    for (const file of targets) {
      const resourceType = file.kind ?? "resourcepack";
      byKind.set(resourceType, [...(byKind.get(resourceType) ?? []), file.fileName]);
    }
    try {
      let deleted = 0;
      for (const [resourceType, fileNames] of byKind) {
        const result = await command<{ deleted: string[] }>("delete_local_resources", {
          versionId, instanceId, resourceType, fileNames,
        });
        deleted += result?.deleted?.length ?? 0;
      }
      if (request !== generation.current) return true;
      const removed = new Set(targets.map(workspaceFileKey));
      setSelectedKeys((previous) => new Set([...previous].filter((key) => !removed.has(key))));
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      setNoticeParams({ count: deleted });
      setNotice("resourceDeleted");
      await loadAll();
      return true;
    } catch (cause) {
      if (request === generation.current) {
        setError(normalizeError(cause).code);
        // Keep the error visible; refresh the list best-effort after a failed delete.
        try {
          const nextFiles = await readAllFiles();
          if (request === generation.current) setFiles(nextFiles);
        } catch {
          // The deletion error is the useful message.
        }
      }
      return false;
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, confirm, instanceId, loadAll, readAllFiles, versionId]);

  const checkUpdates = useCallback(async () => {
    if (!versionId || !desktop || checkingUpdates) return;
    setView("updates");
    setUpdates(null);
    setCurseforgeSkipped(false);
    setCurseforgeFailed(false);
    setCheckingUpdates(true);
    setBusy("updates");
    setError("");
    setNotice("");
    try {
      const results = await Promise.all(WORKSPACE_KINDS.map(async (resourceType) => {
        const result = await command<ResourceUpdateCheck>("check_resource_updates", { versionId, instanceId, resourceType });
        return { resourceType, result };
      }));
      setUpdates(results.flatMap(({ resourceType, result }) =>
        (result?.updates ?? []).map((update) => ({ ...update, kind: resourceType }))));
      setCurseforgeSkipped(results.some(({ result }) => Boolean(result?.curseforgeSkipped)));
      setCurseforgeFailed(results.some(({ result }) => Boolean(result?.curseforgeError)));
    } catch (cause) {
      setUpdates(null);
      setError(normalizeError(cause).code);
    } finally {
      setCheckingUpdates(false);
      setBusy("");
    }
  }, [checkingUpdates, instanceId, versionId]);

  const showHistory = useCallback(async () => {
    if (!versionId || !desktop) return;
    setView("history");
    setHistory(null);
    setBusy("history");
    setError("");
    setNotice("");
    try {
      const lists = await Promise.all(WORKSPACE_KINDS.map(async (resourceType) => {
        const result = await command<ResourceHistory[]>("list_resource_update_history", { versionId, instanceId, resourceType });
        return (Array.isArray(result) ? result : []).map((entry) => ({ ...entry, kind: resourceType }));
      }));
      setHistory(uniqueHistory(lists.flat()));
    } catch (cause) {
      setHistory(null);
      setError(normalizeError(cause).code);
    } finally {
      setBusy("");
    }
  }, [instanceId, versionId]);

  const rollback = useCallback(async (entry: ResourceHistory, confirmation = entry.name) => {
    if (!desktop || busy || entry.canRecover || entry.status !== "committed"
      || !await confirm(confirmation, { tone: "danger" })) return;
    const resourceType = entry.kind ?? "resourcepack";
    setBusy(`rollback:${entry.updateId}`);
    setError("");
    setNotice("");
    try {
      const result = await command<RollbackResult>("rollback_resource_update", {
        versionId, instanceId, resourceType, updateId: entry.updateId,
      });
      setHistory((previous) => previous?.map((item) => item.updateId === result.updateId && item.kind === entry.kind
        ? { ...item, status: result.status } : item) ?? previous);
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      setNotice("resourceRolledBack");
      await loadAll();
    } catch (cause) {
      setError(normalizeError(cause).code);
    } finally {
      setBusy("");
    }
  }, [busy, confirm, instanceId, loadAll, versionId]);

  const recover = useCallback(async (entry: ResourceHistory, confirmation: string) => {
    if (!desktop || busy || !entry.canRecover || !await confirm(confirmation)) return;
    const resourceType = entry.kind ?? "resourcepack";
    setBusy(`recover:${entry.updateId}`);
    setError("");
    setNotice("");
    try {
      await command("recover_resource_update", {
        versionId, instanceId, resourceType, updateId: entry.updateId,
      });
      setUpdates(null);
      setCurseforgeSkipped(false);
      setCurseforgeFailed(false);
      setNotice("resourceRecovered");
      const lists = await Promise.all(WORKSPACE_KINDS.map(async (kindOfFolder) => {
        const entries = await command<ResourceHistory[]>("list_resource_update_history", {
          versionId, instanceId, resourceType: kindOfFolder,
        });
        return (Array.isArray(entries) ? entries : []).map((item) => ({ ...item, kind: kindOfFolder }));
      }));
      setHistory(uniqueHistory(lists.flat()));
      await loadAll();
    } catch (cause) {
      setError(normalizeError(cause).code);
    } finally {
      setBusy("");
    }
  }, [busy, confirm, instanceId, loadAll, versionId]);

  const applyUpdates = useCallback(async (targets: readonly ResourceUpdate[]) => {
    const pending = targets.filter((update) => !update.manualOnly);
    if (!desktop || !pending.length) return;
    const typeOf = (item: ResourceUpdate) => item.kind ?? (kind === "all" ? "mod" : kind);
    const key = (item: ResourceUpdate) => `${typeOf(item)}:${item.fileName}`;
    setError("");
    setNotice("");
    setNoticeParams(undefined);
    // One failed download does not cost the others theirs, and the last one's
    // success does not hide it.
    const { done, left, failure } = await runBatch(pending, false, async (update) => {
      setBusy(`update:${update.fileName}`);
      await command("update_resource", {
        versionId,
        instanceId,
        resourceType: typeOf(update),
        fileName: update.fileName,
        newVersionId: update.newVersionId,
        source: update.source,
        newFileId: update.newFileId ?? null,
      });
      setUpdates((previous) => previous?.filter((item) => key(item) !== key(update)) ?? previous);
    });
    let remaining = left;
    if (done.length) {
      setNotice("resourceUpdated");
      const nextFiles = await loadAll();
      if (!nextFiles) {
        // The update happened but the folder could not be read again: nothing
        // listed from before it is shown as still there.
        setUpdates(null);
        setFiles([]);
        setCurseforgeSkipped(false);
        setCurseforgeFailed(false);
        setBusy("");
        return;
      }
      const listed = (item: ResourceUpdate) => nextFiles.some((file) =>
        file.fileName === item.fileName && (file.kind ?? typeOf(item)) === typeOf(item));
      setUpdates((previous) => previous?.filter(listed) ?? previous);
      // An update brings its required dependencies along; a file replaced that
      // way has nothing left to update.
      remaining = left.filter(listed);
    }
    if (remaining.length) {
      setError(failure);
      if (pending.length > 1) {
        setUnfinished({ done: pending.length - remaining.length, total: pending.length, names: remaining.map((item) => item.name) });
      }
    }
    setBusy("");
  }, [instanceId, kind, loadAll, versionId]);
  const applyUpdate = useCallback((update: ResourceUpdate) => applyUpdates([update]), [applyUpdates]);

  /** `skipped` counts dropped files of other types, so none disappears without a word. */
  const importPaths = useCallback(async (paths: string[], skipped = 0) => {
    if (!desktop || !paths.length) return;
    // Files that fit the type on screen go there. For the rest the backend
    // reads what each archive holds: a ZIP can be a resource or a shader pack.
    const fits = (path: string) => kind !== "all" && path.toLowerCase().endsWith(kind === "mod" ? ".jar" : ".zip");
    const groups = [
      { resourceType: kind, paths: paths.filter(fits) },
      { resourceType: "auto", paths: paths.filter((path) => !fits(path)) },
    ].filter((group) => group.paths.length);
    setBusy("import");
    setError("");
    setNotice("");
    setNoticeParams(undefined);
    const { done, left, failure } = await runBatch(groups, false, (group) =>
      command("import_local_resources", { versionId, instanceId, ...group }));
    if (done.length) await loadAll();
    if (done.length && !failure) {
      setNoticeParams(skipped ? { count: skipped } : undefined);
      setNotice(skipped ? "resourceImportedOthersSkipped" : "resourceImported");
    }
    if (failure) {
      setError(failure);
      if (done.length) {
        const names = left.flatMap((group) => group.paths.map((path) => path.split(/[\\/]/).at(-1) ?? path));
        setUnfinished({ done: paths.length - names.length, total: paths.length, names });
      }
    }
    setBusy("");
  }, [instanceId, kind, loadAll, versionId]);

  const importFiles = useCallback(async () => {
    if (!desktop || busy) return;
    let paths: string[] | null = null;
    try { paths = await pickLauncherPaths("localResources"); }
    catch (cause) { setError(normalizeError(cause).code); return; }
    if (!paths?.length) return;
    await importPaths(paths);
  }, [busy, importPaths]);

  return {
    kind, setKind, view, setView, files, updates, history, curseforgeSkipped, curseforgeFailed, checkingUpdates,
    busy, error, notice, noticeParams, selectedFiles, selectedKeys, selectFile, selectVisible,
    clearSelection, refresh: loadAll, toggle, toggleMany, deleteMany, checkUpdates, showHistory,
    rollback, recover, applyUpdate, applyUpdates, importFiles, importPaths, unfinished,
  };
}

export function useWorlds(versionId: string, instanceId?: string) {
  const { t } = useTranslation();
  const [worlds, setWorlds] = useState<World[]>([]);
  const [screenshots, setScreenshots] = useState<Screenshot[]>([]);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [worldName, setWorldName] = useState("");
  const [busy, setBusy] = useState(versionId && desktop ? "worlds" : "");
  const [error, setError] = useState<string | { code: string; fileName: string }>("");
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
    setScreenshots([]);
    setPreview(null);
    setError("");
    setNotice("");
    if (versionId && desktop) void refresh();
    return () => {
      ++generation.current;
    };
  }, [refresh, versionId]);

  const importWorld = useCallback(async () => {
    if (!desktop || busy) return;
    let path: string | null = null;
    try { path = await pickLauncherPath("worldRead"); }
    catch (cause) { setError(normalizeError(cause).code); return; }
    if (typeof path !== "string") return;
    const request = ++generation.current;
    setBusy("import");
    setError("");
    try {
      await command("import_world", { versionId, instanceId, path, name: worldName.trim() || undefined });
      if (request !== generation.current) return;
      setWorldName("");
      setNotice("worldImported");
      await refresh();
    } catch (cause) {
      if (request === generation.current) setError(normalizeError(cause).code);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, refresh, t, versionId, worldName]);

  const backupWorld = useCallback(async (world: World) => {
    if (!desktop || busy) return;
    let outputPath: string | null = null;
    try { outputPath = await pickLauncherPath("worldWrite", `${world.folderName}.zip`); }
    catch (cause) { setError(normalizeError(cause).code); return; }
    if (!outputPath) return;
    const request = ++generation.current;
    setBusy(`backup:${world.folderName}`);
    setError("");
    try {
      await command("backup_world", { versionId, instanceId, worldFolder: world.folderName, outputPath });
      if (request !== generation.current) return;
      setNotice("worldBackedUp");
    } catch (cause) {
      if (request === generation.current) setError(normalizeError(cause).code);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, t, versionId]);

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
    worlds, screenshots, preview, worldName, setWorldName, busy, notice, importWorld, backupWorld, readScreenshot,
    error: typeof error === "string" ? error : error.code,
    retry: () => typeof error === "string" ? refresh() : readScreenshot(error.fileName),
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
    setSnapshot({ backups: [], warnings: [], recovery: null });
    void refresh();
    return () => { generation.current++; };
  }, [instanceId, refresh]);
  return { ...snapshot, busy, error, refresh };
}
