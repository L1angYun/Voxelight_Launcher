// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command } from "../../lib/launcher";
import { InstanceLogs } from "./InstanceLogs";

const css = readFileSync(join(process.cwd(), "src/features/library/game-log.css"), "utf8");
const commandMock = vi.mocked(command);
let root: Root;
let container: HTMLDivElement;

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  desktop: true,
  command: vi.fn(),
}));
const lumen = vi.hoisted(() => ({ configured: false, openLumen: vi.fn() }));
vi.mock("../../app/controller/LumenProvider", () => ({ useLumen: () => lumen }));
const launcher = vi.hoisted(() => ({
  running: [] as { gameId: string; instanceId: string }[],
  last: undefined as string | undefined,
  run: vi.fn(async (_key: string, action: () => Promise<unknown>) => action().catch(() => undefined)),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => ({ data: { instances: [{ id: "fixture", name: "Aurora" }] }, running: launcher.running, lastGameId: () => launcher.last, run: launcher.run }) }));
vi.mock("../../lib/nativePaths", () => ({ pickLauncherPath: vi.fn(async () => "C:\\out\\report.txt") }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const lines = Array.from({ length: 24 }, (_, index) => ({
  time: `12:00:${String(index).padStart(2, "0")}`,
  thread: "Render thread",
  level: index % 3 === 0 ? "error" : index % 3 === 1 ? "warn" : "info",
  message: `Fixture line ${index + 1}`,
}));

async function render(props: { report?: number; onReportTaken?: (report: number) => void } = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n },
      createElement(InstanceLogs, { versionId: "1.21.1", instanceId: "fixture", ...props })));
    await Promise.resolve();
    await Promise.resolve();
  });
}

const skipLine = (node: Element) => [...node.querySelectorAll(".vx-game-log__line")].map((line) => line.textContent);
const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  launcher.running = [];
  launcher.last = undefined;
  lumen.configured = false;
  lumen.openLumen.mockClear();
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => {
    if (name === "read_game_log") return { path: "C:\\Fixture\\logs\\latest.log", lines, truncated: false };
    if (name === "diagnose_instance") return {
      kind: "mods", topic: "mods", excerpt: "Missing dependency", reviewHash: "reviewed-diagnosis",
    };
    return null;
  });
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: vi.fn(async () => {}) },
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

