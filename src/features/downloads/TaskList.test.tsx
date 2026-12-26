// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { MotionConfig } from "motion/react";
import { createLauncherI18n } from "../../i18n";
import { TaskList, downloadTaskTitle } from "./TaskList";
import { taskTitle } from "./taskText";
import type { DownloadTask } from "./useDownloadTasks";

vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => ({
  effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false,
}) }));

function task(id: string): DownloadTask {
  return {
    id,
    kind: "install",
    target: id,
    label: id,
    status: "running",
    stage: "download",
    completed: 0,
    total: 0,
    bytesCompleted: 1024,
    bytesTotal: 2048,
    message: "",
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
  };
}

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe("active task list in full motion", () => {
  it("keeps a finished card in its slot while it folds shut instead of dropping it", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    // The shared test setup skips animations; this list runs its real exit.
    const list = (tasks: DownloadTask[]) => createElement(MotionConfig, { skipAnimations: false, reducedMotion: "never" },
      createElement(I18nextProvider, { i18n }, createElement(TaskList, {
        tasks, rates: {}, busyTaskId: null, onAction: vi.fn(),
      })));
    await act(async () => root.render(list([task("finish"), task("stay")])));
    const slots = () => Array.from(container.querySelectorAll<HTMLElement>(".vx-task-row-slot"));
    expect(slots()).toHaveLength(2);
    expect(slots().every((slot) => !slot.hasAttribute("data-leaving"))).toBe(true);

    await act(async () => root.render(list([task("stay")])));
    const leaving = container.querySelector<HTMLElement>('.vx-task-row-slot[data-leaving]');
    expect(leaving).not.toBeNull();
    expect(slots()).toHaveLength(2);
    // The leaving card keeps its content but gives up the task's identity and
    // its actions, so the history row is the only element for that task.
    expect(leaving?.querySelector("h3")?.textContent).toContain("finish");
    expect(leaving?.querySelector("[data-task-id]")).toBeNull();
    expect(leaving?.hasAttribute("inert")).toBe(true);
    expect(container.querySelectorAll('[data-task-id="finish"]')).toHaveLength(0);
    expect(container.querySelector('[data-task-id="stay"]')?.closest<HTMLElement>(".vx-task-row-slot")?.hasAttribute("data-leaving")).toBe(false);
    expect(container.querySelector(".vx-completion-flight")).toBeNull();

    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 600)); });
    expect(container.querySelector('[data-task-id="finish"]')).toBeNull();
    expect(slots()).toHaveLength(1);
  });

  it("turns Pause into Resume in the same button", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    const list = (status: string) => createElement(I18nextProvider, { i18n }, createElement(TaskList, {
      tasks: [{ ...task("pack"), status }], rates: {}, busyTaskId: null, onAction: vi.fn(),
    }));
    await act(async () => root.render(list("running")));
    const pause = container.querySelector<HTMLButtonElement>('button[aria-label^="Pause"]')!;
    pause.focus();
    await act(async () => root.render(list("paused")));
    expect(container.querySelector('button[aria-label^="Resume"]')).toBe(pause);
    expect(document.activeElement).toBe(pause);
  });

  it("mounts the atomic rolling figure and compact oscilloscope on a running card", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      createElement(I18nextProvider, { i18n }, createElement(TaskList, {
        tasks: [task("live")],
        rates: { live: 1024 * 1024 },
        busyTaskId: null,
        onAction: vi.fn(),
      })),
    ));
    const percent = container.querySelector(".vx-task-row__percent");
    expect(percent?.querySelector(".vx-rolling-digits")).not.toBeNull();
    expect(percent?.querySelector(".vx-rolling-digits")?.getAttribute("data-animated")).toBe("true");
    expect(percent?.querySelector("svg")).toBeNull();
    expect(percent?.querySelectorAll(".sr-only")).toHaveLength(1);
    expect(percent?.querySelector(".sr-only")?.textContent).toBe("50%");
    const scope = container.querySelector(".vx-rate-oscilloscope");
    expect(scope).not.toBeNull();
    expect(scope?.getAttribute("aria-hidden")).toBe("true");
    expect(scope?.querySelectorAll("rect").length).toBeLessThanOrEqual(20);
    expect(container.querySelector(".vx-task-row__rate")?.textContent).toContain("1 MiB/s");
    // The stage line is the one visible status; there is no second status cell
    // on an active row.
    expect(container.querySelector(".vx-task-row__stage")?.textContent).toContain("Downloading files");
  });

  it("keeps the oscilloscope mounted on a running card before its first rate sample", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      createElement(I18nextProvider, { i18n }, createElement(TaskList, {
        tasks: [task("warming")],
        rates: {},
        busyTaskId: null,
        onAction: vi.fn(),
      })),
    ));
    const scope = container.querySelector(".vx-rate-oscilloscope");
    expect(scope).not.toBeNull();
    // No sample: sixteen zero-height bars draw the silent dot grid.
    expect(scope?.querySelectorAll('.vx-rate-oscilloscope__bar[data-level="0"]')).toHaveLength(16);
    expect(container.querySelector(".vx-task-row__rate")).toBeNull();
  });

  it("renders the history row as one table line with a single task identity", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      createElement(I18nextProvider, { i18n }, createElement(TaskList, {
        tasks: [{
          ...task("done"),
          status: "failed",
          stage: "failed",
          bytesCompleted: 2048,
          bytesTotal: 2048,
          retryable: true,
        }],
        rates: {},
        busyTaskId: null,
        onAction: vi.fn(),
        compact: true,
      })),
    ));
    const row = container.querySelector<HTMLElement>(".vx-task-row--history")!;
    expect(row).not.toBeNull();
    expect(row.querySelector(".vx-task-row__name h3")?.textContent).toBe("done");
    expect(row.querySelector(".vx-task-row__kind")?.textContent).toBe("Game installation");
    expect(row.querySelector(".vx-task-row__size")?.textContent).toBe("2 KiB / 2 KiB");
    expect(row.querySelector(".vx-task-row__finished")?.textContent).toBeTruthy();
    expect(row.querySelector(".vx-task-row__status")?.textContent).toContain("Failed");
    expect(row.querySelectorAll(".vx-lattice-progress")).toHaveLength(0);
    expect(row.querySelectorAll(".vx-rate-oscilloscope")).toHaveLength(0);
    expect(row.querySelectorAll("button")).toHaveLength(1);
    expect(row.querySelector("button")?.getAttribute("aria-label")).toBe("Retry: Game installation: done");
    expect(row.getAttribute("tabindex")).toBe("-1");
  });

  it("shows a failed loader installer with the translated exit code message", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      createElement(I18nextProvider, { i18n }, createElement(TaskList, {
        tasks: [{
          ...task("loader"),
          kind: "loader",
          target: "1.20.1",
          status: "failed",
          stage: "failed",
          retryable: true,
          error: "forge 安装器失败，退出码 Some(1)；详见启动器日志",
          cause: { code: "loader.installerFailed", params: { loader: "Forge", code: 1 } },
        }],
        rates: {},
        busyTaskId: null,
        onAction: vi.fn(),
        compact: true,
      })),
    ));
    const row = container.querySelector<HTMLElement>(".vx-task-row--history")!;
    expect(row.querySelector(".vx-task-row__failure")?.textContent).toBe(
      "The official Forge installer stopped with exit code 1 before it finished. This is most often a download that broke off. Retry the task in Downloads; if it keeps failing, check your network connection and proxy settings.",
    );
    expect(row.querySelector("button")?.getAttribute("aria-label")).toBe("Retry: Loader installation: 1.20.1");
  });

  // A refused modpack file used to read "The task failed" outside Chinese, and
  // the toast said an unexpected error happened.
  it("says a file was not downloaded, with the server's status", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      createElement(I18nextProvider, { i18n }, createElement(TaskList, {
        tasks: [{
          ...task("pack"),
          kind: "modpack",
          target: "adrenaline",
          label: "Retry pack",
          status: "failed",
          stage: "failed",
          retryable: true,
          error: "整合包文件下载失败（HTTP 503）",
          cause: { code: "download.fileFailedStatus", params: { status: 503 } },
        }],
        rates: {},
        busyTaskId: null,
        onAction: vi.fn(),
        compact: true,
      })),
    ));
    const row = container.querySelector<HTMLElement>(".vx-task-row--history")!;
    expect(row.querySelector(".vx-task-row__failure")?.textContent).toBe(
      "A file could not be downloaded: the download server answered HTTP 503. Try again later.",
    );
  });
});

it("shows the partial Aurora batch outcome in Downloads and notification titles", async () => {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  const job = { ...task("Aurora"), kind: "resource-update", target: "batch:3:1", status: "failed" };
  const t = i18n.t.bind(i18n);
  expect(taskTitle(job, t)).toContain("2 of 3 updated");
  expect(downloadTaskTitle(job, "Update", t)).toContain("2 of 3 updated");
});
