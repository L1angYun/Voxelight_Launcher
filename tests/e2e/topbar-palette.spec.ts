import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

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
  await installLauncherFixture(page, {
    language: "en-US", assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" },
  });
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
  // The palette auto-sends through the same isolated read-only turn as a crash wake.
  await expect(lumen.getByText("已检查最近一次启动记录。")).toBeVisible();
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
  await expect(help.getByText("Show download queue", { exact: true })).toBeVisible();
  await expect(help).not.toContainText("Ctrl+P");
  await expect(help.locator(".vx-dialog__footer")).toHaveCSS("border-top-width", "1px");
  await page.keyboard.press("Escape");
  await expect(help).not.toBeVisible();
});

test("Aurora keeps shortcut help and the palette in one column through Escape", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { language: "zh-CN", effects: "full" });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  for (const [key, selector] of [["F1", ".vx-shortcuts-dialog"], ["Control+k", ".vx-command-palette"]]) {
    await page.keyboard.press(key);
    const dialog = page.locator("dialog" + selector);
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveCSS("transform", "none");
    // Inspect the first closing frame. A hidden-dialog assertion misses the reflow.
    await dialog.evaluate(el => {
      const observer = new MutationObserver(() => {
        if (el.hasAttribute("open")) return;
        observer.disconnect();
        el.dataset.exitDirection = getComputedStyle(el).flexDirection;
      });
      observer.observe(el, { attributes: true, attributeFilter: ["open"] });
    });
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveAttribute("data-exit-direction", "column");
    await expect(dialog).toBeHidden();
  }
});

async function openShortcutSonar(page: Page, effects: "full" | "lite" = "full") {
  await page.setViewportSize({ width: 1050, height: 720 });
  await installLauncherFixture(page, { language: "en-US", effects });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  // Keep even a short pulse inspectable on slow renderers. The sheet opens normally.
  const pause = await page.addStyleTag({ content: `
    .vx-shortcut-help__sonar::before, .vx-shortcut-help__keycap { animation-play-state: paused !important; }
  ` });
  await page.keyboard.press("F1");
  const help = page.locator("dialog.vx-shortcuts-dialog[open]");
  await expect(help.locator("h2")).toBeFocused();
  await expect(help).toHaveCSS("transform", "none");
  return { help, pause };
}

test("Aurora sends one light wave from the focused title to the visible keys in distance order", async ({ page }) => {
  const { help, pause } = await openShortcutSonar(page);
  const wave = help.locator(".vx-shortcut-help__sonar");
  await expect(wave).toHaveAttribute("aria-hidden", "true");
  await expect(wave).toHaveCSS("pointer-events", "none");
  const snapshot = await help.evaluate(dialog => {
    const title = document.createRange();
    title.selectNodeContents(dialog.querySelector("h2")!);
    const text = title.getBoundingClientRect();
    const x = text.left + text.width / 2, y = text.top + text.height / 2;
    const layer = dialog.querySelector(".vx-shortcut-help__sonar")!;
    const box = layer.getBoundingClientRect();
    const crest = getComputedStyle(layer, "::before");
    const viewport = dialog.querySelector(".vx-dialog__body")!.getBoundingClientRect();
    const keys = [...dialog.querySelectorAll("kbd")].map(cap => {
      const rect = cap.getBoundingClientRect();
      const cx = rect.left + rect.width / 2, cy = rect.top + rect.height / 2;
      const pulse = cap.getAnimations().find(a => (a as CSSAnimation).animationName === "vx-shortcut-sonar-key");
      return {
        visible: cy >= viewport.top && cy <= viewport.bottom,
        distance: Math.hypot(cx - x, cy - y),
        delay: pulse?.effect?.getTiming().delay ?? null,
      };
    });
    return {
      originError: Math.hypot(box.left + parseFloat(crest.left) - x, box.top + parseFloat(crest.top) - y),
      name: crest.animationName, iterations: crest.animationIterationCount, keys,
    };
  });
  expect(snapshot.name).toBe("vx-shortcut-sonar");
  expect(snapshot.iterations).toBe("1");
  expect(snapshot.originError).toBeLessThan(2);
  const clipped = snapshot.keys.filter(key => !key.visible);
  expect(clipped.length).toBeGreaterThan(0);
  expect(clipped.every(key => key.delay === null)).toBe(true);
  const visible = snapshot.keys.filter(key => key.visible).sort((a, b) => a.distance - b.distance);
  expect(visible.length).toBeGreaterThan(2);
  expect(visible.every(key => key.delay !== null)).toBe(true);
  expect(visible.at(-1)!.delay).toBeGreaterThan(visible[0].delay!);
  for (let i = 1; i < visible.length; i++) {
    expect(visible[i].delay).toBeGreaterThanOrEqual(visible[i - 1].delay!);
  }

  const sample = await help.locator("kbd").first().evaluate(cap => {
    const pulse = cap.getAnimations().find(a => (a as CSSAnimation).animationName === "vx-shortcut-sonar-key")!;
    const timing = pulse.effect!.getTiming();
    const style = getComputedStyle(cap);
    const ink = style.color, edge = style.borderColor;
    pulse.currentTime = timing.delay! + Number(timing.duration) / 4;
    return { lit: style.borderColor !== edge, sameInk: style.color === ink, opacity: style.opacity };
  });
  expect(sample).toEqual({ lit: true, sameInk: true, opacity: "1" });
  await pause.evaluate(style => (style as HTMLStyleElement).remove());
  await expect(help).not.toHaveAttribute("data-shortcut-sonar", "");
  await expect(help.locator("h2")).toBeFocused();
  await expect(help.locator("kbd").first()).toHaveCSS("animation-name", "none");
});

