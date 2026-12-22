import { useEffect, useEffectEvent, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { command, desktop, events } from "../lib/launcher";
import { taskTitle } from "../features/downloads/taskText";
import type { DownloadTask } from "../features/downloads/useDownloadTasks";
import { patchedLwjglFailure } from "../features/lwjgl/patchedLwjglNotice";
import { useLauncher } from "./controller/LauncherProvider";
import type { LauncherNotice } from "./controller/types";

function notify(id: string, title: string, body: string) {
  if (desktop) void command("show_notification", { id, title, body }).catch(() => {});
}

export function useNotificationClick(click: (id: string) => void) {
  const handle = useEffectEvent(click);
  useEffect(() => {
    const listener = events<string>("launcher://notification", id => handle(id));
    return () => { void listener.then(dispose => dispose()); };
  }, []);
}

export function useNotificationsDisabled() {
  const [disabled, setDisabled] = useState(false);
  useEffect(() => {
    if (!desktop) return;
    let current = 0;
    const check = () => {
      const request = ++current;
      void command<boolean | null>("notifications_disabled").catch(() => null).then(value => {
        if (request === current) setDisabled(value === true);
      });
    };
    check();
    window.addEventListener("focus", check);
    return () => { current++; window.removeEventListener("focus", check); };
  }, []);
  return disabled;
}

export function isGameCrash(notice: LauncherNotice | null): notice is LauncherNotice {
  if (notice?.kind !== "error" || (notice.code !== "game.crashed" && notice.code !== "game.exited")) return false;
  const { requestedStop, code } = notice.params ?? {};
  return !requestedStop && code !== 0 && (typeof code === "number" || Boolean(patchedLwjglFailure(notice)));
}

// Only display names belong on the lock screen. Never fall back to a raw path or endpoint.
function safeName(name: unknown, fallback: string, file = false) {
  if (typeof name !== "string" || !name.trim() || /[\\/@:]/.test(name)) return fallback;
  const stem = file ? name.replace(/\.(jar|mrpack|zip)$/i, "") : name;
  return /\b(?:\d{1,3}\.){3}\d{1,3}\b|\.[a-z]{2,}\b/i.test(stem) ? fallback : name;
}

// The shell already filters invisible previews and checks. Launch preparation,
// local maintenance and server starts also share this scheduler.
const downloads = new Set(["install", "resource", "modpack", "java", "loader", "server", "server-install",
  "resource-update", "modpack-update", "instance-create", "default-skin"]);

export function useNotifications(tasks: readonly DownloadTask[], loading: boolean) {
  const { t } = useTranslation();
  const { config, bootstrapped, notice, failedLaunch, data } = useLauncher();
  const enabled = bootstrapped && config.notificationsEnabled;
  const game = useEffectEvent((launch: boolean, instanceId: unknown, name?: unknown) => {
    if (!enabled) return;
    const instance = data.instances.find(item => item.id === instanceId);
    notify("game", t(launch ? "settings:notifications.launch" : "settings:notifications.crash"),
      safeName(instance?.name ?? name, "Minecraft"));
  });
  useEffect(() => {
    if (failedLaunch) game(true, failedLaunch.instanceId);
  }, [failedLaunch]);
  useEffect(() => {
    if (isGameCrash(notice)) game(false, notice.params?.instanceId, notice.params?.name);
  }, [notice]);

  const previous = useRef<Set<string> | null>(null);
  const batch = useRef({ done: 0, failed: 0, name: "" });
  useEffect(() => {
    if (!previous.current && loading) return;
    const finished = new Set<string>();
    let busy = false;
    for (const task of tasks) {
      if (!downloads.has(task.kind)) continue;
      if (["running", "queued", "paused"].includes(task.status)) busy = true;
      if (task.status !== "completed" && task.status !== "failed") continue;
      finished.add(task.id);
      // A short download may appear for the first time as a finished row.
      if (enabled && previous.current && !previous.current.has(task.id)) {
        const queue = batch.current;
        if (task.status === "completed") queue.done++;
        else queue.failed++;
        if (queue.done + queue.failed === 1) {
          const file = ["resource", "resource-update", "modpack"].includes(task.kind);
          queue.name = safeName(taskTitle(task, t), t("settings:notifications.view"), file);
        }
      }
    }
    previous.current = finished;
    if (enabled && busy) return;
    const { done, failed, name } = batch.current;
    batch.current = { done: 0, failed: 0, name: "" };
    if (!enabled || !done && !failed) return;
    const title = t(done ? "settings:notifications.done" : "settings:notifications.failed");
    const body = done + failed === 1 ? name
      : t(failed ? "settings:notifications.mixed" : "settings:notifications.count", { done, failed });
    notify("downloads", title, body);
  }, [tasks, loading, enabled, t]);
}

export function notifyLumen(t: TFunction, thread: number, approvals: number, instance?: string) {
  if (approvals) {
    notify("approval-" + thread, t("settings:notifications.approval"), t("settings:notifications.waiting", { total: approvals }));
  } else {
    notify("reply-" + thread, t("settings:notifications.reply"), safeName(instance, t("settings:notifications.view")));
  }
}
