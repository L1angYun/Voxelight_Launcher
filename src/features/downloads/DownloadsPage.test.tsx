// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { command, events } from "../../lib/launcher";
import { LauncherError } from "../../lib/errors";
import { resetViewState } from "../../app/viewState";
import { createLauncherI18n } from "../../i18n";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { DownloadsPage } from "./DownloadsPage";
import {
  taskActions,
  useDownloadTasks,
  type DownloadTask,
  type DownloadTasksModel,
} from "./useDownloadTasks";

const commandMock = vi.mocked(command);
const eventsMock = vi.mocked(events);
const listeners = new Map<string, (value: unknown) => void>();
let root: Root;
let container: HTMLDivElement;
let currentTasks: DownloadTask[];
let revision: number;
const snapshot = () => ({ revision, tasks: currentTasks });
let latestModel: DownloadTasksModel;
const confirmMock = vi.fn<ConfirmFn>(async () => true);

const appearanceMock = vi.hoisted(() => ({
  effects: "lite" as "lite" | "full",
  reducedMotion: true,
  reducedTransparency: false,
  highContrast: false,
}));

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  events: vi.fn(),
}));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearanceMock }));

function task(overrides: Partial<DownloadTask> = {}): DownloadTask {
  return {
    id: "task-1",
    kind: "install",
    target: "1.21.1",
    label: "Legacy task label",
    status: "running",
    stage: "download",
    completed: 0,
    total: 0,
    bytesCompleted: 1024,
    bytesTotal: 2048,
    message: "等待执行",
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
    ...overrides,
  };
}

const navigateSpy = vi.fn();

function DownloadHarness() {
  const model = useDownloadTasks();
  latestModel = model;
  return createElement(DownloadsPage, { model, onNavigate: navigateSpy });
}

async function render(locale = "en-US") {
  const i18n = createLauncherI18n(locale, locale);
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n },
      createElement(ConfirmContext.Provider, { value: confirmMock }, createElement(DownloadHarness))));
  });
}

function article(id: string): HTMLElement {
  const element = container.querySelector<HTMLElement>(`[data-task-id="${id}"]`);
  if (!element) throw new Error(`Missing task ${id}`);
  return element;
}

function queryButton(scope: ParentNode, label: string): HTMLButtonElement | null {
  return Array.from(scope.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => {
      const text = candidate.textContent?.trim();
      const accessible = candidate.getAttribute("aria-label");
      return text === label || accessible === label || accessible?.startsWith(`${label}: `) === true;
    }) ?? null;
}

function button(scope: ParentNode, label: string): HTMLButtonElement {
  const element = queryButton(scope, label);
  if (!element) throw new Error(`Missing button ${label}`);
  return element;
}

