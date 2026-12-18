// @vitest-environment jsdom
// SPDX-License-Identifier: GPL-3.0-only
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import { createTauriSetupBridge } from "./setupApi";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const installDir = "C:\\Users\\User\\AppData\\Local\\Voxelight Launcher";
const installOutcome = { installDir, executablePath: `${installDir}\\voxelight-launcher.exe` };

describe("setup command request ids", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(installOutcome);
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      value: {},
    });
  });

  afterEach(() => {
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  });

  it("adds a different requestId to each start_install call", async () => {
    const bridge = createTauriSetupBridge();
    const request = { installDir, createShortcuts: true };
    await bridge.startInstall(request);
    await bridge.startInstall(request);
    expect(invokeMock).toHaveBeenCalledTimes(2);
    const [firstName, firstArgs] = invokeMock.mock.calls[0] as [
      string,
      Record<string, unknown>,
    ];
    const [secondName, secondArgs] = invokeMock.mock.calls[1] as [
      string,
      Record<string, unknown>,
    ];
    expect(firstName).toBe("start_install");
    expect(secondName).toBe("start_install");
    expect(firstArgs.request).toEqual(request);
    expect(secondArgs.request).toEqual(request);
    expect(firstArgs.requestId).toMatch(UUID);
    expect(secondArgs.requestId).toMatch(UUID);
    expect(secondArgs.requestId).not.toBe(firstArgs.requestId);
  });

  it("does not add a requestId to a read-only command", async () => {
    invokeMock.mockResolvedValue({});
    const bridge = createTauriSetupBridge();
    await bridge.getSetupState();
    expect(invokeMock).toHaveBeenCalledTimes(1);
    const [name, args] = invokeMock.mock.calls[0] as [
      string,
      Record<string, unknown> | undefined,
    ];
    expect(name).toBe("get_setup_state");
    expect(args?.requestId).toBeUndefined();
  });
});
