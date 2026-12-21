import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

async function scenic(page: Page, hour: number) {
  await page.clock.setFixedTime(new Date(2026, 11, 20, hour, 15));
  await page.addInitScript(() => localStorage.setItem("vx:ambient-daylight", "1"));
  await installLauncherFixture(page, {
    language: "en-US", firstInstanceName: "Aurora", effects: "full", worldMaterial: "lattice",
  });
  await page.goto("/");
  await page.locator("[data-launch-primary]").focus();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await expect(page.locator(".vx-night-aurora")).toHaveCount(0);
  await page.keyboard.press("Control+p");
  await page.locator(".vx-command-palette").getByRole("combobox").fill("Scenic view");
  await page.keyboard.press("Enter");
  await expect(page.locator(".vx-scenic-overlay__exit")).toBeFocused();
  await expect(page.locator(".vx-command-palette")).toBeHidden();
}

test("Aurora stays behind the scenic world and leaves with Escape", async ({ page }) => {
  await scenic(page, 22);
  const lights = page.locator(".vx-night-aurora");
  await expect(lights).toHaveAttribute("aria-hidden", "true");
  await expect(lights).toHaveCSS("pointer-events", "none");
  const veil = await lights.locator("linearGradient").first().locator("stop").evaluateAll(stops =>
    stops.map(stop => stop.getAttribute("stop-color")));
  expect(veil).toContain("var(--accent-ink)");
  expect(veil).not.toContain("var(--success)");
  await expect(page.locator(".vx-night-aurora + .vx-global-scene")).toHaveCount(1);
  await page.keyboard.press("F1");
  await expect(lights).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(lights).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(lights).toHaveCount(0);
  await expect(page.locator(".vx-scenic-overlay")).toHaveCount(0);
});

test("Aurora respects the local daytime and the daylight preference", async ({ page }) => {
  await scenic(page, 13);
  await expect(page.locator(".vx-night-aurora")).toHaveCount(0);
  await page.clock.setFixedTime(new Date(2026, 11, 20, 22, 15));
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.locator(".vx-night-aurora")).toHaveCount(1);
  await page.evaluate(() => {
    localStorage.removeItem("vx:ambient-daylight");
    window.dispatchEvent(new Event("storage"));
  });
  await expect(page.locator(".vx-night-aurora")).toHaveCount(0);
});

test("Aurora remains off in reduced motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await scenic(page, 22);
  await expect(page.locator(".vx-night-aurora")).toHaveCount(0);
});
