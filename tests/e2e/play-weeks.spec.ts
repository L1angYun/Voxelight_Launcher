import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

async function openDetail(page: Page, id = "fixture-world") {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { instanceCount: 2, language: "en-US", playHistory: true });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await expect(page.locator('[data-page-stage="library"]')).toHaveCSS("opacity", "1");
  await page.locator(`.vx-instance-card[data-instance-id="${id}"] .vx-instance-card__select`).click();
  await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
}

/** Computed colours of a played week's fill and of the column behind it. */
const inks = (page: Page) => page.evaluate(() => {
  const chart = document.querySelector(".vx-detail-workspace .vx-play-weeks")!;
  return {
    fill: getComputedStyle(chart.querySelector(".vx-play-weeks__fill")!).backgroundColor,
    column: getComputedStyle(chart.querySelector(".vx-play-weeks__week")!).backgroundColor,
  };
});

test("play weeks: a played instance shows one captioned chart beside its total", async ({ page }) => {
  await openDetail(page);
  // The total stands beside it as text, so a reader hears the eight weeks instead.
  const chart = page.locator(".vx-detail-workspace").getByRole("img", { name: /^By week, oldest first: (?:[^,]+, ){7}[^,]+$/ });
  await expect(chart).toBeVisible();
  await expect(chart).toHaveAttribute("title", "Played 13\u00a0h 0\u00a0min in the last 8 weeks\nEach column is seven days, the last one ends today; a taller column means more play.");
  await expect(chart.locator(".vx-play-weeks__week")).toHaveCount(8);
  await expect(chart.locator(".vx-play-weeks__fill")).toHaveCount(8);
  await expect(page.locator(".vx-play-weeks canvas, .vx-play-weeks svg")).toHaveCount(0);
  await expect(chart).not.toHaveAttribute("data-rising", /.*/);

  const geometry = await page.evaluate(() => {
    const box = (element: Element) => { const { left, right, top, bottom, width, height } = element.getBoundingClientRect(); return { left, right, top, bottom, width, height }; };
    const cells = [...document.querySelectorAll(".vx-facts > div")];
    const recent = cells.find((cell) => cell.querySelector(".vx-play-weeks"))!;
    const columns = [...recent.querySelectorAll(".vx-play-weeks__week")];
    return {
      chart: box(recent.querySelector(".vx-play-weeks")!), recent: box(recent), playtime: box(cells[cells.indexOf(recent) - 1]),
      caption: recent.querySelector("dt")!.textContent, total: recent.querySelector("dd")!.textContent, totalBox: box(recent.querySelector("dd")!),
      columns: columns.map(box), fills: columns.map((column) => box(column.querySelector(".vx-play-weeks__fill")!)),
    };
  });
  // The chart is captioned: its span and the playtime in it.
  expect(geometry.caption).toBe("Last 8 weeks");
  expect(geometry.total).toBe("13\u00a0h 0\u00a0min");
  // It stands in the second column, under Playtime and beside its own total.
  expect(Math.abs(geometry.chart.left - geometry.playtime.left)).toBeLessThan(1);
  expect(geometry.chart.left).toBeGreaterThanOrEqual(geometry.totalBox.right);
  expect(geometry.chart.right).toBeLessThanOrEqual(geometry.recent.right + 0.5);
  expect(geometry.chart.top).toBeGreaterThanOrEqual(geometry.playtime.bottom);
  // Every week has an equal column; the fills stand on the base and never leave it.
  for (const [week, column] of geometry.columns.entries()) {
    const fill = geometry.fills[week];
    expect(Math.abs(column.width - geometry.columns[0].width)).toBeLessThan(0.1);
    expect(column.height).toBe(geometry.chart.height);
    expect(Math.abs(fill.bottom - column.bottom)).toBeLessThan(0.1);
    expect(fill.height).toBeGreaterThanOrEqual(column.height * 0.1 - 0.1);
    expect(fill.height).toBeLessThanOrEqual(column.height + 0.1);
  }
  // This week is the busiest one in the fixture.
  expect(Math.abs(geometry.fills[7].height - geometry.chart.height)).toBeLessThan(0.1);

  const { fill, column } = await inks(page);
  expect(fill).not.toBe(column);

  // An instance with no ledger stays silent.
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await page.locator('.vx-instance-card[data-instance-id="fixture-world-002"] .vx-instance-card__select').click();
  await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
  // FX-14: the instance opens in a drawer with its own h1 over the receding Library h1.
  await expect(page.locator(".vx-detail-drawer").getByRole("heading", { level: 1 })).toContainText("002");
  await expect(page.locator(".vx-detail-workspace .vx-play-weeks")).toHaveCount(0);
});

test("play weeks: a card shows the chart as wide as its glyph", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 930 });
  await installLauncherFixture(page, { instanceCount: 2, language: "en-US", playHistory: true });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  const card = page.locator('.vx-instance-card[data-instance-id="fixture-world"]');
  await expect(card.locator(".vx-play-weeks")).toBeVisible();
  // Measured at one moment: the page can still be gliding in.
  const [chart, glyph, date] = await card.evaluate((element) => [".vx-play-weeks", ".vx-instance-card__identity", ".vx-instance-card__date"]
    .map((part) => element.querySelector(part)!.getBoundingClientRect().toJSON() as DOMRect));
  expect(Math.abs(chart.x - glyph.x)).toBeLessThan(1);
  expect(Math.abs(chart.width - glyph.width)).toBeLessThan(1);
  // Level with the date beside it.
  expect(Math.abs(chart.y + chart.height / 2 - (date.y + date.height / 2))).toBeLessThan(1.5);
});

test("play weeks: the columns rise once and a window refocus never replays it", async ({ page }) => {
  await openDetail(page);
  const chart = page.locator(".vx-detail-workspace .vx-play-weeks");
  await expect(chart).toBeVisible();
  // The single rise ends and React drops its flag.
  await expect(chart).not.toHaveAttribute("data-rising", /.*/);
  const running = () => chart.evaluate((element) => element.getAnimations({ subtree: true }).length);
  expect(await running()).toBe(0);

  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(page.locator(".vx-app-body")).toHaveAttribute("data-quiet-mode", "unfocused");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.locator(".vx-app-body")).not.toHaveAttribute("data-quiet-mode", /.*/);
  expect(await running()).toBe(0);
  await page.waitForTimeout(30);
  expect(await running()).toBe(0);
  await expect(chart).not.toHaveAttribute("data-rising", /.*/);
});

for (const mode of ["high contrast", "forced colours"] as const) {
  test(`play weeks: ${mode} keeps data and scale in different inks`, async ({ page }) => {
    await page.emulateMedia(mode === "high contrast" ? { contrast: "more" } : { forcedColors: "active" });
    await openDetail(page);
    await expect(page.locator("html")).toHaveAttribute("data-high-contrast", "true");
    await expect(page.locator(".vx-detail-workspace .vx-play-weeks")).toBeVisible();
    await expect(page.locator(".vx-detail-workspace .vx-play-weeks")).not.toHaveAttribute("data-rising", /.*/);
    const { fill, column } = await inks(page);
    expect(fill).not.toBe(column);
    if (mode === "forced colours") {
      const system = await page.evaluate(() => {
        const probe = document.createElement("span");
        document.body.append(probe);
        probe.style.color = "CanvasText";
        const canvasText = getComputedStyle(probe).color;
        probe.style.color = "Canvas";
        const canvas = getComputedStyle(probe).color;
        probe.remove();
        return { canvasText, canvas };
      });
      expect(fill).toBe(system.canvasText);
      expect(column).toBe(system.canvas);
    }
  });
}
