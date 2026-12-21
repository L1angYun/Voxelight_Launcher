// @vitest-environment jsdom
import { act, type HTMLAttributes, type ReactNode } from "react";
import { readFileSync } from "node:fs";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { parse, type Rule } from "postcss";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { MOTION } from "../../design/motion";
import type { Progress } from "../../lib/launcher";
import {
  deriveConsolePhase,
  formatElapsed,
  formatLaunchStatusMetric,
  LaunchConsole,
  resolveLaunchEdge,
} from "./LaunchConsole";
import { instanceSummary, minecraftBaseVersion } from "./instanceSummary";

const appearanceMock = vi.hoisted(() => ({
  effects: "full" as "full" | "lite",
  reducedMotion: false,
  reducedTransparency: false,
  highContrast: false,
}));

vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearanceMock }));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ className, children, style, variant: _variant, ...rest }: HTMLAttributes<HTMLDivElement> & { variant?: string }) =>
    <div className={className} style={style} {...rest}>{children}</div>,
}));

const homeSheet = parse(readFileSync("src/features/home/home.css", "utf8"));

function declarations(selector: string) {
  const found: Record<string, string> = {};
  homeSheet.walkRules((rule: Rule) => {
    if (!rule.selectors.some((item) => item.trim() === selector)) return;
    rule.walkDecls((declaration) => { found[declaration.prop] = declaration.value; });
  });
  return found;
}

function progress(completed: number, total: number): Progress {
  return {
    taskId: "launch-fixture", operation: "launch", versionId: "1.21.1", stage: "assets",
    completed, total, bytesCompleted: 0, bytesTotal: 0, message: "",
  };
}

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  appearanceMock.effects = "full";
  appearanceMock.reducedMotion = false;
  appearanceMock.reducedTransparency = false;
  appearanceMock.highContrast = false;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  // jsdom has no Web Animations implementation; the console must use its
  // frame-timer fallback in unit tests just as it does in an old WebView.
  Object.defineProperty(globalThis, "Animation", { configurable: true, value: undefined });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function renderConsole(
  locale: "zh-CN" | "en-US" | "ru-RU",
  props: { busy?: string; preparing?: boolean; running?: boolean; progress?: Progress | null; runningStatus?: ReactNode },
) {
  const i18n = createLauncherI18n(locale, locale);
  await i18n.initPromise;
  await act(async () => root.render(
    <I18nextProvider i18n={i18n}>
      <LaunchConsole
        onLaunch={async () => {}} onStop={async () => {}} onCancel={async () => {}}
        busy={props.busy ?? ""} preparing={props.preparing ?? false} running={props.running ?? false}
        progress={props.progress ?? null} runningStatus={props.runningStatus}
      />
    </I18nextProvider>,
  ));
}

const layer = (phase: string) => container.querySelector(`[data-launch-content="${phase}"]`);
const wrap = () => container.querySelector<HTMLElement>(".vx-launch-console__launch-wrap")!;
const surface = () => container.querySelector<HTMLElement>(".vx-launch-console__launch")!;

