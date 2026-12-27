// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useLayoutEffect, useRef } from "react";
import type { EffectsLevel } from "../lib/launcher";
import { MOTION } from "../design/motion";
import { getColourSample, getColourSnapshot, subscribeColourState, type ColourSample } from "../design/colourStore";
import {
  createWorldDirector,
  INTRO_FINISH_MS,
  type WorldFrame,
  type WorldIntroFrame,
  type WorldStation,
} from "./world/worldDirector";
import { createWorldRenderer, type RGB, type WorldPalette, type WorldRenderer } from "./world/renderer";
import { worldPaletteFromColourSample, type WorldTokens } from "./world/paletteBlend";
import { schedulePsoPrewarm } from "./world/psoPrewarm";
import { createFrameBudget, nextTier, selectTier, type Tier } from "./world/qualityTier";
import type { WorldMaterial, WorldPage, WorldPhase, WorldSceneId, WorldWeather } from "./world/types";
import { isBlankHover, isBlankPress } from "./world/pointerTarget";
import { publishWorldAvailability, publishWorldPaused } from "./world/worldAvailability";
import {
  disconnectWorldCapability,
  getWorldCapability,
  publishWorldCapability,
} from "./world/worldCapability";
import { WORLD_ISLAND_TOP_EVENT, type WorldIslandTopDetail } from "./world/islandAnchor";
import { WORLD_INTRO_REPLAY_EVENT } from "./world/worldReplay";
import { launchCue } from "./world/launchStage";
import { playSound } from "../lib/sounds";
import { getIntroStage, predictColdIntroEligible, publishIntroStage, type IntroMode } from "./world/introStage";
import { INTRO_CAMERA_END_MS, INTRO_WAKE_START_MS, introKeepsHomeWarm, introStageAt } from "./world/introTimeline";
import {
  createWordmarkPainter,
  WORDMARK_CELL_COUNT,
  WORDMARK_FADE_END_MS,
  WORDMARK_FALL_START_MS,
  WORDMARK_GATHER_END_MS,
  WORDMARK_GATHER_START_MS,
  WORDMARK_LAND_END_MS,
  WORDMARK_HOLD_MS,
  type WordmarkPainter,
  type WordmarkStats,
} from "./world/wordmarkPainter";
import { createWordmarkFallback, type WordmarkFallback } from "../visual/overture/wordmarkFallback";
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
// Calm tiers run a static DOM wordmark, not the swept intro. It is claimed only
// after a task turn, so StrictMode's setup/cleanup can replay the first paint.
let calmIntroConsumed = false;
// The cold intro may reach the fall only after the renderer, the character
// canvas/skin and the dock finished their first frame. The probe is a safety
// net: the warm-up itself is scheduled as early as the pending/dim phase, so
// this hold normally releases long before the 900 ms fall.
const STARTUP_GATE_MS = WORDMARK_FALL_START_MS - 1;
const STARTUP_HOLD_MAX_MS = 500;

