// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { waitForHomeIntro } from "./helpers/navigation";

type StreamWindow = Window & {
  __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
  __VX_EMIT__: (name: string, value: unknown) => void;
  previewAnswer?: () => void;
  closeBold?: () => void;
  finishAnswer?: () => void;
};

for (const reduced of [false, true]) {
  test(`Aurora keeps the streamed answer in place with ${reduced ? "reduced" : "full"} motion`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    if (reduced) await page.emulateMedia({ reducedMotion: "reduce" });
    await installLauncherFixture(page, {
      language: "en-US", effects: "full", firstInstanceName: "Aurora",
      assistant: { model: "Aurora", baseUrl: "http://127.0.0.1:11434/v1" },
    });
    // Hold the command open until the preview has been read and measured.
    await page.addInitScript(() => {
      const w = window as unknown as StreamWindow;
      const api = w.__TAURI_INTERNALS__;
      const invoke = api.invoke;
      api.invoke = async (name, args) => {
        const result = await invoke(name, args);
        if (name === "assistant_chat" && args?.streamId) {
          const text = "**Aurora** is ready.";
          const { sessionId } = args.request as { sessionId: string };
          await new Promise<void>(resolve => {
            w.previewAnswer = () => w.__VX_EMIT__("lumen://answer", {
              sessionId, streamId: args.streamId, seq: 1, text: "**Aurora",
            });
            w.closeBold = () => w.__VX_EMIT__("lumen://answer", {
              sessionId, streamId: args.streamId, seq: 2, text,
            });
            w.finishAnswer = resolve;
          });
          (result as { reply: string }).reply = text;
        }
        return result;
      };
    });
    await page.goto("/");
    await waitForHomeIntro(page);
    await page.locator("[data-launch-primary]").focus();
    await page.keyboard.press("Control+Shift+K");
    const dialog = page.getByRole("dialog", { name: "Lumen" });
    const running = (name: string) => dialog.evaluate((node, animationName) =>
      node.getAnimations({ subtree: true }).some(a => a instanceof CSSAnimation
        && a.animationName === animationName && a.playState === "running"), name);
    await expect(dialog.locator(".vx-lumen-star")).toBeVisible();
    await expect.poll(() => running("vx-lumen-ripple")).toBe(!reduced);
    const box = dialog.locator(".vx-assistant-transcript-box");
    await box.evaluate(el => {
      const node = el as HTMLElement;
      new MutationObserver(() => {
        if (node.dataset.starFlight) node.dataset.trips = (node.dataset.trips ?? "") + node.dataset.starFlight;
      }).observe(node, { attributes: true, attributeFilter: ["data-star-flight"] });
    });
    const input = dialog.locator("textarea");
    await input.fill("Is Aurora ready?");
    await input.press("Enter");
    await page.waitForFunction(() => Boolean((window as unknown as StreamWindow).previewAnswer));
    await expect(dialog.locator(".vx-assistant-thinking")).toBeVisible();
    await expect.poll(() => running("vx-lumen-orbit")).toBe(!reduced);
    await page.evaluate(() => (window as unknown as StreamWindow).previewAnswer!());
    const body = dialog.locator("[data-streamed] strong").filter({ hasText: /^Aurora$/ });
    const preview = dialog.locator("[data-answer-preview] strong");
    await expect(preview).toHaveText("Aurora");
    await expect(dialog.locator(".vx-assistant-thinking")).toHaveCount(0);
    await expect.poll(() => running("vx-lumen-orbit")).toBe(false);
    await expect.poll(() => running("vx-lumen-writing")).toBe(!reduced);
    await dialog.evaluate(async node => {
      await document.fonts.ready;
      await Promise.allSettled(node.getAnimations({ subtree: true })
        .filter(a => a.playState === "running" && Number.isFinite(a.effect?.getComputedTiming().endTime))
        .map(a => a.finished));
    });
    expect(await box.getAttribute("data-trips")).toBe(reduced ? null : "out");
    await expect(box.locator(".vx-assistant-flight")).toHaveCount(0);
    await expect(dialog.locator("[data-answer-preview] .vx-lumen-mark")).toBeVisible();
    const before = await preview.evaluate(node => {
      const rect = node.getBoundingClientRect();
      const pen = getComputedStyle(node.closest("p")!, "::after");
      return {
        x: rect.x, width: rect.width, top: rect.top,
        glow: getComputedStyle(node).getPropertyValue("--ink-glow").trim(),
        trail: pen.backgroundImage.includes("radial-gradient"),
      };
    });
    expect(before.trail).toBe(!reduced);
    expect(Boolean(before.glow)).toBe(!reduced);
    await page.evaluate(() => (window as unknown as StreamWindow).closeBold!());
    await expect(dialog.locator("[data-answer-preview] .vx-markdown")).toHaveText("Aurora is ready.");
    const after = await preview.boundingBox();
    expect(after?.x).toBeCloseTo(before.x);
    expect(after?.width).toBeCloseTo(before.width);
    const top = before.top;
    await page.evaluate(() => (window as unknown as StreamWindow).finishAnswer!());
    await expect(preview).toHaveCount(0);
    await expect(dialog.locator(".vx-assistant-message--assistant")).toHaveCount(1);
    await expect(dialog.locator(".vx-assistant-traces")).toBeVisible();
    await expect(body).toBeVisible();
    expect(Math.abs(await body.evaluate(node => node.getBoundingClientRect().top) - top)).toBeLessThanOrEqual(1);
    await dialog.locator(".vx-assistant-composer__actions button").first().click();
    await expect(box.locator(".vx-assistant-empty .vx-lumen-star")).toBeVisible();
    expect(await box.getAttribute("data-trips")).toBe(reduced ? null : "outback");
    await expect(box.locator(".vx-assistant-flight")).toHaveCount(0);
  });
}

