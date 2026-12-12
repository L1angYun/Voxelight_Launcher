// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { DownloadTask } from "./useDownloadTasks";
import { useRetriedTaskRefresh } from "./useRetriedTaskRefresh";

let root: Root;
let container: HTMLDivElement;
const refresh = vi.fn(async () => true);

const task = (id: string, status: string, retriedFrom: string | null = "first"): DownloadTask => ({
  id, status, retriedFrom, kind: "modpack", target: "pack", label: "Pack", stage: status, completed: 0, total: 0,
  bytesCompleted: 0, bytesTotal: 0, message: "", createdAt: "2026-12-12T08:00:00Z", updatedAt: "2026-12-12T08:00:00Z",
});

function Probe({ tasks, loading }: { tasks: DownloadTask[]; loading: boolean }) {
  useRetriedTaskRefresh(tasks, loading, refresh);
  return null;
}
const show = (tasks: DownloadTask[], loading = false) => act(async () => root.render(<Probe tasks={tasks} loading={loading} />));

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  refresh.mockClear();
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => act(() => root.unmount()));

it("reads the instances again once when a retried install finishes", async () => {
  await show([], true);
  await show([task("a", "running")]);
  expect(refresh).not.toHaveBeenCalled();
  await show([task("a", "completed")]);
  await show([task("a", "completed"), task("b", "running")]);
  expect(refresh).toHaveBeenCalledTimes(1);
  // Two that end in one snapshot need one read; a short one may never show as running.
  await show([task("a", "completed"), task("b", "completed"), task("c", "completed")]);
  expect(refresh).toHaveBeenCalledTimes(2);
});

it("leaves history, first installs and failures alone", async () => {
  await show([], true);
  await show([task("old", "completed")]);
  await show([task("old", "completed"), task("first", "completed", null), task("bad", "failed")]);
  expect(refresh).not.toHaveBeenCalled();
});
