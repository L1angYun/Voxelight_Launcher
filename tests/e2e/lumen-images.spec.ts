// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

// A page navigation bypasses the launcher's close guard. Check the committed
// rows before reloading, since the transcript renders while its write is pending.
function savedHistory(page: Page) {
  return page.evaluate(() => new Promise<{ roles: string[]; images: number; pendingImage: boolean }>((resolve, reject) => {
    const open = indexedDB.open("voxelight-lumen-images");
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const read = db.transaction("messages").objectStore("messages").getAll();
      read.onerror = () => reject(read.error);
      read.onsuccess = () => resolve({
        roles: read.result.map(row => row.role),
        images: read.result.reduce((total, row) => total + (row.images?.length ?? 0), 0),
        pendingImage: read.result.some(row => row.pending && row.images?.length),
      });
      db.close();
    };
  }));
}

for (const theme of ["dark", "light"] as const) {
  test(`Aurora pastes, previews, removes and sends images in both Lumen views (${theme})`, async ({ page }, info) => {
    test.setTimeout(90_000);
    await installLauncherFixture(page, {
      theme, language: "en-US", firstInstanceName: "Aurora",
      assistant: { model: "Aurora", baseUrl: "http://127.0.0.1:11434/v1" },
    });
    await page.addInitScript(() => {
      const api = (window as unknown as {
        __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
      }).__TAURI_INTERNALS__;
      const original = api.invoke;
      api.invoke = async (name, args) => {
        if (name === "assistant_chat") {
          const request = args!.request as { images?: string[] };
          document.body.dataset.sentImages = String(request.images?.length ?? 0);
          if (document.body.dataset.refuse && request.images?.length) {
            throw { code: "assistant.imageRefused" };
          }
        }
        return original(name, args);
      };
    });
    const open = async () => {
      await page.goto("/");
      await page.locator("main").click({ position: { x: 5, y: 5 } });
    };
    await open();
    // Use only the fixture's pixels. Leave the system clipboard alone.
    const screenshot = (await page.screenshot()).toString("base64");
    await page.keyboard.press("Control+Shift+K");
    const dialog = page.locator("dialog.vx-assistant-dialog");
    const field = dialog.locator("textarea");
    await field.focus();
    await field.evaluate(async (input, png) => {
      const data = new DataTransfer();
      const image = await (await fetch("data:image/png;base64," + png)).blob();
      data.items.add(new File([image], "Aurora.png", { type: "image/png" }));
      const bitmap = await createImageBitmap(image);
      const canvas = document.createElement("canvas");
      canvas.width = 1920;
      canvas.height = 1080;
      canvas.getContext("2d")!.drawImage(bitmap, 0, 0, 680, 480, 0, 0, 1920, 1080);
      bitmap.close();
      const jpeg = await new Promise<Blob>(resolve => canvas.toBlob(blob => resolve(blob!), "image/jpeg"));
      data.items.add(new File([jpeg], "Aurora.jpg", { type: "image/jpeg" }));
      data.setData("text/plain", "What should I change for Aurora?");
      input.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data }));
    }, screenshot);
    await expect(field).toHaveValue("What should I change for Aurora?");
    const images = dialog.locator("form img");
    await expect(images).toHaveCount(2);
    await expect.poll(() => images.last().evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(1568);
    expect(await page.locator("body").getAttribute("data-sent-images")).toBeNull();
    for (const size of ["small", "full"]) {
      if (size === "full") {
        await page.setViewportSize({ width: 1440, height: 930 });
        await dialog.getByRole("button", { name: "Maximize" }).click();
        await expect(dialog).toHaveClass(/maximized/);
      } else {
        await page.setViewportSize({ width: 1050, height: 720 });
      }
      await expect.poll(() => dialog.evaluate(el => el.getAnimations({ subtree: true })
        .filter(a => a.playState === "running" && a.effect?.getComputedTiming().iterations !== Infinity).length)).toBe(0);
      await expect(images.first()).toBeInViewport({ ratio: 1 });
      await expect(field).toBeInViewport({ ratio: 1 });
      await page.screenshot({ path: info.outputPath(`input-${theme}-${size}.png`) });
    }
    if (theme === "light") await page.emulateMedia({ reducedMotion: "reduce" });
    const view = dialog.getByRole("button", { name: "View image 1" });
    await view.press("Enter");
    const preview = page.getByRole("dialog", { name: "Image 1" });
    await expect(preview.locator("img")).toBeVisible();
    await expect.poll(() => preview.locator("img").evaluate(el => el.clientWidth)).toBeGreaterThan(400);
    await page.keyboard.press("Escape");
    await expect(preview).not.toBeVisible();
    await expect(view).toBeFocused();
    await dialog.getByRole("button", { name: "Remove image 2" }).press("Enter");
    await expect(images).toHaveCount(1);
    // Delayed preview cleanup must not steal focus back from the composer.
    await expect(page.locator(".vx-lumen-preview img")).toHaveCount(0);
    await expect(field).toBeFocused();
    await field.press("Enter");
    await expect(page.locator("body")).toHaveAttribute("data-sent-images", "1");
    const sent = dialog.getByRole("log").locator(".vx-assistant-message--user");
    await expect(sent.locator("img")).toBeVisible();
    await expect(dialog.locator(".vx-assistant-message--assistant")).toBeVisible();
    await sent.getByRole("button", { name: "View image 1" }).click();
    await expect(preview.locator("img")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(preview).not.toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).not.toBeVisible();
    await page.keyboard.press("Control+Shift+K");
    await expect(sent.locator("img")).toBeVisible();
    await expect.poll(() => savedHistory(page)).toEqual({ roles: ["user", "assistant"], images: 1, pendingImage: false });
    await open();
    await page.keyboard.press("Control+Shift+K");
    await expect(sent.locator("img")).toBeVisible();
    await expect(sent).toContainText("Aurora");
    expect(await page.locator("body").getAttribute("data-sent-images")).toBeNull();
    await field.fill("Another question");
    await field.press("Enter");
    await expect(page.locator("body")).toHaveAttribute("data-sent-images", "0");
    if (theme === "dark") {
      await dialog.getByRole("button", { name: "Clear", exact: true }).click();
    } else {
      await dialog.getByRole("button", { name: "New conversation", exact: true }).click();
      await dialog.getByRole("tab").first().click();
      await dialog.getByRole("button", { name: "Close current conversation" }).click();
      await expect(dialog.getByRole("tab")).toHaveCount(0);
    }
    await expect(sent).toHaveCount(0);
    await expect.poll(() => savedHistory(page)).toEqual({ roles: [], images: 0, pendingImage: false });
    await open();
    await page.keyboard.press("Control+Shift+K");
    await expect(field).toBeVisible();
    await expect(sent).toHaveCount(0);

    // Exercise actual WebP and GIF decoders and explicit text-only recovery.
    await field.evaluate(async input => {
      document.body.dataset.refuse = "true";
      const data = new DataTransfer();
      const gif = await (await fetch("data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==")).blob();
      const canvas = document.createElement("canvas");
      const webp = await new Promise<Blob>(resolve => canvas.toBlob(blob => resolve(blob!), "image/webp"));
      data.items.add(new File([gif], "Aurora.gif", { type: "image/gif" }));
      data.items.add(new File([webp], "Aurora.webp", { type: "image/webp" }));
      input.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data }));
    });
    await expect(images).toHaveCount(2);
    await view.click();
    await expect.poll(() => preview.locator("img").evaluate(el => Math.min(el.clientWidth, el.clientHeight))).toBeGreaterThan(64);
    await page.keyboard.press("Escape");
    await expect(preview).not.toBeVisible();
    await field.fill("Aurora");
    await field.press("Enter");
    await expect(page.locator("body")).toHaveAttribute("data-sent-images", "2");
    await expect(field).toHaveValue("Aurora");
    await expect(images).toHaveCount(2);
    await expect(sent).toHaveCount(0);
    await dialog.getByRole("button", { name: "Send text only" }).click();
    await expect(page.locator("body")).toHaveAttribute("data-sent-images", "0");
    await expect(sent).toHaveText(/Aurora/);
    await expect(sent.locator("img")).toHaveCount(0);
  });
}

