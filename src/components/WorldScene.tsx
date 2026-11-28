// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useRef } from "react";
import type { EffectsLevel } from "../lib/launcher";
import { createWorldDirector, type WorldFrame } from "./world/worldDirector";
import { createWorldRenderer, type RGB, type WorldPalette, type WorldRenderer } from "./world/renderer";
import { createFrameBudget, nextTier, selectTier, type Tier } from "./world/qualityTier";
import type { WorldMaterial, WorldPage, WorldPhase, WorldSceneId } from "./world/types";
import { isBlankPress } from "./world/pointerTarget";
import { publishWorldAvailability, publishWorldPaused } from "./world/worldAvailability";
import { WORLD_INTRO_REPLAY_EVENT } from "./world/worldReplay";
import "./WorldScene.css";

// Claimed by the first scheduled draw, so StrictMode's disposable setup cannot
// consume the entrance. A real remount in this application process never replays it.
let introConsumed = false;

export interface WorldSceneProps {
  phase: WorldPhase; fraction: number | null; page: WorldPage; scene: WorldSceneId; material: WorldMaterial;
  className?: string; paused?: boolean; effects?: EffectsLevel; reducedMotion?: boolean;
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
function palette(): WorldPalette {
  const root = document.documentElement, style = getComputedStyle(root);
  const light = root.dataset.theme === "light";
  const base = rgb(style.getPropertyValue("--world-ink"), light ? [.953, .945, .922] : [.027, .031, .043]);
  return { light, ink: light ? base : [7 / 255, 8 / 255, 11 / 255], point: light ? rgb(style.getPropertyValue("--text-primary"), [.14, .145, .13]) : [236 / 255, 231 / 255, 218 / 255],
    accent: rgb(style.getPropertyValue("--accent"), [0, 120 / 255, 212 / 255]), haze: light ? base : [.25, .27, .32] };
}

export function WorldScene(props: WorldSceneProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const current = useRef(props); current.current = props;
  const runtime = useRef<{ update(force?: boolean): void } | null>(null);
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
    let previousPhase = current.current.phase;
    let previousPage = current.current.page;
    let previousScene = current.current.scene;
    let previousMaterial = current.current.material;
    let renderer: WorldRenderer | null = null;
    let unsupported = false;
    let submittedScene: WorldSceneId | "transition" | "unavailable" = "unavailable";
    let pointerBound = false;
    let introPending = false, introTimer: ReturnType<typeof setTimeout> | null = null;
    let introDeadline: number | null = null;
    let introWordSubmitted = false, introWordHoldUntil: number | null = null;
    let held: { id: number; start: number; x: number; y: number; moved: number } | null = null;
    let budget = createFrameBudget(16.7);
    const userInputs = () => ({ phase: current.current.phase, fraction: current.current.fraction, page: current.current.page, scene: current.current.scene, material: current.current.material });
    const requestedInputs = () => ({ ...userInputs(), material: !renderer?.capabilities.floatTargets || tier?.forceSolid ? "solid" as WorldMaterial : current.current.material });
    const director = createWorldDirector(userInputs());
    let lastFrame = director.step(0, performance.now());
    const permitted = () => !disposed && !lost && !current.current.paused && !document.hidden && visible;
    const replayEligible = () => Boolean(renderer) && !lost && tier?.kind === "animated" &&
      current.current.phase === "idle" && requestedInputs().material === "lattice";
    const introEligible = () => replayEligible() && current.current.page === "home";
    function endIntro() {
      introPending = false; director.endIntro();
      introWordSubmitted = false; introWordHoldUntil = null;
      if (introTimer !== null) clearTimeout(introTimer);
      introTimer = null; introDeadline = null; html.dataset.worldIntro = "off";
    }
    function scheduleIntroDeadline(now: number) {
      if (introTimer !== null) clearTimeout(introTimer);
      introDeadline = now + 2500;
      introTimer = setTimeout(() => {
        introConsumed = true; endIntro();
        publish(director.step(0, performance.now()));
        // Retire glyph weights in the actual GPU field, even if its delta is zero.
        paint(performance.now(), 0); start();
      }, 2500);
    }
    function queueIntro() {
      introWordSubmitted = false; introWordHoldUntil = null;
      introPending = true;
      scheduleIntroDeadline(performance.now());
    }
    function replayIntro() {
      if (!replayEligible() || !permitted()) return;
      const now = performance.now();
      introConsumed = true;
      introPending = false;
      introWordSubmitted = false;
      introWordHoldUntil = null;
      // Sync wall clock before starting the replay so idle elapsed time never jumps scalars.
      director.step(0, now);
      director.replayIntro();
      scheduleIntroDeadline(now);
      paint(now, 0);
      start();
    }
    function skipIntro(event?: Event) {
      if (!introPending && !lastFrame.introActive) return;
      if (event?.target instanceof Element && event.target.closest("[data-world-intro-replay]")) return;
      introConsumed = true; endIntro();
      publish(director.step(0, performance.now())); start();
    }
    function stop() {
      if (animation !== null) cancelAnimationFrame(animation);
      animation = null; lastDraw = null; lastGpuAt = null; lastSubmissionAt = null; skippedSubmissions = 0; budgetSource = null;
      lastRafAt = null; rafIntervals.length = 0;
      finishPress();
    }
    function publish(frame: WorldFrame) {
      html.dataset.worldIntro = introPending || frame.introActive ? "on" : "off";
      host!.dataset.worldFrames = String(drawn);
      host!.dataset.worldSettled = String(frame.settled && gpuComplete && !needsSubmission && !lost);
      host!.dataset.worldMaterial = renderer?.material ?? "solid";
      host!.dataset.worldScene = submittedScene;
      host!.dataset.worldPhase = current.current.phase;
      host!.dataset.worldFront = String(Math.round(frame.front));
      host!.dataset.worldFlash = String(frame.flash);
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
    function unloadRenderer() {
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
      submittedScene = "unavailable";
      // Replace the released canvas with a clean one so switching back to Full
      // can acquire a fresh WebGL2 context after WEBGL_lose_context.
      const fresh = makeCanvas();
      activeCanvas.replaceWith(fresh);
      activeCanvas = fresh;
    }
    function ensureRenderer() {
      if (renderer || unsupported || disposed) return;
      try {
        renderer = createWorldRenderer(activeCanvas, { onLost: fallback, onRestored: () => { if (!disposed) { lost = false; update(true); } } });
      } catch { renderer = null; }
      if (!renderer) unsupported = true;
      else lastPalette = "";
    }
    function fallback() { lost = true; gpuComplete = false; introConsumed = true; submittedScene = "unavailable"; endIntro(); stop(); host!.dataset.worldTier = "css"; host!.dataset.worldScene = submittedScene; host!.dataset.worldSettled = "false"; host!.dataset.paused = "true"; publishWorldAvailability("css"); syncPointerBindings(); }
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
    }
    function paint(now: number, dt: number, scheduled = false) {
      if (!renderer || !permitted()) return;
      // A queued rAF timestamp can predate the callback's actual execution.
      const drawAt = performance.now();
      if (introDeadline !== null && drawAt >= introDeadline) { introConsumed = true; endIntro(); }
      if (scheduled && introPending) {
        introConsumed = true;
        if (introDeadline !== null && now >= introDeadline) endIntro();
        else { introPending = false; director.step(0, now); director.beginIntro(); }
      }
      const frame = tier.kind === "static" ? director.snap() : director.step(dt, now);
      if (!frame.introActive && !introPending && introTimer !== null) endIntro();
      // Sparse draws can cross the entire readable gather interval. Submit its
      // keyframe once without rewinding the director or extending the entrance.
      const supplement = frame.introActive && replayEligible() && introDeadline !== null && drawAt < introDeadline &&
        ((!introWordSubmitted && frame.morph.fromWord) || (introWordHoldUntil !== null && drawAt < introWordHoldUntil));
      const drawFrame = supplement ? { ...frame, introTime: 1, morph: { ...frame.morph, toWord: true, fromWord: false } } : frame;
      try {
        const floatSupport = renderer.capabilities.floatTargets;
        const result = renderer.draw(drawFrame, dt);
        // Logical time follows every attempt; skipped GPU submissions must not
        // repeatedly accumulate the same elapsed interval.
        lastDraw = now;
        if (lost) return;
        needsSubmission = !result.submitted;
        gpuComplete = false;
        const submissionGap = result.submitted && lastSubmissionAt !== null ? Math.max(0, drawAt - lastSubmissionAt) : 0;
        if (result.submitted) {
          drawn++; lastSubmissionAt = drawAt;
          submittedScene = drawFrame.profile === 0 ? "horizon" : drawFrame.profile === 1 ? "massif" : "transition";
          host!.dataset.worldSubmissionGapMs = submissionGap.toFixed(3);
          host!.dataset.worldSkippedFrames = String(skippedSubmissions);
          skippedSubmissions = 0;
        } else { skippedSubmissions++; host!.dataset.worldSkippedFrames = String(skippedSubmissions); }
        if (floatSupport !== renderer.capabilities.floatTargets) { update(true); return; }
        if (drawFrame.introActive && drawFrame.morph.toWord && drawFrame.introTime >= .8 && drawFrame.introTime < 1.4 && result?.pointsSubmitted) {
          if (supplement && !introWordSubmitted && introDeadline !== null)
            introWordHoldUntil = Math.min(introDeadline, performance.now() + 120);
          introWordSubmitted = true;
        }
        if (result) {
          host!.dataset.worldCpuMs = result.cpuMs.toFixed(3);
          host!.dataset.worldGpuMs = result.gpuMs === null ? "unavailable" : result.gpuMs.toFixed(3);
          if (result.gpuMs !== null && Number.isFinite(result.gpuMs)) {
            if (lastGpuAt !== null) sample("gpu", Math.max(result.cpuMs, result.gpuMs), drawAt - lastGpuAt);
            lastGpuAt = drawAt;
          }
        }
        // A fast callback can merely poll a busy fence. Without fresh GPU
        // timing, measure actual accepted frames rather than those empty polls.
        if (scheduled && result.submitted && (lastGpuAt === null || drawAt - lastGpuAt > 500))
          sample("submission", Math.max(result.cpuMs, submissionGap), submissionGap);
        // Static policy submits once with no observation loop, so its GPU
        // settled state is unobservable. Animated completion is checked later.
        publish(frame);
      } catch { fallback(); }
    }
    function tick(now: number) {
      animation = null;
      if (!permitted() || tier.kind !== "animated") { publish(lastFrame); return; }
      // Observe every available callback, including busy-fence polls. Measuring
      // only successful submissions would mistake GPU stalls for display cadence.
      if (lastRafAt !== null && now > lastRafAt) {
        rafIntervals.push(now - lastRafAt);
        if (rafIntervals.length > 30) rafIntervals.shift();
      }
      lastRafAt = now;
      if (lastFrame.settled && !needsSubmission) {
        if (!gpuComplete) gpuComplete = renderer!.pollFrameComplete();
        if (lost) return;
        publish(lastFrame); start(); return;
      }
      paint(now, lastDraw === null ? 0 : Math.max(0, Math.min(.05, (now - lastDraw) / 1000)), true);
      start();
    }
    function start() {
      if (renderer && permitted() && tier.kind === "animated" && (!lastFrame.settled || needsSubmission || !gpuComplete) && animation === null)
        animation = requestAnimationFrame(tick);
    }
    function measureLayout() {
      const rect = host!.getBoundingClientRect();
      const nextWidth = Math.max(1, rect.width || window.innerWidth), nextHeight = Math.max(1, rect.height || window.innerHeight);
      const anchor = document.querySelector("[data-world-anchor]");
      const bounds = anchor?.getBoundingClientRect();
      const ndc: [number, number] = bounds && bounds.width > 0 && bounds.height > 0
        ? [(bounds.left + bounds.width / 2 - rect.left) / nextWidth * 2 - 1, 1 - (bounds.bottom - rect.top) / nextHeight * 2] : lastAnchorNdc;
      if (bounds && bounds.width > 0 && bounds.height > 0) lastAnchorNdc = ndc;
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
    }
    function update(force = false) {
      if (disposed) return;
      const input = current.current;
      const effects = input.effects ?? "full";
      const reducedMotion = Boolean(input.reducedMotion || reduce?.matches || html.dataset.reducedMotion === "true");
      const highContrast = Boolean(contrast?.matches || forced?.matches || html.dataset.highContrast === "true");
      const nextPalette = palette(), paletteKey = JSON.stringify(nextPalette);
      const key = JSON.stringify([input.phase, input.fraction, input.page, input.scene, input.material, input.paused, effects, reducedMotion, highContrast, document.hidden, visible, lost, Boolean(fine?.matches)]);
      if (!force && key === lastKey && paletteKey === lastPalette) return;
      const launchStarted = previousPhase === "idle" && input.phase === "preparing";
      const appearanceChanged = previousScene !== input.scene || previousMaterial !== input.material;
      const pageChanged = previousPage !== input.page;
      previousPhase = input.phase;
      previousPage = input.page;
      previousScene = input.scene;
      previousMaterial = input.material;
      const previousTierKind = tier.kind;
      const now = performance.now();
      lastKey = key; stop(); needsSubmission = true; gpuComplete = false;
      if (!permitted()) introWordHoldUntil = null;
      if (effects === "lite") {
        // Lite mode unloads the 3D WebGL renderer completely to save GPU/system memory.
        unloadRenderer();
        tier = selectTier({ webgl2: false, floatTargets: false, effects: "lite", reducedMotion, highContrast });
        director.setInputs(requestedInputs());
        director.snap();
        introConsumed = true; endIntro();
        lastPalette = paletteKey;
        fit();
        publish(director.step(0, now));
        return;
      }
      ensureRenderer();
      tier = selectTier({ webgl2: Boolean(renderer) && !lost, floatTargets: Boolean(renderer?.capabilities.floatTargets), effects, reducedMotion, highContrast });
      for (let index = 0; index < downgrades; index++) tier = nextTier(tier) ?? tier;
      budget = createFrameBudget(16.7);
      if (drawn > 0 && previousTierKind === "animated" && tier.kind === "animated") {
        // Sync wall clock under the previous inputs so elapsed idle time cannot
        // jump scalar parameters ahead of the camera on an option change.
        director.step(0, now);
      }
      director.setInputs(requestedInputs());
      if (drawn === 0) director.snap();
      if (appearanceChanged || pageChanged || !replayEligible()) { introConsumed = true; endIntro(); }
      else if (!introEligible()) {
        introConsumed = true;
        if (introPending) endIntro();
      } else if (!introConsumed && !introPending) queueIntro();
      try {
        renderer?.setTier(tier);
        if (paletteKey !== lastPalette) { renderer?.setPalette(nextPalette); lastPalette = paletteKey; }
        fit();
        if (launchStarted && permitted() && tier.kind === "animated") renderer?.shock(lastAnchorNdc);
        if (renderer && permitted() && tier.kind !== "css") paint(now, 0);
        else publish(director.step(0, now));
        start();
      } catch { fallback(); }
    }
    const ndc = (event: PointerEvent): [number, number] => {
      const rect = host.getBoundingClientRect();
      return [(event.clientX - rect.left) / width * 2 - 1, 1 - (event.clientY - rect.top) / height * 2];
    };
    const move = (event: PointerEvent) => {
      if (!permitted() || tier.kind !== "animated" || !fine?.matches || current.current.page !== "home" || event.pointerType === "touch" || lastFrame.settled) return;
      renderer?.setPointer(ndc(event));
      if (held && held.id === event.pointerId) held.moved = Math.max(held.moved, Math.hypot(event.clientX - held.x, event.clientY - held.y));
      director.noteInteraction(performance.now()); start();
    };
    const down = (event: PointerEvent) => {
      if (!permitted() || tier.kind !== "animated" || !fine?.matches || event.pointerType === "touch" || event.button !== 0 || current.current.page !== "home" || lastFrame.settled || !isBlankPress(event.target) || held) return;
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
    function syncPointerBindings() {
      const bind = permitted() && tier?.kind === "animated" && Boolean(fine?.matches) && current.current.page === "home" && !lastFrame.settled;
      if (bind === pointerBound) return;
      pointerBound = bind;
      const handlers: Array<[string, EventListener]> = [["pointermove", move as EventListener], ["pointerdown", down as EventListener], ["pointerup", up as EventListener], ["pointercancel", cancel as EventListener], ["pointerleave", leave], ["blur", leave]];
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
    const mutations = new MutationObserver(records => { if (records.some(record => record.target === html)) update(); });
    mutations.observe(html, { attributes: true, attributeFilter: ["data-theme", "data-effects", "data-high-contrast", "data-reduced-motion", "style", "class"] });
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resized);
    resize?.observe(host);
    const intersection = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver(entries => {
      visible = entries.some(entry => entry.isIntersecting); update();
    });
    intersection?.observe(host);
    const queries = [reduce, contrast, forced, fine];
    queries.forEach(value => value?.addEventListener?.("change", changed));
    document.addEventListener("visibilitychange", changed);
    document.addEventListener("pointerdown", skipIntro, { capture: true, passive: true });
    window.addEventListener("resize", resized);
    window.addEventListener("vx:world-anchor", anchorCommitted);
    window.addEventListener(WORLD_INTRO_REPLAY_EVENT, replayIntro);
    runtime.current = { update }; update();
    return () => {
      disposed = true; endIntro(); stop(); runtime.current = null;
      syncPointerBindings(); publishWorldAvailability("unknown");
      mutations.disconnect(); resize?.disconnect(); intersection?.disconnect();
      queries.forEach(value => value?.removeEventListener?.("change", changed));
      document.removeEventListener("visibilitychange", changed); document.removeEventListener("pointerdown", skipIntro, true); window.removeEventListener("resize", resized);
      window.removeEventListener("vx:world-anchor", anchorCommitted);
      window.removeEventListener(WORLD_INTRO_REPLAY_EVENT, replayIntro);
      renderer?.dispose();
    };
  }, []);
  useEffect(() => runtime.current?.update(), [props.phase, props.fraction, props.page, props.scene, props.material, props.paused, props.effects, props.reducedMotion]);
  // Settings and the tour hide "Replay intro" while the scene is paused, since
  // replayIntro() ignores requests then.
  useEffect(() => publishWorldPaused(Boolean(props.paused)), [props.paused]);
  useEffect(() => () => publishWorldPaused(false), []);
  return <div ref={hostRef} className={["world-scene", props.className].filter(Boolean).join(" ")} aria-hidden="true"
    data-world-tier="css" data-world-scene="unavailable" data-world-material="solid" data-world-phase={props.phase} data-world-front="0" data-world-frames="0" data-world-settled="false" data-motion="reduced" data-paused={Boolean(props.paused)} />;
}
