import { CircleStop, LoaderCircle, Play, ScrollText, X } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import type { Instance, Progress, RunningGame } from "../../lib/launcher";
import { Button, IconButton } from "../../components/ui/Button";
import { Collapse } from "../../components/ui/Collapse";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { StatusMark } from "../../components/ui/StatusMark";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { useAppearance } from "../../app/AppearanceProvider";
import { useJellyControl } from "./useJellyControl";
import { capsuleAccentShares } from "../../design/accent";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { instanceIssueBlocksLaunch } from "../../lib/gameFolders";
import {
  deriveConsolePhase,
  formatElapsed,
  formatLastPlayed,
  formatLaunchStatusMetric,
  readProgressSnapshot,
  resolveLaunchEdge,
  tintTransition,
  type ConsolePhase,
  type LaunchEdge,
} from "./launchConsoleHelpers";

export {
  deriveConsolePhase,
  formatElapsed,
  formatLastPlayed,
  formatLaunchStatusMetric,
  resolveLaunchEdge,
  type ConsolePhase,
  type LaunchEdge,
};

interface ContentLayer {
  id: number;
  phase: ConsolePhase;
}

interface ExitingLayer {
  id: number;
  phase: ConsolePhase;
  node: ReactNode;
}

const PROGRESS_THROTTLE_MS = 100;

function cubicCss(values: readonly [number, number, number, number]): string {
  return `cubic-bezier(${values.join(", ")})`;
}

/** The Web Animations path is only used when a real Animation implementation
 * exists; jsdom and old WebViews keep the timer path used by the tests. */
function supportsWaapi(): boolean {
  return typeof Animation !== "undefined"
    && typeof Element !== "undefined"
    && typeof Element.prototype.animate === "function";
}

/** The accent tint: §3.1's 58→74% (dark) and 80→92% (light) mixes, more of it
 * where the label is dark. The values are composition, not another colour; the
 * accent token itself still owns the hue. The light theme supplies a deeper accent (--accent-active) through the
 * local `--home-capsule-tint` so the white label keeps 4.5:1 over the dock's frost. */
function accentTint([top, bottom]: readonly [number, number]): string {
  const accent = "var(--home-capsule-tint, var(--accent))";
  return `linear-gradient(180deg, color-mix(in oklab, ${accent} ${top}%, transparent), `
    + `color-mix(in oklab, ${accent} ${bottom}%, transparent))`;
}

function legacyCapsule(): boolean {
  return typeof window !== "undefined"
    && new URLSearchParams(window.location.search).get("capsule") === "legacy";
}

