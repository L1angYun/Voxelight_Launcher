import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { waitForHomeIntro } from "./helpers/navigation";

test("Aurora raises copies only on the saving row and folds after the command succeeds", async ({ page }) => {
  await installLauncherFixture(page, { effects: "full", firstInstanceName: "Aurora", language: "en-US" });
  await page.goto("/");
  await waitForHomeIntro(page);
  await page.evaluate(() => {
    const api = (window as unknown as { __TAURI_INTERNALS__: {
      invoke: (name: string, ...args: unknown[]) => Promise<unknown>;
    } }).__TAURI_INTERNALS__;
    const original = api.invoke;
    api.invoke = async (name, ...args) => {
      if (name === "list_worlds") return ["Aurora", "Aurora II"].map(folderName =>
        ({ name: folderName, folderName, sizeBytes: 2048, versionName: "1.21.1" }));
      if (name === "backup_world") return new Promise<void>(resolve => {
        window.addEventListener("finish-backup", () => resolve(), { once: true });
      });
      return original(name, ...args);
    };
  });
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await page.locator('.vx-instance-card[data-instance-id="fixture-world"] .vx-instance-card__select').click();
  await page.locator("#instance-tab-worlds").click();
  const rows = page.locator(".vx-world-row");
  const row = rows.first();
  const tile = row.locator(".vx-world-row__stack > .vx-world-row__icon");
  const copies = row.locator(".vx-world-row__copies");
  await expect(tile).toBeVisible();
  await expect(copies).toHaveCount(0);
  await row.getByRole("button").first().click();
  await expect(row).toHaveAttribute("aria-busy", "true");
  await expect(copies).toBeVisible();
  await expect(row.locator(".vx-world-row__stack")).toHaveAttribute("aria-hidden", "true");
  await expect(copies.locator(".vx-world-row__icon")).toHaveCount(2);
  await expect(rows.last().locator(".vx-world-row__copies")).toHaveCount(0);
  await copies.evaluate(async stack => {
    await Promise.all(stack.getAnimations({ subtree: true }).map(animation => animation.finished));
    if (stack.hasAttribute("data-folding")) throw new Error("Folded before backup finished");
    new MutationObserver((_, observer) => {
      if (stack.hasAttribute("data-folding")) {
        document.body.setAttribute("data-observed-fold", "true");
        observer.disconnect();
      }
    }).observe(stack, { attributes: true });
    window.dispatchEvent(new Event("finish-backup"));
  });
  await expect(page.locator("body")).toHaveAttribute("data-observed-fold", "true");
  await expect(copies).toHaveCount(0);
  await expect(tile).toBeVisible();
});
