// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

test("Aurora keeps drafts, live turns and child reports in their own conversations", async ({ page }, info) => {
  await page.setViewportSize({ width: 1130, height: 740 });
  await installLauncherFixture(page, {
    language: "zh-CN",
    assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" },
  });
  await page.addInitScript(() => {
    const api = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = api.invoke;
    const sessions: string[] = [];
    Object.assign(window, { sessions, statusReads: 0 });
    api.invoke = async (name, args) => {
      const data = await original(name, args);
      if (name === "get_assistant_status" && data) {
        (window as unknown as { statusReads: number }).statusReads++;
        Object.assign(data, { canDelegate: true });
      }
      if (name === "assistant_chat" && data) {
        const request = args!.request as { sessionId: string; prompt: string };
        sessions.push(request.sessionId);
        if (sessions.length === 1) {
          await new Promise<void>(resolve => Object.assign(window, { finishAurora: resolve }));
          Object.assign(data, { reply: "已核对 Aurora 的内存分配。", traces: [{
            id: "review", name: "delegate_task", arguments: {}, tier: "readOnly", status: "executed",
            child: { id: "reviewer", role: "environment", task: "复核当前内存设置", state: "completed",
              summary: "当前实例分配了 4 GB 内存。", unknowns: [], calls: [],
              facts: [{ source: "get_memory_overview", value: "4096 MiB" }] },
          }] });
        } else Object.assign(data, { reply: "收到另一条消息。" });
      }
      return data;
    };
  });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  const dialog = page.locator("dialog.vx-assistant-dialog");
  const current = dialog.locator(".vx-threads__slot:not([inert])");
  const field = current.locator("textarea");
  const add = dialog.getByRole("button", { name: "新建对话", exact: true });
  const close = dialog.getByRole("button", { name: "关闭当前对话", exact: true });
  const tabs = dialog.getByRole("tab");
  const ids = () => page.evaluate(() => (window as unknown as { sessions: string[] }).sessions);
  await field.fill("检查 Aurora 的内存");
  const delegate = current.getByRole("button", { name: "子代理", exact: true });
  const choose = async (name: string) => {
    await delegate.click();
    await page.getByRole("menuitem", { name, exact: true }).click();
    await expect(field).toBeFocused();
  };
  await choose("自动分工");
  await expect(field).toHaveValue(/独立调查/);
  await choose("内容清点");
  await expect(field).toHaveValue(/^检查 Aurora 的内存\n\n请让子代理清点[^\n]*兼容问题。$/);
  await choose("崩溃排查");
  await expect(field).toHaveValue(/^检查 Aurora 的内存\n\n请让子代理查看[^\n]*崩溃分类/);
  await choose("崩溃排查");
  await expect(field).toHaveValue("检查 Aurora 的内存");
  await choose("环境分析");
  await expect(field).toHaveValue(/^检查 Aurora 的内存\n\n请让子代理分析/);
  await expect.poll(() => field.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  expect(await ids()).toEqual([]);
  await field.press("Enter");
  await expect.poll(ids).toHaveLength(1);
  const statusReads = () => page.evaluate(() => (window as unknown as { statusReads: number }).statusReads);
  const opened = await statusReads();
  await add.click();
  await expect(field).toBeFocused();
  await expect(field).toHaveValue("");
  await field.fill("第二个草稿");
  await tabs.first().click();
  await expect(close).toBeDisabled();
  await tabs.last().click();
  await expect(field).toHaveValue("第二个草稿");
  expect(await statusReads()).toBe(opened);
  await page.evaluate(() => (window as unknown as { finishAurora(): void }).finishAurora());
  await expect(tabs.first().getByRole("img")).toHaveCount(0);
  await expect(current.locator(".vx-assistant-child")).toHaveCount(0);
  await field.press("Enter");
  await expect(current).toContainText("收到另一条消息");
  await tabs.first().click();
  await expect(current).toContainText("已核对 Aurora");
  const child = current.locator(".vx-assistant-child");
  await child.getByRole("button").click();
  await expect(child).toContainText("4096 MiB");
  await expect.poll(() => dialog.evaluate(el => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
  await expect.poll(() => child.evaluate(el => el.getAnimations({ subtree: true })
    .filter(a => a.playState === "running" && a.effect?.getComputedTiming().iterations !== Infinity).length)).toBe(0);
  const fact = child.locator(".vx-assistant-child__fact");
  await expect(fact).toBeInViewport({ ratio: 0.95, timeout: 2000 });
  const transcript = current.getByRole("log");
  await transcript.evaluate(el => { el.scrollTop = 0; });
  await expect.poll(() => transcript.evaluate(el => el.scrollHeight - el.clientHeight)).toBeGreaterThan(25);
  await tabs.last().click();
  await expect(field).toHaveValue("");
  await tabs.first().click();
  await expect(child.getByRole("button")).toHaveAttribute("aria-expanded", "true");
  await expect.poll(() => transcript.evaluate(el => el.scrollTop)).toBeLessThan(2);
  await fact.scrollIntoViewIfNeeded();
  await expect(current.locator(".vx-assistant-child__tag")).toHaveText("环境分析");
  await page.screenshot({ path: info.outputPath("aurora-threads.png") });
  await field.fill("再查一下版本");
  await field.press("Enter");
  await expect.poll(ids).toHaveLength(3);
  const sent = await ids();
  expect(sent[0]).not.toBe(sent[1]);
  expect(sent[0]).toBe(sent[2]);
  await add.click();
  await expect(add).toBeDisabled();
  await expect(tabs).toHaveCount(3);
  await close.click();
  await expect(tabs).toHaveCount(2);
  await tabs.last().press("ArrowLeft");
  await expect(tabs.first()).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("dialog.vx-assistant-dialog[open]")).toHaveCount(1);
});

test("Aurora carries the new conversation from the plus to a single welcome star", async ({ page }) => {
  await installLauncherFixture(page, {
    language: "zh-CN", effects: "full", assistant: { model: "Aurora", baseUrl: "http://127.0.0.1:11434/v1" },
  });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  const dialog = page.locator("dialog.vx-assistant-dialog");
  const add = dialog.getByRole("button", { name: "新建对话", exact: true });
  const target = dialog.locator(".vx-threads__slot:not([inert]) .vx-assistant-empty .vx-lumen-star");
  const star = dialog.locator(".vx-thread-birth");
  await expect(target).toBeVisible();
  // Capture the hand-off during the DOM commit, independent of the test runner's clock.
  const origin = await add.evaluate(button => new Promise<boolean>(resolve => {
    const modal = button.closest("dialog")!;
    const seen = new MutationObserver(() => {
      const travelling = modal.querySelector(".vx-thread-birth > svg");
      if (!travelling) return;
      const first = travelling.getBoundingClientRect();
      const start = button.getBoundingClientRect();
      seen.disconnect();
      resolve(Math.hypot(first.x + first.width / 2 - start.x - start.width / 2,
        first.y + first.height / 2 - start.y - start.height / 2) < 4);
    });
    seen.observe(modal, { childList: true, subtree: true });
    (button as HTMLButtonElement).click();
    setTimeout(() => { seen.disconnect(); resolve(false); }, 2000);
  }));
  expect(origin).toBe(true);
  await expect(star).toHaveCount(0);
  await expect(target).toBeVisible();
  await expect(dialog.locator(".vx-threads__slot:not([inert]) textarea")).toBeFocused();
  await add.evaluate(button => (button as HTMLButtonElement).click());
  await dialog.getByRole("tab").first().click();
  await expect(star).toHaveCount(0);
  await expect(target).toBeVisible();
  await page.emulateMedia({ reducedMotion: "reduce" });
  await dialog.getByRole("button", { name: "关闭当前对话", exact: true }).click();
  await add.click();
  await expect(star).toHaveCount(0);
  await expect(target).toBeVisible();
});
