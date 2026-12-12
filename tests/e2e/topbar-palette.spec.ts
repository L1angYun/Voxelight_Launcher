import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

async function enableLumenInFixture(page: Page) {
  await page.addInitScript(() => {
    type Api = { invoke(name: string, args?: unknown): Promise<unknown> };
    const host = window as unknown as { __TAURI_INTERNALS__?: Api };
    const wrap = (api: Api) => {
      const invoke = api.invoke;
      api.invoke = async (name, args) => {
        const data = await invoke(name, args);
        if (name === "bootstrap") {
          const config = (data as { config: Record<string, unknown> }).config;
          config.assistantModel = "gpt-4o-mini";
          config.assistantBaseUrl = "http://127.0.0.1:11434/v1";
        }
        if (name === "get_assistant_status") {
          return {
            ...(data as Record<string, unknown>),
            apiKeyConfigured: true,
            apiKeyEndpoint: "http://127.0.0.1:11434",
            model: "gpt-4o-mini",
            baseUrl: "http://127.0.0.1:11434/v1",
            effectiveBaseUrl: "http://127.0.0.1:11434/v1",
            loopbackEndpoint: true,
            ready: true,
          };
        }
        return data;
      };
    };
    let api = host.__TAURI_INTERNALS__;
    Object.defineProperty(host, "__TAURI_INTERNALS__", {
      configurable: true,
      enumerable: true,
      get: () => api,
      set(value: Api) { api = value; wrap(value); },
    });
    if (api) wrap(api);
  });
}

async function openPaletteFromSearch(page: Page) {
  const opener = page.locator(".vx-topbar__search");
  await opener.click();
  const dialog = page.locator("dialog.vx-command-palette[open]");
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveCSS("transform", "none");
  return { opener, dialog, input: dialog.locator(".vx-command-palette__input") };
}

