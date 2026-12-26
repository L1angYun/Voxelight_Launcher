import { startTransition, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useTranslation } from "react-i18next";
import { useNotificationClick, useNotifications } from "./notifications";
import { AppProviders } from "./AppProviders";
import { FloatingNav, type NavigationPage } from "./FloatingNav";
import { HomePage } from "../features/home/HomePage";
import { LibraryPage } from "../features/library/LibraryPage";
import { DiscoverPage } from "../features/discover/DiscoverPage";
import { DownloadsPage } from "../features/downloads/DownloadsPage";
import { useDownloadTasks } from "../features/downloads/useDownloadTasks";
import { useRetriedTaskRefresh } from "../features/downloads/useRetriedTaskRefresh";
import { AccountsPage } from "../features/accounts/AccountsPage";
import { MultiplayerPage } from "../features/multiplayer/MultiplayerPage";
import { SettingsPage } from "../features/settings/SettingsPage";
import { NightAurora } from "./NightAurora";
import { WorldScene } from "../components/WorldScene";
import { useIntroStage, predictColdIntroEligible } from "../components/world/introStage";
import { AppBackground } from "./HomeBackground";
import { AmbientLayer, AmbientOverlay } from "../visual/ambient/AmbientLayer";
import { resolveAmbientPalette } from "../design/ambient";
import { instanceLoaderHueSeed, modulateAmbientPalette } from "../design/daylightAmbient";
import { useDaylightAmbient } from "../design/useDaylightAmbient";
import { useFollowLocalWeather, useLocalWeather, windStrength } from "../lib/localWeather";
import { deriveWorldState } from "../components/world/deriveWorldState";
import { useLauncher } from "./controller/LauncherProvider";
import { useAppearance } from "./AppearanceProvider";
import { OVERLAY_MATERIAL } from "./overlayMaterial";
import { prewarmFrostedBackdrop } from "../visual/glass/prewarmBackdrop";
import { useWindowQuiet } from "./useWindowQuiet";
import { revealLauncherWindow } from "../lib/window";
import { ToastProvider, useToast } from "../components/ui/ToastProvider";
import { ConfirmProvider } from "../components/ui/ConfirmDialog";
import { LauncherUpdateProvider, UpdateNoticeBridge } from "../features/updates/LauncherUpdates";
import { LoadingStatus } from "../components/ui/LoadingStatus";
import { Button } from "../components/ui/Button";
import { ErrorBanner } from "../components/ui/ErrorSurface";
import { WindowRim } from "../components/ui/WindowRim";
import { StorageRecoveryNotice } from "./StorageRecoveryNotice";
import { Collapse } from "../components/ui/Collapse";
import { PageErrorBoundary } from "./PageErrorBoundary";
import { MOTION, pageVariants } from "../design/motion";
import { useMotionTier } from "../design/useMotionTier";
import { useUiFontsReady } from "../design/uiFonts";
import { navigationRegistry } from "./registry";
import { useShortcuts } from "./useShortcuts";
import { ShortcutHelp } from "./ShortcutHelp";
import { useModalPresence } from "./modalPresence";
import { CommandPalette } from "../components/ui/CommandPalette";
import { paletteItems } from "./paletteItems";
import { createLayerHistory, isLayerPage, PageBackContext, type InstanceDetailRequest, type NavigationIntent } from "./navigation";
import { focusPageArrival } from "./arrivalFocus";
import { detectNewlyCompleted, entersLibrary } from "../visual/lattice/CompletionFlight";
import { ScenicOverlay } from "../components/ui/ScenicOverlay";
import { FirstRunTour } from "./FirstRunTour";
import { FileDropProvider, useFileDrop, type DroppedFiles } from "./FileDropContext";
import { LeaveGuardProvider, useLeaveGuardController } from "./leaveGuard";
import { CreateInstanceDialog } from "../features/library/CreateInstanceDialog";
import { AssistantDialog } from "../features/assistant/AssistantDialog";
import { LumenProvider, useLumen } from "./controller/LumenProvider";
import { InstanceIconCacheProvider } from "../components/InstanceIcon";
import { localizedErrorParams } from "../lib/errorReasons";
import { homeInstance } from "../lib/gameFolders";
import { noticePlacement } from "./noticePolicy";
import type { LauncherNotice } from "./controller/types";
import { PatchedLwjglProvider, usePatchedLwjgl } from "../features/lwjgl/PatchedLwjgl";
import { PatchedLwjglNoticeBridge } from "../features/lwjgl/PatchedLwjglNoticeBridge";
import { patchedLwjglFailure, patchedLwjglFailureText } from "../features/lwjgl/patchedLwjglNotice";
import "./shell.css";

const implementedPages = new Set<NavigationPage>(["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"]);

