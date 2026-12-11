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

/** Computed stroke colours of the newest arc and of an unlit track dot ring. */
const strokes = (page: Page) => page.evaluate(() => {
  const scope = document.querySelector(".vx-detail-workspace") ?? document;
  const arc = scope.querySelector<SVGCircleElement>('.vx-instance-rings__arc[data-newest="true"]')!;
  const track = scope.querySelector<SVGCircleElement>(".vx-instance-rings__track")!;
  return { arc: getComputedStyle(arc).stroke, track: getComputedStyle(track).stroke };
});

test("play rings: a played instance shows one captioned 32 px instrument under an unchanged playtime line", async ({ page }) => {
  await openDetail(page);
  const rings = page.locator(".vx-detail-workspace").getByRole("img", { name: "Played 13 h 0 min in the last 8 weeks", exact: true });
  await expect(rings).toBeVisible();
  await expect(rings).toHaveAttribute("title", "Played 13 h 0 min in the last 8 weeks\nEach ring is a week, the outermost is this week; a longer arc means more play.");
  await expect(rings.locator(".vx-instance-rings__track")).toHaveCount(8);
  await expect(rings.locator(".vx-instance-rings__arc")).toHaveCount(8);
  await expect(page.locator("canvas.vx-instance-rings, .vx-instance-rings canvas")).toHaveCount(0);

  const geometry = await page.evaluate(() => {
    const box = (element: Element) => element.getBoundingClientRect().toJSON() as DOMRect;
    const cells = [...document.querySelectorAll(".vx-facts > div")];
    const playtime = cells.find((cell) => cell.querySelector(".vx-instance-rings"))!;
    const lastPlayed = cells[cells.indexOf(playtime) - 1];
    const text = (cell: Element) => {
      const range = document.createRange();
      range.selectNodeContents(cell.querySelector("dd")!.firstChild!);
      return range.getBoundingClientRect().toJSON() as DOMRect;
    };
    return {
      ring: box(playtime.querySelector(".vx-instance-rings")!),
      playtime: box(playtime), lastPlayed: box(lastPlayed),
      playtimeText: text(playtime), lastPlayedText: text(lastPlayed),
      playtimeValue: playtime.querySelector("dd > span")!.textContent,
      caption: playtime.querySelector(".vx-overview__recent-text")?.textContent,
    };
  });
  expect(geometry.ring.width).toBe(32);
  expect(geometry.ring.height).toBe(32);
  // The total keeps its own line, level with its neighbour's value.
  expect(geometry.playtimeValue).toBe("13 h 0 min");
  expect(Math.abs(geometry.playtimeText.y - geometry.lastPlayedText.y)).toBeLessThan(0.5);
  // The chart is captioned: its span and the playtime in it.
  expect(geometry.caption).toBe("Last 8 weeks13 h 0 min");
  // The instrument sits under the total, from the same start, inside the cell.
  expect(geometry.ring.y).toBeGreaterThanOrEqual(geometry.playtimeText.y + geometry.playtimeText.height - 0.5);
  expect(Math.abs(geometry.ring.x - geometry.playtimeText.x)).toBeLessThan(1);
  expect(geometry.ring.x + geometry.ring.width).toBeLessThanOrEqual(geometry.playtime.x + geometry.playtime.width);

  const { arc, track } = await strokes(page);
  expect(arc).not.toBe(track);

  // An instance with no ledger stays silent.
  await page.locator('.vx-floating-nav [data-page="library"]').click();
  await page.locator('.vx-instance-card[data-instance-id="fixture-world-002"] .vx-instance-card__select').click();
  await expect(page.locator(".vx-detail-workspace")).toHaveCSS("opacity", "1");
  // FX-14: the instance opens in a drawer with its own h1 over the receding Library h1.
  await expect(page.locator(".vx-detail-drawer").getByRole("heading", { level: 1 })).toContainText("002");
  await expect(page.locator(".vx-detail-workspace .vx-instance-rings")).toHaveCount(0);
});

test("play rings: the current week draws once and a window refocus never replays it", async ({ page }) => {
  await openDetail(page);
  const rings = page.locator(".vx-detail-workspace .vx-instance-rings");
  await expect(rings).toBeVisible();
  // The single draw ends and React drops its flag.
  await expect(rings).not.toHaveAttribute("data-drawing", /.*/);
  const running = () => page.evaluate(() =>
    (document.querySelector(".vx-detail-workspace") ?? document)
      .querySelector<SVGCircleElement>('.vx-instance-rings__arc[data-newest="true"]')!.getAnimations().length);
  expect(await running()).toBe(0);

  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(page.locator(".vx-app-body")).toHaveAttribute("data-quiet-mode", "unfocused");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.locator(".vx-app-body")).not.toHaveAttribute("data-quiet-mode", /.*/);
  expect(await running()).toBe(0);
  await page.waitForTimeout(30);
  expect(await running()).toBe(0);
  await expect(rings).not.toHaveAttribute("data-drawing", /.*/);
});

for (const mode of ["high contrast", "forced colours"] as const) {
  test(`play rings: ${mode} keeps data and scale in different inks`, async ({ page }) => {
    await page.emulateMedia(mode === "high contrast" ? { contrast: "more" } : { forcedColors: "active" });
    await openDetail(page);
    await expect(page.locator("html")).toHaveAttribute("data-high-contrast", "true");
    await expect(page.locator(".vx-detail-workspace .vx-instance-rings")).toBeVisible();
    await expect(page.locator(".vx-detail-workspace .vx-instance-rings")).not.toHaveAttribute("data-drawing", /.*/);
    const { arc, track } = await strokes(page);
    expect(arc).not.toBe(track);
    if (mode === "forced colours") {
      const system = await page.evaluate(() => {
        const probe = document.createElement("span");
        document.body.append(probe);
        probe.style.color = "CanvasText";
        const canvasText = getComputedStyle(probe).color;
        probe.style.color = "GrayText";
        const grayText = getComputedStyle(probe).color;
        probe.remove();
        return { canvasText, grayText };
      });
      expect(arc).toBe(system.canvasText);
      expect(track).toBe(system.grayText);
    }
  });
}
