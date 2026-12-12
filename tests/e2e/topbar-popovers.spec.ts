import { expect, test, type Page } from "@playwright/test";
import type { DownloadTask } from "../../src/features/downloads/useDownloadTasks";
import { installLauncherFixture } from "./fixtures";

test.use({ deviceScaleFactor: 1.5 });

const queue = '[data-layer="downloads"]';
const account = '[data-layer="accounts"]';
const instance = ".vx-topbar__instance";

function task(id: string, status: string, patch: Partial<DownloadTask> = {}): DownloadTask {
  return {
    id, kind: "install", target: "fixture-world", displayTarget: id, label: id, status,
    stage: status === "running" ? "download" : status, completed: 5, total: 10, bytesCompleted: 0, bytesTotal: 0,
    message: "", createdAt: "2026-12-04T12:00:00Z", updatedAt: "2026-12-04T12:00:01Z", ...patch,
  };
}

async function seedTasks(page: Page, initial: DownloadTask[]) {
  await page.addInitScript(items => {
    const fixture = window as unknown as {
      __TAURI_INTERNALS__: { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> };
      __VX_EMIT__: (event: string, payload: unknown) => void;
      __setL02Tasks: (tasks: DownloadTask[]) => void;
    };
    let revision = 1, tasks = items;
    const snapshot = () => ({ revision, tasks });
    fixture.__setL02Tasks = next => {
      tasks = next;
      revision++;
      fixture.__VX_EMIT__("launcher://tasks", snapshot());
    };
    const invoke = fixture.__TAURI_INTERNALS__.invoke;
    fixture.__TAURI_INTERNALS__.invoke = async function (name, args) {
      if (name === "list_download_tasks") return snapshot();
      if (name === "set_download_paused" || name === "cancel_download_task") {
        const status = name === "cancel_download_task" ? "cancelled" : args?.paused ? "paused" : "running";
        fixture.__setL02Tasks(tasks.map(item => item.id === args?.taskId ? { ...item, status } : item));
        return snapshot();
      }
      if (name === "retry_download_task") {
        const original = tasks.find(item => item.id === args?.taskId)!;
        fixture.__setL02Tasks([...tasks.map(item => item === original ? { ...item, retryable: false } : item),
          { ...original, id: "retry", retryable: false, status: "queued", stage: "queued" }]);
        return "retry";
      }
      return invoke(name, args);
    };
  }, initial);
}

async function updateTasks(page: Page, tasks: DownloadTask[]) {
  await page.evaluate(next => (window as unknown as { __setL02Tasks(tasks: DownloadTask[]): void }).__setL02Tasks(next), tasks);
}

