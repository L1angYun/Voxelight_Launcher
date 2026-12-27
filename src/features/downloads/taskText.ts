import type { TFunction } from "i18next";
import { localizedErrorParams } from "../../lib/errorReasons";
import { normalizeError, type LauncherError } from "../../lib/errors";
import type { DownloadTask } from "./useDownloadTasks";

// The native resource task carries counts instead of a representative file.
// A colon cannot occur in a valid resource filename.
export function updateBatchTitle(task: DownloadTask, t: TFunction): string | undefined {
  const batch = task.kind === "resource-update" && /^batch:(\d+)(?::(\d+))?$/.exec(task.target);
  if (!batch) return;
  const total = Number(batch[1]);
  return batch[2] === undefined
    ? t(total === 1 ? "library:historyBatchOne" : "library:historyBatch", { total })
    : t("library:updatesCompleted", { done: total - Number(batch[2]), total });
}

/** The short name a task goes by outside the Downloads page: its target, or its kind. */
export function taskTitle(task: DownloadTask, t: TFunction): string {
  const batch = updateBatchTitle(task, t);
  if (batch) return batch;
  const target = (task.displayTarget || task.target).trim().split(/[\\/]/).filter(Boolean).at(-1) ?? "";
  const targetIsId = /^(?:[0-9a-f]{32}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/i.test(target);
  return target && !targetIsId && target !== "." && target !== ".." ? target
    : t(`downloads:tasks.kind.${task.kind}`, { defaultValue: t("downloads:tasks.kind.unknown") });
}

/** Why a download command was refused, in the user's language: the Downloads texts first, then the app's. */
export function downloadErrorText(error: LauncherError, t: TFunction, fallback: string): string {
  return t([`downloads:errors.${error.code}`, `shell:errors.${error.code}`, `accounts:errors.${error.code}`, `multiplayer:errors.${error.code}`], {
    ...localizedErrorParams(error.code, error.params, t),
    defaultValue: fallback,
  });
}

/** Why a task stopped, in the user's language. A native text without a code is Chinese at times: only a Chinese reader gets it. */
export function taskFailure(task: DownloadTask, t: TFunction, language: string): string {
  const cause = normalizeError(task.cause ?? task.error);
  const readable = task.error && cause.detail && (language.startsWith("zh") || !/\p{Script=Han}/u.test(cause.detail));
  const fallback = task.status === "interrupted"
    ? t(task.retryable ? "downloads:interruptedDescription"
      : task.interruptionAction === "restart" ? "downloads:interruptedRestart" : "downloads:interruptedNoRetry")
    : t("downloads:errors.taskFailed");
  return downloadErrorText(cause, t, readable ? cause.detail! : fallback);
}