describe("instance logs workspace", () => {
  it("puts search, level counts, copy, folder and analyse in one toolbar", async () => {
    await render();
    const toolbar = container.querySelector<HTMLElement>(".vx-logs__toolbar")!;
    expect(toolbar.querySelector('input[type="search"]')).not.toBeNull();
    expect(toolbar.textContent).toContain("All (24)");
    expect(toolbar.textContent).toContain("Warnings (8)");
    expect(toolbar.textContent).toContain("Errors (8)");
    expect(buttons().some((button) => button.textContent === "Copy log")).toBe(true);
    expect(buttons().some((button) => button.textContent === "Analyze last error")).toBe(true);
  });

  it("lets a slow Aurora log read finish and pauses hidden polls", async () => {
    vi.useFakeTimers();
    launcher.running = [{ gameId: "one", instanceId: "fixture" }];
    let finish!: (value: unknown) => void;
    commandMock.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    const reads = () => commandMock.mock.calls.filter(([name]) => name === "read_game_log").length;
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    try {
      await render();
      await act(async () => vi.advanceTimersByTimeAsync(9000));
      expect(reads()).toBe(1);
      await act(async () => finish({ lines, truncated: false }));
      hidden.mockReturnValue(true);
      await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
      await act(async () => vi.advanceTimersByTimeAsync(9000));
      expect(reads()).toBe(1);
      hidden.mockReturnValue(false);
      await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
      expect(reads()).toBe(2);
    } finally {
      hidden.mockRestore();
      vi.useRealTimers();
    }
  });

  it("refreshes on game ID changes and exit even before the first polling tick", async () => {
    const report = (message: string) => ({ lines: [{ ...lines[0], message }], truncated: false });
    let resolveOld!: (value: unknown) => void;
    commandMock.mockResolvedValueOnce(report("patched hash"))
      .mockReturnValueOnce(new Promise(resolve => { resolveOld = resolve; }))
      .mockResolvedValueOnce(report("second start"))
      .mockResolvedValueOnce(report("stock exit"));
    await render();
    launcher.running = [{ gameId: "one", instanceId: "fixture" }];
    await render();
    expect(container.textContent).not.toContain("patched hash");
    launcher.running = [{ gameId: "two", instanceId: "fixture" }];
    await render();
    expect(container.textContent).toContain("second start");
    launcher.running = [];
    await render();
    await act(async () => resolveOld(report("old response")));
    expect(container.textContent).toContain("stock exit");
    await act(async () => buttons().find(button => button.textContent === "Copy log")!.click());
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(expect.stringContaining("stock exit"));
  });

  it("filters to warnings and copies the whole log", async () => {
    await render();
    const warning = buttons().find((button) => button.textContent === "Warnings (8)")!;
    await act(async () => warning.click());
    const visible = skipLine(container);
    expect(visible).toHaveLength(8);
    expect(visible.every((text) => text?.includes("Fixture line"))).toBe(true);

    await act(async () => buttons().find((button) => button.textContent === "Copy log")!.click());
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(expect.stringContaining("Fixture line 24"));
    expect(container.querySelector(".vx-notice")?.textContent).toBe("Copied");
    vi.mocked(navigator.clipboard.writeText).mockRejectedValueOnce(new Error("denied"));
    await act(async () => buttons().find((button) => button.textContent === "Copy log")!.click());
    expect(container.querySelector(".vx-notice")?.textContent).toContain("the clipboard is unavailable");
  });

  it("draws the log in an own-scroll well with the minimap and the last-line guard", async () => {
    await render();
    expect(container.querySelector(".vx-game-log__lines")?.getAttribute("role")).toBe("log");
    expect(container.querySelector(".vx-log-minimap")).not.toBeNull();
    expect(css).toMatch(/\.vx-game-log__lines \{[^}]*align-content: start;/);
    expect(css).toMatch(/block-size: calc\(100dvh - 360px\);/);
    expect(css).toMatch(/min-block-size: 320px;/);
    expect(css).toMatch(/\.vx-game-log__viewport > \.vx-log-minimap \{[^}]*inline-size: var\(--space-3\);/);
  });

  it("opens the diagnosis and keeps the advice in a dialog", async () => {
    await render();
    await act(async () => {
      buttons().find((button) => button.textContent === "Analyze last error")!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    expect(dialog.textContent).toContain("Mod dependencies or versions do not match");
    expect(dialog.textContent).toContain("Check the Minecraft and loader versions");
  });

  const analyze = () => act(async () => {
    buttons().find((button) => button.textContent === "Analyze last error")!.click();
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
  });
  const openDialog = () => document.querySelector<HTMLDialogElement>("dialog[open]");

  it("repeats an Aurora analysis crossing exit even when the last game ID is unchanged", async () => {
    launcher.last = "Aurora";
    launcher.running = [{ gameId: "Aurora", instanceId: "fixture" }];
    let finish!: (value: unknown) => void;
    let calls = 0;
    commandMock.mockImplementation(async name => {
      if (name !== "diagnose_instance") return { lines, truncated: false };
      if (++calls === 1) return new Promise(resolve => { finish = resolve; });
      return { kind: "mods", topic: "mods", excerpt: "Aurora final evidence", reviewHash: "reviewed" };
    });
    await render();
    await analyze();
    launcher.running = [];
    await render();
    await act(async () => finish({ kind: "mods", topic: "mods", excerpt: "Aurora stale evidence" }));
    expect(calls).toBe(2);
    expect(openDialog()?.textContent).toContain("Aurora final evidence");
    expect(openDialog()?.textContent).not.toContain("Aurora stale evidence");
  });

  it("opens a crash report when latest.log has no error record", async () => {
    commandMock.mockResolvedValueOnce({ lines: [], truncated: false });
    await render();
    await analyze();
    expect(openDialog()?.textContent).toContain("Missing dependency");
    expect(openDialog()?.textContent).toContain("Export diagnostics");
  });

  const arrive = (props: Parameters<typeof render>[0]) => act(async () => {
    await render(props);
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
  });

  it("opens the report by itself for someone who asked for it on Home", async () => {
    const taken = vi.fn();
    await arrive({ report: 1, onReportTaken: taken });
    expect(openDialog()?.textContent).toContain("Mod dependencies or versions do not match");
    expect(taken).toHaveBeenCalledOnce();
    expect(commandMock.mock.calls.filter(([name]) => name === "diagnose_instance")).toHaveLength(1);
    // A second crash, with the logs still open.
    await act(async () => [...openDialog()!.querySelectorAll("button")].find((button) => button.textContent === "Close")!.click());
    await arrive({ report: 0, onReportTaken: taken });
    expect(openDialog()).toBeNull();
    await arrive({ report: 2, onReportTaken: taken });
    expect(openDialog()).not.toBeNull();
    expect(taken).toHaveBeenCalledTimes(2);
  });

  it.each([
    ["there is nothing to analyse", async () => ({ kind: "empty", topic: "empty", excerpt: "", reviewHash: "none" })],
    ["nothing was found", async () => null],
  ])("leaves the log in view when %s", async (_name, answer) => {
    commandMock.mockImplementation(async (name) => name === "diagnose_instance" ? answer() : { lines, truncated: false });
    await arrive({ report: 1 });
    expect(commandMock.mock.calls.filter(([name]) => name === "diagnose_instance")).toHaveLength(1);
    expect(openDialog()).toBeNull();
    expect(buttons().find((button) => button.textContent === "Analyze last error")!.disabled).toBe(false);
  });

  const diagnosed = (answer: object) => commandMock.mockImplementation(async (name) => name === "diagnose_instance"
    ? { kind: "mods", excerpt: "", reviewHash: "reviewed-diagnosis", ...answer } : { lines, truncated: false });

  it("names the mod, its file and what to do about it", async () => {
    diagnosed({ topic: "modFailed", finding: { cause: "modFailed", subject: "Iris", file: "iris-1.7.jar" } });
    await render();
    await analyze();
    const text = openDialog()!.textContent!;
    for (const part of ["Iris failed", "An error in Iris ended the game", "File: iris-1.7.jar", "Update Iris or try another version", "disable it and start again"]) expect(text).toContain(part);
    expect(text).not.toContain("What the loader says");
    expect(text).not.toContain("{{");
  });

  it("puts the loader's own way out before the steps, and names a damaged file once", async () => {
    diagnosed({ topic: "loaderAdvice", finding: { cause: "loaderAdvice", items: ["Install sodium, version 0.5.3.", "Remove indium."] } });
    await render();
    await analyze();
    const text = openDialog()!.textContent!;
    expect(text.indexOf("Remove indium.")).toBeGreaterThan(text.indexOf("What the loader says"));
    expect(text.indexOf("Install, replace or remove mods")).toBeGreaterThan(text.indexOf("Remove indium."));
    diagnosed({ topic: "brokenJar", finding: { cause: "brokenJar", subject: "half.jar", file: "half.jar" } });
    await act(async () => [...openDialog()!.querySelectorAll("button")].find((button) => button.textContent === "Close")!.click());
    await analyze();
    expect(openDialog()!.textContent!.split("half.jar")).toHaveLength(2);
  });

  it("opens no report over the next page while the logs are on their way out", async () => {
    let answer!: (value: unknown) => void;
    commandMock.mockImplementation(async (name) => name === "diagnose_instance"
      ? new Promise(resolve => { answer = resolve; }) : { lines, truncated: false });
    const late = { kind: "mods", topic: "mods", excerpt: "", reviewHash: "late" };
    container.className = "vx-section-panel";
    container.toggleAttribute("inert", true);
    await arrive({ report: 1 });
    await act(async () => answer(late));
    expect(openDialog()).toBeNull();
    container.className = "vx-detail-drawer-layer";
    container.dataset.state = "closing";
    await arrive({ report: 2 });
    await act(async () => answer(late));
    expect(openDialog()).toBeNull();
    // The tour covers an open drawer for a while, and the logs are still there when it closes.
    container.dataset.state = "open";
    await arrive({ report: 3 });
    await act(async () => answer(late));
    expect(openDialog()).not.toBeNull();
    container.removeAttribute("inert");
  });

  it("keeps the request for a crash report until its answer is here", async () => {
    let answer!: (value: unknown) => void;
    commandMock.mockImplementation(async (name) => name === "diagnose_instance"
      ? new Promise(resolve => { answer = resolve; }) : { lines, truncated: false });
    const taken = vi.fn();
    await arrive({ report: 4, onReportTaken: taken });
    expect(taken).not.toHaveBeenCalled();
    await act(async () => answer(null));
    expect(taken.mock.calls).toEqual([[4]]);
    // The full page takes the place of the drawer and asks again.
    await arrive({ report: 5, onReportTaken: taken });
    await act(async () => root.render(null));
    await act(async () => answer(null));
    expect(taken).toHaveBeenCalledOnce();
  });

  it("never opens Aurora's previous diagnosis when the answer and restart are batched", async () => {
    let answer!: (value: unknown) => void;
    commandMock.mockImplementation(async (name) => name === "diagnose_instance"
      ? new Promise(resolve => { answer = resolve; }) : { lines, truncated: false });
    const showModal = vi.spyOn(HTMLDialogElement.prototype, "showModal");
    launcher.last = "previous";
    await arrive({ report: 1 });
    await act(async () => {
      launcher.last = "next";
      answer({ kind: "mods", topic: "mods", excerpt: "previous", reviewHash: "old" });
      await render();
    });
    expect(showModal).not.toHaveBeenCalled();
    await arrive({ report: 2 });
    await act(async () => answer({ kind: "mods", topic: "mods", excerpt: "new run", reviewHash: "new" }));
    expect(showModal).toHaveBeenCalledOnce();
    expect(openDialog()?.textContent).toContain("new run");
  });

  it("drops a diagnosis that arrives after the next start", async () => {
    let answer!: (value: unknown) => void;
    commandMock.mockImplementation(async (name) => name === "diagnose_instance"
      ? new Promise(resolve => { answer = resolve; }) : { lines, truncated: false });
    await render();
    await analyze();
    launcher.running = [{ gameId: "next", instanceId: "fixture" }];
    await render();
    expect(buttons().find((button) => button.textContent === "Analyze last error")!.disabled).toBe(false);
    await act(async () => answer({ kind: "mods", topic: "mods", excerpt: "", reviewHash: "old" }));
    expect(openDialog()).toBeNull();

    // The game can start and end between two renders. Its own end changes nothing.
    launcher.last = "next";
    launcher.running = [];
    await render();
    await analyze();
    await act(async () => answer({ kind: "mods", topic: "mods", excerpt: "", reviewHash: "next" }));
    expect(openDialog()).not.toBeNull();
    launcher.last = "third";
    await render();
    expect(openDialog()).toBeNull();
  });

  it("never shows an earlier diagnosis as the answer to one that failed", async () => {
    await render();
    await analyze();
    await act(async () => [...openDialog()!.querySelectorAll("button")].find((button) => button.textContent === "Close")!.click());
    expect(openDialog()).toBeNull();

    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "diagnose_instance") throw { code: "resource.unavailable", params: {} };
      return normal(name, args);
    });
    await analyze();
    expect(openDialog()).toBeNull();
    const failure = () => container.querySelector(".vx-logs > .vx-collapse [role=alert]");
    expect(failure()).not.toBeNull();
    // The next start makes that answer stale as well.
    launcher.last = "next";
    await render();
    expect(failure()).toBeNull();
    await analyze();
    const alert = failure()!;

    commandMock.mockImplementation(normal);
    await act(async () => { alert.querySelector("button")!.click(); for (let i = 0; i < 6; i += 1) await Promise.resolve(); });
    expect(openDialog()?.textContent).toContain("Mod dependencies or versions do not match");
    expect(container.querySelector(".vx-logs > .vx-collapse [role=alert]")).toBeNull();
  });

  it("reports an export inside the dialog it was asked for in", async () => {
    const normal = commandMock.getMockImplementation()!;
    let fails = true;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "export_diagnostics" && fails) throw { code: "diagnostics.changed", params: {} };
      return normal(name, args);
    });
    await render();
    await analyze();
    const exportButton = () => [...openDialog()!.querySelectorAll("button")].find((button) => button.textContent === "Export diagnostics")!;
    const press = () => act(async () => { exportButton().click(); for (let i = 0; i < 6; i += 1) await Promise.resolve(); });
    await press();
    expect(openDialog()!.querySelector("[role=alert]")?.textContent).toContain("Analyze the error again");
    fails = false;
    await press();
    expect(openDialog()!.querySelector("[role=alert]")).toBeNull();
    expect(commandMock).toHaveBeenCalledWith("export_diagnostics", {
      versionId: "1.21.1", instanceId: "fixture", reviewHash: "reviewed-diagnosis", outputPath: "C:\\out\\report.txt",
    });
    expect(openDialog()!.querySelector("[role=status]")?.textContent).toBe("Diagnostics saved.");
  });

  it("opens this game's log folder, not the launcher's", async () => {
    await render();
    await act(async () => buttons().find((button) => button.textContent === "Open logs folder")!.click());
    expect(commandMock).toHaveBeenCalledWith("open_folder", { kind: "gameLogs", versionId: "1.21.1", instanceId: "fixture" });
  });

  it("shows the launcher's patched LWJGL line when the game never opened its log file", async () => {
    const disclosure = "Using Voxelight patched lwjgl.dll (LWJGL 3.3.3, SHA-256 c6e89cb7). Source: https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl";
    commandMock.mockImplementation(async (name) => name === "read_game_log"
      ? { path: null, lines: [{ time: null, thread: null, level: "info", message: disclosure }], truncated: false }
      : null);
    await render();
    expect(skipLine(container)).toEqual([expect.stringContaining(disclosure)]);
    expect(container.querySelector(".vx-panel h2")).toBeNull();
  });

  it("offers analysis, export and configured Lumen for a patched LWJGL crash before latest.log exists", async () => {
    lumen.configured = true;
    const sha256 = "c6e89cb7".padEnd(64, "1");
    const disclosure = `Using Voxelight patched lwjgl.dll (LWJGL 3.3.3, SHA-256 ${sha256})`;
    commandMock.mockResolvedValueOnce({
      path: null, lines: [{ time: null, thread: null, level: "info", message: disclosure }], truncated: false,
    }).mockResolvedValueOnce({
      kind: "empty", topic: "empty", excerpt: disclosure, patchedLwjgl: { version: "3.3.3", sha256 }, reviewHash: "early-crash",
    });
    await render();
    const ask = () => buttons().find((button) => button.textContent === "Ask Lumen to analyze");
    const beforeAnalysis = ask();
    await analyze();
    expect(openDialog()?.querySelector(".vx-logs__lwjgl-hash")?.textContent).toContain(sha256);
    const dialogButton = (label: string) => [...openDialog()!.querySelectorAll("button")].find((button) => button.textContent === label)!;
    await act(async () => dialogButton("Export diagnostics").click());
    expect(commandMock).toHaveBeenCalledWith("export_diagnostics", {
      versionId: "1.21.1", instanceId: "fixture", reviewHash: "early-crash", outputPath: "C:\\out\\report.txt",
    });
    await act(async () => dialogButton("Close").click());
    expect(beforeAnalysis).toBeDefined();
    await act(async () => ask()!.click());
    expect(lumen.openLumen).toHaveBeenCalledWith(expect.objectContaining({
      prompt: expect.stringContaining('instanceId "fixture"'), autoSend: true, instanceId: "fixture", instanceName: "Aurora",
    }));
    expect(lumen.openLumen.mock.calls[0][0]).not.toHaveProperty("crashInstanceId");
  });

  it("does not offer Lumen for ordinary info lines in latest.log", async () => {
    lumen.configured = true;
    commandMock.mockResolvedValueOnce({ path: "latest.log", lines: [lines[2]], truncated: false });
    await render();
    expect(buttons().some((button) => button.textContent === "Ask Lumen to analyze")).toBe(false);
  });

  it("names the patched lwjgl.dll and its SHA-256 where the diagnosis lists what the start used", async () => {
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => name === "diagnose_instance"
      ? { kind: "unknown", topic: "unknown", excerpt: "Using Voxelight patched lwjgl.dll", patchedLwjgl: { version: "3.3.3", sha256: "c6e89cb7".padEnd(64, "1") } }
      : normal(name, args));
    await render();
    await analyze();
    const disclosure = openDialog()!.querySelector<HTMLElement>(".vx-logs__lwjgl")!;
    expect(disclosure.textContent).toContain("This start used Voxelight's patched lwjgl.dll (LWJGL 3.3.3).");
    expect(disclosure.textContent).toContain(`SHA-256 ${"c6e89cb7".padEnd(64, "1")}`);
    expect(disclosure.querySelector("button.vx-learn-more")?.textContent).toBe("Learn more");
  });

  it("adds nothing to a diagnosis of a start without the patched file", async () => {
    await render();
    await analyze();
    expect(openDialog()!.querySelector(".vx-logs__lwjgl")).toBeNull();
  });

  it("shows one empty panel and no search over nothing", async () => {
    commandMock.mockImplementation(async () => ({ path: null, lines: [], truncated: false }));
    await render();
    expect(container.querySelector(".vx-panel h2")?.textContent).toBe("No log yet");
    expect(container.querySelector(".vx-game-log__lines")).toBeNull();
  });
});
