import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";
import type { DownloadTask } from "../../src/features/downloads/useDownloadTasks";

function task(overrides: Partial<DownloadTask> = {}): DownloadTask {
  return {
    id: "task-active",
    kind: "install",
    target: "1.21.1",
    label: "Legacy task label",
    status: "running",
    stage: "download",
    completed: 65,
    total: 130,
    bytesCompleted: 1024,
    bytesTotal: 2048,
    message: "等待执行",
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:01Z",
    ...overrides,
  };
}

function mockTasks(page: Page, initialTasks: DownloadTask[]) {
  return page.addInitScript((initial) => {
    let tasks = initial, revision = 0;
    const snapshot = () => ({ revision, tasks: structuredClone(tasks) });
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown>;
      };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const record = (result: unknown) => {
        (window as unknown as {
          __appearanceFixtures: {
            calls: { name: string; args?: Record<string, unknown> }[];
          };
        }).__appearanceFixtures.calls.push({ name, args });
        return result;
      };
      if (name === "list_download_tasks") return record(snapshot());
      if (name === "set_download_paused") {
        tasks = tasks.map((item) => item.id === args?.taskId && (item.status === "running" || item.status === "paused")
          ? { ...item, status: args?.paused ? "paused" : "running" }
          : item);
        ++revision;
        return record(snapshot());
      }
      if (name === "cancel_download_task") {
        const cancellingActive = tasks.some((item) => item.id === args?.taskId && item.status === "running");
        tasks = tasks.map((item) => item.id === args?.taskId
          ? { ...item, status: "cancelled", stage: "cancelled" }
          : item);
        if (cancellingActive) {
          const next = tasks.findIndex((item) => item.status === "queued");
          if (next >= 0) tasks[next] = { ...tasks[next], status: "running", stage: "download" };
        }
        ++revision;
        return record(snapshot());
      }
      if (name === "retry_download_task") {
        const source = tasks.find((item) => item.id === args?.taskId);
        tasks = [...tasks, {
          ...(source ?? initial[0]),
          id: "retry-1",
          status: "queued",
          stage: "queued",
          completed: 0,
          total: 0,
        }];
        ++revision;
        return record("retry-1");
      }
      return original(name, args);
    };
  }, initialTasks);
}

async function openDownloads(page: Page) {
  await page.goto("/?next-ui");
  // L-01 moved Downloads out of the destination nav; L-02 made its chip a
  // popover opener, so the page is reached by its shortcut.
  await openLayerPage(page, "downloads");
  await expect(page.getByRole("heading", { name: "下载", exact: true })).toBeVisible();
}

async function publishTasks(page: Page, revision: number, tasks: DownloadTask[]) {
  await page.evaluate(({ revision, tasks }) => {
    (window as unknown as {
      __VX_EMIT__: (event: string, payload: unknown) => void;
    }).__VX_EMIT__("launcher://tasks", { revision, tasks });
  }, { revision, tasks });
}

test("task progress, pause and resume use the same task snapshot", async ({ page }) => {
  await installLauncherFixture(page);
  await mockTasks(page, [
    task({}),
    task({ id: "task-complete", status: "completed", stage: "complete", completed: 10, total: 10 }),
  ]);
  await openDownloads(page);
  const card = page.locator('[data-task-id="task-active"]');
  await expect(card).toContainText("65 / 130 个文件");
  await expect(card).toContainText("50%");
  await expect(card.locator(".vx-lattice-progress__fill")).toHaveCount(1);
  await expect(page.getByText("等待执行", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Legacy task label", { exact: true })).toHaveCount(0);
  await card.getByRole("button", { name: /^暂停:/ }).click();
  await expect(card).toContainText("已暂停");
  await card.getByRole("button", { name: /^继续:/ }).click();
  await expect(card).toContainText("正在下载");
});

test("cancelling the active task starts the next queued task", async ({ page }) => {
  await installLauncherFixture(page);
  await mockTasks(page, [
    task({}),
    task({ id: "task-next", target: "1.20.1", status: "queued", stage: "queued", completed: 0, total: 0 }),
  ]);
  await openDownloads(page);
  await page.locator('[data-task-id="task-active"]').getByRole("button", { name: /^取消:/ }).click();
  await expect(page.locator('[data-task-id="task-active"]')).toContainText("已取消");
  await expect(page.locator('[data-task-id="task-next"]')).toContainText("正在下载");
  const calls = await page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
  }).__appearanceFixtures.calls);
  expect(calls.some((call) => call.name === "cancel_download_task" && call.args?.taskId === "task-active")).toBe(true);
  expect(calls.some((call) => call.name === "cancel_download_task" && call.args?.taskId === null)).toBe(false);
});

test("failed installations retry while unsupported history stays read-only", async ({ page }) => {
  await installLauncherFixture(page);
  await mockTasks(page, [
    task({ id: "failed-install", status: "failed", stage: "failed", retryable: true }),
    task({ id: "failed-resource", kind: "resource", target: "sodium", status: "failed", stage: "failed", retryable: false }),
    task({ id: "completed", status: "completed", stage: "complete" }),
  ]);
  await openDownloads(page);
  await expect(page.locator('[data-task-id="failed-resource"]').getByRole("button")).toHaveCount(0);
  await expect(page.locator('[data-task-id="completed"]').getByRole("button")).toHaveCount(0);
  await page.locator('[data-task-id="failed-install"]').getByRole("button", { name: /^重试:/ }).click();
  await expect(page.locator('[data-task-id="retry-1"]')).toContainText("排队中");
  const calls = await page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
  }).__appearanceFixtures.calls);
  expect(calls.some((call) => call.name === "retry_download_task" && call.args?.taskId === "failed-install")).toBe(true);
});