test("Aurora carries the last preview into a larger final reply without replaying the entire answer", async ({ page }) => {
  await installLauncherFixture(page, {
    language: "en-US", effects: "full", firstInstanceName: "Aurora",
    assistant: { model: "Aurora", baseUrl: "http://127.0.0.1:11434/v1" },
  });
  await page.addInitScript(() => {
    const w = window as unknown as StreamWindow;
    const api = w.__TAURI_INTERNALS__;
    const invoke = api.invoke;
    api.invoke = async (name, args) => {
      const result = await invoke(name, args);
      if (name === "assistant_chat" && args?.streamId) {
        const text = "Aurora 已完成检查。";
        const { sessionId } = args.request as { sessionId: string };
        await new Promise<void>(resolve => {
          w.previewAnswer = () => w.__VX_EMIT__("lumen://answer", { sessionId, streamId: args.streamId, seq: 1, text });
          w.finishAnswer = resolve;
        });
        (result as { reply: string }).reply = text + "\n\n" + "仅补上最后的这一段。".repeat(20);
      }
      return result;
    };
  });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  const field = page.locator("dialog.vx-assistant-dialog textarea");
  await field.fill("Aurora");
  await field.press("Enter");
  await page.waitForFunction(() => Boolean((window as unknown as StreamWindow).previewAnswer));
  await page.evaluate(() => (window as unknown as StreamWindow).previewAnswer!());
  await expect(page.locator("[data-answer-preview] .vx-markdown")).toHaveText("Aurora 已完成检查。");
  const tail = await page.evaluate(() => new Promise<string>(resolve => {
    const observer = new MutationObserver(() => {
      if (!document.querySelector("[data-streamed] .vx-markdown")) return;
      observer.disconnect();
      const ink = CSS.highlights.get("vx-text-reveal");
      resolve(ink ? Array.from(ink, range => range.toString()).join("") : "");
    });
    observer.observe(document.body, { childList: true, subtree: true });
    (window as unknown as StreamWindow).finishAnswer!();
  }));
  expect(tail).toBe("仅补上最后的这一段。".repeat(20));
  await expect.poll(() => page.evaluate(() => CSS.highlights.size)).toBe(0);
});
