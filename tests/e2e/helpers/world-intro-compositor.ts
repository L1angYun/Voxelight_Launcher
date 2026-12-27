// SPDX-License-Identifier: GPL-3.0-only
import type { Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { analyzeTextContrast, bracketIntroFrames, collectTextContrastMetadata,
  glyphHidingStyle, introWindowMissed, isFullyPainted,
  type ContrastTarget, type TextContrastMetadata, type WorldContrastReport, type WorldContrastState } from "./world-contrast-probe";

interface IntroStore {
  /** Fully painted console-stage samples taken while the entrance is still on. */
  observations: TextContrastMetadata[];
  final?: TextContrastMetadata;
  offAt?: number;
  lastState: WorldContrastState;
  seenOn: boolean;
  finished: boolean;
  metadataErrors: string[];
  dispose(): void;
}
interface ScreencastFrame {
  data: string;
  metadata: { timestamp?: number; pageScaleFactor: number; deviceWidth: number; deviceHeight: number;
    offsetTop: number; scrollOffsetX: number; scrollOffsetY: number };
  sessionId: number;
}
/**
 * The entrance shows its console stage for a fixed time and the text reveal
 * has to finish inside it. Even with two painted observations, the compositor
 * can skip the interval between them. Only a missed sampling window gets
 * another cold load. A failed measurement is reported immediately.
 */
export class IntroWindowMissed extends Error {}
export interface IntroContrastCapture {
  capture(path: string): Promise<WorldContrastReport>;
  dispose(): Promise<void>;
}
/** This function is serialized into the next document, before application code. */
function initializeIntroObserver(options: { key: string; css: string; targets: ContrastTarget[] },
  collect: (targets: ContrastTarget[]) => TextContrastMetadata,
  fullyPainted: (metadata: TextContrastMetadata) => boolean) {
  const host = window as unknown as Record<string, IntroStore>;
  const style = document.createElement("style"); style.textContent = options.css;
  const postIntroWaitMs = 1500;
  let frame = 0, disposed = false, offPerfAt: number | null = null;
  const styleObserver = new MutationObserver(installStyle);
  const introObserver = new MutationObserver(noteOff);
  function installStyle() {
    if (document.head && !style.isConnected) { document.head.prepend(style); styleObserver.disconnect(); }
  }
  const store: IntroStore = { observations: [], lastState: {}, seenOn: false, finished: false,
    metadataErrors: [],
    dispose() { disposed = true; cancelAnimationFrame(frame); styleObserver.disconnect(); introObserver.disconnect(); style.remove(); } };
  host[options.key] = store;
  styleObserver.observe(document, { childList: true, subtree: true });
  introObserver.observe(document, { attributes: true, subtree: true, attributeFilter: ["data-world-intro"] });
  installStyle();
  function noteOff() {
    if (!store.seenOn || store.offAt !== undefined || document.documentElement?.dataset.worldIntro !== "off") return;
    // Epoch timestamps are comparable with the CDP compositor timestamps. The
    // first off sample also starts the bounded wait for the fully painted state.
    offPerfAt = performance.now();
    store.offAt = performance.timeOrigin + offPerfAt;
  }
  function sample() {
    if (disposed) return;
    installStyle();
    noteOff();
    const scene = document.querySelector<HTMLElement>(".vx-global-scene");
    const intro = document.documentElement?.dataset.worldIntro;
    store.lastState = { theme: document.documentElement?.dataset.theme, intro, stage: document.documentElement?.dataset.worldIntroStage,
      phase: scene?.dataset.worldPhase, front: scene?.dataset.worldFront,
      frames: scene?.dataset.worldFrames, tier: scene?.dataset.worldTier, material: scene?.dataset.worldMaterial,
      epochMs: performance.timeOrigin + performance.now(), now: performance.now() };
    if (intro === "on") {
      store.seenOn = true;
      const stage = document.documentElement?.dataset.worldIntroStage;
      const canvas = scene?.querySelector<HTMLCanvasElement>(".world-scene__canvas");
      const box = canvas?.getBoundingClientRect();
      if (stage === "console" && style.isConnected && scene?.dataset.worldTier === "animated" &&
        scene.dataset.worldMaterial === "lattice" && Number(scene.dataset.worldFrames) > 0 &&
        box && box.width > 0 && box.height > 0 && canvas?.checkVisibility() && document.fonts.status === "loaded") {
        // Avoid glyph layout and color readback while these wrappers are fading.
        const reveal = document.querySelectorAll(".vx-home__identity, .vx-home__console-wrap");
        if ([...reveal].some(element => Number(getComputedStyle(element).opacity) < .999)) {
          frame = requestAnimationFrame(sample);
          return;
        }
        try {
          const metadata = collect(options.targets);
          // State is read from the current document in this RAF, never inferred
          // from the eventual arrival time of a MutationObserver notification.
          if (metadata.before.intro === "on" && metadata.before.stage === "console" && fullyPainted(metadata))
            store.observations.push(metadata);
        } catch (error) {
          if (store.metadataErrors.length < 8) store.metadataErrors.push(String(error));
        }
      }
    } else if (offPerfAt !== null) {
      try {
        if (style.isConnected && document.fonts.status === "loaded") {
          const metadata = collect(options.targets);
          if (metadata.before.intro === "off" && fullyPainted(metadata)) store.final = metadata;
        }
      } catch (error) {
        if (store.metadataErrors.length < 8) store.metadataErrors.push(String(error));
      }
      store.finished = Boolean(store.final) || performance.now() - offPerfAt >= postIntroWaitMs;
    }
    if (!store.finished) frame = requestAnimationFrame(sample);
  }
  frame = requestAnimationFrame(sample);
}

/**
 * Begin streaming before goto. The chosen PNG is a real compositor swap
 * bracketed by two fully painted observations. Capture return time is
 * deliberately independent of the 2.5-second entrance deadline.
 */
export async function prepareIntroContrast(page: Page, targets: ContrastTarget[]): Promise<IntroContrastCapture> {
  const viewport = page.viewportSize();
  if (!viewport) throw new Error("Set a fixed CSS viewport before preparing intro contrast");
  const key = `__voxelightIntroContrast_${Date.now().toString(36)}_${Math.random().toString(36).slice(2)}`;
  const session = await page.context().newCDPSession(page);
  const frames: Array<ScreencastFrame & { receivedEpochMs: number }> = [];
  let disposed = false, captured = false, identifier: string | undefined;
  const receive = (event: ScreencastFrame) => {
    // Acknowledge immediately; PNG decoding and analysis happen after streaming.
    void session.send("Page.screencastFrameAck", { sessionId: event.sessionId }).catch(() => {});
    if (!disposed) frames.push({ ...event, receivedEpochMs: Date.now() });
  };
  async function dispose() {
    if (disposed) return;
    disposed = true; session.off("Page.screencastFrame", receive);
    if (!page.isClosed()) await page.evaluate(key => {
      const host = window as unknown as Record<string, IntroStore>;
      host[key]?.dispose(); delete host[key];
    }, key).catch(() => {});
    await session.send("Page.stopScreencast").catch(() => {});
    if (identifier) await session.send("Page.removeScriptToEvaluateOnNewDocument", { identifier }).catch(() => {});
    await session.detach().catch(() => {}); frames.length = 0;
  }
  try {
    await session.send("Page.enable");
    const source = `(${initializeIntroObserver.toString()})(${JSON.stringify({ key, css: glyphHidingStyle(targets), targets })},${collectTextContrastMetadata.toString()},${isFullyPainted.toString()});`;
    ({ identifier } = await session.send("Page.addScriptToEvaluateOnNewDocument", { source }));
    session.on("Page.screencastFrame", receive);
    await session.send("Page.startScreencast", { format: "png", maxWidth: viewport.width, maxHeight: viewport.height, everyNthFrame: 1 });
  } catch (error) { await dispose(); throw error; }
  return {
    dispose,
    async capture(path) {
      if (disposed || captured) throw new Error("An intro compositor capture can be consumed once");
      captured = true;
      try {
        await page.waitForFunction(key => (window as unknown as Record<string, IntroStore>)[key]?.finished,
          key, { timeout: 15_000, polling: 50 });
        await session.send("Page.stopScreencast");
        // Drain already encoded notifications without extending or freezing intro.
        await new Promise(resolve => setTimeout(resolve, 50));
        const observed = await page.evaluate(key => {
          const store = (window as unknown as Record<string, IntroStore>)[key];
          return { observations: store.observations, final: store.final,
            offAt: store.offAt, lastState: store.lastState, metadataErrors: store.metadataErrors };
        }, key);
        const after = await page.evaluate(collectTextContrastMetadata, targets);
        const timedFrames = frames.filter(frame => Number.isFinite(frame.metadata.timestamp))
          .map(frame => ({ frame, timestampEpochMs: frame.metadata.timestamp! * 1000 }));
        const candidates = bracketIntroFrames(timedFrames, observed.observations, observed.final, observed.offAt!);
        const missed = !observed.metadataErrors.length && introWindowMissed(timedFrames, observed.observations, observed.final);
        const Failure = missed ? IntroWindowMissed : Error;
        if (!candidates.length) throw new Failure(`No real compositor frame is bracketed by a fully painted console-stage observation: ${JSON.stringify({
          frames: frames.length, introObservations: observed.observations.length, offAt: observed.offAt,
          firstPaintedAt: observed.observations[0]?.epochMs, lastFrameAt: timedFrames.at(-1)?.timestampEpochMs,
          finalAt: observed.final?.epochMs, lastState: observed.lastState, metadataErrors: observed.metadataErrors })}`);
        const analyzed = candidates.map(candidate => {
          const geometry = candidate.frame.frame.metadata;
          if (geometry.pageScaleFactor !== 1 || geometry.offsetTop !== 0 || geometry.scrollOffsetX !== 0 ||
            geometry.scrollOffsetY !== 0 || geometry.deviceWidth !== viewport.width || geometry.deviceHeight !== viewport.height)
            throw new Error("Intro screencast geometry does not match the measured CSS viewport");
          const data = Buffer.from(candidate.frame.frame.data, "base64");
          return { candidate, data, report: analyzeTextContrast(data, candidate.before, after.before) };
        });
        // Retain the worst contrast margin across all proven intro frames.
        analyzed.sort((left, right) => Math.min(...left.report.regions.map(region => region.contrast / region.minimum)) -
          Math.min(...right.report.regions.map(region => region.contrast / region.minimum)));
        const chosen = analyzed[0], bracket = chosen.candidate;
        chosen.report.frameEvidence = { source: "CDP Page.screencastFrame", timestampEpochMs: bracket.frame.timestampEpochMs,
          receivedEpochMs: bracket.frame.frame.receivedEpochMs, metadata: bracket.frame.frame.metadata,
          domBefore: bracket.before.before, domAfter: bracket.after.before, bracket: bracket.kind,
          beforeEpochMs: bracket.before.epochMs, afterEpochMs: bracket.after.epochMs, offEpochMs: observed.offAt,
          candidateFrames: candidates.length, introObservations: observed.observations.length, observedFrames: frames.length,
          selection: "lowest contrast margin among the fully painted console-stage compositor frames",
          candidateTimestampsEpochMs: candidates.map(candidate => candidate.frame.timestampEpochMs) };
        await writeFile(path, chosen.data);
        return chosen.report;
      } finally { await dispose(); }
    },
  };
}

/**
 * Load the app cold and measure its entrance. Only a missed sampling window
 * (IntroWindowMissed) is measured again, on one more cold load: any other
 * failure, a contrast below the floor included, fails at once.
 */
export async function captureIntroOnLoad(page: Page, targets: ContrastTarget[], path: string, attempts = 2): Promise<WorldContrastReport> {
  for (let attempt = 1; ; attempt += 1) {
    const recorder = await prepareIntroContrast(page, targets);
    try {
      await page.goto("/", { waitUntil: "commit" });
      return await recorder.capture(path);
    } catch (error) {
      if (!(error instanceof IntroWindowMissed) || attempt >= attempts) throw error;
    } finally { await recorder.dispose(); }
  }
}
