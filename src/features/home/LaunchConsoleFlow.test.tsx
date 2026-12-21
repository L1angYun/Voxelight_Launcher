// @vitest-environment jsdom
import { act, type HTMLAttributes } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import type { Progress } from "../../lib/launcher";
import { LaunchConsole } from "./LaunchConsole";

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

function progress(stage: string, completed: number, total: number, bytesCompleted = 0, bytesTotal = 0): Progress {
  return {
    taskId: "launch-fixture", operation: "launch", versionId: "1.21.1", stage,
    completed, total, bytesCompleted, bytesTotal, message: "",
  };
}

let root: Root;
let container: HTMLDivElement;
let i18n: Awaited<ReturnType<typeof createLauncherI18n>>;

beforeEach(async () => {
  appearanceMock.effects = "full";
  appearanceMock.reducedMotion = false;
  appearanceMock.reducedTransparency = false;
  appearanceMock.highContrast = false;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  Object.defineProperty(globalThis, "Animation", { configurable: true, value: undefined });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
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

async function renderConsole(props: { preparing?: boolean; progress?: Progress | null }) {
  await act(async () => root.render(
    <I18nextProvider i18n={i18n}>
      <LaunchConsole
        onLaunch={async () => {}} onStop={async () => {}} onCancel={async () => {}}
        busy="" preparing={props.preparing ?? false} running={false} progress={props.progress ?? null}
      />
    </I18nextProvider>,
  ));
}

const stageLabel = () => container.querySelector<HTMLElement>(".vx-launch-console__stage")?.textContent ?? "";
const percent = () => container.querySelector<HTMLElement>(".vx-launch-console__progress-text")?.textContent ?? "";
const statusLine = () => container.querySelector<HTMLElement>(".vx-launch-console__status-line")!;
const statusText = () => container.querySelector<HTMLElement>(".vx-launch-console__status-text")?.textContent ?? "";
const field = () => container.querySelector<HTMLElement>('.vx-launch-console__field[role="progressbar"]')!;

describe("launch stage completion", () => {
  it("Aurora preserves the launch reading when a new batch revises the totals", async () => {
    vi.useFakeTimers();
    appearanceMock.reducedMotion = true;
    const readings: number[] = [];
    for (const event of [
      progress("download", 4, 10, 512, 1024),
      progress("assets", 1, 10),
      progress("assets", 1, 40),
      progress("assets", 0, 0),
      progress("java-check", 0, 0),
    ]) {
      await renderConsole({ preparing: true, progress: event });
      readings.push(Number(field().getAttribute("aria-valuenow")));
    }
    expect(readings).toEqual([30, 30, 30, 30, 40]);
  });

  it("finishes the download stage at 100%, holds, then crossfades to starting and lets the bytes leave", async () => {
    vi.useFakeTimers();
    await renderConsole({ preparing: true, progress: progress("download", 89, 100, 512, 1024) });
    expect(statusText()).toBe("512 B / 1 KiB");

    await renderConsole({ preparing: true, progress: progress("complete", 100, 100, 1024, 1024) });
    // The download stage reaches 100% and stays on screen with its own bytes.
    expect(stageLabel()).toContain("Downloading files");
    expect(percent()).toBe("100%");
    expect(field().getAttribute("aria-valuenow")).toBe("100");
    expect(statusText()).toBe("1 KiB / 1 KiB");
    expect(statusLine().dataset.visibility).toBe("visible");
    expect(container.querySelector('[data-launch-stage-layer="out"]')).toBeNull();

    await act(async () => vi.advanceTimersByTime(200));
    expect(stageLabel()).toContain("Downloading files");
    expect(percent()).toBe("100%");

    // After the hold the next label replaces it by crossfade (old label fades out).
    await act(async () => vi.advanceTimersByTime(200));
    const outgoing = container.querySelector<HTMLElement>('[data-launch-stage-layer="out"]');
    expect(outgoing).not.toBeNull();
    expect(outgoing?.style.opacity).toBeDefined();
    expect(outgoing?.textContent).toContain("Downloading files");
    expect(container.querySelector('[data-launch-stage-layer="in"]')?.textContent).toContain("Starting the game");

    await act(async () => vi.advanceTimersByTime(1000));
    expect(stageLabel()).toContain("Starting the game");
    expect(container.querySelector(".vx-launch-console__progress-text")).toBeNull();
    // The byte line belonged to the download stage, so it is gone in starting.
    expect(statusLine().dataset.visibility).toBe("hidden");
    expect(statusText()).toBe("");
  });

  it("crossfades a finished stage's label and secondary line into the next preparing stage", async () => {
    vi.useFakeTimers();
    await renderConsole({ preparing: true, progress: progress("download", 4, 10, 512, 1024) });
    await renderConsole({ preparing: true, progress: progress("assets", 1, 10, 0, 0) });
    expect(stageLabel()).toContain("Downloading files");
    expect(percent()).toBe("30%");
    expect(statusText()).toBe("512 B / 1 KiB");

    await act(async () => vi.advanceTimersByTime(90));
    expect(container.querySelector('[data-launch-stage-layer="in"]')?.textContent).toContain("Preparing assets");
    expect(statusLine().dataset.visibility).toBe("hidden");
    expect(statusText()).toBe("512 B / 1 KiB");
    await act(async () => vi.advanceTimersByTime(500));
    expect(stageLabel()).toBe("Preparing assets");
    expect(statusLine().dataset.visibility).toBe("visible");
    expect(statusText()).toBe("1 / 10 files");
  });

  it("keeps one Aurora launch moving forward across batches and resets for the next launch", async () => {
    vi.useFakeTimers();
    const steps = [
      ["metadata", 0, 0, 0], ["download", 4, 10, 28], ["download", 1, 20, 28],
      ["assets", 10, 10, 40], ["java-check", 0, 0, 40], ["java-runtime", 4, 10, 48],
      ["natives", 0, 0, 60], ["account-check", 0, 0, 80], ["complete", 1, 1, 100],
    ] as const;
    for (const [stage, done, total, expected] of steps) {
      await renderConsole({ preparing: true, progress: progress(stage, done, total) });
      await act(async () => vi.advanceTimersByTime(600));
      expect(Number(field().getAttribute("aria-valuenow")), stage).toBe(expected);
      expect(field().dataset.phase === "starting", stage).toBe(stage === "complete");
      if (expected && expected < 100) expect(percent()).toBe(`${expected}%`);
    }
    await renderConsole({ preparing: false });
    await act(async () => vi.advanceTimersByTime(700));
    await renderConsole({ preparing: true, progress: progress("download", 1, 10) });
    expect(field().getAttribute("aria-valuenow")).toBe("22");
  });

  it("Aurora drops a held handoff as soon as a fresh task begins", async () => {
    vi.useFakeTimers();
    await renderConsole({ preparing: true, progress: progress("natives", 1, 2) });
    await renderConsole({ preparing: true, progress: progress("starting", 0, 0) });
    expect(field().getAttribute("aria-valuenow")).toBe("100");
    await renderConsole({ preparing: true, progress: null });
    expect(field().getAttribute("aria-valuenow")).toBeNull();
    expect(field().closest<HTMLElement>(".vx-launch-console__launch")?.style.getPropertyValue("--launch-fill")).toBe("0");
    await renderConsole({ preparing: true, progress: { ...progress("metadata", 1, 10), taskId: "aurora-retry" } });
    expect(field().getAttribute("aria-valuenow")).toBe("2");
    await act(async () => vi.advanceTimersByTime(600));
    expect(percent()).toBe("2%");
  });

  it("zeroes the hold and crossfade in the none motion tier", async () => {
    vi.useFakeTimers();
    appearanceMock.reducedMotion = true;
    await renderConsole({ preparing: true, progress: progress("download", 89, 100, 512, 1024) });
    await renderConsole({ preparing: true, progress: progress("complete", 100, 100, 1024, 1024) });
    expect(stageLabel()).toContain("Starting the game");
    expect(container.querySelector(".vx-launch-console__progress-text")).toBeNull();
    expect(statusLine().dataset.visibility).toBe("hidden");
    expect(container.querySelector('[data-launch-stage-layer="out"]')).toBeNull();
  });

  it("shortens the hold in the fade tier", async () => {
    vi.useFakeTimers();
    appearanceMock.reducedTransparency = true;
    await renderConsole({ preparing: true, progress: progress("download", 89, 100, 512, 1024) });
    await renderConsole({ preparing: true, progress: progress("complete", 100, 100, 1024, 1024) });
    expect(stageLabel()).toContain("Downloading files");
    await act(async () => vi.advanceTimersByTime(250));
    expect(container.querySelector('[data-launch-stage-layer="in"]')?.textContent).toContain("Starting the game");
    await act(async () => vi.advanceTimersByTime(400));
    expect(stageLabel()).toBe("Starting the game");
  });
});

type LineProps = { preparing?: boolean; running?: boolean; runningStatus?: string; startingAgain?: boolean; progress?: Progress | null };

async function renderLine(props: LineProps) {
  await act(async () => root.render(
    <I18nextProvider i18n={i18n}>
      <LaunchConsole
        onLaunch={async () => {}} onStop={async () => {}} onCancel={async () => {}}
        busy="" preparing={props.preparing ?? false} running={props.running ?? false}
        runningStatus={props.runningStatus} startingAgain={props.startingAgain}
        progress={props.progress ?? null}
      />
    </I18nextProvider>,
  ));
}

/** The line's words and visibility every 10 ms for a second. */
async function sampleLine() {
  const samples = [{ text: statusText(), visibility: statusLine().dataset.visibility }];
  for (let at = 0; at < 1000; at += 10) {
    await act(async () => vi.advanceTimersByTime(10));
    samples.push({ text: statusText(), visibility: statusLine().dataset.visibility });
  }
  return samples;
}

/** Words may only change once the line has faded out. */
function cuts(samples: { text: string; visibility?: string }[]) {
  return samples.flatMap((sample, index) => {
    const before = samples[index - 1];
    return before && before.text !== sample.text && before.visibility === "visible"
      ? [`${JSON.stringify(before.text)} -> ${JSON.stringify(sample.text)} at ${index * 10} ms`]
      : [];
  });
}

describe("the status line on a launch's other edges", () => {
  it("fades a running game's memory out when the game ends instead of dropping it", async () => {
    vi.useFakeTimers();
    await renderLine({ running: true, runningStatus: "Memory 4 GB" });
    await act(async () => vi.advanceTimersByTime(1000));
    expect(statusText()).toBe("Memory 4 GB");
    // The game ends: the parent stops passing what it showed.
    const exit = renderLine({ running: false });
    await exit;
    const samples = [{ text: statusText(), visibility: statusLine().dataset.visibility }, ...await sampleLine()];
    expect(samples[0], "the words stay for the fade").toEqual({ text: "Memory 4 GB", visibility: "hidden" });
    expect(cuts(samples)).toEqual([]);
    expect(samples.at(-1)).toEqual({ text: "Ready", visibility: "visible" });
  });

  it("fades over to the automatic restart's words instead of swapping them in place", async () => {
    vi.useFakeTimers();
    await renderLine({});
    await act(async () => vi.advanceTimersByTime(1000));
    expect(statusText()).toBe("Ready");
    const before = { text: statusText(), visibility: statusLine().dataset.visibility };
    await renderLine({ preparing: true, startingAgain: true });
    const samples = [before, { text: statusText(), visibility: statusLine().dataset.visibility }, ...await sampleLine()];
    expect(cuts(samples)).toEqual([]);
    expect(samples.at(-1)).toEqual({ text: "Starting the game again\u2026", visibility: "visible" });
    // A new stage of the restart keeps its words where they are.
    await renderLine({ preparing: true, startingAgain: true, progress: progress("download", 10, 100, 128, 1024) });
    const later = await sampleLine();
    expect(later.every((sample) => sample.visibility === "visible" && sample.text === "Starting the game again\u2026"), JSON.stringify(later.slice(0, 5))).toBe(true);
  });

  it("keeps the same words in place when a launch ends before its first figures", async () => {
    vi.useFakeTimers();
    await renderLine({});
    await act(async () => vi.advanceTimersByTime(1000));
    await renderLine({ preparing: true });
    await act(async () => vi.advanceTimersByTime(1000));
    expect(statusText()).toBe("Ready");
    await renderLine({ preparing: false });
    const samples = [{ text: statusText(), visibility: statusLine().dataset.visibility }, ...await sampleLine()];
    expect(samples.every((sample) => sample.text === "Ready" && sample.visibility === "visible"), JSON.stringify(samples.filter((sample) => sample.visibility !== "visible").slice(0, 3))).toBe(true);
  });
});