for (const [width, height, maxHeight] of [[1440, 930, 480], [1050, 720, 440]] as const) {
  test(`palette is top anchored with stable input top and 36px rows at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await installLauncherFixture(page, { language: "en-US" });
    await page.goto("/");
    const { opener, dialog, input } = await openPaletteFromSearch(page);

    const box = (await dialog.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(105);
    expect(box.y).toBeLessThanOrEqual(107);
    expect(box.width).toBeGreaterThanOrEqual(559);
    expect(box.width).toBeLessThanOrEqual(561);
    expect(box.height).toBeLessThanOrEqual(maxHeight + 1);

    const initialTop = (await input.boundingBox())!.y;
    await expect(dialog.locator(".vx-command-palette__group"))
      .toHaveText(["Navigation", "Instances", "Actions", "Layers"]);
    const navigationGroup = dialog.locator(".vx-command-palette__list > li[role='group']").first();
    await expect(navigationGroup).toContainText("Go to Settings");
    await expect(navigationGroup.locator(".vx-command-palette__item").filter({ hasText: "Go to Settings" }).locator(".vx-kbd").last())
      .toHaveText("5");
    // The first Instances row closes on the list boundary instead of being sliced
    // in half by the scrollport.
    const listBox = await dialog.locator(".vx-command-palette__list").boundingBox();
    const firstInstanceRow = await dialog.locator(".vx-command-palette__list > li[role='group']").nth(1)
      .locator(".vx-command-palette__item").first().boundingBox();
    expect(firstInstanceRow!.y + firstInstanceRow!.height).toBeLessThanOrEqual(listBox!.y + listBox!.height + 1);
    expect((await dialog.locator(".vx-command-palette__item").first().boundingBox())!.height)
      .toBeGreaterThanOrEqual(35);
    expect((await dialog.locator(".vx-command-palette__item").first().boundingBox())!.height)
      .toBeLessThanOrEqual(37);
    expect(await dialog.locator("kbd.vx-kbd").count()).toBeGreaterThan(0);
    expect(await dialog.locator('.vx-command-palette__item[aria-selected="true"]').count()).toBe(1);
    await expect(dialog.locator(".vx-command-palette__footer")).toBeVisible();
    await expect(dialog).not.toContainText("Ctrl+P");

    await input.fill("Library");
    await expect(dialog.locator('[role="group"]')).toHaveCount(0);
    await expect(dialog.locator(".vx-command-palette__meta").first()).toBeVisible();
    const filteredTop = (await input.boundingBox())!.y;
    expect(Math.abs(filteredTop - initialTop)).toBeLessThanOrEqual(1);

    await input.fill("zzzzz");
    await expect(dialog.locator(".vx-command-palette__empty")).toBeVisible();
    await expect(dialog.locator(".vx-command-palette__empty svg")).toBeVisible();
    await expect(dialog.locator(".vx-command-palette__empty")).toContainText("No results for “zzzzz”");
    const emptyTop = (await input.boundingBox())!.y;
    expect(Math.abs(emptyTop - initialTop)).toBeLessThanOrEqual(1);

    await page.keyboard.press("Escape");
    await expect(dialog).not.toBeVisible();
    await expect(opener).toBeFocused();
  });
}

test("Ask Lumen is first for a free-text query and sends that query", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US" });
  await enableLumenInFixture(page);
  await page.goto("/");
  await page.keyboard.press("Control+k");
  const palette = page.locator("dialog.vx-command-palette[open]");
  await expect(palette).toBeVisible();
  const input = palette.locator(".vx-command-palette__input");
  const query = "Why did my game crash";
  await input.fill(query);

  const ask = palette.locator(".vx-command-palette__item--ask");
  await expect(ask).toBeVisible();
  await expect(ask).toContainText(`Ask Lumen: “${query}”`);
  await expect(palette.locator(".vx-command-palette__item").first()).toHaveAttribute("aria-selected", "true");

  await page.keyboard.press("Enter");
  await expect(palette).not.toBeVisible();
  const lumen = page.getByRole("dialog", { name: "Lumen" });
  await expect(lumen).toBeVisible();
  await expect(lumen.getByText(query, { exact: true })).toBeVisible();
});

test("outside pointer closes the palette and Shortcut Help instead of waiting for Escape", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "en-US" });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");

  const palette = page.locator("dialog.vx-command-palette[open]");
  await page.keyboard.press("Control+k");
  await expect(palette).toBeVisible();
  await page.mouse.click(720, 24);
  await expect(palette).not.toBeVisible();

  const help = page.locator("dialog.vx-shortcuts-dialog[open]");
  await page.keyboard.press("F1");
  await expect(help).toBeVisible();
  await page.mouse.click(720, 24);
  await expect(help).not.toBeVisible();
});

test("Shortcut Help is 720 wide, focuses its heading and lists the new groups", async ({ page }) => {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US" });
  await page.goto("/");
  // The shortcuts belong to the mounted shell, and the cold world intro owns
  // the first frames. Settle both before the first key press.
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.keyboard.press("F1");
  const help = page.locator("dialog.vx-shortcuts-dialog[open]");
  await expect(help).toBeVisible();
  await expect(help).toHaveCSS("transform", "none");
  const box = (await help.boundingBox())!;
  expect(box.width).toBeGreaterThanOrEqual(719);
  expect(box.width).toBeLessThanOrEqual(721);
  await expect(help.locator("h2")).toBeFocused();
  await expect(help.locator("h3")).toHaveCount(3);
  await expect(help.getByRole("heading", { name: "Navigation", exact: true })).toBeVisible();
  await expect(help.getByRole("heading", { name: "Layers", exact: true })).toBeVisible();
  await expect(help.getByRole("heading", { name: "General", exact: true })).toBeVisible();
  await expect(help.getByText("Open command palette", { exact: true })).toBeVisible();
  await expect(help.getByText("Show the task layer", { exact: true })).toBeVisible();
  await expect(help).not.toContainText("Ctrl+P");
  await expect(help.locator(".vx-dialog__footer")).toHaveCSS("border-top-width", "1px");
  await page.keyboard.press("Escape");
  await expect(help).not.toBeVisible();
});
