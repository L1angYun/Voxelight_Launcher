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
    const active = dock.locator('[aria-current="step"]');
    const positions = () => steps.locator("svg").evaluateAll(nodes => nodes.map(node => node.getBoundingClientRect().x));
    await expect(active).toHaveAttribute("data-launch-step", "files");
    await expect(steps).toHaveCount(6);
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
    await expect(dock.locator(".vx-launch-steps__label [data-hidden]")).toHaveCount(5);
    const action = dock.locator(".vx-launch-console__actions");
    const initialTop = await action.evaluate(node => (node as HTMLElement).offsetTop);
    for (const [stage, label, percent] of [["java-check", "java", "40"], ["natives", "environment", "60"], ["account-check", "account", "80"]]) {
      await emitStep(page, stage);
      await expect(active).toHaveAttribute("data-launch-step", label);
      await expect(meter).toHaveAttribute("aria-valuenow", percent);
      await expect.poll(positions).toEqual(initial);
      expect(await action.evaluate(node => (node as HTMLElement).offsetTop)).toBe(initialTop);
    }
    await emitStep(page, "account-check", true);
    await expect(active).toHaveAttribute("data-state", "failed");
    await expect(active).toHaveAttribute("data-launch-step", "account");
    await expect(dock.getByText("检查网络和账号登录状态。")).toBeVisible();
    await expect(dock.locator("[data-launch-primary]")).toBeEnabled();
    // The full dock paints a glass rim outside its content box. Check the
    // actual row and its captions, including the hidden translations.
    expect(await dock.locator(".vx-launch-steps").evaluate(row => {
      const bounds = row.getBoundingClientRect();
      return row.scrollWidth <= row.clientWidth && Array.from(row.querySelectorAll("svg, .vx-launch-steps__label > span")).every(item => {
        const box = item.getBoundingClientRect();
        return box.left >= bounds.left && box.right <= bounds.right && item.scrollWidth <= item.clientWidth;
      });
    })).toBe(true);
  });
}

for (const mode of ["full", "lite", "reduced"] as const) {
  test(`Aurora passes the light only to the current stage in ${mode} mode`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: mode === "reduced" ? "reduce" : "no-preference" });
    await installLauncherFixture(page, {
      firstInstanceName: "Aurora", effects: mode === "lite" ? "lite" : "full",
      launchProgress: [.4], manualLaunchCompletion: true,
    });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
    // Freeze only the decorative signal. Read its state without racing a short animation.
    await page.addStyleTag({ content: ".vx-launch-steps *::before, .vx-launch-steps *::after { animation-play-state: paused !important; }" });
    await page.locator("[data-launch-primary]").click();
    const rail = page.locator(".vx-launch-steps");
    const signals = () => rail.evaluate(row => row.getAnimations({ subtree: true })
      .filter((item): item is CSSAnimation => item instanceof CSSAnimation && item.animationName.startsWith("vx-step-"))
      .map(item => [(item.effect as KeyframeEffect).target?.closest("li")?.dataset.launchStep, item.animationName]));
    await expect(rail.locator('[aria-current="step"]')).toHaveAttribute("data-launch-step", "files");
    const check = async (step: string) => {
      const light = await signals();
      if (mode === "full") {
        expect(light.map(pair => pair[1])).toContain("vx-step-travel");
        expect(light.map(pair => pair[1])).toContain("vx-step-sparks");
        expect(light.every(([owner]) => owner === step)).toBe(true);
      } else expect(light).toEqual([]);
    };
    await check("files");
    await emitStep(page, "java-check");
    await expect(rail.locator('[aria-current="step"]')).toHaveAttribute("data-launch-step", "java");
    await check("java");
    await emitStep(page, "account-check", true);
    await expect(rail.locator('li[data-state="failed"]')).toHaveAttribute("data-launch-step", "account");
    expect(await signals()).toEqual([]);
  });
}
