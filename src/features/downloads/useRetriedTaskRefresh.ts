import { useEffect, useRef } from "react";
import type { DownloadTask } from "./useDownloadTasks";

/**
 * A retry runs on its own in the backend: no dialog waits for it, so nothing
 * reads the instances again when it ends. This does, once per finished retry.
 */
export function useRetriedTaskRefresh(
  tasks: readonly DownloadTask[],
  loading: boolean,
  refresh: () => Promise<unknown>,
) {
  const handled = useRef<Set<string> | null>(null);
  useEffect(() => {
    const finished = tasks.filter((task) => task.retriedFrom && task.status === "completed");
    if (!handled.current) {
      // What the first list already holds was read with the launcher's own data.
      if (!loading) handled.current = new Set(finished.map((task) => task.id));
      return;
    }
    const fresh = finished.filter((task) => !handled.current!.has(task.id));
    for (const task of fresh) handled.current.add(task.id);
    if (fresh.length) void refresh();
  }, [loading, refresh, tasks]);
}
