import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
  isTauri: () => true,
}));

import { command, requestGuardedCommands } from "./launcher";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

describe("command request ids", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it("adds a different requestId on each guarded command call", async () => {
    await command("install_modrinth_modpack", { projectId: "pack" });
    await command("install_modrinth_modpack", { projectId: "pack" });
    expect(invokeMock).toHaveBeenCalledTimes(2);
    const [firstName, firstArgs] = invokeMock.mock.calls[0];
    const [secondName, secondArgs] = invokeMock.mock.calls[1];
    expect(firstName).toBe("install_modrinth_modpack");
    expect(secondName).toBe("install_modrinth_modpack");
    expect(firstArgs).toMatchObject({ projectId: "pack" });
    expect(secondArgs).toMatchObject({ projectId: "pack" });
    expect(firstArgs.requestId).toMatch(UUID);
    expect(secondArgs.requestId).toMatch(UUID);
    expect(secondArgs.requestId).not.toBe(firstArgs.requestId);
  });

  it("does not add a requestId to a read-only command", async () => {
    await command("list_versions");
    await command("list_versions", {});
    expect(invokeMock).toHaveBeenNthCalledWith(1, "list_versions", undefined);
    expect(invokeMock).toHaveBeenNthCalledWith(2, "list_versions", {});
  });

  it("keeps guarded command names in the exported set", () => {
    expect(requestGuardedCommands.has("install_modrinth_modpack")).toBe(true);
    expect(requestGuardedCommands.has("list_versions")).toBe(false);
  });
});