export function LaunchConsole({
  instance,
  runningGame,
  onLaunch,
  onStop,
  onCancel,
  onOpenLogs,
  busy,
  preparing,
  startingAgain,
  running,
  progress,
  meta,
  picker,
  account,
  otherRunning,
  runningStatus,
  exitedCode,
}: {
  instance?: Instance;
  runningGame?: RunningGame;
  exitedCode?: string | null;
  onLaunch: () => Promise<void>;
  onStop: () => Promise<void>;
  onCancel: () => Promise<void>;
  onOpenLogs?: () => void;
  busy: string;
  preparing: boolean;
  startingAgain?: boolean;
  running: boolean;
  progress: Progress | null;
  meta?: ReactNode;
  picker?: ReactNode;
  account?: ReactNode;
  otherRunning?: ReactNode;
  /** Java and memory while the game runs; the capsule owns the elapsed time. */
  runningStatus?: ReactNode;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? i18n.language;
  const appearance = useAppearance();
  const { effects, reducedMotion, reducedTransparency, highContrast } = appearance;
  const resolvedTheme = appearance.resolvedTheme ?? "dark";
  const launchTint = useMemo(
    () => accentTint(capsuleAccentShares(appearance.accentScale, resolvedTheme)),
    [appearance.accentScale, resolvedTheme],
  );
  const { tier } = useMotionTier();
  const staticMotion = reducedMotion || reducedTransparency || highContrast || effects === "lite";
  const launchJelly = useJellyControl<HTMLDivElement>(staticMotion);
  const consolePhase = deriveConsolePhase({ preparing, running, progress });
  const blockedReason = instanceIssueBlocksLaunch(instance?.issue) ? instance!.issue! : null;
  const blockedText = blockedReason ? t(`library:instanceIssue.${blockedReason}`) : "";
  const [legacy] = useState(legacyCapsule);

  const actionsRef = useRef<HTMLDivElement>(null);
  const latticeRef = useRef<HTMLDivElement>(null);
  const frontierRef = useRef<HTMLSpanElement>(null);
  const ownsFocus = useRef(false);
  const cancelAvailableAt = useRef(Infinity);
  const [cancelReady, setCancelReady] = useState(false);
  const stopInFlight = useRef(false);
  const stopRequested = useRef(false);
  const [stopping, setStopping] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [pressed, setPressed] = useState(false);
  const [keyboardFocus, setKeyboardFocus] = useState(false);

  // Swap choreography. `previousNode` is the node rendered by the previous
  // commit, so the leaving layer keeps its old figures (C5); it is captured
  // before the new render can change them.
  const layerSeqRef = useRef(1);
  const [activeLayer, setActiveLayer] = useState<ContentLayer>({ id: 1, phase: consolePhase });
  const [activeVisibility, setActiveVisibility] = useState<"visible" | "hidden">("visible");
  const [exitingLayer, setExitingLayer] = useState<ExitingLayer | null>(null);
  const [ignitionActive, setIgnitionActive] = useState(false);
  const [statusPhase, setStatusPhase] = useState<ConsolePhase>(consolePhase);
  const [statusVisible, setStatusVisible] = useState(true);
  const [retainedFill, setRetainedFill] = useState<number | null>(null);
  const [slowStarting, setSlowStarting] = useState(false);
  const lastPhaseRef = useRef<ConsolePhase>(consolePhase);
  const previousNodeRef = useRef<ReactNode>(null);
  const previousFillRef = useRef(0);
  const lastMetricRef = useRef("");
  const lastProgressRef = useRef<Progress | null>(null);
  const surfaceEdgeRef = useRef<LaunchEdge | null>(null);
  const [, setSurfaceEpoch] = useState(0);
  const swapFrameRef = useRef<number | null>(null);
  const swapTimersRef = useRef<ReturnType<typeof setTimeout>[]>([]);
  const swapAnimationsRef = useRef<Animation[]>([]);
  const swapGenerationRef = useRef(0);
  const ignitionTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const timingTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  function clearTimers(timers: ReturnType<typeof setTimeout>[]) {
    while (timers.length > 0) clearTimeout(timers.pop()!);
  }

  function clearSwap() {
    if (swapFrameRef.current !== null) {
      cancelAnimationFrame(swapFrameRef.current);
      swapFrameRef.current = null;
    }
    clearTimers(swapTimersRef.current);
    for (const animation of swapAnimationsRef.current) {
      try { animation.cancel(); } catch { /* already cancelled */ }
    }
    swapAnimationsRef.current = [];
  }

  function clearIgnitionTimer() {
    if (ignitionTimerRef.current !== null) {
      clearTimeout(ignitionTimerRef.current);
      ignitionTimerRef.current = null;
    }
  }

  function clearTimingTimer() {
    if (timingTimerRef.current !== null) {
      clearTimeout(timingTimerRef.current);
      timingTimerRef.current = null;
    }
  }

  useEffect(() => () => {
    clearSwap();
    clearIgnitionTimer();
    clearTimingTimer();
  }, []);

  // Surface timing is derived in the same render that flips the phase, before
  // the layout effect runs, so the browser never paints one frame with the new
  // surface and the previous (short) transition (C3 correction b).
  const renderEdge = lastPhaseRef.current !== consolePhase
    ? resolveLaunchEdge(lastPhaseRef.current, consolePhase, tier, stopRequested.current)
    : surfaceEdgeRef.current;
  if (lastPhaseRef.current !== consolePhase) surfaceEdgeRef.current = renderEdge;

  useLayoutEffect(() => {
    const previous = lastPhaseRef.current;
    if (previous === consolePhase) return;
    const edge = resolveLaunchEdge(previous, consolePhase, tier, stopRequested.current);
    lastPhaseRef.current = consolePhase;
    surfaceEdgeRef.current = edge;
    clearSwap();
    clearTimingTimer();
    clearIgnitionTimer();
    setIgnitionActive(false);
    swapGenerationRef.current += 1;
    const generation = swapGenerationRef.current;
    const live = () => generation === swapGenerationRef.current;
    if (!edge) return;
    // A new launch without a measured figure must not inherit the previous
    // launch's byte count through the status line's frozen exit.
    if (previous === "idle" && (consolePhase === "preparing" || consolePhase === "starting")) {
      lastMetricRef.current = "";
      lastProgressRef.current = null;
    }

    if (tier === "none") {
      setExitingLayer(null);
      setActiveLayer({ id: ++layerSeqRef.current, phase: consolePhase });
      setActiveVisibility("visible");
      setStatusPhase(consolePhase);
      setStatusVisible(true);
      setRetainedFill(null);
      setSlowStarting(false);
      surfaceEdgeRef.current = null;
      return;
    }

    const preparingKinds: ConsolePhase[] = ["preparing", "starting"];
    if (preparingKinds.includes(previous) && preparingKinds.includes(consolePhase)) {
      // Preparing and starting are one control layer: the Cancel button is the
      // same node, so focus never jumps. Only the stage/status text cross-fades.
      // A fast launch can reach starting before idle->preparing has finished;
      // drop that stale leaving layer and make the shared layer visible now.
      setExitingLayer(null);
      setActiveVisibility("visible");
      setActiveLayer(current => current.phase === consolePhase ? current : { ...current, phase: consolePhase });
      setStatusVisible(false);
      swapTimersRef.current.push(setTimeout(() => {
        if (!live()) return;
        setStatusPhase(consolePhase);
        setStatusVisible(true);
      }, Math.max(edge.outMs, edge.statusOutMs)));
      surfaceEdgeRef.current = null;
      return;
    }

    const useIgnition = tier === "full" && effects === "full" && !reducedMotion && !reducedTransparency && !highContrast
      && previous === "idle" && (consolePhase === "preparing" || consolePhase === "starting");
    const suppressIgnition = typeof window !== "undefined"
      && typeof window.matchMedia === "function"
      && (window.matchMedia("(prefers-reduced-motion: reduce)").matches
        || window.matchMedia("(forced-colors: active)").matches);
    if (useIgnition && !suppressIgnition) {
      setIgnitionActive(true);
      ignitionTimerRef.current = setTimeout(() => {
        ignitionTimerRef.current = null;
        setIgnitionActive(false);
      }, MOTION.launch.igniteMs);
    } else {
      setIgnitionActive(false);
    }

    const previousId = activeLayer.id;
    const nextLayer: ContentLayer = { id: ++layerSeqRef.current, phase: consolePhase };
    const previousNode = previousNodeRef.current;
    const previousFill = previousFillRef.current;
    setExitingLayer({ id: previousId, phase: activeLayer.phase, node: previousNode });
    setActiveLayer(nextLayer);
    setActiveVisibility("hidden");
    setStatusVisible(false);
    setRetainedFill(preparingKinds.includes(previous) ? previousFill : null);

    const finishEnter = () => {
      if (!live()) return;
      setActiveVisibility("visible");
      setStatusPhase(consolePhase);
      setStatusVisible(true);
      setSlowStarting(false);
      if (consolePhase === "idle") setRetainedFill(null);
      // C13: the pointer stayed still while the old control was replaced. The
      // lattice halo listens to scroll for a re-hit-test; this synthetic scroll
      // refreshes its target after the enter animation has landed.
      try { document.dispatchEvent(new Event("scroll")); } catch { /* no document */ }
    };

    if (supportsWaapi()) {
      swapFrameRef.current = requestAnimationFrame((time) => {
        swapFrameRef.current = null;
        const host = actionsRef.current;
        if (!host || !live()) return;
        const oldElement = host.querySelector<HTMLElement>(`[data-layer-id="${previousId}"]`);
        const newElement = host.querySelector<HTMLElement>(`[data-layer-id="${nextLayer.id}"]`);
        const enter = newElement?.animate(
          [{ opacity: 0 }, { opacity: 1 }],
          { duration: edge.inMs, delay: edge.inAtMs, easing: cubicCss(MOTION.ease), fill: "both" },
        );
        const leave = oldElement?.animate(
          [{ opacity: 1 }, { opacity: 0 }],
          { duration: edge.outMs, easing: cubicCss(MOTION.easeExit), fill: "forwards" },
        );
        if (enter) { try { enter.startTime = time; } catch { /* read-only in some engines */ } swapAnimationsRef.current.push(enter); }
        if (leave) { try { leave.startTime = time; } catch { /* read-only in some engines */ } swapAnimationsRef.current.push(leave); }
        swapTimersRef.current.push(setTimeout(finishEnter, Math.max(edge.inAtMs, edge.outMs, edge.statusOutMs)));
        // Unmount the outgoing layer on its own animation clock, not a parallel
        // timer that a stall can outrun.
        if (leave && typeof leave.finished?.then === "function") {
          void leave.finished.then(() => {
            if (live()) setExitingLayer(current => (current?.id === previousId ? null : current));
          }).catch(() => {});
        } else {
          swapTimersRef.current.push(setTimeout(() => {
            if (live()) setExitingLayer(current => (current?.id === previousId ? null : current));
          }, edge.outMs));
        }
      });
    } else {
      swapTimersRef.current.push(setTimeout(() => {
        if (live()) setActiveVisibility("visible");
      }, edge.inAtMs));
      swapTimersRef.current.push(setTimeout(() => {
        if (live()) setExitingLayer(current => (current?.id === previousId ? null : current));
      }, edge.outMs));
      swapTimersRef.current.push(setTimeout(finishEnter, Math.max(edge.inAtMs, edge.outMs, edge.statusOutMs)));
    }

    const settleMs = Math.max(edge.surfaceMs + edge.surfaceDelayMs, edge.outMs, edge.inAtMs + edge.inMs);
    swapTimersRef.current.push(setTimeout(() => {
      if (live()) setRetainedFill(null);
    }, settleMs));
    timingTimerRef.current = setTimeout(() => {
      timingTimerRef.current = null;
      if (!live()) return;
      surfaceEdgeRef.current = null;
      setSurfaceEpoch(value => value + 1);
    }, edge.surfaceMs + edge.surfaceDelayMs + 50);
    if (consolePhase === "idle") stopRequested.current = false;
    return () => {
      // The next edge clears these itself; this keeps unmount clean.
    };
    // activeLayer is intentionally read from the commit that is leaving.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [consolePhase, tier]);

  // Starting phase: one gentle accent pulse on the compact progress field.
  useEffect(() => {
    const node = latticeRef.current;
    if (consolePhase !== "starting" || tier !== "full" || !node || !supportsWaapi()) return;
    const animation = node.animate(
      [{ opacity: 1 }, { opacity: 0.55 }, { opacity: 1 }],
      { duration: MOTION.launch.startingPulseMs, easing: cubicCss(MOTION.easeInOut), iterations: 1 },
    );
    return () => {
      try { animation.cancel(); } catch { /* ignore */ }
    };
  }, [consolePhase, tier]);

  // Progress snapshot + <= 10 Hz throttling for the compact field.
  const snapshot = readProgressSnapshot(progress);
  const rawProgress = consolePhase === "starting" ? 1 : snapshot.knownTotal && snapshot.percent !== null ? snapshot.percent : 0;
  const [throttledProgress, setThrottledProgress] = useState(rawProgress);
  const lastProgressEmitRef = useRef(0);
  useEffect(() => {
    if (!preparing) return;
    if (rawProgress <= 0 || rawProgress >= 1) {
      setThrottledProgress(rawProgress);
      lastProgressEmitRef.current = performance.now();
      return;
    }
    const now = performance.now();
    const elapsed = now - lastProgressEmitRef.current;
    if (lastProgressEmitRef.current === 0 || elapsed >= PROGRESS_THROTTLE_MS) {
      lastProgressEmitRef.current = now;
      setThrottledProgress(rawProgress);
      return;
    }
    const timer = setTimeout(() => {
      lastProgressEmitRef.current = performance.now();
      setThrottledProgress(rawProgress);
    }, PROGRESS_THROTTLE_MS - elapsed);
    return () => clearTimeout(timer);
  }, [preparing, rawProgress]);

  const fillScale = consolePhase === "starting" ? 1 : snapshot.knownTotal ? throttledProgress : 0;

  // FX6: the frontier bloom flares once on each progress step (Full tier only).
  useEffect(() => {
    const node = frontierRef.current;
    if (!preparing || consolePhase === "starting" || tier !== "full" || !node || !supportsWaapi()) return;
    const animation = node.animate(
      [{ opacity: 0.85, transform: "scale(1)" }, { opacity: 1, transform: "scale(1.4, 1.15)", offset: 0.18 }, { opacity: 0.85, transform: "scale(1)" }],
      { duration: MOTION.launch.igniteMs, easing: cubicCss(MOTION.easeInOut) },
    );
    return () => {
      try { animation.cancel(); } catch { /* ignore */ }
    };
  }, [consolePhase, preparing, throttledProgress, tier]);

  async function requestStop() {
    if (stopInFlight.current) return;
    stopInFlight.current = true;
    stopRequested.current = true;
    setStopping(true);
    try { await onStop(); }
    finally { stopInFlight.current = false; setStopping(false); }
  }

  useLayoutEffect(() => {
    setCancelReady(false);
    cancelAvailableAt.current = Infinity;
    if (!preparing) return;
    cancelAvailableAt.current = performance.now() + MOTION.delay.cancelGuardMs;
    let timer: ReturnType<typeof setTimeout>;
    const unlock = () => {
      const remaining = cancelAvailableAt.current - performance.now();
      if (remaining > 0) timer = setTimeout(unlock, Math.max(1, remaining));
      else setCancelReady(true);
    };
    timer = setTimeout(unlock, MOTION.delay.cancelGuardMs);
    return () => { clearTimeout(timer); cancelAvailableAt.current = Infinity; };
  }, [preparing]);

  // Focus handoff follows action role ("idle" -> "preparing" -> "running" -> "idle").
  const focusKey = consolePhase === "running" ? "running" : preparing ? "preparing" : "idle";
  useLayoutEffect(() => {
    if (!ownsFocus.current || !actionsRef.current) return;
    const active = document.activeElement;
    if (active && active !== document.body && !actionsRef.current.contains(active)) {
      ownsFocus.current = false; return;
    }
    const next = actionsRef.current.querySelector<HTMLButtonElement>(`[data-launch-content]:not([inert]) [data-launch-action="${focusKey}"]`);
    if (next && !next.closest("[inert]")) next.focus({ preventScroll: true });
  }, [focusKey, activeLayer.id]);

  // A 10 s start deserves an explanation, not a frozen spinner.
  useEffect(() => {
    if (consolePhase !== "starting") { setSlowStarting(false); return; }
    const timer = setTimeout(() => setSlowStarting(true), 10_000);
    return () => clearTimeout(timer);
  }, [consolePhase]);

  const activate = (event: MouseEvent<HTMLButtonElement>, blocked: boolean, action: () => Promise<void>) => {
    if (blocked || event.currentTarget.closest("[inert]")) return;
    ownsFocus.current = Boolean(actionsRef.current?.contains(document.activeElement));
    void action();
  };

  const progressText = snapshot.percent !== null
    ? new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 0 }).format(snapshot.percent)
    : "";
  const stageKey = progress?.stage ?? "queued";
  const stage = consolePhase === "starting"
    ? t("home:stages.starting")
    : i18n.exists(`home:stages.${stageKey}`)
      ? t(`home:stages.${stageKey}`)
      : t("home:preparing");

  // Screen-reader milestone announcements (one live region for the whole flow).
  const [announcement, setAnnouncement] = useState("");
  const lastAnnouncement = useRef<{ stage: string; bucket: number; language?: string } | null>(null);
  const bucket = snapshot.percent === null ? -1 : Math.floor(snapshot.percent * 4) * 25;
  useEffect(() => {
    if (!preparing) { lastAnnouncement.current = null; setAnnouncement(""); return; }
    const previous = lastAnnouncement.current;
    if (previous?.stage === stageKey && previous.language === locale && bucket <= previous.bucket) return;
    lastAnnouncement.current = { stage: stageKey, bucket, language: locale };
    setAnnouncement(bucket > 0 ? t("home:progressMilestone", {
      stage,
      percent: new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 0 }).format(bucket / 100),
    }) : stage);
  }, [preparing, stageKey, stage, bucket, t, locale]);

  // 1 Hz running timer anchored on RunningGame.startedAt or local fallback when running began.
  const runningOriginRef = useRef<number | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (!running) {
      runningOriginRef.current = null;
      return;
    }
    const parsedStart = runningGame?.startedAt ? Date.parse(runningGame.startedAt) : NaN;
    const origin = Number.isFinite(parsedStart) ? parsedStart : (runningOriginRef.current ?? Date.now());
    runningOriginRef.current = origin;
    let interval: number | undefined;
    const tick = () => setNowMs(Date.now());
    const syncVisibility = () => {
      window.clearInterval(interval);
      if (document.hidden) return;
      tick();
      interval = window.setInterval(tick, 1000);
    };
    document.addEventListener("visibilitychange", syncVisibility);
    syncVisibility();
    return () => {
      document.removeEventListener("visibilitychange", syncVisibility);
      window.clearInterval(interval);
    };
  }, [running, runningGame?.startedAt]);

  // Keep the last real figure while the console leaves preparing, and the last
  // elapsed time while it leaves running; neither resets inside a visible line.
  const preparingMetric = formatLaunchStatusMetric(progress, locale, t);
  if (preparing && preparingMetric) lastMetricRef.current = preparingMetric;
  if (progress) lastProgressRef.current = progress;

  const statusForPhase = (phase: ConsolePhase): { text: string; role: "alert" | "status" | null; wrap: boolean } => {
    if (phase === "preparing" || phase === "starting") {
      return {
        text: slowStarting ? t("home:startingSlow") : (preparingMetric || lastMetricRef.current),
        role: null,
        wrap: slowStarting,
      };
    }
    if (phase === "running") {
      // The capsule owns the live elapsed figure; the status line carries the
      // stable runtime facts (Java, memory) so it is not a 1 Hz live region.
      return { text: "", role: null, wrap: false };
    }
    if (exitedCode) {
      return { text: t("home:exited", { code: exitedCode }), role: "status", wrap: false };
    }
    if (blockedReason) return { text: blockedText, role: "alert", wrap: true };
    if (busy) return { text: t(`shell:operations.${busy}`, { defaultValue: t("common:status.loading") }), role: "status", wrap: true };
    const relative = formatLastPlayed(instance?.lastPlayed, locale, nowMs);
    return { text: relative ? t("home:lastPlayed", { time: relative }) : t("home:ready"), role: null, wrap: false };
  };
  const liveStatus = startingAgain
    ? { text: t("home:startingAgain"), role: "status", wrap: false } as const
    : statusForPhase(statusPhase);
  const runningElapsed = running
    ? formatElapsed(nowMs - (runningOriginRef.current ?? nowMs))
    : "";
  const showRunningStatus = statusPhase === "running" && running && Boolean(runningStatus);

  const renderLayer = (phase: ConsolePhase): ReactNode => {
    if (phase === "preparing" || phase === "starting") {
      const isStarting = phase === "starting";
      return (
        <div className="vx-launch-console__preparing">
          <LoaderCircle className="spin vx-launch-console__spinner" size={16} aria-hidden="true" />
          <span className="vx-launch-console__stage">{isStarting ? t("home:stages.starting") : stage}</span>
          <IconButton
            size="sm"
            variant="ghost"
            label={t("home:cancelPreparation")}
            icon={<X size={16} />}
            aria-disabled={!cancelReady}
            data-launch-action="preparing"
            onClick={(event) => activate(event, !cancelReady || performance.now() < cancelAvailableAt.current, onCancel)}
          />
          {!isStarting && snapshot.knownTotal ? (
            <strong className="vx-launch-console__progress-text" data-launch-percent>{progressText}</strong>
          ) : null}
        </div>
      );
    }
    if (phase === "running") {
      return (
        <div className="vx-launch-console__running" role="status">
          <span className="vx-launch-console__running-label">
            <StatusMark state="running" size="sm" />
            <span>{t("home:running")}</span>
            {runningElapsed ? <span className="vx-launch-console__running-elapsed" aria-hidden="true">{runningElapsed}</span> : null}
          </span>
          <span className="vx-launch-console__running-actions">
            <Button
              variant="secondary"
              tone="danger"
              size="sm"
              icon={<CircleStop size={14} />}
              aria-disabled={busy === "game.stop" || stopping}
              data-launch-action="running"
              onClick={(event) => activate(event, busy === "game.stop" || stopping, requestStop)}
            >
              {t("home:stop")}
            </Button>
            {onOpenLogs ? <IconButton size="sm" variant="ghost" label={t("home:logs")} icon={<ScrollText size={16} />}
              onClick={() => { ownsFocus.current = true; onOpenLogs(); }} /> : null}
          </span>
        </div>
      );
    }
    return (
      <Button
        variant="primary"
        size="lg"
        aria-disabled={Boolean(busy) || Boolean(blockedReason)}
        data-launch-primary
        data-launch-action="idle"
        icon={<Play size={19} fill="currentColor" />}
        onClick={(event) => activate(event, Boolean(busy) || Boolean(blockedReason), onLaunch)}
      >
        {t("common:actions.launch")}
      </Button>
    );
  };

  const isBlocked = consolePhase === "idle" && (Boolean(busy) || Boolean(blockedReason));
  const surfaceState = consolePhase === "idle" ? "idle" : consolePhase === "running" ? "running" : "track";
  // The progress field and its fill belong to the surface, so freeze them for
  // the outgoing preparing layer while its content fades (C5).
  const exitingPreparing = exitingLayer?.phase === "preparing" || exitingLayer?.phase === "starting";
  const fillVisible = preparing || exitingPreparing;
  const latticeVisible = preparing || exitingPreparing;
  const latticeStarting = consolePhase === "starting" || exitingLayer?.phase === "starting";
  const latticeProgress = preparing ? progress : lastProgressRef.current;
  const latticeSnapshot = readProgressSnapshot(latticeProgress);
  const transition = tintTransition(renderEdge);
  const latticeDeterminate = latticeStarting || latticeSnapshot.knownTotal;
  const latticePercent = latticeStarting ? 100 : Math.round((latticeSnapshot.percent ?? 0) * 100);
  const wrapStyle = {
    "--launch-progress": String(latticeStarting ? 1 : latticeSnapshot.percent ?? 0),
    "--launch-fill": String(retainedFill ?? fillScale),
  } as CSSProperties;
  const layerStyle = (visible: boolean): CSSProperties => ({ opacity: visible ? 1 : 0, transition });
  const accentStyle: CSSProperties = {
    ...layerStyle(surfaceState === "idle" && !isBlocked),
    background: launchTint,
  };
  const trackStyle = layerStyle(surfaceState === "track" && !legacy);
  const runningStyle = layerStyle(surfaceState === "running" && !legacy);
  const legacyStyle = layerStyle((surfaceState === "track" || surfaceState === "running") && legacy);
  const blockedStyle = layerStyle(isBlocked);

  const renderedActiveNode = renderLayer(activeLayer.phase);
  useLayoutEffect(() => {
    previousNodeRef.current = renderedActiveNode;
    previousFillRef.current = fillScale;
  });

  const renderedLayers = exitingLayer && exitingLayer.id !== activeLayer.id
    ? [
        { layer: exitingLayer, node: exitingLayer.node, exiting: true },
        { layer: activeLayer, node: renderedActiveNode, exiting: false },
      ].sort((a, b) => a.layer.id - b.layer.id)
    : [{ layer: activeLayer, node: renderedActiveNode, exiting: false }];

  const setPressedSafe = (next: boolean) => setPressed(next);

  const onPointerEnter = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.pointerType === "mouse" || event.pointerType === "pen") setHovered(true);
  };
  const onPointerLeave = () => {
    setHovered(false);
    setPressedSafe(false);
    launchJelly.handlers.onPointerLeave();
  };
  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    setPressedSafe(true);
    launchJelly.handlers.onPointerDown(event);
  };
  const onPointerUp = () => {
    setPressedSafe(false);
    launchJelly.handlers.onPointerUp();
  };

  return (
    <div className="vx-launch-console" data-state={consolePhase} data-surface={surfaceKind(surfaceState)}
      data-capsule-look={legacy ? "legacy" : "tinted"}>
      <span className="sr-only" role="status" aria-atomic="true" data-launch-announcement>{announcement}</span>
      {meta ? <div className="vx-launch-console__meta">{meta}</div> : null}
      {picker ? <div className="vx-launch-console__picker" data-no-world-interaction>{picker}</div> : null}
      {account ? <div className="vx-launch-console__account" data-no-world-interaction>{account}</div> : null}
      <div
        ref={actionsRef}
        className="vx-launch-console__actions"
        onFocusCapture={(event) => {
          ownsFocus.current = true;
          setKeyboardFocus(event.target instanceof Element && event.target.matches(":focus-visible"));
        }}
        onBlurCapture={(event) => {
          if (event.relatedTarget instanceof Node && !event.currentTarget.contains(event.relatedTarget)) {
            ownsFocus.current = false;
            setKeyboardFocus(false);
          }
        }}
      >
        <div
          ref={launchJelly.ref}
          className="vx-jelly-control vx-launch-console__launch-wrap"
          data-no-world-interaction
          data-blocked={isBlocked ? "true" : undefined}
          data-state={pressed ? "pressed" : hovered ? "hover" : undefined}
          data-focus={keyboardFocus ? "true" : undefined}
          onPointerEnter={onPointerEnter}
          onPointerLeave={onPointerLeave}
          onPointerMove={launchJelly.handlers.onPointerMove}
          onPointerDown={onPointerDown}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
          onBlur={launchJelly.handlers.onBlur}
          onKeyDown={launchJelly.handlers.onKeyDown}
          onKeyUp={launchJelly.handlers.onKeyUp}
        >
          <GlassSurface variant="control" className="vx-launch-console__launch" data-surface-state={surfaceState} style={wrapStyle}>
            <span className="vx-launch-console__tint vx-launch-console__tint--accent" style={accentStyle} />
            <span className="vx-launch-console__tint vx-launch-console__tint--track" style={trackStyle} />
            <span className="vx-launch-console__tint vx-launch-console__tint--running" style={runningStyle} />
            <span className="vx-launch-console__tint vx-launch-console__tint--legacy" style={legacyStyle} />
            <span className="vx-launch-console__tint vx-launch-console__tint--blocked" style={blockedStyle} />
            <div
              className="vx-launch-console__fill"
              data-visible={fillVisible ? "true" : "false"}
            />
            {latticeVisible ? (
              // The lattice inside the fill is a field of dots over the whole
              // capsule, lit to the frontier; it is the capsule's progressbar.
              <div ref={latticeRef} className="vx-launch-console__field" role="progressbar"
                data-phase={latticeStarting ? "starting" : latticeDeterminate ? "active" : "unknown"}
                aria-label={t("home:progress")}
                aria-valuemin={latticeDeterminate ? 0 : undefined}
                aria-valuemax={latticeDeterminate ? 100 : undefined}
                aria-valuenow={latticeDeterminate ? latticePercent : undefined}
                aria-valuetext={latticeDeterminate ? `${latticePercent}%` : t("home:progress")}
                data-percent={latticeDeterminate ? latticePercent : undefined} />
            ) : null}
            {latticeVisible && latticeDeterminate && !latticeStarting
              ? <span ref={frontierRef} className="vx-launch-console__edge" aria-hidden="true" /> : null}
            {ignitionActive ? <div className="vx-launch-console__ignition" aria-hidden="true"
              style={{ background: launchTint }} /> : null}
          </GlassSurface>
          {renderedLayers.map(({ layer, node, exiting }) => (
            <div
              key={layer.id}
              data-layer-id={layer.id}
              className="vx-launch-console__content"
              data-launch-content={layer.phase}
              data-visibility={exiting ? "exiting" : activeVisibility}
              inert={exiting || undefined}
              aria-hidden={exiting || undefined}
            >
              {node}
            </div>
          ))}
        </div>
      </div>
      <Collapse open={Boolean(otherRunning)}>
        {otherRunning ? <div className="vx-launch-console__other">{otherRunning}</div> : null}
      </Collapse>
      {/* A long message takes a second line; the dock grows to it instead of jumping. */}
      <SizeGlide>
        <div
          className="vx-launch-console__status-line"
          data-visibility={startingAgain || (statusVisible && (showRunningStatus || liveStatus.text)) ? "visible" : "hidden"}
          data-wrap={liveStatus.wrap ? "true" : undefined}
        >
          {showRunningStatus ? (
            <span className="vx-launch-console__status-text" data-kind="running">{runningStatus}</span>
          ) : liveStatus.role ? (
            <p className="vx-launch-console__busy vx-launch-console__status-text" role={liveStatus.role}>{liveStatus.text}</p>
          ) : (
            <span className="vx-launch-console__status-text">{liveStatus.text}</span>
          )}
          {exitedCode && onOpenLogs && consolePhase === "idle" ? (
            <button type="button" className="vx-launch-console__status-link" onClick={onOpenLogs}>
              {t("home:logs")}
            </button>
          ) : null}
        </div>
      </SizeGlide>
    </div>
  );
}

function surfaceKind(state: "idle" | "track" | "running"): "idle" | "preparing" | "running" {
  return state === "idle" ? "idle" : state === "running" ? "running" : "preparing";
}