async function boot(page: Page) {
  await page.goto("/");
  await expect(page.locator(".vx-home")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.locator('[data-page="discover"]').click();
  await expect(page.locator('[data-page-stage="discover"][data-exiting="false"]')).toBeVisible();
}

for (const [width, height, panels] of [[1440, 930, [400, 420, 320]], [1050, 720, [360, 380, 320]]] as const) {
  test(`panels fit the viewport and Escape returns focus at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await installLauncherFixture(page, { language: "en-US", theme: width === 1050 ? "light" : "dark", instanceCount: 3 });
    await boot(page);
    for (const [index, trigger] of [instance, queue, account].entries()) {
      const opener = page.locator(trigger);
      await opener.click();
      const popup = page.locator(".vx-anchored-popup:popover-open");
      await expect(popup).toHaveCount(1);
      await expect(popup.locator(".vx-overlay-motion")).toHaveCSS("opacity", "1");
      const box = (await popup.boundingBox())!;
      expect(box.width).toBe(panels[index]);
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(width);
      expect(box.y + box.height).toBeLessThanOrEqual(height);
      expect(box.y - (await opener.boundingBox())!.y - (await opener.boundingBox())!.height).toBeCloseTo(8, 0);
      await page.keyboard.press("Escape");
      await expect(opener).toBeFocused();
      await expect(opener).toHaveAttribute("aria-expanded", "false");
    }
    const avatar = (await page.locator(`${account} .player-avatar`).boundingBox())!;
    const chip = (await page.locator(account).boundingBox())!;
    expect([avatar.width, avatar.height]).toEqual([20, 20]);
    expect([avatar.x - chip.x, avatar.y - chip.y]).toEqual([12, 12]);
    await page.locator(queue).click();
    await expect(page.getByText("Nothing is downloading")).toBeVisible();
    await page.locator(account).click();
    await expect(page.locator(".vx-anchored-popup:popover-open")).toHaveCount(1);
    await expect(page.locator(".vx-account-popup:popover-open")).toBeVisible();
  });
}

test("search, ArrowDown, and Enter change the current instance without leaving Discover", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US", instances: [
    { name: "Oak", loader: "vanilla", lastPlayed: "2026-12-01T12:00:00Z" },
    { name: "Quartz", loader: "fabric", loaderVersion: "0.16.9" },
    { name: "Broken", issue: "metadataInvalid" },
  ] });
  await boot(page);
  const opener = page.locator(instance);
  await opener.click();
  const popup = page.getByRole("dialog", { name: "Switch instance" });
  const search = popup.getByRole("searchbox");
  await expect(search).toBeFocused();
  await expect(popup.getByText("Recent", { exact: true })).toBeVisible();
  await expect(popup.getByText("Has problems", { exact: true })).toBeVisible();
  await search.fill("quartz");
  const option = popup.getByRole("option", { name: /Quartz/ });
  await expect(option).toHaveCount(1);
  await expect(option.locator(".vx-instance-switcher__glyph")).toHaveCSS("width", "24px");
  await expect(option.locator(".vx-instance-switcher__glyph")).toHaveCSS("height", "24px");
  await search.press("ArrowDown");
  await expect(option).toBeFocused();
  await option.press("Enter");
  await expect(opener).toBeFocused();
  await expect(opener).toHaveAttribute("title", /Quartz/);
  await expect(page.locator('main[data-current-page="discover"]')).toBeVisible();
  await opener.click();
  await expect(search).toHaveValue("");
  await popup.getByRole("button", { name: "View details" }).click();
  await expect(page.locator(".vx-detail-header h1")).toContainText("Quartz");
});

test("account switching, sign-in and layer-page navigation keep their focus owners", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await boot(page);
  const opener = page.locator(account);
  await opener.click();
  const popup = page.locator(".vx-account-popup:popover-open");
  await popup.getByRole("button", { name: /AmberFixture/ }).click();
  await expect(opener).toHaveAccessibleName(/AmberFixture/);
  await expect(opener).toBeFocused();
  await opener.click();
  await popup.getByRole("button", { name: "Add account" }).click();
  const login = page.locator(".vx-login-dialog[open]");
  await expect(login).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(login).toHaveCount(0);
  await expect(opener).toBeFocused();
  await opener.click();
  await popup.getByRole("button", { name: "Manage accounts and skins" }).click();
  await expect(opener).toHaveAttribute("aria-current", "page");
  await expect(page.locator(".vx-accounts-page h1")).toBeFocused();
  await opener.click();
  await page.keyboard.press("Escape");
  await expect(opener).toHaveAttribute("aria-current", "page");
  await expect(opener).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator('main[data-current-page="discover"]')).toBeVisible();
});

test("Ctrl+J and task actions use the task layer and keep the current route", async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await seedTasks(page, [
    task("First", "running"), task("Second", "running"), task("Third", "queued"), task("Fourth", "queued"),
    task("Broken", "failed", { error: "Fixture failure", retryable: true }), task("Ready", "completed"),
  ]);
  await boot(page);
  await page.keyboard.press("Control+j");
  const popup = page.locator(".vx-queue-popup:popover-open");
  await expect(popup.getByRole("button", { name: "Open Downloads" })).toBeFocused();
  await expect(popup.locator("[data-queue-task]")).toHaveCount(3);
  await expect(popup.getByRole("heading", { name: "Needs attention" })).toBeVisible();
  await expect(popup.getByText("Fixture failure")).toBeVisible();
  await expect(popup.getByRole("heading", { name: "Done" })).toBeVisible();
  await popup.getByRole("button", { name: "Pause all" }).click();
  await expect(popup.getByRole("button", { name: "Pause all" })).toBeDisabled();
  await popup.getByRole("button", { name: "Retry" }).click();
  await expect(popup.getByRole("button", { name: "Retry" })).toHaveCount(0);
  await expect(page.locator('main[data-current-page="discover"]')).toBeVisible();
  await page.keyboard.press("Control+j");
  await expect(page.locator(queue)).toBeFocused();
  await expect(popup).toHaveCount(0);
  await page.keyboard.press("Control+j");
  await popup.getByRole("button", { name: "Open Downloads" }).click();
  await expect(page.locator(queue)).toHaveAttribute("aria-current", "page");
  await expect(page.locator(".vx-downloads-page h1")).toBeFocused();
});

test("the task layer's titles line up with their actions and sit close to their rows", async ({ page }) => {
  await installLauncherFixture(page, { language: "zh-CN" });
  await seedTasks(page, [task("First", "running"), task("Broken", "failed", { error: "x", retryable: true }), task("Ready", "completed")]);
  await boot(page);
  await page.keyboard.press("Control+j");
  const popup = page.locator(".vx-queue-popup:popover-open");
  await expect(popup.locator(".vx-overlay-motion")).toHaveCSS("transform", /^(?:none|matrix\(1, 0, 0, 1, 0, 0\))$/);
  const layout = await popup.evaluate(element => {
    const box = (target: Element) => target.getBoundingClientRect();
    const middle = (target: Element) => box(target).y + box(target).height / 2;
    const header = element.querySelector(".vx-queue-popup__header")!;
    return {
      header: middle(header.querySelector(".vx-section-heading__title")!) - middle(header.querySelector("button")!),
      gaps: [...element.querySelectorAll(".vx-queue-popup__body .vx-section-heading")].map(heading =>
        box(heading.nextElementSibling!).y - box(heading.querySelector(".vx-section-heading__title")!).bottom),
    };
  });
  expect(Math.abs(layout.header)).toBeLessThanOrEqual(1);
  expect(layout.gaps).toHaveLength(3);
  for (const gap of layout.gaps) expect(gap).toBeLessThanOrEqual(8);
});

for (const effects of ["full", "lite"] as const) {
  test(`off-page completion in ${effects} shows the right ceremony`, async ({ page }) => {
    await installLauncherFixture(page, { language: "en-US", effects });
    const initial = [task("Success", "running"), task("Error", "running"), task("Cancel", "queued")];
    await seedTasks(page, initial);
    await boot(page);
    const opener = page.locator(queue);
    await expect(opener).toHaveAttribute("data-queue-state", "active");
    await updateTasks(page, [initial[0], task("Error", "failed"), task("Cancel", "cancelled")]);
    await expect(opener).toHaveAttribute("data-queue-state", "attention");
    await expect(page.locator(".vx-completion-flight")).toHaveCount(0);
    await expect(page.locator('[data-arrival-pulse="true"]')).toHaveCount(0);
    const observation = page.evaluate(() => {
      const origin = document.querySelector('[data-layer="downloads"]')!.getBoundingClientRect();
      return new Promise<{ takeoff: number | null; pulse: number | null; x: number | null; expected: number }>(resolve => {
        const start = performance.now();
        let takeoff: number | null = null, pulse: number | null = null, x: number | null = null;
        const tick = (time: number) => {
          const flight = document.querySelector<HTMLElement>(".vx-completion-flight");
          if (flight && takeoff === null) {
            takeoff = time;
            x = parseFloat(flight.style.getPropertyValue("--flight-x"));
          }
          if (pulse === null && document.querySelector('[data-arrival-pulse="true"]')) pulse = time;
          if (time - start < 760) requestAnimationFrame(tick);
          else resolve({ takeoff, pulse, x, expected: origin.x + origin.width / 2 });
        };
        requestAnimationFrame(tick);
      });
    });
    await updateTasks(page, [task("Success", "completed")]);
    const result = await observation;
    if (effects === "full") {
      // 380 ms by design, fired by a timer: never earlier than two sampled frames, and up to
      // about four frames late when the test machine is loaded (measured 360–451 ms under load).
      expect(result.x).toBeCloseTo(result.expected, 0);
      expect(result.pulse! - result.takeoff!).toBeGreaterThanOrEqual(347);
      expect(result.pulse! - result.takeoff!).toBeLessThanOrEqual(440);
    } else {
      expect(result.takeoff).toBeNull();
      expect(result.pulse).toBeNull();
    }
    const badge = page.locator(".vx-floating-nav__count-slot");
    await expect(badge).toHaveAttribute("data-visible", "true");
    await expect(badge).toHaveText("1");
    await opener.click();
    const surface = page.locator(".vx-queue-popup:popover-open .vx-overlay-motion");
    if (effects === "lite") {
      await expect(surface).toHaveCSS("backdrop-filter", "none");
      await expect(surface).toHaveCSS("transform", "none");
    }
  });
}
