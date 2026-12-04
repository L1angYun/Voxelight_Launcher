import { CircleStop, FolderOpen, LoaderCircle, Play, X } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type MouseEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { Instance, Progress, RunningGame } from "../../lib/launcher";
import { Button, IconButton } from "../../components/ui/Button";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { useAppearance } from "../../app/AppearanceProvider";
import { useJellyControl } from "./useJellyControl";
import { InstancePicker } from "./InstancePicker";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { instanceIssueBlocksLaunch } from "../../lib/gameFolders";
import {
  deriveConsolePhase,
  formatElapsed,
  formatLastPlayed,
  formatLaunchStatusMetric,
  readProgressSnapshot,
  type ConsolePhase,
} from "./launchConsoleHelpers";

export {
  deriveConsolePhase,
  formatElapsed,
  formatLastPlayed,
  formatLaunchStatusMetric,
  type ConsolePhase,
};

interface ContentLayer {
  id: number;
  phase: ConsolePhase;
}

const PROGRESS_THROTTLE_MS = 100;
const DOTS_STEP_PX = 6;

function cubicCss(values: readonly [number, number, number, number]): string {
  return `cubic-bezier(${values.join(", ")})`;
}

export function LaunchConsole({
  instance,
  instances,
  runningGame,
  onSelectInstance,
  pickerOpen,
  onPickerOpenChange,
  onLaunch,
  onStop,
  onCancel,
  onOpenFolder,
  busy,
  preparing,
  running,
  progress,
}: {
  instance?: Instance;
  instances: Instance[];
  runningGame?: RunningGame;
  onSelectInstance: (id?: string) => void;
  pickerOpen: boolean;
  onPickerOpenChange: (open: boolean) => void;
  onLaunch: () => Promise<void>;
  onStop: () => Promise<void>;
  onCancel: () => Promise<void>;
  onOpenFolder: () => void;
  busy: string;
  preparing: boolean;
  running: boolean;
  progress: Progress | null;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? i18n.language;
  const { effects, reducedMotion, reducedTransparency, highContrast } = useAppearance();
  const { tier } = useMotionTier();
  const staticMotion = reducedMotion || reducedTransparency || highContrast || effects === "lite";
  const selectorJelly = useJellyControl<HTMLDivElement>(staticMotion);
  const launchJelly = useJellyControl<HTMLDivElement>(staticMotion);
  const consolePhase = deriveConsolePhase({ preparing, running, progress });
  const surfaceKind = (phase: ConsolePhase) => (phase === "idle" ? "idle" : phase === "running" ? "running" : "preparing");
  const blockedReason = instanceIssueBlocksLaunch(instance?.issue) ? instance!.issue! : null;
  const blockedText = blockedReason ? t(`library:instanceIssue.${blockedReason}`) : "";

  const actionsRef = useRef<HTMLDivElement>(null);
  const dotsRef = useRef<HTMLDivElement>(null);
  const dotsFillRef = useRef<HTMLDivElement>(null);
  const ignitionRef = useRef<HTMLDivElement>(null);
  const ownsFocus = useRef(false);
  const cancelAvailableAt = useRef(Infinity);
  const [cancelReady, setCancelReady] = useState(false);
  const stopInFlight = useRef(false);
  const [stopping, setStopping] = useState(false);

  // Swap choreography state: never keep two visible [data-launch-content] layers at once.
  const layerSeqRef = useRef(1);
  const [surfacePhase, setSurfacePhase] = useState<ConsolePhase>(consolePhase);
  const [activeLayer, setActiveLayer] = useState<ContentLayer>({ id: 1, phase: consolePhase });
  const [activeVisibility, setActiveVisibility] = useState<"visible" | "hidden">("visible");
  const [exitingLayer, setExitingLayer] = useState<ContentLayer | null>(null);
  const [ignitionActive, setIgnitionActive] = useState(false);
  const [statusPhase, setStatusPhase] = useState<ConsolePhase>(consolePhase);
  const [statusVisible, setStatusVisible] = useState(true);
  const lastPhaseRef = useRef<ConsolePhase>(consolePhase);
  const swapTimersRef = useRef<ReturnType<typeof setTimeout>[]>([]);
  const ignitionTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  function clearSwapTimers() {
    while (swapTimersRef.current.length > 0) {
      clearTimeout(swapTimersRef.current.pop()!);
    }
  }

  function clearIgnitionTimer() {
    if (ignitionTimerRef.current !== null) {
      clearTimeout(ignitionTimerRef.current);
      ignitionTimerRef.current = null;
    }
  }

  useEffect(() => () => {
    clearSwapTimers();
    clearIgnitionTimer();
  }, []);

  useLayoutEffect(() => {
    const prev = lastPhaseRef.current;
    if (prev === consolePhase) return;
    lastPhaseRef.current = consolePhase;
    clearSwapTimers();

    if (tier !== "full") {
      clearIgnitionTimer();
      setIgnitionActive(false);
      setExitingLayer(null);
      setSurfacePhase(consolePhase);
      setActiveLayer({ id: ++layerSeqRef.current, phase: consolePhase });
      setActiveVisibility("visible");
      setStatusPhase(consolePhase);
      setStatusVisible(true);
      return;
    }

    const preparingKinds: ConsolePhase[] = ["preparing", "starting"];
    if (preparingKinds.includes(prev) && preparingKinds.includes(consolePhase)) {
      // Preparing and starting are one state for the controls: the same layer and the same
      // cancel button stay, so focus and the progress dots never jump.
      setActiveLayer((layer) => ({ ...layer, phase: consolePhase }));
      setSurfacePhase(consolePhase);
      setStatusPhase(consolePhase);
      return;
    }

    const useIgnition = prev === "idle" && (consolePhase === "preparing" || consolePhase === "starting");
    const suppressIgnition = typeof window !== "undefined"
      && typeof window.matchMedia === "function"
      && (window.matchMedia("(prefers-reduced-motion: reduce)").matches
        || window.matchMedia("(forced-colors: active)").matches);
    clearIgnitionTimer();
    if (useIgnition && !suppressIgnition) {
      setIgnitionActive(true);
      ignitionTimerRef.current = setTimeout(() => {
        ignitionTimerRef.current = null;
        setIgnitionActive(false);
      }, MOTION.launch.igniteMs);
    } else {
      setIgnitionActive(false);
    }

    const prevLayer = activeLayer;

    // t0: the old content starts its 80 ms exit, the new content mounts hidden, and the surface
    // colour starts its morph now, so the fill and the label change together.
    setExitingLayer(prevLayer);
    setActiveLayer({ id: ++layerSeqRef.current, phase: consolePhase });
    setActiveVisibility("hidden");
    setStatusVisible(false);
    setSurfacePhase(consolePhase);

    // t0 + inAtMs: the new content and status line fade in while the old content finishes fading.
    swapTimersRef.current.push(
      setTimeout(() => {
        setActiveVisibility("visible");
        setStatusPhase(consolePhase);
        setStatusVisible(true);
      }, MOTION.launch.inAtMs),
    );

    // t0 + outMs: the old content has faded out; unmount it.
    swapTimersRef.current.push(
      setTimeout(() => {
        setExitingLayer((current) => (current?.id === prevLayer.id ? null : current));
      }, MOTION.launch.outMs),
    );
  }, [consolePhase, tier]);

  // FX6: 260ms lattice ignition frontier beneath the label (Full tier only).
  useEffect(() => {
    const node = ignitionRef.current;
    if (!ignitionActive || tier !== "full" || !node || typeof node.animate !== "function") return;
    const anim = node.animate(
      [
        { transform: "translateX(-100%)", opacity: 1 },
        { transform: "translateX(0%)", opacity: 1, offset: 0.65 },
        { transform: "translateX(100%)", opacity: 0 },
      ],
      { duration: MOTION.launch.igniteMs, easing: cubicCss(MOTION.ease), fill: "forwards" },
    );
    return () => {
      try { anim.cancel(); } catch { /* ignore */ }
    };
  }, [ignitionActive, tier]);

  // Starting phase: one gentle accent pulse on the filled dots (Full tier only).
  useEffect(() => {
    const node = dotsFillRef.current;
    if (consolePhase !== "starting" || tier !== "full" || !node || typeof node.animate !== "function") return;
    const anim = node.animate(
      [{ opacity: 1 }, { opacity: 0.55 }, { opacity: 1 }],
      { duration: MOTION.launch.startingPulseMs, easing: cubicCss(MOTION.easeInOut), iterations: 1 },
    );
    return () => {
      try { anim.cancel(); } catch { /* ignore */ }
    };
  }, [consolePhase, tier]);

  // Progress snapshot + <= 10 Hz throttling for `--launch-progress` and whole-dot columns.
  const snapshot = readProgressSnapshot(progress);
  const rawProgress = consolePhase === "starting" ? 1 : snapshot.knownTotal && snapshot.percent !== null ? snapshot.percent : 0;
  const [throttledProgress, setThrottledProgress] = useState(rawProgress);
  const lastProgressEmitRef = useRef(0);
  useEffect(() => {
    if (!preparing) {
      setThrottledProgress(0);
      lastProgressEmitRef.current = 0;
      return;
    }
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

  const [stripWidth, setStripWidth] = useState(204);
  useEffect(() => {
    const node = dotsRef.current;
    if (!node) return;
    const measure = () => {
      const next = node.getBoundingClientRect().width;
      if (next > 0) setStripWidth(next);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const dotColumns = Math.max(1, Math.floor(stripWidth / DOTS_STEP_PX));
  const filledColumns = consolePhase === "starting"
    ? dotColumns
    : snapshot.knownTotal
      ? Math.floor(throttledProgress * dotColumns)
      : 0;
  const dotFillRatio = filledColumns / dotColumns;
  const fillScale = consolePhase === "starting" ? 1 : snapshot.knownTotal ? throttledProgress : 0;

  async function requestStop() {
    if (stopInFlight.current) return;
    stopInFlight.current = true;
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

  const activate = (event: MouseEvent<HTMLButtonElement>, blocked: boolean, action: () => Promise<void>) => {
    if (blocked || event.currentTarget.closest("[inert]")) return;
    ownsFocus.current = Boolean(actionsRef.current?.contains(document.activeElement));
    void action();
  };

  const number = new Intl.NumberFormat(locale);
  const progressText = snapshot.percent !== null
    ? new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 0 }).format(snapshot.percent)
    : "";
  const stageKey = progress?.stage ?? "queued";
  const stage = consolePhase === "starting"
    ? t("home:stages.starting")
    : i18n.exists(`home:stages.${stageKey}`)
      ? t(`home:stages.${stageKey}`)
      : t("home:preparing");

  // Screen-reader milestone announcements (preserved unchanged).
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

  // Keep status line updated smoothly when metric or running clock ticks.
  const preparingMetric = formatLaunchStatusMetric(progress, locale, t);
  // The last real figure stays while the game starts, and the last elapsed time stays while
  // the console leaves the running state, so neither resets to zero during a swap.
  const lastMetricRef = useRef("");
  if (!preparing) lastMetricRef.current = "";
  else if (preparingMetric) lastMetricRef.current = preparingMetric;
  const lastRunningTextRef = useRef("");
  const statusForPhase = (phase: ConsolePhase): { text: string; role: "alert" | "status" | null; wrap: boolean } => {
    if (phase === "preparing" || phase === "starting") {
      return { text: preparingMetric || lastMetricRef.current, role: null, wrap: false };
    }
    if (phase === "running") {
      if (!running) return { text: lastRunningTextRef.current, role: null, wrap: false };
      const origin = runningOriginRef.current ?? nowMs;
      const text = t("home:runningFor", { elapsed: formatElapsed(nowMs - origin) });
      lastRunningTextRef.current = text;
      return { text, role: null, wrap: false };
    }
    if (blockedReason) return { text: blockedText, role: "alert", wrap: true };
    if (busy) return { text: t(`shell:operations.${busy}`, { defaultValue: t("common:status.loading") }), role: "status", wrap: true };
    const relative = formatLastPlayed(instance?.lastPlayed, locale, nowMs);
    return { text: relative ? t("home:lastPlayed", { time: relative }) : "", role: null, wrap: false };
  };
  const liveStatus = statusForPhase(statusPhase);
  const ariaValueText = statusForPhase(consolePhase).text;

  const renderLayer = (phase: ConsolePhase): ReactNode => {
    if (phase === "preparing" || phase === "starting") {
      const isStarting = phase === "starting";
      return (
        <div className="vx-launch-console__preparing">
          <LoaderCircle className="spin vx-launch-console__spinner" size={16} aria-hidden="true" />
          <span className="vx-launch-console__stage">{isStarting ? t("home:stages.starting") : stage}</span>
          {!isStarting && snapshot.knownTotal ? (
            <strong className="vx-launch-console__progress-text" data-matrix="true">{progressText}</strong>
          ) : null}
          <IconButton
            size="sm"
            variant="ghost"
            label={t("home:cancelPreparation")}
            icon={<X size={16} />}
            aria-disabled={!cancelReady}
            data-launch-action="preparing"
            onClick={(event) => activate(event, !cancelReady || performance.now() < cancelAvailableAt.current, onCancel)}
          />
        </div>
      );
    }
    if (phase === "running") {
      return (
        <div className="vx-launch-console__running" role="status">
          <span className="vx-launch-console__running-label">
            <span className="vx-launch-console__status-dot" aria-hidden="true" />
            <span>{t("home:running")}</span>
          </span>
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

  const renderedLayers = exitingLayer && exitingLayer.id !== activeLayer.id
    ? [
        { layer: exitingLayer, exiting: true },
        { layer: activeLayer, exiting: false },
      ].sort((a, b) => a.layer.id - b.layer.id)
    : [{ layer: activeLayer, exiting: false }];

  const wrapStyle = {
    "--launch-progress": String(consolePhase === "starting" ? 1 : snapshot.knownTotal ? throttledProgress : 0),
    "--launch-dot-fill": String(dotFillRatio),
  } as CSSProperties;

  const surfaceState = consolePhase === "idle" ? "idle" : consolePhase === "running" ? "running" : "track";

  return (
    <div className="vx-launch-console" data-state={consolePhase} data-surface={surfaceKind(surfacePhase)} data-picker-open={pickerOpen}>
      <span className="sr-only" role="status" aria-atomic="true" data-launch-announcement>{announcement}</span>
      {preparing ? (
        <div
          className="sr-only"
          role="progressbar"
          aria-label={t("home:progress")}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={snapshot.percent === null ? undefined : Math.round(snapshot.percent * 100)}
          aria-valuetext={ariaValueText}
        />
      ) : null}
      <div className="vx-launch-console__context">
        <div className="vx-launch-console__instance">
          <div ref={selectorJelly.ref} className="vx-jelly-control vx-launch-console__selector-wrap" {...selectorJelly.handlers}>
            <GlassSurface variant="control" className="vx-launch-console__selector">
              <InstancePicker instance={instance} instances={instances}
                onSelectInstance={onSelectInstance} onOpenChange={onPickerOpenChange} />
            </GlassSurface>
          </div>
          <GlassSurface variant="control" className="vx-launch-console__folder">
            <IconButton size="md" label={t("home:openFolder")} icon={<FolderOpen size={16} />} onClick={onOpenFolder} />
          </GlassSurface>
        </div>
      </div>
      <div
        ref={actionsRef}
        className="vx-launch-console__actions"
        onFocusCapture={() => { ownsFocus.current = true; }}
        onBlurCapture={(event) => {
          if (event.relatedTarget instanceof Node && !event.currentTarget.contains(event.relatedTarget)) ownsFocus.current = false;
        }}
      >
        <div
          ref={launchJelly.ref}
          className="vx-jelly-control vx-launch-console__launch-wrap"
          data-no-world-interaction
          data-blocked={consolePhase === "idle" && (Boolean(busy) || Boolean(blockedReason)) ? "true" : undefined}
          {...launchJelly.handlers}
        >
          <div className="vx-launch-console__launch" data-surface-state={surfaceState} style={wrapStyle} aria-hidden="true">
            <div
              className="vx-launch-console__fill"
              data-visible={preparing && (consolePhase === "starting" || snapshot.knownTotal) ? "true" : "false"}
              style={{ transform: `scaleX(${fillScale})` }}
            />
            <div ref={dotsRef} className="vx-launch-console__dots" data-visible={preparing ? "true" : "false"}>
              <div className="vx-launch-console__dots-track" />
              <div ref={dotsFillRef} className="vx-launch-console__dots-fill" />
            </div>
            {ignitionActive ? <div ref={ignitionRef} className="vx-launch-console__ignition" aria-hidden="true" /> : null}
          </div>
          {renderedLayers.map(({ layer, exiting }) => (
            <div
              key={layer.id}
              className="vx-launch-console__content"
              data-launch-content={layer.phase}
              data-visibility={exiting ? "exiting" : activeVisibility}
              inert={exiting || undefined}
              aria-hidden={exiting || undefined}
            >
              {renderLayer(layer.phase)}
            </div>
          ))}
        </div>
      </div>
      <div
        className="vx-launch-console__status-line"
        data-visibility={statusVisible && liveStatus.text ? "visible" : "hidden"}
        data-wrap={liveStatus.wrap ? "true" : undefined}
      >
        {liveStatus.role ? (
          <p className="vx-launch-console__busy vx-launch-console__status-text" role={liveStatus.role}>{liveStatus.text}</p>
        ) : (
          <span className="vx-launch-console__status-text">{liveStatus.text}</span>
        )}
      </div>
    </div>
  );
}
