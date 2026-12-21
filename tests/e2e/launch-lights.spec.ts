import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

async function openHome(page: Page, options: Parameters<typeof installLauncherFixture>[1] = {}) {
  await installLauncherFixture(page, {
    firstInstanceName: "Aurora", effects: "full", worldMaterial: "lattice", launchProgress: [1],
    manualLaunchCompletion: true, ...options,
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await expect(page.locator("[data-launch-primary]")).toBeEnabled();
  await page.addStyleTag({ content: ".vx-launch-lights { animation-play-state: paused !important; }" });
}

const finishLaunch = (page: Page) => page.evaluate(() =>
  (window as unknown as { __completeFixtureLaunch(): void }).__completeFixtureLaunch());
const exitGame = (page: Page, code: number) => page.evaluate(value =>
  (window as unknown as { __appearanceFixtures: { exitGame(code: number): void } }).__appearanceFixtures.exitGame(value), code);

test("Aurora keeps the feet planted through the gate, handoff and clean return", async ({ page }) => {
  await openHome(page);
  const art = page.locator(".vx-launch-lights");
  await expect(art).toHaveCount(0);
  await page.locator("[data-launch-primary]").click();
  await expect(art).toHaveAttribute("data-moment", "gate");
  await expect(art).toHaveCSS("pointer-events", "none");
  await expect(art.locator("defs [data-gate-material]")).toHaveAttribute("data-gate-material", "lattice");
  await expect(art.locator("defs [data-gate-material] path[stroke-dasharray]")).toHaveCount(1);
  await expect(art).toHaveAttribute("aria-hidden", "true");
  // Launch moves the camera. Compare all three projections in the same frame,
  // including when the island moves between button press and gate assembly.
  const projectionError = () => art.evaluate(node => {
    const world = document.querySelector<HTMLElement>(".vx-global-scene")!.dataset;
    const x = Number(world.worldIslandTopX), y = Number(world.worldIslandTopY);
    const gate = node.getBoundingClientRect();
    const feet = document.querySelector("[data-world-anchor]")!.getBoundingClientRect();
    return Math.max(
      Math.abs(gate.left + gate.width / 2 - x), Math.abs(gate.bottom - y),
      Math.abs(feet.left + feet.width / 2 - x), Math.abs(feet.bottom - y),
    );
  });
  await expect.poll(projectionError).toBeLessThan(1);
  await finishLaunch(page);
  await expect(art).toHaveAttribute("data-moment", "handoff");
  await art.evaluate(node => node.getAnimations().forEach(animation => animation.finish()));
  await expect(art).toHaveCount(0);
  await exitGame(page, 0);
  await expect(art).toHaveAttribute("data-moment", "return");
  await expect(art.locator(".vx-camp__fire [data-ember]")).toHaveCount(3);
  await expect.poll(projectionError).toBeLessThan(1);
  await art.evaluate(node => node.getAnimations().forEach(animation => animation.finish()));
  await expect(art).toHaveCount(0);
  await page.keyboard.press("F1");
  await expect(page.locator("dialog.vx-shortcuts-dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("dialog.vx-shortcuts-dialog")).not.toBeVisible();
  await expect(art).toHaveCount(0);
});

test("Aurora carries the accent from the last step to the foot of the solid gate", async ({ page }) => {
  await openHome(page, { worldMaterial: "solid", launchProgress: [.3] });
  await page.locator("[data-launch-primary]").click();
  const last = page.locator('[data-launch-step="starting"]');
  await expect(last).toBeVisible();
  await page.evaluate(() => (window as unknown as {
    __fixtureLaunchStep(stage: string, failed: boolean): void;
  }).__fixtureLaunchStep("complete", false));
  const gate = page.locator(".vx-launch-lights");
  await expect(gate.locator("defs [data-gate-material]")).toHaveAttribute("data-gate-material", "solid");
  await expect(last).toHaveAttribute("aria-current", "step");
  const path = gate.locator(".vx-gate__flight[d]");
  await expect(path).toHaveCount(1);
  const route = await path.evaluate(el => {
    const curve = el as SVGPathElement;
    const start = curve.getPointAtLength(0);
    const end = curve.getPointAtLength(curve.getTotalLength());
    const sample = document.createElement("span");
    sample.style.color = "var(--accent-ink)";
    document.body.append(sample);
    const accent = getComputedStyle(sample).color;
    sample.remove();
    return { start: start.x, end: [end.x, end.y], stroke: getComputedStyle(curve).stroke, accent };
  });
  expect(route.start).toBeLessThan(0);
  expect(route.end[0]).toBeCloseTo(94, 0);
  expect(route.end[1]).toBeCloseTo(413, 0);
  expect(route.stroke).toBe(route.accent);
  await finishLaunch(page);
  await expect(gate).toHaveAttribute("data-moment", "handoff");
  await expect(path).toHaveCount(1);
});

test("Aurora closes the gate on cancellation without a successful handoff", async ({ page }) => {
  await openHome(page);
  const art = page.locator(".vx-launch-lights");
  await page.locator("[data-launch-primary]").click();
  await expect(art).toHaveAttribute("data-moment", "gate");
  await page.locator('[data-launch-action="preparing"]').click();
  await expect(art).toHaveAttribute("data-moment", "cancel");
  await expect(page.locator("[data-launch-primary]")).toBeEnabled();
});

test("Aurora hands off a fast launch without a final progress event and stays quiet after Stop", async ({ page }) => {
  await openHome(page, { launchProgress: [.4] });
  const art = page.locator(".vx-launch-lights");
  await page.locator("[data-launch-primary]").click();
  await expect(page.locator('[data-launch-action="preparing"]')).toBeVisible();
  await expect(art).toHaveCount(0);
  await finishLaunch(page);
  await expect(art).toHaveAttribute("data-moment", "handoff");
  await page.locator('[data-launch-action="running"]').click();
  await expect(page.locator("[data-launch-primary]")).toBeEnabled();
  await expect(art).toHaveCount(0);
});

test("Aurora skips the campfire on a crash", async ({ page }) => {
  await openHome(page);
  await page.locator("[data-launch-primary]").click();
  const art = page.locator(".vx-launch-lights");
  await expect(art).toHaveAttribute("data-moment", "gate");
  await finishLaunch(page);
  await expect(art).toHaveAttribute("data-moment", "handoff");
  await exitGame(page, 1);
  await expect(page.locator("[data-launch-primary]")).toBeEnabled();
  await expect(art).toHaveCount(0);
});

for (const mode of ["lite", "reduced", "wallpaper"] as const) {
  test(`Aurora leaves the stage quiet in ${mode} mode`, async ({ page }) => {
    if (mode === "reduced") await page.emulateMedia({ reducedMotion: "reduce" });
    await openHome(page, mode === "lite" ? { effects: "lite" }
      : mode === "wallpaper" ? { customBackground: "aurora.png", backgroundWorld: false } : {});
    await page.locator("[data-launch-primary]").click();
    await expect(page.locator('[data-launch-action="preparing"]')).toBeVisible();
    await expect(page.locator(".vx-launch-lights")).toHaveCount(0);
    await finishLaunch(page);
    await expect(page.locator('[data-launch-action="running"]')).toBeVisible();
    await expect(page.locator(".vx-launch-lights")).toHaveCount(0);
    await exitGame(page, 0);
    await expect(page.locator("[data-launch-primary]")).toBeEnabled();
    await expect(page.locator(".vx-launch-lights")).toHaveCount(0);
  });
}