describe("launch console progress figure", () => {
  it.each(["zh-CN", "en-US", "ru-RU"] as const)("keeps the %s launch figure stable when the file count becomes unknown", async (locale) => {
    await renderConsole(locale, { preparing: true, progress: progress(37, 100) });
    const figure = () => container.querySelector<HTMLElement>(".vx-launch-console__progress-text");
    expect(figure()?.textContent).toMatch(/27/);
    // The capsule uses the UI face with tabular numerals; there is no second,
    // per-glyph readout in the pill.
    expect(figure()?.dataset.matrix).toBeUndefined();
    expect(figure()?.querySelector(".vx-rolling-digits")).toBeNull();
    expect(figure()?.childElementCount).toBe(0);
    // The atomic announcement and the progress field stay alongside the plain figure.
    expect(container.querySelector("[data-launch-announcement]")).not.toBeNull();
    expect(container.querySelector(".vx-launch-console__fill")).not.toBeNull();
    expect(container.querySelector(".vx-launch-console__status-text")?.textContent).toMatch(/37\s*\/\s*100/);
    // The capsule's progressbar is a lattice field over the whole capsule, not
    // a single dotted line (owner, 2026-12-10).
    const field = container.querySelector<HTMLElement>('.vx-launch-console__field[role="progressbar"]');
    expect(field?.getAttribute("aria-valuenow")).toBe("27");
    expect(container.querySelector(".vx-launch-console__lattice, .vx-lattice-progress")).toBeNull();
    expect(container.querySelector(".vx-launch-console__dots-track")).toBeNull();
    expect(surface().style.getPropertyValue("--launch-dot-fill")).toBe("");

    await renderConsole(locale, { preparing: true, progress: progress(5, 0) });
    expect(figure()?.textContent).toMatch(/27/);
    expect(container.querySelector(".vx-launch-console__status-text")?.textContent).toMatch(/5/);
  });

  it("styles the capsule progress figure with the UI face's tabular numerals at 600", () => {
    const figure = declarations(".vx-launch-console__progress-text");
    expect(figure.font).toBe("var(--type-body-strong)");
    expect(figure["font-variant-numeric"]).toBe("tabular-nums");
    expect(figure.color).toBe("var(--text-primary)");
  });

  it("waits for the launch completion event, picks one matching metric, and formats elapsed times", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    expect(deriveConsolePhase({ preparing: false, running: false, progress: null })).toBe("idle");
    expect(deriveConsolePhase({ preparing: true, running: false, progress: progress(3, 10) })).toBe("preparing");
    expect(deriveConsolePhase({ preparing: true, running: false, progress: progress(10, 10) })).toBe("preparing");
    expect(deriveConsolePhase({ preparing: true, running: false, progress: { ...progress(2, 10), stage: "complete" } })).toBe("starting");
    expect(deriveConsolePhase({ preparing: false, running: true, progress: progress(10, 10) })).toBe("running");
    expect(deriveConsolePhase({ preparing: true, running: true, progress: progress(3, 10) })).toBe("preparing");

    expect(formatLaunchStatusMetric({ ...progress(5, 10), bytesCompleted: 512, bytesTotal: 1024 }, "en-US", i18n.t)).toBe("512 B / 1 KiB");
    expect(formatLaunchStatusMetric(progress(5, 10), "zh-CN", i18n.t)).toBe("5 / 10 个文件");
    expect(formatLaunchStatusMetric(progress(5, 0), "zh-CN", i18n.t)).toBe("已检查 5 个文件");
    expect(formatElapsed(0)).toBe("0:00");
    expect(formatElapsed(65_000)).toBe("1:05");
    expect(formatElapsed(3_665_000)).toBe("1:01:05");
  });

  it("cancels the pending swap frame on phase replacement and unmount", async () => {
    vi.stubGlobal("Animation", class {});
    let id = 100;
    const cancel = vi.fn();
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => ++id));
    vi.stubGlobal("cancelAnimationFrame", cancel);
    Element.prototype.animate = vi.fn(() => ({ cancel() {} }) as Animation);
    try {
      await renderConsole("en-US", { running: true });
      await renderConsole("en-US", {});
      const first = id;
      expect(first).toBeGreaterThan(100);
      await renderConsole("en-US", { running: true });
      expect.soft(cancel).toHaveBeenCalledWith(first);
      const second = id;
      expect(second).toBeGreaterThan(first);
      await act(async () => root.render(null));
      expect(cancel).toHaveBeenCalledWith(second);
    } finally {
      Reflect.deleteProperty(Element.prototype, "animate");
    }
  });

  it("times every capsule edge to the world clock", () => {
    const launch = resolveLaunchEdge("idle", "preparing", "full")!;
    expect(launch.kind).toBe("launch");
    expect(launch.surfaceMs).toBe(360);
    expect(launch.inAtMs).toBeGreaterThanOrEqual(launch.outMs);
    const running = resolveLaunchEdge("preparing", "running", "full")!;
    expect(running.surfaceMs).toBe(MOTION.world.settleMs);
    expect(running.inAtMs).toBe(160);
    const stop = resolveLaunchEdge("running", "idle", "full", true)!;
    expect(stop.kind).toBe("stop");
    expect(stop.surfaceDelayMs).toBe(0);
    const exit = resolveLaunchEdge("running", "idle", "full", false)!;
    expect(exit.kind).toBe("exit");
    expect(exit.surfaceDelayMs).toBe(80);
    const cancel = resolveLaunchEdge("preparing", "idle", "full")!;
    expect(cancel.kind).toBe("cancel");
    expect(cancel.surfaceMs).toBe(420);
    expect(resolveLaunchEdge("idle", "preparing", "fade")!.surfaceMs).toBe(240);
    expect(resolveLaunchEdge("idle", "preparing", "none")!.surfaceMs).toBe(0);
  });

  it("swaps content on one clock and never leaves two legible labels in the capsule", async () => {
    vi.useFakeTimers();
    const edge = resolveLaunchEdge("running", "idle", "full")!;
    await renderConsole("zh-CN", { running: true });
    expect(layer("running")?.getAttribute("data-visibility")).toBe("visible");

    await renderConsole("zh-CN", {});
    expect(layer("running")?.getAttribute("data-visibility")).toBe("exiting");
    expect(layer("idle")?.getAttribute("data-visibility")).toBe("hidden");
    expect(container.querySelector<HTMLElement>(".vx-launch-console")?.dataset.surface).toBe("idle");
    // The outgoing layer is the frozen previous render, not a live relabel.
    expect(layer("running")?.textContent).toContain("正在运行");

    await act(async () => vi.advanceTimersByTime(edge.outMs - 1));
    expect(layer("running")?.getAttribute("data-visibility")).toBe("exiting");
    await act(async () => vi.advanceTimersByTime(1));
    expect(layer("running")).toBeNull();
    expect(layer("idle")?.getAttribute("data-visibility")).toBe("hidden");
    await act(async () => vi.advanceTimersByTime(edge.inAtMs - edge.outMs));
    expect(layer("idle")?.getAttribute("data-visibility")).toBe("visible");
  });

  it("sweeps the ignition frontier on idle -> preparing while keeping a mounted layer", async () => {
    vi.useFakeTimers();
    const edge = resolveLaunchEdge("idle", "preparing", "full")!;

    await renderConsole("en-US", {});
    expect(wrap().getAttribute("style")).toBeNull();
    await renderConsole("en-US", { preparing: true, progress: progress(2, 10) });
    expect(container.querySelector(".vx-launch-console__ignition")).not.toBeNull();
    expect(wrap().getAttribute("style")).toBeNull();
    expect(Number(surface().style.getPropertyValue("--launch-progress"))).toBeCloseTo(.24);
    expect(declarations(".vx-launch-console__ignition").animation).toBe("vx-launch-ignition var(--duration-ambient) var(--ease-symmetric) both");

    const checkpoints = [1, 25, 50, 119, 120, 200, 239, 240, 260, 320, 440, 520];
    let elapsed = 0;
    for (const ms of checkpoints) {
      await act(async () => vi.advanceTimersByTime(ms - elapsed));
      elapsed = ms;
      // A content layer is always mounted; only one is legible at a time.
      expect(container.querySelectorAll("[data-launch-content]").length, `at ${ms}ms`).toBeGreaterThanOrEqual(1);
      const visible = [...container.querySelectorAll<HTMLElement>("[data-launch-content]")]
        .filter((el) => el.dataset.visibility === "visible");
      expect(visible.length, `at ${ms}ms`).toBeLessThanOrEqual(1);
      // A late frame must not let a wall-clock timer cut off the effect.
      expect(container.querySelector(".vx-launch-console__tint--accent.vx-launch-console__ignition"), `at ${ms}ms`).not.toBeNull();
      expect(wrap().getAttribute("style")).toBeNull();
    }
    await act(async () => {
      const tint = container.querySelector(".vx-launch-console__ignition")!;
      for (const type of ["animationend", "webkitAnimationEnd"]) {
        tint.dispatchEvent(Object.assign(new Event(type, { bubbles: true }), { animationName: "vx-launch-ignition" }));
      }
    });
    expect(container.querySelector(".vx-launch-console__ignition")).toBeNull();
    expect(layer("preparing")?.getAttribute("data-visibility")).toBe("visible");
    expect(edge.inAtMs).toBe(120);
  });

  it("skips ignition in lite, reduced-motion, high-contrast and forced-colors modes", async () => {
    vi.useFakeTimers();
    for (const patch of [
      { effects: "lite" as const },
      { reducedMotion: true },
      { highContrast: true },
    ]) {
      appearanceMock.effects = patch.effects ?? "full";
      appearanceMock.reducedMotion = patch.reducedMotion ?? false;
      appearanceMock.highContrast = patch.highContrast ?? false;
      await renderConsole("en-US", {});
      await renderConsole("en-US", { preparing: true, progress: progress(1, 10) });
      expect(container.querySelector(".vx-launch-console__ignition")).toBeNull();
    }

    appearanceMock.effects = "full";
    appearanceMock.reducedMotion = false;
    appearanceMock.highContrast = false;
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query.includes("forced-colors: active"),
      media: query,
      addEventListener() {},
      removeEventListener() {},
    }));
    await renderConsole("en-US", {});
    await renderConsole("en-US", { preparing: true, progress: progress(1, 10) });
    expect(container.querySelector(".vx-launch-console__ignition")).toBeNull();
  });

  it("keeps the capsule glass, clip and focus ring on the wrapper", () => {
    const launchCss = declarations(".vx-launch-console__launch");
    const contentCss = declarations(".vx-launch-console__content");
    const focusCss = declarations('.vx-launch-console__launch-wrap[data-focus="true"]');
    expect(launchCss.overflow).toBe("hidden");
    expect(Number(contentCss["z-index"])).toBe(2);
    expect(focusCss.outline).toBe("var(--focus-ring)");
    expect(focusCss["outline-offset"]).toBe("var(--focus-ring-offset)");
    // No :has hover hack and no launch-dot-fill token.
    const css = readFileSync("src/features/home/home.css", "utf8");
    expect(css).not.toContain("--launch-dot-fill");
    expect(css).not.toContain("__dots-track");
    expect(css).not.toContain(':has([data-launch-primary]');
    expect(css).toContain('[data-state="hover"]');
    expect(css).toContain('[data-state="pressed"]');
  });

  it("fills the capsule in running and preparing without shrinking the icon button", () => {
    expect(declarations(".vx-launch-console__running").width).toBe("100%");
    expect(declarations(".vx-launch-console__preparing").width).toBe("100%");
    const button = declarations(".vx-launch-console__running .vx-button:not(.vx-button--icon)");
    expect(button.width).toBe("auto");
    // The old broad rule overrode the primitive 32 px icon box.
    expect(readFileSync("src/features/home/home.css", "utf8"))
      .not.toContain(".vx-launch-console__running .vx-button {");
    // The preparing spinner really turns (its old global spin rule was lost).
    expect(declarations(".vx-launch-console__spinner").animation).toBe("vx-launch-spin calc(var(--duration-slow) * 4) linear infinite");
    const field = declarations(".vx-launch-console__field");
    expect(field.inset).toBe("0");
    expect(field.mask).toContain("var(--lattice-tile-fine)");
    expect(field.mask).toContain("var(--launch-fill)");
    const fill = declarations(".vx-launch-console__fill");
    expect(fill["mask-image"]).toContain("linear-gradient");
    expect(fill["-webkit-mask-image"]).toContain("linear-gradient");
  });

  it("keeps the cancel button and its focus when preparing turns into starting", async () => {
    vi.useFakeTimers();
    await renderConsole("en-US", { preparing: true, progress: progress(5, 10) });
    const cancel = container.querySelector<HTMLButtonElement>('[data-launch-action="preparing"]')!;
    await act(async () => cancel.focus());
    await renderConsole("en-US", { preparing: true, progress: { ...progress(10, 10), stage: "complete" } });
    await act(async () => vi.advanceTimersByTime(400));
    await act(async () => vi.advanceTimersByTime(300));
    expect(container.querySelector('[data-launch-action="preparing"]')).toBe(cancel);
    expect(document.activeElement).toBe(cancel);
    expect(container.querySelectorAll("[data-launch-content]")).toHaveLength(1);
    expect(container.querySelector(".vx-launch-console__stage")?.textContent).toBe("Starting the game");
  });

  it("never shows a zero file count, and lets the last figure leave once the game starts", async () => {
    expect(formatLaunchStatusMetric(null, "en-US", ((key: string) => key) as never)).toBe("");
    vi.useFakeTimers();
    const status = () => container.querySelector(".vx-launch-console__status-text")?.textContent ?? "";
    await renderConsole("en-US", { preparing: true, progress: null });
    expect(status()).not.toMatch(/0/);
    await renderConsole("en-US", { preparing: true, progress: progress(10, 10) });
    const figure = status();
    expect(figure).toMatch(/10/);
    await renderConsole("en-US", { preparing: true, progress: { ...progress(0, 0), stage: "complete" } });
    expect(status()).toBe(figure);
    await act(async () => vi.advanceTimersByTime(400));
    await act(async () => vi.advanceTimersByTime(300));
    expect(status()).toBe("");
  });

  it("moves the elapsed time into the running capsule and keeps it while leaving", async () => {
    vi.useFakeTimers();
    await renderConsole("en-US", { running: true });
    const elapsed = () => container.querySelector(".vx-launch-console__running-label .vx-launch-console__running-elapsed")?.textContent;
    await act(async () => vi.advanceTimersByTime(2000));
    expect(elapsed()).toBe("0:02");
    await renderConsole("en-US", {});
    // The outgoing layer keeps the figure it was rendered with.
    expect(container.querySelector('[data-launch-content="running"] .vx-launch-console__running-elapsed')?.textContent).toBe("0:02");
  });

  it("pauses the running timer while hidden and catches up when visible", async () => {
    vi.useFakeTimers();
    let hidden = false;
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
    await renderConsole("en-US", { running: true });
    const elapsed = () => container.querySelector(".vx-launch-console__running-label .vx-launch-console__running-elapsed")?.textContent;
    await act(async () => vi.advanceTimersByTime(1000));
    expect(elapsed()).toBe("0:01");

    hidden = true;
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    await act(async () => vi.advanceTimersByTime(5000));
    expect(elapsed()).toBe("0:01");

    hidden = false;
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    expect(elapsed()).toBe("0:06");
    await act(async () => vi.advanceTimersByTime(1000));
    expect(elapsed()).toBe("0:07");
  });

  it("shows Java and memory in the running status line, not a second timer", async () => {
    await renderConsole("en-US", {
      running: true,
      runningStatus: <><span>Java 21</span><span>Memory 8 GB</span></>,
    });
    const status = container.querySelector(".vx-launch-console__status-text[data-kind='running']");
    expect(status?.textContent).toBe("Java 21Memory 8 GB");
    expect(status?.textContent).not.toMatch(/\d+:\d{2}/);
  });
});

