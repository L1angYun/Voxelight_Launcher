import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLeaveConfirmation } from "../../app/leaveGuard";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { useLauncher } from "../../app/controller/LauncherProvider";
import type { Instance } from "../../lib/launcher";
import { checkQueue, runBatch, toggleItem, type CheckedItem, type FilePin, type QueueItem, type QueueTarget } from "./installQueue";

interface Review {
  scope: string;
  phase: "checking" | "ready" | "installing" | "finished";
  rows: CheckedItem[];
  cancelled?: boolean;
  completed?: number;
}
interface Operation {
  scope: string;
  valid: () => boolean;
  cancelled: boolean;
  installing: boolean;
}

export function useInstallQueue(options: {
  instance?: Instance;
  bound: boolean;
  profile?: { gameVersion: string; loader: string | null };
  busy: boolean;
  installingKey?: string;
  install: (item: QueueItem, target: QueueTarget, pin: FilePin, current: () => boolean) => Promise<void>;
  cancel: () => Promise<void>;
  onSuccess: (count: number) => void;
  onError: (cause: unknown) => void;
}) {
  const { watchSelection, run } = useLauncher();
  const { instance } = options;
  const scope = instance ? JSON.stringify([instance.id, instance.versionId, instance.gameDirectory]) : "";
  const [lists, setLists] = useState<Record<string, QueueItem[]>>({});
  const items = lists[scope] ?? [];
  const [review, setReview] = useState<Review>();
  const [minimized, setMinimized] = useState(false);
  const [stopping, setStopping] = useState(false);
  const operation = useRef<Operation | undefined>(undefined);
  const latest = useRef("");
  const identity = JSON.stringify([scope, options.profile?.gameVersion, options.profile?.loader, instance?.loader, instance?.loaderVersion, options.bound]);
  latest.current = identity;
  const installing = review?.phase === "installing";
  const busy = options.busy || installing;

  useEffect(() => () => {
    const active = operation.current;
    if (active) active.cancelled = true;
    operation.current = undefined;
  }, []);
  useEffect(() => {
    const active = operation.current;
    if (active && !active.valid()) {
      // A changed target invalidates the rest of this batch, even if the
      // same instance reappears before the current task completes.
      active.cancelled = true;
      if (!active.installing) {
        operation.current = undefined;
        setReview(undefined);
      }
    }
  }, [identity]);

  function update(key: string, change: (list: QueueItem[]) => QueueItem[]) {
    setLists(previous => ({ ...previous, [key]: change(previous[key] ?? []) }));
  }
  function remove(key: string) {
    update(scope, list => list.filter(item => item.key !== key));
  }
  function close() {
    if (operation.current?.installing) { setMinimized(true); return; }
    operation.current = undefined;
    setReview(undefined);
  }

  async function check() {
    if (operation.current?.installing) { setMinimized(false); return; }
    if (!instance || !items.length || busy) return;
    const kept = options.bound ? () => true : watchSelection();
    const active: Operation = {
      scope, cancelled: false, installing: false,
      valid: () => operation.current === active && !active.cancelled && identity === latest.current && kept(),
    };
    operation.current = active;
    setReview({ scope, phase: "checking", rows: [] });
    const rows = await checkQueue(items, { instanceId: instance.id, versionId: instance.versionId }, active.valid);
    if (active.valid()) setReview({ scope, phase: "ready", rows });
    else if (operation.current === active) close();
  }

  async function requestLeave(confirm: () => Promise<boolean>) {
    const active = operation.current;
    if (!active?.installing || active.cancelled) return true;
    if (!await confirm()) return false;
    // The task already handed to Downloads can finish. Stop before the
    // next dispatch, including during the outgoing page transition.
    active.cancelled = true;
    return true;
  }

  const { t } = useTranslation();
  const ask = useConfirm();
  useLeaveConfirmation(installing, () => requestLeave(() => ask(t("discover:queue.leave"), {
    title: t("discover:queue.title"),
    confirmLabel: t("discover:queue.stopRemaining"),
    cancelLabel: t("common:leaveGuard.stay"),
    tone: "danger",
  })));

  async function cancel() {
    const active = operation.current;
    if (!active?.installing) { close(); return; }
    if (active.cancelled) return;
    active.cancelled = true;
    setStopping(true);
    try { await options.cancel(); }
    catch (error) { options.onError(error); }
  }

  async function confirm() {
    const active = operation.current;
    if (!instance || busy || !active || active.installing || review?.phase !== "ready") return;
    if (!active.valid() || active.scope !== scope) { close(); return; }
    active.installing = true;
    setReview({ ...review, phase: "installing" });
    const target = { instanceId: instance.id, versionId: instance.versionId };
    const remaining = new Set(items.map(item => item.key));
    const result = await run("resource.install", () => runBatch(
      review.rows, active.valid,
      (item, pin) => options.install(item, target, pin, active.valid),
      item => {
        remaining.delete(item.key);
        remove(item.key);
        setReview(prev => prev && { ...prev, rows: prev.rows.filter(row => row.item.key !== item.key) });
      },
    ));
    if (operation.current !== active) return;
    active.installing = false;
    setMinimized(false);
    setStopping(false);
    const completed = items.length - remaining.size;
    if (!remaining.size) {
      options.onSuccess(completed);
      close();
    } else if (active.scope === scope && identity === latest.current) {
      const rows = review.rows.filter(row => remaining.has(row.item.key)).map(row => ({
        ...row, error: result?.failures.get(row.item.key) ?? row.error,
      }));
      setReview({ scope, rows, phase: "finished", completed, cancelled: active.cancelled || result?.cancelled });
    } else close();
  }

  return {
    items, instance, busy, installing, stopping, check, confirm, cancel, close, requestLeave,
    installingKey: options.installingKey,
    minimized: minimized && review?.scope === scope,
    review: !minimized && review?.scope === scope ? review : undefined,
    toggle(item: QueueItem) {
      if (!busy && instance) update(scope, list => toggleItem(list, item));
    },
    remove, clear: () => update(scope, () => []),
  };
}

export type InstallQueue = ReturnType<typeof useInstallQueue>;