export function LauncherNoticeBridge({ introActive, page, homeInstanceId }: {
  introActive: boolean; page: NavigationPage; homeInstanceId?: string;
}) {
  const { notice, dismissNotice, refresh } = useLauncher();
  const { t, i18n } = useTranslation();
  const { notify, dismiss } = useToast();
  const patchedLwjgl = usePatchedLwjgl();
  const firstUse = useRef(patchedLwjgl.firstUse);
  firstUse.current = patchedLwjgl.firstUse;
  // Keep the card's notice for a return visit. While hidden it neither
  // replays its toast nor holds up the startup update.
  const [shownInPage, setShownInPage] = useState<LauncherNotice | null>(null);
  const placement = notice && noticePlacement(notice.code, notice.params, { page, homeInstanceId });
  const hidden = placement === "toast" && shownInPage === notice;
  const activeToast = useRef<LauncherNotice | null>(null);
  activeToast.current = placement === "toast" && !hidden ? notice : null;
  useEffect(() => {
    if (!notice) { dismiss("launcher"); return; }
    if (placement === "none") {
      dismissNotice();
      return;
    }
    if (placement === "page" || hidden) {
      setShownInPage(notice);
      // A toast raised before the page showed it plays its own exit.
      dismiss("launcher");
      return;
    }
    // The note that this start used the patched lwjgl.dll names the game and
    // says it started, so the launch toast gives way to it.
    const launched = notice.code === "game.launched" || notice.code === "game.launchedNamed";
    if (launched && firstUse.current?.shown === "toast" && firstUse.current.gameId === notice.params?.gameId) {
      dismissNotice();
      return;
    }
    if (notice.kind !== "error" && introActive) return;
    const key = [`shell:notifications.${notice.code}`, `shell:errors.${notice.code}`, `settings:errors.${notice.code}`, `accounts:errors.${notice.code}`].find(key => i18n.exists(key));
    // A toast that leaves ends its own notice, never a newer one or one a page shows.
    const release = () => {
      if (activeToast.current === notice) dismissNotice();
    };
    const lwjglFailure = patchedLwjglFailure(notice);
    notify({
      id: "launcher",
      message: lwjglFailure ? patchedLwjglFailureText(lwjglFailure, notice.params, t)
        : key ? t(key, localizedErrorParams(notice.code, notice.params, t)) : t("common:errors.internalUnexpected"),
      kind: notice.kind,
      onDismiss: release,
      onReplace: release,
      action: notice.code === "refresh.failed" ? { label: t("common:actions.retry"), onClick: () => void refresh() }
        : lwjglFailure ? { label: t("settings:patchedLwjgl.learnMore"), onClick: patchedLwjgl.openInfo } : undefined,
    });
  }, [notice, introActive, page, homeInstanceId, placement, hidden, dismissNotice, refresh, t, i18n, notify, dismiss, patchedLwjgl.openInfo]);
  return <UpdateNoticeBridge launcherNoticeHidden={hidden} />;
}

function PageStage({ page, direction, firstHome = false, restoreFocus, children }: {
  page: NavigationPage; direction: number; firstHome?: boolean; restoreFocus: HTMLElement | null; children: ReactNode;
}) {
  const present = useIsPresent();
  const { tier } = useMotionTier();
  const stageRef = useRef<HTMLDivElement>(null);
  const variants = pageVariants(tier, page === "home");
  // Wait mode replaces the DOM after the exit. Keep text and surfaces visible
  // at that handoff while retaining the same offsets, curves and durations.
  const handoffOpacity = .35;
  const stageVariants = {
    ...variants,
    enter: (next: number) => {
      const pose = variants.enter(next);
      return { ...pose, opacity: Math.max(handoffOpacity, pose.opacity) };
    },
    exit: (next: number) => {
      const pose = variants.exit(next);
      return { ...pose, opacity: Math.max(handoffOpacity, pose.opacity) };
    },
  };
  useLayoutEffect(() => {
    if (firstHome) return;
    // A popover opened during the page transition owns focus; the late arrival
    // focus must not dismiss it.
    focusPageArrival(stageRef.current, restoreFocus);
  }, [firstHome, restoreFocus]);
  return <motion.div ref={stageRef} className="vx-page-stage" data-page-stage={page} data-motion-tier={tier} data-exiting={!present}
    inert={!present} custom={direction} variants={stageVariants}
    initial={firstHome ? false : "enter"} animate="ready" exit="exit">
    {children}
  </motion.div>;
}

export function AppShell() {
  return (
    <LeaveGuardProvider>
      <InstanceIconCacheProvider>
        <AppShellContent />
      </InstanceIconCacheProvider>
    </LeaveGuardProvider>
  );
}

