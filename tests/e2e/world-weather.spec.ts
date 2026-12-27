// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { waitForHomeIntro } from "./helpers/navigation";
import { selectValue } from "./select-helpers";

type WeatherWindow = Window & {
  weatherDraws: { rain: number; snow: number };
  __appearanceFixtures: { calls: { name: string; args?: { patch?: { worldWeather?: string } } }[] };
};

for (const mode of ["rain", "snow", "sleet", "wallpaper", "lite", "reduced"] as const) {
  test(`Aurora renders weather only in an animated home scene: ${mode}`, async ({ page }) => {
    await page.setViewportSize(mode === "rain" ? { width: 1024, height: 640 } : { width: 1600, height: 900 });
    await page.emulateMedia({ reducedMotion: mode === "reduced" ? "reduce" : "no-preference" });
    await installLauncherFixture(page, {
      language: "zh-CN", firstInstanceName: "Aurora", effects: mode === "lite" ? "lite" : "full",
      customBackground: mode === "wallpaper" ? "Aurora.png" : undefined, backgroundWorld: true,
      worldWeather: mode === "snow" || mode === "sleet" ? mode : "rain", worldMaterial: mode === "snow" ? "solid" : "lattice",
      worldScene: mode === "snow" ? "massif" : "horizon",
    });
    await page.addInitScript(() => {
      const w = window as unknown as WeatherWindow;
      w.weatherDraws = { rain: 0, snow: 0 };
      const gl = WebGL2RenderingContext.prototype;
      const location = gl.getUniformLocation;
      const scalar = gl.uniform1f;
      const draw = gl.drawArraysInstanced;
      const flags = new WeakSet<WebGLUniformLocation>();
      let next: "snow" | "rain" | undefined;
      gl.getUniformLocation = function(program, name) {
        const uniform = location.call(this, program, name);
        if (uniform && name === "uSnow") flags.add(uniform);
        return uniform;
      };
      gl.uniform1f = function(uniform, value) {
        if (uniform && flags.has(uniform)) next = value ? "snow" : "rain";
        scalar.call(this, uniform, value);
      };
      gl.drawArraysInstanced = function(type, first, count, instances) {
        if (next && count === 36 && instances) w.weatherDraws[next]++;
        next = undefined;
        draw.call(this, type, first, count, instances);
      };
    });
    const counts = () => page.evaluate(() => (window as unknown as WeatherWindow).weatherDraws);
    await page.goto("/");
    await waitForHomeIntro(page);
    if (mode === "lite" || mode === "reduced") {
      await expect(page.locator(".vx-global-scene")).toHaveAttribute("data-world-tier", mode === "lite" ? "css" : "static");
      expect(await counts()).toEqual({ rain: 0, snow: 0 });
      return;
    }
    if (mode === "wallpaper") {
      const weather = page.getByRole("combobox", { name: "天气" });
      await expect(weather).toContainText("细雨");
      await expect.poll(async () => (await counts()).rain).toBeGreaterThan(2);
      await selectValue(page, "天气", "snow");
      await expect.poll(async () => (await counts()).snow).toBeGreaterThan(2);
      const nav = page.getByRole("navigation", { name: "主导航" });
      await nav.getByRole("button", { name: "设置", exact: true }).click();
      await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
      await expect(weather).toContainText("飘雪");
      return;
    }
    if (mode === "sleet") {
      await expect.poll(async () => Math.min((await counts()).rain, (await counts()).snow)).toBeGreaterThan(2);
      return;
    }
    await expect.poll(async () => (await counts())[mode]).toBeGreaterThan(2);
    const next = mode === "rain" ? "snow" : "rain";
    expect((await counts())[next]).toBe(0);
    const nav = page.getByRole("navigation", { name: "主导航" });
    await nav.getByRole("button", { name: "设置", exact: true }).click();
    await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
    await selectValue(page, "天气", next);
    await expect.poll(() => page.evaluate(() =>
      (window as unknown as WeatherWindow).__appearanceFixtures.calls.find(c => c.name === "save_appearance_config")?.args?.patch?.worldWeather
    )).toBe(next);
    await nav.getByRole("button", { name: "开始", exact: true }).click();
    await expect.poll(async () => (await counts())[next]).toBeGreaterThan(2);
  });
}