describe("instance picker while a launch prepares", () => {
  it("dims what the picker shows when it cannot open, and eases in and out of it", () => {
    expect(declarations('.vx-home__picker[aria-disabled="true"]').color).toBe("var(--text-disabled)");
    expect(declarations('.vx-home__picker[aria-disabled="true"] :is(.vx-home__picker-icon, .vx-disclosure-chevron)').opacity)
      .toBe("var(--opacity-disabled)");
    expect(declarations(".vx-home__picker").transition).toBe("color var(--duration-fast) var(--ease-out)");
    expect(declarations(".vx-home__picker-icon").transition).toBe("opacity var(--duration-fast) var(--ease-out)");
    expect(declarations(".vx-home__picker .vx-disclosure-chevron").transition)
      .toBe("transform var(--duration-normal) var(--ease-out), opacity var(--duration-fast) var(--ease-out)");
  });
});

describe("capsule and dock contrast", () => {
  it("keeps the light capsule on a deeper accent token and the dark metadata on primary ink", () => {
    const base = declarations(".vx-home");
    expect(base["--home-capsule-tint"]).toBe("var(--accent)");
    expect(base["--home-capsule-running-backing"]).toBe("var(--surface-control-hover)");
    expect(base["--home-meta-ink"]).toBe("var(--text-secondary)");
    expect(declarations('[data-theme="light"] .vx-home')["--home-capsule-tint"]).toBe("var(--accent-active)");
    expect(declarations('[data-theme="dark"] .vx-home')["--home-capsule-running-backing"]).toBe("var(--surface-control)");
    expect(declarations('[data-theme="dark"] .vx-home')["--home-meta-ink"]).toBe("var(--text-primary)");
    expect(declarations(".vx-home__meta").color).toBe("var(--home-meta-ink, var(--text-secondary))");
    expect(declarations(".vx-launch-console__tint--running").background)
      .toBe("linear-gradient(var(--accent-soft), var(--accent-soft)), var(--home-capsule-running-backing)");
  });

  it("paints the C tint from that feature-local property", async () => {
    await renderConsole("zh-CN", {});
    const tint = container.querySelector<HTMLElement>(".vx-launch-console__tint--accent")!;
    expect(tint.style.background || tint.getAttribute("style") || "").toContain("var(--home-capsule-tint");
  });
});

