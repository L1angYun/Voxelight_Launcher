import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { command, events } from "../../lib/launcher";
import { normalizeError, type LauncherError } from "../../lib/errors";

export interface DownloadTask {
  id: string;
  kind: string;
  target: string;
  label: string;
  displayTarget?: string | null;
  resultGameFolder?: string | null;
  resultInstanceId?: string | null;
  status: string;
  stage: string;
  completed: number;
  total: number;
  bytesCompleted: number;
  bytesTotal: number;
  networkBytes?: number;
  remainingBytes?: number;
  message: string;
  error?: string | null;
  /** The error as a code and its parameters, where the backend knows one. */
  cause?: { code: string; params: Record<string, unknown>; detail?: string };
  createdAt: string;
  updatedAt: string;
  /** Computed by the backend: the task ended and it knows how to run it again. */
  retryable?: boolean;
  /** Only set when the scheduler no longer needs the interrupted row. */
  interruptionAction?: "restart" | "dismiss";
  /** The task this one retried. */
  retriedFrom?: string | null;
}

export interface DownloadTaskSnapshot {
  revision: number;
  tasks: DownloadTask[];
}

export type DownloadTaskAction = "pause" | "resume" | "cancel" | "retry";

export interface RetryFailedResult {
  ids: string[];
  queued: number;
  skipped: number;
}

export interface ClearUnfinishedResult {
  tasks: number;
  bytes: number;
}

export interface DownloadTasksModel {
  tasks: DownloadTask[];
  active: DownloadTask[];
  history: DownloadTask[];
  rates: Record<string, number>;
  activeCount: number;
  busyTaskId: string | null;
  bulkBusy: boolean;
  loading: boolean;
  error: LauncherError | null;
  act(task: DownloadTask, action: DownloadTaskAction): Promise<void>;
  retryFailed(): Promise<RetryFailedResult | null>;
  clearUnfinished(): Promise<ClearUnfinishedResult | null>;
  refresh(): Promise<void>;
}

function strings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

/** The command returns ids; tolerate a plain id list too. */
function retryFailedResult(value: unknown, candidates: number, hiddenFailures: number): RetryFailedResult {
  if (Array.isArray(value)) {
    return { ids: strings(value), queued: value.length, skipped: Math.max(0, candidates - value.length) };
  }
  const record = typeof value === "object" && value !== null ? value as Record<string, unknown> : {};
  const ids = strings(record.ids).length ? strings(record.ids) : strings(record.queuedIds);
  const queued = count(record.queued) ?? ids.length;
  const skipped = count(record.skipped);
  return {
    ids,
    queued,
    // The scheduler counts every failed check as an unsupported retry.
    skipped: Math.max(0, skipped === null ? candidates - queued : skipped - hiddenFailures),
  };
}

function clearUnfinishedResult(value: unknown): ClearUnfinishedResult {
  if (Array.isArray(value)) {
    return { tasks: count(value[0]) ?? 0, bytes: count(value[1]) ?? 0 };
  }
  const record = typeof value === "object" && value !== null ? value as Record<string, unknown> : {};
  return {
    tasks: count(record.tasks) ?? count(record.removed) ?? count(record.removedTasks) ?? count(record.count) ?? 0,
    bytes: count(record.bytes) ?? count(record.bytesFreed) ?? count(record.freedBytes) ?? count(record.freed) ?? 0,
  };
}

const liveStatuses = new Set(["queued", "running", "paused"]);
const activeOrder: Record<string, number> = { running: 0, queued: 1, paused: 2 };

// Content checks share the scheduler but report results and errors in the instance.
// Keep older character previews only if they recorded actual files.
function isVisibleDownload(task: DownloadTask): boolean {
  return task.kind !== "resource-check"
    && !(task.kind === "default-skin" && task.completed === 0 && task.total === 0);
}

export function visibleDownloadTasks(tasks: readonly DownloadTask[]): DownloadTask[] {
  return tasks.filter(isVisibleDownload);
}

