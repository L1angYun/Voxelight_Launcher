// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useLayoutEffect, useRef } from "react";
import type { EffectsLevel } from "../lib/launcher";
import { MOTION } from "../design/motion";
import { createWorldDirector, type WorldFrame } from "./world/worldDirector";
import { createWorldRenderer, type RGB, type WorldPalette, type WorldRenderer } from "./world/renderer";
import { schedulePsoPrewarm } from "./world/psoPrewarm";
import { createFrameBudget, nextTier, selectTier, type Tier } from "./world/qualityTier";
import type { WorldMaterial, WorldPage, WorldPhase, WorldSceneId } from "./world/types";
import { isBlankHover, isBlankPress } from "./world/pointerTarget";
import { publishWorldAvailability, publishWorldPaused } from "./world/worldAvailability";
import { WORLD_INTRO_REPLAY_EVENT } from "./world/worldReplay";
import { getIntroStage, predictColdIntroEligible, publishIntroStage, type IntroMode } from "./world/introStage";
import { introStageAt } from "./world/introTimeline";
import { createWordmarkPainter, type WordmarkPainter } from "./world/wordmarkPainter";
import {
  isInstanceIconFamily,
  WORLD_GLYPH_EVENT,
  WORLD_GLYPH_INTERRUPT_EVENT,
  type WorldGlyphEventDetail,
} from "./world/glyphConstellation";
import "./WorldScene.css";

// Claimed by the first scheduled draw or pending commitment, so StrictMode's
// disposable setup cannot consume the entrance. A real remount never replays it.
let introConsumed = false;

