import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

function emitStep(page: Page, stage: string, fail = false, fraction?: number) {
  return page.evaluate(([value, failed, ratio]) => {
    const fixture = window as unknown as { __fixtureLaunchStep(stage: string, fail: boolean, fraction?: number): void };
    fixture.__fixtureLaunchStep(value, failed, ratio);
  }, [stage, fail, fraction] as const);
}

for (const effects of ["full", "lite"] as const) {
  test(`Aurora keeps the launch targets and steps in place with ${effects} effects`, async ({ page }) => {
    await page.setViewportSize(effects === "full" ? { width: 1920, height: 1080 } : { width: 1024, height: 640 });
    await installLauncherFixture(page, {
      firstInstanceName: "Aurora", effects, launchProgress: [.4], manualLaunchCompletion: true,
    });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    const dock = page.locator("[data-home-dock]");
    await dock.locator("[data-launch-primary]").click();
    const steps = dock.locator("[data-launch-step]");
    const blocks = dock.locator(".vx-launch-steps__block");
    const active = dock.locator('[aria-current="step"]');
    const positions = () => blocks.evaluateAll(nodes => nodes.map(node => (node as HTMLElement).offsetLeft));
    const fill = (index: number) => blocks.nth(index).evaluate(node => Number(getComputedStyle(node).getPropertyValue("--step-fill")));
    // The current name leads the row; the ones before it have left.
    const lead = () => active.evaluate(node => Math.round(node.getBoundingClientRect().x - node.closest(".vx-launch-steps")!.getBoundingClientRect().x));
    await expect(active).toHaveAttribute("data-launch-step", "files");
    await expect(steps).toHaveCount(6);
    await expect(blocks).toHaveCount(6);
    await expect.poll(lead).toBeCloseTo(0);
    // Each block fills with its own step's share, not with the whole launch.
    await expect.poll(() => fill(1)).toBeCloseTo(.4, 1);
    expect([await fill(0), await fill(2)]).toEqual([1, 0]);
    const meter = dock.locator('.vx-launch-console__field[role="progressbar"]');
    await expect(meter).toHaveAttribute("aria-valuenow", "28");
    // Completing one batch is not a handoff to the game. The same launch
    // also keeps its reading when the next batch has no total.
    await emitStep(page, "assets", false, 1);
    await expect(meter).toHaveAttribute("aria-valuenow", "40");
    await expect(meter).toHaveAttribute("data-phase", "active");
    await expect(page.locator(".vx-launch-lights")).toHaveCount(0);
    await emitStep(page, "libraries");
    await expect(meter).toHaveAttribute("aria-valuenow", "40");
    const initial = await positions();
    const action = dock.locator(".vx-launch-console__actions");
    const initialTop = await action.evaluate(node => (node as HTMLElement).offsetTop);
    for (const [stage, label, percent] of [["java-check", "java", "40"], ["natives", "environment", "60"], ["account-check", "account", "80"]]) {
      await emitStep(page, stage);
      await expect(active).toHaveAttribute("data-launch-step", label);
      await expect(meter).toHaveAttribute("aria-valuenow", percent);
      await expect.poll(positions).toEqual(initial);
      await expect.poll(lead).toBeCloseTo(0);
      await expect(dock.locator('.vx-launch-steps li[data-state="past"]').last()).toHaveCSS("opacity", "0");
      expect(await action.evaluate(node => (node as HTMLElement).offsetTop)).toBe(initialTop);
    }
    await emitStep(page, "account-check", true);
    await expect(active).toHaveAttribute("data-state", "failed");
    await expect(active).toHaveAttribute("data-launch-step", "account");
    await expect(dock.getByText("检查网络和账号登录状态。")).toBeVisible();
    await expect(dock.locator("[data-launch-primary]")).toBeEnabled();
    await expect(active.locator("svg")).toHaveCount(1);
    // Even the longest name is whole while it is the current one.
    expect(await active.evaluate(node => {
      const name = node.getBoundingClientRect(), route = node.closest(".vx-launch-steps__route")!.getBoundingClientRect();
      return name.left >= route.left - 1 && name.right <= route.right;
    })).toBe(true);
  });
}

for (const mode of ["full", "lite", "reduced"] as const) {
  test(`Aurora sets down each finished step in ${mode} mode`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: mode === "reduced" ? "reduce" : "no-preference" });
    await installLauncherFixture(page, {
      firstInstanceName: "Aurora", effects: mode === "lite" ? "lite" : "full",
      launchProgress: [.4], manualLaunchCompletion: true,
    });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    // Hold the short animations still so that they can be read.
    await page.addStyleTag({ content: ".vx-launch-steps *, .vx-launch-steps *::before, .vx-launch-steps *::after { animation-play-state: paused !important; }" });
    await page.locator("[data-launch-primary]").click();
    const rail = page.locator(".vx-launch-steps");
    const moving = () => rail.evaluate(row => {
      const blocks = [...row.querySelectorAll(".vx-launch-steps__block")];
      return row.getAnimations({ subtree: true })
        .filter((item): item is CSSAnimation => item instanceof CSSAnimation && item.animationName.startsWith("vx-step-"))
        .map(item => `${item.animationName} ${blocks.indexOf((item.effect as KeyframeEffect).target!)}`).sort();
    });
    await expect(rail.locator('[aria-current="step"]')).toHaveAttribute("data-launch-step", "files");
    // The block breathes until the first figure arrives.
    await expect.poll(moving).toEqual(mode === "full" ? ["vx-step-chips 0", "vx-step-place 0"] : []);
    await emitStep(page, "java-check");
    await expect(rail.locator('[aria-current="step"]')).toHaveAttribute("data-launch-step", "java");
    // Nothing to count yet, so the block breathes.
    await expect.poll(moving).toEqual(mode === "full"
      ? ["vx-step-chips 0", "vx-step-chips 1", "vx-step-place 0", "vx-step-place 1", "vx-step-wait 2"] : []);
    await emitStep(page, "account-check", true);
    await expect(rail.locator('li[data-state="failed"]')).toHaveAttribute("data-launch-step", "account");
    await expect(rail.locator('.vx-launch-steps__block[data-state="failed"]')).toHaveCount(1);
    expect((await moving()).some(name => name.startsWith("vx-step-wait"))).toBe(false);
  });
}

test("Aurora runs a light along the blocks once everything is ready", async ({ page }) => {
  await installLauncherFixture(page, { firstInstanceName: "Aurora", effects: "full", launchProgress: [.4], manualLaunchCompletion: true });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.addStyleTag({ content: ".vx-launch-steps *, .vx-launch-steps *::before, .vx-launch-steps *::after { animation-play-state: paused !important; }" });
  await page.locator("[data-launch-primary]").click();
  await emitStep(page, "complete");
  const blocks = page.locator(".vx-launch-steps__block");
  await expect(page.locator('[aria-current="step"]')).toHaveAttribute("data-launch-step", "starting");
  const delays = await blocks.evaluateAll(nodes => nodes.map(node => node.getAnimations()
    .filter(item => (item as CSSAnimation).animationName === "vx-step-light").map(item => item.effect!.getTiming().delay)[0]));
  expect(delays).toHaveLength(6);
  expect(delays).toEqual([...delays].sort((left, right) => left! - right!));
  expect(new Set(delays).size).toBe(6);
  expect(await blocks.evaluateAll(nodes => nodes.every(node => getComputedStyle(node).getPropertyValue("--step-fill").trim() === "1"))).toBe(true);
});
