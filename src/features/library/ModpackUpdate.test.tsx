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

async function render() {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock },
      createElement(ModpackUpdate, {
        instance,
        onChanged: vi.fn(async () => {}),
        onBackupsChanged: vi.fn(async () => {}),
        onRecoveryFault: vi.fn(),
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
    expect(buttons().some((button) => button.textContent === "Check updates")).toBe(true);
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
    expect(buttons().some((button) => button.textContent === "Check updates")).toBe(false);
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
    expect(buttons().some((button) => button.textContent === "Check updates")).toBe(true);
  });

  it("keeps a failed check inside a Notice and retries from it", async () => {
    commandMock.mockRejectedValueOnce({ code: "modpack.planChanged" });
    await render();
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelector(".vx-notice--danger")).not.toBeNull();
    expect(container.querySelector(".vx-notice--danger button")?.textContent).toBe("Retry");
    expect(container.querySelector(".vx-card")).toBeNull();
  });
});
