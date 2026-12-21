import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

function emitStep(page: Page, stage: string, fail = false) {
  return page.evaluate(([value, failed]) => {
    const fixture = window as unknown as { __fixtureLaunchStep(stage: string, fail: boolean): void };
    fixture.__fixtureLaunchStep(value, failed);
  }, [stage, fail] as const);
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
    const initial = await positions();
    await expect(dock.locator(".vx-launch-steps__label [data-hidden]")).toHaveCount(5);
    const action = dock.locator(".vx-launch-console__actions");
    const initialTop = await action.evaluate(node => (node as HTMLElement).offsetTop);
    for (const [stage, label] of [["java-check", "java"], ["natives", "environment"], ["account-check", "account"]]) {
      await emitStep(page, stage);
      await expect(active).toHaveAttribute("data-launch-step", label);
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