test("Aurora stops on Tab, scrolling or Escape and only replays on a new opening", async ({ page }) => {
  const { help } = await openShortcutSonar(page);
  await expect(help).toHaveAttribute("data-shortcut-sonar", "");
  await page.keyboard.press("Tab");
  await expect(help.locator("[data-dialog-close]")).toBeFocused();
  await expect(help).not.toHaveAttribute("data-shortcut-sonar", "");
  await help.locator("h2").focus();
  await expect(help).not.toHaveAttribute("data-shortcut-sonar", "");

  await page.keyboard.press("Escape");
  await expect(help).not.toBeVisible();
  await page.keyboard.press("F1");
  await expect(help).toHaveAttribute("data-shortcut-sonar", "");
  await help.locator(".vx-dialog__body").evaluate(body => { body.scrollTop = body.scrollHeight; });
  await expect(help).not.toHaveAttribute("data-shortcut-sonar", "");
  await page.keyboard.press("Escape");
  await expect(help).not.toBeVisible();
  await page.keyboard.press("F1");
  await expect(help).toHaveAttribute("data-shortcut-sonar", "");
  await page.keyboard.press("Escape");
  await expect(help).not.toBeVisible();
});

test("Aurora cancels an active wave when motion is reduced and stays still when restored", async ({ page }) => {
  const { help } = await openShortcutSonar(page);
  await expect(help).toHaveAttribute("data-shortcut-sonar", "");
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(help).not.toHaveAttribute("data-shortcut-sonar", "");
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await expect(page.locator("html")).toHaveAttribute("data-motion-tier", "full");
  await expect(help.locator("kbd").first()).toHaveCSS("animation-name", "none");
  await expect(help.locator("h2")).toBeFocused();
});

for (const mode of ["lite", "reduced", "high contrast", "forced colors"] as const) {
  test(`Aurora keeps shortcut help static in ${mode} mode`, async ({ page }) => {
    if (mode === "reduced") await page.emulateMedia({ reducedMotion: "reduce" });
    if (mode === "high contrast") await page.emulateMedia({ contrast: "more" });
    if (mode === "forced colors") await page.emulateMedia({ forcedColors: "active" });
    const { help } = await openShortcutSonar(page, mode === "lite" ? "lite" : "full");
    await expect(help.locator(".vx-shortcut-help__sonar")).toBeHidden();
    await expect(help.locator("kbd").first()).toBeVisible();
    await expect(help.locator("kbd").first()).toHaveCSS("animation-name", "none");
    await page.keyboard.press("Escape");
    await expect(help).not.toBeVisible();
  });
}
