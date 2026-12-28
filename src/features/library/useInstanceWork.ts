import { useSyncExternalStore } from "react";
import { useLauncher } from "../../app/controller/LauncherProvider";

// A task can outlive the drawer that started it.
const pending = new Set<string>();
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function useInstanceWork(instanceId: string, kind: "backup" | "copy") {
  const { run } = useLauncher();
  const key = kind + ":" + instanceId;
  const busy = useSyncExternalStore(subscribe, () => pending.has(key));
  const start = async (label: string, task: () => Promise<void>) => {
    if (pending.has(key)) return;
    pending.add(key);
    listeners.forEach((listener) => listener());
    try {
      await run(label, task, kind === "copy" ? key : undefined);
    } finally {
      pending.delete(key);
      listeners.forEach((listener) => listener());
    }
  };
  return { busy, start };
}