describe("blocked launch action", () => {
  it("marks the idle launch as blocked only while another operation is busy", async () => {
    await renderConsole("zh-CN", {});
    expect(wrap().hasAttribute("data-blocked")).toBe(false);

    await renderConsole("zh-CN", { busy: "folder.open" });
    expect(wrap().dataset.blocked).toBe("true");
    expect(container.querySelector("[data-launch-primary]")?.getAttribute("aria-disabled")).toBe("true");
    expect(container.querySelector(".vx-launch-console__launch")).not.toBeNull();

    await renderConsole("zh-CN", { busy: "game.stop", running: true });
    expect(wrap().hasAttribute("data-blocked")).toBe(false);
    await renderConsole("zh-CN", { busy: "folder.open", preparing: true, progress: progress(1, 10) });
    expect(wrap().hasAttribute("data-blocked")).toBe(false);
  });

  it("moves a blocked launch to a neutral tint with a readable, undimmed label", () => {
    const label = declarations('.vx-launch-console__launch-wrap[data-blocked="true"] .vx-button[data-launch-primary]');
    expect(label.color).toBe("var(--text-secondary)");
    expect(label.opacity).toBeUndefined();
    expect(declarations('.vx-launch-console__launch-wrap .vx-button:is(:disabled, [aria-disabled="true"])').opacity).toBe("1");
    expect(declarations(".vx-launch-console__tint--blocked").background).toBe("var(--fill-selected)");
  });
});

