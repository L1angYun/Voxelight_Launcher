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

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("uses the same ASCII mask for MCP start, rotation and status", async () => {
  const invoke = await fixture();
  expect.soft(await invoke("start_mcp_server")).toMatchObject({ tokenMasked: "********000001" });
  vi.spyOn(Date, "now").mockReturnValue(123456789);
  expect.soft(await invoke("rotate_mcp_token")).toMatchObject({ tokenMasked: "********456789" });
  expect(await invoke("get_assistant_status")).toMatchObject({ mcp: { tokenMasked: "********456789" } });
});

it("reads an independent snapshot before finishing setup with a changed download source", async () => {
  const invoke = await fixture();
  const config = await invoke<Config>("get_config");
  config.downloadSource = "bmclapi";
  expect((await invoke<Config>("get_config")).downloadSource).toBe("official");
  await invoke("save_config", { config, preserveAppearance: true });
  await invoke("set_tour_completed", { completed: true });
  expect(await invoke("bootstrap")).toMatchObject({ config: { downloadSource: "bmclapi", tourCompleted: true } });
});
