// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { readFileSync } from "node:fs";
import { parse, type Root as Root_, type Rule } from "postcss";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../i18n";
import { GlassProvider, GlassSurface } from "../visual/glass/GlassSystem";
import { WindowChrome } from "./WindowChrome";

const desktopWindow = vi.hoisted(() => ({
  label: "main",
  emitTo: vi.fn(async (_label: string, _event: string, _step: string) => {}),
  maximized: false,
  isMaximized: vi.fn(async (): Promise<boolean> => desktopWindow.maximized),
  toggleMaximize: vi.fn(async (): Promise<void> => { desktopWindow.maximized = !desktopWindow.maximized; }),
  minimize: vi.fn(async () => {}),
  close: vi.fn(async () => {}),
  disposeResize: vi.fn(),
  onResized: vi.fn(async (_callback: () => void): Promise<() => void> => desktopWindow.disposeResize),
}));

const notify = vi.hoisted(() => vi.fn());
vi.mock("../components/ui/ToastProvider", () => ({ useToast: () => ({ notify, dismiss: vi.fn() }) }));
vi.mock("../lib/window", () => ({ getLauncherWindow: () => desktopWindow }));
const servers = vi.hoisted(() => ({ list: vi.fn(async (): Promise<unknown> => []) }));
vi.mock("../lib/launcher", () => ({ command: (name: string) => name === "list_managed_servers" ? servers.list() : Promise.resolve(null) }));
const confirm = vi.hoisted(() => vi.fn(async (_message: string, _details?: unknown) => false));
vi.mock("../components/ui/ConfirmDialog", () => ({ useConfirm: () => confirm }));
vi.mock("../visual/glass/renderer", () => ({
  createGlassRenderer: () => ({
    mode: "fallback", surfaceCount: 0,
    upsert() {}, remove() {}, resize() {}, update() {}, setQuality() {},
    setBackground() {}, pause() {}, dispose() {},
  }),
}));

