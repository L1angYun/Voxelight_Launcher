import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

// Deleting files from an instance: the row answers at once, says what is going
// on when that takes time, and leaves in a way the motion settings allow.

const PACKS = Array.from({ length: 14 }, (_, index) => ({ fileName: `aurora-${String(index + 1).padStart(2, "0")}.zip` }));

async function openPacks(page: Page, options: Parameters<typeof installLauncherFixture>[1], { holdMs = 0, returns = false } = {}) {
  await installLauncherFixture(page, { language: "en-US", instanceCount: 1, localResources: PACKS, ...options });
  await page.addInitScript(({ holdMs, returns }) => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    let deleted = false;
    internals.invoke = async (name, args) => {
      if (name === "delete_local_resources") {
        await new Promise((resolve) => setTimeout(resolve, holdMs));
        // Another program puts the files back before the list is read again.
        deleted = true;
        if (returns) return { deleted: (args as { groups: { fileNames: string[] }[] }).groups.flatMap((group) => group.fileNames) };
      }
      if (name === "list_local_resources" && deleted && returns) await new Promise((resolve) => setTimeout(resolve, 200));
      return original(name, args);
    };
    // Every canvas the page adds for the effect, and how far up it painted.
    const seen = { canvases: 0, highest: Number.POSITIVE_INFINITY, limit: 0, besideNotices: false };
    (window as unknown as { crumble: typeof seen }).crumble = seen;
    new MutationObserver((records) => {
      for (const node of records.flatMap((record) => [...record.addedNodes])) {
        if (!(node instanceof HTMLCanvasElement) || !node.classList.contains("vx-crumble")) continue;
        seen.canvases += 1;
        seen.limit = document.querySelector(".vx-instance-tabstrip")!.getBoundingClientRect().bottom;
        seen.besideNotices = Boolean(node.parentElement!.querySelector(".vx-toast-root"));
        const read = () => {
          if (!node.isConnected) return;
          const { data } = node.getContext("2d")!.getImageData(0, 0, node.width, node.height);
          const first = data.findIndex((value, index) => index % 4 === 3 && value > 0);
          if (first >= 0) seen.highest = Math.min(seen.highest, Math.floor(first / 4 / node.width) / devicePixelRatio);
          requestAnimationFrame(read);
        };
        requestAnimationFrame(read);
      }
    }).observe(document, { childList: true, subtree: true });
  }, { holdMs, returns });
  await page.goto("/");
  await page.locator('nav button[data-page="library"]').click();
  await page.locator(".vx-instance-card__select").first().click();
  await page.locator('[role="tab"][data-tab="content"]').click();
  await expect(rows(page)).toHaveCount(PACKS.length);
}

const rows = (page: Page) => page.locator(".vx-resource-file-row");
const row = (page: Page, name: string) => rows(page).filter({ hasText: name });
const effect = (page: Page) => page.evaluate(() => (window as unknown as { crumble: { canvases: number; highest: number; limit: number; besideNotices: boolean } }).crumble);

async function confirmDelete(page: Page, inspectFrame: boolean) {
  if (inspectFrame) {
    // A round trip through the browser can outlast the effect. Advance through
    // real canvas paints, then hold a frame while the test inspects the row.
    await page.clock.install();
    await page.clock.pauseAt(new Date(await page.evaluate(() => Date.now()) + 1000));
  }
  await page.locator("dialog[open]").getByRole("button", { name: "Confirm" }).click();
  if (inspectFrame) await page.clock.runFor(160);
}

/** Deletes one file from its own menu and says where its row stood. */
async function deleteOne(page: Page, name: string, inspectFrame = false) {
  await row(page, name).locator(".vx-content-more").click();
  await page.getByRole("menuitem", { name: "Delete" }).click();
  const place = (await row(page, name).boundingBox())!.y;
  await confirmDelete(page, inspectFrame);
  return place;
}

for (const theme of ["light", "dark"] as const) {
  test(`a file that takes a while to delete says so in its row (${theme})`, async ({ page }) => {
    await openPacks(page, { theme }, { holdMs: 1500 });
    await deleteOne(page, "aurora-02");
    const going = row(page, "aurora-02");
    await expect(going).toHaveAttribute("aria-busy", "true");
    await expect(going.getByText("Deleting")).toHaveCSS("opacity", "1");
    // What it replaces is out of reach too, not only out of sight.
    await expect(going.locator(".vx-content-pending ~ *").last()).toHaveCSS("opacity", "0");
    await expect(going.locator(".vx-content-pending ~ *").last()).toHaveCSS("visibility", "hidden");
    await expect(row(page, "aurora-03").getByText("Deleting")).toHaveCount(0);
    await expect(rows(page)).toHaveCount(PACKS.length - 1);
    await expect(page.locator(".vx-toast")).toContainText("1 resource permanently deleted from disk.");
  });
}

