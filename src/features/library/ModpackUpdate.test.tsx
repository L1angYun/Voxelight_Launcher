// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command, type Instance } from "../../lib/launcher";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { ModpackUpdate } from "./ModpackUpdate";

const commandMock = vi.mocked(command);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let root: Root;
let container: HTMLDivElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const instance: Instance = {
  id: "fixture", name: "Fixture", versionId: "1.21.1", gameDirectory: "C:\\Fixture",
  createdAt: "2026-01-01T00:00:00Z", category: "", notes: "", totalPlayTime: 0,
  loader: "fabric", loaderVersion: "0.16.9",
};

const onChanged = vi.fn(async () => {});
const onBackupsChanged = vi.fn(async () => {});
const onRecoveryFault = vi.fn();

async function render() {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock },
      createElement(ModpackUpdate, {
        instance,
        onChanged,
        onBackupsChanged,
        onRecoveryFault,
      })))));
}

const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  commandMock.mockReset();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("modpack card", () => {
  it("checks once on mount and asks for a check before claiming anything", async () => {
    await render();
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelector(".vx-modpack__hint")?.textContent).toBe("Check whether a modpack manages this instance.");
    expect(container.querySelector(".vx-card")).toBeNull();
    expect(buttons().some((button) => button.textContent === "Check for updates")).toBe(true);
  });

  it("collapses an unmanaged instance to one line after the automatic check", async () => {
    commandMock.mockResolvedValue({ managed: false, reason: "noLock", newer: [], currentMissing: false, includeOptional: false });
    await render();
    await act(async () => { await Promise.resolve(); });
    const line = container.querySelector<HTMLElement>(".vx-modpack__line")!;
    expect(line.textContent).toBe("Not managed by a modpack.");
    expect(line.getAttribute("title")).toContain("no online modpack lock file");
    expect(container.querySelector(".vx-card")).toBeNull();
    expect(container.querySelector("h2")).toBeNull();
    expect(buttons().some((button) => button.textContent === "Check for updates")).toBe(false);
  });

  it("puts a managed lock on one card with its version and update count", async () => {
    commandMock.mockResolvedValue({
      managed: true,
      current: { versionId: "v1", versionNumber: "1.2.3" },
      newer: [{ id: "v2", name: "Release", versionNumber: "1.3.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01T00:00:00Z" }],
      currentMissing: false,
      includeOptional: false,
    });
    await render();
    await act(async () => { await Promise.resolve(); });
    const card = container.querySelector(".vx-card")!;
    expect(card.textContent).toContain("Modpack 1.2.3");
    expect(card.textContent).toContain("1 update");
    expect(card.querySelectorAll("h2")).toHaveLength(0);
    expect(container.querySelector(".vx-modpack h2")?.textContent).toBe("Modpack update");
    expect(buttons().some((button) => button.textContent === "Check for updates")).toBe(true);
  });

  it("keeps a failed check inside a Notice and retries from it", async () => {
    commandMock.mockRejectedValueOnce({ code: "modpack.planChanged" });
    await render();
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelector(".vx-notice--danger")).not.toBeNull();
    expect(container.querySelector(".vx-notice--danger button")?.textContent).toBe("Retry");
    expect(container.querySelector(".vx-card")).toBeNull();
  });

  it("updates counts and download size as conflict choices change", async () => {
    commandMock.mockResolvedValueOnce({
      managed: true, current: { versionId: "v1", versionNumber: "1.0" }, currentMissing: false, includeOptional: false,
      newer: [{ id: "v2", versionNumber: "2.0", datePublished: "2026-01-01T00:00:00Z" }],
    }).mockResolvedValueOnce({
      from: { versionId: "v1", versionNumber: "1.0" }, to: { versionId: "v2", versionNumber: "2.0" },
      add: 1, replace: 0, remove: 0, unchanged: 4, downloadBytes: 1024,
      conflicts: [
        { path: "mods/a.jar", reason: "userModified", action: "replace", downloadBytes: 2048 },
        { path: "mods/b.jar", reason: "userDeleted", action: "add", downloadBytes: 4096 },
        { path: "mods/c.jar", reason: "userModifiedRemovedUpstream", action: "remove", downloadBytes: 0 },
      ],
      droppedIntents: [], kept: [], optionalRemoved: [], skipped: [], includeOptional: false, fingerprint: "f",
    });
    await render();
    await act(async () => buttons().find((button) => button.textContent === "Show update plan")!.click());
    const plan = container.querySelector("[data-update-plan]")!;
    const toggle = async (path: string) => act(async () => plan.querySelector<HTMLInputElement>(`[data-conflict-path="${path}"]`)!.click());
    expect(plan.textContent).toContain("Added: 1, Replaced: 0, Removed: 0, Unchanged: 4");
    expect(plan.textContent).toContain("Download size: 1 KiB");
    await toggle("mods/a.jar");
    expect(plan.textContent).toContain("Added: 1, Replaced: 1, Removed: 0, Unchanged: 4");
    expect(plan.textContent).toContain("Download size: 3 KiB");
    await toggle("mods/b.jar");
    await toggle("mods/c.jar");
    expect(plan.textContent).toContain("Added: 2, Replaced: 1, Removed: 1, Unchanged: 4");
    expect(plan.textContent).toContain("Download size: 7 KiB");
    await toggle("mods/a.jar");
    expect(plan.textContent).toContain("Added: 2, Replaced: 0, Removed: 1, Unchanged: 4");
    expect(plan.textContent).toContain("Download size: 5 KiB");
  });

  it.each([
    ["backup.restoreRecoveryRequired", ["backups", "recovery"]],
    ["modpack.planChanged", ["backups"]],
  ] as const)("rereads backups after %s before any recovery", async (code, expected) => {
    commandMock.mockImplementation(async (name) => {
      if (name === "check_modpack_update") return {
        managed: true, current: { versionId: "v1", versionNumber: "1.2.3" }, currentMissing: false, includeOptional: false,
        newer: [{ id: "v2", name: "Release", versionNumber: "1.3.0", gameVersions: ["1.21.1"], loaders: ["fabric"], datePublished: "2026-01-01T00:00:00Z" }],
      };
      if (name === "plan_modpack_update") return {
        from: { versionId: "v1", versionNumber: "1.2.3" }, to: { versionId: "v2", versionNumber: "1.3.0" },
        add: 1, replace: 0, remove: 0, unchanged: 0, conflicts: [], droppedIntents: [], kept: [], optionalRemoved: [],
        skipped: [], dependencyChange: null, downloadBytes: 1, includeOptional: false, fingerprint: "f",
      };
      if (name === "apply_modpack_update") throw { code, params: { kind: "packUpdate" } };
      return null;
    });
    const order: string[] = [];
    onBackupsChanged.mockImplementation(async () => { await Promise.resolve(); order.push("backups"); });
    onRecoveryFault.mockImplementation(() => order.push("recovery"));
    await render();
    await act(async () => { await Promise.resolve(); });
    const press = async (label: string) => act(async () => {
      buttons().find((button) => button.textContent === label)!.click();
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    await press("Show update plan");
    await press("Apply update");
    expect(order).toEqual(expected);
  });
});
