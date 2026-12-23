// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { LocalWeatherState, WeatherPlace } from "../../lib/localWeather";
import { WeatherPlaceField } from "./WeatherPlaceField";

const command = vi.hoisted(() => vi.fn());
vi.mock("../../lib/launcher", () => ({ command, desktop: true }));
const local: { current: LocalWeatherState } = { current: { weather: null, at: 0, error: null, loading: false } };
vi.mock("../../lib/localWeather", async (original) => ({
  ...await original<typeof import("../../lib/localWeather")>(), useLocalWeather: () => local.current,
}));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => ({ effects: "lite" }) }));
vi.mock("../../visual/glass/GlassSystem", () => ({ GlassSurface: ({ children }: { children?: React.ReactNode }) => <div>{children}</div> }));
vi.mock("../../components/ui/ExternalLink", () => ({ ExternalLink: ({ url, children }: { url: string; children?: React.ReactNode }) => <a href={url}>{children}</a> }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string, values?: Record<string, string>) => [key, ...Object.values(values ?? {})].join(" "), i18n: { language: "zh-CN" } }),
}));

const shanghai = { name: "Aurora Bay", latitude: 31.2, longitude: 121.5, region: "Aurora" };
let host: HTMLDivElement, root: Root, onChange: ReturnType<typeof vi.fn<(place: WeatherPlace | null) => void>>;
const input = () => host.querySelector("input")!;
const options = () => [...document.querySelectorAll("[role=option]")];
const render = (place: WeatherPlace | null) => act(async () => root.render(<WeatherPlaceField place={place} onChange={onChange} />));
async function type(text: string) {
  await act(async () => {
    input().focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), text);
    input().dispatchEvent(new InputEvent("input", { bubbles: true }));
  });
}
const press = (key: string) => act(async () => { input().dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ left: 100, right: 400, top: 100, bottom: 140, width: 300, height: 40, x: 100, y: 100, toJSON: () => ({}) });
  command.mockReset().mockResolvedValue([shanghai]);
  local.current = { weather: null, at: 0, error: null, loading: false };
  onChange = vi.fn();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await render(null);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("looks for a typed town once typing rests and takes the one picked", async () => {
  await type("Aur");
  await type("Aurora");
  expect(command).not.toHaveBeenCalled();
  await press("Enter");
  expect(onChange).not.toHaveBeenCalled();
  await act(() => vi.advanceTimersByTimeAsync(400));
  expect(command).toHaveBeenCalledExactlyOnceWith("find_weather_places", { name: "Aurora", language: "zh-CN" });
  expect(options().map(item => item.textContent)).toEqual(["Aurora BayAurora"]);
  await press("Enter");
  expect(onChange).toHaveBeenCalledExactlyOnceWith({ name: "Aurora Bay", latitude: 31.2, longitude: 121.5 });
});

it("keeps the chosen place when the typed one is not picked", async () => {
  await render(shanghai);
  await type("Auro");
  await act(async () => { input().blur(); });
  expect(input().value).toBe("Aurora Bay");
  expect(onChange).not.toHaveBeenCalled();
});

it("goes back to the location of Windows with an emptied field", async () => {
  await render(shanghai);
  await type("");
  expect(options().map(item => item.textContent)).toEqual(["settings:localWeather.windows"]);
  await act(async () => { input().blur(); });
  expect(onChange).toHaveBeenCalledExactlyOnceWith(null);
});

it("drops the search for what stood there before an input method takes over", async () => {
  await type("Aur");
  await act(async () => { input().dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })); });
  await act(() => vi.advanceTimersByTimeAsync(400));
  expect(command).not.toHaveBeenCalled();
});

it("tells the sun of the place in its own time, and when the reading is not from now", async () => {
  const weather = { kind: "clear" as const, temperature: 4, wind: 3, day: true, zone: "Pacific/Auckland",
    sunrise: Date.UTC(2026, 11, 22, 16, 58) / 1000, sunset: Date.UTC(2026, 11, 23, 7, 40) / 1000, change: null };
  local.current = { weather, at: new Date(2026, 11, 23, 21, 5).getTime(), error: null, loading: false };
  await render(shanghai);
  const status = () => host.querySelector("[role=status]")!.textContent;
  expect(status()).toBe("settings:localWeather.now settings:localWeather.kinds.clear 4°settings:localWeather.sun 05:58 20:40");
  local.current = { ...local.current, error: "weather.unavailable" };
  await render({ ...shanghai });
  expect(status()).toContain("settings:localWeather.last settings:localWeather.kinds.clear 4° 21:05");
});

it("says what is wrong and opens the setting that refuses the location", async () => {
  local.current = { weather: null, at: 0, error: "weather.locationDenied", loading: false };
  await render(null);
  expect(host.querySelector("[role=status]")!.textContent).toContain("shell:errors.weather.locationDenied");
  await act(async () => [...host.querySelectorAll("button")].find(item => item.textContent === "settings:localWeather.open")!.click());
  expect(command).toHaveBeenCalledExactlyOnceWith("open_location_settings");
});