beforeEach(() => {
  appearanceMock.effects = "lite";
  appearanceMock.reducedMotion = true;
  appearanceMock.reducedTransparency = false;
  appearanceMock.highContrast = false;
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetViewState();
  currentTasks = [];
  revision = 0;
  listeners.clear();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  commandMock.mockReset();
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_download_tasks") return snapshot();
    if (name === "set_download_paused") {
      currentTasks = currentTasks.map((item) => item.id === args?.taskId && (item.status === "running" || item.status === "paused")
        ? { ...item, status: args?.paused ? "paused" : "running" }
        : item);
      ++revision;
      return snapshot();
    }
    if (name === "cancel_download_task") {
      currentTasks = currentTasks.map((item, index) => {
        if (item.id === args?.taskId) return { ...item, status: "cancelled" };
        if (index === 1 && item.status === "queued") return { ...item, status: "running" };
        return item;
      });
      ++revision;
      return snapshot();
    }
    if (name === "retry_download_task") {
      currentTasks = [...currentTasks, task({ id: "retry-1", status: "queued", stage: "queued" })];
      ++revision;
      return "retry-1";
    }
    return null;
  });
  eventsMock.mockReset();
  eventsMock.mockImplementation((name, callback) => {
    listeners.set(name, callback);
    return Promise.resolve(() => listeners.delete(name));
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

describe("download task center", () => {
  it("announces each active task status once when the stage line already shows it", async () => {
    currentTasks = [
      task({ id: "paused", status: "paused", stage: "download" }),
      task({ id: "queued", status: "queued", stage: "queued" }),
      task({ id: "running", status: "running", stage: "download" }),
    ];
    await render();

    expect(article("paused").textContent?.match(/Paused/g)).toEqual(["Paused"]);
    expect(article("queued").textContent?.match(/Queued/g)).toEqual(["Queued"]);
    expect(article("running").querySelector(".vx-task-row__stage")?.textContent).toBe("Downloading files");
    expect(article("running").querySelector(".vx-task-row__status")).toBeNull();
  });

  it("subscribes before reconciling and never revives a completed task from an old response", async () => {
    let bind!: () => void;
    const subscribed = new Promise<void>(resolve => { bind = resolve; });
    eventsMock.mockImplementation((name, callback) => subscribed.then(() => {
      listeners.set(name, callback);
      return () => listeners.delete(name);
    }));
    let latest!: (value: unknown) => void;
    const initial = new Promise(resolve => { latest = resolve; });
    commandMock.mockImplementation(async name => name === "list_download_tasks" ? initial : null);
    await render();
    const requestedTooEarly = commandMock.mock.calls.some(([name]) => name === "list_download_tasks");
    await act(async () => bind());
    const completed = [task({ id: "native-finish", status: "completed", stage: "complete" })];
    const stale = [task({ id: "native-finish", status: "running", stage: "download" })];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: 14, tasks: completed }));
    await act(async () => latest({ revision: 13, tasks: stale }));
    expect(article("native-finish").dataset.status).toBe("completed");
    expect(requestedTooEarly).toBe(false);
  });

  it("rejects an old pause result after the same task finishes by event", async () => {
    currentTasks = [task({ id: "departed" })];
    await render();
    const normal = commandMock.getMockImplementation()!;
    let finish!: (value: unknown) => void;
    const paused = new Promise(resolve => { finish = resolve; });
    commandMock.mockImplementation(async (name, args) => name === "set_download_paused" ? paused : normal(name, args));
    await act(async () => button(article("departed"), "Pause").click());
    const terminal = [{ ...currentTasks[0], status: "completed", stage: "complete" }];
    const obsolete = [{ ...currentTasks[0], status: "paused" }];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: 9, tasks: terminal }));
    await act(async () => finish({ revision: 8, tasks: obsolete }));
    expect(article("departed").dataset.status).toBe("completed");
  });

  it("provides an explicit refresh that catches a missed event", async () => {
    currentTasks = [task({ id: "old", status: "completed", stage: "complete" })];
    await render();
    currentTasks = [
      currentTasks[0],
      task({ id: "missed-event", status: "completed", stage: "complete" }),
    ];
    ++revision;
    await act(async () => button(container, "Refresh").click());
    expect(article("missed-event").dataset.status).toBe("completed");
    expect(article("old").dataset.status).toBe("completed");
  });

  it("keeps Aurora content checks out of the badge, progress and history across snapshots", async () => {
    const checks = ["queued", "running", "paused", "completed", "failed", "interrupted", "cancelled"].map(status =>
      task({ id: `check-${status}`, kind: "resource-check", status, completed: 2, total: 3, networkBytes: 100 }));
    currentTasks = checks;
    await render();
    expect(latestModel.tasks).toEqual([]);
    expect(latestModel.activeCount).toBe(0);
    expect(latestModel.history).toEqual([]);
    expect(container.textContent).toContain("Nothing is downloading");
    expect(queryButton(container, "Clear history")).toBeNull();
    expect(queryButton(container, "Retry failed")).toBeNull();

    const download = task({ id: "Aurora", kind: "resource", networkBytes: 100 });
    const launch = task({ id: "launch", kind: "launch", status: "queued" });
    currentTasks = [...checks, download, launch];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(latestModel.activeCount).toBe(2);
    expect(latestModel.active).toEqual([download, launch]);
    expect(latestModel.history).toEqual([]);
    expect(container.querySelector(".vx-downloads-attention")).toBeNull();
    currentTasks = currentTasks.map(item => ({ ...item, networkBytes: 300, updatedAt: "2026-01-01T00:00:01Z" }));
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(latestModel.rates).toEqual({ Aurora: 200 });
    await act(async () => button(container, "Pause all").click());
    expect(commandMock).toHaveBeenCalledWith("set_download_paused", { taskId: "Aurora", paused: true });
    expect(commandMock.mock.calls.filter(([name]) => name === "set_download_paused")).toHaveLength(1);
    expect(latestModel.tasks.map(item => item.id)).toEqual(["Aurora", "launch"]);
  });

  it("lets Aurora clear a retried interruption without recommending another install", async () => {
    currentTasks = [task({ id: "Aurora", status: "interrupted", retryable: false, interruptionAction: "dismiss" })];
    await render();
    expect(queryButton(container, "Clear history")).not.toBeNull();
    expect(container.textContent).not.toContain("To try again");
  });

  it("lets Aurora clear a local import after interruption", async () => {
    currentTasks = [task({ id: "Aurora", kind: "modpack", status: "interrupted", retryable: false, interruptionAction: "restart" })];
    await render();
    expect(queryButton(container, "Clear history")).not.toBeNull();
    expect(container.textContent).toContain("To try again, return to where you started this task.");
  });

  it("counts only Aurora downloads when filtering history, retrying and clearing", async () => {
    currentTasks = [
      task({ id: "check-failed", kind: "resource-check", status: "failed" }),
      task({ id: "check-done", kind: "resource-check", status: "completed" }),
      task({ id: "check-cancelled", kind: "resource-check", status: "cancelled" }),
      task({ id: "Aurora", kind: "resource", status: "completed" }),
      task({ id: "failed", status: "failed", retryable: true }),
      task({ id: "unsupported", status: "failed" }),
      task({ id: "interrupted", status: "interrupted" }),
    ];
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "retry_failed_downloads") return { ids: ["retry"], skipped: 2 };
      if (name === "clear_download_history") {
        currentTasks = currentTasks.filter(item => item.status === "interrupted");
        listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks });
        return { tasks: 6, bytes: 2048 };
      }
      return normal(name, args);
    });
    await render();
    expect(container.querySelector('[aria-label="4 in history"]')).not.toBeNull();
    expect(container.querySelectorAll("[data-attention-task-id]")).toHaveLength(3);
    const history = container.querySelector<HTMLElement>(".vx-downloads-history")!;
    const rows = () => [...history.querySelectorAll<HTMLElement>("[data-task-id]")].map(row => row.dataset.taskId);
    await act(async () => button(history, "Failed").click());
    expect(rows()).toEqual(["failed", "unsupported"]);
    await act(async () => button(history, "Completed").click());
    expect(rows()).toEqual(["Aurora"]);
    await act(async () => button(container, "Retry failed").click());
    expect(container.textContent).toContain("Queued 1 task; 1 skipped.");
    await act(async () => button(history, "Clear history").click());
    expect(confirmMock.mock.calls[0][0]).toBe("Clear 3 downloads from the history? Downloaded files stay.");
    expect(container.textContent).toContain("Removed 3 entries");
    expect(container.textContent).toContain("2 KiB");
    expect(latestModel.history.map(item => item.id)).toEqual(["interrupted"]);
    expect(queryButton(history, "Clear history")).toBeNull();
  });

  it("hides empty character-preview rows while keeping real history rows", async () => {
    currentTasks = [
      task({ id: "server-01", kind: "server-install", target: "1.21.1", stage: "server-jar", label: "安装服务端 绿洲" }),
      task({ id: "skin-empty", kind: "default-skin", target: "alex", stage: "queued", status: "completed", label: "读取 Alex 角色纹理" }),
      task({
        id: "skin-recorded", kind: "default-skin", target: "steve", completed: 1, total: 1,
        bytesCompleted: 0, bytesTotal: 0, stage: "complete", status: "completed", label: "读取 Steve 角色纹理",
      }),
    ];
    await render();
    expect(article("server-01").querySelector("h3")?.textContent).toBe("1.21.1");
    expect(article("server-01").querySelector(".vx-task-row__kind")?.textContent).toBe("Server installation");
    expect(article("server-01").querySelector(".vx-task-row__stage")?.textContent).toBe("Verifying the server JAR");
    expect(container.querySelector('[data-task-id="skin-empty"]')).toBeNull();
    expect(container.querySelector('[data-task-id="skin-recorded"] h3')?.textContent).toBe("Steve");
    expect(container.querySelector('[data-task-id="skin-recorded"] .vx-task-row__kind')?.textContent).toBe("Character preview");
    expect(container.querySelector('[aria-label="1 in history"]')).not.toBeNull();
  });

  it("does not render an empty character-preview row from a raw model snapshot", async () => {
    const skin = task({
      id: "skin-empty", kind: "default-skin", target: "alex", stage: "queued",
      status: "completed", completed: 0, total: 0, label: "读取 Alex 角色纹理",
    });
    const model: DownloadTasksModel = {
      tasks: [skin], active: [], history: [skin], rates: {}, activeCount: 0, busyTaskId: null,
      bulkBusy: false, loading: false, error: null,
      act: vi.fn(async () => {}),
      retryFailed: vi.fn(async () => null),
      clearUnfinished: vi.fn(async () => null),
      refresh: vi.fn(async () => {}),
    };
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => {
      root.render(createElement(I18nextProvider, { i18n },
        createElement(ConfirmContext.Provider, { value: confirmMock }, createElement(DownloadsPage, { model }))));
    });
    expect(container.querySelector('[data-task-id="skin-empty"]')).toBeNull();
    expect(container.textContent).toContain("Nothing is downloading");
  });

  it("uses a filename for local imports and does not display an opaque instance ID", async () => {
    currentTasks = [
      task({ id: "local-source", kind: "modpack", target: "C:\\SyntheticFixture\\incoming\\Coast pack.mrpack" }),
      task({ id: "sample-copy", kind: "backup", target: "55349e6e-2571-4a12-bcfc-e337ee5ab6c6", label: "Sky town", status: "completed" }),
    ];
    await render();
    expect(article("local-source").querySelector("h3")?.textContent).toBe("Coast pack.mrpack");
    expect(article("local-source").querySelector(".vx-task-row__kind")?.textContent).toBe("Modpack installation");
    expect(article("local-source").textContent).not.toContain("SyntheticFixture");
    expect(article("sample-copy").querySelector("h3")?.textContent).toBe("Instance backup");
    expect(article("sample-copy").textContent).not.toContain("55349e6e");
  });

  it("introduces task content with a page description", async () => {
    await render();
    expect(container.querySelector(".vx-page-header__text p")?.textContent?.trim()).toBeTruthy();
  });
  it("paginates 199 terminal tasks and filters their real status without rendering fictitious progress", async () => {
    currentTasks = [task({ id: "active" }), ...Array.from({ length: 199 }, (_, index) => task({
      id: `history-${index}`, status: index % 2 ? "failed" : "completed", stage: index % 2 ? "failed" : "complete",
      bytesCompleted: 0, bytesTotal: 0, total: 0, completed: index,
    }))];
    await render();
    const history = container.querySelector('.vx-task-section--history')!;
    const rows = () => [...history.querySelectorAll<HTMLElement>('[data-task-id]')];
    expect(latestModel.tasks).toHaveLength(200);
    expect(rows()).toHaveLength(30);
    expect(container.querySelector('[aria-label="199 in history"]')).not.toBeNull();
    expect(history.querySelector(".vx-lattice-progress")).toBeNull();
    expect(history.textContent).not.toContain("Size pending");
    await act(async () => button(history, "Show more").click());
    expect(rows()).toHaveLength(60);
    await act(async () => button(history, "Failed").click());
    expect(rows()).toHaveLength(30);
    expect(rows().every(row => row.dataset.status === "failed")).toBe(true);
    await act(async () => button(history, "Completed").click());
    expect(rows()).toHaveLength(30);
    expect(rows().every(row => row.dataset.status === "completed")).toBe(true);
    expect(article("active").querySelector(".vx-lattice-progress")).not.toBeNull();
    expect(container.querySelector('.vx-task-section--active')?.classList.contains("vx-panel")).toBe(true);
  });
  it("restores history filters and expansion after leaving and returning", async () => {
    currentTasks = Array.from({ length: 80 }, (_, index) => task({
      id: `history-${index}`,
      status: index < 40 ? "completed" : "failed",
      stage: index < 40 ? "complete" : "failed",
      updatedAt: `2026-01-01T00:${String(80 - index).padStart(2, "0")}:00Z`,
    }));
    await render();
    const history = () => container.querySelector<HTMLElement>('.vx-task-section--history')!;
    const rows = () => [...history().querySelectorAll<HTMLElement>('[data-task-id]')];
    expect(rows()).toHaveLength(30);

    await act(async () => button(history(), "Failed").click());
    expect(rows()).toHaveLength(30);
    await act(async () => button(history(), "Show more").click());
    expect(rows()).toHaveLength(40);
    expect(button(history(), "Failed").getAttribute("aria-pressed")).toBe("true");

    await act(async () => root.render(null));
    await render();

    expect(button(history(), "Failed").getAttribute("aria-pressed")).toBe("true");
    expect(rows()).toHaveLength(40);
  });
  it("shows a filter-specific empty state without losing history counts", async () => {
    currentTasks = [task({ id: "done", status: "completed", stage: "complete" })];
    await render();
    const history = container.querySelector('.vx-task-section--history')!;
    await act(async () => button(history, "Failed").click());
    expect(history.querySelectorAll('[data-task-id]')).toHaveLength(0);
    expect(history.textContent).toContain("No matching tasks");
    expect(container.querySelector('[aria-label="1 in history"]')).not.toBeNull();
    await act(async () => button(history, "All").click());
    expect(article("done")).not.toBeNull();
  });
  it("retains prepared groups across page renders and sorts timestamp offsets chronologically", async () => {
    currentTasks = [
      task({ id: "older", status: "completed", updatedAt: "2026-11-03T04:00:00+08:00" }),
      task({ id: "newer", status: "completed", updatedAt: "2026-11-02T22:00:00Z" }),
      task({ id: "queued", status: "queued" }),
      task({ id: "running", status: "running" }),
    ];
    await render();
    expect(latestModel.active?.map(item => item.id)).toEqual(["running", "queued"]);
    expect(latestModel.history?.map(item => item.id)).toEqual(["newer", "older"]);
    const active = latestModel.active, history = latestModel.history;
    await render();
    expect(latestModel.active).toBe(active);
    expect(latestModel.history).toBe(history);
  });
  it("maps every persisted status to an allowed action", () => {
    expect(taskActions("queued")).toEqual(["cancel"]);
    expect(taskActions("running")).toEqual(["pause", "cancel"]);
    expect(taskActions("paused")).toEqual(["resume", "cancel"]);
    // Retry follows the backend's computed flag, whatever the kind.
    expect(taskActions("interrupted", true)).toEqual(["retry"]);
    expect(taskActions("completed", true)).toEqual([]);
    expect(taskActions("failed", true)).toEqual(["retry"]);
    expect(taskActions("cancelled", true)).toEqual(["retry"]);
    expect(taskActions("failed", false)).toEqual([]);
    expect(taskActions("failed")).toEqual([]);
    expect(taskActions("future-status", true)).toEqual([]);
  });

  it("localizes kind, stage and status without showing legacy labels", async () => {
    const statuses = ["running", "queued", "paused", "interrupted", "completed", "failed", "cancelled"];
    currentTasks = statuses.map((status, index) => task({ id: `task-${status}`, status }));
    await render();
    for (const label of ["Downloading files", "Queued", "Paused", "Interrupted", "Completed", "Failed", "Canceled"]) {
      expect(container.textContent).toContain(label);
    }
    expect(container.textContent).toContain("Game installation");
    expect(container.textContent).toContain("Downloading files");
    expect(container.textContent).not.toContain("等待执行");
    expect(container.textContent).not.toContain("Legacy task label");
  });

  it("keeps unknown totals indeterminate and aggregates counts above the cell limit", async () => {
    currentTasks = [
      task({ id: "aggregate", completed: 65, total: 130 }),
      task({ id: "unknown", completed: 12, total: 0, bytesCompleted: 0, bytesTotal: 0 }),
    ];
    await render();
    const aggregate = article("aggregate");
    expect(aggregate.textContent).toContain("65 / 130 files");
    expect(aggregate.textContent).toContain("50%");
    expect(aggregate.textContent).toContain("1 KiB / 2 KiB");
    const aggregateProgress = aggregate.querySelector(".vx-lattice-progress[role=progressbar]");
    expect(aggregateProgress).not.toBeNull();
    expect(aggregateProgress?.getAttribute("data-unit")).toBe("bytes");
    expect(aggregateProgress?.getAttribute("role")).toBe("progressbar");
    expect(aggregateProgress?.getAttribute("aria-valuenow")).toBe("1024");
    expect(aggregateProgress?.getAttribute("aria-valuemax")).toBe("2048");
    const unknown = article("unknown");
    expect(unknown.textContent).toContain("Files: 12, total unknown");
    expect(unknown.textContent).not.toContain("%");
    expect(unknown.textContent).toContain("Size pending");
    const unknownProgress = unknown.querySelector(".vx-lattice-progress[role=progressbar]");
    expect(unknownProgress).not.toBeNull();
    expect(unknownProgress?.getAttribute("data-determinate")).toBe("false");
    expect(unknownProgress?.hasAttribute("aria-valuenow")).toBe(false);
  });

  it("draws the same figure without the roll and no rate oscilloscope on a calm tier", async () => {
    currentTasks = [task({ id: "plain", bytesCompleted: 1024, bytesTotal: 2048, networkBytes: 1024 })];
    await render();
    const row = article("plain");
    expect(row.querySelector(".vx-task-row__percent")?.textContent).toContain("50%");
    const digits = row.querySelector(".vx-rolling-digits");
    expect(digits).not.toBeNull();
    expect(digits?.getAttribute("data-animated")).toBe("false");
    expect(row.querySelector(".vx-rate-oscilloscope")).toBeNull();

    currentTasks = [task({
      id: "plain",
      bytesCompleted: 2048,
      networkBytes: 2048,
      bytesTotal: 2048,
      updatedAt: "2026-01-01T00:00:02Z",
    })];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(article("plain").querySelector(".vx-task-row__rate")?.textContent).toContain("512 B/s");
    expect(article("plain").querySelector(".vx-rate-oscilloscope")).toBeNull();
  });

  it("removes a completed active row without a completion flight in reduced motion", async () => {
    currentTasks = [
      task({ id: "finish", status: "running" }),
      task({ id: "stay", status: "running", updatedAt: "2026-01-01T00:00:02Z" }),
    ];
    await render();
    expect(container.querySelector(".vx-completion-flight")).toBeNull();
    currentTasks = [
      { ...currentTasks[0], status: "completed", stage: "complete" },
      currentTasks[1],
    ];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(container.querySelector(".vx-completion-flight")).toBeNull();
    expect(container.querySelector('.vx-task-section--active [data-task-id="finish"]')).toBeNull();
    expect(container.querySelector('.vx-task-section--active [data-task-id="stay"]')).not.toBeNull();
    expect(container.querySelectorAll(".vx-task-section--active .vx-task-row-slot")).toHaveLength(1);
    expect(container.querySelector(".vx-task-section--history .vx-task-row-slot")).toBeNull();
  });

  it("spawns a completion flight in full motion without breaking the active row's fold", async () => {
    appearanceMock.effects = "full";
    appearanceMock.reducedMotion = false;
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    document.body.append(target);
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.getAttribute("data-page") === "library") {
        return { left: 40, top: 16, right: 120, bottom: 52, width: 80, height: 36, x: 40, y: 16, toJSON() { return this; } } as DOMRect;
      }
      if (this.getAttribute("data-task-id") === "finish") {
        return { left: 160, top: 240, right: 560, bottom: 320, width: 400, height: 80, x: 160, y: 240, toJSON() { return this; } } as DOMRect;
      }
      return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0, toJSON() { return this; } } as DOMRect;
    });

    try {
      currentTasks = [
        task({ id: "finish", status: "running" }),
        task({ id: "stay", status: "running", updatedAt: "2026-01-01T00:00:02Z" }),
      ];
      await render();
      expect(container.querySelector(".vx-completion-flight")).toBeNull();

      currentTasks = [
        { ...currentTasks[0], status: "completed", stage: "complete" },
        currentTasks[1],
      ];
      await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
      expect(container.querySelector(".vx-completion-flight")).not.toBeNull();
      expect(container.querySelector(".vx-completion-flight__head")).not.toBeNull();
      expect(container.querySelector('.vx-task-section--active [data-task-id="finish"]')).toBeNull();
      expect(container.querySelector('.vx-task-section--history [data-task-id="finish"]')).not.toBeNull();
    } finally {
      rectSpy.mockRestore();
      target.remove();
    }
  });

  it("makes the real stage prominent without duplicating status decoration", async () => {
    currentTasks = [task({ id: "stage", status: "running", stage: "download" })];
    await render();
    const row = article("stage");
    expect(row.dataset.stage).toBe("download");
    expect(row.classList.contains("vx-task-row")).toBe(true);
    expect(row.querySelector(".vx-task-row__stage")?.textContent).toContain("Downloading files");
    expect(row.querySelector(".vx-task-row__status")).toBeNull();
    expect(row.querySelectorAll(".vx-task-row__stage svg")).toHaveLength(1);
    expect(row.querySelector(".vx-task-row__progress .vx-lattice-progress")).not.toBeNull();
    expect(container.querySelector(".vx-downloads-stack")).not.toBeNull();
    expect(container.querySelector(".vx-task-card")).toBeNull();
  });

  it("shows a running status instead of an unknown stage", async () => {
    currentTasks = [task({ id: "mystery", status: "running", stage: "mystery" })];
    await render();
    const row = article("mystery");
    const stage = row.querySelector(".vx-task-row__stage")!;
    expect(stage.textContent).toContain("In progress");
    expect(stage.textContent).not.toContain("Unknown stage");
    // The visible line is already the status, so it is not announced twice.
    expect(Array.from(row.querySelectorAll(".vx-task-row__stage .sr-only")).every(node => !node.textContent?.includes("In progress"))).toBe(true);
  });

  it("shows a paused task's paused status instead of its stale downloading stage", async () => {
    currentTasks = [task({ id: "paused", status: "paused", stage: "download" })];
    await render();
    const stage = article("paused").querySelector(".vx-task-row__stage")!;
    expect(stage.textContent).toContain("Paused");
    expect(stage.textContent).not.toContain("Downloading files");
  });

  it("pauses, resumes and cancels the selected task while the next task starts", async () => {
    currentTasks = [
      task({ id: "active", target: "1.21.1" }),
      task({ id: "next", target: "1.20.1", status: "queued", stage: "queued" }),
    ];
    await render();
    await act(async () => button(article("active"), "Pause").click());
    expect(commandMock).toHaveBeenCalledWith("set_download_paused", { taskId: "active", paused: true });
    expect(article("active").textContent).toContain("Paused");
    await act(async () => button(article("active"), "Resume").click());
    expect(commandMock).toHaveBeenCalledWith("set_download_paused", { taskId: "active", paused: false });
    await act(async () => button(article("active"), "Cancel").click());
    expect(commandMock).toHaveBeenCalledWith("cancel_download_task", { taskId: "active" });
    expect(commandMock).not.toHaveBeenCalledWith("cancel_download_task", { taskId: null });
    expect(article("next").textContent).toContain("In progress");
  });

  it("retries only recoverable installation history and refreshes the shared list", async () => {
    currentTasks = [
      task({ id: "failed-install", status: "failed", stage: "failed", retryable: true }),
      task({ id: "failed-resource", kind: "resource", status: "failed", stage: "failed", retryable: false }),
      task({ id: "completed", status: "completed", stage: "complete" }),
    ];
    await render();
    expect(article("failed-resource").querySelectorAll("button")).toHaveLength(0);
    expect(article("completed").querySelectorAll("button")).toHaveLength(0);
    commandMock.mockClear();
    await act(async () => button(article("failed-install"), "Retry").click());
    expect(commandMock).toHaveBeenCalledWith("retry_download_task", { taskId: "failed-install" });
    expect(commandMock).toHaveBeenCalledWith("list_download_tasks");
    expect(article("retry-1").textContent).toContain("Queued");
  });

  it("excludes cached and resumed bytes from the rate and remaining time", async () => {
    const snapshot = (bytesCompleted: number, networkBytes: number, seconds: number) => ({
      ...task({ id: "reuse", bytesCompleted, bytesTotal: 12288, updatedAt: `2026-01-01T00:00:0${seconds}Z` }),
      networkBytes,
    });
    currentTasks = [snapshot(0, 0, 0)];
    await render();
    currentTasks = [snapshot(4096, 0, 1)];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(article("reuse").textContent).not.toContain("/s");
    currentTasks = [snapshot(8192, 1024, 3)];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(article("reuse").textContent).toContain("512 B/s");
    expect(article("reuse").textContent).toContain("8 s");
    currentTasks = [{ ...snapshot(8192, 2048, 5), remainingBytes: 6144 }];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(article("reuse").textContent).toContain("12 s");
  });

  it("derives rate only from two real byte snapshots", async () => {
    currentTasks = [task({ id: "rate", bytesCompleted: 1024, networkBytes: 1024 })];
    await render();
    expect(article("rate").textContent).not.toContain("/s");
    currentTasks = [task({
      id: "rate",
      bytesCompleted: 2048,
      networkBytes: 2048,
      updatedAt: "2026-01-01T00:00:02Z",
    })];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(article("rate").textContent).toContain("512 B/s");
  });

  it("uses one purposeful empty state when no tasks exist", async () => {
    await render();
    expect(container.textContent).toContain("Nothing is downloading");
    expect(container.querySelectorAll(".vx-empty")).toHaveLength(1);
  });

  it("leads an empty task center to Discover or to installing a game version", async () => {
    navigateSpy.mockReset();
    await render();
    const empty = container.querySelector<HTMLElement>(".vx-downloads-empty .vx-empty--panel");
    expect(empty).not.toBeNull();
    expect(empty!.querySelector(".vx-empty__graphic [data-empty-graphic='tray']")).not.toBeNull();
    const browse = button(empty!, "Browse content");
    const install = button(empty!, "Install a game version");
    expect(browse.dataset.variant).toBe("primary");
    expect(install.dataset.variant).toBe("secondary");
    await act(async () => browse.click());
    await act(async () => install.click());
    expect(navigateSpy.mock.calls).toEqual([["discover"], ["library"]]);
  });

  it("refreshes from a labelled icon button in the page header", async () => {
    currentTasks = [task({ id: "running" })];
    await render();
    const refresh = container.querySelector<HTMLButtonElement>('.vx-page-header__actions button[aria-label="Refresh"]');
    expect(refresh?.classList.contains("vx-button--icon")).toBe(true);
    expect(refresh?.getAttribute("aria-label")).toBe("Refresh");
    expect(refresh?.getAttribute("title")).toBe("Refresh");
  });

  it("hides the header actions on the empty state, which owns the one primary", async () => {
    await render();
    expect(container.querySelector(".vx-page-header__actions")).toBeNull();
    expect(container.querySelector(".vx-empty--panel [data-variant='primary']")).not.toBeNull();
  });

  it.each([
    ["en-US", 1, "1 needs attention"],
    ["es-ES", 1, "requiere atención: 1"],
    ["es-ES", 2, "requieren atención: 2"],
    ["ru-RU", 1, "требует внимания: 1"],
    ["ru-RU", 2, "требуют внимания: 2"],
    ["ru-RU", 11, "требуют внимания: 11"],
    ["ru-RU", 21, "требует внимания: 21"],
  ] as const)("uses the %s heading form for %i failed downloads", async (locale, count, text) => {
    currentTasks = Array.from({ length: count }, (_, id) => task({ id: String(id), status: "failed", stage: "failed" }));
    await render(locale);
    expect(container.querySelector(".vx-page-header__text p")?.textContent).toContain(text);
  });

  it("summarizes active and attention work and pauses every running task", async () => {
    currentTasks = [
      task({ id: "one" }),
      task({ id: "two" }),
      task({ id: "failed", status: "failed", stage: "failed" }),
    ];
    await render();
    expect(container.querySelector(".vx-page-header__text p")?.textContent).toBe("2 active, 1 needs attention");
    const pauseAll = button(container.querySelector(".vx-page-header__actions")!, "Pause all");
    expect(pauseAll.getAttribute("aria-busy")).toBeNull();
    await act(async () => pauseAll.click());
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(commandMock).toHaveBeenCalledWith("set_download_paused", { taskId: "one", paused: true });
    expect(commandMock).toHaveBeenCalledWith("set_download_paused", { taskId: "two", paused: true });
    expect(article("one").textContent).toContain("Paused");
    expect(article("two").textContent).toContain("Paused");
  });

  it("puts failures in Needs attention with a visible cause and a retry", async () => {
    currentTasks = [
      task({ id: "failed", status: "failed", stage: "failed", retryable: true }),
      task({ id: "interrupted", status: "interrupted", stage: "interrupted", retryable: false }),
    ];
    await render();
    const attention = container.querySelector(".vx-downloads-attention")!;
    expect(attention.querySelector(".vx-section-heading__title")?.textContent).toBe("Needs attention");
    expect(attention.querySelectorAll(".vx-downloads-attention__row")).toHaveLength(2);
    expect(attention.textContent).toContain("The task failed");
    expect(attention.textContent).toContain("The launcher closed before this task finished.");
    expect(button(attention.querySelector('[data-attention-task-id="failed"]')!, "Retry")).not.toBeNull();
    expect(queryButton(attention.querySelector('[data-attention-task-id="interrupted"]')!, "Retry")).toBeNull();
    expect(attention.querySelectorAll("[data-task-id]")).toHaveLength(0);
    expect(container.querySelectorAll('[data-task-id="failed"]')).toHaveLength(1);
  });

  it.each([
    ["SHA-1 mismatch for sodium.jar", "SHA-1 mismatch for sodium.jar"],
    ["读写失败", "The task failed"],
  ])("says why a task failed, in a text the reader can read (%s)", async (error, shown) => {
    currentTasks = [task({ id: "failed", status: "failed", stage: "failed", error })];
    await render();
    const history = article("failed").querySelector(".vx-task-row__failure")!;
    expect(container.querySelector(".vx-downloads-attention__cause")?.textContent).toContain(shown);
    expect(history.textContent).toContain(shown);
    expect(history.getAttribute("title")).toBe(error);
  });

  it("explains how to recover a changed server import in attention and history", async () => {
    currentTasks = [task({
      id: "changed", status: "failed", stage: "failed", kind: "server-import", error: "复制时文件已更改", cause: { code: "server.importChanged", params: {}, detail: "复制时文件已更改" },
    })];
    await render();
    const explanation = "If it is running, stop it, then import again.";
    expect(container.querySelector(".vx-downloads-attention__cause")?.textContent).toContain(explanation);
    expect(article("changed").querySelector(".vx-task-row__failure")?.textContent).toContain(explanation);
  });

  it("reveals the matching history row from Details even through a filter", async () => {
    currentTasks = [
      task({ id: "failed", status: "failed", stage: "failed" }),
      task({ id: "done", status: "completed", stage: "complete" }),
    ];
    await render();
    await act(async () => button(container.querySelector(".vx-task-section--history")!, "Completed").click());
    const attention = container.querySelector(".vx-downloads-attention")!;
    await act(async () => button(attention, "Details").click());
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
    const history = container.querySelector(".vx-task-section--history")!;
    expect(button(history, "All").getAttribute("aria-pressed")).toBe("true");
    expect(document.activeElement).toBe(article("failed"));
  });

  it("uses the shared inline empty state for an idle active section", async () => {
    currentTasks = [task({ id: "done", status: "completed", stage: "complete" })];
    await render();
    const active = container.querySelector(".vx-task-section--active")!;
    expect(active.querySelector(".vx-empty--inline")?.textContent).toContain("No active tasks");
    expect(container.querySelector(".vx-task-section__empty")).toBeNull();
  });

  it("offers Retry for any kind the backend marks retryable, and explains a second retry", async () => {
    currentTasks = [
      task({ id: "failed-loader", kind: "loader", target: "1.20.1", status: "failed", stage: "failed", retryable: true }),
      task({ id: "failed-pack", kind: "modpack", target: "pack", status: "interrupted", stage: "interrupted", retryable: true }),
      task({ id: "failed-export", kind: "export", status: "failed", stage: "failed", retryable: false }),
    ];
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_download_tasks") return snapshot();
      if (name === "retry_download_task" && (args as { taskId: string }).taskId === "failed-pack") throw new LauncherError("download.alreadyRetried");
      if (name === "retry_download_task") return "retry-loader";
      return null;
    });
    await render();
    expect(article("failed-export").querySelectorAll("button")).toHaveLength(0);
    await act(async () => button(article("failed-loader"), "Retry").click());
    expect(commandMock).toHaveBeenCalledWith("retry_download_task", { taskId: "failed-loader" });
    await act(async () => button(article("failed-pack"), "Retry").click());
    expect(container.textContent).toContain("This task was already retried. Use the newer task instead.");
  });

  it("suggests retrying an interrupted task only when it can be retried", async () => {
    currentTasks = [
      task({ id: "again", kind: "loader", status: "interrupted", stage: "interrupted", retryable: true }),
      task({ id: "final", kind: "export", status: "interrupted", stage: "interrupted", retryable: false }),
    ];
    await render();
    const attention = container.querySelector(".vx-downloads-attention")!;
    expect(attention.querySelector('[data-attention-task-id="again"] .vx-downloads-attention__cause')?.textContent)
      .toBe("The launcher closed before this task finished. Retry to reuse verified files.");
    const final = attention.querySelector('[data-attention-task-id="final"]')!;
    expect(final.querySelector(".vx-notice__title")?.textContent).toBe("Modpack export: 1.21.1");
    expect(final.querySelector(".vx-downloads-attention__cause")?.textContent)
      .toBe("The launcher closed before this task finished.");
    expect(queryButton(final, "Retry")).toBeNull();
  });

  it("shows a localized expected error when a retry target no longer exists", async () => {
    currentTasks = [task({ id: "missing", status: "failed", stage: "failed", retryable: true })];
    commandMock.mockImplementation(async (name) => {
      if (name === "list_download_tasks") return snapshot();
      if (name === "retry_download_task") throw new LauncherError("download.notFound");
      return null;
    });
    await render();
    await act(async () => button(article("missing"), "Retry").click());
    expect(container.textContent).toContain("This task no longer exists. Refresh and try again.");
    expect(container.textContent).not.toContain("Something went wrong");
  });

  it("offers bulk retry and clear only for the history tasks they apply to", async () => {
    currentTasks = [
      task({ id: "finished", status: "completed", stage: "complete" }),
      task({ id: "failed-final", status: "failed", stage: "failed", retryable: false }),
    ];
    await render();
    const history = () => container.querySelector<HTMLElement>(".vx-task-section--history")!;
    expect(queryButton(container, "Retry failed")).toBeNull();
    expect(queryButton(history(), "Clear history")).not.toBeNull();

    currentTasks = [
      ...currentTasks,
      task({ id: "failed-again", status: "failed", stage: "failed", retryable: true }),
      task({ id: "cancelled", status: "cancelled", stage: "cancelled", retryable: true }),
    ];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    expect(queryButton(container, "Retry failed")).not.toBeNull();
    expect(queryButton(history(), "Clear history")).not.toBeNull();
    const clear = button(history(), "Clear history");
    expect(clear.dataset.variant).toBe("ghost");
    expect(clear.dataset.tone).toBe("danger");

    currentTasks = [task({ id: "only-cancelled", status: "cancelled", stage: "cancelled" })];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(queryButton(container, "Retry failed")).toBeNull();
    expect(queryButton(history(), "Clear history")).not.toBeNull();
  });

  it("retries every failed task in one bulk action and reports the counts", async () => {
    currentTasks = [
      task({ id: "failed-a", status: "failed", stage: "failed", retryable: true }),
      task({ id: "failed-b", status: "failed", stage: "failed", retryable: true }),
      task({ id: "finished", status: "completed", stage: "complete" }),
    ];
    await render();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "retry_failed_downloads") return { ids: ["bulk-1", "bulk-2"], skipped: 1 };
      return normal(name, args);
    });
    commandMock.mockClear();
    await act(async () => button(container, "Retry failed").click());
    expect(commandMock).toHaveBeenCalledWith("retry_failed_downloads");
    expect(commandMock).toHaveBeenCalledWith("list_download_tasks");
    expect(container.textContent).toContain("Queued 2 tasks");
    expect(container.textContent).toContain("1 skipped");
    expect(container.querySelector(".vx-downloads-notice")?.textContent).not.toBe("");
  });

  it("keeps the Aurora revision shown when the clear question opened", async () => {
    currentTasks = [task({ id: "done", status: "completed" }), task({ id: "later", status: "running" })];
    await render();
    let answer!: (result: boolean) => void;
    confirmMock.mockReturnValueOnce(new Promise<boolean>(resolve => { answer = resolve; }));
    await act(async () => button(container, "Clear history").click());
    currentTasks = [currentTasks[0], task({ id: "later", status: "failed" })];
    await act(async () => listeners.get("launcher://tasks")?.({ revision: ++revision, tasks: currentTasks }));
    await act(async () => answer(true));
    expect(commandMock).toHaveBeenCalledWith("clear_download_history", { expectedRevision: 0 });
  });

  it("asks before clearing the whole finished history and reports the bytes freed", async () => {
    currentTasks = [
      task({ id: "failed-clear", status: "failed", stage: "failed" }),
      task({ id: "cancelled-clear", status: "cancelled", stage: "cancelled" }),
      task({ id: "completed-clear", status: "completed", stage: "complete" }),
    ];
    await render();
    const history = () => container.querySelector<HTMLElement>(".vx-task-section--history")!;
    confirmMock.mockResolvedValueOnce(false);
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "clear_download_history") {
        currentTasks = currentTasks.filter(item => item.status !== "failed" && item.status !== "cancelled" && item.status !== "completed");
        ++revision;
        return { tasks: 3, bytes: 2048 };
      }
      return normal(name, args);
    });
    await act(async () => button(history(), "Clear history").click());
    expect(confirmMock).toHaveBeenCalledTimes(1);
    // Completed rows count too, and the question says downloaded files stay.
    expect(String(confirmMock.mock.calls[0][0])).toBe("Clear 3 downloads from the history? Downloaded files stay.");
    expect(confirmMock.mock.calls[0][1]).toMatchObject({
      tone: "danger",
      title: "Clear the download history?",
      confirmLabel: "Clear",
    });
    expect(commandMock).not.toHaveBeenCalledWith("clear_download_history");

    confirmMock.mockResolvedValue(true);
    await act(async () => button(history(), "Clear history").click());
    expect(commandMock).toHaveBeenCalledWith("clear_download_history", { expectedRevision: 0 });
    expect(container.textContent).toContain("Removed 3 entries");
    expect(container.textContent).toContain("2 KiB");
    // Nothing is left to clear: the history section goes away with its button.
    const left = container.querySelector<HTMLElement>(".vx-task-section--history");
    expect(left ? queryButton(left, "Clear history") : null).toBeNull();
  });

  it("refreshes a missed Aurora snapshot before asking for a new clear decision", async () => {
    currentTasks = [task({ id: "done", status: "completed" })];
    await render();
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "clear_download_history") throw new LauncherError("download.historyChanged");
      return normal(name, args);
    });
    currentTasks.push(task({ id: "later", status: "failed" }));
    ++revision;
    await act(async () => button(container, "Clear history").click());
    expect(container.textContent).toContain("Download history changed");
    await act(async () => button(container, "Clear history").click());
    expect(confirmMock).toHaveBeenCalledTimes(2);
    expect(commandMock).toHaveBeenCalledWith("clear_download_history", { expectedRevision: revision });
  });

  it("shows a bulk clear refusal through the existing error display", async () => {
    currentTasks = [task({ id: "failed-busy", status: "failed", stage: "failed" })];
    await render();
    commandMock.mockImplementation(async (name) => {
      if (name === "list_download_tasks") return snapshot();
      if (name === "clear_download_history") throw new LauncherError("download.busy");
      return null;
    });
    await act(async () => button(container.querySelector(".vx-task-section--history")!, "Clear history").click());
    expect(container.textContent).toContain("A download is still running or queued. Wait for it to finish before clearing.");
    expect(container.querySelector(".vx-downloads-error")).not.toBeNull();
  });
});