export function isClearableDownload(task: DownloadTask): boolean {
  return task.status === "completed" || task.status === "failed" || task.status === "cancelled"
    || (task.status === "interrupted" && task.interruptionAction != null);
}

/**
 * Splits tasks into the active list (running, then queued, then paused) and the
 * history, both newest first. Every view of the tasks uses this one order, so a
 * snapshot shown before a model loads lists the same rows the model will.
 */
export function groupDownloadTasks(tasks: readonly DownloadTask[]): { active: DownloadTask[]; history: DownloadTask[] } {
  const active: DownloadTask[] = [], history: DownloadTask[] = [];
  const updated = new Map<string, number>();
  for (const task of tasks) {
    if (!isVisibleDownload(task)) continue;
    (liveStatuses.has(task.status) ? active : history).push(task);
    updated.set(task.id, Date.parse(task.updatedAt) || 0);
  }
  const newest = (a: DownloadTask, b: DownloadTask) => updated.get(b.id)! - updated.get(a.id)!;
  active.sort((a, b) => (activeOrder[a.status] ?? 3) - (activeOrder[b.status] ?? 3) || newest(a, b));
  history.sort(newest);
  return { active, history };
}

export function taskActions(status: string, retryable = false): DownloadTaskAction[] {
  if (["failed", "interrupted", "cancelled"].includes(status)) {
    return retryable ? ["retry"] : [];
  }
  if (status === "running") return ["pause", "cancel"];
  if (status === "paused") return ["resume", "cancel"];
  if (status === "queued") return ["cancel"];
  return [];
}

