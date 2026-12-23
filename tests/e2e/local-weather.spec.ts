// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { selectValue } from "./select-helpers";

type Calls = { name: string; args?: Record<string, unknown> }[];
const calls = (page: Page, name: string) => page.evaluate((wanted) =>
  (window as unknown as { __appearanceFixtures: { calls: Calls } }).__appearanceFixtures.calls
    .filter(call => call.name === wanted).map(call => call.args), name);
const today = (hour: number, minute: number) => new Date().setHours(hour, minute, 0, 0) / 1000;
const auroraBay = { name: "Aurora Bay", region: "Aurora", latitude: 31.2, longitude: 121.5 };

async function openAppearance(page: Page) {
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "设置", exact: true }).click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
}

test("Home asks for the weather only once the player follows it, and shows it", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await installLauncherFixture(page, {
    language: "zh-CN", firstInstanceName: "Aurora",
    localWeather: { kind: "rain", temperature: 11.6, change: { starts: false, kind: "rain", at: Math.floor(Date.now() / 1000) + 2400 } },
  });
  await page.goto("/");
  const weather = page.locator(".vx-home-weather").getByRole("combobox", { name: "天气" });
  await expect(weather).toContainText("云影");
  expect(await calls(page, "weather_position")).toEqual([]);
  expect(await calls(page, "local_weather")).toEqual([]);
  await selectValue(page, "天气", "local", page.locator(".vx-home-weather"));
  await expect(weather).toContainText("有雨 12°");
  await expect(page.locator(".vx-home-weather").getByRole("status")).toContainText("左右雨停");
  expect(await calls(page, "local_weather")).toEqual([{ latitude: 45.8, longitude: 126.7 }]);
  await selectValue(page, "天气", "snow", page.locator(".vx-home-weather"));
  await expect(weather).toContainText("飘雪");
  await expect(page.locator(".vx-home-weather").getByRole("status")).toHaveCount(0);
});

test("a refused location leads to the place, where a town can be picked", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await installLauncherFixture(page, {
    language: "zh-CN", firstInstanceName: "Aurora", worldWeather: "local", localWeather: "weather.locationDenied", weatherPlaces: [auroraBay],
  });
  await page.goto("/");
  await page.getByRole("button", { name: "设置所在地" }).click();
  const place = page.getByRole("combobox", { name: "所在地" });
  await expect(place).toBeFocused();
  await expect(page.locator('[data-settings-target="appearance-weather-place"]').getByRole("status")).toContainText("Windows 没有允许启动器获取位置");
  await place.fill("aurora");
  await page.getByRole("option", { name: /Aurora Bay/ }).click();
  await expect(place).toHaveValue("Aurora Bay");
  const { region: _region, ...chosen } = auroraBay;
  await expect.poll(() => calls(page, "save_appearance_config")).toEqual([{ patch: { weatherPlace: chosen } }]);
  await expect.poll(async () => (await calls(page, "local_weather")).at(-1)).toEqual({ latitude: chosen.latitude, longitude: chosen.longitude });
  // Saving is over: the page has nothing left to write.
  await page.waitForTimeout(1000);
  expect(await calls(page, "save_appearance_config")).toHaveLength(1);
});

test("Settings show the reading and go back to the location of Windows", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const { region: _region, ...chosen } = auroraBay;
  await installLauncherFixture(page, {
    language: "zh-CN", worldWeather: "local", weatherPlace: chosen,
    localWeather: { kind: "overcast", temperature: -0.4, sunrise: today(6, 49), sunset: today(16, 56) },
  });
  await page.goto("/");
  await openAppearance(page);
  const place = page.locator('[data-settings-target="appearance-weather-place"]');
  await expect(place.getByRole("status")).toHaveText("现在阴，0°日出 06:49，日落 16:56");
  const field = page.getByRole("combobox", { name: "所在地" });
  await field.click();
  await field.fill("");
  await page.getByRole("option", { name: "使用 Windows 定位" }).click();
  await expect.poll(() => calls(page, "save_appearance_config")).toEqual([{ patch: { weatherPlace: null } }]);
  await selectValue(page, "天气", "clear", page.locator('[data-settings-target="appearance-world-weather"]'));
  await expect(place).toHaveCount(0);
});
