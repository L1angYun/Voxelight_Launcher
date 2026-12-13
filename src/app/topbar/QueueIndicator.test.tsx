// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import type { DownloadTask } from "../../features/downloads/useDownloadTasks";
import { QueueIndicator } from "./QueueIndicator";

vi.mock("../../design/useMotionTier", () => ({ useMotionTier: () => ({ tier: "none" }) }));
vi.mock("./QueuePopover", () => ({ QueuePopover: () => null }));

const task = (patch: Partial<DownloadTask>): DownloadTask => ({
  id: "t1", kind: "resource", target: "sodium.jar", status: "running", stage: "downloading", completed: 0, total: 1,
  bytesCompleted: 0, bytesTotal: 10, createdAt: "2026-12-12T00:00:00Z", updatedAt: "2026-12-12T00:00:00Z", ...patch,
} as DownloadTask);
let container: HTMLDivElement, root: Root;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

async function render(tasks: DownloadTask[]) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <QueueIndicator activeCount={0} attentionCount={0} recentlyCompleted={false} selected={false} tasks={tasks}
      onOpen={() => {}} onBrowse={() => {}} onOpenInstance={() => {}} />
  </I18nextProvider>));
}

it("announces the end of a download while the queue was never opened", async () => {
  await render([task({}), task({ id: "t0", target: "old.jar", status: "completed" })]);
  const status = container.querySelector('[role="status"]')!;
  expect(status.textContent).toBe("");
  await render([task({ status: "failed" }), task({ id: "t0", target: "old.jar", status: "completed" })]);
  expect(status.textContent).toContain("sodium.jar");
  expect(status.textContent).toContain("Failed");
});

it("announces every download that ended at once, and the same failure again after a retry", async () => {
  await render([task({}), task({ id: "t2", target: "iris.jar" })]);
  const status = container.querySelector('[role="status"]')!;
  await render([task({ status: "completed" }), task({ id: "t2", target: "iris.jar", status: "failed" })]);
  expect(status.textContent).toContain("sodium.jar");
  expect(status.textContent).toContain("iris.jar");
  // A retry is a new task with the same title. The live region only speaks when its content changes.
  await render([task({ id: "t3", target: "iris.jar" })]);
  await render([task({ id: "t3", target: "iris.jar", status: "failed" })]);
  const spoken = status.firstElementChild;
  await render([task({ id: "t4", target: "iris.jar" })]);
  await render([task({ id: "t4", target: "iris.jar", status: "failed" })]);
  expect(status.textContent).toContain("iris.jar");
  expect(status.firstElementChild).not.toBe(spoken);
});
