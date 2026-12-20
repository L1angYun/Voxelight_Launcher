import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type Box = { x: number; y: number; width: number; height: number };
const parts = [".vx-home__dock", ".vx-home__console-name", ".vx-home-hotbar__bar", ".vx-home__character-panel"] as const;

async function openHome(page: Page, width: number, height: number) {
  await page.setViewportSize({ width, height });
  await installLauncherFixture(page, { language: "zh-CN" });
  await page.goto("/");
  await expect(page.locator(".vx-home__dock")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(".vx-home-hotbar[data-visible='true']")).toBeVisible();
  // The world's intro holds the controls low for a moment before they rise.
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
}

async function rect(page: Page, selector: string): Promise<Box> {
  const box = await page.locator(selector).first().boundingBox();
  expect(box, selector).not.toBeNull();
  return box!;
}

/** The box once it has stopped moving (the hotbar and the dock arrive with a glide). */
async function settled(page: Page, selector: string): Promise<Box> {
  let last = "";
  await expect.poll(async () => {
    const box = JSON.stringify(await rect(page, selector));
    const still = box === last;
    last = box;
    return still;
  }, { intervals: [150], timeout: 10_000 }).toBe(true);
  return JSON.parse(last) as Box;
}

/** Each part's box relative to the composition (the Home layout), once the character stands on the island. */
async function composition(page: Page) {
  // A resize can lay out the new column while the previous island coordinates
  // are still present. Wait for the current seat before sampling stable boxes.
  await expect.poll(() => page.locator(".vx-home").evaluate(home => {
    const seat = home.querySelector("[data-island-seat]")!.getBoundingClientRect();
    const feet = home.querySelector(".vx-home__feet")!.getBoundingClientRect();
    if (!(home as HTMLElement).style.getPropertyValue("--home-feet-x")) return Infinity;
    return Math.max(Math.abs(feet.left + feet.width / 2 - (seat.left + seat.width / 2)), Math.abs(feet.bottom - seat.bottom));
  }), { timeout: 10_000 }).toBeLessThanOrEqual(3);
  const layout = await rect(page, ".vx-home__layout");
  const boxes = Object.fromEntries(await Promise.all(parts.map(async (part) => {
    const box = await settled(page, part);
    return [part, { x: box.x - layout.x, y: box.y - layout.y, width: box.width, height: box.height }] as const;
  }))) as Record<typeof parts[number], Box>;
  return { layout, boxes };
}

// A maximized window on a large screen shows the default window's composition,
// larger, as the world already grows with the window's height; it does not
// spread the controls into the corners or leave them small beside a large world.
test("a larger window shows the default composition, scaled", async ({ page }) => {
  await openHome(page, 1440, 930);
  const base = await composition(page);
  expect(base.layout.width).toBe(1280);

  await page.setViewportSize({ width: 2560, height: 1392 });
  // The room under the window bar (82px, which keeps its size) sets the scale.
  const scale = Math.min(2560 / 1440, (1392 - 82) / (930 - 82));
  await expect.poll(async () => Math.round((await rect(page, ".vx-home__layout")).width)).toBe(Math.round(1280 * scale));
  const large = await composition(page);
  // The composition is centred in the window, like the default one.
  expect(Math.abs(large.layout.x + large.layout.width / 2 - (base.layout.x + base.layout.width / 2) * 2560 / 1440)).toBeLessThanOrEqual(4);
  for (const part of parts) {
    const a = base.boxes[part];
    const b = large.boxes[part];
    for (const key of ["x", "y", "width", "height"] as const) {
      expect(Math.abs(b[key] - a[key] * scale), `${part} ${key}`).toBeLessThanOrEqual(part === ".vx-home__character-panel" ? 6 : 3);
    }
  }
});

test("Home keeps the selected instance across a restart without launching it", async ({ page }) => {
  await installLauncherFixture(page, { instances: [
    { id: "first", name: "Survival", loader: "vanilla" },
    { id: "aurora", name: "Aurora", loader: "fabric" },
  ] });
  await page.goto("/");
  const choice = page.locator('[data-home-hotbar] [data-instance-id="aurora"]');
  await expect(choice).toBeVisible();
  await expect(choice).not.toHaveAttribute("data-current", "true");
  await choice.click();
  await expect(choice).toHaveAttribute("data-current", "true");
  await page.reload();
  await expect(choice).toHaveAttribute("data-current", "true");
});

test("the default window and smaller ones keep their own sizes", async ({ page }) => {
  for (const [width, height] of [[1440, 930], [1333, 862], [1050, 720]] as const) {
    await openHome(page, width, height);
    const dock = await rect(page, ".vx-home__dock");
    expect(Math.round(dock.width), `${width}x${height}`).toBe(width < 1180 ? 336 : 376);
  }
});

test("the hotbar and the dock stand on one line", async ({ page }) => {
  for (const [width, height] of [[1440, 930], [2560, 1392], [1050, 720]] as const) {
    await openHome(page, width, height);
    const dock = await settled(page, ".vx-home__dock");
    const hotbar = await settled(page, ".vx-home-hotbar__bar");
    expect(Math.abs(hotbar.y + hotbar.height - (dock.y + dock.height)), `${width}x${height}`).toBeLessThanOrEqual(1);
  }
});

test("the hotbar tip stands over the hovered slot in a scaled window", async ({ page }) => {
  await openHome(page, 2560, 1392);
  const slot = page.locator(".vx-home-hotbar__slot:not(.vx-home-hotbar__slot--create)").first();
  await slot.hover();
  await expect(page.locator(".vx-home-hotbar__tip[data-open='true']")).toBeVisible();
  await page.waitForTimeout(400);
  const slotBox = await rect(page, ".vx-home-hotbar__slot:not(.vx-home-hotbar__slot--create)");
  const tipBox = await rect(page, ".vx-home-hotbar__tip");
  expect(Math.abs(tipBox.x + tipBox.width / 2 - (slotBox.x + slotBox.width / 2))).toBeLessThanOrEqual(2);
});

// A small screen at 125-200% display scale opens the launcher below its own
// minimum size (the window fits the free work area). The title, the launch
// panel and the hotbar still fit under the window bar, and the panel and the
// hotbar keep one line.
test("a window fitted to a small screen at high display scale keeps Home inside it", async ({ page }) => {
  for (const [width, height] of [[1077, 552], [936, 476], [887, 448], [853, 412], [776, 386]] as const) {
    await openHome(page, width, height);
    const layout = await rect(page, ".vx-home__layout");
    const title = await settled(page, ".vx-home__console-name");
    const dock = await settled(page, ".vx-home__dock");
    const hotbar = await settled(page, ".vx-home-hotbar__bar");
    const size = `${width}x${height}`;
    expect(title.y, `${size}: the title is under the window bar`).toBeGreaterThanOrEqual(layout.y);
    expect(dock.y + dock.height, `${size}: the panel runs off the window`).toBeLessThanOrEqual(height + .5);
    expect(hotbar.y + hotbar.height, `${size}: the hotbar runs off the window`).toBeLessThanOrEqual(height + .5);
    expect(Math.abs(hotbar.y + hotbar.height - (dock.y + dock.height)), `${size}: the hotbar and the panel part`).toBeLessThanOrEqual(1);
    await expect(page.locator(".vx-launch-console__launch").first(), size).toBeInViewport({ ratio: 1 });
  }
});
