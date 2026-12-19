// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

/** The reading column's width (the shell's content box) on every frame for `ms`. */
function recordColumn(page: Page, ms: number) {
  return page.evaluate((duration) => new Promise<number[]>((resolve) => {
    const shell = document.querySelector<HTMLElement>(".vx-assistant-shell")!;
    const widths: number[] = [];
    const start = performance.now();
    const step = () => {
      const style = getComputedStyle(shell);
      widths.push(shell.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight));
      if (performance.now() - start < duration) requestAnimationFrame(step); else resolve(widths);
    };
    requestAnimationFrame(step);
  }), ms);
}

// Maximize gives Lumen the window's height and keeps the reading width. Restoring
// dropped the centring padding at once while the dialog was still wide, so the
// text stretched across the screen for a moment before shrinking back with it.
test("Lumen keeps its reading width while it grows to the window and back", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 });
  await installLauncherFixture(page, { language: "en-US", assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" } });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  const dialog = page.getByRole("dialog", { name: "Lumen" });
  await expect(dialog).toBeVisible();
  // The baseline is the column once the dialog has no transition left running.
  const settled = () => expect.poll(() => page.locator(".vx-assistant-dialog").evaluate((node) =>
    node.getAnimations({ subtree: true }).filter((animation) => animation.playState === "running").length), { timeout: 10_000 }).toBe(0);
  await settled();
  const [normal] = await recordColumn(page, 0);
  expect(normal).toBeGreaterThan(600);

  for (const name of ["Maximize", "Restore"]) {
    const recording = recordColumn(page, 900);
    await dialog.getByRole("button", { name, exact: true }).click();
    const widths = await recording;
    // Within the dialog's 1 px border, the normal column (24 px side space) and
    // the centred one differ by 2 px, which the resize covers continuously.
    expect(Math.max(...widths), `${name}: ${widths.map(Math.round).join(" ")}`).toBeLessThanOrEqual(normal + 3);
    expect(Math.min(...widths), name).toBeGreaterThanOrEqual(normal - 3);
    await settled();
  }
  expect(Math.abs((await recordColumn(page, 0))[0] - normal)).toBeLessThan(.5);
});
