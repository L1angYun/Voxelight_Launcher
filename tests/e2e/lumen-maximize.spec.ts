// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Locator, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

const LONG_REPLY = Array.from(
  { length: 14 },
  (_, i) => `第 ${i + 1} 段：Sodium 0.6.${i} 可以更新到 0.6.${i + 1}，Iris 也有新版本。更新前会先备份旧文件，失败时自动还原。`,
).join("\n\n");

interface Rect { x: number; y: number; width: number; height: number; }
interface SeamRects { welcome: Rect | null; lastMessage: Rect | null; composer: Rect | null; }

async function seamRects(page: Page): Promise<SeamRects> {
  return page.evaluate(() => {
    const box = (el: Element | null): Rect | null => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, width: r.width, height: r.height };
    };
    const messages = document.querySelectorAll(".vx-assistant-transcript .vx-assistant-message");
    return {
      welcome: box(document.querySelector(".vx-assistant-empty")),
      lastMessage: box(messages[messages.length - 1] ?? null),
      composer: box(document.querySelector(".vx-assistant-composer")),
    };
  });
}

function expectNear(actual: Rect | null, expected: Rect | null, label: string) {
  if (!actual || !expected) {
    expect(actual, label).toEqual(expected);
    return;
  }
  for (const key of ["x", "y", "width", "height"] as const) {
    expect(Math.abs(actual[key] - expected[key]), `${label} ${key}: ${actual[key]} vs ${expected[key]}`)
      .toBeLessThanOrEqual(1);
  }
}

/** Freeze every animation inside the dialog at a fraction of its end time. */
async function freezeAt(page: Page, fraction: number) {
  await page.evaluate((value) => {
    for (const animation of document.getAnimations()) {
      const target = (animation.effect as KeyframeEffect | null)?.target as Element | undefined;
      if (!target?.closest("dialog")) continue;
      const end = Number(animation.effect!.getComputedTiming().endTime ?? 0);
      // The welcome star keeps rippling independently of the layout.
      if (!Number.isFinite(end)) continue;
      animation.pause();
      animation.currentTime = end * value;
    }
  }, fraction);
  await page.waitForTimeout(120);
}

async function checkSeams(page: Page, dialog: Locator) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Animation.enable");
  for (const [name, maximized] of [["Maximize", true], ["Restore", false]] as const) {
    const before = await seamRects(page);
    await cdp.send("Animation.setPlaybackRate", { playbackRate: 0 });
    await dialog.getByRole("button", { name, exact: true }).click();
    await expect.poll(() => page.locator(".vx-assistant-dialog").evaluate((node) =>
      node.getAttribute("data-gliding"))).toBe("true");
    await freezeAt(page, 0);
    const first = await seamRects(page);
    expectNear(first.welcome, before.welcome, `${name} first welcome`);
    expectNear(first.lastMessage, before.lastMessage, `${name} first last message`);
    expectNear(first.composer, before.composer, `${name} first composer`);

    await freezeAt(page, 0.999);
    const last = await seamRects(page);
    await cdp.send("Animation.setPlaybackRate", { playbackRate: 1 });
    await page.evaluate(() => {
      for (const animation of document.getAnimations()) {
        const target = (animation.effect as KeyframeEffect | null)?.target as Element | undefined;
        if (target?.closest("dialog") && Number.isFinite(animation.effect?.getComputedTiming().endTime)) animation.play();
      }
    });
    await expect.poll(() => page.locator(".vx-assistant-dialog").evaluate((node, wantMax) => {
      const isMax = node.classList.contains("vx-assistant-dialog--maximized");
      const running = node.getAnimations({ subtree: true }).filter((animation) => animation.playState === "running"
        && !(animation instanceof CSSAnimation && animation.animationName === "vx-lumen-ripple")).length;
      return isMax === wantMax && !node.hasAttribute("data-gliding") && running === 0;
    }, maximized), { timeout: 5000 }).toBe(true);
    const landed = await seamRects(page);
    expectNear(last.welcome, landed.welcome, `${name} last welcome`);
    expectNear(last.lastMessage, landed.lastMessage, `${name} last last message`);
    expectNear(last.composer, landed.composer, `${name} last composer`);
  }
  await cdp.detach();
}

