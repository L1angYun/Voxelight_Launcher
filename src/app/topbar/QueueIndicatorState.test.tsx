// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { createLauncherI18n } from "../../i18n";
import type { DownloadTask } from "../../features/downloads/useDownloadTasks";
import { QueueIndicator } from "./QueueIndicator";

const motion = vi.hoisted(() => ({ tier: "full" as "full" | "fade" | "none" }));
vi.mock("../../design/useMotionTier", () => ({ useMotionTier: () => ({ tier: motion.tier }) }));
vi.mock("./QueuePopover", () => ({ QueuePopover: () => null }));
vi.mock("../../visual/lattice/LatticeProgress", () => ({
  LatticeProgress: () => <span data-testid="lattice-progress" />,
}));
vi.mock("../../visual/lattice/CompletionFlight", () => ({ CompletionFlight: () => null }));

const task = (patch: Partial<DownloadTask>): DownloadTask => ({
  id: "t1", kind: "launch", target: "1.21.1", label: "Launch", status: "running", stage: "download",
  completed: 0, total: 1, bytesCompleted: 0, bytesTotal: 100, createdAt: "2026-12-12T00:00:00Z",
  updatedAt: "2026-12-12T00:00:00Z", ...patch,
} as DownloadTask);

let container: HTMLDivElement;
let root: Root;
let i18n: Awaited<ReturnType<typeof createLauncherI18n>>;

beforeEach(async () => {
  motion.tier = "full";
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
});

async function render(props: {
  activeCount: number;
  progress?: DownloadTask;
  recentlyCompleted?: boolean;
  tasks: DownloadTask[];
}) {
  await act(async () => root.render(
    <I18nextProvider i18n={i18n}>
      <QueueIndicator
        activeCount={props.activeCount}
        attentionCount={0}
        progress={props.progress}
        recentlyCompleted={props.recentlyCompleted ?? false}
        selected={false}
        onOpen={() => {}} onBrowse={() => {}} onOpenInstance={() => {}}
        tasks={props.tasks}
      />
    </I18nextProvider>,
  ));
}

const count = () => container.querySelector<HTMLElement>(".vx-topbar__count")!;
const progress = () => container.querySelector<HTMLElement>(".vx-topbar__progress")!;

describe("queue indicator completion", () => {
  it("clears the badge count and progress underline when the active work stops downloading", async () => {
    vi.useFakeTimers();
    const running = task({});
    await render({ activeCount: 1, progress: running, tasks: [running] });
    expect(count().dataset.visible).toBe("true");
    expect(count().textContent).toBe("1");
    expect(progress().dataset.visible).toBe("true");
    expect(container.querySelector('[data-testid="lattice-progress"]')).not.toBeNull();

    // The launch download stage finished while the launch task is starting the game.
    const starting = task({ stage: "complete", completed: 1, bytesCompleted: 100 });
    await render({ activeCount: 1, progress: starting, tasks: [starting] });
    expect(count().dataset.visible).toBe("false");
    expect(progress().dataset.visible).toBe("false");
    await act(async () => vi.advanceTimersByTime(1000));
    expect(count().textContent).toBe("");
    expect(container.querySelector('[data-testid="lattice-progress"]')).toBeNull();
  });

  it("clears the count and underline after the last task ends", async () => {
    vi.useFakeTimers();
    const running = task({});
    await render({ activeCount: 1, progress: running, tasks: [running] });
    const done = task({ status: "completed", stage: "complete" });
    await render({ activeCount: 0, progress: done, recentlyCompleted: true, tasks: [done] });
    expect(count().dataset.visible).toBe("false");
    expect(progress().dataset.visible).toBe("false");
    await act(async () => vi.advanceTimersByTime(1000));
    expect(count().textContent).toBe("");
    expect(container.querySelector('[data-testid="lattice-progress"]')).toBeNull();
  });

  it.each(["stops downloading", "ends"])("keeps the underline's bar for its fade when the work %s", async (how) => {
    vi.useFakeTimers();
    const running = task({});
    await render({ activeCount: 1, progress: running, tasks: [running] });
    const bar = container.querySelector('[data-testid="lattice-progress"]');
    expect(bar).not.toBeNull();
    if (how === "ends") {
      const done = task({ status: "completed", stage: "complete" });
      await render({ activeCount: 0, progress: done, recentlyCompleted: true, tasks: [done] });
    } else {
      const starting = task({ stage: "complete", completed: 1, bytesCompleted: 100 });
      await render({ activeCount: 1, progress: starting, tasks: [starting] });
    }
    expect(progress().dataset.visible).toBe("false");
    // The underline fades out over --duration-exit; its bar must still be there to fade.
    expect(container.querySelector('[data-testid="lattice-progress"]'), "the bar is gone before its fade").toBe(bar);
    await act(async () => vi.advanceTimersByTime(60));
    expect(container.querySelector('[data-testid="lattice-progress"]')).toBe(bar);
    await act(async () => vi.advanceTimersByTime(1000));
    expect(container.querySelector('[data-testid="lattice-progress"]')).toBeNull();
  });

  it("keeps the completion dot mounted and fades it through the shared marker transition", async () => {
    const done = task({ status: "completed", stage: "complete" });
    await render({ activeCount: 0, recentlyCompleted: true, tasks: [done] });
    const markers = () => container.querySelectorAll<HTMLElement>(".vx-topbar__marker-motion");
    const dot = markers()[1];
    expect(dot.dataset.visible).toBe("true");
    expect(dot.classList.contains("vx-topbar__marker-motion")).toBe(true);
    expect(dot.querySelector('[data-state="ok"]')).not.toBeNull();

    await render({ activeCount: 0, recentlyCompleted: false, tasks: [done] });
    expect(markers()[1]).toBe(dot);
    expect(dot.dataset.visible).toBe("false");
    const css = readFileSync("src/app/topbar/topbar.css", "utf8");
    expect(css).toContain(".vx-topbar__marker-motion:not(.vx-topbar__count)");
    expect(css).toMatch(/\.vx-topbar__marker-motion:not\(\.vx-topbar__count\)[\s\S]*?transition:\s*opacity var\(--duration-exit\)/);
  });
});
