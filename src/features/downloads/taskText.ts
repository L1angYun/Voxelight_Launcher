import type { TFunction } from "i18next";
import { localizedErrorParams } from "../../lib/errorReasons";
import { normalizeError, type LauncherError } from "../../lib/errors";
import type { DownloadTask } from "./useDownloadTasks";

/** The short name a task goes by outside the Downloads page: its target, or its kind. */
export function taskTitle(task: DownloadTask, t: TFunction): string {
  const target = (task.displayTarget || task.target).trim().split(/[\\/]/).filter(Boolean).at(-1) ?? "";
  const targetIsId = /^(?:[0-9a-f]{32}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/i.test(target);
  return target && !targetIsId && target !== "." && target !== ".." ? target
    : t(`downloads:tasks.kind.${task.kind}`, { defaultValue: t("downloads:tasks.kind.unknown") });
}

/** Why a download command was refused, in the user's language: the Downloads texts first, then the app's. */
export function downloadErrorText(error: LauncherError, t: TFunction, fallback: string): string {
  return t([`downloads:errors.${error.code}`, `shell:errors.${error.code}`, `accounts:errors.${error.code}`], {
    ...localizedErrorParams(error.code, error.params, t),
    defaultValue: fallback,
  });
}

/** Why a task stopped, in the user's language. */
export function taskFailure(task: DownloadTask, t: TFunction): string {
  const cause = normalizeError(task.cause ?? task.error);
  const fallback = task.status === "interrupted"
    ? t(task.retryable ? "downloads:interruptedDescription" : "downloads:interruptedNoRetry")
    : t("downloads:errors.taskFailed");
  return downloadErrorText(cause, t, task.error ? cause.detail || fallback : fallback);
}