// The well and input share the page width when maximized, and return to
// the original dialog width on restore.
test("Lumen widens its transcript and composer on large displays", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 });
  await installLauncherFixture(page, { language: "en-US", assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" } });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  const dialog = page.getByRole("dialog", { name: "Lumen" });
  await expect(dialog).toBeVisible();
  // The baseline is the column once the dialog has no transition left running.
  const settled = () => expect.poll(() => page.locator(".vx-assistant-dialog").evaluate((node) =>
    node.getAnimations({ subtree: true }).filter((animation) => animation.playState === "running"
        && !(animation instanceof CSSAnimation && animation.animationName === "vx-lumen-ripple")).length), { timeout: 10_000 }).toBe(0);
  await settled();
  const widths = () => dialog.evaluate(node =>
    [".vx-assistant-transcript-box", ".vx-assistant-composer"].map(selector =>
      node.querySelector(selector)!.getBoundingClientRect().width));
  const normal = await widths();
  expect(normal[0]).toBeGreaterThan(600);
  await dialog.getByRole("button", { name: "Maximize", exact: true }).click();
  await settled();
  const wide = await widths();
  expect(wide[0]).toBeGreaterThan(normal[0] * 1.5);
  expect(wide[1]).toBeCloseTo(wide[0], 0);
  await page.setViewportSize({ width: 2560, height: 1392 });
  const large = await widths();
  expect(large[0]).toBeGreaterThan(wide[0]);
  expect(large[0]).toBeLessThanOrEqual(1600);
  expect(large[1]).toBeCloseTo(large[0], 0);
  await dialog.getByRole("button", { name: "Restore", exact: true }).click();
  await settled();
  expect(await widths()).toEqual(normal);
});

// Maximize and Restore glide on the destination layout: the frozen first frame
// must match the layout before the click and the frozen last frame the landed
// layout, including centred welcome content and a bottom-pinned conversation.
test("Lumen's maximize and restore seams match both layouts", async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 1600, height: 900 });
  await installLauncherFixture(page, {
    language: "en-US",
    assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" },
  });
  await page.addInitScript((reply) => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const result = await original(name, args);
      if (name === "assistant_chat" && result && typeof result === "object") (result as { reply: string }).reply = reply;
      return result;
    };
  }, LONG_REPLY);
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  const dialog = page.getByRole("dialog", { name: "Lumen" });
  await expect(dialog).toBeVisible();
  const settled = () => expect.poll(() => page.locator(".vx-assistant-dialog").evaluate((node) =>
    node.getAnimations({ subtree: true }).filter((animation) => animation.playState === "running"
        && !(animation instanceof CSSAnimation && animation.animationName === "vx-lumen-ripple")).length), { timeout: 10_000 }).toBe(0);
  await settled();

  await checkSeams(page, dialog);

  const box = dialog.locator("textarea");
  await box.fill("检查 1.20.4Fa 的模组更新");
  await box.press("Enter");
  await expect(dialog.locator(".vx-assistant-transcript")).toContainText("第 14 段", { timeout: 15_000 });
  await expect(dialog.locator(".vx-assistant-thinking")).toHaveCount(0);
  await page.evaluate(() => document.fonts.ready);
  await dialog.locator(".vx-assistant-transcript").evaluate((node) => { node.scrollTop = node.scrollHeight; });
  await expect.poll(() => dialog.locator(".vx-assistant-transcript").evaluate((node) =>
    node.scrollHeight - node.scrollTop - node.clientHeight), { timeout: 5000 }).toBeLessThanOrEqual(24);
  await settled();

  await checkSeams(page, dialog);
});
