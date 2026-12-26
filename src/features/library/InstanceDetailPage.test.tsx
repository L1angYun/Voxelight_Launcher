// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Instance } from "../../lib/launcher";
import { ConfirmContext } from "../../components/ui/ConfirmDialog";
import { InstanceDetailPage, type InstanceDetailPageProps } from "./InstanceDetailPage";
import { createInstanceDiscardGuard, InstanceDiscardGuardContext, type InstanceDiscardGuard } from "./instanceDiscardGuard";

const read = (name: string) => readFileSync(join(process.cwd(), "src/features/library", name), "utf8");
const detailCss = read("instance-detail.css");
const tabCss = read("instance-tab-strip.css");
const rule = (css: string, selector: string) => {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?:^|[\\s,}])${escaped}\\s*\\{([^}]*)\\}`, "m").exec(css)?.[1] ?? "";
};

const session = { running: [] as { instanceId: string; gameId: string }[], last: "previous" };
const notify = vi.fn();
const refresh = vi.fn(async () => false);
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
    config: { ...defaults, gameDirectory: "C:\\Games\\Main" },
    refresh,
    logs: [],
    running: session.running,
    lastGameId: () => session.last,
    activeAccount: { username: "Aurora" },
  }),
}));
vi.mock("../../components/ui/ToastProvider", async (original) => ({
  ...(await original<typeof import("../../components/ui/ToastProvider")>()),
  useToast: () => ({ notify }),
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
    createElement(ConfirmContext.Provider, { value: async () => true },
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
    }))))));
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
  session.running = [];
  session.last = "previous";
  commandMock.mockReset();
  onBack.mockReset();
  refresh.mockClear();
  notify.mockClear();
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

  it("keeps a single height glide around changing tabs on the full page only", async () => {
    await render("page");
    const frame = container.querySelector(".vx-detail-workspace.vx-size-glide");
    expect(frame).not.toBeNull();
    expect(frame?.classList.contains("vx-panel")).toBe(true);
    expect(frame?.querySelector('[role="tabpanel"]')?.getAttribute("aria-labelledby")).toBe("instance-tab-overview");
    await act(async () => container.querySelector<HTMLButtonElement>("#instance-tab-logs")!.click());
    expect(container.querySelector(".vx-detail-workspace")).toBe(frame);
    expect(frame?.querySelector('[role="tabpanel"]')?.getAttribute("aria-labelledby")).toBe("instance-tab-logs");
    await render("drawer");
    const drawerWorkspace = container.querySelector('.vx-detail-workspace[role="tabpanel"]');
    expect(drawerWorkspace).not.toBeNull();
    expect(drawerWorkspace?.classList.contains("vx-panel")).toBe(false);
    expect(container.querySelector(".vx-detail-workspace.vx-size-glide")).toBeNull();
  });

  it("Aurora lists backups only on demand and ignores a late answer for another instance", async () => {
    const pending = holdCommand("list_instance_backups");
    await render();
    const open = () => [...container.querySelectorAll<HTMLButtonElement>(".vx-overview__operations button")]
      .find(button => button.textContent === "Backups and restore")!;
    expect(pending).toHaveLength(0);
    await act(async () => open().click());
    expect(pending).toHaveLength(1);
    expect(dialogButton("Restore backup").disabled).toBe(true);
    await render("drawer", false, second);
    expect(pending).toHaveLength(1);
    await act(async () => open().click());
    expect(pending).toHaveLength(2);
    await act(async () => pending[1]({ backups: [], warnings: [], recovery: null }));
    await act(async () => pending[0]({ backups: [], warnings: [{ fileName: "Aurora-stale.zip", reason: "invalid" }], recovery: null }));
    expect(document.querySelector("dialog[open]")?.textContent).not.toContain("Aurora-stale.zip");
    expect(commandMock).not.toHaveBeenCalledWith("backup_instance", expect.anything());
  });

  it.each(["running", "shared"])("Aurora allows inspection but prevents writes for a %s instance", async state => {
    await render("drawer", false, { ...instance, name: "Aurora", isolated: state !== "shared" }, { running: state === "running" });
    await openMore("Backups and restore");
    expect(dialogButton("Create backup").disabled).toBe(true);
    expect(dialogButton("Restore backup").disabled).toBe(true);
    expect(document.querySelector("dialog[open]")?.textContent).toContain(state === "running" ? "Stop the game" : "dedicated game directory");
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
  it("opens the active root for an old instance without a game folder", async () => {
    await render("page", false, { ...instance, kind: "managed", gameFolder: "" });
    const link = container.querySelector<HTMLButtonElement>(".vx-facts .vx-detail-link")!;
    expect(link.textContent).toBe("Main");
    expect(container.querySelector(".vx-detail-header__folder")?.textContent).toBe("Main");
    await act(async () => link.click());
    expect(commandMock).toHaveBeenCalledWith("open_game_folder", { path: "C:\\Games\\Main" });
    await openMore("Open folder");
    expect(commandMock).toHaveBeenCalledWith("open_folder", { kind: "instance", instanceId: instance.id });
  });

  it("closes a deleted instance before attempting a retryable launcher refresh", async () => {
    const onChanged = vi.fn(async () => { throw new Error("Read failed"); });
    await render("page", false, instance, { onChanged });
    await openMore("Delete instance folder");
    await act(async () => document.querySelector<HTMLButtonElement>("[data-delete-recycle]")!.click());
    expect(onBack).toHaveBeenCalledOnce();
    expect(refresh).toHaveBeenCalledOnce();
    expect(onBack).toHaveBeenCalledBefore(refresh);
    expect(onChanged).not.toHaveBeenCalled();
    expect(document.querySelector("dialog[open]")).toBeNull();
  });

  it("shares one pending copy across both controls for the same instance", async () => {
    const answers = holdCommand("copy_instance");
    await render();
    const copy = [...container.querySelectorAll("button")].find((item) => item.textContent === "Copy instance")!;
    await act(async () => { copy.click(); copy.click(); });
    expect(answers).toHaveLength(1);
    expect(copy.disabled).toBe(true);
    await openMore("Copy instance");
    expect(answers).toHaveLength(1);
    expect(document.querySelector<HTMLButtonElement>('.vx-menu__item:disabled')?.textContent).toBe("Copy instance");
    await act(async () => answers[0](null));
    expect(copy.disabled).toBe(false);
  });

  it("keeps a pending backup when a drawer is replaced by a full page", async () => {
    const answers = holdCommand("backup_instance");
    await render();
    await openMore("Backups and restore");
    await act(async () => dialogButton("Create backup").click());
    await act(async () => root.render(null));
    await render("page");
    await openMore("Backups and restore");
    expect(dialogButton("Create backup").disabled).toBe(true);
    await act(async () => dialogButton("Create backup").click());
    expect(answers).toHaveLength(1);
    const reads = () => commandMock.mock.calls.filter(([name]) => name === "list_instance_backups").length;
    const before = reads();
    await act(async () => answers[0](null));
    expect(dialogButton("Create backup").disabled).toBe(false);
    expect(reads()).toBeGreaterThan(before);
  });

  it.each([
    ["backup.restoreRecoveryRequired", "recovery action"],
    ["backup.restoreRolledBack", "original directory was restored"],
  ])("reports a late %s for the original instance without opening another's backups", async (code, reason) => {
    let fail!: (error: unknown) => void;
    commandMock.mockImplementation(async (name) => {
      if (name === "list_instance_backups") return { backups: [], warnings: [], recovery: null };
      if (name === "check_modpack_update") return {
        managed: true, current: { versionId: "v1", versionNumber: "1.0" }, includeOptional: false,
        newer: [{ id: "v2", name: "Release", versionNumber: "2.0", gameVersions: ["1.21.1"], loaders: ["fabric"] }],
      };
      if (name === "plan_modpack_update") return {
        from: { versionId: "v1", versionNumber: "1.0" }, to: { versionId: "v2", versionNumber: "2.0" },
        conflicts: [], droppedIntents: [], kept: [], optionalRemoved: [], skipped: [], downloadBytes: 1, includeOptional: false, fingerprint: "f",
      };
      if (name === "apply_modpack_update") return new Promise((_, reject) => { fail = reject; });
      return null;
    });
    await render();
    for (const label of ["Show update plan", "Apply update"]) {
      await act(async () => [...container.querySelectorAll("button")].find((button) => button.textContent === label)!.click());
    }
    await render("drawer", false, second);
    await act(async () => fail({ code, params: { kind: "packUpdate" } }));
    expect(document.querySelector("dialog[open]")).toBeNull();
    expect(notify.mock.lastCall?.[0].message).toContain(instance.name);
    expect(notify.mock.lastCall?.[0].message).toContain(reason);
  });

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
    const onDeleted = vi.fn();
    await render("drawer", false, instance, { onDeleted });
    await openMore("Delete instance folder");
    await act(async () => document.querySelector<HTMLButtonElement>("[data-delete-recycle]")!.click());
    await render("drawer", false, second);
    await act(async () => answers[0](null));
    expect(onBack).not.toHaveBeenCalled();
    expect(onDeleted).not.toHaveBeenCalled();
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
  it("keeps the focus when a control inside one section opens another", async () => {
    await render("drawer", false, { ...instance, loader: "vanilla", loaderVersion: "" }, { tabRequest: { tab: "content", id: 1 } });
    const kind = container.querySelector<HTMLButtonElement>('#instance-detail-panel [role="combobox"]')!;
    Object.defineProperty(kind, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(300, 200, 160, 32) });
    await act(async () => kind.click());
    await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="mod"]')!.click());
    const change = [...container.querySelectorAll<HTMLButtonElement>("#instance-detail-panel .vx-notice button")].at(-1)!;
    change.focus();
    await act(async () => change.click());
    expect(selectedTab()).toBe("instance-tab-settings");
    expect(document.activeElement?.id).toBe("instance-tab-settings");
  });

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

  it("forgets the crash report when the player stays with unsaved settings", async () => {
    const guard = createInstanceDiscardGuard();
    await render("drawer", false, instance, { guard, tabRequest: { tab: "settings", id: 1 } });
    const answer = { allowed: false };
    guard.register({ dirty: () => true, confirm: async () => answer.allowed });
    await render("drawer", false, instance, { guard, tabRequest: { tab: "logs", id: 2, report: true } });
    expect(selectedTab()).toBe("instance-tab-settings");
    answer.allowed = true;
    await act(async () => container.querySelector<HTMLButtonElement>("#instance-tab-logs")!.click());
    expect(selectedTab()).toBe("instance-tab-logs");
    expect(commandMock.mock.calls.filter(([name]) => name === "diagnose_instance")).toHaveLength(0);
  });

  it("takes a crash report that is still on its way to the full page, once", async () => {
    const answers = holdCommand("diagnose_instance");
    const onOpenFullPage = vi.fn();
    await render("drawer", false, instance, { tabRequest: { tab: "logs", id: 3, report: true }, onOpenFullPage });
    const expand = () => act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Open full page"]')!.click());
    await expand();
    await act(async () => answers[0](null));
    await expand();
    expect(onOpenFullPage.mock.calls).toEqual([["logs", { id: 3, gameId: "previous" }], ["logs", undefined]]);
  });

  it.each([false, true])("cancels Aurora's pending report on restart before expansion (deferred %s)", async (deferred) => {
    const answers = holdCommand("diagnose_instance");
    const onOpenFullPage = vi.fn();
    const props = { tabRequest: { tab: "logs", id: 4, report: true }, onOpenFullPage } as const;
    await render("drawer", deferred, instance, props);
    // Even a start and exit between renders changes which run owns the log.
    if (deferred) session.last = "next";
    else session.running = [{ instanceId: instance.id, gameId: "next" }];
    await render("drawer", false, instance, props);
    await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Open full page"]')!.click());
    expect(onOpenFullPage.mock.calls).toEqual([["logs", undefined]]);
    expect(answers).toHaveLength(deferred ? 0 : 1);
    if (!deferred) {
      await render("drawer", false, instance, { ...props, tabRequest: { ...props.tabRequest, id: 5 } });
      await act(async () => answers[0]({ kind: "mods", topic: "mods", excerpt: "old", reviewHash: "old" }));
      expect(document.querySelector("dialog[open]")).toBeNull();
      await act(async () => answers[1]({ kind: "mods", topic: "mods", excerpt: "new run", reviewHash: "new" }));
      expect(document.querySelector("dialog[open]")?.textContent).toContain("new run");
    }
  });

  it("does not hand a crash report over to the next instance", async () => {
    const tabRequest = { tab: "logs", id: 1, report: true } as const;
    await render("drawer", false, instance, { tabRequest, deferContent: true });
    await render("drawer", false, { ...instance, id: "next-instance" }, { tabRequest });
    expect(selectedTab()).toBe("instance-tab-logs");
    expect(commandMock.mock.calls.filter(([name]) => name === "diagnose_instance")).toHaveLength(0);
  });
});
