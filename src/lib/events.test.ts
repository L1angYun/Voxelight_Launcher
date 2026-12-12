// @vitest-environment jsdom
import { expect, it, vi } from "vitest";

const listen = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@tauri-apps/api/core", async (original) => ({ ...await original<typeof import("@tauri-apps/api/core")>(), isTauri: () => true }));

import { events } from "./launcher";

it("resolves to a disposer when a native listener cannot be registered", async () => {
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  listen.mockRejectedValueOnce(new Error("no window"));
  const dispose = await events("launcher://games", () => {});
  expect(() => dispose()).not.toThrow();
  expect(log).toHaveBeenCalledWith(expect.stringContaining("launcher://games"), expect.any(Error));
});