describe("instance summary", () => {
  it.each([
    ["fabric-loader-0.16.9-1.21.1", "1.21.1"],
    ["quilt-loader-0.26.0-1.21.1", "1.21.1"],
    ["1.20.1-forge-47.2.0", "1.20.1"],
    ["1.21.1-OptiFine_HD_U_J1", "1.21.1"],
    ["24w14a", "24w14a"],
    ["neoforge-21.1.77", null],
    ["1.21.1", "1.21.1"],
    ["1.21-pre1", "1.21-pre1"],
    ["26.2-fabric-0.19.3", "26.2"],
    ["fabric-loader-0.19.3-26.2", "26.2"],
    ["26.3-snapshot-9", "26.3-snapshot-9"],
    ["27.1.1-rc-1", "27.1.1-rc-1"],
    ["forge-47.2.0", null],
  ])("extracts the Minecraft base version from %s", (versionId, expected) => {
    expect(minecraftBaseVersion(versionId)).toBe(expected);
  });

  it("uses the base version instead of the raw loader directory id and keeps the name dedupe", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    const instance = { versionId: "fabric-loader-0.16.9-1.21.1", loader: "fabric" };
    expect(instanceSummary({ ...instance, name: "测试世界" }, i18n.t)).toEqual(["1.21.1", "Fabric"]);
    expect(instanceSummary({ ...instance, name: "1.21.1 生存" }, i18n.t)).toEqual(["Fabric"]);
    expect(instanceSummary({ name: "测试世界", versionId: "1.21.1-OptiFine_HD_U_J1", loader: "optifine" }, i18n.t))
      .toEqual(["1.21.1", "OptiFine"]);
    expect(instanceSummary({ name: "测试世界", versionId: "fabric-loader-0.19.3-26.2", loader: "fabric" }, i18n.t))
      .toEqual(["26.2", "Fabric"]);
  });

  it("keeps a raw id without a game version and does not repeat the loader it already names", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    expect(instanceSummary({ name: "测试世界", versionId: "neoforge-21.1.77", loader: "neoforge" }, i18n.t))
      .toEqual(["neoforge-21.1.77"]);
  });
});