function AppShellContent() {
  const { t } = useTranslation();
  const [{ page, direction, visit, restoreFocus }, setNavigation] = useState<{
    page: NavigationPage; direction: number; visit: number; restoreFocus: HTMLElement | null;
  }>({ page: "home", direction: 1, visit: 0, restoreFocus: null });
  const [layerHistory] = useState(createLayerHistory);
  const [detailRequest, setDetailRequest] = useState<InstanceDetailRequest>();
  const [boundInstanceId, setBoundInstanceId] = useState<string>();
  const [navResetTick, setNavResetTick] = useState(0);
  const [assistantSettingsFocus, setAssistantSettingsFocus] = useState<{ tick: number; visit: number } | null>(null);
  const [settingsTarget, setSettingsTarget] = useState<{ target: string; tick: number; visit: number } | null>(null);
  const [tourRequested, setTourRequested] = useState(false);
  // Opening the tour from scenic mode waits for a render with scenic mode off,
  // so its key handler is detached before the tour buttons can be pressed.
  const [tourAfterScenicExit, setTourAfterScenicExit] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [scenicMode, setScenicMode] = useState(false);
  // A palette instance choice waits for the leave guard's save. The refreshed
  // active-folder list decides whether the requested id still exists.
  const [pendingInstanceSelection, setPendingInstanceSelection] = useState<string | null>(null);
  const paletteOpener = useRef<HTMLElement | null>(null);
  const scenicExit = useRef<HTMLButtonElement>(null);
  const [customBackgroundShown, setCustomBackgroundShown] = useState(false);
  const [droppedPackPath, setDroppedPackPath] = useState<string | null>(null);
  const [createRequested, setCreateRequested] = useState(false);
  const hasLeftHome = useRef(false);
  const mainRef = useRef<HTMLElement>(null);
  const downloadTasks = useDownloadTasks();
  const downloadTaskList = Array.isArray(downloadTasks?.tasks) ? downloadTasks.tasks : [];
  const { tier } = useMotionTier();
  // DL-06 owns the modal layer's exit (80 ms). The world pauses only while the
  // presence count is positive and resumes on the frame after that exit.
  const modalPresent = useModalPresence() > 0;
  const [downloadPulseKey, setDownloadPulseKey] = useState(0);
  const [libraryArrivalKey, setLibraryArrivalKey] = useState(0);
  const [libraryUnseenCount, setLibraryUnseenCount] = useState(0);
  const [recentlyCompleted, setRecentlyCompleted] = useState(false);
  const prevTaskStatusesRef = useRef<Map<string, string>>(new Map());
  const recentCompletionTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastCompletionPulseAtRef = useRef(-Infinity);
  const completionTimersRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());
  const { bootstrapped, bootstrapFailed, data, reload, refresh, run, selectInstance, selectedInstance, selectVersion, activeAccount, accountAppearance, config, busy, preparing, progress, running, loadingGames, gamePid } = useLauncher();
  useRetriedTaskRefresh(downloadTaskList, downloadTasks?.loading ?? true, refresh);
  const lumen = useLumen();
  useNotifications(downloadTaskList, downloadTasks?.loading ?? true);
  useNotificationClick(id => {
    if (id !== "downloads" && id !== "game") return;
    setScenicMode(false);
    if (lumen.open) lumen.closeLumen();
    navigate(id === "downloads" ? "downloads" : "home");
  });
  const world = useMemo(() => deriveWorldState({ preparing, progress, running, gamePid }), [preparing, progress, running, gamePid]);
  const quietMode = useWindowQuiet(world.phase === "running");
  const { resolvedTheme, accentColor, effects, reducedMotion, reducedTransparency, highContrast, resolved: appearanceResolved = true } = useAppearance();
  const { stage: introStage } = useIntroStage();
  const [homeCommitted, setHomeCommitted] = useState(false);
  const [homeAnchorFrame, setHomeAnchorFrame] = useState(false);
  const [worldWaitExpired, setWorldWaitExpired] = useState(false);
  // DL-01: the first non-intro reveal waits for the two MiSans faces (300 ms at most). The
  // intro covers the shell while they load, and a shell once shown never waits again.
  const uiFontsReady = useUiFontsReady();
  const [shellShown, setShellShown] = useState(false);
  const introExpected = bootstrapped && predictColdIntroEligible({
    page: page === "home" ? "home" : "content",
    phase: world.phase,
    effects,
    material: config.worldMaterial,
    reducedMotion,
    highContrast,
    customBackgroundShown,
  });
  const shellReady = appearanceResolved && (bootstrapped || Boolean(bootstrapFailed))
    && (uiFontsReady || introExpected || shellShown);
  // A chosen background image hides the world only when the user turned the
  // world off over it; otherwise the world keeps running in front of the image.
  const worldHiddenByImage = customBackgroundShown && config.backgroundWorld === false;
  const scenicAllowed = page === "home" && effects !== "lite" && !highContrast && !worldHiddenByImage && world.phase === "idle" && introStage === "off";
  const scenicActive = scenicMode && scenicAllowed;
  const pageRef = useRef(page);
  pageRef.current = page;
  const tierRef = useRef(tier);
  tierRef.current = tier;
  const quietModeRef = useRef(quietMode);
  quietModeRef.current = quietMode;
  const scenicActiveRef = useRef(scenicActive);
  scenicActiveRef.current = scenicActive;

  useEffect(() => {
    const timers = completionTimersRef.current;
    return () => {
      for (const timer of timers) clearTimeout(timer);
      timers.clear();
      if (recentCompletionTimer.current !== null) clearTimeout(recentCompletionTimer.current);
    };
  }, []);

  useEffect(() => {
    if (page === "library") setLibraryUnseenCount(0);
  }, [page]);

  /** A finished task lights the window's rim; one that entered the library also lights its tab. */
  function pulseCompletion(arrived: boolean) {
    if (tierRef.current !== "full" || quietModeRef.current !== "none" || scenicActiveRef.current) return;
    const now = performance.now();
    if (now - lastCompletionPulseAtRef.current < 800) return;
    lastCompletionPulseAtRef.current = now;
    if (arrived) setLibraryArrivalKey((current) => current + 1);
    setDownloadPulseKey((current) => current + 1);
  }
  const onLibraryArrival = () => pulseCompletion(true);

  useEffect(() => {
    const completed = new Set(detectNewlyCompleted(prevTaskStatusesRef.current, downloadTaskList));
    const arrivals = downloadTaskList.filter((task) => completed.has(task.id) && entersLibrary(task)).length;
    prevTaskStatusesRef.current = new Map(downloadTaskList.map((task) => [task.id, task.status]));
    if (completed.size === 0) return;

    if (recentCompletionTimer.current !== null) clearTimeout(recentCompletionTimer.current);
    setRecentlyCompleted(true);
    recentCompletionTimer.current = setTimeout(() => {
      recentCompletionTimer.current = null;
      setRecentlyCompleted(false);
    }, 10_000);

    const deliverCompletion = (pulse: boolean) => {
      if (arrivals > 0 && pageRef.current !== "library") {
        setLibraryUnseenCount((current) => current + arrivals);
      }
      if (animated && pulse) pulseCompletion(arrivals > 0);
    };

    const animated = tierRef.current === "full" && quietModeRef.current === "none" && !scenicActiveRef.current;
    if (animated) {
      const delayMs = Math.max(0, MOTION.flightMs - 40);
      const timer = setTimeout(() => {
        completionTimersRef.current.delete(timer);
        // A library arrival pulses from the flight once it has taken off; other completions pulse here.
        deliverCompletion(arrivals === 0);
      }, delayMs);
      completionTimersRef.current.add(timer);
    } else {
      deliverCompletion(true);
    }
  }, [downloadTaskList]);
  useEffect(() => {
    if (!scenicAllowed && scenicMode) setScenicMode(false);
  }, [scenicAllowed, scenicMode]);
  useEffect(() => {
    if (!scenicActive) return;
    const opener = paletteOpener.current;
    const exit = scenicExit.current;
    exit?.focus();
    return () => {
      const active = document.activeElement;
      // Another surface (such as the tour) already owns focus.
      if (active && active !== document.body && active !== exit) return;
      if (
        opener
        && opener !== exit
        && opener !== document.body
        && opener !== document.documentElement
        && opener.isConnected
      ) {
        opener.focus({ preventScroll: true });
        if (document.activeElement === opener) return;
      }
      // The opener can disappear while scenic mode is open (a Recent card, for
      // example). Fall back to the stable Home launch control, then the main
      // landmark now that scenic mode has cleared its inert attribute.
      const home = mainRef.current;
      const launch = home?.dataset.currentPage === "home"
        ? home.querySelector<HTMLElement>("[data-launch-primary]")
        : null;
      const fallback = launch && !launch.closest("[inert]") ? launch : mainRef.current;
      fallback?.focus({ preventScroll: true });
    };
  }, [scenicActive]);

  useEffect(() => {
    if (pendingInstanceSelection === null) return;
    // The leave guard may have saved a different active game folder. Select
    // the requested instance only if the refreshed list still contains it;
    // otherwise keep the selection the reload reconciled.
    if ((data.instances ?? []).some((instance) => instance.id === pendingInstanceSelection)) {
      selectInstance(pendingInstanceSelection);
    }
    setPendingInstanceSelection(null);
  }, [data.instances, pendingInstanceSelection, selectInstance]);

  useEffect(() => {
    if (!tourAfterScenicExit) return;
    setTourAfterScenicExit(false);
    setTourRequested(true);
  }, [tourAfterScenicExit]);

  useEffect(() => {
    if (!shellReady || !bootstrapped || introStage !== "off") return;
    if (effects !== "full" || OVERLAY_MATERIAL !== "frosted" || reducedTransparency || highContrast) return;
    return prewarmFrostedBackdrop(document.body);
  }, [bootstrapped, effects, highContrast, introStage, reducedTransparency, shellReady]);

  const worldExpectedWithoutIntro = page === "home" && bootstrapped && !introExpected && effects === "full" && !reducedMotion && !highContrast && !worldHiddenByImage;

  useEffect(() => {
    if (shellReady) setShellShown(true);
  }, [shellReady]);

  useEffect(() => {
    if (!bootstrapped && !bootstrapFailed) return;
    const timer = setTimeout(() => { void revealLauncherWindow(); }, 1500);
    return () => clearTimeout(timer);
  }, [bootstrapped, bootstrapFailed]);

  useEffect(() => {
    if (!shellReady || !worldExpectedWithoutIntro || homeAnchorFrame || worldWaitExpired) return;
    const timer = setTimeout(() => setWorldWaitExpired(true), 400);
    return () => clearTimeout(timer);
  }, [shellReady, worldExpectedWithoutIntro, homeAnchorFrame, worldWaitExpired]);

  useEffect(() => {
    if (!shellReady) return;
    if (bootstrapped && page === "home") {
      if (!homeCommitted) return;
      if (worldExpectedWithoutIntro && !homeAnchorFrame && !worldWaitExpired) return;
    }
    void revealLauncherWindow();
  }, [shellReady, bootstrapped, page, homeCommitted, worldExpectedWithoutIntro, homeAnchorFrame, worldWaitExpired]);
  const ambientTheme = resolvedTheme === "light" ? "light" : "dark";
  const ambientEnabled = config.ambientLightEnabled ?? true;
  const ambientIntensity = (config.ambientLightIntensity ?? 60) / 100;
  const daylightAmbient = useDaylightAmbient(ambientEnabled);
  const followsWeather = config.worldWeather === "local";
  useFollowLocalWeather(bootstrapped && followsWeather, config.weatherPlace);
  const localWeather = useLocalWeather();
  const worldWeather = config.worldWeather === "local" ? localWeather.weather?.kind ?? "clouds" : config.worldWeather ?? "clouds";
  const activeInstanceLoader = selectedInstance?.loader;
  const ambientPalette = useMemo(
    () => {
      const base = resolveAmbientPalette({
        accentSource: config.accentSource,
        accentColor: accentColor ?? config.accentColor,
        theme: ambientTheme,
      });
      if (!daylightAmbient.enabled) return base;
      return modulateAmbientPalette(base, {
        theme: ambientTheme,
        daylight: daylightAmbient.phase,
        at: daylightAmbient.at,
        instanceHintHex: instanceLoaderHueSeed(activeInstanceLoader),
      });
    },
    [
      config.accentSource,
      config.accentColor,
      accentColor,
      ambientTheme,
      daylightAmbient.enabled,
      daylightAmbient.phase,
      daylightAmbient.at,
      activeInstanceLoader,
    ],
  );
  const { notify } = useToast();
  const leaveGuard = useLeaveGuardController();
  const discoverLeave = useRef<(() => Promise<boolean>) | null>(null);
  const navigationPending = useRef(false);
  // The page last asked for. `page` follows once the new page has been drawn.
  const lastAsked = useRef(page);

  function commitNavigation(nextPage: NavigationPage, fixedDirection?: number, opener: HTMLElement | null = null) {
    lastAsked.current = nextPage;
    if (nextPage !== "home") hasLeftHome.current = true;
    if (mainRef.current?.contains(document.activeElement) || document.activeElement === document.body) {
      mainRef.current?.focus({ preventScroll: true });
    }
    const order = navigationRegistry.ids();
    // Each visit gets its own key, even if the same route is requested again
    // while the outgoing stage is still playing its exit.
    setNavigation(current => current.page === nextPage ? current : {
      page: nextPage,
      direction: fixedDirection ?? (isLayerPage(nextPage) || order.indexOf(nextPage) >= order.indexOf(current.page) ? 1 : -1),
      visit: current.visit + 1,
      restoreFocus: opener,
    });
  }

  function navigate(nextPage: NavigationPage, fixedDirection?: number, onCommit?: () => void, restoreOpener = false) {
    if (navigationPending.current) return;
    const from = lastAsked.current;
    if (nextPage === from && !onCommit) {
      setNavResetTick(tick => tick + 1);
      mainRef.current?.scrollTo?.({ top: 0, behavior: "auto" });
      return;
    }
    const active = document.activeElement;
    const opener = active instanceof HTMLElement && active !== document.body && !active.closest("dialog")
      ? active : paletteOpener.current;
    navigationPending.current = true;
    void (async () => {
      try {
        if (!await leaveGuard.requestLeave()
          || (from === "discover" && discoverLeave.current && !await discoverLeave.current())) {
          if (restoreOpener) layerHistory.restore();
          return;
        }
        const returnFocus = restoreOpener ? layerHistory.entry?.opener ?? null : null;
        if (isLayerPage(nextPage)) {
          if (!isLayerPage(from)) layerHistory.enter(from, opener);
        } else if (isLayerPage(from)) {
          await layerHistory.leave();
        }
        if (nextPage !== "library") setDetailRequest(undefined);
        if (nextPage !== "discover" || !onCommit) setBoundInstanceId(undefined);
        // Time-sliced on purpose: the landing page's first render may be heavy,
        // and it must never hold the click frame. The exit owns the first paint;
        // React can interrupt the incoming render between components.
        startTransition(() => {
          onCommit?.();
          commitNavigation(nextPage, fixedDirection, returnFocus);
        });
      } finally {
        navigationPending.current = false;
      }
    })();
  }

  function openAssistantSettings() {
    setAssistantSettingsFocus((current) => ({
      tick: (current?.tick ?? 0) + 1,
      visit: page === "settings" ? visit : visit + 1,
    }));
    navigate("settings");
  }

  function openSetting(target: string) {
    setSettingsTarget((current) => ({
      target,
      tick: (current?.tick ?? 0) + 1,
      visit: page === "settings" ? visit : visit + 1,
    }));
    navigate("settings");
  }

  // A key from an earlier version keeps Lumen hidden until it is confirmed, so
  // the launcher says once where to do that.
  const openAssistantSettingsRef = useRef(openAssistantSettings);
  openAssistantSettingsRef.current = openAssistantSettings;
  const keyUnconfirmed = Boolean(lumen.status?.apiKeyUnconfirmed);
  const keyHintShown = useRef(false);
  useEffect(() => {
    if (!shellReady || !keyUnconfirmed || introStage !== "off" || keyHintShown.current) return;
    keyHintShown.current = true;
    notify({
      id: "assistant-key",
      message: t("shell:errors.assistant.apiKeyUnconfirmed"),
      kind: "warning",
      action: { label: t("common:navigation.settings"), onClick: () => openAssistantSettingsRef.current() },
    });
  }, [introStage, keyUnconfirmed, notify, shellReady, t]);

  function openIntent(intent: NavigationIntent) {
    if (intent.type === "instance") {
      navigate("library", undefined, () => setDetailRequest(current => ({
        instanceId: intent.instanceId,
        tab: intent.tab,
        report: intent.report,
        presentation: intent.presentation,
        requestId: (current?.requestId ?? 0) + 1,
      })));
    } else {
      navigate("discover", undefined, () => setBoundInstanceId(intent.boundInstanceId));
    }
  }

  function onOpenInstance(instanceId: string, tab?: InstanceDetailRequest["tab"], report?: boolean) {
    openIntent({ type: "instance", instanceId, tab, report });
  }

  function backFromLayer() {
    if (!isLayerPage(page) || !layerHistory.entry) return false;
    navigate(layerHistory.entry.destination, -1, undefined, true);
    return true;
  }

  const browserBack = useRef(() => {});
  browserBack.current = () => {
    if (!isLayerPage(page) || !layerHistory.entry || layerHistory.ownsEntry()) return;
    if (document.querySelector("dialog[open], .vx-tour[data-present='true']") || navigationPending.current) {
      layerHistory.restore();
      if (paletteOpen) setPaletteOpen(false);
      return;
    }
    backFromLayer();
  };
  useEffect(() => {
    const handlePop = () => browserBack.current();
    window.addEventListener("popstate", handlePop);
    return () => window.removeEventListener("popstate", handlePop);
  }, []);

  function openPalette() {
    if (document.activeElement instanceof HTMLElement) paletteOpener.current = document.activeElement;
    setPaletteOpen(true);
  }

  const shortcuts = useShortcuts({
    navigate,
    implemented: implementedPages,
    onOpenAssistant: lumen.configured ? () => {
      setPaletteOpen(false);
      lumen.openLumen();
    } : undefined,
    onTogglePalette: () => { if (paletteOpen) setPaletteOpen(false); else openPalette(); },
    onToggleQueue: () => {
      setPaletteOpen(false);
      if (page === "downloads") backFromLayer();
      else navigate("downloads");
    },
    onCreate: shellReady && (page === "home" || page === "library") ? () => setCreateRequested(true) : undefined,
    onBack: backFromLayer,
  });

  const commands = paletteItems({
    t,
    implemented: implementedPages,
    // Home shows the launch being prepared, so its instance stays selected until then.
    instances: preparing ? [] : data.instances ?? [],
    onNavigate: navigate,
    onSelectInstance: (id) => navigate("home", undefined, () => setPendingInstanceSelection(id)),
    onOpenAssistant: lumen.configured ? () => lumen.openLumen() : undefined,
    onScenic: scenicAllowed ? () => setScenicMode(true) : undefined,
    onHelp: () => shortcuts.setHelpOpen(true),
  });
  const destination = !isLayerPage(page) ? page : layerHistory.entry?.destination ?? "home";
  const layerBack = isLayerPage(page)
    ? { label: t("shell:layer.backTo", { page: t(navigationRegistry.get(destination).labelKey) }), goBack: backFromLayer }
    : null;

  const handleUnhandledDrop = (files: DroppedFiles) => {
    const key = files.mods.length > 0
      ? "shell:drop.openInstanceForMods"
      : files.skins.length > 0
        ? "shell:drop.openAccountsForSkins"
        : "shell:drop.unsupported";
    notify({ id: "file-drop", message: t(key), kind: "info" });
  };

  return (
    <FileDropProvider onUnhandled={handleUnhandledDrop}>
      <GlobalPackDropHandler
        page={page}
        onModpack={(path) => setDroppedPackPath(path)}
      />
      {shellReady ? <LauncherNoticeBridge introActive={introStage !== "off"} page={page}
        homeInstanceId={page === "home" ? homeInstance(config, data.instances ?? [], selectedInstance)?.id : undefined} /> : null}
      {shellReady ? <PatchedLwjglNoticeBridge introActive={introStage !== "off"} page={page}
        homeInstanceId={page === "home" ? homeInstance(config, data.instances ?? [], selectedInstance)?.id : undefined} /> : null}
      {shellReady ? <a className="vx-skip-link" href="#main-content" inert={scenicActive}>{t("shell:a11y.skipToContent")}</a> : null}
      <div className="vx-app-body" data-current-page={page} data-quiet-mode={quietMode === "none" ? undefined : quietMode} data-scenic={scenicActive ? "true" : undefined}>
        <AmbientLayer
          palette={ambientPalette}
          theme={ambientTheme}
          enabled={ambientEnabled}
          intensity={ambientIntensity}
          effects={effects}
          reducedMotion={reducedMotion}
          highContrast={highContrast}
          customBackgroundActive={customBackgroundShown}
          gameRunning={world.phase === "running"}
          quiet={quietMode !== "none"}
        />
        <AppBackground onImageShownChange={setCustomBackgroundShown} />
        <AmbientOverlay
          palette={ambientPalette}
          theme={ambientTheme}
          visible={customBackgroundShown && ambientEnabled}
          intensity={ambientIntensity}
          highContrast={highContrast}
        />
        {shellReady && bootstrapped && tier === "full" && !customBackgroundShown
          && ambientEnabled && ambientIntensity > 0 && daylightAmbient.enabled
          && quietMode === "none" && !modalPresent && world.phase === "idle" ? (
          <AnimatePresence>
            {scenicActive && daylightAmbient.phase === "night" ? <NightAurora key="aurora" intensity={ambientIntensity} /> : null}
          </AnimatePresence>
        ) : null}
        {/* Global WorldScene background — runs on all pages for glass refraction */}
        {shellReady && bootstrapped ? <WorldScene
          className="vx-global-scene"
          phase={world.phase}
          fraction={world.fraction}
          page={page === "home" ? "home" : "content"}
          station={page}
          scene={config.worldScene}
          material={config.worldMaterial}
          weather={worldHiddenByImage ? "clear" : worldWeather}
          wind={followsWeather ? windStrength(localWeather.weather?.wind ?? 0) : 0}
          effects={effects}
          reducedMotion={reducedMotion || highContrast}
          starting={world.starting}
          paused={worldHiddenByImage || quietMode === "unfocused" || modalPresent}
          customBackground={customBackgroundShown}
          homeCommitted={homeCommitted}
          scenic={scenicActive}
          onHomeAnchorFrame={() => setHomeAnchorFrame(true)}
        /> : <div className="world-scene vx-global-scene" aria-hidden="true" data-world-tier="css"
          data-world-bootstrap="pending" data-world-frames="0" data-world-material="solid" data-world-phase={world.phase}
          data-world-front="0" data-motion="reduced" data-paused="true" />}
        {shellReady ? <FloatingNav
          page={page}
          destination={destination}
          inert={scenicActive}
          onNavigate={navigate}
          onSearch={openPalette}
          onOpenLumen={lumen.configured ? () => lumen.openLumen() : undefined}
          onOpenInstance={onOpenInstance}
          onManageFolders={(onCommit) => navigate("library", undefined, () => {
            // The list may be hidden behind an instance's full page.
            if (page === "library") setNavResetTick(tick => tick + 1);
            onCommit();
          })}
          selectedInstance={selectedInstance}
          attentionTaskCount={downloadTaskList.filter((task) => task.status === "failed" || task.status === "interrupted").length}
          taskProgress={downloadTasks.active?.[0]}
          recentlyCompleted={recentlyCompleted}
          flightTasks={downloadTaskList}
          downloadModel={downloadTasks}
          flightEnabled={page !== "downloads" && tier === "full" && quietMode === "none" && !scenicActive}
          onLibraryArrival={onLibraryArrival}
          implemented={implementedPages}
          activeTaskCount={downloadTasks.activeCount}
          libraryBadgeCount={libraryUnseenCount}
          libraryArrivalKey={libraryArrivalKey}
          accountName={activeAccount?.username}
          accountSkinUrl={accountAppearance.skinUrl}
          accountRenewalNeeded={activeAccount?.expiresAt != null && activeAccount.expiresAt * 1000 <= Date.now()}
        /> : null}
        {shellReady ? <main ref={mainRef} id="main-content" className="vx-app-main" data-current-page={page} tabIndex={-1} inert={scenicActive}>
          <Collapse open={Boolean(data.storage?.recovery)}>
            {data.storage?.recovery ? <StorageRecoveryNotice storage={data.storage} /> : null}
          </Collapse>
          <Collapse open={Boolean(bootstrapFailed)}>
            <ErrorBanner className="vx-bootstrap-error" message={t("common:errors.bootstrapFailed")}
              actions={<Button size="sm" onClick={() => void run("bootstrap", reload)}>{t("common:actions.retry")}</Button>} />
          </Collapse>
          <AnimatePresence mode="wait" initial={false} custom={direction}
            onExitComplete={() => mainRef.current?.scrollTo?.({ top: 0, behavior: "auto" })}>
          <PageStage key={visit} page={page} direction={direction} restoreFocus={restoreFocus} firstHome={page === "home" && !hasLeftHome.current}>
          <PageBackContext.Provider value={layerBack}>
          <PageErrorBoundary
            page={page}
            title={t("common:errorPanel.pageTitle")}
            description={t("common:errorPanel.pageDescription")}
            retryLabel={t("common:actions.retry")}
            detailsLabel={t("common:errorPanel.details")}
            copyLabel={t("common:errorPanel.copy")}
            copiedLabel={t("common:errorPanel.copied")}
          >
            {page === "home" ? <HomePage
              showLaunchLights={tier === "full" && !worldHiddenByImage && !scenicActive && !modalPresent
                && introStage === "off" && quietMode !== "unfocused"}
              returning={hasLeftHome.current} onCommitted={() => setHomeCommitted(true)} onDownloads={() => navigate("downloads", 1)} onOpenAccounts={() => navigate("accounts")} onOpenLibrary={() => navigate("library")} onOpenInstance={onOpenInstance}
              onChooseWeatherPlace={() => openSetting("appearance-weather-place")} /> : null}
            {page === "library" ? <LibraryPage {...{ detailRequest, onOpenInstance, onBrowseContent: (id: string) => openIntent({ type: "discover", boundInstanceId: id }), onOpenSettings: () => navigate("settings") }} navResetTick={navResetTick} onDownloads={() => navigate("downloads", 1)} /> : null}
            {page === "discover" ? <DiscoverPage leaveCheck={discoverLeave} {...{ boundInstanceId, onOpenInstance }} onOpenSettings={() => navigate("settings")} onDownloads={() => navigate("downloads", 1)} /> : null}
            {page === "multiplayer" ? <MultiplayerPage /> : null}
            {page === "downloads" ? <DownloadsPage model={downloadTasks} onNavigate={navigate} onFlightArrive={onLibraryArrival} /> : null}
            {page === "accounts" ? <AccountsPage /> : null}
            {page === "settings" ? (
              <SettingsPage
                onOpenInstance={onOpenInstance}
                onOpenLibrary={() => navigate("library")}
                focusAssistant={assistantSettingsFocus?.visit === visit ? assistantSettingsFocus.tick : 0}
                focusTarget={settingsTarget?.visit === visit ? settingsTarget : null}
                onOpenAssistant={lumen.configured ? () => lumen.openLumen() : undefined}
              />
            ) : null}
          </PageErrorBoundary>
          </PageBackContext.Provider>
          </PageStage>
          </AnimatePresence>
        </main> : <div className="vx-bootstrap-state" aria-hidden="true"><LoadingStatus active>{""}</LoadingStatus></div>}
      </div>
      <WindowRim quietMode={quietMode} pulseKey={downloadPulseKey} />
      <ScenicOverlay active={scenicActive} exitRef={scenicExit} exitLabel={t("shell:scenic.exit")} onExit={() => setScenicMode(false)} />
      {shellReady ? (
        <>
          <ShortcutHelp
            open={shortcuts.helpOpen}
            onOpenChange={shortcuts.setHelpOpen}
            onShowTour={() => {
              // The scenic overlay consumes Enter/Space before the tour's
              // buttons see them, and its inert main content must not receive
              // focus when the tour closes. Leave scenic mode first; the tour
              // opens from the following effect once that render is committed.
              if (scenicActive) {
                setScenicMode(false);
                setTourAfterScenicExit(true);
              } else {
                setTourRequested(true);
              }
            }}
            implemented={implementedPages}
            canShowTour={bootstrapped}
            showAssistant={lumen.configured}
            showPalette
          />
          <CommandPalette
            open={paletteOpen}
            onOpenChange={setPaletteOpen}
            title={t("shell:palette.title")}
            description={t("shell:palette.description")}
            placeholder={t("shell:palette.placeholder")}
            emptyLabel={t("shell:palette.empty")}
            closeLabel={t("common:a11y.closeDialog")}
            items={commands}
          />
          <FirstRunTour
            reopen={tourRequested}
            deferUpdate={!homeCommitted || page !== "home" || scenicActive || modalPresent || lumen.open || paletteOpen || shortcuts.helpOpen
              || Boolean(busy || loadingGames || downloadTasks.loading || downloadTasks.activeCount) || world.phase !== "idle"}
            onDismissed={() => setTourRequested(false)}
            onSetUpLumen={openAssistantSettings}
            onInstallVersion={() => setCreateRequested(true)}
          />
        </>
      ) : null}
      {lumen.configured ? (
        <AssistantDialog
          open={lumen.open}
          notificationsEnabled={config.notificationsEnabled}
          onOpenChange={(next) => next ? lumen.openLumen() : lumen.closeLumen()}
          onConfigure={() => {
            lumen.closeLumen();
            openAssistantSettings();
          }}
          onMutated={reload}
          profiles={config.assistant?.profiles}
          wakeRequest={lumen.wakeRequest}
          onConsumeWake={lumen.consumeWakeRequest}
        />
      ) : null}
      {droppedPackPath || createRequested ? (
        <CreateInstanceDialog
          open
          onOpenChange={(open) => {
            if (open) return;
            setDroppedPackPath(null);
            setCreateRequested(false);
          }}
          initialMode={droppedPackPath ? "import" : "version"}
          initialPackPath={droppedPackPath}
          onDownloads={() => navigate("downloads", 1)}
        />
      ) : null}
    </FileDropProvider>
  );
}

function GlobalPackDropHandler({
  page,
  onModpack,
}: {
  page: NavigationPage;
  onModpack: (path: string) => void;
}) {
  const hintKey = page === "home" || page === "library"
    ? "shell:drop.hintModpack"
    : "shell:drop.hintGeneral";
  useFileDrop((dropped) => {
    if (dropped.modpacks.length > 0) {
      onModpack(dropped.modpacks[0]);
      return true;
    }
    if (dropped.zips.length === 1 && (page === "home" || page === "library")) {
      onModpack(dropped.zips[0]);
      return true;
    }
    return false;
  }, { priority: 0, hintKey });
  return null;
}

export function App() {
  return (
    <AppProviders>
      <ToastProvider>
        <ConfirmProvider>
          <LauncherUpdateProvider>
            <LumenProvider>
              <PatchedLwjglProvider>
                <AppShell />
              </PatchedLwjglProvider>
            </LumenProvider>
          </LauncherUpdateProvider>
        </ConfirmProvider>
      </ToastProvider>
    </AppProviders>
  );
}
