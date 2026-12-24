// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { contrast } from "../../src/design/accent";
import { installLauncherFixture } from "./fixtures";
import { decodePng } from "./helpers/glass-pixel-probe.mjs";

test.use({ channel: "chromium", launchOptions: { args: ["--use-angle=d3d11"] }, deviceScaleFactor: 1 });

const hex = (rgb: ArrayLike<number>) => `#${[0, 1, 2].map(i => Math.round(rgb[i]).toString(16).padStart(2, "0")).join("")}`;

/** The contrast of a text, or of an empty field's placeholder, with the pixels behind it: the worst 5%. */
async function textContrast(page: Page, selector: string): Promise<number> {
  const target = page.locator(selector).first();
  await expect(target).toBeVisible();
  const { colour, clip } = await target.evaluate(element => {
    const style = getComputedStyle(element), box = element.getBoundingClientRect();
    const canvas = document.createElement("canvas"), paint = canvas.getContext("2d")!;
    canvas.width = canvas.height = 1;
    paint.fillStyle = element instanceof HTMLInputElement ? getComputedStyle(element, "::placeholder").color : style.color;
    paint.fillRect(0, 0, 1, 1);
    const range = document.createRange(); range.selectNodeContents(element);
    const { x, y, width, height } = element instanceof HTMLInputElement ? box : range.getBoundingClientRect();
    return { colour: [...paint.getImageData(0, 0, 1, 1).data], clip: { x, y, width, height } };
  });
  expect(colour[3], `${selector} is opaque`).toBe(255);
  const hidden = await page.addStyleTag({ content: "*, *::before, *::after, *::placeholder { color: transparent !important; -webkit-text-fill-color: transparent !important; transition: none !important; }" });
  const { pixels } = decodePng(await page.screenshot({ clip }));
  await hidden.evaluate(element => {
    (element as HTMLElement).remove();
    // Coloured controls would fade back in and hand the next reading a half-transparent colour.
    void document.body.offsetWidth;
    for (const animation of document.getAnimations()) if (animation instanceof CSSTransition) animation.finish();
  });
  const values: number[] = [];
  for (let at = 0; at < pixels.length; at += 4) values.push(contrast(hex(colour), hex(pixels.subarray(at, at + 3))));
  return values.sort((a, b) => a - b)[Math.floor(values.length * .05)];
}

// The solid terrain is the brightest world a dark page stands on, and the darkest one a light page does.
for (const [width, height] of [[1050, 720], [1920, 1080]]) {
  test(`${width}x${height}: small text on dark pages reads over the solid world`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await installLauncherFixture(page, { theme: "dark", effects: "full", worldMaterial: "solid", backgroundWorld: true, instanceCount: 4 });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    for (const [name, selectors] of [
      ["library", [".vx-library-page .vx-search-field__input", ".vx-library-folder__count", ".vx-library-rail .vx-section-heading__title", ".vx-library-content .vx-section-heading__count"]],
      ["discover", [".vx-discover-search-form .vx-search-field__input", ".vx-rail .vx-section-heading__title"]],
      ["multiplayer", [".vx-multiplayer-tabs > button:nth-of-type(2) .vx-selection__text", ".vx-multiplayer-tabs > button:nth-of-type(3) .vx-selection__text"]],
      ["settings", [".vx-settings-rail .vx-search-field__input"]],
    ] as const) {
      await page.locator(`nav button[data-page="${name}"]`).click();
      await expect(page.locator(selectors[0]).first()).toBeVisible();
      await page.waitForTimeout(1_200); // the page's entrance and the camera's move
      for (const selector of selectors) expect.soft(await textContrast(page, selector), `${name}: ${selector}`).toBeGreaterThanOrEqual(4.5);
    }
  });

  for (const worldScene of ["horizon", "massif"] as const) for (const noInstances of [false, true]) {
    test(`${width}x${height}: Home reads over the solid ${worldScene} in light ${noInstances ? "without" : "with"} an instance`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await installLauncherFixture(page, { theme: "light", effects: "full", worldScene, worldMaterial: "solid", noInstances });
      await page.goto("/");
      await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
      await page.waitForTimeout(1_200);
      expect(await textContrast(page, noInstances ? ".vx-home__empty > p" : ".vx-quick-play__trigger")).toBeGreaterThanOrEqual(4.5);
    });
  }
}
