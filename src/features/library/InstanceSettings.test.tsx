// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Instance } from "../../lib/launcher";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { InstanceSettings } from "./InstanceSettings";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({
    run: (_key: string, task: () => Promise<unknown>) => task().catch(reportError),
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
const confirmMock = vi.fn<ConfirmFn>();
const reportError = vi.fn<(error: unknown) => void>();
const openSettings = vi.fn();
const onBackupsChanged = vi.fn(async () => {});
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
    createElement(ConfirmContext.Provider, { value: confirmMock }, createElement(InstanceSettings, {
      instance: row,
      running,
      onChanged,
      onOpenSettings: openSettings,
      onBackupsChanged,
      onRequestBackup: vi.fn(),
      onRequestDelete: vi.fn(),
    })))));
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
  confirmMock.mockReset().mockResolvedValue(true);
  reportError.mockReset().mockImplementation((error) => { throw error; });
  openSettings.mockReset();
  onBackupsChanged.mockClear();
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
  it("labels file-preserving removal of a managed Aurora instance", async () => {
    await render(false, { ...instance, kind: "managed" });
    expect(container.textContent).toContain("Remove instance");
    expect(container.textContent).not.toContain("Delete instance");
  });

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

  it("announces only the current inheritance summary as overrides change", async () => {
    await render();
    const summary = () => [...container.querySelectorAll('.vx-inheritance > span:not([aria-hidden="true"])')]
      .map(element => element.textContent);
    expect(summary()).toEqual(["Using launcher defaults"]);
    await act(async () => buttons().find(button => button.textContent === "Custom")!.click());
    expect(summary()).toEqual(["1 setting customized"]);
    await change(input("instance-java"), "custom-java");
    expect(summary()).toEqual(["2 settings customized"]);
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
    expect(runtime.querySelector(".vx-badge")?.textContent).toBe("Customized");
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

  it("keeps unsaved edits when the same instance is read again, and takes the fields nobody touched", async () => {
    await render();
    await change(input("instance-name"), "Draft name");
    await render(false, { ...instance, isolated: false, category: "Adventure", totalPlayTime: 90 });
    expect(input("instance-name").value).toBe("Draft name");
    expect(input("instance-category").value).toBe("Adventure");
    expect(container.querySelector(".vx-detail-savebar")).not.toBeNull();
    await render(false, { ...instance, id: "other", name: "Other" });
    expect(input("instance-name").value).toBe("Other");
    expect(container.querySelector(".vx-detail-savebar")).toBeNull();
  });

  it("returns the focus from the save bar to the field it came from", async () => {
    await render();
    for (const action of ["Save", "Discard changes"]) {
      input("instance-name").focus();
      await change(input("instance-name"), "Renamed by " + action);
      const press = buttons().find((button) => button.closest(".vx-detail-savebar") && button.textContent === action)!;
      press.focus();
      await act(async () => press.click());
      expect(container.querySelector(".vx-detail-savebar"), action).toBeNull();
      expect(document.activeElement, action).toBe(input("instance-name"));
    }
  });

  it("submits once while a save is pending, keeps what was typed meanwhile, and leaves focus in the form", async () => {
    let finish = () => {};
    commandMock.mockImplementation(async (name) => {
      if (name === "get_resource_context") return { gameVersion: "1.21.1" };
      if (name === "update_instance") return new Promise((resolve) => { finish = () => resolve(null); });
      return [];
    });
    await render();
    await change(input("instance-name"), " Renamed ");
    const save = buttons().find((button) => button.textContent === "Save")!;
    save.focus();
    await act(async () => save.click());
    await act(async () => { container.querySelector("form")!.requestSubmit(); });
    expect(commandMock.mock.calls.filter(([name]) => name === "update_instance")).toHaveLength(1);
    expect(save.disabled).toBe(true);
    onChanged = vi.fn(async () => {});
    await act(async () => finish());
    expect(container.querySelector(".vx-detail-savebar")).toBeNull();
    expect(document.activeElement?.id).toBe("instance-identity-heading");
    await render(false, { ...instance, name: "Renamed" });
    expect(input("instance-name").value).toBe("Renamed");
    expect(container.querySelector(".vx-detail-savebar")).toBeNull();

    await change(input("instance-name"), "First");
    await act(async () => buttons().find((button) => button.textContent === "Save")!.click());
    await change(input("instance-name"), "Second");
    await act(async () => finish());
    await render(false, { ...instance, name: "First" });
    expect(input("instance-name").value).toBe("Second");
    expect(container.querySelector(".vx-detail-savebar")).not.toBeNull();
  });

  it("keeps automatic memory when another field is saved", async () => {
    await render(false, { ...instance, memoryMode: "auto" });
    const memory = container.querySelector<HTMLElement>('[role="group"][aria-label="Memory allocation"], [role="radiogroup"][aria-label="Memory allocation"]')!;
    expect(memory.querySelector('[aria-pressed="true"], [aria-checked="true"]')?.textContent).toBe("Auto");
    await change(input("instance-name"), "Fixture edited");
    await act(async () => buttons().find((button) => button.textContent === "Save")!.click());
    expect(commandMock).toHaveBeenCalledWith("update_instance", expect.objectContaining({ memoryMode: "auto" }));
  });

  it("clears just the maximum when the custom memory box is emptied", async () => {
    await render(false, { ...instance, memoryMode: "manual", maxMemoryMb: 8192, minMemoryMb: 2048 });
    await change(input("instance-memory"), "");
    await act(async () => buttons().find((button) => button.textContent === "Save")!.click());
    expect(commandMock).toHaveBeenCalledWith("update_instance", expect.objectContaining({
      memoryMode: "manual", clearMaxMemory: true, maxMemoryMb: null, minMemoryMb: 2048,
    }));
    expect(container.querySelector(".vx-detail-savebar")).toBeNull();
  });

  it("limits a category to the 64 characters accepted on save", async () => {
    await render();
    expect(input("instance-category").maxLength).toBe(64);
  });

  it("delegates leaving for launcher settings to the navigation guard", async () => {
    await render();
    await change(input("instance-name"), "Draft name");
    await act(async () => buttons().find((button) => button.textContent === "Open launcher settings")!.click());
    expect(openSettings).toHaveBeenCalledOnce();
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("shows the icon returned by the picker before saving its path", async () => {
    const path = "C:\\Fixture\\new.png";
    const src = "data:image/png;base64,AAAA";
    const saved = "C:\\Fixture\\saved.png";
    commandMock.mockImplementation(async (name) => {
      if (name === "choose_instance_icon") return [path, src];
      if (name === "update_instance") return { ...instance, iconPath: saved };
      if (name === "read_instance_icon") return src;
      if (name === "choose_launcher_path") return [path];
      return null;
    });
    await render();
    await act(async () => buttons().find((button) => button.textContent === "Choose icon")!.click());
    expect(container.querySelector(".vx-settings-icon img")?.getAttribute("src")).toBe(src);
    expect(commandMock).not.toHaveBeenCalledWith("read_instance_icon", expect.objectContaining({ iconPath: path }));
    await act(async () => buttons().find((button) => button.textContent === "Save")!.click());
    expect(commandMock).toHaveBeenCalledWith("update_instance", expect.objectContaining({ iconPath: path }));
    await change(input("instance-name"), "Renamed");
    await act(async () => buttons().find((button) => button.textContent === "Save")!.click());
    expect(commandMock).toHaveBeenLastCalledWith("update_instance", expect.objectContaining({ iconPath: saved }));
  });

  it.each([
    ["Vanilla", "Apply change", "change_instance_loader"],
    ["OptiFine", "Import OptiFine installer JAR\u2026", "install_optifine_installer"],
  ])("rereads backups after changing to %s", async (loader, action, commandName) => {
    commandMock.mockImplementation(async (name) => {
      if (name === "get_resource_context") return { gameVersion: "1.21.1" };
      if (name === "choose_launcher_path") return ["C:\\Fixture\\installer.jar"];
      if (name === commandName) return { backupId: "before" };
      return [];
    });
    await render();
    for (const label of ["Change loader", loader, action]) {
      await act(async () => buttons().find((button) => button.textContent === label)!.click());
    }
    expect(commandMock.mock.calls.some(([name]) => name === commandName)).toBe(true);
    expect(onBackupsChanged).toHaveBeenCalledOnce();
  });

  it.each([true, false])("respects the loader backup requirement (%s)", async (mandatory) => {
    if (mandatory) reportError.mockImplementationOnce(() => undefined);
    commandMock.mockImplementation(async (name, args) => {
      if (name === "get_resource_context") return { gameVersion: "1.21.1" };
      if (name === "change_instance_loader" && !args?.skipBackup) {
        throw { code: "loader.switchBackupFailed", params: mandatory ? { backupRequired: true } : {} };
      }
      return [];
    });
    await render();
    for (const label of ["Change loader", "Vanilla", "Apply change"]) {
      await act(async () => buttons().find((button) => button.textContent === label)!.click());
    }
    const changes = commandMock.mock.calls.filter(([name]) => name === "change_instance_loader");
    expect(changes.map(([, input]) => input?.skipBackup)).toEqual(mandatory ? [false] : [false, true]);
    expect(confirmMock).toHaveBeenCalledTimes(mandatory ? 1 : 2);
    if (mandatory) {
      expect(reportError).toHaveBeenCalledWith({ code: "loader.switchBackupFailed", params: { backupRequired: true } });
      expect(onBackupsChanged).not.toHaveBeenCalled();
    } else {
      expect(reportError).not.toHaveBeenCalled();
    }
  });

  it("asks the backend to clear the window size when it is reset", async () => {
    await render(false, { ...instance, screenWidth: 1600, screenHeight: 900 });
    const group = container.querySelector<HTMLElement>('[aria-labelledby="instance-window-heading"]')!;
    await act(async () => [...group.querySelectorAll("button")].find((button) => button.textContent === "Reset to launcher default")!.click());
    await act(async () => buttons().find((button) => button.textContent === "Save")!.click());
    expect(commandMock).toHaveBeenCalledWith("update_instance", expect.objectContaining({
      clearWindowSize: true, screenWidth: null, screenHeight: null,
    }));
  });

  it("uses the launcher values as placeholders rather than as instance overrides", async () => {
    await render();
    expect(input("instance-min-memory").getAttribute("placeholder")).toBe("2 GB, launcher default");
    expect(input("instance-java").getAttribute("placeholder")).toBe("C:\\Java\\bin\\java.exe");
    expect(input("instance-width").getAttribute("placeholder")).toBe("1280, launcher default");
  });

  it("does not offer a loader version the launcher cannot install", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("role") === "combobox" ? new DOMRect(24, 300, 260, 48) : new DOMRect();
    });
    const versions = [{ id: "7.7.2.682", stable: true, recommended: false, supported: false }];
    commandMock.mockImplementation(async (name) => name === "get_resource_context" ? { gameVersion: "1.5.1" } : name === "list_loader_versions" ? versions : null);
    await render(false, { ...instance, loader: "vanilla", loaderVersion: "" });
    await act(async () => buttons().find((button) => button.textContent === "Change loader")!.click());
    await act(async () => buttons().find((button) => button.textContent === "Forge")!.click());
    const select = container.querySelector<HTMLButtonElement>("#instance-loader-version")!;
    expect(select.textContent).toBe("No loader versions available");
    expect(buttons().find((button) => button.textContent === "Apply change")!.disabled).toBe(true);
    await act(async () => select.click());
    const old = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((option) => option.dataset.value === "7.7.2.682")!;
    expect(old.getAttribute("aria-disabled")).toBe("true");
    expect(old.textContent).toBe("7.7.2.682Not supported");
  });
});
