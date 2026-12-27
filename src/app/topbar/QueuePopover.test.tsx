// @vitest-environment jsdom
import { act, useRef, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import type { DownloadTask, DownloadTasksModel } from "../../features/downloads/useDownloadTasks";
import { LauncherError } from "../../lib/errors";
import type { Instance } from "../../lib/launcher";
import { QueuePopover } from "./QueuePopover";

vi.mock("../AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
  useOptionalAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) =>
    <div className={className}>{children}</div>,
}));
const downloadsState = vi.hoisted(() => ({ model: null as DownloadTasksModel | null }));
vi.mock("../../features/downloads/useDownloadTasks", async importOriginal => {
  const actual = await importOriginal<typeof import("../../features/downloads/useDownloadTasks")>();
  return { ...actual, useDownloadTasks: () => downloadsState.model };
});
const folder = vi.hoisted(() => ({
  requestLeave: vi.fn(), command: vi.fn(), refresh: vi.fn(),
}));
vi.mock("../leaveGuard", () => ({ useLeaveGuardController: () => folder }));
vi.mock("../../lib/launcher", async importOriginal => ({
  ...await importOriginal<typeof import("../../lib/launcher")>(), command: folder.command,
}));
const launcherState = vi.hoisted(() => ({
  data: { instances: [] as Instance[] },
  config: { gameDirectory: "B", gameFolders: [{ path: "A" }, { path: "B" }] },
  run: async (_label: string, work: () => Promise<unknown>) => work(),
  refresh: folder.refresh,
}));
vi.mock("../controller/LauncherProvider", () => ({ useLauncher: () => launcherState }));

let anchor = { x: 900, y: 24, width: 44, height: 44 };
let root: Root;
let container: HTMLDivElement;
let actMock = vi.fn();
let openDownloads = vi.fn();
let browse = vi.fn();
let openInstance = vi.fn();

function task(id: string, status: string, patch: Partial<DownloadTask> = {}): DownloadTask {
  return {
    id, kind: "install", target: "fixture-world", displayTarget: id, label: id, status,
    stage: status === "running" ? "download" : status, completed: 5, total: 10, bytesCompleted: 0, bytesTotal: 0,
    message: "", createdAt: "2026-12-04T12:00:00Z", updatedAt: "2026-12-04T12:00:01Z", ...patch,
  };
}

function instance(id: string): Instance {
  return {
    id, name: id, versionId: "1.21.1", gameDirectory: `C:\\games\\${id}`, createdAt: "2026-10-25T08:00:00Z",
    category: "", iconPath: null, notes: "", maxMemoryMb: null, javaPath: null, jvmArguments: null,
    screenWidth: null, screenHeight: null, totalPlayTime: 0, loader: "vanilla", loaderVersion: "",
  };
}

function model(active: DownloadTask[], history: DownloadTask[], patch: Partial<DownloadTasksModel> = {}): DownloadTasksModel {
  return {
    tasks: [...active, ...history], active, history, rates: {}, activeCount: active.length,
    busyTaskId: null, bulkBusy: false, loading: false, error: null,
    act: actMock as DownloadTasksModel["act"],
    retryFailed: vi.fn(), clearUnfinished: vi.fn(), refresh: vi.fn(), ...patch,
  };
}

/** What the backend answers when the retried download belongs to a folder that is not open. */
const otherFolder = () => new LauncherError("download.retryOtherFolder", { path: "D:\\games" });

function Harness({ tasks, appModel }: { tasks: readonly DownloadTask[]; appModel?: DownloadTasksModel }) {
  const anchorRef = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(true);
  return <>
    <button ref={anchorRef} type="button" data-testid="opener" aria-expanded={open}
      onClick={() => setOpen(current => !current)}>Open queue</button>
    <QueuePopover anchorRef={anchorRef} id="queue" open={open} onOpenChange={setOpen} tasks={tasks} model={appModel}
      onOpenDownloads={openDownloads} onBrowse={browse} onOpenInstance={openInstance} />
  </>;
}

async function render(tasks: readonly DownloadTask[], appModel?: DownloadTasksModel) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}><Harness tasks={tasks} appModel={appModel} /></I18nextProvider>));
}

function opener() {
  return container.querySelector<HTMLButtonElement>('[data-testid="opener"]')!;
}

