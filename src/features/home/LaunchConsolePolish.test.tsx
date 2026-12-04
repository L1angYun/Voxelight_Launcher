// @vitest-environment jsdom
import { act, useState, type ReactNode } from "react";
import { readFileSync } from "node:fs";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { parse, type Rule } from "postcss";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { MOTION } from "../../design/motion";
import type { Instance, Progress } from "../../lib/launcher";
import { deriveConsolePhase, formatElapsed, formatLaunchStatusMetric, LaunchConsole } from "./LaunchConsole";
import { instanceSummary, minecraftBaseVersion } from "./instanceSummary";
import { RecentInstances } from "./RecentInstances";

const appearanceMock = vi.hoisted(() => ({
  effects: "full" as "full" | "lite",
  reducedMotion: false,
  reducedTransparency: false,
  highContrast: false,
}));

vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearanceMock }));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ className, children }: { className?: string; children?: ReactNode }) => <div className={className}>{children}</div>,
}));
vi.mock("./InstancePicker", () => ({ InstancePicker: () => <button type="button">Instance picker</button> }));

const homeSheet = parse(readFileSync("src/features/home/home.css", "utf8"));
const tokenSheet = readFileSync("src/design/tokens.css", "utf8");

/** Every declaration of rules whose selector list contains exactly `selector`. */
function declarations(selector: string) {
  const found: Record<string, string> = {};
  homeSheet.walkRules((rule: Rule) => {
    if (!rule.selectors.some((item) => item.trim() === selector)) return;
    rule.walkDecls((declaration) => { found[declaration.prop] = declaration.value; });
  });
  return found;
}

function progress(completed: number, total: number): Progress {
  return { taskId: "launch-fixture", operation: "launch", versionId: "1.21.1", stage: "assets",
    completed, total, bytesCompleted: 0, bytesTotal: 0, message: "" };
}

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  appearanceMock.effects = "full";
  appearanceMock.reducedMotion = false;
  appearanceMock.reducedTransparency = false;
  appearanceMock.highContrast = false;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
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

async function renderConsole(locale: "zh-CN" | "en-US" | "ru-RU", props: { busy?: string; preparing?: boolean; running?: boolean; progress?: Progress | null }) {
  const i18n = createLauncherI18n(locale, locale);
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <LaunchConsole instances={[]} pickerOpen={false} onPickerOpenChange={() => {}} onSelectInstance={() => {}}
      onLaunch={async () => {}} onStop={async () => {}} onCancel={async () => {}} onOpenFolder={() => {}}
      busy={props.busy ?? ""} preparing={props.preparing ?? false} running={props.running ?? false} progress={props.progress ?? null} />
  </I18nextProvider>));
}