export function useDownloadTasks(): DownloadTasksModel {
  const [{ tasks, revision }, setSnapshot] = useState<DownloadTaskSnapshot>({ revision: -1, tasks: [] });
  const [rates, setRates] = useState<Record<string, number>>({});
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [bulkBusy, setBulkBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<LauncherError | null>(null);
  const previousTasks = useRef<DownloadTask[]>([]);
  const hiddenFailures = useRef(0);
  const mounted = useRef(false);
  const lifecycle = useRef(0);
  const appliedRevision = useRef(-1);
  const refreshRequest = useRef(0);
  const refreshing = useRef(false);
  const busy = useRef(false);

  const applyTasks = useCallback(({ revision, tasks: next }: DownloadTaskSnapshot) => {
    if (!mounted.current || revision <= appliedRevision.current) return;
    appliedRevision.current = revision;
    const visible = visibleDownloadTasks(next);
    hiddenFailures.current = next.filter(task => task.status === "failed" && !isVisibleDownload(task)).length;
    const previous = new Map(previousTasks.current.map((task) => [task.id, task]));
    const nextRates: Record<string, number> = {};
    for (const task of visible) {
      const before = previous.get(task.id);
      if (!before || task.status !== "running" || before.status !== "running") continue;
      const elapsed = (Date.parse(task.updatedAt) - Date.parse(before.updatedAt)) / 1000;
      const bytes = (task.networkBytes ?? 0) - (before.networkBytes ?? 0);
      if (elapsed > 0 && bytes > 0) nextRates[task.id] = bytes / elapsed;
    }
    previousTasks.current = visible;
    setSnapshot({ revision, tasks: visible });
    setRates(nextRates);
  }, []);

  const refresh = useCallback(async (force = false) => {
    if (!mounted.current || (refreshing.current && !force)) return;
    const request = ++refreshRequest.current;
    const session = lifecycle.current;
    const current = () => lifecycle.current === session && request === refreshRequest.current;
    const baseline = appliedRevision.current;
    refreshing.current = true;
    setLoading(true);
    try {
      const result = await command<DownloadTaskSnapshot>("list_download_tasks");
      if (!current()) return;
      applyTasks(result);
      setError(null);
    } catch (cause) {
      if (current() && appliedRevision.current === baseline) setError(normalizeError(cause));
    } finally {
      if (current()) {
        refreshing.current = false;
        setLoading(false);
      }
    }
  }, [applyTasks]);

  useEffect(() => {
    const session = ++lifecycle.current;
    mounted.current = true;
    const disposer = events<DownloadTaskSnapshot>("launcher://tasks", (next) => {
      if (lifecycle.current === session) applyTasks(next);
    });
    // An event may land before this snapshot returns; only a later revision can replace it.
    void disposer.then(() => {
      if (lifecycle.current === session) void refresh();
    }).catch(cause => {
      if (lifecycle.current !== session) return;
      setError(normalizeError(cause));
      setLoading(false);
    });
    return () => {
      ++lifecycle.current;
      mounted.current = false;
      refreshing.current = false;
      busy.current = false;
      void disposer.then(dispose => dispose()).catch(() => {});
    };
  }, [applyTasks, refresh]);

  const act = useCallback(async (task: DownloadTask, action: DownloadTaskAction) => {
    const current = previousTasks.current.find(item => item.id === task.id);
    if (!mounted.current || busy.current || !current || !taskActions(current.status, current.retryable).includes(action)) return;
    const session = lifecycle.current;
    busy.current = true;
    setBusyTaskId(task.id);
    setError(null);
    try {
      if (action === "pause" || action === "resume") {
        const result = await command<DownloadTaskSnapshot>("set_download_paused", { taskId: task.id, paused: action === "pause" });
        if (lifecycle.current === session) applyTasks(result);
      } else if (action === "cancel") {
        const result = await command<DownloadTaskSnapshot>("cancel_download_task", { taskId: task.id });
        if (lifecycle.current === session) applyTasks(result);
      } else {
        await command<string>("retry_download_task", { taskId: task.id });
        if (lifecycle.current === session) await refresh();
      }
    } catch (cause) {
      if (lifecycle.current === session) setError(normalizeError(cause));
    } finally {
      if (lifecycle.current === session) {
        busy.current = false;
        setBusyTaskId(null);
      }
    }
  }, [applyTasks, refresh]);

  const retryFailed = useCallback(async (): Promise<RetryFailedResult | null> => {
    if (!mounted.current || busy.current) return null;
    const session = lifecycle.current;
    const candidates = previousTasks.current.filter(task => task.status === "failed" && task.retryable).length;
    if (!candidates) return null;
    const skippedChecks = hiddenFailures.current;
    busy.current = true;
    setBulkBusy(true);
    setError(null);
    try {
      const result = retryFailedResult(await command<unknown>("retry_failed_downloads"), candidates, skippedChecks);
      if (lifecycle.current === session) await refresh();
      return result;
    } catch (cause) {
      if (lifecycle.current === session) setError(normalizeError(cause));
      return null;
    } finally {
      if (lifecycle.current === session) {
        busy.current = false;
        setBulkBusy(false);
      }
    }
  }, [refresh]);

  const clearUnfinished = useCallback(async (): Promise<ClearUnfinishedResult | null> => {
    if (!mounted.current || busy.current) return null;
    const session = lifecycle.current;
    const clearable = tasks.filter(isClearableDownload).length;
    if (!clearable) return null;
    busy.current = true;
    setBulkBusy(true);
    setError(null);
    try {
      // Clearing covers the whole journal, including hidden checks. The event
      // removing those rows may arrive before the command returns.
      const result = clearUnfinishedResult(await command<unknown>("clear_download_history", { expectedRevision: revision }));
      if (lifecycle.current === session) await refresh();
      return { ...result, tasks: Math.min(result.tasks, clearable) };
    } catch (cause) {
      const error = normalizeError(cause);
      if (lifecycle.current === session && error.code === "download.historyChanged") await refresh(true);
      if (lifecycle.current === session) setError(error);
      return null;
    } finally {
      if (lifecycle.current === session) {
        busy.current = false;
        setBulkBusy(false);
      }
    }
  }, [refresh, revision, tasks]);

  // This model outlives the Downloads page, so returning to it reuses prepared groups.
  const { active, history } = useMemo(() => groupDownloadTasks(tasks), [tasks]);

  return {
    tasks, active, history, rates, activeCount: active.length, busyTaskId, bulkBusy,
    loading, error, act, retryFailed, clearUnfinished, refresh,
  };
}