function dialog() {
  return document.querySelector<HTMLElement>('[role="dialog"]');
}

async function click(element: Element | null | undefined) {
  expect(element).toBeTruthy();
  await act(async () => { (element as HTMLElement).click(); });
}

function button(label: string) {
  return [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')]
    .find(element => element.textContent?.trim() === label);
}

async function press(key: string) {
  await act(async () => {
    dialog()!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  anchor = { x: 900, y: 24, width: 44, height: 44 };
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1440 });
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 930 });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.dataset.testid === "opener") return new DOMRect(anchor.x, anchor.y, anchor.width, anchor.height);
    return new DOMRect();
  });
  actMock = vi.fn().mockResolvedValue(undefined);
  openDownloads = vi.fn();
  browse = vi.fn();
  openInstance = vi.fn();
  folder.requestLeave.mockReset().mockResolvedValue(true);
  folder.command.mockReset().mockResolvedValue({ gameDirectory: "A" });
  folder.refresh.mockReset().mockResolvedValue(true);
  launcherState.data = { instances: [instance("inst")] };
  downloadsState.model = model([], []);
  container = document.createElement("div");
  container.className = "vx-glass-provider";
  container.dataset.glassMode = "lite";
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  document.querySelectorAll(".vx-anchored-popup").forEach(element => element.remove());
  container.remove();
  vi.restoreAllMocks();
});

