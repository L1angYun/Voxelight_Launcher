// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../i18n";
import { command } from "../lib/launcher";
import { MemoryOverviewHint } from "./MemoryOverviewHint";

vi.mock("../lib/launcher", async (original) => ({ ...await original<typeof import("../lib/launcher")>(), command: vi.fn() }));
const commandMock = vi.mocked(command);
let root: Root;
let container: HTMLDivElement;

async function render() {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}><MemoryOverviewHint instanceId="fixture" /></I18nextProvider>));
}
const refresh = () => act(async () => container.querySelector("button")!.click());

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  commandMock.mockReset();
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => act(() => root.unmount()));

it("keeps the last reading and its own retry when a refresh fails", async () => {
  commandMock.mockResolvedValueOnce({ totalMb: 16384, availableMb: 10240, recommendedMb: 4096 });
  await render();
  commandMock.mockRejectedValueOnce(new Error("busy"));
  await refresh();
  expect(container.textContent).toContain("System RAM: 16 GiB");
  expect(container.textContent).toContain("last reading");
  commandMock.mockResolvedValueOnce({ totalMb: 16384, availableMb: 8192, recommendedMb: 4096 });
  await refresh();
  expect(container.textContent).toContain("available: 8 GiB");
  expect(container.textContent).not.toContain("last reading");
});

it("says when the memory cannot be read at all, and can ask again", async () => {
  commandMock.mockRejectedValueOnce(new Error("busy"));
  await render();
  expect(container.textContent).toContain("could not be read");
  commandMock.mockResolvedValueOnce({ totalMb: 16384, availableMb: 8192, recommendedMb: 4096 });
  await refresh();
  expect(container.textContent).toContain("System RAM: 16 GiB");
});

it("says the launch uses the manual amount when automatic memory cannot read the mods folder", async () => {
  commandMock.mockResolvedValueOnce({
    totalMb: 16384, availableMb: 8192, recommendedMb: null, modCount: null,
    automaticInputsReadable: false, fallbackMb: 5376, effectiveMode: "auto",
  });
  await render();
  expect(container.textContent).toContain("System RAM: 16 GiB");
  expect(container.textContent).not.toContain("null");
  expect(container.textContent).toContain("5376 MB");
});