describe("launch console progress figure", () => {
  it.each(["zh-CN", "en-US", "ru-RU"] as const)("keeps Doto for the %s percent figure and hides the pill percentage for unknown totals", async (locale) => {
    await renderConsole(locale, { preparing: true, progress: progress(37, 100) });
    const figure = () => container.querySelector<HTMLElement>(".vx-launch-console__progress-text");
    expect(figure()?.textContent).toMatch(/37/);
    expect(figure()?.dataset.matrix).toBe("true");
    expect(container.querySelector(".vx-launch-console__status-text")?.textContent).toMatch(/37\s*\/\s*100/);

    await renderConsole(locale, { preparing: true, progress: progress(5, 0) });
    expect(figure()).toBeNull();
    expect(container.querySelector(".vx-launch-console__status-text")?.textContent).toMatch(/5/);
  });

  it("styles the progress figure in the matrix face", () => {
    expect(declarations(".vx-launch-console__progress-text").font).toBe("var(--type-matrix)");
  });

  it("derives starting at 100% or complete, picks one matching metric, and formats elapsed times", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    expect(deriveConsolePhase({ preparing: false, running: false, progress: null })).toBe("idle");
    expect(deriveConsolePhase({ preparing: true, running: false, progress: progress(3, 10) })).toBe("preparing");
    expect(deriveConsolePhase({ preparing: true, running: false, progress: progress(10, 10) })).toBe("starting");
    expect(deriveConsolePhase({ preparing: true, running: false, progress: { ...progress(2, 10), stage: "complete" } })).toBe("starting");
    expect(deriveConsolePhase({ preparing: false, running: true, progress: progress(10, 10) })).toBe("running");
    // The running event can arrive before the launch promise returns; the
    // in-flight preparation (and its cancel guard) still owns the console.
    expect(deriveConsolePhase({ preparing: true, running: true, progress: progress(3, 10) })).toBe("preparing");

    expect(formatLaunchStatusMetric({ ...progress(5, 10), bytesCompleted: 512, bytesTotal: 1024 }, "en-US", i18n.t)).toBe("512 B / 1 KiB");
    expect(formatLaunchStatusMetric(progress(5, 10), "zh-CN", i18n.t)).toBe("5 / 10 个文件");
    expect(formatLaunchStatusMetric(progress(5, 0), "zh-CN", i18n.t)).toBe("已检查 5 个文件");

    expect(formatElapsed(0)).toBe("0:00");
    expect(formatElapsed(65_000)).toBe("1:05");
    expect(formatElapsed(3_665_000)).toBe("1:01:05");
  });

  it("dissolves between states without an empty capsule or a lingering old layer", async () => {
    vi.useFakeTimers();
    await renderConsole("zh-CN", { running: true });
    const wrap = () => container.querySelector<HTMLElement>(".vx-launch-console__launch-wrap")!;
    const layer = (phase: string) => wrap().querySelector(`[data-launch-content="${phase}"]`);
    expect(layer("running")?.getAttribute("data-visibility")).toBe("visible");

    await renderConsole("zh-CN", {});
    expect(layer("running")?.getAttribute("data-visibility")).toBe("exiting");
    expect(layer("idle")?.getAttribute("data-visibility")).toBe("hidden");
    // The surface colour changes with the content, not after it.
    expect(container.querySelector<HTMLElement>(".vx-launch-console")?.dataset.surface).toBe("idle");

    // The new label starts fading in before the old one has fully gone, so no frame is empty.
    await act(async () => vi.advanceTimersByTime(MOTION.launch.inAtMs));
    expect(MOTION.launch.inAtMs).toBeLessThan(MOTION.launch.outMs);
    expect(layer("idle")?.getAttribute("data-visibility")).toBe("visible");
    expect(layer("running")?.getAttribute("data-visibility")).toBe("exiting");

    await act(async () => vi.advanceTimersByTime(MOTION.launch.outMs - MOTION.launch.inAtMs));
    expect(layer("running")).toBeNull();
    expect(wrap().querySelectorAll("[data-launch-content]")).toHaveLength(1);
  });

  it("sweeps the 260ms underlying ignition frontier on idle -> preparing with zero empty capsule and zero inline style on launch-wrap", async () => {
    vi.useFakeTimers();
    const animateMock = vi.fn((_keyframes: Keyframe[] | PropertyIndexedKeyframes | null, _options?: number | KeyframeAnimationOptions) => ({ cancel: vi.fn() }));
    Object.defineProperty(HTMLElement.prototype, "animate", {
      configurable: true,
      writable: true,
      value: animateMock,
    });

    await renderConsole("en-US", {});
    const wrap = () => container.querySelector<HTMLElement>(".vx-launch-console__launch-wrap")!;
    const surface = () => wrap().querySelector<HTMLElement>(".vx-launch-console__launch")!;
    expect(wrap().getAttribute("style")).toBeNull();

    await renderConsole("en-US", { preparing: true, progress: progress(2, 10) });
    const ignition = surface().querySelector<HTMLElement>(".vx-launch-console__ignition");
    expect(ignition).not.toBeNull();
    expect(wrap().getAttribute("style")).toBeNull();
    expect(surface().style.getPropertyValue("--launch-progress")).toBe("0.2");
    expect(animateMock).toHaveBeenCalledTimes(1);
    expect(animateMock.mock.calls[0][1]).toMatchObject({ duration: MOTION.launch.igniteMs, fill: "forwards" });

    // Every checkpoint from 1ms..260ms must keep at least one visible or exiting content layer.
    const checkpoints = [1, 25, 50, 89, 90, 150, 259, 260];
    let elapsed = 0;
    for (const ms of checkpoints) {
      await act(async () => vi.advanceTimersByTime(ms - elapsed));
      elapsed = ms;
      const visibleOrExiting = [...wrap().querySelectorAll<HTMLElement>("[data-launch-content]")]
        .filter((el) => el.dataset.visibility === "visible" || el.dataset.visibility === "exiting");
      expect(visibleOrExiting.length, `at ${ms}ms`).toBeGreaterThanOrEqual(1);
      if (ms < MOTION.launch.igniteMs) {
        expect(surface().querySelector(".vx-launch-console__ignition"), `at ${ms}ms`).not.toBeNull();
      }
      expect(wrap().getAttribute("style")).toBeNull();
    }
    expect(surface().querySelector(".vx-launch-console__ignition")).toBeNull();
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

  it("moves overflow clipping inside .vx-launch-console__launch and keeps the ignition layer below content", () => {
    const wrapCss = declarations(".vx-launch-console__launch-wrap");
    const launchCss = declarations(".vx-launch-console__launch");
    const ignitionCss = declarations(".vx-launch-console__ignition");
    const contentCss = declarations(".vx-launch-console__content");
    const focusCss = declarations(".vx-launch-console__launch-wrap [data-launch-primary]:focus-visible");

    expect(wrapCss.overflow).toBeUndefined();
    expect(launchCss.overflow).toBe("hidden");
    expect(Number(ignitionCss["z-index"])).toBe(1);
    expect(Number(contentCss["z-index"])).toBe(2);
    expect(focusCss.outline).toBe("var(--focus-ring)");
    expect(focusCss["outline-offset"]).toBe("var(--focus-ring-offset)");
  });

  it("keeps the cancel button and its focus when preparing turns into starting", async () => {
    vi.useFakeTimers();
    await renderConsole("en-US", { preparing: true, progress: progress(5, 10) });
    const cancel = container.querySelector<HTMLButtonElement>('[data-launch-action="preparing"]')!;
    await act(async () => cancel.focus());
    await renderConsole("en-US", { preparing: true, progress: { ...progress(10, 10), stage: "complete" } });
    await act(async () => vi.advanceTimersByTime(300));
    expect(container.querySelector('[data-launch-action="preparing"]')).toBe(cancel);
    expect(document.activeElement).toBe(cancel);
    expect(container.querySelectorAll("[data-launch-content]")).toHaveLength(1);
  });

  it("never shows a zero file count, and keeps the last figure while the game starts", async () => {
    expect(formatLaunchStatusMetric(null, "en-US", ((key: string) => key) as never)).toBe("");
    vi.useFakeTimers();
    const status = () => container.querySelector(".vx-launch-console__status-text")?.textContent ?? "";
    await renderConsole("en-US", { preparing: true, progress: null });
    expect(status()).not.toMatch(/0/);
    await renderConsole("en-US", { preparing: true, progress: progress(10, 10) });
    const figure = status();
    expect(figure).toMatch(/10/);
    await renderConsole("en-US", { preparing: true, progress: { ...progress(0, 0), stage: "complete" } });
    await act(async () => vi.advanceTimersByTime(300));
    expect(status()).toBe(figure);
  });

  it("keeps the elapsed time while the console leaves the running state", async () => {
    vi.useFakeTimers();
    await renderConsole("en-US", { running: true });
    const status = () => container.querySelector(".vx-launch-console__status-text")?.textContent;
    await act(async () => vi.advanceTimersByTime(2000));
    expect(status()).toBe("Running for 0:02");
    await renderConsole("en-US", {});
    expect(status()).toBe("Running for 0:02");
  });

  it("pauses the running timer while hidden and catches up when visible", async () => {
    vi.useFakeTimers();
    let hidden = false;
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
    await renderConsole("en-US", { running: true });
    const status = () => container.querySelector(".vx-launch-console__status-text")?.textContent;
    await act(async () => vi.advanceTimersByTime(1000));
    expect(status()).toBe("Running for 0:01");

    hidden = true;
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    await act(async () => vi.advanceTimersByTime(5000));
    expect(status()).toBe("Running for 0:01");

    hidden = false;
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    expect(status()).toBe("Running for 0:06");
    await act(async () => vi.advanceTimersByTime(1000));
    expect(status()).toBe("Running for 0:07");
  });
});

describe("blocked launch action", () => {
  it("marks the idle launch as blocked only while another operation is busy", async () => {
    const wrap = () => container.querySelector<HTMLElement>(".vx-launch-console__launch-wrap")!;
    await renderConsole("zh-CN", {});
    expect(wrap().hasAttribute("data-blocked")).toBe(false);

    await renderConsole("zh-CN", { busy: "folder.open" });
    expect(wrap().dataset.blocked).toBe("true");
    expect(container.querySelector("[data-launch-primary]")?.getAttribute("aria-disabled")).toBe("true");
    // The 56px block stays in place; the solid surface is the same element.
    expect(wrap().querySelector(".vx-launch-console__launch")).not.toBeNull();

    // Preparation and running keep the accent surface even while busy.
    await renderConsole("zh-CN", { busy: "game.stop", running: true });
    expect(wrap().hasAttribute("data-blocked")).toBe(false);
    await renderConsole("zh-CN", { busy: "folder.open", preparing: true, progress: progress(1, 10) });
    expect(wrap().hasAttribute("data-blocked")).toBe(false);
  });

  it("moves a blocked launch to a neutral fill with a readable, undimmed label", () => {
    const surface = declarations('.vx-launch-console__launch-wrap[data-blocked="true"] > .vx-launch-console__launch');
    expect(surface.background).toBe("var(--fill-selected)");
    expect(surface["box-shadow"]).toContain("var(--border-subtle)");
    const label = declarations('.vx-launch-console__launch-wrap[data-blocked="true"] .vx-button[data-launch-primary]');
    expect(label.color).toBe("var(--text-secondary)");
    expect(label.opacity).toBeUndefined();
    // The short cancel guard still only changes the pointer on the accent fill.
    expect(declarations('.vx-launch-console__launch-wrap .vx-button:is(:disabled,[aria-disabled="true"])').opacity).toBe("1");
  });
});

describe("home identity during the world entrance", () => {
  const coldHiddenSelector = ':root[data-world-intro-mode="cold"]:is([data-world-intro-stage="pending"], [data-world-intro-stage="word"], [data-world-intro-stage="world"]) :is(.vx-home__identity, .vx-home__console-wrap, .vx-home__recent)';
  const coldConsoleSelector = ':root[data-world-intro-mode="cold"][data-world-intro-stage="console"] :is(.vx-home__identity:not([data-picker-open="true"]), .vx-home__console-wrap)';

  it("hides the identity, console, and recents until console stage and springs them in cleanly", () => {
    const hidden = declarations(coldHiddenSelector);
    expect(hidden.opacity).toBe("0");
    expect(hidden.visibility).toBe("hidden");
    const arrived = declarations(coldConsoleSelector);
    expect(arrived.opacity).toBe("1");
    expect(arrived.visibility).toBe("visible");
    expect(arrived["transition-duration"]).toContain("var(--duration-spring-enter)");
    expect(tokenSheet).toContain("--lattice-dot:");
  });

  it("keeps custom-photo Home out of world-intro staging", () => {
    document.documentElement.dataset.worldIntro = "on";
    container.innerHTML = '<div class="vx-app-body"><div class="vx-app-background" data-visible="true"></div>'
      + '<main><section class="vx-home"><div class="vx-home__identity"></div></section></main></div>';
    try {
      const identity = container.querySelector(".vx-home__identity")!;
      expect(identity.matches(coldHiddenSelector)).toBe(false);
    } finally {
      delete document.documentElement.dataset.worldIntro;
    }
  });

  it("draws the character floor from the selected-state fill and restricts color-mix scrim to Lite", () => {
    const floor = declarations(".vx-home__character-floor");
    expect(floor.background).toBe("radial-gradient(ellipse, var(--fill-selected), transparent 70%)");
    // R10 allows color-mix in the features layer only for the Lite-only vignette scrim.
    homeSheet.walkDecls((declaration) => {
      if (!declaration.value.includes("color-mix(")) return;
      const selector = (declaration.parent as Rule).selector;
      expect(selector, `color-mix in ${selector}`).toBe(".vx-home::before");
    });
    expect(declarations('.vx-home:not([data-effects="lite"])::before').content).toBe("none");
  });

  // The instance title and metadata rules belong to the instance-model change,
  // which restyles them; their two size aliases move with it.
  it("uses only current tokens in the home stylesheet outside the instance identity rules", () => {
    const css = readFileSync("src/features/home/home.css", "utf8");
    for (const alias of ["--bg-base", "--bg-raised", "--hairline", "--surface-hover", "--text-sm", "--text-md", "--text-xl"])
      expect(css, alias).not.toContain(`var(${alias}`);
    expect(tokenSheet).toContain("--text-display: 40px;");
    expect(declarations(".vx-home__console-name").font).toBe("var(--type-display)");
    expect(declarations(".vx-recent-card").height).toBe("var(--row-lg)");
    expect(declarations(".vx-launch-console__folder").width).toBe("var(--control-two-line)");
  });
});

describe("recent instances", () => {
  const base: Instance = { id: "a", name: "A", versionId: "1.21.1", gameDirectory: "C:\\Fixture",
    createdAt: "2026-10-25T08:00:00Z", category: "", iconPath: null, notes: "", maxMemoryMb: null, javaPath: null,
    jvmArguments: null, screenWidth: null, screenHeight: null, totalPlayTime: 0, loader: "vanilla", loaderVersion: "" };
  const instances = [base, { ...base, id: "b", name: "B" }];

  it("announces which recent instance is running and keeps its indicator visible in forced colors", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(<I18nextProvider i18n={i18n}>
      <RecentInstances instances={[...instances, { ...base, id: "c", name: "C" }]} selectedId="a"
        runningIds={new Set(["b"])} onSelect={() => {}} />
    </I18nextProvider>));
    expect(container.querySelector('[data-instance-id="b"] .sr-only')?.textContent).toBe("Running");
    expect(container.querySelector('[data-instance-id="c"]')?.textContent).not.toContain("Running");

    let outline: string | undefined;
    homeSheet.walkAtRules("media", (rule) => {
      if (rule.params !== "(forced-colors: active)") return;
      rule.walkRules(".vx-recent-card .vx-launch-console__status-dot", (marker) => {
        marker.walkDecls("outline", (declaration) => { outline = declaration.value; });
      });
    });
    expect(outline).toContain("CanvasText");
  });

  it("excludes the selected instance and renders the instance icon inside the compact card", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    await act(async () => root.render(<I18nextProvider i18n={i18n}>
      <RecentInstances instances={instances} selectedId="a" onSelect={() => {}} />
    </I18nextProvider>));
    expect(container.querySelector('[data-instance-id="a"]')).toBeNull();
    expect(container.querySelector('[data-instance-id="b"]')).not.toBeNull();
    const icon = container.querySelector(".vx-recent-card__icon .vx-instance-icon-tile");
    expect(icon).not.toBeNull();
  });

  it("keeps focus in Recent instances when the focused card is selected and removed", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    function Selection() {
      const [selectedId, setSelectedId] = useState("a");
      return <RecentInstances instances={instances} selectedId={selectedId} onSelect={setSelectedId} />;
    }
    await act(async () => root.render(<I18nextProvider i18n={i18n}><Selection /></I18nextProvider>));
    const recent = container.querySelector<HTMLButtonElement>('[data-instance-id="b"]')!;
    await act(async () => { recent.focus(); recent.click(); });
    expect(recent.isConnected).toBe(false);
    expect(document.activeElement).toBe(container.querySelector("#recent-instances-title"));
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
    // Year-numbered releases, in this launcher's own and in Fabric's naming.
    ["26.2-fabric-0.19.3", "26.2"],
    ["fabric-loader-0.19.3-26.2", "26.2"],
    ["26.3-snapshot-9", "26.3-snapshot-9"],
    ["27.1.1-rc-1", "27.1.1-rc-1"],
    // A loader build number alone is not a game version.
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