// The line under the launch button went blank from the press until the first
// figures of the launch arrived, a second or more with its room kept empty.
describe("status line as a launch starts to prepare", () => {
  it("keeps the line it had until the launch's first figures, and does not bring it back between stages", async () => {
    const line = () => container.querySelector<HTMLElement>(".vx-launch-console__status-line")!;
    const bytes = (done: number): Progress => ({ ...progress(done, 100), stage: "libraries", bytesCompleted: done * 1024 * 1024, bytesTotal: 100 * 1024 * 1024 });
    vi.useFakeTimers();
    const settle = () => act(async () => { vi.advanceTimersByTime(1500); });
    await renderConsole("zh-CN", {});
    const idle = line().textContent;
    expect(idle).toBeTruthy();
    // The press: the line neither empties nor dips while the launch has no figures.
    await renderConsole("zh-CN", { preparing: true, progress: null });
    expect(line().dataset.visibility).toBe("visible");
    expect(line().textContent).toBe(idle);
    await settle();
    expect(line().dataset.visibility).toBe("visible");
    expect(line().textContent).toBe(idle);
    await renderConsole("zh-CN", { preparing: true, progress: bytes(20) });
    await settle();
    expect(line().textContent).not.toBe(idle);
    await renderConsole("zh-CN", { preparing: true, progress: null });
    await settle();
    expect(line().textContent).not.toBe(idle);
  });

  // A press sets the busy operation and the preparing phase together, while the
  // line still belongs to idle until the controls have swapped.
  it("keeps the words it had, not the busy text, while the press swaps the controls", async () => {
    const line = () => container.querySelector<HTMLElement>(".vx-launch-console__status-line")!;
    vi.useFakeTimers();
    await renderConsole("zh-CN", {});
    const idle = line().textContent;
    await renderConsole("zh-CN", { busy: "game.prepare", preparing: true, progress: null });
    for (let step = 0; step < 30; step += 1) {
      expect(line().textContent, `after ${step * 50} ms`).toBe(idle);
      expect(line().dataset.visibility, `after ${step * 50} ms`).toBe("visible");
      await act(async () => { vi.advanceTimersByTime(50); });
    }
  });

  // Figures that come with the press are new words: the line fades out the old
  // ones and fades the figures in, instead of swapping them in place.
  it("fades to the figures that arrive with the press instead of swapping the words", async () => {
    const line = () => container.querySelector<HTMLElement>(".vx-launch-console__status-line")!;
    vi.useFakeTimers();
    await renderConsole("zh-CN", {});
    const idle = line().textContent;
    await renderConsole("zh-CN", { busy: "game.prepare", preparing: true, progress: progress(37, 100) });
    const seen: { text: string | null; visibility: string | undefined }[] = [];
    for (let step = 0; step < 30; step += 1) {
      seen.push({ text: line().textContent, visibility: line().dataset.visibility });
      await act(async () => { vi.advanceTimersByTime(50); });
    }
    seen.push({ text: line().textContent, visibility: line().dataset.visibility });
    expect(seen.at(-1)).toEqual({ text: expect.stringMatching(/37\s*\/\s*100/), visibility: "visible" });
    const firstFigures = seen.findIndex(({ text }) => /37/.test(text ?? ""));
    expect(seen.slice(0, firstFigures).some(({ visibility }) => visibility === "hidden"), JSON.stringify(seen)).toBe(true);
    // What fades out is the line it had, never the busy text of the press.
    expect(seen.every(({ text }) => text === idle || /37/.test(text ?? "")), JSON.stringify(seen)).toBe(true);
  });

  // The first figures can arrive while the controls are still swapping, or once
  // they have, and in the stage the launch was queued in: each is a fade.
  it.each([
    ["during the swap", 50, "assets"],
    ["after the swap", 1500, "assets"],
    ["after the swap in the queued stage", 1500, "queued"],
  ] as const)("fades to the first figures that arrive %s", async (_, after, stage) => {
    const line = () => container.querySelector<HTMLElement>(".vx-launch-console__status-line")!;
    vi.useFakeTimers();
    await renderConsole("zh-CN", {});
    const idle = line().textContent;
    await renderConsole("zh-CN", { busy: "game.prepare", preparing: true, progress: null });
    await act(async () => { vi.advanceTimersByTime(after); });
    expect(line().textContent).toBe(idle);
    await renderConsole("zh-CN", { busy: "game.prepare", preparing: true, progress: { ...progress(37, 100), stage } });
    const seen: { text: string | null; visibility: string | undefined }[] = [];
    for (let step = 0; step < 30; step += 1) {
      seen.push({ text: line().textContent, visibility: line().dataset.visibility });
      await act(async () => { vi.advanceTimersByTime(50); });
    }
    seen.push({ text: line().textContent, visibility: line().dataset.visibility });
    expect(seen.at(-1)).toEqual({ text: expect.stringMatching(/37\s*\/\s*100/), visibility: "visible" });
    const firstFigures = seen.findIndex(({ text }) => /37/.test(text ?? ""));
    expect(seen.slice(0, firstFigures).some(({ visibility }) => visibility === "hidden"), JSON.stringify(seen)).toBe(true);
    expect(seen.every(({ text }) => text === idle || /37/.test(text ?? "")), JSON.stringify(seen)).toBe(true);
  });
});