describe("window chrome navigation track", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    desktopWindow.maximized = false;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    delete document.documentElement.dataset.windowState;
  });

  async function render(locale: "zh-CN" | "en-US" = "zh-CN", children?: ReactNode) {
    const i18n = createLauncherI18n(locale, locale);
    await i18n.initPromise;
    await act(async () => root.render(
      <I18nextProvider i18n={i18n}>
        <GlassProvider effects="lite">
          <WindowChrome>{children}</WindowChrome>
        </GlassProvider>
      </I18nextProvider>,
    ));
  }

  it("defaults to the light frost and registers only the selected capsule as glass", async () => {
    await render("zh-CN", <GlassSurface variant="control" className="vx-floating-nav__indicator" />);
    const track = container.querySelector<HTMLElement>(".vx-window-chrome__bar")!;
    expect(track.classList.contains("vx-glass-surface")).toBe(false);
    expect(track.getAttribute("data-glass-variant")).toBeNull();
    expect(track.dataset.barMaterial).toBe("light");
    expect(container.querySelector(".vx-glass-provider")?.getAttribute("data-glass-surface-count")).toBe("1");
    // The light frost adds its decorative material layer; the selected capsule stays the only registered glass.
    expect(track.querySelector(".vx-window-chrome__material")).not.toBeNull();
    expect(track.querySelectorAll(".vx-glass-surface:not(.vx-window-chrome__material)")).toHaveLength(1);
    expect(track.querySelector(".vx-floating-nav__indicator")?.getAttribute("data-visual-owner")).toBe("lens");
  });

  it.each(["clear", "frosted", "invalid"])("limits the material preview switch to recognized options (%s)", async (material) => {
    window.history.replaceState(null, "", `?bar-material=${material}`);
    try {
      await render("en-US", <GlassSurface variant="control" className="vx-floating-nav__indicator" />);
      const bar = container.querySelector<HTMLElement>(".vx-window-chrome__bar")!;
      expect(bar.dataset.barMaterial).toBe(material === "invalid" ? "light" : material);
      expect(Boolean(bar.querySelector(".vx-window-chrome__material"))).toBe(material !== "clear");
      expect(container.querySelector(".vx-glass-provider")?.getAttribute("data-glass-surface-count")).toBe("1");
    } finally {
      window.history.replaceState(null, "", window.location.pathname);
    }
  });

  it.each([
    { locale: "zh-CN" as const, group: "窗口控制", minimize: "最小化", maximize: "最大化", restore: "还原", close: "关闭窗口" },
    { locale: "en-US" as const, group: "Window controls", minimize: "Minimize", maximize: "Maximize", restore: "Restore", close: "Close window" },
  ])("preserves localized desktop window actions in $locale", async (labels) => {
    await render(labels.locale);
    const group = container.querySelector(`[role="group"][aria-label="${labels.group}"]`)!;
    const click = async (label: string) => {
      const button = group.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
      expect(button).not.toBeNull();
      await act(async () => button!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
    };
    await click(labels.minimize);
    expect(desktopWindow.minimize).toHaveBeenCalledTimes(1);
    await click(labels.maximize);
    expect(container.querySelector("header")?.getAttribute("data-window-state")).toBe("maximized");
    expect(document.documentElement.dataset.windowState).toBe("maximized");
    await click(labels.restore);
    expect(container.querySelector("header")?.getAttribute("data-window-state")).toBe("normal");
    expect(desktopWindow.toggleMaximize).toHaveBeenCalledTimes(2);
    await click(labels.close);
    expect(desktopWindow.close).toHaveBeenCalledTimes(1);
    expect(container.querySelector("header")?.getAttribute("data-tauri-drag-region")).toBe("deep");
    expect(container.querySelector(".vx-window-chrome__brand")?.textContent).toBe("Voxelight");
    await act(async () => root.unmount());
    expect(desktopWindow.disposeResize).toHaveBeenCalledTimes(1);
    root = createRoot(container);
  });

  const closeButton = () => [...container.querySelectorAll<HTMLButtonElement>(".vx-window-chrome__controls button")].at(-1)!;

  it("runs the Aurora server lookup away from the window thread", () => {
    const source = readFileSync("src-tauri/src/server_manager.rs", "utf8");
    const lookup = source.slice(source.indexOf("fn list_managed_servers("), source.indexOf("fn create_managed_server("));
    expect(source.includes("async fn list_managed_servers(")).toBe(true);
    expect(lookup).toMatch(/spawn_blocking\(move \|\| list_managed_servers_inner/);
  });

  it("starts timing Aurora before lookup and pauses only for the server prompt", async () => {
    await render("en-US");
    servers.list.mockResolvedValueOnce([{ name: "Aurora", status: "running", pid: 123 }]);
    await act(async () => closeButton().click());
    expect(desktopWindow.emitTo.mock.calls.map(([, , step]) => step)).toEqual(["server-lookup", "decision", "cancel"]);
    expect(desktopWindow.emitTo.mock.invocationCallOrder[0]).toBeLessThan(servers.list.mock.invocationCallOrder[0]);
    await act(async () => closeButton().click());
    expect(desktopWindow.emitTo.mock.calls.at(-1)?.[2]).toBe("renderer");
    expect(desktopWindow.close).toHaveBeenCalledOnce();
  });

  it("asks before closing stops a server someone may be playing on", async () => {
    servers.list.mockResolvedValue([
      { name: "Aurora Realm", status: "running", pid: 4120 },
      { name: "Idle", status: "stopped", pid: null },
    ]);
    await render("en-US");
    await act(async () => closeButton().click());
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(confirm.mock.calls[0][0]).toContain('“Aurora Realm” is still running.');
    expect(desktopWindow.close).not.toHaveBeenCalled();
    confirm.mockResolvedValueOnce(true);
    await act(async () => closeButton().click());
    expect(desktopWindow.close).toHaveBeenCalledTimes(1);
  });

  it("closes without asking for a server of an earlier session, or when the list fails", async () => {
    servers.list.mockResolvedValueOnce([{ name: "Left over", status: "error", pid: 4120 }]);
    await render("en-US");
    await act(async () => closeButton().click());
    servers.list.mockRejectedValueOnce(new Error("unreadable"));
    await act(async () => closeButton().click());
    expect(confirm).not.toHaveBeenCalled();
    expect(desktopWindow.close).toHaveBeenCalledTimes(2);
  });

  it("says when Windows refuses a window control, and the next press works", async () => {
    await render("en-US");
    desktopWindow.minimize.mockRejectedValueOnce(new Error("busy"));
    const minimize = [...container.querySelectorAll<HTMLButtonElement>(".vx-window-chrome__controls button")][0];
    await act(async () => minimize.click());
    expect(notify).toHaveBeenCalledWith(expect.objectContaining({ kind: "error", message: expect.stringContaining("did not carry out this window action") }));
    await act(async () => minimize.click());
    expect(desktopWindow.minimize).toHaveBeenCalledTimes(2);
  });

  it("draws the brand mark at the lg icon size and the window controls at the sm control size", async () => {
    await render();
    const mark = container.querySelector(".vx-window-chrome__brand svg")!;
    expect(mark.getAttribute("width")).toBe("24");
    expect(mark.getAttribute("height")).toBe("24");
    expect(mark.getAttribute("stroke-width")).toBe("2");
    const controls = [...container.querySelectorAll<HTMLButtonElement>(".vx-window-chrome__controls .vx-button")];
    expect(controls).toHaveLength(3);
    for (const control of controls) {
      expect(control.classList.contains("vx-button--sm"), control.getAttribute("aria-label") ?? "").toBe(true);
      expect(control.querySelector("svg")?.getAttribute("width")).toBe("14");
    }
  });
});