export interface WorldSceneProps {
  phase: WorldPhase; fraction: number | null; page: WorldPage; scene: WorldSceneId; material: WorldMaterial;
  className?: string; paused?: boolean; effects?: EffectsLevel; reducedMotion?: boolean;
  /** Download finished, JVM booting: the world holds its frontier and breathes (C14). */
  starting?: boolean;
  ambientTint?: string;
  homeCommitted?: boolean;
  scenic?: boolean;
  onHomeAnchorFrame?: () => void;
}
function rgb(value: string, fallback: RGB): RGB {
  const hex = value.trim().match(/^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i)?.[1];
  if (hex) {
    const expanded = hex.length === 3 ? Array.from(hex, digit => digit + digit).join("") : hex;
    return [0, 2, 4].map(offset => parseInt(expanded.slice(offset, offset + 2), 16) / 255) as [number, number, number];
  }
  const channels = value.match(/^rgba?\(\s*([\d.]+)(%)?[,\s]+([\d.]+)(%)?[,\s]+([\d.]+)(%)?/i);
  if (!channels) return fallback;
  return [1, 3, 5].map(index => Math.min(1, Number(channels[index]) / (channels[index + 1] ? 100 : 255))) as [number, number, number];
}
function palette(ambientTint?: string): WorldPalette {
  const root = document.documentElement, style = getComputedStyle(root);
  const light = root.dataset.theme === "light";
  const base = rgb(style.getPropertyValue("--world-ink"), light ? [.953, .945, .922] : [.027, .031, .043]);
  const warm = rgb(style.getPropertyValue("--optical-warm"), [154 / 255, 113 / 255, 83 / 255]);
  const cold = rgb(style.getPropertyValue("--optical-cold"), [96 / 255, 110 / 255, 155 / 255]);
  const ambient = ambientTint ? rgb(ambientTint, base) : base;
  return { light, ink: light ? base : [7 / 255, 8 / 255, 11 / 255], point: light ? rgb(style.getPropertyValue("--text-primary"), [.14, .145, .13]) : [236 / 255, 231 / 255, 218 / 255],
    accent: rgb(style.getPropertyValue("--accent"), [0, 120 / 255, 212 / 255]), haze: light ? base : [.25, .27, .32], ambient, warm, cold };
}
function cubicCss(values: readonly [number, number, number, number]): string {
  return `cubic-bezier(${values.join(", ")})`;
}
function isModifierKey(event: KeyboardEvent): boolean {
  return ["Shift", "Control", "Alt", "Meta", "CapsLock", "NumLock", "ScrollLock"].includes(event.key)
    || event.ctrlKey || event.metaKey || event.altKey;
}

export function WorldScene(props: WorldSceneProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const current = useRef(props); current.current = props;
  const runtime = useRef<{ update(force?: boolean): void } | null>(null);

  useLayoutEffect(() => {
    const html = document.documentElement;
    if (introConsumed || getIntroStage().stage !== "off") return;
    const input = current.current;
    const reducedMotion = Boolean(input.reducedMotion || html.dataset.reducedMotion === "true");
    const highContrast = html.dataset.highContrast === "true";
    if (predictColdIntroEligible({
      page: input.page,
      phase: input.phase,
      effects: input.effects ?? "full",
      material: input.material,
      reducedMotion,
      highContrast,
      customBackgroundShown: Boolean(input.paused),
    })) {
      publishIntroStage("pending", "cold");
    } else if (getIntroStage().stage === "off") {
      publishIntroStage("off", null);
    }
  }, []);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const makeCanvas = () => {
      const node = document.createElement("canvas");
      node.className = "world-scene__canvas";
      node.width = 0;
      node.height = 0;
      return node;
    };
    // Reuse an existing live canvas across StrictMode remounts so only one
    // WebGL2 context is created; unloadRenderer swaps in a fresh canvas after
    // explicit WEBGL_lose_context in Lite mode.
    let activeCanvas = host.querySelector<HTMLCanvasElement>(":scope > canvas.world-scene__canvas") ?? makeCanvas();
    if (!activeCanvas.parentNode) host.append(activeCanvas);
    const html = document.documentElement;
    const query = (text: string) => typeof window.matchMedia === "function" ? window.matchMedia(text) : null;
    const reduce = query("(prefers-reduced-motion: reduce)"), contrast = query("(prefers-contrast: more)"), forced = query("(forced-colors: active)"), fine = query("(any-pointer: fine)");
    let disposed = false, lost = false, visible = true, animation: number | null = null;
    let drawn = 0, lastDraw: number | null = null, downgrades = 0, lastKey = "", lastPalette = "";
    let needsSubmission = false, gpuComplete = false;
    let lastGpuAt: number | null = null, lastSubmissionAt: number | null = null, skippedSubmissions = 0;
    let budgetSource: "gpu" | "submission" | null = null;
    let lastRafAt: number | null = null;
    const rafIntervals: number[] = [];
    const submissionBudget = () => {
      const sorted = [...rafIntervals].sort((a, b) => a - b), middle = Math.floor(sorted.length / 2);
      const cadence = sorted.length ? sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2 : 1000 / 60;
      return cadence * 1.25;
    };
    let width = 1, height = 1, tier: Tier = selectTier({ webgl2: false, floatTargets: false, effects: current.current.effects ?? "full", reducedMotion: false, highContrast: false });
    let lastLayoutKey = "", trackedAnchor: Element | null = null;
    let lastAnchorNdc: [number, number] = [.62, -.66];
    let hasMeasuredAnchor = false;
    let homeAnchorDeadlineReached = false;
    let homeAnchorTimer: ReturnType<typeof setTimeout> | null = null;
    let homeFrameReported = false;
    let previousPhase = current.current.phase;
    let previousPaused = Boolean(current.current.paused);
    let previousPage = current.current.page;
    let previousScene = current.current.scene;
    let previousMaterial = current.current.material;
    // A phase change wakes the world even while the window is unfocused (real exit); the
    // unfocused pause may only resume after the transition has landed.
    let wakeUntilSettled = false;
    let paletteDirty = true;
    let lastVisualKey = "";
    let renderer: WorldRenderer | null = null;
    let prewarmScheduled = false, prewarmCancel: (() => void) | null = null;
    let unsupported = false;
    let glyphBudgetPaused = false;
    let submittedScene: WorldSceneId | "transition" | "unavailable" = "unavailable";
    let pointerBound = false;
    let introPending = false;
    let introMode: IntroMode | null = null;
    let introT0: number | null = null;
    let coldConsolePaintAtMs: number | undefined;
    let introWorldStarted = false;
    let pendingTimer: ReturnType<typeof setTimeout> | null = null;
    let deadlineTimer: ReturnType<typeof setTimeout> | null = null;
    let skipTimer: ReturnType<typeof setTimeout> | null = null;
    let wordmark: WordmarkPainter | null = null;
    let canvasAnim: Animation | null = null;
    let revealState: "hidden" | "reveal" | "shown" = "hidden";
    let hoverSuppressUntil = 0;
    let held: { id: number; start: number; x: number; y: number; moved: number } | null = null;
    let budget = createFrameBudget(16.7);
    const userInputs = () => ({
      phase: current.current.phase, fraction: current.current.fraction, page: current.current.page,
      scene: current.current.scene, material: current.current.material, scenic: Boolean(current.current.scenic),
      starting: Boolean(current.current.starting),
    });
    const requestedInputs = () => ({ ...userInputs(), material: !renderer?.capabilities.floatTargets || tier?.forceSolid ? "solid" as WorldMaterial : current.current.material });
    const director = createWorldDirector(userInputs());
    let lastFrame = director.step(0, performance.now());
    const permitted = () => !disposed && !lost && (!current.current.paused || wakeUntilSettled) && !document.hidden && visible;
    const replayEligible = () => Boolean(renderer) && !lost && !current.current.paused && tier?.kind === "animated" &&
      current.current.phase === "idle" && requestedInputs().material === "lattice";
    const introEligible = () => replayEligible() && current.current.page === "home";
    const hostLaidOut = () => {
      const rect = host.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) return true;
      return host.isConnected && typeof navigator !== "undefined" && navigator.userAgent.includes("jsdom") && width > 1 && height > 1;
    };

    function setReveal(next: "hidden" | "reveal" | "shown") {
      revealState = next;
      host!.dataset.worldReveal = next;
    }

    function cancelCanvasAnim() {
      if (canvasAnim) {
        try { canvasAnim.cancel(); } catch { /* ignore */ }
        canvasAnim = null;
      }
      activeCanvas.style.opacity = "";
    }

    function animateCanvasOpacity(from: number, to: number, durationMs: number, easing: string, onDone?: () => void) {
      cancelCanvasAnim();
      if (durationMs <= 0 || typeof activeCanvas.animate !== "function") {
        onDone?.();
        return;
      }
      try {
        const animation = activeCanvas.animate(
          [{ opacity: from }, { opacity: to }],
          { duration: durationMs, easing, fill: "forwards" },
        );
        canvasAnim = animation;
        animation.onfinish = () => {
          if (canvasAnim === animation) {
            canvasAnim = null;
            onDone?.();
            try { animation.cancel(); } catch { /* ignore */ }
          }
        };
      } catch {
        canvasAnim = null;
        onDone?.();
      }
    }

    function clearIntroTimers() {
      if (pendingTimer !== null) { clearTimeout(pendingTimer); pendingTimer = null; }
      if (deadlineTimer !== null) { clearTimeout(deadlineTimer); deadlineTimer = null; }
      if (skipTimer !== null) { clearTimeout(skipTimer); skipTimer = null; }
    }

    function disposeWordmark() {
      wordmark?.dispose();
      wordmark = null;
    }

    function syncHomeReveal(force = false) {
      if (disposed) return;
      if (tier.kind === "css") {
        cancelCanvasAnim();
        setReveal("hidden");
        return;
      }
      const stage = getIntroStage().stage;
      if (stage === "pending" || stage === "word") {
        setReveal("hidden");
        return;
      }
      if (stage === "world" || stage === "character" || stage === "console" || stage === "skip") return;
      // stage === "off"
      if (revealState === "shown" && !force) return;
      if (current.current.page === "home" && !hasMeasuredAnchor && !homeAnchorDeadlineReached) {
        setReveal("hidden");
        return;
      }
      if (drawn === 0) return;
      if (tier.kind === "static") {
        cancelCanvasAnim();
        setReveal("shown");
        return;
      }
      if (revealState === "hidden") {
        setReveal("reveal");
        animateCanvasOpacity(0, 1, MOTION.duration.slow * 1000, cubicCss(MOTION.ease), () => {
          if (!disposed && getIntroStage().stage === "off") setReveal("shown");
        });
      } else if (revealState === "reveal" && !canvasAnim) {
        setReveal("shown");
      }
    }

    function endIntro(snapImmediate = false) {
      const wasActive = introPending || introT0 !== null || getIntroStage().stage !== "off";
      introPending = false;
      introMode = null;
      introT0 = null;
      introWorldStarted = false;
      clearIntroTimers();
      disposeWordmark();
      director.endIntro();
      if (snapImmediate) director.setCameraOffset({ dolly: 0 }, "snap");
      publishIntroStage("off", null);
      if (wasActive && !disposed) {
        hoverSuppressUntil = Math.max(hoverSuppressUntil, performance.now() + 1000);
        renderer?.setPointer(null);
      }
      if (snapImmediate) {
        cancelCanvasAnim();
        if (tier.kind !== "css" && (current.current.page !== "home" || hasMeasuredAnchor || homeAnchorDeadlineReached)) {
          setReveal("shown");
        }
      } else {
        syncHomeReveal();
      }
      // A deadline or skip can end the intro without another submitted frame.
      schedulePrewarm();
    }

    function scheduleDeadline(fromMs: number) {
      if (deadlineTimer !== null) clearTimeout(deadlineTimer);
      const remaining = Math.max(1, MOTION.intro.deadlineMs - (performance.now() - fromMs));
      deadlineTimer = setTimeout(() => {
        introConsumed = true;
        endIntro(true);
        publish(director.step(0, performance.now()));
        start();
      }, remaining);
    }

    function beginIntroTimeline(t0: number, mode: IntroMode) {
      introPending = false;
      introMode = mode;
      introT0 = t0;
      coldConsolePaintAtMs = undefined;
      introWorldStarted = false;
      if (pendingTimer !== null) { clearTimeout(pendingTimer); pendingTimer = null; }
      disposeWordmark();
      wordmark = createWordmarkPainter(host!, width, height);
      wordmark.start(t0);
      publishIntroStage("word", mode);
      scheduleDeadline(t0);
    }

    function queueIntro() {
      if (introPending || introT0 !== null) return;
      introPending = true;
      introMode = "cold";
      publishIntroStage("pending", "cold");
      setReveal("hidden");
      if (pendingTimer !== null) clearTimeout(pendingTimer);
      pendingTimer = setTimeout(() => {
        pendingTimer = null;
        if (!introPending || disposed) return;
        introConsumed = true;
        endIntro(true);
        publish(director.step(0, performance.now()));
        start();
      }, MOTION.intro.pendingLimitMs);
    }

    function startWorldRevealBeat() {
      if (introWorldStarted) return;
      introWorldStarted = true;
      director.setCameraOffset({ dolly: MOTION.intro.dolly }, "snap");
      director.setCameraOffset({ dolly: 0 }, "spring");
      setReveal("reveal");
      animateCanvasOpacity(0, 1, MOTION.intro.worldMs, cubicCss(MOTION.ease), () => {
        if (!disposed && getIntroStage().stage !== "word" && getIntroStage().stage !== "pending") {
          setReveal("shown");
        }
      });
    }

    function advanceIntroTimeline(now: number) {
      if (introT0 === null || !introMode) return;
      const elapsed = now - introT0;
      if (elapsed >= MOTION.intro.deadlineMs) {
        introConsumed = true;
        endIntro(true);
        return;
      }
      // The CSS reveal starts when the browser renders the stage change. A late
      // render must get the console's full reveal time within the hard deadline.
      if (introMode === "cold" && getIntroStage().stage === "console") coldConsolePaintAtMs ??= elapsed;
      const nextStage = introStageAt(elapsed, coldConsolePaintAtMs);
      if (nextStage === "off") {
        introConsumed = true;
        introPending = false;
        introT0 = null;
        const wasReplay = introMode === "replay";
        introMode = null;
        clearIntroTimers();
        disposeWordmark();
        publishIntroStage("off", null);
        hoverSuppressUntil = Math.max(hoverSuppressUntil, now + 1000);
        renderer?.setPointer(null);
        if (!introWorldStarted && !wasReplay) syncHomeReveal();
        return;
      }
      if (elapsed >= MOTION.intro.worldStartMs && !introWorldStarted) {
        startWorldRevealBeat();
      }
      if (getIntroStage().stage !== nextStage) {
        publishIntroStage(nextStage, introMode);
      }
    }

    function replayIntro() {
      if (!replayEligible() || !permitted()) return;
      const now = performance.now();
      introConsumed = true;
      introPending = false;
      introT0 = null;
      introWorldStarted = false;
      clearIntroTimers();
      disposeWordmark();
      director.step(0, now);
      director.setCameraOffset({ dolly: 0 }, "snap");
      beginIntroTimeline(now, "replay");
      if (revealState !== "hidden") {
        const currentOpacity = Number(getComputedStyle(activeCanvas).opacity || 1);
        animateCanvasOpacity(currentOpacity, 0, MOTION.intro.skipMs, cubicCss(MOTION.easeExit), () => {
          if (!disposed && getIntroStage().stage === "word") setReveal("hidden");
        });
      } else {
        setReveal("hidden");
      }
      paint(now, 0);
      start();
    }

    function skipIntro(event?: Event) {
      const stage = getIntroStage().stage;
      if (stage === "off" || stage === "skip") return;
      if (event?.target instanceof Element && event.target.closest("[data-world-intro-replay]")) return;
      if (event instanceof KeyboardEvent && isModifierKey(event)) return;
      const now = performance.now();
      const mode = introMode ?? "cold";
      introConsumed = true;
      introPending = false;
      introT0 = null;
      introWorldStarted = true;
      clearIntroTimers();
      director.setCameraOffset({ dolly: 0 }, "snap");
      publishIntroStage("skip", mode);
      wordmark?.beginSkip(now);
      const currentOpacity = revealState === "hidden" ? 0 : Number(getComputedStyle(activeCanvas).opacity || 0);
      setReveal("reveal");
      animateCanvasOpacity(currentOpacity, 1, MOTION.intro.skipMs, cubicCss(MOTION.ease), () => {
        if (!disposed) setReveal("shown");
      });
      skipTimer = setTimeout(() => {
        skipTimer = null;
        endIntro(true);
        publish(director.step(0, performance.now()));
        start();
      }, MOTION.intro.skipMs);
      publish(director.step(0, now));
      start();
    }

    function stop() {
      if (animation !== null) cancelAnimationFrame(animation);
      animation = null; lastDraw = null; lastGpuAt = null; lastSubmissionAt = null; skippedSubmissions = 0; budgetSource = null;
      lastRafAt = null; rafIntervals.length = 0;
      finishPress();
    }

    function publish(frame: WorldFrame) {
      // The unfocused pause may only apply once the woken transition has landed. Preparing
      // settles when the front envelope reaches FRONT_START, so a long download does not pin
      // the GPU awake behind an unfocused window.
      const preparingArrived = current.current.phase === "preparing" &&
        frame.front >= Math.min(MOTION.world.frontStart, frame.frontMax) - .5 && frame.ringAmp >= .99;
      if (wakeUntilSettled && (frame.settled || !frame.active || preparingArrived)) wakeUntilSettled = false;
      host!.dataset.worldFrames = String(drawn);
      host!.dataset.worldSettled = String(frame.settled && gpuComplete && !needsSubmission && !lost);
      host!.dataset.worldMaterial = renderer?.material ?? "solid";
      host!.dataset.worldScene = submittedScene;
      host!.dataset.worldPhase = current.current.phase;
      host!.dataset.worldGlyph = frame.glyph.active ? frame.glyph.phase : "idle";
      host!.dataset.worldFront = String(Math.round(frame.front));
      host!.dataset.worldFrontMax = String(Math.round(frame.frontMax));
      host!.dataset.worldCry = String(Math.round(frame.cry));
      host!.dataset.worldThaw = String(Math.round(frame.thaw));
      host!.dataset.worldFlash = String(frame.flash);
      host!.dataset.worldRingAmp = String(frame.ringAmp);
      host!.dataset.worldTimeScale = String(frame.timeScale);
      host!.dataset.worldActive = String(frame.active);
      host!.dataset.worldStarting = String(Boolean(current.current.starting));
      host!.dataset.worldTier = lost || !renderer ? "css" : tier.kind;
      host!.dataset.worldGrid = String(tier.grid);
      host!.dataset.worldParticles = String(renderer?.material === "lattice" ? tier.particleSide ** 2 : 0);
      host!.dataset.worldDpr = renderer ? (activeCanvas.width / width).toFixed(3) : "0.000";
      host!.dataset.motion = tier?.kind === "animated" ? "full" : "reduced";
      host!.dataset.paused = String(!permitted() || !renderer);
      lastFrame = frame;
      const availability = current.current.effects === "lite" ? "lite"
        : lost || !renderer ? "css"
        : renderer.capabilities.floatTargets ? "available" : "solid-only";
      publishWorldAvailability(availability);
      syncPointerBindings();
    }

    function stopPrewarm() {
      prewarmCancel?.();
      prewarmCancel = null;
    }

    // P28 / FX-11: only the animated tier pays for a shader prewarm, and only
    // once Home has an accepted frame and the intro is over, so no idle slice
    // competes with the wordmark or the reveal. The scheduler adds at most two
    // deadline-aware idle slices (requestIdleCallback, 500 ms timeout); it
    // never creates a context, a target or a draw.
    function schedulePrewarm() {
      if (prewarmScheduled || disposed || lost || !renderer || tier.kind !== "animated" || drawn === 0) return;
      if (current.current.page !== "home" || introPending || introT0 !== null || getIntroStage().stage !== "off") return;
      prewarmScheduled = true;
      prewarmCancel = schedulePsoPrewarm(renderer);
    }

    function unloadRenderer() {
      stopPrewarm();
      prewarmScheduled = false;
      glyphBudgetPaused = false;
      director.interruptGlyph();
      if (!renderer) {
        activeCanvas.width = 0;
        activeCanvas.height = 0;
        return;
      }
      renderer.dispose(true);
      renderer = null;
      lost = false;
      gpuComplete = false;
      needsSubmission = false;
      downgrades = 0;
      drawn = 0;
      lastPalette = "";
      paletteDirty = true;
      submittedScene = "unavailable";
      cancelCanvasAnim();
      setReveal("hidden");
      const fresh = makeCanvas();
      activeCanvas.replaceWith(fresh);
      activeCanvas = fresh;
    }

    function ensureRenderer() {
      if (renderer || unsupported || disposed) return;
      try {
        renderer = createWorldRenderer(activeCanvas, { onLost: fallback, onRestored: () => { if (!disposed) { lost = false; glyphBudgetPaused = false; update(true); } } });
      } catch { renderer = null; }
      if (!renderer) unsupported = true;
      else {
        lastPalette = "";
        paletteDirty = true;
        // A fresh renderer rebuilds its programs, so let the next Home frame
        // request a fresh idle prewarm.
        stopPrewarm();
        prewarmScheduled = false;
      }
    }

    function fallback() {
      stopPrewarm();
      prewarmScheduled = false;
      lost = true; gpuComplete = false; introConsumed = true; glyphBudgetPaused = false; submittedScene = "unavailable";
      director.interruptGlyph();
      endIntro(true); stop();
      host!.dataset.worldTier = "css"; host!.dataset.worldScene = submittedScene;
      host!.dataset.worldSettled = "false"; host!.dataset.paused = "true";
      setReveal("hidden");
      publishWorldAvailability("css"); syncPointerBindings();
    }

    function sample(source: "gpu" | "submission", costMs: number, elapsedMs: number) {
      if (tier.kind !== "animated" || elapsedMs <= 0) return;
      if (source !== budgetSource) {
        budget = source === "submission" ? createFrameBudget(submissionBudget, 2000, 2) : createFrameBudget(16.7);
        budgetSource = source;
      }
      host!.dataset.worldBudgetSource = source;
      if (budget.sample(costMs, elapsedMs) !== "downgrade") return;
      const next = nextTier(tier);
      if (next) { downgrades++; tier = next; renderer?.setTier(tier); fit(); needsSubmission = true; gpuComplete = false; }
      else { glyphBudgetPaused = true; director.interruptGlyph(); }
    }

    function paint(now: number, dt: number, scheduled = false) {
      if (!renderer || !permitted()) return;
      const drawAt = performance.now();
      if (scheduled && introPending) {
        const readyForT0 = (current.current.homeCommitted !== false) && hostLaidOut() && introEligible();
        if (readyForT0) {
          introConsumed = true;
          beginIntroTimeline(now, "cold");
        }
      }
      if (introT0 !== null) {
        advanceIntroTimeline(Math.max(now, drawAt));
      }
      if (renderer.frontMax) director.setFrontMax(renderer.frontMax);
      const frame = tier.kind === "static" ? director.snap() : director.step(dt, now);
      try {
        const floatSupport = renderer.capabilities.floatTargets;
        const result = renderer.draw(frame, dt);
        if (renderer.frontMax) director.setFrontMax(renderer.frontMax);
        lastDraw = now;
        if (lost) return;
        needsSubmission = !result.submitted;
        gpuComplete = false;
        const submissionGap = result.submitted && lastSubmissionAt !== null ? Math.max(0, drawAt - lastSubmissionAt) : 0;
        if (result.submitted) {
          drawn++; lastSubmissionAt = drawAt;
          submittedScene = frame.profile === 0 ? "horizon" : frame.profile === 1 ? "massif" : "transition";
          host!.dataset.worldSubmissionGapMs = submissionGap.toFixed(3);
          host!.dataset.worldSkippedFrames = String(skippedSubmissions);
          skippedSubmissions = 0;
          if (current.current.page === "home" && (hasMeasuredAnchor || homeAnchorDeadlineReached) && !homeFrameReported) {
            homeFrameReported = true;
            current.current.onHomeAnchorFrame?.();
          }
          syncHomeReveal();
          // The first accepted Home frame after the intro is the prewarm cue.
          schedulePrewarm();
        } else { skippedSubmissions++; host!.dataset.worldSkippedFrames = String(skippedSubmissions); }
        if (floatSupport !== renderer.capabilities.floatTargets) { update(true); return; }
        if (result) {
          host!.dataset.worldCpuMs = result.cpuMs.toFixed(3);
          host!.dataset.worldGpuMs = result.gpuMs === null ? "unavailable" : result.gpuMs.toFixed(3);
          if (result.gpuMs !== null && Number.isFinite(result.gpuMs)) {
            if (lastGpuAt !== null) sample("gpu", Math.max(result.cpuMs, result.gpuMs), drawAt - lastGpuAt);
            lastGpuAt = drawAt;
          }
        }
        // The scenic cadence intentionally leaves gaps between submissions.
        if (scheduled && result.submitted && !current.current.scenic && (lastGpuAt === null || drawAt - lastGpuAt > 500))
          sample("submission", Math.max(result.cpuMs, submissionGap), submissionGap);
        publish(frame);
      } catch { fallback(); }
    }

    function tick(now: number) {
      animation = null;
      if (!permitted() || tier.kind !== "animated") { publish(lastFrame); return; }
      if (lastRafAt !== null && now > lastRafAt) {
        rafIntervals.push(now - lastRafAt);
        if (rafIntervals.length > 30) rafIntervals.shift();
      }
      lastRafAt = now;
      const introRunning = introPending || introT0 !== null;
      if (lastFrame.settled && !needsSubmission && !introRunning) {
        if (!gpuComplete) gpuComplete = renderer!.pollFrameComplete();
        if (lost) return;
        publish(lastFrame); start(); return;
      }
      if (current.current.scenic && !introRunning && lastDraw !== null && now - lastDraw < 33) {
        start();
        return;
      }
      paint(now, lastDraw === null ? 0 : Math.max(0, Math.min(.05, (now - lastDraw) / 1000)), true);
      start();
    }

    function start() {
      const introRunning = introPending || introT0 !== null;
      if (renderer && permitted() && tier.kind === "animated" && (introRunning || !lastFrame.settled || needsSubmission || !gpuComplete) && animation === null)
        animation = requestAnimationFrame(tick);
    }

    function measureLayout() {
      const rect = host!.getBoundingClientRect();
      const nextWidth = Math.max(1, rect.width || window.innerWidth), nextHeight = Math.max(1, rect.height || window.innerHeight);
      const anchor = document.querySelector("[data-world-anchor]");
      const bounds = anchor?.getBoundingClientRect();
      const validAnchor = Boolean(bounds && bounds.width > 0 && bounds.height > 0);
      const ndc: [number, number] = validAnchor
        ? [(bounds!.left + bounds!.width / 2 - rect.left) / nextWidth * 2 - 1, 1 - (bounds!.bottom - rect.top) / nextHeight * 2] : lastAnchorNdc;
      if (validAnchor) {
        lastAnchorNdc = ndc;
        hasMeasuredAnchor = true;
      }
      return { width: nextWidth, height: nextHeight, ndc, anchor, key: JSON.stringify([nextWidth, nextHeight, ...ndc, window.devicePixelRatio || 1]) };
    }

    function fit() {
      const next = measureLayout(); width = next.width; height = next.height; lastLayoutKey = next.key;
      if (trackedAnchor !== next.anchor) {
        if (trackedAnchor) resize?.unobserve(trackedAnchor);
        trackedAnchor = next.anchor; if (trackedAnchor) resize?.observe(trackedAnchor);
      }
      renderer?.resize(width, height, Math.min(window.devicePixelRatio || 1, tier.dprCap));
      renderer?.setAnchor(next.ndc);
      wordmark?.resize(width, height);
    }

    function ensureHomeAnchorTimer() {
      if (current.current.page !== "home" || hasMeasuredAnchor || homeAnchorDeadlineReached || homeAnchorTimer !== null) return;
      homeAnchorTimer = setTimeout(() => {
        homeAnchorTimer = null;
        homeAnchorDeadlineReached = true;
        if (!disposed) {
          syncHomeReveal();
          if (drawn > 0 && !homeFrameReported) {
            homeFrameReported = true;
            current.current.onHomeAnchorFrame?.();
          }
        }
      }, 500);
    }

    function update(force = false) {
      if (disposed) return;
      const input = current.current;
      const effects = input.effects ?? "full";
      const reducedMotion = Boolean(input.reducedMotion || reduce?.matches || html.dataset.reducedMotion === "true");
      const highContrast = Boolean(contrast?.matches || forced?.matches || html.dataset.highContrast === "true");
      const starting = Boolean(input.starting);
      const key = JSON.stringify([input.phase, input.fraction, starting, input.page, input.scene, input.material, input.paused, input.ambientTint, input.homeCommitted, input.scenic, effects, reducedMotion, highContrast, document.hidden, visible, lost, Boolean(fine?.matches)]);
      // Pause/focus is a flow input: it stops or starts the loop but never changes palette or
      // layout, so a phase change and the blur→idle flip share the fast path (real exit).
      const visualKey = JSON.stringify([input.page, input.scene, input.material, input.ambientTint, input.homeCommitted, input.scenic, effects, reducedMotion, highContrast, document.hidden, visible, lost, Boolean(fine?.matches)]);
      if (!force && key === lastKey && visualKey === lastVisualKey && !paletteDirty) return;
      const launchStarted = previousPhase === "idle" && input.phase === "preparing";
      const phaseReturnedIdle = previousPhase !== "idle" && input.phase === "idle";
      const phaseStarted = previousPhase !== input.phase;
      const pausedChanged = previousPaused !== Boolean(input.paused);
      // A blur that lands in the middle of a transition must not freeze it either.
      const transitionInFlight = drawn > 0 && (input.phase === "running" ? !lastFrame.settled
        : input.phase === "idle" ? lastFrame.cry > 0 || lastFrame.ringAmp > 0
        : lastFrame.front < Math.min(MOTION.world.frontStart, lastFrame.frontMax) - .5);
      if (input.paused && (phaseStarted || transitionInFlight)) wakeUntilSettled = true;
      // C9 fast path: phase, progress and starting are cheap inputs. When nothing else moved,
      // update the director and let the next rAF draw the transition's first frame. No palette
      // read, no layout measurement and no synchronous WebGL frame inside the commit.
      const flowOnly = !force && !paletteDirty && key !== lastKey && visualKey === lastVisualKey &&
        drawn > 0 && Boolean(renderer) && tier.kind !== "css" &&
        !introPending && introT0 === null && getIntroStage().stage === "off";
      if (flowOnly) {
        previousPhase = input.phase;
        previousPaused = Boolean(input.paused);
        lastKey = key;
        const now = performance.now();
        stop(); needsSubmission = true; gpuComplete = false;
        if (phaseReturnedIdle) {
          hoverSuppressUntil = Math.max(hoverSuppressUntil, now + 1000);
          renderer?.setPointer(null);
        }
        // Keep this pre-step: the transition timestamps must be seeded on the first frame
        // after the commit, not against a gap that ended before it.
        if (tier.kind === "animated") director.step(0, now);
        director.setInputs(requestedInputs());
        if (launchStarted && permitted() && tier.kind === "animated") renderer?.shock(lastAnchorNdc);
        // The static tier has no animation loop; it still needs its one immediate frame.
        if (tier.kind === "static") {
          if (renderer && permitted()) paint(now, 0);
          else publish(director.snap());
        } else if (pausedChanged && !phaseStarted) {
          // A pure pause/unpause has no draw; publish the stop/resume so data-paused and
          // pointer bindings settle immediately. A phase change owns the first rAF instead.
          publish(lastFrame);
        }
        start();
        return;
      }
      const nextPalette = palette(input.ambientTint), paletteKey = JSON.stringify(nextPalette);
      if (!force && key === lastKey && visualKey === lastVisualKey && paletteKey === lastPalette) {
        // A mutation or transitionend that did not touch the palette needs no resync.
        paletteDirty = false;
        return;
      }
      const appearanceChanged = previousScene !== input.scene || previousMaterial !== input.material;
      const pageChanged = previousPage !== input.page;
      previousPhase = input.phase;
      previousPaused = Boolean(input.paused);
      previousPage = input.page;
      previousScene = input.scene;
      previousMaterial = input.material;
      lastVisualKey = visualKey;
      paletteDirty = false;
      const previousTierKind = tier.kind;
      const now = performance.now();
      lastKey = key; stop(); needsSubmission = true; gpuComplete = false;
      if (phaseReturnedIdle) {
        hoverSuppressUntil = Math.max(hoverSuppressUntil, now + 1000);
        renderer?.setPointer(null);
      }
      if (input.page === "home") ensureHomeAnchorTimer();
      if (effects === "lite") {
        // Lite mode unloads the 3D WebGL renderer completely to save GPU/system memory.
        unloadRenderer();
        tier = selectTier({ webgl2: false, floatTargets: false, effects: "lite", reducedMotion, highContrast });
        director.setInputs(requestedInputs());
        director.snap();
        introConsumed = true; endIntro(true);
        lastPalette = paletteKey;
        paletteDirty = false;
        fit();
        publish(director.step(0, now));
        return;
      }
      ensureRenderer();
      paletteDirty = false;
      tier = selectTier({ webgl2: Boolean(renderer) && !lost, floatTargets: Boolean(renderer?.capabilities.floatTargets), effects, reducedMotion, highContrast });
      for (let index = 0; index < downgrades; index++) tier = nextTier(tier) ?? tier;
      budget = createFrameBudget(16.7);
      if (drawn > 0 && previousTierKind === "animated" && tier.kind === "animated") {
        director.step(0, now);
      }
      director.setInputs(requestedInputs());
      if (drawn === 0) director.snap();
      const activeStage = getIntroStage().stage;
      if (appearanceChanged || pageChanged || !replayEligible()) {
        introConsumed = true;
        if (activeStage !== "off") endIntro(true);
      } else if (!introEligible()) {
        introConsumed = true;
        if (introPending || activeStage !== "off") endIntro(true);
      } else if (!introConsumed && !introPending && introT0 === null && activeStage === "off") {
        queueIntro();
      } else if (!introConsumed && !introPending && introT0 === null && activeStage === "pending") {
        queueIntro();
      }
      try {
        renderer?.setTier(tier);
        if (paletteKey !== lastPalette) { renderer?.setPalette(nextPalette); lastPalette = paletteKey; }
        fit();
        if (launchStarted && permitted() && tier.kind === "animated") renderer?.shock(lastAnchorNdc);
        const needWaitForAnchor = input.page === "home" && !hasMeasuredAnchor && !homeAnchorDeadlineReached;
        if (needWaitForAnchor && input.material === "lattice" && !renderer) {
          // Keep hidden until renderer capabilities are known.
          setReveal("hidden");
        }
        if (renderer && permitted() && tier.kind !== "css") paint(now, 0);
        else {
          publish(director.step(0, now));
          syncHomeReveal();
        }
        start();
      } catch { fallback(); }
    }

    const ndc = (event: PointerEvent): [number, number] => {
      const rect = host.getBoundingClientRect();
      return [(event.clientX - rect.left) / width * 2 - 1, 1 - (event.clientY - rect.top) / height * 2];
    };
    const move = (event: PointerEvent) => {
      if (!permitted() || tier.kind !== "animated" || !fine?.matches || current.current.page !== "home" || event.pointerType === "touch" || lastFrame.settled) return;
      if (held && held.id === event.pointerId) held.moved = Math.max(held.moved, Math.hypot(event.clientX - held.x, event.clientY - held.y));
      const allowed = held !== null || (getIntroStage().stage === "off" && performance.now() >= hoverSuppressUntil && isBlankHover(event.target));
      if (!allowed) {
        renderer?.setPointer(null);
        return;
      }
      renderer?.setPointer(ndc(event));
      director.noteInteraction(performance.now()); start();
    };
    const down = (event: PointerEvent) => {
      if (!permitted() || tier.kind !== "animated" || !fine?.matches || event.pointerType === "touch" || event.button !== 0 || current.current.page !== "home" || lastFrame.settled || getIntroStage().stage !== "off" || !isBlankPress(event.target) || held) return;
      held = { id: event.pointerId, start: performance.now(), x: event.clientX, y: event.clientY, moved: 0 };
      renderer?.setPointer(ndc(event)); renderer?.press(ndc(event)); director.noteInteraction(performance.now()); start();
    };
    function finishPress(event?: PointerEvent, tap = false) {
      if (!held || event && event.pointerId !== held.id) return;
      const shock = tap && event && performance.now() - held.start < 300 && held.moved < 8 && (renderer?.melt ?? 0) < .3 && isBlankPress(event.target);
      held = null; renderer?.release();
      if (shock && event) renderer?.shock(ndc(event));
    }
    const up = (event: PointerEvent) => { finishPress(event, true); director.noteInteraction(performance.now()); start(); };
    const cancel = (event: PointerEvent) => finishPress(event);
    const leave = () => { finishPress(); renderer?.setPointer(null); };
    const pointerOut = (event: PointerEvent) => { if (event.relatedTarget === null) leave(); };
    function syncPointerBindings() {
      const bind = permitted() && tier?.kind === "animated" && Boolean(fine?.matches) && current.current.page === "home" && !lastFrame.settled;
      if (bind === pointerBound) return;
      pointerBound = bind;
      const handlers: Array<[string, EventListener]> = [["pointermove", move as EventListener], ["pointerdown", down as EventListener], ["pointerup", up as EventListener], ["pointercancel", cancel as EventListener], ["pointerleave", leave], ["pointerout", pointerOut as EventListener], ["blur", leave]];
      if (!bind) leave();
      for (const [name, handler] of handlers) {
        if (bind) window.addEventListener(name, handler, { passive: true });
        else window.removeEventListener(name, handler);
      }
    }
    const changed = () => update();
    const resized = () => {
      const next = measureLayout();
      if (next.key !== lastLayoutKey || next.anchor !== trackedAnchor) update(true);
    };
    const anchorCommitted = resized;
    const mutations = new MutationObserver(records => {
      if (!records.some(record => record.target === html)) return;
      paletteDirty = true;
      update();
    });
    mutations.observe(html, { attributes: true, attributeFilter: ["data-theme", "data-effects", "data-high-contrast", "data-reduced-motion", "style", "class"] });
    // --accent is a registered property that eases over MOTION.duration.slow, so the style
    // mutation above samples it mid-transition; sample the settled accent once it lands.
    const accentSettled = (event: TransitionEvent) => {
      if (event.target === html && event.propertyName === "--accent") {
        paletteDirty = true;
        update();
      }
    };
    html.addEventListener("transitionend", accentSettled);
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resized);
    resize?.observe(host);
    const intersection = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver(entries => {
      visible = entries.some(entry => entry.isIntersecting); update();
    });
    intersection?.observe(host);
    const queries = [reduce, contrast, forced, fine];
    queries.forEach(value => value?.addEventListener?.("change", changed));
    document.addEventListener("visibilitychange", changed);
    const onGlyphRequest = (event: Event) => {
      if (
        disposed || !permitted() || tier.kind !== "animated" || glyphBudgetPaused
        || requestedInputs().material !== "lattice" || current.current.page !== "home"
        || current.current.phase !== "idle" || current.current.scenic || getIntroStage().stage !== "off"
      ) return;
      const family = (event as CustomEvent<WorldGlyphEventDetail | undefined>).detail?.family;
      if (!isInstanceIconFamily(family)) return;
      if (director.triggerGlyph(family, performance.now())) {
        needsSubmission = true;
        gpuComplete = false;
        start();
      }
    };
    const onGlyphInterrupt = () => {
      if (!lastFrame.glyph.active) return;
      director.interruptGlyph();
      needsSubmission = true;
      gpuComplete = false;
      start();
    };
    const onUserPointerDown = () => { if (lastFrame.glyph.active) onGlyphInterrupt(); };
    const onUserKeyDown = (event: KeyboardEvent) => { if (lastFrame.glyph.active && !isModifierKey(event)) onGlyphInterrupt(); };
    document.addEventListener("pointerdown", skipIntro, { capture: true, passive: true });
    document.addEventListener("keydown", skipIntro, { capture: true });
    document.addEventListener("pointerdown", onUserPointerDown, { capture: true, passive: true });
    document.addEventListener("keydown", onUserKeyDown, { capture: true });
    window.addEventListener("resize", resized);
    window.addEventListener("vx:world-anchor", anchorCommitted);
    window.addEventListener(WORLD_INTRO_REPLAY_EVENT, replayIntro);
    window.addEventListener(WORLD_GLYPH_EVENT, onGlyphRequest);
    window.addEventListener(WORLD_GLYPH_INTERRUPT_EVENT, onGlyphInterrupt);
    runtime.current = { update }; update();
    return () => {
      disposed = true;
      stopPrewarm();
      if (homeAnchorTimer !== null) { clearTimeout(homeAnchorTimer); homeAnchorTimer = null; }
      endIntro(true);
      stop(); runtime.current = null;
      syncPointerBindings(); publishWorldAvailability("unknown");
      mutations.disconnect(); resize?.disconnect(); intersection?.disconnect();
      queries.forEach(value => value?.removeEventListener?.("change", changed));
      document.removeEventListener("visibilitychange", changed);
      html.removeEventListener("transitionend", accentSettled);
      document.removeEventListener("pointerdown", skipIntro, true);
      document.removeEventListener("keydown", skipIntro, true);
      document.removeEventListener("pointerdown", onUserPointerDown, true);
      document.removeEventListener("keydown", onUserKeyDown, true);
      window.removeEventListener("resize", resized);
      window.removeEventListener("vx:world-anchor", anchorCommitted);
      window.removeEventListener(WORLD_INTRO_REPLAY_EVENT, replayIntro);
      window.removeEventListener(WORLD_GLYPH_EVENT, onGlyphRequest);
      window.removeEventListener(WORLD_GLYPH_INTERRUPT_EVENT, onGlyphInterrupt);
      renderer?.dispose();
    };
  }, []);
  useEffect(() => runtime.current?.update(), [props.phase, props.fraction, props.starting, props.page, props.scene, props.material, props.paused, props.effects, props.reducedMotion, props.ambientTint, props.homeCommitted, props.scenic]);
  // Settings and the tour hide "Replay intro" while the scene is paused, since
  // replayIntro() ignores requests then.
  useEffect(() => publishWorldPaused(Boolean(props.paused)), [props.paused]);
  useEffect(() => () => publishWorldPaused(false), []);
  return <div ref={hostRef} className={["world-scene", props.className].filter(Boolean).join(" ")} aria-hidden="true"
    data-world-tier="css" data-world-scene="unavailable" data-world-material="solid" data-world-phase={props.phase} data-world-glyph="idle" data-world-front="0" data-world-front-max="165" data-world-cry="0" data-world-thaw="0" data-world-frames="0" data-world-settled="false" data-world-ring-amp="0" data-world-time-scale="1" data-world-active="false" data-world-starting={Boolean(props.starting)} data-world-reveal="hidden" data-motion="reduced" data-paused={Boolean(props.paused)} />;
}
