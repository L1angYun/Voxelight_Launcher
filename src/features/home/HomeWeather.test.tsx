// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { publishWorldAvailability } from "../../components/world/worldAvailability";
import { HomeWeather } from "./HomeWeather";

const saves: { weather: string; settle: (ok: boolean) => void }[] = [];
const launcher = {
  config: { worldWeather: "clouds" },
  saveConfig: (_next: unknown, options: { appearancePatch: { worldWeather: string } }) => new Promise((resolve, reject) => {
    const weather = options.appearancePatch.worldWeather;
    saves.push({ weather, settle: (ok) => { if (ok) { launcher.config = { worldWeather: weather }; resolve(launcher.config); } else reject(new Error()); } });
  }),
  run: async (_label: string, action: () => Promise<unknown>) => action().catch(() => undefined),
};
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher }));
vi.mock("../../components/ui/Select", () => ({
  Select: ({ value, options, onChange }: { value: string; options: { value: string }[]; onChange: (value: string) => void }) =>
    <div role="combobox" data-value={value}>{options.map(item => <button key={item.value} onClick={() => onChange(item.value)}>{item.value}</button>)}</div>,
}));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));

let host: HTMLDivElement, root: Root;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  saves.length = 0;
  launcher.config = { worldWeather: "clouds" };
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