for (const outcome of ["pending", "boundary", "refusal", "reset"] as const) {
  test('Aurora saves submitted images and reconciles ' + outcome + ' on reload', async ({ page }) => {
    await installLauncherFixture(page, {
      theme: "dark", language: "en-US", firstInstanceName: "Aurora",
      assistant: { model: "Aurora", baseUrl: "http://127.0.0.1:11434/v1" },
    });
    await page.addInitScript(mode => {
      const api = (window as unknown as {
        __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
      }).__TAURI_INTERNALS__;
      const original = api.invoke;
      api.invoke = async (name, args) => {
        if (name === "assistant_chat") {
          const request = args!.request as { images?: string[]; useAuto?: boolean };
          if (request.images?.length) {
            if (mode === "refusal") {
              throw { code: request.useAuto ? "assistant.imageRefused" : "assistant.unsupportedEffort" };
            }
            if (mode === "pending") return new Promise(() => {});
            return { ...await original(name, args) as object, reply: "Aurora final answer", sessionEnded: true };
          }
        }
        return original(name, args);
      };
    }, outcome);
    const dialog = page.locator("dialog.vx-assistant-dialog");
    const field = dialog.locator("textarea");
    const open = async () => {
      await page.goto("/");
      await page.locator("main").click({ position: { x: 5, y: 5 } });
      await page.keyboard.press("Control+Shift+K");
      await expect(field).toBeVisible();
    };
    await open();
    await field.evaluate(async input => {
      const data = new DataTransfer();
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 16;
      const png = await new Promise<Blob>(resolve => canvas.toBlob(blob => resolve(blob!)));
      data.items.add(new File([png], "Aurora.png", { type: "image/png" }));
      input.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data }));
    });
    const draft = dialog.locator("form img");
    const sent = dialog.getByRole("log").locator(".vx-assistant-message--user img");
    await expect(draft).toBeVisible();
    await field.fill("Aurora question");
    await field.press("Enter");
    await expect(sent).toBeVisible();
    if (outcome === "refusal") {
      await dialog.getByRole("button", { name: "Use Auto in this chat" }).click();
      await expect(draft).toBeVisible();
      await dialog.getByRole("button", { name: "Send text only" }).click();
      await expect(dialog.locator(".vx-assistant-message--assistant")).toBeVisible();
      await expect(sent).toHaveCount(0);
      await expect.poll(() => savedHistory(page)).toEqual({ roles: [], images: 0, pendingImage: false });
    } else if (outcome === "reset") {
      await expect(dialog.getByRole("log").getByText("Aurora final answer")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).not.toBeVisible();
      await page.locator('[data-page="settings"]').click();
      await page.getByRole("button", { name: "Restore initial state", exact: true }).click();
      const restore = page.getByRole("button", { name: "Restore now", exact: true });
      await expect(page.getByText("Saved Lumen chats and images are erased from this device.")).toBeVisible();
      await restore.click();
      await expect(restore).not.toBeVisible();
    } else if (outcome === "boundary") {
      await expect(dialog.getByRole("log").getByText("Aurora final answer")).toBeVisible();
      await expect.poll(() => savedHistory(page)).toEqual({ roles: ["user", "assistant", "boundary"], images: 1, pendingImage: false });
    } else {
      await expect(field).toBeDisabled();
      await expect.poll(() => savedHistory(page)).toEqual({ roles: ["user"], images: 1, pendingImage: true });
    }
    await open();
    await expect(sent).toHaveCount(outcome === "refusal" || outcome === "reset" ? 0 : 1);
    if (outcome === "boundary") await expect(dialog.getByRole("log").getByText("Aurora final answer")).toBeVisible();
    if (outcome === "pending") await expect(field).toBeEnabled();
  });
}
