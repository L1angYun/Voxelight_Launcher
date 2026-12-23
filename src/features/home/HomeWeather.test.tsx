// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { publishWorldAvailability } from "../../components/world/worldAvailability";
import type { LocalWeather, LocalWeatherState } from "../../lib/localWeather";
import { HomeWeather } from "./HomeWeather";

const local: { current: LocalWeatherState } = { current: { weather: null, at: 0, error: null, loading: false } };
vi.mock("../../lib/localWeather", async (original) => ({
  ...await original<typeof import("../../lib/localWeather")>(), useLocalWeather: () => local.current,
}));
vi.mock("../../visual/glass/GlassSystem", () => ({ GlassSurface: ({ children, role }: { children?: React.ReactNode; role?: string }) => <div role={role}>{children}</div> }));
const saves: { weather: string; settle: (ok: boolean) => void }[] = [];
const launcher = {
  config: { worldWeather: "clouds" } as { worldWeather: string; weatherPlace?: { name: string } },
  saveConfig: (_next: unknown, options: { appearancePatch: { worldWeather: string } }) => new Promise((resolve, reject) => {
    const weather = options.appearancePatch.worldWeather;
    saves.push({ weather, settle: (ok) => { if (ok) { launcher.config = { worldWeather: weather }; resolve(launcher.config); } else reject(new Error()); } });
  }),
  run: async (_label: string, action: () => Promise<unknown>) => action().catch(() => undefined),
};
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher }));
vi.mock("../../components/ui/Select", () => ({
  Select: ({ value, options, onChange, triggerLabel }: { value: string; options: { value: string }[]; onChange: (value: string) => void; triggerLabel?: string }) =>
    <div role="combobox" data-value={value} data-shown={triggerLabel}>{options.map(item => <button key={item.value} onClick={() => onChange(item.value)}>{item.value}</button>)}</div>,
}));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string, values?: { time?: string }) => values?.time ? `${key} ${values.time}` : key, i18n: { language: "zh-CN" } }) }));

let host: HTMLDivElement, root: Root;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  saves.length = 0;
  launcher.config = { worldWeather: "clouds" };
  local.current = { weather: null, at: 0, error: null, loading: false };
  publishWorldAvailability("available");
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root.render(<HomeWeather />));
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

const picker = () => host.querySelector<HTMLElement>("[role=combobox]");
const choose = (weather: string) => act(async () =>
  [...picker()!.querySelectorAll("button")].find(item => item.textContent === weather)!.click());

it("saves the last weather chosen while a save is running", async () => {
  await choose("rain");
  expect(picker()!.dataset.value).toBe("rain");
  await choose("clear");
  await choose("snow");
  expect(picker()!.dataset.value).toBe("snow");
  expect(saves.map(save => save.weather)).toEqual(["rain"]);
  await act(async () => saves[0].settle(true));
  expect(saves.map(save => save.weather)).toEqual(["rain", "snow"]);
  await act(async () => saves[1].settle(true));
  expect(saves).toHaveLength(2);
  expect(picker()!.dataset.value).toBe("snow");
});

it("returns to the saved weather when saving fails", async () => {
  await choose("rain");
  await act(async () => saves[0].settle(false));
  expect(saves).toHaveLength(1);
  expect(picker()!.dataset.value).toBe("clouds");
});

it("leaves with the scene that shows the weather", async () => {
  expect(picker()).not.toBeNull();
  await act(async () => publishWorldAvailability("css"));
  expect(picker()).toBeNull();
  await act(async () => publishWorldAvailability("solid-only"));
  expect(picker()).not.toBeNull();
});

describe("the local weather", () => {
  const rain: LocalWeather = { kind: "rain", temperature: 11.6, wind: 14, day: true, sunrise: null, sunset: null, zone: null, change: null };
  const show = async (state: Partial<LocalWeatherState>, onChoosePlace?: () => void) => {
    launcher.config = { worldWeather: "local" };
    local.current = { weather: null, at: 0, error: null, loading: false, ...state };
    await act(async () => root.render(<HomeWeather onChoosePlace={onChoosePlace} />));
  };

  it("shows what it is like outside, and only the choice until that is known", async () => {
    await show({ loading: true });
    expect(picker()!.dataset.value).toBe("local");
    expect(picker()!.dataset.shown).toBeUndefined();
    await show({ weather: rain });
    expect(picker()!.dataset.shown).toBe("settings:localWeather.kinds.rain 12°");
    expect(host.querySelector(".sr-only")!.textContent, "a screen reader hears it too").toBe("settings:localWeather.kinds.rain 12°");
    expect(host.querySelector("[role=status]")).toBeNull();
  });

  it("tells when rain or snow is about to start or end", async () => {
    const at = new Date(2026, 11, 23, 15, 45).getTime() / 1000;
    await show({ weather: { ...rain, change: { starts: false, kind: "storm", at } } });
    expect(host.querySelector("[role=status]")!.textContent).toBe("home:weather.rainEnds 15:45");
    await show({ weather: { ...rain, kind: "overcast", change: { starts: true, kind: "blizzard", at } } });
    expect(host.querySelector("[role=status]")!.textContent).toBe("home:weather.snowStarts 15:45");
  });

  it("leads to the place only when the location is what is missing", async () => {
    const onChoosePlace = vi.fn();
    const button = () => [...host.querySelectorAll("button")].find(item => item.textContent === "home:weather.choosePlace");
    await show({ error: "weather.unavailable" }, onChoosePlace);
    expect(button()).toBeUndefined();
    await show({ error: "weather.locationDenied" }, onChoosePlace);
    await act(async () => button()!.click());
    expect(onChoosePlace).toHaveBeenCalledTimes(1);
  });
});
