// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Instance } from "../../lib/launcher";
import { InstanceSettings } from "./InstanceSettings";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({
    run: (_key: string, task: () => Promise<unknown>) => task(),
    busy: "",
    config: { ...defaults, memoryMode: "auto", maxMemoryMb: 4096, minMemoryMb: 2048, screenWidth: 1280, screenHeight: 720, javaPath: "C:\\Java\\bin\\java.exe" },
  }),
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const commandMock = vi.mocked(command);
let root: Root;
let container: HTMLDivElement;
let onChanged: () => Promise<void>;

const instance: Instance = {
  id: "fixture",
  name: "Fixture",
  versionId: "1.21.1",
  gameDirectory: "C:\\Fixture",
  createdAt: "2026-01-01T00:00:00Z",
  category: "",
  notes: "",
  totalPlayTime: 0,
  loader: "fabric",
  loaderVersion: "0.16.9",
  kind: "version",
  isolated: true,
};

async function render(running = false, row = instance) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(InstanceSettings, {
      instance: row,
      running,
      onChanged,
      onOpenSettings: vi.fn(),
      onRequestBackup: vi.fn(),
      onRequestDelete: vi.fn(),
    }))));
}

const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];
const input = (id: string) => container.querySelector<HTMLInputElement>(`#${id}`)!;
const change = async (element: HTMLInputElement, value: string) => {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(element, value);
    element.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "get_resource_context") return { gameVersion: "1.21.1" };
    if (name === "list_loader_versions") return [];
    return null;
  });
  onChanged = vi.fn(async () => {});
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("instance settings inheritance and save bar", () => {
  it("starts clean with no save bar and default badges on inheritable groups", async () => {
    await render(false, { ...instance, maxMemoryMb: null, memoryMode: undefined });
    expect(container.querySelector(".vx-detail-savebar")).toBeNull();
    expect(buttons().some((button) => button.textContent === "Save")).toBe(false);
    const groups = [...container.querySelectorAll<HTMLElement>(".vx-settings-group")];
    expect(groups.map((group) => group.querySelector("h2")?.textContent)).toEqual([
      "Identity", "Runtime", "Game window", "Launch", "Maintenance",
    ]);
    expect(container.querySelectorAll(".vx-badge").length).toBeGreaterThanOrEqual(3);
    expect([...container.querySelectorAll(".vx-badge")].every((badge) => badge.textContent === "Default")).toBe(true);
    expect(input("instance-memory").getAttribute("placeholder")).toBe("Auto");
  });

  it("shows the bar only while dirty and resets when the edit is undone", async () => {
    await render();
    await change(input("instance-name"), "Fixture edited");
    const bar = container.querySelector<HTMLElement>(".vx-settings-savebar")!;
    expect(bar).not.toBeNull();
    expect(bar.textContent).toContain("Unsaved changes");
    const save = [...bar.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Save")!;
    expect(save.disabled).toBe(false);
    await act(async () => [...bar.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Discard changes")!.click());
    expect(container.querySelector(".vx-settings-savebar")).toBeNull();
  });

  it("marks a runtime row Customised, offers Reset, and saves the custom mode and values", async () => {
    await render();
    const custom = buttons().find((button) => button.textContent === "Custom")!;
    await act(async () => custom.click());
    const runtime = [...container.querySelectorAll<HTMLElement>(".vx-settings-group")][1];
    expect(runtime.querySelector(".vx-badge")?.textContent).toBe("Customised");
    expect([...runtime.querySelectorAll<HTMLButtonElement>("button")].some((button) => button.textContent === "Reset to launcher default")).toBe(true);
    await change(input("instance-memory"), "6144");
    await change(input("instance-name"), "Fixture edited");
    await act(async () => {
      buttons().find((button) => button.textContent === "Save")!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(commandMock).toHaveBeenCalledWith("update_instance", expect.objectContaining({
      instanceId: "fixture",
      name: "Fixture edited",
      memoryMode: "manual",
      maxMemoryMb: 6144,
    }));
    expect(onChanged).toHaveBeenCalled();
  });

  it("disables runtime fields and says why while the game is running", async () => {
    await render(true);
    expect(container.textContent).toContain("Stop the game to change runtime settings.");
    expect(input("instance-memory").disabled).toBe(true);
    expect(input("instance-java").disabled).toBe(true);
    expect(input("instance-width").disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>("#instance-game-proxy")?.disabled).toBe(true);
  });

  it("uses the launcher values as placeholders rather than as instance overrides", async () => {
    await render();
    expect(input("instance-min-memory").getAttribute("placeholder")).toBe("2 GB, launcher default");
    expect(input("instance-java").getAttribute("placeholder")).toBe("C:\\Java\\bin\\java.exe");
    expect(input("instance-width").getAttribute("placeholder")).toBe("1280, launcher default");
  });
});