test("active rows are 144 px and three fit at 1440, stay within 176 at 1050", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page);
  await mockTasks(page, [
    task({ id: "active-1" }),
    task({ id: "active-2", target: "1.20.4" }),
    task({ id: "active-3", target: "1.20.1" }),
    ...Array.from({ length: 5 }, (_, index) => task({
      id: `done-${index}`,
      status: "completed",
      stage: "complete",
      bytesCompleted: 2048,
      bytesTotal: 2048,
      updatedAt: `2026-01-0${index + 1}T00:00:00Z`,
    })),
  ]);
  await openDownloads(page);

  const active = page.locator(".vx-task-section--active .vx-task-row");
  await expect(active).toHaveCount(3);
  const boxes = await active.evaluateAll(rows => rows.map(row => {
    const rect = row.getBoundingClientRect();
    return { height: rect.height, bottom: rect.bottom };
  }));
  for (const box of boxes) expect(Math.abs(box.height - 144)).toBeLessThanOrEqual(4);
  // Three active rows are visible in the 1440×930 first screen.
  expect(boxes[2].bottom).toBeLessThanOrEqual(930);

  const history = page.locator(".vx-task-row--history");
  await expect(history).toHaveCount(5);
  await expect.poll(async () => (await history.first().boundingBox())?.height ?? 0).toBe(44);
  await expect(page.locator(".vx-task-row__finished").first()).toBeVisible();

  await page.setViewportSize({ width: 1050, height: 720 });
  await expect.poll(async () => (await active.first().boundingBox())?.height ?? 0).toBeLessThanOrEqual(176);
  const small = await active.evaluateAll(rows => rows.map(row => row.getBoundingClientRect().height));
  for (const height of small) expect(height).toBeLessThanOrEqual(176);
  await expect.poll(async () => (await history.first().boundingBox())?.height ?? 0).toBe(48);
  await expect(page.locator(".vx-task-row__finished").first()).toBeHidden();
});

test("only the progress field and oscilloscope carry the accent on the active rows", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page);
  const first = task({ id: "accent-a" });
  const second = task({ id: "accent-b", target: "1.20.4" });
  await mockTasks(page, [first, second]);
  await openDownloads(page);
  await expect(page.locator(".vx-task-section--active .vx-task-row")).toHaveCount(2);
  // A second byte snapshot produces a real rate, so the oscilloscope is on the
  // page while the probe runs.
  await publishTasks(page, 1, [
    { ...first, bytesCompleted: 2048, networkBytes: 1024, updatedAt: "2026-01-01T00:00:03Z" },
    { ...second, bytesCompleted: 2048, networkBytes: 1024, updatedAt: "2026-01-01T00:00:03Z" },
  ]);
  await expect(page.locator(".vx-rate-oscilloscope")).toHaveCount(2);
  // Let the FX8 digit flash and the scope transitions settle before sampling.
  await page.waitForTimeout(400);
  const result = await page.evaluate(() => {
    const root = document.documentElement;
    const accent = getComputedStyle(root).getPropertyValue("--accent-indicator").trim();
    const probe = document.createElement("span");
    probe.style.color = accent;
    document.body.append(probe);
    const accentRgb = getComputedStyle(probe).color;
    probe.remove();
    const properties = ["color", "backgroundColor", "borderTopColor", "borderRightColor",
      "borderBottomColor", "borderLeftColor", "outlineColor", "fill"] as const;
    const hits = Array.from(document.querySelectorAll(".vx-task-section--active .vx-task-row *"))
      .filter((element) => {
        const style = getComputedStyle(element);
        return properties.some((property) => style[property] === accentRgb);
      })
      .map((element) => ({
        tag: element.tagName,
        className: element.getAttribute("class") ?? "",
        allowed: element.matches(".vx-lattice-progress__fill, .vx-rate-oscilloscope__bar"),
      }));
    return { accentRgb, hits };
  });
  expect(result.accentRgb).not.toBe("");
  expect(result.hits.length).toBeGreaterThan(0);
  for (const hit of result.hits) expect(hit.allowed, `${hit.tag}.${hit.className}`).toBe(true);
});

test("high contrast hides the oscilloscope and keeps the text readout", async ({ page }) => {
  await page.emulateMedia({ forcedColors: "active" });
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page);
  const initial = task({ id: "contrast" });
  await mockTasks(page, [initial]);
  await openDownloads(page);
  await expect(page.locator('[data-task-id="contrast"]')).toBeVisible();
  await publishTasks(page, 1, [{ ...initial, bytesCompleted: 2048, networkBytes: 1024, updatedAt: "2026-01-01T00:00:03Z" }]);
  await expect(page.locator('[data-task-id="contrast"] .vx-task-row__rate')).toContainText("512 B");
  await expect(page.locator(".vx-rate-oscilloscope")).toHaveCount(0);
  await expect(page.locator('[data-task-id="contrast"] .vx-task-row__percent')).toContainText("100%");
  await expect(page.locator('[data-task-id="contrast"] .vx-task-row__bytes')).toContainText("2 KiB / 2 KiB");
});