test("a deleted row falls apart, out of reach, and its place closes", async ({ page }) => {
  await openPacks(page, { effects: "full" });
  const below = row(page, "aurora-03");
  const place = await deleteOne(page, "aurora-02", true);
  await expect(page.locator(".vx-crumble")).toHaveCount(1);
  await expect(row(page, "aurora-02")).toHaveAttribute("inert", "");
  await page.clock.resume();
  await expect(rows(page)).toHaveCount(PACKS.length - 1);
  await expect(page.locator(".vx-crumble")).toHaveCount(0);
  await expect.poll(async () => Math.abs((await below.boundingBox())!.y - place)).toBeLessThan(1);
  expect(await effect(page)).toMatchObject({ canvases: 1, besideNotices: true });
});

for (const effects of ["full", "lite"] as const) test(`a file that comes back while its row leaves is there again afterwards in ${effects} mode`, async ({ page }) => {
  await openPacks(page, { effects }, { returns: true });
  await deleteOne(page, "aurora-02");
  await expect(page.locator(".vx-toast")).toBeVisible();
  await expect(page.locator(".vx-resource-file-row[data-leaving]")).toHaveCount(0);
  expect((await effect(page)).canvases).toBe(effects === "full" ? 1 : 0);
  await expect(rows(page)).toHaveCount(PACKS.length);
  await expect(row(page, "aurora-02")).toHaveCSS("opacity", "1");
  await expect(row(page, "aurora-02")).toHaveCSS("mask-image", "none");
  const height = async (name: string) => (await row(page, name).boundingBox())!.height;
  await expect.poll(async () => await height("aurora-02") - await height("aurora-03")).toBe(0);
});

test("deleting the only match of a search leaves the keyboard in the search", async ({ page }) => {
  await openPacks(page, { effects: "full" });
  const search = page.getByRole("searchbox", { name: "Search files" });
  await search.fill("aurora-02");
  await expect(rows(page)).toHaveCount(1);
  await deleteOne(page, "aurora-02");
  await expect(rows(page)).toHaveCount(0);
  await expect(page.locator(".vx-crumble")).toHaveCount(0);
  await expect(search).toBeFocused();
});

test("deleting far down a list leaves it where it is", async ({ page }) => {
  await page.setViewportSize({ width: 1180, height: 640 });
  await openPacks(page, { effects: "full" });
  const next = row(page, "aurora-11");
  const place = await deleteOne(page, "aurora-10");
  await expect(rows(page)).toHaveCount(PACKS.length - 1);
  expect(Math.abs((await next.boundingBox())!.y - place)).toBeLessThan(2);
  // The keyboard goes on from the list instead of the top of the window.
  await expect(page.locator(".vx-content-table__head input")).toBeFocused();
});

for (const viewport of [{ width: 1333, height: 862 }, { width: 1050, height: 720 }]) test(`the message about it leaves the next selection's actions free at ${viewport.width}`, async ({ page }) => {
  await page.setViewportSize(viewport);
  await openPacks(page, { effects: "full" });
  await deleteOne(page, "aurora-02");
  const toast = page.locator(".vx-toast");
  await expect(toast).toBeVisible();
  await row(page, "aurora-04").locator("input").check();
  const tray = page.locator(".vx-fluid-tray");
  await expect(tray).toBeVisible();
  await expect.poll(async () => {
    const [message, actions] = [(await toast.boundingBox())!, (await tray.boundingBox())!];
    return message.y + message.height <= actions.y || message.x >= actions.x + actions.width;
  }).toBe(true);
});

test("the pieces of rows half under the tabs stay below them", async ({ page }) => {
  await page.setViewportSize({ width: 1180, height: 640 });
  await openPacks(page, { effects: "full" });
  await page.locator(".vx-content-table__head input").check();
  await page.locator(".vx-detail-drawer__scroll").evaluate((scroller) => {
    const middle = document.querySelectorAll(".vx-resource-file-row")[2].getBoundingClientRect();
    scroller.scrollBy({ top: middle.top + middle.height / 2 - document.querySelector(".vx-instance-tabstrip")!.getBoundingClientRect().bottom, behavior: "instant" });
  });
  await page.locator(".vx-fluid-tray").getByRole("button", { name: "Delete" }).click();
  await confirmDelete(page, true);
  await expect(page.locator(".vx-crumble")).toHaveCount(1);
  await page.clock.resume();
  await expect(rows(page)).toHaveCount(0);
  await expect(page.locator(".vx-crumble")).toHaveCount(0);
  const { highest, limit } = await effect(page);
  expect(Number.isFinite(highest)).toBe(true);
  expect(highest).toBeGreaterThanOrEqual(Math.floor(limit));
});

for (const [name, effects, reducedMotion] of [["Lite", "lite", "no-preference"], ["reduced motion", "full", "reduce"]] as const) {
  test(`${name} removes a deleted row without the effect`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion });
    await openPacks(page, { effects });
    await deleteOne(page, "aurora-02");
    await expect(rows(page)).toHaveCount(PACKS.length - 1);
    expect((await effect(page)).canvases).toBe(0);
  });
}