describe("shell stylesheets", () => {
  const shell = parse(readFileSync("src/app/shell.css", "utf8"));
  const fileDrop = parse(readFileSync("src/app/file-drop.css", "utf8"));
  function declarations(sheet: Root_, selector: string, media?: RegExp) {
    const found: Record<string, string> = {};
    sheet.walkRules((rule: Rule) => {
      if (!rule.selectors.some((item) => item.trim() === selector)) return;
      const parent = rule.parent as { type?: string; name?: string; params?: string } | undefined;
      const inMedia = parent?.type === "atrule" && parent.name === "media" ? parent.params ?? "" : "";
      if (media ? !media.test(inMedia) : inMedia) return;
      rule.walkDecls((declaration) => { found[declaration.prop] = declaration.value; });
    });
    return found;
  }

  it("lifts the skip link above every overlay and drops the dead scene opacity", () => {
    expect(declarations(shell, ".vx-skip-link")["z-index"]).toBe("var(--z-top)");
    expect(declarations(shell, ".vx-app-body > .vx-global-scene.world-scene").opacity).toBeUndefined();
  });

  it("keeps window controls on the shared sm geometry as bar pills (R2-05)", () => {
    const controls = declarations(shell, ".vx-window-chrome__controls .vx-button");
    expect(controls["min-height"]).toBeUndefined();
    expect(controls["min-width"]).toBeUndefined();
    expect(controls["border-radius"]).toBe("var(--radius-pill)");
    const close = declarations(shell, ".vx-window-chrome__controls .vx-button:last-child:hover", /hover: hover/);
    expect(close.background).toBe("var(--danger-fill)");
    expect(close.color).toBe("var(--text-on-danger)");
    expect(declarations(shell, ".vx-window-chrome__controls").gap).toBe("var(--space-1)");
  });

  it("uses tokens instead of ad hoc colour mixes and retired aliases", () => {
    const css = readFileSync("src/app/shell.css", "utf8");
    expect(css).not.toContain("color-mix(");
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b/i);
    for (const alias of ["--bg-base", "--bg-raised", "--text-brand", "--surface-hover", "--text-xs", "--text-sm", "--text-md", "--text-2xl"])
      expect(css, alias).not.toContain(`var(${alias}`);
  });

  it("dims the page behind a file drop with the strong scrim and frames the target with the indicator accent", () => {
    expect(declarations(fileDrop, ".vx-file-drop-overlay").background).toBe("var(--scrim-strong)");
    const card = declarations(fileDrop, ".vx-file-drop-overlay__card");
    expect(card.border).toBe("2px solid var(--accent-indicator)");
    expect(card["box-shadow"]).toBe("var(--shadow-5)");
    const css = readFileSync("src/app/file-drop.css", "utf8");
    for (const alias of ["--bg-overlay", "--bg-raised", "--shadow-glass", "--text-sm"])
      expect(css, alias).not.toContain(`var(${alias}`);
  });
});