describe("QueuePopover", () => {
  it("localizes a rate limit during launch", async () => {
    const failed = task("Pine", "failed", { kind: "launch", cause: { code: "auth.rateLimited", params: {} } });
    await render([failed], model([], [failed]));
    expect(dialog()?.textContent).toContain("Too many authentication requests");
  });

  it.each(["instance-create", "modpack", "launcher-import", "resource"])("opens the recorded %s result in its own folder", async kind => {
    const result = { resultInstanceId: "created", resultGameFolder: "A" };
    const completed = [
      task("Survival", "completed", { kind, target: "1.21.1", ...result }),
      task("Legacy", "completed", { kind, target: "1.21.1" }),
      task("Unrelated", "completed", { kind, target: "inst" }),
    ];
    await render(completed, model([], completed));
    const rows = document.querySelectorAll(".vx-queue-popup__done-row");
    expect(rows[1].querySelector("button")).toBeNull();
    expect(rows[2].querySelector("button")).toBeNull();
    await click(rows[0].querySelector("button"));
    expect(folder.requestLeave).toHaveBeenCalledOnce();
    expect(folder.command).toHaveBeenCalledWith("set_active_game_folder", { path: "A" });
    expect(folder.refresh).toHaveBeenCalledBefore(openInstance);
    expect(openInstance).toHaveBeenCalledWith("created");
  });

  it("omits a removed result and one from a forgotten folder, even with matching names", async () => {
    const completed = [
      task("inst", "completed", { kind: "modpack", resultInstanceId: "removed", resultGameFolder: "B" }),
      task("other", "completed", { kind: "instance-create", target: "1.21.1", resultInstanceId: "missing", resultGameFolder: "C" }),
      task("new", "completed", { kind: "instance-create", target: "1.21.1", resultInstanceId: "inst", resultGameFolder: "B" }),
    ];
    await render(completed, model([], completed));
    const rows = document.querySelectorAll(".vx-queue-popup__done-row");
    expect(rows[0].querySelector("button")).toBeNull();
    expect(rows[1].querySelector("button")).toBeNull();
    await click(rows[2].querySelector("button"));
    expect(openInstance).toHaveBeenCalledWith("inst");
    expect(folder.command).not.toHaveBeenCalled();
  });

  it("keeps the current folder if the user stays", async () => {
    folder.requestLeave.mockResolvedValue(false);
    const result = { resultInstanceId: "created", resultGameFolder: "A" };
    const done = task("Survival", "completed", { kind: "instance-create", target: "1.21.1", ...result });
    await render([done], model([], [done]));
    await click(button("Open"));
    expect(folder.requestLeave).toHaveBeenCalledOnce();
    expect(folder.command).not.toHaveBeenCalled();
    expect(openInstance).not.toHaveBeenCalled();
  });

  it("explains how to retry a changed server import in the queue", async () => {
    const failed = task("Server", "failed", { kind: "server-import", error: "复制时文件已更改", cause: { code: "server.importChanged", params: {}, detail: "复制时文件已更改" } });
    await render([failed], model([], [failed]));
    expect(dialog()?.textContent).toContain("If it is running, stop it, then import again.");
  });

  it("localizes duplicate files and keeps unknown native details out of the summary", async () => {
    const failed = [
      task("Duplicate", "failed", { error: "已存在", cause: { code: "resource.alreadyExists", params: { file: "Aurora.jar" } } }),
      task("Unknown", "failed", { error: "读写失败" }),
    ];
    await render(failed, model([], failed));
    expect(dialog()?.textContent).toContain("Aurora.jar already exists");
    expect(dialog()?.textContent).toContain("The task failed");
    expect(dialog()?.textContent).not.toMatch(/[一-鿿]/);
  });

  it("opens only a completed clone's recorded copy and never guesses from its source or name", async () => {
    launcherState.data.instances = [instance("source"), instance("copy")];
    const completed = [
      task("new", "completed", { kind: "clone", target: "source", resultInstanceId: "copy" }),
      task("old", "completed", { kind: "clone", target: "source", displayTarget: "copy" }),
      task("gone", "completed", { kind: "clone", target: "source", resultInstanceId: "removed" }),
    ];
    await render(completed, model([], completed));
    const rows = document.querySelectorAll(".vx-queue-popup__done-row");
    expect(rows[1].querySelector("button")).toBeNull();
    expect(rows[2].querySelector("button")).toBeNull();
    await click(rows[0].querySelector("button"));
    expect(openInstance).toHaveBeenCalledWith("copy");
  });

  it("says which folder a refused retry belongs to, and why a task could not open its folder", async () => {
    const away = task("Away", "failed", {
      error: "gameFolder.unavailable:driveMissing",
      cause: { code: "gameFolder.unavailable", params: { reason: "driveMissing" }, detail: "gameFolder.unavailable:driveMissing" },
    });
    downloadsState.model = model([], [away], { error: otherFolder() });
    await render([away]);
    const text = dialog()!.textContent!;
    expect(text).toContain("This download was for another game folder: D:\\games.");
    expect(text).toContain("The game folder could not be opened: the drive or folder it is on is not there right now.");
    expect(text).not.toContain("driveMissing");
  });

  it("shows three active rows, the attention group and the last three completed tasks", async () => {
    const active = [task("A", "running"), task("B", "running"), task("C", "queued"), task("D", "paused")];
    const history = [
      task("E", "failed", { error: "Fixture failure", retryable: true }),
      task("F", "completed"), task("G", "completed"), task("H", "completed"), task("I", "completed"),
    ];
    downloadsState.model = model(active, history);
    await render([...active, ...history]);

    expect(dialog()).not.toBeNull();
    expect(dialog()!.textContent).toContain("Downloads");
    expect(dialog()!.textContent).toContain("Active");
    expect(dialog()!.textContent).toContain("Needs attention");
    expect(dialog()!.textContent).toContain("Done");
    expect(document.querySelectorAll("[data-queue-task]")).toHaveLength(3);
    expect(document.querySelectorAll(".vx-queue-popup__attention-row")).toHaveLength(1);
    expect(document.querySelectorAll(".vx-queue-popup__done-row")).toHaveLength(3);
    expect(dialog()!.querySelectorAll(".vx-lattice-progress-host")).toHaveLength(3);
    expect(dialog()!.querySelector(".vx-status-mark[data-state='error']")).not.toBeNull();
  });

  it("shows the app's newest completed rows from the first frame when given the app's model", async () => {
    // The popover's own copy would still be loading; the app's model is ready.
    downloadsState.model = model([], [], { tasks: [], loading: true });
    const history = [
      task("new", "completed", { updatedAt: "2026-12-10T09:00:00Z" }),
      task("mid", "completed", { updatedAt: "2026-12-10T08:00:00Z" }),
      task("old", "completed", { updatedAt: "2026-12-10T07:00:00Z" }),
      task("oldest", "completed", { updatedAt: "2026-12-10T06:00:00Z" }),
    ];
    await render([...history].reverse(), model([], history));

    const rows = [...document.querySelectorAll(".vx-queue-popup__done-row")].map(row => row.textContent);
    expect(rows).toEqual([expect.stringContaining("new"), expect.stringContaining("mid"), expect.stringContaining("old")]);
    expect(dialog()!.textContent).not.toContain("oldest");
  });

  it("omits Aurora content checks from the initial queue snapshot while the model loads", async () => {
    downloadsState.model = model([], [], { loading: true });
    await render([
      task("checking", "running", { kind: "resource-check" }),
      task("checked", "completed", { kind: "resource-check" }),
      task("unavailable", "failed", { kind: "resource-check" }),
      task("Aurora", "running", { kind: "resource" }),
      task("installed", "completed"),
    ]);
    expect([...dialog()!.querySelectorAll<HTMLElement>("[data-queue-task]")].map(row => row.dataset.queueTask)).toEqual(["Aurora"]);
    expect(dialog()!.querySelector(".vx-queue-popup__attention-row")).toBeNull();
    expect(dialog()!.querySelectorAll(".vx-queue-popup__done-row")).toHaveLength(1);
    expect(dialog()!.querySelector(".vx-queue-popup__done-row")?.textContent).toContain("installed");
  });

  it("orders the indicator's snapshot like the model while its own copy loads", async () => {
    downloadsState.model = model([], [], { tasks: [], loading: true });
    const history = [
      task("oldest", "completed", { updatedAt: "2026-12-10T06:00:00Z" }),
      task("old", "completed", { updatedAt: "2026-12-10T07:00:00Z" }),
      task("mid", "completed", { updatedAt: "2026-12-10T08:00:00Z" }),
      task("new", "completed", { updatedAt: "2026-12-10T09:00:00Z" }),
    ];
    await render(history);

    const rows = [...document.querySelectorAll(".vx-queue-popup__done-row")].map(row => row.textContent);
    expect(rows).toEqual([expect.stringContaining("new"), expect.stringContaining("mid"), expect.stringContaining("old")]);
  });

  it("pauses every running task and leaves queued or paused rows alone", async () => {
    const active = [task("A", "running"), task("B", "running"), task("C", "queued"), task("D", "paused")];
    downloadsState.model = model(active, []);
    await render(active);

    await click(button("Pause all"));
    expect(actMock.mock.calls.map(call => [call[0].id, call[1]])).toEqual([["A", "pause"], ["B", "pause"]]);
  });

  it("retries attention rows and opens the instance for a completed task", async () => {
    const history = [
      task("E", "failed", { error: "Fixture failure", retryable: true }),
      task("H", "completed", { target: "inst", displayTarget: "Fixture instance" }),
    ];
    downloadsState.model = model([], history);
    await render(history);

    await click(button("Retry"));
    expect(actMock.mock.calls[0]?.[0]?.id).toBe("E");
    expect(actMock.mock.calls[0]?.[1]).toBe("retry");

    await click(button("Open"));
    expect(openInstance).toHaveBeenCalledWith("inst");
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());
  });

  it("waits for the Aurora queue before showing a count", async () => {
    downloadsState.model = model([], [], { loading: true });
    await render([]);
    expect(dialog()!.querySelector(".vx-queue-popup__header .vx-section-heading__count")).toBeNull();
  });

  it("keeps the Aurora queue error separate from an empty download list", async () => {
    downloadsState.model = model([], [], { error: new LauncherError("storage.stateChanged") });
    await render([]);
    expect(dialog()!.querySelector(".vx-launcher-popover__error")?.textContent).toBeTruthy();
    expect(dialog()!.querySelector(".vx-queue-popup__header .vx-section-heading__count")).toBeNull();
    expect(dialog()!.textContent).not.toContain("Nothing is downloading");
    expect(button("Browse content")).toBeUndefined();
  });

  it("shows the empty state and sends Browse content to the shell", async () => {
    await render([]);
    expect(dialog()!.querySelector(".vx-queue-popup__header .vx-section-heading__count")?.textContent).toBe("0");
    expect(dialog()!.textContent).toContain("Nothing is downloading");
    await click(button("Browse content"));
    expect(browse).toHaveBeenCalledTimes(1);
  });

  it("closes with Escape or Open Downloads and returns focus to the indicator", async () => {
    downloadsState.model = model([task("A", "running")], []);
    await render([task("A", "running")]);

    await press("Escape");
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());

    await click(opener());
    await click(button("Open Downloads"));
    expect(openDownloads).toHaveBeenCalledTimes(1);
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());
  });
});