export interface WorldSceneProps {
  phase: WorldPhase; fraction: number | null; page: WorldPage; scene: WorldSceneId; material: WorldMaterial;
  station?: WorldStation;
  weather?: WorldWeather;
  /** The wind outside, from none (0) to a gale (1). */
  wind?: number;
  className?: string; paused?: boolean; effects?: EffectsLevel; reducedMotion?: boolean;
  /** A chosen background image is shown; the cold intro stays off over it. */
  customBackground?: boolean;
  /** Download finished, JVM booting: the world holds its frontier and breathes (C14). */
  starting?: boolean;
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
// The dark world's paper point is warmer than --text-primary; keep the
// approved dark lattice exactly while the light theme uses the text token.
const DARK_POINT: RGB = [236 / 255, 231 / 255, 218 / 255];
const DARK_INK: RGB = [7 / 255, 8 / 255, 11 / 255];

/** Static theme tokens around the store-owned accent and ambient palette. */
function worldTokens(theme: "light" | "dark"): WorldTokens {
  const style = getComputedStyle(document.documentElement);
  return {
    ink: rgb(style.getPropertyValue("--world-ink"), theme === "light" ? [.953, .945, .922] as RGB : DARK_INK),
    point: theme === "light" ? rgb(style.getPropertyValue("--text-primary"), [.14, .145, .13] as RGB) : DARK_POINT,
    warm: rgb(style.getPropertyValue("--optical-warm"), [154 / 255, 113 / 255, 83 / 255]),
    cold: rgb(style.getPropertyValue("--optical-cold"), [96 / 255, 110 / 255, 155 / 255]),
  };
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
      customBackgroundShown: Boolean(input.customBackground),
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
    let disposed = false, lost = false, visible = true, focused = true, animation: number | null = null;
    let drawn = 0, lastDraw: number | null = null, downgrades = 0, lastKey = "";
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
    let hostLeft = 0, hostTop = 0;
    let lastLayoutKey = "", trackedAnchor: Element | null = null;
    let lastAnchorNdc: [number, number] = [.62, -.66];
    let lastSeatNdc: [number, number] | null = null;
    let publishedIslandTop = "";
    let publishedQuietBand = "";
    let hasMeasuredAnchor = false;
    let homeAnchorDeadlineReached = false;
    let homeAnchorTimer: ReturnType<typeof setTimeout> | null = null;
    let homeFrameReported = false;
    let previousPhase = current.current.phase;
    let previousPaused = Boolean(current.current.paused);
    let previousFocused = focused;
    let previousPage = current.current.page;
    let previousStation = current.current.station;
    let previousScene = current.current.scene;
    let previousMaterial = current.current.material;
    // A phase change wakes the world even while the window is unfocused (real exit); the
    // unfocused pause may only resume after the transition has landed.
    let wakeUntilSettled = false;
    // One frame is still submitted when a pause opens on an already-painted world,
    // so the frozen image is the frame the modal is applied over (DL-10).
    let pauseFramePending = false;
    let pauseFrameDone = false;
    let paletteDirty = true;
    let paletteFinalPending = false;
    let paletteTokenKey = "";
    let paletteTokenCache: WorldTokens | null = null;
    let lastVisualKey = "";
    // Page/station changes defer their layout read and first WebGL frame to the
    // next animation frame: measuring a freshly mounted page and drawing a full
    // world frame inside the navigation commit is what made the page freeze.
    let pendingFit = false;
    let quietBandFrame: number | null = null;
    let renderer: WorldRenderer | null = null;
    let prewarmScheduled = false, prewarmCancel: (() => void) | null = null;
    let unsupported = false;
    let glyphBudgetPaused = false;
    let submittedScene: WorldSceneId | "transition" | "unavailable" = "unavailable";
    let pointerBound = false;
    let introPending = false;
    let introMode: IntroMode | null = null;
    let introT0: number | null = null;
    // The console stage's reveal is a CSS transition on the wall clock, unlike the swept
    // wordmark. Its span is anchored on the capped visual clock (the stage position it
    // painted at) and on the real clock (when it painted), so a stalled frame cannot
    // postpone launch-readiness even though the wordmark itself keeps the visual clock.
    let coldConsolePaintAtMs: number | undefined;
    let coldConsolePaintAtRealMs: number | undefined;
    let introWorldStarted = false;
    let introWorldWoken = false;
    let pendingTimer: ReturnType<typeof setTimeout> | null = null;
    let deadlineTimer: ReturnType<typeof setTimeout> | null = null;
    let finishTimer: ReturnType<typeof setTimeout> | null = null;
    // Deadline/skip: the remaining intro plays on real time even while the capped
    // visual clock lags, so the fall and the world rise are always seen.
    let introFinish: { startedAtReal: number; stage: "console" | "skip" } | null = null;
    let introFinishComplete = false;
    // The intro can end on schedule while the last cells are still falling: this
    // tail keeps painting the wordmark from the visual position it held when the
    // stage turned off, so the launch flag is never held hostage by the landing.
    let introTail: { startedAtReal: number; fromTime: number; mode: IntroMode; rate: number } | null = null;
    let wordmark: WordmarkPainter | null = null;
    let calmWordmark: WordmarkFallback | null = null;
    let calmWordmarkCommitted = false;
    // Cold-start probes. They are published on the scene host, so the capture
    // can assert that the first frame of "fall" already follows a ready
    // renderer, character canvas/skin and dock.
    let startupRendererReady = false;
    let startupCharacterReady = false;
    let startupDockReady = false;
    let startupReady = false;
    let startupBeforeFall = false;
    let startupDegraded = false;
    let startupReadyAtMs: number | null = null;
    let startupHoldStartedAt: number | null = null;
    let startupPrewarmSlices = 0;
    let startupSkinPreloaded = false;
    let revealWarmed = false;
    let canvasAnim: Animation | null = null;
    let staticSnapshot: HTMLCanvasElement | null = null;
    let staticOverlay: { element: HTMLCanvasElement; animation: Animation | null } | null = null;
    let paintedStaticState = "";
    let appliedStillPalette = "";
    let qualityFade: HTMLCanvasElement | null = null;
    let revealState: "hidden" | "reveal" | "shown" = "hidden";
    let hoverSuppressUntil = 0;
    let held: { id: number; start: number; x: number; y: number; moved: number } | null = null;
    let budget = createFrameBudget(16.7);
    const userInputs = () => ({
      phase: current.current.phase, fraction: current.current.fraction, page: current.current.page,
      scene: current.current.scene, material: current.current.material, scenic: Boolean(current.current.scenic),
      starting: Boolean(current.current.starting), station: current.current.station,
    });
    const requestedInputs = () => ({ ...userInputs(), material: !renderer?.capabilities.floatTargets || tier?.forceSolid ? "solid" as WorldMaterial : current.current.material });
    const director = createWorldDirector(userInputs());
    let lastFrame = director.step(0, performance.now());
    const permitted = () => !disposed && !lost && (!current.current.paused || wakeUntilSettled || pauseFramePending) && !document.hidden && visible && focused;
    const replayEligible = () => Boolean(renderer) && !lost && !current.current.paused && tier?.kind === "animated" &&
      current.current.phase === "idle" && requestedInputs().material === "lattice";
    // The cold intro stays off over a chosen background image; an explicit
    // replay from Settings still runs.
    const introEligible = () => replayEligible() && current.current.page === "home" && !current.current.customBackground;
    // A pause may not end a running intro (the modal must freeze the world, not
    // the shot), so the surface check that guards it deliberately ignores
    // `paused`. Replay still requires an unpaused, settled Home.
    const introSurfaceEligible = () => Boolean(renderer) && !lost && tier?.kind === "animated" &&
      requestedInputs().material === "lattice";
    const introCanContinue = () => introSurfaceEligible()
      && current.current.phase === "idle" && current.current.page === "home";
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

    function copyVisibleCanvas(): HTMLCanvasElement | null {
      if (activeCanvas.width <= 0 || activeCanvas.height <= 0) return null;
      const copy = document.createElement("canvas");
      copy.width = activeCanvas.width; copy.height = activeCanvas.height;
      let context: CanvasRenderingContext2D | null = null;
      try { context = copy.getContext("2d"); } catch { return null; }
      if (!context) return null;
      try { context.drawImage(activeCanvas, 0, 0); } catch { return null; }
      return copy;
    }

    function visibleStaticSnapshot(): HTMLCanvasElement | null {
      if (!staticSnapshot) return null;
      const copy = document.createElement("canvas");
      copy.width = staticSnapshot.width; copy.height = staticSnapshot.height;
      let context: CanvasRenderingContext2D | null = null;
      try { context = copy.getContext("2d"); } catch { return null; }
      if (!context) return null;
      try {
        context.drawImage(staticSnapshot, 0, 0);
        if (staticOverlay) {
          const opacity = Number(getComputedStyle(staticOverlay.element).opacity);
          if (Number.isFinite(opacity) && opacity > 0) {
            context.globalAlpha = Math.min(1, opacity);
            context.drawImage(staticOverlay.element, 0, 0, copy.width, copy.height);
          }
        }
      } catch { return null; }
      return copy;
    }

    function cancelStaticCrossfade() {
      if (!staticOverlay) return;
      const current = staticOverlay;
      staticOverlay = null;
      try { current.animation?.cancel(); } catch { /* ignore */ }
      current.element.remove();
    }

    function startStaticCrossfade(previous: HTMLCanvasElement) {
      if (!host) return;
      cancelStaticCrossfade();
      const overlay = document.createElement("canvas");
      overlay.className = "world-scene__crossfade";
      overlay.width = previous.width; overlay.height = previous.height;
      overlay.style.opacity = "1";
      let context: CanvasRenderingContext2D | null = null;
      try { context = overlay.getContext("2d"); } catch { return; }
      if (!context) return;
      try { context.drawImage(previous, 0, 0); } catch { return; }
      host.insertBefore(overlay, activeCanvas.nextSibling);
      if (typeof overlay.animate !== "function") { overlay.remove(); return; }
      let animation: Animation;
      try {
        animation = overlay.animate(
          [{ opacity: 1 }, { opacity: 0 }],
          { duration: MOTION.duration.slow * 1000, easing: cubicCss(MOTION.ease), fill: "forwards" },
        );
      } catch { overlay.remove(); return; }
      const entry = { element: overlay, animation };
      staticOverlay = entry;
      const finish = () => {
        if (staticOverlay === entry) staticOverlay = null;
        try { animation.cancel(); } catch { /* ignore */ }
        overlay.remove();
      };
      animation.onfinish = finish;
      animation.oncancel = () => { if (staticOverlay === entry) staticOverlay = null; overlay.remove(); };
    }

    function clearIntroTimers() {
      if (pendingTimer !== null) { clearTimeout(pendingTimer); pendingTimer = null; }
      if (deadlineTimer !== null) { clearTimeout(deadlineTimer); deadlineTimer = null; }
      if (finishTimer !== null) { clearTimeout(finishTimer); finishTimer = null; }
    }

    function disposeWordmark() {
      wordmark?.dispose();
      wordmark = null;
      if (host) {
        host.dataset.worldWordmark = "off";
        host.dataset.worldWordmarkMode = "off";
        host.dataset.worldWordmarkPhase = "done";
        host.dataset.worldWordmarkLit = "0";
        host.dataset.worldWordmarkVisible = "0";
      }
    }

    function publishWordmarkStats(stats: WordmarkStats, intro: WorldFrame["intro"]) {
      const el = host!;
      el.dataset.worldWordmark = stats.active ? "on" : "off";
      el.dataset.worldWordmarkMode = intro.mode ?? "off";
      el.dataset.worldWordmarkPhase = stats.phase;
      el.dataset.worldWordmarkLit = String(stats.lit);
      el.dataset.worldWordmarkVisible = String(stats.visible);
      el.dataset.worldWordmarkLanded = String(stats.landed);
      el.dataset.worldWordmarkFront = stats.front.toFixed(1);
      el.dataset.worldWordmarkTime = String(Math.round(stats.timeMs));
      el.dataset.worldWordmarkCells = String(stats.cells);
      el.dataset.worldWordmarkLitAt = stats.firstFullAt === null ? "" : String(Math.round(stats.firstFullAt));
      el.dataset.worldWordmarkFallAt = String(WORDMARK_FALL_START_MS);
      el.dataset.worldWordmarkHoldMs = String(WORDMARK_HOLD_MS);
      el.dataset.worldWordmarkTone = "lit";
    }

    function isJsdom() {
      return typeof navigator !== "undefined" && navigator.userAgent.includes("jsdom");
    }

    /**
     * The fall and the rise must never run inside the first-frame stall of the
     * world renderer, the character WebGL canvas or the glass dock. These probes
     * sample that work; the CSS warm state keeps the character/dock in the paint
     * tree while the wordmark is still dim, and the canvas gets a zero-opacity
     * composite beat before the reveal.
     */
    function publishStartup() {
      const el = host!;
      el.dataset.worldStartup = startupReady ? (startupDegraded ? "degraded" : "ready") : "warming";
      el.dataset.worldStartupRenderer = startupRendererReady ? "ready" : "pending";
      el.dataset.worldStartupCharacter = startupCharacterReady ? "ready" : "loading";
      el.dataset.worldStartupDock = startupDockReady ? "ready" : "pending";
      el.dataset.worldStartupBeforeFall = String(startupReady && startupBeforeFall);
      el.dataset.worldStartupDegraded = String(startupDegraded);
      el.dataset.worldStartupAt = startupReadyAtMs === null ? "" : String(Math.round(startupReadyAtMs));
    }

    function preloadCharacterSkin() {
      if (startupSkinPreloaded || isJsdom() || typeof Image === "undefined") return;
      const node = document.querySelector<HTMLElement>(".vx-home .vx-character-canvas[data-skin-url]");
      const url = node?.dataset.skinUrl;
      if (!url) return;
      startupSkinPreloaded = true;
      try {
        const image = new Image();
        image.decoding = "async";
        image.src = url;
        const decoded = image.decode?.();
        if (decoded) void decoded.catch(() => { /* the character reports its own error */ });
      } catch {
        // A failed preload must not affect the intro; CharacterCanvas retries.
      }
    }

    function markStartupReady(timeMs: number, beforeFall = timeMs < WORDMARK_FALL_START_MS) {
      if (startupReady) return;
      startupReady = true;
      startupReadyAtMs = timeMs;
      startupBeforeFall = beforeFall;
      publishStartup();
    }

    function probeStartup(frame: WorldFrame | null, now: number) {
      if (startupReady) return;
      if (renderer && startupPrewarmSlices < 2) {
        try {
          const result = renderer.prewarmSlice(startupPrewarmSlices as 0 | 1);
          startupPrewarmSlices = result === "unavailable" ? 2 : startupPrewarmSlices + 1;
        } catch {
          // The first real draw reports the failure; do not hold the intro on it.
          startupPrewarmSlices = 2;
        }
      }
      startupRendererReady = Boolean(renderer) && drawn > 0 && startupPrewarmSlices >= 2;
      if (isJsdom()) {
        // The focused intro tests render WorldScene alone. There is no Home DOM
        // to warm, and the fake canvas has no layout; treat both as ready.
        startupCharacterReady = true;
        startupDockReady = true;
      } else {
        const character = document.querySelector<HTMLElement>(".vx-home .vx-character-canvas");
        const characterState = character?.dataset.characterState;
        startupCharacterReady = !character || !characterState
          || characterState === "ready" || characterState === "error";
        const dock = document.querySelector<HTMLElement>(".vx-home__console-wrap");
        if (!dock) startupDockReady = true;
        else {
          // This is the dock's first layout/paint while the wordmark is dim;
          // the warm CSS already made it visible with opacity 0.
          const rect = dock.getBoundingClientRect();
          startupDockReady = rect.width > 0 && rect.height > 0;
        }
        preloadCharacterSkin();
      }
      const timeMs = frame?.intro.timeMs ?? 0;
      if (startupRendererReady && startupCharacterReady && startupDockReady) {
        markStartupReady(timeMs);
        return;
      }
      // Do not let a permanently loading skin hold the launch hostage. After a
      // bounded wait the shot proceeds; the probe records that it was degraded.
      if (frame && frame.intro.timeMs >= STARTUP_GATE_MS) {
        startupHoldStartedAt ??= now;
        if (now - startupHoldStartedAt >= STARTUP_HOLD_MAX_MS) {
          startupDegraded = true;
          markStartupReady(timeMs, false);
          return;
        }
      }
      publishStartup();
    }

    function syncHomeWarm(frame: WorldFrame | null = lastFrame) {
      const stage = getIntroStage().stage;
      // `data-home-warm` is a compositor hint as well as the early-stage cover:
      // it must survive the console stage while the character fade and the dock
      // rise still run, and only leave when the intro flag closes.
      const warm = introMode === "cold" && introKeepsHomeWarm(stage);
      if (warm) html.dataset.homeWarm = "true";
      else delete html.dataset.homeWarm;
      // The probe has a narrower meaning: the Home has been painted while the
      // wordmark is still lit. A slow frame can publish the console stage and
      // reach the lit hold in the same frame, or a deadline can paint the hold
      // in its tail; both remain "under the still-lit wordmark".
      const mode = introMode ?? introTail?.mode ?? null;
      const lit = Boolean(frame?.intro.active && frame.intro.timeMs < WORDMARK_FALL_START_MS)
        || Boolean(introTail && introTail.fromTime < WORDMARK_FALL_START_MS);
      host!.dataset.worldStartupWarm = isEarlyHomeStage(stage) || (mode === "cold" && lit) ? "on" : "off";
    }

    function isEarlyHomeStage(stage: string): boolean {
      return introMode === "cold"
        && (stage === "pending" || stage === "word" || stage === "world" || stage === "character");
    }

    function warmRevealCanvas() {
      if (revealWarmed || !activeCanvas || tier.kind === "css") return;
      revealWarmed = true;
      if (typeof activeCanvas.animate !== "function") return;
      try {
        // A visible-but-transparent composite beat rasterises the masked canvas
        // and its layer during the dim phase instead of on the fall's first frame.
        const warm = activeCanvas.animate(
          [{ opacity: 0 }, { opacity: .004 }, { opacity: 0 }],
          { duration: 48, easing: "linear", fill: "forwards" },
        );
        warm.onfinish = () => { try { warm.cancel(); } catch { /* ignore */ } };
      } catch {
        // A browser without Web Animations simply reveals as before.
      }
    }

    function paintWordmarkTail(now: number) {
      if (!introTail || !wordmark) return;
      const elapsed = Math.max(0, now - introTail.startedAtReal);
      const riseRemaining = Math.max(0, WORDMARK_LAND_END_MS - introTail.fromTime);
      const riseRun = riseRemaining / Math.max(1e-9, introTail.rate);
      // The reduced rate belongs to the departure only; a tail that starts in the
      // fade keeps its current visual position instead of rewinding.
      const timeMs = introTail.fromTime >= WORDMARK_LAND_END_MS
        ? Math.min(WORDMARK_FADE_END_MS, introTail.fromTime + elapsed)
        : elapsed < riseRun
          ? Math.min(WORDMARK_LAND_END_MS, introTail.fromTime + elapsed * introTail.rate)
          : Math.min(WORDMARK_FADE_END_MS, WORDMARK_LAND_END_MS + (elapsed - riseRun));
      const intro: WorldIntroFrame = {
        active: true,
        mode: introTail.mode,
        timeMs,
        sweep: Math.min(1, Math.max(0, (timeMs - WORDMARK_GATHER_START_MS)
          / Math.max(1, WORDMARK_GATHER_END_MS - WORDMARK_GATHER_START_MS))),
        fall: Math.min(1, Math.max(0, (timeMs - WORDMARK_FALL_START_MS)
          / Math.max(1, WORDMARK_LAND_END_MS - WORDMARK_FALL_START_MS))),
        skip: 0,
      };
      try { publishWordmarkStats(wordmark.paint(intro, islandAnchor()), intro); }
      catch { /* decorative layer */ }
      if (timeMs >= WORDMARK_FADE_END_MS) {
        introTail = null;
        disposeWordmark();
      }
    }

    function beginWordmarkTail(timeMs: number, mode: IntroMode, now: number): boolean {
      if (!wordmark || timeMs >= WORDMARK_FADE_END_MS) return false;
      // When the console lands before the cells have left, slow the tail's
      // visual rate so even this late departure still spans roughly 320 ms of
      // real frames instead of flashing through the remaining 50 ms.
      const riseRemaining = WORDMARK_LAND_END_MS - timeMs;
      const rate = riseRemaining > 0 ? Math.min(1, Math.max(.22, riseRemaining / 320)) : 1;
      introTail = { startedAtReal: now, fromTime: timeMs, mode, rate };
      return true;
    }

    function publishCalmWordmark(phase: "static" | "leaving" | "done", tone: "lit" | "text" = "lit") {
      const el = host!;
      el.dataset.worldWordmark = phase === "done" ? "off" : "on";
      el.dataset.worldWordmarkMode = "static";
      el.dataset.worldWordmarkPhase = phase;
      el.dataset.worldWordmarkLit = phase === "done" ? "0" : String(WORDMARK_CELL_COUNT);
      el.dataset.worldWordmarkVisible = phase === "done" ? "0" : String(WORDMARK_CELL_COUNT);
      el.dataset.worldWordmarkLanded = String(WORDMARK_CELL_COUNT);
      el.dataset.worldWordmarkCells = String(WORDMARK_CELL_COUNT);
      el.dataset.worldWordmarkTone = tone;
      delete el.dataset.worldWordmarkFront;
      delete el.dataset.worldWordmarkTime;
      delete el.dataset.worldWordmarkLitAt;
      delete el.dataset.worldWordmarkFallAt;
      delete el.dataset.worldWordmarkHoldMs;
    }

    function disposeCalmWordmark(reset = false) {
      const existed = calmWordmark !== null;
      const wasCommitted = calmWordmarkCommitted;
      calmWordmark?.dispose();
      calmWordmark = null;
      calmWordmarkCommitted = false;
      if (reset && !wasCommitted) calmIntroConsumed = false;
      if (existed) publishCalmWordmark("done");
    }

    function calmWordmarkHost(): HTMLElement {
      // Mount behind the page content instead of inside the world canvas stack:
      // the calm wordmark then sits over the world, under the Home UI, and the
      // existing world-only capture helper (which hides .vx-app-main) never
      // mistakes it for terrain pixels.
      return document.querySelector<HTMLElement>(".vx-app-main") ?? host!;
    }

    function calmWordmarkSize(): [number, number] {
      const element = calmWordmarkHost();
      return [element.clientWidth || width, element.clientHeight || height];
    }

    function maybeStartCalmWordmark(calm: boolean, highContrast: boolean) {
      const input = current.current;
      if (!calm || calmWordmark || calmIntroConsumed) return;
      if (input.page !== "home" || input.phase !== "idle" || input.paused || input.homeCommitted === false) return;
      if (document.hidden || !visible) return;
      calmIntroConsumed = true;
      const tone = highContrast ? "text" : "lit";
      const [hostWidth, hostHeight] = calmWordmarkSize();
      try {
        const fallback = createWordmarkFallback(calmWordmarkHost(), hostWidth, hostHeight, {
          highContrast,
          theme: html.dataset.theme === "light" ? "light" : "dark",
          onCommitted: () => { calmWordmarkCommitted = true; },
          onPhase: phase => {
            if (phase === "done") {
              calmWordmark = null;
              publishCalmWordmark("done", tone);
            } else {
              publishCalmWordmark(phase, tone);
            }
          },
        });
        calmWordmark = fallback;
        publishCalmWordmark("static", tone);
        fallback.start();
      } catch {
        calmWordmark = null;
        calmIntroConsumed = false;
      }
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
        // The dim world is in view from the intro's first frame while the stage is
        // still "word"; once it is in, the word-stage hide must not cancel it.
        if (!introWorldStarted) setReveal("hidden");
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
      introWorldWoken = false;
      introFinish = null;
      introFinishComplete = false;
      introTail = null;
      director.holdIntroAt(null);
      delete html.dataset.homeWarm;
      host!.dataset.worldStartupWarm = "off";
      clearIntroTimers();
      disposeWordmark();
      disposeCalmWordmark();
      director.endIntro();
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

    /**
     * Never cut the shot: from the moment the deadline or a skip arrives, the rest
     * of the intro is played on the wall clock as one compressed, eased finish.
     * The console is revealed at the start of the finish, so launch-readiness does
     * not wait for the last cells to land.
     */
    function beginCompressedFinish(now: number, stage: "console" | "skip") {
      if (introFinish || introT0 === null || !introMode) return;
      introConsumed = true;
      introPending = false;
      introFinishComplete = false;
      introTail = null;
      director.holdIntroAt(null);
      clearIntroTimers();
      // The finish always carries the camera all the way down to the Home framing.
      if (!director.beginIntroFinish(now, Math.max(WORDMARK_FADE_END_MS, INTRO_CAMERA_END_MS), INTRO_FINISH_MS)) {
        finishIntro();
        return;
      }
      introFinish = { startedAtReal: now, stage };
      if (!introWorldStarted) startWorldDormant(true);
      if ((lastFrame?.intro.timeMs ?? 0) < WORDMARK_FALL_START_MS) {
        host!.dataset.worldFallAt = String(Math.round(lastFrame?.intro.timeMs ?? 0));
      }
      publishIntroStage(stage, introMode);
      // The compressed finish/skip still owes the dock rise and the character
      // fade; keep their compositor hint until `finishIntro` closes the intro.
      if (introMode === "cold") html.dataset.homeWarm = "true";
      host!.dataset.worldStartupWarm = "off";
      finishTimer = setTimeout(() => {
        finishTimer = null;
        const activeFinish = introFinish;
        if (!activeFinish || disposed) return;
        // A hidden window may never deliver another animation frame. Paint the
        // final eased state once, then let endIntro's normal cleanup take over.
        // Use the finish's own end time so a mocked/lagging wall clock cannot
        // leave the last frame short of its target.
        if (renderer && permitted()) {
          paint(activeFinish.startedAtReal + INTRO_FINISH_MS, 0);
          start();
        } else finishIntro();
      }, INTRO_FINISH_MS + 34);
      start();
    }

    function scheduleDeadline(fromMs: number) {
      if (deadlineTimer !== null) clearTimeout(deadlineTimer);
      const remaining = Math.max(1, MOTION.intro.deadlineMs - (performance.now() - fromMs));
      deadlineTimer = setTimeout(() => {
        deadlineTimer = null;
        if (introT0 === null || !introMode || introFinish || disposed) return;
        beginCompressedFinish(performance.now(), "console");
      }, remaining);
    }

    function beginIntroTimeline(t0: number, mode: IntroMode) {
      introPending = false;
      introMode = mode;
      introT0 = t0;
      coldConsolePaintAtMs = undefined;
      coldConsolePaintAtRealMs = undefined;
      introWorldStarted = false;
      introWorldWoken = false;
      introFinish = null;
      introFinishComplete = false;
      introTail = null;
      if (mode === "replay") {
        startupRendererReady = true;
        startupCharacterReady = true;
        startupDockReady = true;
        startupReady = true;
        startupBeforeFall = true;
        startupDegraded = false;
        startupReadyAtMs = 0;
      }
      startupHoldStartedAt = null;
      startupPrewarmSlices = 0;
      startupSkinPreloaded = false;
      revealWarmed = false;
      director.holdIntroAt(null);
      clearIntroTimers();
      disposeWordmark();
      director.beginIntro(mode);
      delete host!.dataset.worldFallAt;
      wordmark = createWordmarkPainter(host!, width, height);
      publishIntroStage("word", mode);
      syncHomeWarm();
      if (mode === "cold") warmRevealCanvas();
      publishStartup();
      scheduleDeadline(t0);
    }

    function queueIntro() {
      if (introPending || introT0 !== null) return;
      introPending = true;
      introMode = "cold";
      publishIntroStage("pending", "cold");
      syncHomeWarm();
      publishStartup();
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

    /** The island's projected top centre in host pixels, where the falling dots land. */
    function islandAnchor(): { x: number; y: number } | null {
      if (lost || current.current.page !== "home") return null;
      return renderer?.islandTop ?? null;
    }

    /**
     * The world is in the shot from the first frame, dim: the dots lift out of it.
     * The canvas fades up to the dormant level and holds there (fill forwards)
     * until the landing wakes it. `force` skips the first-draw check for a
     * finish that must show the world now.
     */
    function startWorldDormant(force = false) {
      if (introWorldStarted || tier.kind === "css") return;
      if (!force && (drawn === 0
        || (current.current.page === "home" && !hasMeasuredAnchor && !homeAnchorDeadlineReached))) return;
      introWorldStarted = true;
      // Read where the canvas is before un-hiding it: a hidden canvas starts from 0.
      const from = revealState === "hidden" ? 0 : Number(getComputedStyle(activeCanvas).opacity || 0);
      setReveal("reveal");
      animateCanvasOpacity(Math.min(from, MOTION.intro.dormantOpacity), MOTION.intro.dormantOpacity,
        MOTION.intro.dormantMs, cubicCss(MOTION.ease));
    }

    /**
     * The first fallen dot reaches the ground: the world wakes from dormant to full
     * ink while the light ring (director) rolls out of the island.
     */
    function startWorldWake() {
      if (introWorldWoken) return;
      if (!introWorldStarted) startWorldDormant(true);
      introWorldWoken = true;
      let from: number = MOTION.intro.dormantOpacity;
      try { from = Number(getComputedStyle(activeCanvas).opacity || from); } catch { /* keep the dormant level */ }
      animateCanvasOpacity(Math.min(1, from), 1, MOTION.intro.wakeMs, cubicCss(MOTION.ease), () => {
        if (!disposed && getIntroStage().stage !== "word" && getIntroStage().stage !== "pending") {
          setReveal("shown");
        }
      });
    }

    function finishIntro(options?: { tailFrom?: number; mode?: IntroMode; now?: number }) {
      introConsumed = true;
      introPending = false;
      introT0 = null;
      introFinish = null;
      introFinishComplete = false;
      const wasReplay = introMode === "replay";
      const tailFrom = options?.tailFrom;
      const tailMode = options?.mode ?? introMode;
      introMode = null;
      director.holdIntroAt(null);
      clearIntroTimers();
      // The stage closes on its schedule even when the capped visual clock has
      // not reached the landing. The tail keeps the same painter alive from the
      // position it held, so the launch flag never waits for the last cell.
      let tailStarted = false;
      if (tailFrom !== undefined && tailMode !== null) {
        tailStarted = beginWordmarkTail(tailFrom, tailMode, options?.now ?? performance.now());
      }
      if (!tailStarted) {
        introTail = null;
        disposeWordmark();
      }
      director.endIntro();
      publishIntroStage("off", null);
      delete html.dataset.homeWarm;
      host!.dataset.worldStartupWarm = "off";
      hoverSuppressUntil = Math.max(hoverSuppressUntil, performance.now() + 1000);
      renderer?.setPointer(null);
      // A shot that ends before its landing still wakes the world on its own beat.
      if (introWorldStarted && !introWorldWoken) startWorldWake();
      if (!introWorldStarted && !wasReplay) syncHomeReveal();
      if (introTail) start();
      schedulePrewarm();
    }

    /**
     * The wordmark and every visual envelope normally run on the director's capped
     * visual clock, not on `performance.now()`: a stalled frame freezes the sweep, the
     * fall and the world rise instead of fast-forwarding them. Two wall-clock exceptions
     * are deliberate: the console's CSS reveal, and the single compressed finish that a
     * deadline or skip starts (so a lagging visual clock can never cut the shot).
     */
    function advanceIntroTimeline(frame: WorldFrame, now: number): boolean {
      if (introT0 === null || !introMode) return false;
      const elapsed = frame.intro.timeMs;
      const realElapsed = Math.max(0, now - introT0);
      if (!frame.intro.active) {
        finishIntro();
        return true;
      }
      // The deadline never ends the intro by itself. A timer normally starts the
      // finish; this catches a blocked timer on the first frame after it.
      if (!introFinish && realElapsed >= MOTION.intro.deadlineMs) {
        beginCompressedFinish(now, "console");
        return false;
      }
      if (introFinish) {
        const progress = Math.min(1, Math.max(0, (now - introFinish.startedAtReal) / INTRO_FINISH_MS));
        // The wake is anchored to the first landing, whichever clock the finish uses.
        if (!introWorldStarted) startWorldDormant(true);
        if (frame.intro.timeMs >= INTRO_WAKE_START_MS) startWorldWake();
        if (getIntroStage().stage !== introFinish.stage) {
          publishIntroStage(introFinish.stage, introMode);
          syncHomeWarm();
        }
        if (progress >= 1) {
          // Let this frame paint the fully faded wordmark, then end after the draw.
          introFinishComplete = true;
        }
        return false;
      }
      let stageElapsed = elapsed;
      // The stages follow the one visual clock, in order: the console never rises
      // before the camera has brought the world in, even when a slow start-up frame
      // held that clock. Only once the console stage is painted does its own CSS
      // reveal (launch-readiness) count on the wall clock from that first paint.
      const consoleActive = introMode === "cold" && getIntroStage().stage === "console";
      if (consoleActive) {
        // Anchor the reveal at the first paint after the stage changed: the CSS
        // transition starts when the browser renders it, not when React commits.
        if (coldConsolePaintAtMs === undefined || coldConsolePaintAtRealMs === undefined) {
          coldConsolePaintAtMs = Math.max(elapsed, MOTION.intro.consoleStartMs);
          coldConsolePaintAtRealMs = realElapsed;
        }
        const paintedAtMs = coldConsolePaintAtMs ?? elapsed;
        const paintedAtRealMs = coldConsolePaintAtRealMs ?? realElapsed;
        stageElapsed = paintedAtMs + Math.max(0, realElapsed - paintedAtRealMs);
      }
      const nextStage = introStageAt(stageElapsed, coldConsolePaintAtMs);
      if (nextStage === "off") {
        // The console's reveal runs on the wall clock from its first paint; the
        // camera stays on the visual clock. If a stall left the camera short of
        // the Home framing, the compressed finish brings it down in one eased
        // move: ending the intro here would snap the camera. The cells are gone
        // before the tilt ends, so a tail is only a fallback.
        if (frame.intro.timeMs < INTRO_CAMERA_END_MS) {
          beginCompressedFinish(now, "console");
          return false;
        }
        if (frame.intro.timeMs < WORDMARK_FADE_END_MS) {
          finishIntro({ tailFrom: frame.intro.timeMs, mode: introMode, now });
          return true;
        }
        finishIntro();
        return true;
      }
      // The dim world comes in with the first frame; the first landing wakes it.
      // Both run on the intro's visual clock, with the dots.
      if (!introWorldStarted) startWorldDormant();
      if (elapsed >= WORDMARK_FALL_START_MS && host!.dataset.worldFallAt === undefined) {
        host!.dataset.worldFallAt = String(Math.round(elapsed));
      }
      if (elapsed >= INTRO_WAKE_START_MS) startWorldWake();
      if (getIntroStage().stage !== nextStage) {
        publishIntroStage(nextStage, introMode);
        syncHomeWarm();
      }
      return false;
    }

    function replayIntro() {
      if (!replayEligible() || !permitted()) return;
      const now = performance.now();
      introConsumed = true;
      introPending = false;
      introT0 = null;
      introWorldStarted = false;
      introWorldWoken = false;
      introFinish = null;
      introFinishComplete = false;
      clearIntroTimers();
      disposeWordmark();
      director.step(0, now);
      beginIntroTimeline(now, "replay");
      if (revealState !== "hidden" && tier.kind !== "css") {
        // The world stays in view and dims to the same dormant level a cold start
        // opens on, while the camera eases back out; the landing wakes it again.
        introWorldStarted = true;
        setReveal("reveal");
        const currentOpacity = Number(getComputedStyle(activeCanvas).opacity || 1);
        animateCanvasOpacity(currentOpacity, MOTION.intro.dormantOpacity, MOTION.intro.dormantMs, cubicCss(MOTION.easeInOut));
      } else {
        setReveal("hidden");
      }
      paint(now, 0);
      start();
    }

    function skipIntro(event?: Event) {
      if (event?.target instanceof Element && event.target.closest("[data-world-intro-replay]")) return;
      if (event instanceof KeyboardEvent && isModifierKey(event)) return;
      // Calm tiers show a decorative static wordmark; a click or key fades it
      // early, exactly as it skips the swept intro, without touching the console.
      if (calmWordmark) {
        calmWordmark.skip();
        return;
      }
      const stage = getIntroStage().stage;
      if (stage === "off" || stage === "skip" || introFinish) return;
      // Pending has no wordmark on screen yet, so there is no shot to cut: a
      // click ends the wait at once, exactly like the pending timeout.
      if (introT0 === null) {
        introConsumed = true;
        introPending = false;
        endIntro(true);
        publish(director.step(0, performance.now()));
        start();
        return;
      }
      beginCompressedFinish(performance.now(), "skip");
    }

    function stop() {
      if (animation !== null) cancelAnimationFrame(animation);
      animation = null; lastDraw = null; lastGpuAt = null; lastSubmissionAt = null; skippedSubmissions = 0; budgetSource = null;
      lastRafAt = null; rafIntervals.length = 0;
      finishPress();
    }

    // The tier is a visible state input, not a measurement or a draw: publish it
    // in the same commit that selects it (context restoration, reduced motion,
    // Lite) so the CSS fallback never outlives the renderer by a frame.
    function publishTier() {
      host!.dataset.worldTier = lost || !renderer ? "css" : tier.kind;
    }

    function publish(frame: WorldFrame) {
      // The unfocused pause may only apply once the woken transition has landed. Preparing
      // settles when the front envelope reaches FRONT_START, so a long download does not pin
      // the GPU awake behind an unfocused window.
      const preparingArrived = current.current.phase === "preparing" &&
        frame.front >= Math.min(MOTION.world.frontStart, frame.frontMax) - .5 && frame.ringAmp >= .99;
      if (wakeUntilSettled && (frame.settled || !frame.active || preparingArrived)) {
        wakeUntilSettled = false;
        // The transition already owns the last painted frame: no extra still.
        if (current.current.paused) pauseFrameDone = true;
      }
      host!.dataset.worldFrames = String(drawn);
      host!.dataset.worldSettled = String(frame.settled && !lost && tier.kind === "animated");
      host!.dataset.worldMaterial = renderer?.material ?? "solid";
      host!.dataset.worldScene = submittedScene;
      host!.dataset.worldStation = current.current.station ?? (current.current.page === "home" ? "home" : "content");
      host!.dataset.worldCamera = frame.eye.map(value => value.toFixed(2)).join(",");
      host!.dataset.worldMorph = frame.morph.transit.toFixed(2);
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
      publishTier();
      host!.dataset.worldGrid = String(tier.grid);
      host!.dataset.worldParticles = String(renderer?.material === "lattice" ? tier.particleSide ** 2 : 0);
      host!.dataset.worldDpr = renderer ? (activeCanvas.width / width).toFixed(3) : "0.000";
      host!.dataset.motion = tier?.kind === "animated" ? "full" : "reduced";
      host!.dataset.paused = String(!permitted() || !renderer);
      const capability = getWorldCapability();
      host!.dataset.worldWebgl2 = capability.webgl2 === null ? "unknown" : String(capability.webgl2);
      host!.dataset.worldHardware = capability.hardware === null ? "unknown" : String(capability.hardware);
      host!.dataset.worldContextLost = String(capability.contextLost);
      lastFrame = frame;
      const availability = current.current.effects === "lite" ? "lite"
        : lost || !renderer ? "css"
        : renderer.capabilities.floatTargets ? "available" : "solid-only";
      publishWorldAvailability(availability);
      syncPointerBindings();
      publishIslandTop();
    }

    function clearIslandTop() {
      if (publishedIslandTop) publishedIslandTop = "";
      delete host!.dataset.worldIslandTopX;
      delete host!.dataset.worldIslandTopY;
      delete host!.dataset.worldIslandTopSource;
    }

    /**
     * Publish the island's projected top centre in viewport pixels. The renderer
     * computes it from the seat and the exact camera it drew with; before a frame
     * (or in Lite, where there is no canvas) the seat's own rect is the same
     * point, so the character still lands on the static island.
     */
    function publishIslandTop(force = false) {
      if (disposed) return;
      if (current.current.page !== "home") { clearIslandTop(); return; }
      const projected = !lost ? renderer?.islandTop : null;
      let x: number, y: number, source: "renderer" | "seat";
      if (projected) {
        x = hostLeft + projected.x; y = hostTop + projected.y; source = "renderer";
      } else {
        const seat = document.querySelector("[data-island-seat]");
        const bounds = seat?.getBoundingClientRect();
        if (!bounds || bounds.width <= 0 || bounds.height <= 0) return;
        x = bounds.left + bounds.width / 2; y = bounds.bottom; source = "seat";
      }
      if (!Number.isFinite(x) || !Number.isFinite(y)) return;
      const key = `${x.toFixed(2)},${y.toFixed(2)},${source}`;
      if (!force && key === publishedIslandTop) return;
      publishedIslandTop = key;
      host!.dataset.worldIslandTopX = x.toFixed(2);
      host!.dataset.worldIslandTopY = y.toFixed(2);
      host!.dataset.worldIslandTopSource = source;
      window.dispatchEvent(new CustomEvent<WorldIslandTopDetail>(WORLD_ISLAND_TOP_EVENT, { detail: { x, y } }));
    }

    function stopPrewarm() {
      prewarmCancel?.();
      prewarmCancel = null;
    }

    // P28 / FX-11: only the animated tier pays for a shader prewarm, and only
    // once Home has an accepted frame and the intro is over, so no idle slice
    // competes with the wordmark or the reveal. The scheduler adds at most three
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
      cancelStaticCrossfade();
      staticSnapshot = null; paintedStaticState = ""; qualityFade = null;
      prewarmScheduled = false;
      pendingFit = false;
      glyphBudgetPaused = false;
      director.interruptGlyph();
      if (!renderer) {
        activeCanvas.width = 0;
        activeCanvas.height = 0;
        publishWorldCapability({ rendererAvailable: false, contextLost: false });
        return;
      }
      renderer.dispose(true);
      renderer = null;
      lost = false;
      gpuComplete = false;
      needsSubmission = false;
      downgrades = 0;
      drawn = 0;
      paletteDirty = true;
      submittedScene = "unavailable";
      publishWorldCapability({ rendererAvailable: false, contextLost: false });
      cancelCanvasAnim();
      setReveal("hidden");
      const fresh = makeCanvas();
      activeCanvas.replaceWith(fresh);
      activeCanvas = fresh;
    }

    function ensureRenderer() {
      if (renderer || unsupported || disposed) return;
      try {
        renderer = createWorldRenderer(activeCanvas, {
          onLost: () => {
            publishWorldCapability({ contextLost: true, rendererAvailable: false });
            host!.dataset.worldContextLost = "true";
            fallback();
          },
          onRestored: () => {
            if (disposed) return;
            host!.dataset.worldContextLost = "false";
            publishWorldCapability({
              webgl2: true,
              hardware: renderer?.capabilities.hardware ?? true,
              floatTargets: Boolean(renderer?.capabilities.floatTargets),
              contextLost: false,
              rendererAvailable: true,
            });
            lost = false;
            glyphBudgetPaused = false;
            update(true);
          },
        });
      } catch { renderer = null; }
      if (!renderer) {
        unsupported = true;
        publishWorldCapability({ webgl2: false, hardware: false, floatTargets: false, contextLost: false, rendererAvailable: false });
      } else {
        publishWorldCapability({
          webgl2: true,
          hardware: renderer.capabilities.hardware,
          floatTargets: renderer.capabilities.floatTargets,
          contextLost: false,
          rendererAvailable: true,
        });
        paletteDirty = true;
        // A fresh renderer rebuilds its programs, so let the next Home frame
        // request a fresh idle prewarm.
        stopPrewarm();
        prewarmScheduled = false;
      }
    }

    function fallback() {
      stopPrewarm();
      cancelStaticCrossfade();
      staticSnapshot = null; paintedStaticState = ""; qualityFade = null;
      prewarmScheduled = false;
      lost = true; gpuComplete = false; introConsumed = true; glyphBudgetPaused = false; submittedScene = "unavailable";
      director.interruptGlyph();
      publishWorldCapability({ rendererAvailable: false });
      endIntro(true); stop();
      host!.dataset.worldTier = "css"; host!.dataset.worldScene = submittedScene;
      host!.dataset.worldSettled = "false"; host!.dataset.paused = "true";
      setReveal("hidden");
      publishWorldAvailability("css"); syncPointerBindings();
      publishIslandTop(true);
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
      if (next) {
        qualityFade = copyVisibleCanvas() ?? qualityFade;
        downgrades++; tier = next; renderer?.setTier(tier); fit(); needsSubmission = true; gpuComplete = false;
        // The lowest animated tier is the budget floor. Pause the decorative
        // constellation on the step that reaches it rather than waiting for a
        // further overrun window at the floor.
        if (!nextTier(next)) { glyphBudgetPaused = true; director.interruptGlyph(); }
      } else { glyphBudgetPaused = true; director.interruptGlyph(); }
    }

    function paletteFor(sample: ColourSample): WorldPalette {
      // Tokens change only with the dataset theme or forced colours; read the
      // computed styles there, never once per blended frame.
      const key = `${sample.theme}:${document.documentElement.dataset.theme ?? ""}:${sample.forcedColors}`;
      if (key !== paletteTokenKey || !paletteTokenCache) {
        paletteTokenKey = key;
        paletteTokenCache = worldTokens(sample.theme);
      }
      return worldPaletteFromColourSample(sample, paletteTokenCache);
    }

    function settledSample(): ColourSample {
      const snapshot = getColourSnapshot();
      return {
        scale: snapshot.scale,
        ambientPalette: snapshot.ambientPalette,
        readingPalette: snapshot.readingPalette,
        theme: snapshot.theme,
        forcedColors: snapshot.forcedColors,
        mix: 1,
      };
    }

    /** The provider publishes before its layout effect writes data-theme. */
    function themeHalfStep(sample: ColourSample): boolean {
      const datasetTheme = document.documentElement.dataset.theme;
      return getColourSnapshot().published && (datasetTheme === "light" || datasetTheme === "dark") && datasetTheme !== sample.theme;
    }

    /** The colours the next still is drawn with. */
    function stillPalette(): string {
      const sample = settledSample();
      return themeHalfStep(sample) ? appliedStillPalette : JSON.stringify(paletteFor(sample));
    }

    function syncPalette() {
      if (!renderer) return;
      const sample = tier.kind === "animated" ? getColourSample(performance.now()) : settledSample();
      // Do not mix the new scale with the old theme's tokens in that half-step;
      // the attribute mutation re-enters this function with matching tokens.
      if (themeHalfStep(sample)) return;
      const palette = paletteFor(sample);
      if (tier.kind === "static") appliedStillPalette = JSON.stringify(palette);
      renderer.setPalette(palette, true);
      paletteDirty = false;
      // Make sure the settled endpoint (mix 1) is submitted even when the last
      // frame landed just short of 450 ms; static tiers always snap.
      paletteFinalPending = tier.kind === "animated" && sample.mix < 1;
    }

    function colourBlending(): boolean {
      return getColourSample(performance.now()).mix < 1;
    }

    function paint(now: number, dt: number, scheduled = false) {
      if (!renderer || !permitted()) return;
      const drawAt = performance.now();
      // The colours are part of the still: a theme or accent change fades too.
      const staticState = tier.kind === "static"
        ? JSON.stringify([
          current.current.phase, current.current.fraction, Boolean(current.current.starting),
          current.current.page, current.current.station, current.current.scene, current.current.material,
          stillPalette(),
        ]) : "";
      const staticStateChanged = tier.kind === "static" && paintedStaticState !== "" && paintedStaticState !== staticState;
      const previousStaticVisible = staticStateChanged ? visibleStaticSnapshot() : null;
      if (scheduled && introPending) {
        // `introCanContinue` deliberately ignores pause: a modal that opened
        // after the cold start was committed may not hold the shot in pending.
        const readyForT0 = (current.current.homeCommitted !== false) && hostLaidOut() && introCanContinue();
        if (readyForT0) {
          introConsumed = true;
          // The first rAF timestamp can predate renderer startup by seconds.
          // Start the wall-clock deadline when we can actually draw the shot.
          beginIntroTimeline(drawAt, "cold");
        }
      }
      if (introPending || introT0 !== null || introTail) {
        syncHomeWarm();
        if (introT0 !== null && !introFinish) {
          // Warm one renderer slice per frame and sample the Home first-frame
          // work while the wordmark is still dim/sweeping/holding. The director
          // then keeps the clock at 899 until every probe is ready.
          probeStartup(lastFrame, now);
          const introRealElapsed = Math.max(0, now - introT0);
          // The visual hold may never push the console past its wall-clock
          // budget: release it when the launch-ready moment arrives, even if
          // the renderer/character/dock probe is still warming (it is reported
          // as degraded by its own 500 ms bound).
          director.holdIntroAt(
            startupReady || introRealElapsed >= MOTION.intro.consoleStartMs ? null : STARTUP_GATE_MS,
          );
        } else if (introPending) {
          probeStartup(null, now);
        }
      }
      if (renderer.frontMax) director.setFrontMax(renderer.frontMax);
      let frame = tier.kind === "static" ? director.snap() : director.step(dt, now);
      if (introT0 !== null) {
        if (advanceIntroTimeline(frame, now)) frame = director.step(0, now);
      }
      if (introPending || introT0 !== null || introTail) syncHomeWarm(frame);
      if (introTail) {
        paintWordmarkTail(now);
      } else if (wordmark) {
        try { publishWordmarkStats(wordmark.paint(frame.intro, islandAnchor()), frame.intro); }
        catch { /* the wordmark is decorative; never let it take the world down */ }
      }
      try {
        const floatSupport = renderer.capabilities.floatTargets;
        if (paletteDirty || paletteFinalPending || colourBlending()) syncPalette();
        const input = current.current;
        const weather = input.phase === "idle" && !introPending && introT0 === null
          ? input.weather : "clear";
        // A paused world keeps one still on screen: never one of a half-built gate.
        const result = renderer.draw(frame, dt, weather, input.paused ? "off" : launchCue(), input.wind);
        if (renderer.frontMax) director.setFrontMax(renderer.frontMax);
        lastDraw = now;
        if (lost) return;
        needsSubmission = !result.submitted;
        gpuComplete = false;
        const submissionGap = result.submitted && lastSubmissionAt !== null ? Math.max(0, drawAt - lastSubmissionAt) : 0;
        if (result.submitted) {
          drawn++; lastSubmissionAt = drawAt;
          if (tier.kind === "static") {
            staticSnapshot = copyVisibleCanvas();
            if (previousStaticVisible) startStaticCrossfade(previousStaticVisible);
            paintedStaticState = staticState;
          }
          if (qualityFade) {
            startStaticCrossfade(qualityFade);
            qualityFade = null;
          }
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
        // The pause opens over one frame attempt: it never keeps retrying in the
        // background while a modal is up. A skipped attempt still leaves the
        // already-composited still in place.
        if (pauseFramePending) {
          pauseFramePending = false;
          pauseFrameDone = true;
        }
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
        // The compressed finish paints its final fully faded frame first, so the
        // wordmark canvas is removed after the terrain already owns the shot.
        if (introFinishComplete) finishIntro();
      } catch { fallback(); }
    }

    function tick(now: number) {
      animation = null;
      if (!permitted() || tier.kind !== "animated") { publish(lastFrame); return; }
      if (pendingFit) {
        pendingFit = false;
        fit();
        needsSubmission = true;
        gpuComplete = false;
      }
      if (lastRafAt !== null && now > lastRafAt) {
        rafIntervals.push(now - lastRafAt);
        if (rafIntervals.length > 30) rafIntervals.shift();
      }
      lastRafAt = now;
      const introRunning = introPending || introT0 !== null || introTail !== null;
      if (current.current.scenic && !introRunning && lastDraw !== null && now - lastDraw < 33) {
        start();
        return;
      }
      paint(now, lastDraw === null ? 0 : Math.max(0, Math.min(.05, (now - lastDraw) / 1000)), true);
      start();
    }

    function start() {
      const introRunning = introPending || introT0 !== null || introTail !== null;
      // A paused scene submits no frames, except the one still that owns the
      // modal's opening frame (or a launch transition that is finishing).
      if (current.current.paused && !pauseFramePending && !wakeUntilSettled) return;
      if (renderer && permitted() && tier.kind === "animated" && (introRunning || !lastFrame.settled || current.current.phase === "running" || needsSubmission || !gpuComplete || pauseFramePending || paletteFinalPending || colourBlending()) && animation === null)
        animation = requestAnimationFrame(tick);
    }

    function measureLayout() {
      const rect = host!.getBoundingClientRect();
      hostLeft = rect.left; hostTop = rect.top;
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
      // The island's seat is independent of the character's feet: it is where the
      // old framing placed the island's top centre. The renderer projects that
      // point back for the character, so measuring the feet would be a feedback
      // loop (the island would chase the character it is carrying).
      const seat = document.querySelector("[data-island-seat]");
      const seatBounds = seat?.getBoundingClientRect();
      const validSeat = Boolean(seatBounds && seatBounds.width > 0 && seatBounds.height > 0);
      const seatNdc: [number, number] | null = validSeat
        ? [(seatBounds!.left + seatBounds!.width / 2 - rect.left) / nextWidth * 2 - 1, 1 - (seatBounds!.bottom - rect.top) / nextHeight * 2]
        : null;
      if (seatNdc) lastSeatNdc = seatNdc;
      return { width: nextWidth, height: nextHeight, ndc, anchor, hostRect: rect,
        seatNdc: seatNdc ?? lastSeatNdc,
        key: JSON.stringify([nextWidth, nextHeight, ...ndc, ...(seatNdc ?? lastSeatNdc ?? []), window.devicePixelRatio || 1]) };
    }

    function measureQuietBand(hostRect: DOMRect): { x: number; y: number; width: number; height: number } | null {
      if (current.current.page === "home" || typeof document === "undefined") return null;
      const headers = [...document.querySelectorAll<HTMLElement>(".vx-page-header")]
        .filter(header => !header.closest("[data-exiting='true']"));
      for (const header of headers) {
        const rect = header.getBoundingClientRect();
        if (rect.width <= 0 || rect.height <= 0) continue;
        // A toolbar straight on the page is read like the header: its fields
        // are too thin to cover the dots themselves.
        const toolbar = [...(header.closest("[data-page-stage]")?.querySelectorAll<HTMLElement>(".vx-page-toolbar") ?? [])]
          .find(item => !item.closest(".vx-panel, .vx-section-panel"))?.getBoundingClientRect();
        return {
          x: rect.left - hostRect.left,
          y: rect.top - hostRect.top,
          width: rect.width,
          height: Math.max(rect.height, (toolbar?.height ? toolbar.bottom : rect.top) - rect.top),
        };
      }
      return null;
    }

    function syncQuietBand(hostRect: DOMRect = host!.getBoundingClientRect()) {
      // One measured calm band serves both the WebGL dot shader and the CSS
      // lattice: its bottom edge (plus one group gap) is the mask stop.
      const quiet = measureQuietBand(hostRect);
      const quietKey = quiet ? `${quiet.x.toFixed(1)},${quiet.y.toFixed(1)},${quiet.width.toFixed(1)},${quiet.height.toFixed(1)}` : "";
      if (quietKey !== publishedQuietBand) {
        publishedQuietBand = quietKey;
        if (quiet) {
          host!.style.setProperty("--world-quiet-band-end", `${(quiet.y + quiet.height + 16).toFixed(1)}px`);
        } else {
          host!.style.removeProperty("--world-quiet-band-end");
        }
      }
      // Discover's results have no panel, so the calm goes on below its header.
      const open = quiet && document.querySelector("[data-page-stage='discover']:not([inert])");
      renderer?.setQuietBand(open ? { ...quiet, height: Math.max(quiet.height, hostRect.height - quiet.y) } : quiet);
    }

    function scheduleQuietBand() {
      // A stage mounts after the DOM commit; reading the new header inside the
      // observer callback would force the incoming page's first layout. Wait for
      // the next frame, where the page has already been laid out for its first
      // paint, and coalesce repeated stage mutations into one read.
      if (disposed || quietBandFrame !== null) return;
      quietBandFrame = requestAnimationFrame(() => {
        quietBandFrame = null;
        if (!disposed) syncQuietBand();
      });
    }

    function fit() {
      const next = measureLayout(); width = next.width; height = next.height; lastLayoutKey = next.key;
      if (trackedAnchor !== next.anchor) {
        if (trackedAnchor) resize?.unobserve(trackedAnchor);
        trackedAnchor = next.anchor; if (trackedAnchor) resize?.observe(trackedAnchor);
      }
      renderer?.resize(width, height, Math.min(window.devicePixelRatio || 1, tier.dprCap));
      renderer?.setAnchor(next.ndc);
      renderer?.setIslandSeat(next.seatNdc);
      syncQuietBand(next.hostRect);
      wordmark?.resize(width, height);
      if (calmWordmark) {
        const [calmWidth, calmHeight] = calmWordmarkSize();
        calmWordmark.resize(calmWidth, calmHeight);
      }
      publishIslandTop();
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
      const calm = effects === "lite" || reducedMotion || highContrast;
      if (!calm && calmWordmark) disposeCalmWordmark();
      const starting = Boolean(input.starting);
      const key = JSON.stringify([input.phase, input.fraction, starting, input.page, input.station, input.scene, input.material, input.paused, input.customBackground, input.homeCommitted, input.scenic, effects, reducedMotion, highContrast, document.hidden, visible, focused, lost, Boolean(fine?.matches)]);
      // Pause/focus is a flow input: it stops or starts the loop but never changes palette or
      // layout, so a phase change and the blur→idle flip share the fast path (real exit).
      const visualKey = JSON.stringify([input.page, input.station, input.scene, input.material, input.homeCommitted, input.scenic, effects, reducedMotion, highContrast, document.hidden, visible, lost, Boolean(fine?.matches)]);
      const visualChanged = visualKey !== lastVisualKey;
      if (!force && key === lastKey && visualKey === lastVisualKey && !paletteDirty) return;
      if (input.customBackground || calm) director.interruptGlyph();
      const launchStarted = previousPhase === "idle" && input.phase === "preparing";
      const phaseReturnedIdle = previousPhase !== "idle" && input.phase === "idle";
      const phaseStarted = previousPhase !== input.phase;
      const pausedChanged = previousPaused !== Boolean(input.paused);
      const focusChanged = previousFocused !== focused;
      const introRunning = introPending || introT0 !== null || introTail !== null || getIntroStage().stage !== "off";
      // A blur or modal that lands in the middle of a transition must not freeze it either:
      // the intro and a running launch transition always finish before the pause.
      const transitionInFlight = introRunning || (drawn > 0 && (input.phase === "running" ? !lastFrame.settled
        : input.phase === "idle" ? lastFrame.cry > 0 || lastFrame.ringAmp > 0
        : lastFrame.front < Math.min(MOTION.world.frontStart, lastFrame.frontMax) - .5));
      if (input.paused && (phaseStarted || transitionInFlight)) wakeUntilSettled = true;
      if (!input.paused) {
        pauseFramePending = false;
        pauseFrameDone = false;
      } else if (!pauseFrameDone && !wakeUntilSettled && !phaseStarted) {
        // One still frame after the modal opens; subsequent updates (focus,
        // dialog content) never draw behind it.
        pauseFramePending = true;
        pauseFrameDone = true;
      }
      // C9 fast path: phase, progress and starting are cheap inputs. When nothing else moved,
      // update the director and let the next rAF draw the transition's first frame. No palette
      // read, no layout measurement and no synchronous WebGL frame inside the commit.
      const flowOnly = !force && !paletteDirty && key !== lastKey && visualKey === lastVisualKey &&
        drawn > 0 && Boolean(renderer) && tier.kind !== "css" &&
        !introPending && introT0 === null && getIntroStage().stage === "off";
      if (flowOnly) {
        previousPhase = input.phase;
        previousPaused = Boolean(input.paused);
        previousFocused = focused;
        lastKey = key;
        const now = performance.now();
        if (phaseStarted && calmWordmark) disposeCalmWordmark();
        stop(); needsSubmission = true; gpuComplete = false;
        if (phaseReturnedIdle) {
          hoverSuppressUntil = Math.max(hoverSuppressUntil, now + 1000);
        }
        if (phaseStarted) renderer?.setPointer(null);
        // Keep this pre-step: the transition timestamps must be seeded on the first frame
        // after the commit, not against a gap that ended before it.
        if (tier.kind === "animated") director.step(0, now);
        director.setInputs(requestedInputs());
        if (launchStarted && permitted() && tier.kind === "animated") renderer?.shock(lastAnchorNdc);
        // The static tier has no animation loop; it still needs its one immediate frame.
        if (tier.kind === "static") {
          if (renderer && permitted()) paint(now, 0);
          else publish(director.snap());
        } else if ((pausedChanged || focusChanged) && !phaseStarted) {
          // A pure pause/unpause has no draw; publish the stop/resume so data-paused and
          // pointer bindings settle immediately. A phase change owns the first rAF instead.
          publish(lastFrame);
        }
        start();
        return;
      }
      const appearanceChanged = previousScene !== input.scene || previousMaterial !== input.material;
      const pageChanged = previousPage !== input.page;
      const stationChanged = previousStation !== input.station;
      previousPhase = input.phase;
      previousPaused = Boolean(input.paused);
      previousFocused = focused;
      previousPage = input.page;
      previousStation = input.station;
      previousScene = input.scene;
      previousMaterial = input.material;
      lastVisualKey = visualKey;
      const previousTierKind = tier.kind;
      const now = performance.now();
      lastKey = key; stop(); needsSubmission = true; gpuComplete = false;
      if (phaseReturnedIdle) {
        hoverSuppressUntil = Math.max(hoverSuppressUntil, now + 1000);
      }
      if (phaseStarted) renderer?.setPointer(null);
      if (input.page === "home") ensureHomeAnchorTimer();
      // Leaving Home disables picking immediately, before the deferred page
      // frame: a pointer move in the same task must not query the world.
      if (pageChanged && input.page !== "home") renderer?.setPointer(null);
      if (effects === "lite") {
        // Lite mode unloads the 3D WebGL renderer completely to save GPU/system memory.
        unloadRenderer();
        tier = selectTier({ webgl2: false, floatTargets: false, effects: "lite", reducedMotion, highContrast });
        director.setInputs(requestedInputs());
        director.snap();
        // Only a real intro ends here. A calm (static) wordmark already on screen
        // must survive palette, ambient or visibility updates and leave on its own
        // clock; a page change or launch is a real reason to fade it early.
        introConsumed = true;
        if (pageChanged || phaseStarted) disposeCalmWordmark();
        if (introPending || introT0 !== null || introTail !== null || getIntroStage().stage !== "off") endIntro(true);
        paletteDirty = false;
        fit();
        publish(director.step(0, now));
        maybeStartCalmWordmark(calm, highContrast);
        return;
      }
      ensureRenderer();
      tier = selectTier({ webgl2: Boolean(renderer) && !lost, floatTargets: Boolean(renderer?.capabilities.floatTargets), effects, reducedMotion, highContrast });
      for (let index = 0; index < downgrades; index++) tier = nextTier(tier) ?? tier;
      // A moving world leaves its last still behind: coming back to a still
      // later must not fade in a picture of another moment or page.
      if (tier.kind !== "static") { staticSnapshot = null; paintedStaticState = ""; }
      publishTier();
      budget = createFrameBudget(16.7);
      if (drawn > 0 && previousTierKind === "animated" && tier.kind === "animated") {
        director.step(0, now);
      }
      director.setInputs(requestedInputs());
      if (drawn === 0) director.snap();
      const activeStage = getIntroStage().stage;
      if (appearanceChanged || pageChanged || !introSurfaceEligible()) {
        introConsumed = true;
        if (activeStage !== "off") endIntro(true);
      } else if (!introCanContinue()) {
        introConsumed = true;
        if (introPending || activeStage !== "off") endIntro(true);
      } else if (!introConsumed && !introPending && introT0 === null && activeStage === "off") {
        // A paused/custom-background Home is still ineligible to begin the cold
        // shot; once it has begun, a modal may not end it again.
        if (introEligible()) queueIntro();
      } else if (!introConsumed && !introPending && introT0 === null && activeStage === "pending") {
        if (introEligible()) queueIntro();
      }
      try {
        if (force || appearanceChanged || previousTierKind !== tier.kind || drawn === 0) renderer?.setTier(tier);
        if (!renderer) paletteDirty = false;
        else if (drawn === 0 || tier.kind !== "animated") {
          if (paletteDirty || paletteFinalPending || colourBlending()) syncPalette();
        }
        // An animated world keeps a palette change pending and reads the new
        // colours in paint(), on the next animation frame. A theme switch must
        // not compute styles and submit a frame inside its update callback.
        if (launchStarted && permitted() && tier.kind === "animated") renderer?.shock(lastAnchorNdc);
        const needWaitForAnchor = input.page === "home" && !hasMeasuredAnchor && !homeAnchorDeadlineReached;
        if (needWaitForAnchor && input.material === "lattice" && !renderer) {
          // Keep hidden until renderer capabilities are known.
          setReveal("hidden");
        }
        // A page/station change mounts a whole new page. Measuring it and
        // submitting a full WebGL frame here forces that page's layout inside
        // the navigation commit and freezes the exit; let the next animation
        // frame own both. Palette-only updates (theme/accent/ambient) never
        // need a new layout at all.
        // Home owns the character/anchor layout in its own commit, so it keeps
        // its measurement; the WebGL frame is still deferred. Content pages can
        // defer both: the enter fade starts at opacity 0, so a one-frame layout
        // delay is invisible.
        const deferPageFrame = (pageChanged || stationChanged) && input.page !== "home"
          && drawn > 0 && tier.kind === "animated" && !force;
        if (deferPageFrame) {
          pendingFit = true;
          needsSubmission = true;
          gpuComplete = false;
        } else {
          if (force || visualChanged || drawn === 0) { pendingFit = false; fit(); }
          if (renderer && permitted() && tier.kind !== "css" && (drawn === 0 || tier.kind === "static" || appearanceChanged)) paint(now, 0);
          else if (!renderer || !permitted() || tier.kind === "css") {
            publish(director.step(0, now));
            syncHomeReveal();
          } else {
            // Animated tiers draw on the next animation frame. The first frame
            // after a commit must never carry a synchronous full-scene draw.
            needsSubmission = true;
            gpuComplete = false;
          }
        }
        start();
        maybeStartCalmWordmark(calm, highContrast);
        // Page, pause, tier and visibility are flow state: bindings must flip in
        // the commit itself (leaving Home clears picking, a pause releases a
        // hold) even when the page's measurement and first frame are deferred.
        // Adding/removing listeners neither reads layout nor submits a frame.
        syncPointerBindings();
      } catch { fallback(); }
    }

    const ndc = (event: PointerEvent): [number, number] => {
      // Never measure on the pointer path: hostLeft/hostTop/width/height come
      // from the last layout pass, so a move only does arithmetic.
      return [(event.clientX - hostLeft) / width * 2 - 1, 1 - (event.clientY - hostTop) / height * 2];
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
      // Picking belongs to an unpaused Home only. `permitted()` can still be true
      // while a paused commit owes its one still frame; hover must not wait for
      // that deferred frame to switch off.
      const bind = !current.current.paused && permitted() && tier?.kind === "animated" && Boolean(fine?.matches) && current.current.page === "home" && !lastFrame.settled;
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
    // One colour event: a store publish (theme, accent, forced colours, ambient)
    // invalidates the palette. The world samples the same 450 ms mix and snaps
    // its renderer to each sample; there is no second computed-style sample.
    const unsubscribeColour = subscribeColourState(() => {
      paletteDirty = true;
      update();
    });
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resized);
    resize?.observe(host);
    // A page stage mounts after the outgoing one exits. The world host itself
    // does not resize then, so observe only stage additions to re-measure the
    // header calm band; ordinary content mutations are ignored.
    const pageHost = document.querySelector<HTMLElement>(".vx-app-main");
    const stageObserver = typeof MutationObserver === "undefined" || !pageHost ? null : new MutationObserver(records => {
      const mounted = records.some(record => [...record.addedNodes].some(node =>
        node instanceof Element && (node.matches(".vx-page-stage") || Boolean(node.querySelector(".vx-page-stage")))));
      if (mounted) scheduleQuietBand();
    });
    stageObserver?.observe(pageHost ?? document.body, { childList: true, subtree: true });
    const intersection = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver(entries => {
      visible = entries.some(entry => entry.isIntersecting); update();
    });
    intersection?.observe(host);
    const queries = [reduce, contrast, forced, fine];
    queries.forEach(value => value?.addEventListener?.("change", changed));
    document.addEventListener("visibilitychange", changed);
    const onWindowFocus = () => { if (!focused) { focused = true; update(); } };
    const onWindowBlur = () => { if (focused) { focused = false; update(); } };
    window.addEventListener("focus", onWindowFocus);
    window.addEventListener("blur", onWindowBlur);
    const onGlyphRequest = (event: Event) => {
      const input = current.current;
      if (
        !permitted() || tier.kind !== "animated" || glyphBudgetPaused || input.paused || input.customBackground
        || input.page !== "home" || input.phase !== "idle" || input.scenic || getIntroStage().stage !== "off"
      ) return;
      const { family, direction } = (event as CustomEvent<WorldGlyphEventDetail | undefined>).detail ?? {};
      if (!isInstanceIconFamily(family)) return;
      const accepted = direction === undefined
        ? requestedInputs().material === "lattice" && director.triggerGlyph(family, performance.now())
        : (direction === 1 || direction === -1) && director.triggerInstanceSwitch(family, direction);
      if (accepted) {
        if (direction !== undefined) playSound("flip");
        needsSubmission = true;
        gpuComplete = false;
        start();
      }
    };
    const onGlyphInterrupt = () => {
      // A second press can arrive before the first requested frame is drawn.
      if (!director.interruptGlyph()) return;
      needsSubmission = true;
      gpuComplete = false;
      start();
    };
    const onUserKeyDown = (event: KeyboardEvent) => { if (!isModifierKey(event)) onGlyphInterrupt(); };
    document.addEventListener("pointerdown", skipIntro, { capture: true, passive: true });
    document.addEventListener("keydown", skipIntro, { capture: true });
    document.addEventListener("pointerdown", onGlyphInterrupt, { capture: true, passive: true });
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
      if (quietBandFrame !== null) { cancelAnimationFrame(quietBandFrame); quietBandFrame = null; }
      disposeCalmWordmark(true);
      endIntro(true);
      cancelStaticCrossfade();
      staticSnapshot = null;
      qualityFade = null;
      stop(); runtime.current = null;
      syncPointerBindings(); publishWorldAvailability("unknown");
      mutations.disconnect(); unsubscribeColour(); resize?.disconnect(); stageObserver?.disconnect(); intersection?.disconnect();
      queries.forEach(value => value?.removeEventListener?.("change", changed));
      document.removeEventListener("visibilitychange", changed);
      window.removeEventListener("focus", onWindowFocus);
      window.removeEventListener("blur", onWindowBlur);
      document.removeEventListener("pointerdown", skipIntro, true);
      document.removeEventListener("keydown", skipIntro, true);
      document.removeEventListener("pointerdown", onGlyphInterrupt, true);
      document.removeEventListener("keydown", onUserKeyDown, true);
      window.removeEventListener("resize", resized);
      window.removeEventListener("vx:world-anchor", anchorCommitted);
      window.removeEventListener(WORLD_INTRO_REPLAY_EVENT, replayIntro);
      window.removeEventListener(WORLD_GLYPH_EVENT, onGlyphRequest);
      window.removeEventListener(WORLD_GLYPH_INTERRUPT_EVENT, onGlyphInterrupt);
      disconnectWorldCapability();
      renderer?.dispose();
    };
  }, []);
  useEffect(() => runtime.current?.update(), [props.phase, props.fraction, props.starting, props.page, props.station, props.scene, props.material, props.weather, props.paused, props.customBackground, props.effects, props.reducedMotion, props.homeCommitted, props.scenic]);
  // Settings and the tour hide "Replay intro" while the scene is paused, since
  // replayIntro() ignores requests then.
  useEffect(() => publishWorldPaused(Boolean(props.paused)), [props.paused]);
  useEffect(() => () => publishWorldPaused(false), []);
  return <div ref={hostRef} className={["world-scene", props.className].filter(Boolean).join(" ")} aria-hidden="true"
    data-world-tier="css" data-world-scene="unavailable" data-world-material="solid" data-world-phase={props.phase} data-world-station={props.station ?? (props.page === "home" ? "home" : "content")} data-world-camera="" data-world-morph="0.00" data-world-glyph="idle" data-world-front="0" data-world-front-max="165" data-world-cry="0" data-world-thaw="0" data-world-frames="0" data-world-settled="false" data-world-ring-amp="0" data-world-time-scale="1" data-world-active="false" data-world-starting={Boolean(props.starting)} data-world-reveal="hidden" data-motion="reduced" data-paused={Boolean(props.paused)} data-world-webgl2="unknown" data-world-hardware="unknown" data-world-context-lost="false" data-world-wordmark="off" data-world-wordmark-mode="off" data-world-wordmark-phase="done" data-world-wordmark-lit="0" data-world-wordmark-visible="0" data-world-wordmark-landed="0" data-world-wordmark-cells={String(WORDMARK_CELL_COUNT)} data-world-wordmark-tone="lit"
    data-world-startup="pending" data-world-startup-renderer="pending" data-world-startup-character="pending"
    data-world-startup-dock="pending" data-world-startup-before-fall="false" data-world-startup-degraded="false"
    data-world-startup-at="" data-world-startup-warm="off" data-world-fall-at="" />;
}
