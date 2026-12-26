// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Instance } from "../../lib/launcher";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { InstanceOverview } from "./InstanceOverview";

const commandMock = vi.mocked(command);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let root: Root;
let container: HTMLDivElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({
    config: { ...defaults, memoryMode: "manual", maxMemoryMb: 1024, javaPath: "" },
    activeAccount: { username: "Aurora" },
    run: (_key: string, action: () => Promise<unknown>) => action(),
  }),
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const today = new Date();
const playDay = `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(2, "0")}-${String(today.getDate()).padStart(2, "0")}`;
const instance: Instance = {
  id: "fixture-modpack",
  name: "Modpack fixture",
  versionId: "1.21.1",
  gameDirectory: "C:\\SyntheticFixture\\modpack",
  createdAt: "2026-10-25T08:00:00Z",
  category: "",
  notes: "",
  totalPlayTime: 3600,
  playDays: { [playDay]: 3600 },
  loader: "fabric",
  loaderVersion: "0.16.9",
  maxMemoryMb: 1024,
  memoryMode: "manual",
};

async function render(row: Instance = instance) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock },
      createElement(InstanceOverview, {
        instance: row,
        onChanged: vi.fn(async () => {}),
        onRequestBackup: vi.fn(),
        onOpenBackups: vi.fn(),
        onOpenSettings: vi.fn(),
      })))));
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  commandMock.mockReset();
  confirmMock.mockReset();
  commandMock.mockImplementation(async () => null);
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    value: function () { this.open = true; },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    value: function () { this.open = false; this.dispatchEvent(new Event("close")); },
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("instance overview", () => {
  it("uses two wells with no nested card or per-fact box", async () => {
    await render();
    expect(container.querySelectorAll(".vx-well")).toHaveLength(2);
    expect(container.querySelector(".vx-well .vx-panel")).toBeNull();
    expect(container.querySelector(".vx-well .vx-card")).toBeNull();
    // Four facts plus the last eight weeks for a recently played instance.
    expect(container.querySelectorAll(".vx-facts > div")).toHaveLength(5);
    expect(container.querySelector(".vx-facts > div")?.getAttribute("style")).toBeNull();
    expect(container.querySelectorAll(".vx-preflight__item")).toHaveLength(4);
    expect(container.querySelector(".vx-overview__operations")?.querySelectorAll(".vx-action-row .vx-button")).toHaveLength(4);
  });

  it("Aurora keeps runtime details in preflight and backup access among peer actions", async () => {
    await render({ ...instance, name: "Aurora", kind: "version", isolated: false });
    const facts = container.querySelector(".vx-facts")!;
    expect(facts.textContent).toContain("Shared");
    expect(facts.textContent).not.toMatch(/Java|Memory/);
    const labels = [...container.querySelectorAll(".vx-preflight__label")].map(item => item.textContent);
    expect(labels.filter(label => label === "Memory" || label === "Java")).toHaveLength(2);
    const peers = container.querySelectorAll(".vx-overview__operations .vx-button--secondary");
    expect(peers).toHaveLength(4);
    expect([...peers].filter(button => button.textContent === "Backups and restore")).toHaveLength(1);
  });

  it("shows a Fix action only for a failing preflight check", async () => {
    await render();
    const memory = [...container.querySelectorAll<HTMLElement>(".vx-preflight__item")]
      .find((item) => item.querySelector(".vx-preflight__label")?.textContent === "Memory")!;
    expect(memory.dataset.status).toBe("warn");
    expect(memory.querySelector(".vx-preflight__fix")?.textContent).toBe("Fix");
  });

  it("resets Aurora export options when switching instances", async () => {
    await render();
    const open = () => act(async () => [...container.querySelectorAll("button")].find(b => b.textContent === "Export")!.click());
    const first = () => document.querySelector<HTMLInputElement>('dialog[open] input[type="checkbox"]')!;
    await open();
    await act(async () => first().click());
    expect(first().checked).toBe(true);
    await render({ ...instance, id: "Aurora-two" });
    if (!first()) await open();
    expect(first().checked).toBe(false);
  });

  it("opens the export options dialog with the five share choices and a 480 px cap", async () => {
    await render();
    const exportButton = [...container.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Export")!;
    await act(async () => exportButton.click());
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    expect(dialog).not.toBeNull();
    expect(dialog.querySelectorAll('input[type="checkbox"]')).toHaveLength(4);
    expect(dialog.querySelector(".vx-export-pack legend")?.textContent).toBe("Include in the Modrinth modpack");
    expect(dialog.classList.contains("vx-detail-export-dialog")).toBe(true);
  });

  it("closes Export after a personal backup, restores focus and announces completion", async () => {
    commandMock.mockImplementation(async name => name === "choose_launcher_path" ? ["C:\\backup.zip"] : null);
    await render();
    const opener = [...container.querySelectorAll("button")].find(button => button.textContent === "Export")!;
    opener.focus();
    await act(async () => opener.click());
    const backup = [...container.querySelectorAll<HTMLButtonElement>("dialog[open] button")]
      .find(button => button.textContent === "Export personal backup")!;
    await act(async () => backup.click());
    expect(commandMock).toHaveBeenCalledWith("export_instance_zip", { instanceId: instance.id, outputPath: "C:\\backup.zip" });
    expect(container.querySelector("dialog[open]")).toBeNull();
    expect(document.activeElement).toBe(opener);
    expect(container.querySelector('.vx-overview__operations [role="status"]')?.textContent).toContain("Export complete.");
  });

  it("gives the last eight weeks a fact of their own, with the chart beside its total", async () => {
    await render();
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-facts > div")];
    const recent = rows.find((cell) => cell.querySelector(".vx-play-weeks"))!;
    // The chart is captioned: what span it covers, and the play time in it.
    expect(recent.querySelector("dt")?.textContent).toBe("Last 8 weeks");
    expect([...recent.querySelectorAll("dd")].map((value) => value.textContent)).toEqual(["1 h 0 min", ""]);
    expect(recent.querySelector("dd.vx-overview__weeks > .vx-play-weeks")!.getAttribute("aria-label")).toMatch(/^By week, oldest first: /);
    expect(rows.at(-1)).toBe(recent);
    expect(rows.at(-2)?.querySelector("dt")?.textContent).toBe("Playtime");
  });

  it("names the containing game folder, not the instance subdirectory", async () => {
    await render({
      ...instance,
      gameFolder: "C:\\SyntheticFixture",
      gameDirectory: "C:\\SyntheticFixture\\instances\\fixture-modpack",
    });
    const row = [...container.querySelectorAll<HTMLElement>(".vx-facts > div")]
      .find((cell) => cell.querySelector("dt")?.textContent === "Game folder")!;
    const link = row.querySelector<HTMLElement>(".vx-detail-link")!;
    expect(link.textContent).toBe("SyntheticFixture");
    expect(link.getAttribute("title")).toBe("C:\\SyntheticFixture");
  });
});
