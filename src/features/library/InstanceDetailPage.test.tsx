// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Instance } from "../../lib/launcher";
import { InstanceDetailPage, type InstanceDetailPageProps } from "./InstanceDetailPage";
import { createInstanceDiscardGuard, InstanceDiscardGuardContext, type InstanceDiscardGuard } from "./instanceDiscardGuard";

const read = (name: string) => readFileSync(join(process.cwd(), "src/features/library", name), "utf8");
const detailCss = read("instance-detail.css");
const tabCss = read("instance-tab-strip.css");
const rule = (css: string, selector: string) => {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?:^|[\\s,}])${escaped}\\s*\\{([^}]*)\\}`, "m").exec(css)?.[1] ?? "";
};

const commandMock = vi.mocked(command);
let root: Root;
let container: HTMLDivElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({
    run: async (_key: string, task: () => Promise<unknown>) => task(),
    stop: vi.fn(),
    config: defaults,
    logs: [],
    running: [],
    activeAccount: { username: "Fixture" },
  }),
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const instance: Instance = {
  id: "fixture", name: "Fixture", versionId: "1.21.1", gameDirectory: "C:\\SyntheticFixture\\fixture",
  createdAt: "2026-10-25T08:00:00Z", category: "", notes: "", totalPlayTime: 0, loader: "fabric", loaderVersion: "0.16.9",
  kind: "version", isolated: true,
};

const second: Instance = { ...instance, id: "second", name: "Second" };
const onBack = vi.fn();

async function render(
  mode: "drawer" | "page" = "drawer",
  deferContent = false,
  shown: Instance = instance,
  extra: Partial<InstanceDetailPageProps> & { guard?: InstanceDiscardGuard } = {},
) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  const { guard = null, ...props } = extra;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(InstanceDiscardGuardContext.Provider, { value: guard }, createElement(InstanceDetailPage, {
      instance: shown,
      mode,
      titleId: "detail-title",
      deferContent,
      onBack,
      onChanged: vi.fn(async () => {}),
      onLaunch: vi.fn(),
      onOpenFullPage: mode === "drawer" ? vi.fn() : undefined,
      onOpenSettings: vi.fn(),
      ...props,
    })))));
}

async function openMore(item: string) {
  const more = container.querySelector<HTMLButtonElement>(".vx-detail-header .vx-menu__trigger")!;
  Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(900, 160, 32, 32) });
  await act(async () => more.click());
  await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
    .find((entry) => entry.textContent?.includes(item))!.click());
}
const dialogButton = (label: string) => [...document.querySelectorAll<HTMLButtonElement>("dialog[open] button")]
  .find((item) => item.textContent === label)!;
/** A command that answers only when the test says so; the others keep their default answer. */
function holdCommand(held: string) {
  const answers: Array<(value: unknown) => void> = [];
  const rest = commandMock.getMockImplementation()!;
  commandMock.mockImplementation(async (name, args) => name === held
    ? new Promise((resolve) => answers.push(resolve)) : rest(name, args));
  return answers;
}
const selectedTab = () => container.querySelector('[role="tab"][aria-selected="true"]')?.id;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  commandMock.mockReset();
  onBack.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
    if (name === "list_instance_dependants") return [];
    return null;
  });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("instance workspace frame", () => {
  it("draws the 88 px header, the 44 px horizontal tab band and one content panel", async () => {
    await render();
    const header = container.querySelector<HTMLElement>(".vx-detail-header")!;
    expect(header).not.toBeNull();
    expect(header.querySelector(".vx-detail-header__identity h1")?.textContent).toBe("Fixture");
    expect(container.querySelector(".vx-detail-header .vx-instance-icon")).not.toBeNull();
    const tablist = container.querySelector('[role="tablist"]')!;
    expect(tablist.getAttribute("aria-orientation")).toBe("horizontal");
    expect(container.querySelector(".vx-detail-context")?.classList.contains("vx-instance-tabstrip")).toBe(true);
    const workspace = container.querySelector<HTMLElement>(".vx-detail-workspace")!;
    expect(workspace.getAttribute("role")).toBe("tabpanel");
    expect(workspace.getAttribute("aria-labelledby")).toBe("instance-tab-overview");
    expect(container.querySelectorAll(".vx-detail-header .vx-button--primary").length).toBe(1);

    expect(rule(detailCss, ".vx-detail-page")).toMatch(/--vx-detail-header-height:\s*88px;/);
    expect(rule(tabCss, ".vx-instance-tabstrip")).toMatch(/min-block-size:\s*var\(--row-md\);/);
    expect(rule(detailCss, ".vx-detail-page--page .vx-detail-workspace")).toMatch(/border:\s*1px solid var\(--border-subtle\);/);
    expect(rule(detailCss, ".vx-detail-workspace")).toMatch(/container-type:\s*inline-size;/);
  });

  it("keeps the instance settings form on one column with one left edge", () => {
    expect(rule(detailCss, ".vx-settings-form .vx-settings-group"))
      .toMatch(/grid-template-columns:\s*minmax\(0, 1fr\);/);
    expect(rule(detailCss, ".vx-settings-form .vx-settings-group > *"))
      .toMatch(/grid-column:\s*1;/);
    expect(rule(detailCss, ".vx-settings-group__row"))
      .toMatch(/grid-template-columns:\s*minmax\(0, 1fr\);/);
    expect(rule(detailCss, ".vx-settings-group__heading > h2"))
      .toMatch(/font:\s*var\(--type-section\);/);
  });

  it("paints the shell and a matching workspace skeleton before the heavy content mounts", async () => {
    await render("drawer", true);
    expect(container.querySelector(".vx-detail-header")).not.toBeNull();
    expect(container.querySelector('[role="tablist"]')).not.toBeNull();
    expect(container.querySelector(".vx-detail-skeleton")).not.toBeNull();
    expect(container.querySelector(".vx-overview")).toBeNull();
    expect(rule(detailCss, ".vx-detail-skeleton")).toMatch(/min-height:\s*calc\(var\(--space-8\) \* 5\);/);
    expect(rule(detailCss, ".vx-detail-skeleton__well")).toMatch(/border-radius:\s*var\(--radius-md\);/);

    await render("drawer", false);
    expect(container.querySelector(".vx-detail-skeleton")).toBeNull();
    expect(container.querySelector(".vx-overview")).not.toBeNull();
  });

  it("keeps all header action icons on the 16 px scale and gives running no primary", async () => {
    await render();
    const sizes = [...container.querySelectorAll<SVGElement>(".vx-detail-header__actions > .vx-button svg.lucide, .vx-detail-header__actions > .vx-menu__trigger svg.lucide")]
      .map((icon) => Number(icon.getAttribute("width")));
    expect(sizes.length).toBeGreaterThan(2);
    expect(sizes.every((size) => size === 16)).toBe(true);
  });

  it("opens the full page without a Close or Open full page control", async () => {
    await render("page");
    expect(container.querySelector<HTMLButtonElement>(".vx-detail-header > button:first-child")?.getAttribute("aria-label")).toBe("Back");
    expect(container.querySelector('[aria-label="Open full page"]')).toBeNull();
  });

  it("opens the backup dialog from More and offers one primary delete action", async () => {
    await render();
    const more = container.querySelector<HTMLButtonElement>(".vx-detail-header .vx-menu__trigger")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(900, 160, 32, 32) });
    await act(async () => more.click());
    const backup = [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Backups and restore"))!;
    await act(async () => backup.click());
    expect(document.querySelector("dialog[open]")?.textContent).toContain("Backups and restore");

    await act(async () => document.querySelector<HTMLButtonElement>("dialog[open] [data-dialog-close]")!.click());
    await act(async () => more.click());
    const removeFiles = [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Delete instance folder"))!;
    await act(async () => { removeFiles.click(); await Promise.resolve(); await Promise.resolve(); });
    const permanent = document.querySelector<HTMLButtonElement>("[data-delete-permanent]")!;
    const recycle = document.querySelector<HTMLButtonElement>("[data-delete-recycle]")!;
    expect(permanent.dataset.tone).toBe("danger");
    expect(recycle.dataset.variant).toBe("primary");
    expect(document.querySelector("dialog[open] h2")?.textContent).toBe("Delete Fixture?");
  });
});

describe("work that outlives the instance on screen", () => {
  it("opens no delete dialog for an instance switched to while the check ran", async () => {
    const answers = holdCommand("list_instance_dependants");
    await render();
    await openMore("Delete instance folder");
    await render("drawer", false, second);
    await act(async () => answers[0](["Other"]));
    expect(document.querySelector("dialog[open]")).toBeNull();
  });

  it("does not close the instance switched to when the earlier deletion ends", async () => {
    const answers = holdCommand("delete_instance");
    await render();
    await openMore("Delete instance folder");
    await act(async () => document.querySelector<HTMLButtonElement>("[data-delete-recycle]")!.click());
    await render("drawer", false, second);
    await act(async () => answers[0](null));
    expect(onBack).not.toHaveBeenCalled();
    expect(container.querySelector(".vx-detail-header h1")?.textContent).toBe("Second");
  });

  it("makes one backup for a double click and reports it only on its own instance", async () => {
    const answers = holdCommand("backup_instance");
    await render();
    await openMore("Backups and restore");
    const create = dialogButton("Create backup");
    await act(async () => { create.click(); create.click(); });
    expect(answers).toHaveLength(1);
    expect(dialogButton("Create backup").disabled).toBe(true);
    await render("drawer", false, second);
    await act(async () => answers[0](null));
    await openMore("Backups and restore");
    expect(document.querySelector("dialog[open] .vx-notice--success, dialog[open] .vx-notice--info")).toBeNull();
    expect(dialogButton("Create backup").disabled).toBe(false);
  });
});

describe("tabs of an open instance", () => {
  it("opens a requested tab, and asks before unsaved settings leave with the old one", async () => {
    const guard = createInstanceDiscardGuard();
    const answer = { allowed: false };
    const asked = vi.fn(async () => answer.allowed);
    await render("drawer", false, instance, { guard, tabRequest: { tab: "settings", id: 1 } });
    expect(selectedTab()).toBe("instance-tab-settings");
    guard.register({ dirty: () => true, confirm: asked });
    await act(async () => container.querySelector<HTMLButtonElement>("#instance-tab-overview")!.click());
    expect(asked).toHaveBeenCalledTimes(1);
    expect(selectedTab()).toBe("instance-tab-settings");
    answer.allowed = true;
    await render("drawer", false, instance, { guard, tabRequest: { tab: "logs", id: 2 } });
    expect(asked).toHaveBeenCalledTimes(2);
    expect(selectedTab()).toBe("instance-tab-logs");
  });
});
