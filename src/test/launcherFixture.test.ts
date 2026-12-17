// SPDX-License-Identifier: GPL-3.0-only
import { afterEach, expect, it, vi } from "vitest";
import { installLauncherFixture } from "../../tests/e2e/fixtures";
import type { Config } from "../lib/launcher";

// Exercise the browser fixture's real IPC handlers without opening a browser.
async function fixture() {
  const host = { __TAURI_INTERNALS__: {} as { invoke<T>(name: string, args?: Record<string, unknown>): Promise<T> } };
  vi.stubGlobal("window", host);
  vi.stubGlobal("document", { createElement: () => ({
    getContext: () => ({ fillRect() {}, clearRect() {} }), toDataURL: () => "",
  }) });
  const page = { addInitScript: async <T>(init: (args: T) => void, args: T) => init(args) };
  await installLauncherFixture(page as unknown as Parameters<typeof installLauncherFixture>[0], { tourCompleted: false });
  return host.__TAURI_INTERNALS__.invoke;
}

afterEach(() => vi.unstubAllGlobals());

it("reads an independent snapshot before finishing setup with a changed download source", async () => {
  const invoke = await fixture();
  const config = await invoke<Config>("get_config");
  config.downloadSource = "bmclapi";
  expect((await invoke<Config>("get_config")).downloadSource).toBe("official");
  await invoke("save_config", { config, preserveAppearance: true });
  await invoke("set_tour_completed", { completed: true });
  expect(await invoke("bootstrap")).toMatchObject({ config: { downloadSource: "bmclapi", tourCompleted: true } });
});
