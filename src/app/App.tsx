import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useTranslation } from "react-i18next";
import { AppProviders } from "./AppProviders";
import { FloatingNav, type NavigationPage } from "./FloatingNav";
import { HomePage } from "../features/home/HomePage";
import { LibraryPage } from "../features/library/LibraryPage";
import { DiscoverPage } from "../features/discover/DiscoverPage";
import { DownloadsPage } from "../features/downloads/DownloadsPage";
import { useDownloadTasks } from "../features/downloads/useDownloadTasks";
import { AccountsPage } from "../features/accounts/AccountsPage";
import { MultiplayerPage } from "../features/multiplayer/MultiplayerPage";
import { SettingsPage } from "../features/settings/SettingsPage";
import { WorldScene } from "../components/WorldScene";
import { useIntroStage, predictColdIntroEligible } from "../components/world/introStage";
import { AppBackground } from "./HomeBackground";
import { AmbientLayer, AmbientOverlay } from "../visual/ambient/AmbientLayer";
import { resolveAmbientPalette } from "../design/ambient";
import { instanceLoaderHueSeed, modulateAmbientPalette } from "../design/daylightAmbient";
import { useDaylightAmbient } from "../design/useDaylightAmbient";
import { deriveWorldState } from "../components/world/deriveWorldState";
import { useLauncher } from "./controller/LauncherProvider";
import { useAppearance } from "./AppearanceProvider";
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
import { PageErrorBoundary } from "./PageErrorBoundary";
import { MOTION, pageVariants } from "../design/motion";
import { useMotionTier } from "../design/useMotionTier";
import { useUiFontsReady } from "../design/uiFonts";
import { navigationRegistry } from "./registry";
import { useShortcuts, shortcutPages } from "./useShortcuts";
import { ShortcutHelp } from "./ShortcutHelp";
import { CommandPalette, type CommandPaletteItem } from "../components/ui/CommandPalette";
import { ScenicOverlay } from "../components/ui/ScenicOverlay";
import { FirstRunTour } from "./FirstRunTour";
import { FileDropProvider, useFileDrop, type DroppedFiles } from "./FileDropContext";
import { LeaveGuardProvider, useLeaveGuardController } from "./leaveGuard";
import { CreateInstanceDialog } from "../features/library/CreateInstanceDialog";
import { AssistantDialog } from "../features/assistant/AssistantDialog";
import { LumenProvider, useLumen } from "./controller/LumenProvider";
import { InstanceIconCacheProvider } from "../components/InstanceIcon";
import { localizedErrorParams } from "../lib/errorReasons";
import { noticeVisible } from "./noticePolicy";
import "./shell.css";

const implementedPages = new Set<NavigationPage>(["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"]);

function LauncherNoticeBridge({ introActive, page }: { introActive: boolean; page: NavigationPage }) {
  const { notice, dismissNotice } = useLauncher();
  const { t, i18n } = useTranslation();
  const { notify, dismiss } = useToast();
  useEffect(() => {
    if (!notice) { dismiss("launcher"); return; }
    if (!noticeVisible(notice.code, notice.params, page)) {
      dismissNotice();
      return;
    }
    if (notice.kind !== "error" && introActive) return;
    const key = [`shell:notifications.${notice.code}`, `shell:errors.${notice.code}`, `settings:errors.${notice.code}`].find(key => i18n.exists(key));
    notify({ id: "launcher", message: key ? t(key, localizedErrorParams(notice.code, notice.params, t)) : t("common:errors.internalUnexpected"), kind: notice.kind, onDismiss: dismissNotice });
  }, [notice, introActive, page, dismissNotice, t, i18n, notify, dismiss]);
  return null;
}

function PageStage({ page, direction, firstHome = false, children }: { page: NavigationPage; direction: number; firstHome?: boolean; children: ReactNode }) {
  const present = useIsPresent();
  const { tier } = useMotionTier();
  return <motion.div className="vx-page-stage" data-page-stage={page} data-motion-tier={tier} data-exiting={!present}
    inert={!present} custom={direction} variants={pageVariants(tier, page === "home")}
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
  const [{ page, direction, visit }, setNavigation] = useState<{
    page: NavigationPage; direction: number; visit: number;
  }>({ page: "home", direction: 1, visit: 0 });
  const [navResetTick, setNavResetTick] = useState(0);
  const [assistantSettingsFocus, setAssistantSettingsFocus] = useState<{ tick: number; visit: number } | null>(null);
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
  const hasLeftHome = useRef(false);
  const mainRef = useRef<HTMLElement>(null);
  const downloadTasks = useDownloadTasks();
  const downloadTaskList = Array.isArray(downloadTasks?.tasks) ? downloadTasks.tasks : [];
  const { tier } = useMotionTier();
  const [downloadPulseKey, setDownloadPulseKey] = useState(0);
  const [libraryArrivalKey, setLibraryArrivalKey] = useState(0);
  const [libraryUnseenCount, setLibraryUnseenCount] = useState(0);
  const prevTaskStatusesRef = useRef<Map<string, string>>(new Map());
  const lastCompletionPulseAtRef = useRef(-Infinity);
  const completionTimersRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());
  const { bootstrapped, bootstrapFailed, data, reload, run, selectInstance, selectedInstance, selectVersion, activeAccount, accountAppearance, config, preparing, progress, running, gamePid } = useLauncher();
  const lumen = useLumen();
  const world = useMemo(() => deriveWorldState({ preparing, progress, running, gamePid }), [preparing, progress, running, gamePid]);
  const quietMode = useWindowQuiet(world.phase === "running");
  const { resolvedTheme, accentColor, effects, reducedMotion, highContrast, resolved: appearanceResolved = true } = useAppearance();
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
  const scenicAllowed = page === "home" && effects !== "lite" && !highContrast && !customBackgroundShown && world.phase === "idle" && introStage === "off";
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
    };
  }, []);

  useEffect(() => {
    if (page === "library") setLibraryUnseenCount(0);
  }, [page]);

  useEffect(() => {
    const prevStatuses = prevTaskStatusesRef.current;
    let newlyCompletedCount = 0;
    for (const task of downloadTaskList) {
      const prevStatus = prevStatuses.get(task.id);
      if ((prevStatus === "running" || prevStatus === "queued") && task.status === "completed") {
        newlyCompletedCount += 1;
      }
    }
    prevTaskStatusesRef.current = new Map(downloadTaskList.map((task) => [task.id, task.status]));
    if (newlyCompletedCount === 0) return;

    const deliverCompletion = (count: number) => {
      if (pageRef.current !== "library") {
        setLibraryUnseenCount((current) => current + count);
      }
      if (tierRef.current === "full" && quietModeRef.current === "none" && !scenicActiveRef.current) {
        const now = performance.now();
        if (now - lastCompletionPulseAtRef.current >= 800) {
          lastCompletionPulseAtRef.current = now;
          setLibraryArrivalKey((current) => current + 1);
          setDownloadPulseKey((current) => current + 1);
        }
      }
    };

    if (pageRef.current === "downloads" && tierRef.current === "full") {
      const delayMs = Math.max(0, MOTION.flightMs - 40);
      const timer = setTimeout(() => {
        completionTimersRef.current.delete(timer);
        deliverCompletion(newlyCompletedCount);
      }, delayMs);
      completionTimersRef.current.add(timer);
    } else {
      deliverCompletion(newlyCompletedCount);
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

  const worldExpectedWithoutIntro = page === "home" && bootstrapped && !introExpected && effects === "full" && !reducedMotion && !highContrast && !customBackgroundShown;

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
      activeInstanceLoader,
    ],
  );
  const { notify } = useToast();
  const leaveGuard = useLeaveGuardController();
  const navigationPending = useRef(false);

  function commitNavigation(nextPage: NavigationPage, fixedDirection?: number) {
    if (nextPage !== "home") hasLeftHome.current = true;
    const order = navigationRegistry.ids();
    // Key each visit, not just each route: in wait mode an outgoing stage
    // must finish its exit even when the route is requested again meanwhile.
    setNavigation(current => current.page === nextPage ? current : {
      page: nextPage,
      direction: fixedDirection ?? (order.indexOf(nextPage) >= order.indexOf(current.page) ? 1 : -1),
      visit: current.visit + 1,
    });
  }

  function navigate(nextPage: NavigationPage, fixedDirection?: number, onCommit?: () => void) {
    if (nextPage === page) {
      onCommit?.();
      setNavResetTick(tick => tick + 1);
      mainRef.current?.scrollTo({ top: 0, behavior: "auto" });
      return;
    }
    if (navigationPending.current) return;
    navigationPending.current = true;
    void leaveGuard.requestLeave().then((allowed) => {
      navigationPending.current = false;
      if (allowed) {
        onCommit?.();
        commitNavigation(nextPage, fixedDirection);
      }
    });
  }

  const shortcuts = useShortcuts({
    navigate,
    implemented: implementedPages,
    onOpenAssistant: lumen.configured ? () => lumen.openLumen() : undefined,
    onTogglePalette: () => {
      if (!paletteOpen && document.activeElement instanceof HTMLElement) paletteOpener.current = document.activeElement;
      setPaletteOpen(!paletteOpen);
    },
  });

  const paletteItems = useMemo<CommandPaletteItem[]>(() => {
    const ctrl = t("shell:shortcuts.keys.ctrl");
    const pageItems: CommandPaletteItem[] = shortcutPages(implementedPages).map((item, index) => ({
      id: `nav:${item.id}`,
      label: t("shell:shortcuts.actions.goTo", { page: t(item.labelKey) }),
      group: t("shell:palette.groups.navigation"),
      keywords: item.id,
      shortcut: [ctrl, String(index + 1)],
      onRun: () => navigate(item.id),
    }));
    const instanceItems: CommandPaletteItem[] = (data.instances ?? []).map((instance) => ({
      id: `instance:${instance.id}`,
      label: instance.name,
      group: t("shell:palette.groups.instances"),
      keywords: `${instance.versionId} ${instance.loader ?? ""}`,
      onRun: () => navigate("home", undefined, () => setPendingInstanceSelection(instance.id)),
    }));
    const actionItems: CommandPaletteItem[] = [
      ...(lumen.configured ? [{
        id: "action:lumen",
        label: t("shell:shortcuts.actions.assistant"),
        group: t("shell:palette.groups.actions"),
        keywords: "lumen ai",
        shortcut: [ctrl, "K"],
        onRun: () => lumen.openLumen(),
      }] : []),
      ...(scenicAllowed ? [{
        id: "action:scenic",
        label: t("shell:scenic.enter"),
        group: t("shell:palette.groups.actions"),
        keywords: "scenic world view orbit",
        onRun: () => setScenicMode(true),
      }] : []),
      {
        id: "action:help",
        label: t("shell:shortcuts.actions.help"),
        group: t("shell:palette.groups.actions"),
        keywords: "shortcuts help f1",
        shortcut: ["?"],
        onRun: () => shortcuts.setHelpOpen(true),
      },
    ];
    return [...pageItems, ...instanceItems, ...actionItems];
  }, [data.instances, lumen, scenicAllowed, selectInstance, shortcuts, t]);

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
      {shellReady ? <LauncherNoticeBridge introActive={introStage !== "off"} page={page} /> : null}
      {shellReady ? <UpdateNoticeBridge /> : null}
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
        {/* Global WorldScene background — runs on all pages for glass refraction */}
        {shellReady && bootstrapped ? <WorldScene
          className="vx-global-scene"
          phase={world.phase}
          fraction={world.fraction}
          page={page === "home" ? "home" : "content"}
          scene={config.worldScene}
          material={config.worldMaterial}
          effects={effects}
          reducedMotion={reducedMotion || highContrast}
          starting={world.starting}
          paused={customBackgroundShown || quietMode === "unfocused"}
          ambientTint={ambientPalette[0]}
          homeCommitted={homeCommitted}
          scenic={scenicActive}
          onHomeAnchorFrame={() => setHomeAnchorFrame(true)}
        /> : <div className="world-scene vx-global-scene" aria-hidden="true" data-world-tier="css"
          data-world-bootstrap="pending" data-world-frames="0" data-world-material="solid" data-world-phase={world.phase}
          data-world-front="0" data-motion="reduced" data-paused="true" />}
        {shellReady ? <FloatingNav
          page={page}
          inert={scenicActive}
          onNavigate={navigate}
          implemented={implementedPages}
          activeTaskCount={downloadTasks.activeCount}
          libraryBadgeCount={libraryUnseenCount}
          libraryArrivalKey={libraryArrivalKey}
          accountName={activeAccount?.username}
          accountSkinUrl={accountAppearance.skinUrl}
        /> : null}
        {shellReady ? <main ref={mainRef} id="main-content" className="vx-app-main" data-current-page={page} tabIndex={-1} inert={scenicActive}>
          {data.storage?.recovery ? <StorageRecoveryNotice storage={data.storage} /> : null}
          {bootstrapFailed ? <ErrorBanner className="vx-bootstrap-error" message={t("common:errors.bootstrapFailed")}
            actions={<Button size="sm" onClick={() => void run("bootstrap", reload)}>{t("common:actions.retry")}</Button>} /> : null}
          <AnimatePresence mode="wait" initial={false} custom={direction}
            onExitComplete={() => mainRef.current?.scrollTo?.({ top: 0, behavior: "auto" })}>
          <PageStage key={visit} page={page} direction={direction} firstHome={page === "home" && !hasLeftHome.current}>
          <PageErrorBoundary
            page={page}
            title={t("common:errorPanel.pageTitle")}
            description={t("common:errorPanel.pageDescription")}
            retryLabel={t("common:actions.retry")}
            detailsLabel={t("common:errorPanel.details")}
            copyLabel={t("common:errorPanel.copy")}
            copiedLabel={t("common:errorPanel.copied")}
          >
            {page === "home" ? <HomePage returning={hasLeftHome.current} onCommitted={() => setHomeCommitted(true)} onDownloads={() => navigate("downloads", 1)} /> : null}
            {page === "library" ? <LibraryPage navResetTick={navResetTick} onDownloads={() => navigate("downloads", 1)} /> : null}
            {page === "discover" ? <DiscoverPage onDownloads={() => navigate("downloads", 1)} /> : null}
            {page === "multiplayer" ? <MultiplayerPage /> : null}
            {page === "downloads" ? <DownloadsPage model={downloadTasks} onNavigate={navigate} /> : null}
            {page === "accounts" ? <AccountsPage /> : null}
            {page === "settings" ? (
              <SettingsPage
                focusAssistant={assistantSettingsFocus?.visit === visit ? assistantSettingsFocus.tick : 0}
                onOpenAssistant={lumen.configured ? () => lumen.openLumen() : undefined}
              />
            ) : null}
          </PageErrorBoundary>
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
            items={paletteItems}
          />
          <FirstRunTour
            reopen={tourRequested}
            onDismissed={() => setTourRequested(false)}
            onSetUpLumen={() => {
              setAssistantSettingsFocus(current => ({
                tick: (current?.tick ?? 0) + 1,
                visit: page === "settings" ? visit : visit + 1,
              }));
              navigate("settings");
            }}
          />
        </>
      ) : null}
      {lumen.configured ? (
        <AssistantDialog
          open={lumen.open}
          onOpenChange={(next) => { if (!next) lumen.closeLumen(); }}
          onConfigure={() => {
            lumen.closeLumen();
            setAssistantSettingsFocus((current) => ({
              tick: (current?.tick ?? 0) + 1,
              visit: page === "settings" ? visit : visit + 1,
            }));
            navigate("settings");
          }}
          onMutated={reload}
          wakeRequest={lumen.wakeRequest}
          onConsumeWake={lumen.consumeWakeRequest}
        />
      ) : null}
      {droppedPackPath ? (
        <CreateInstanceDialog
          open
          onOpenChange={(open) => { if (!open) setDroppedPackPath(null); }}
          initialMode="import"
          initialPackPath={droppedPackPath}
          onDownloads={() => navigate("downloads", 1)}
          onInstalled={async (versionId, instanceId) => {
            await reload();
            if (instanceId) selectInstance(instanceId);
            else selectVersion(versionId);
            setDroppedPackPath(null);
          }}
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
              <AppShell />
            </LumenProvider>
          </LauncherUpdateProvider>
        </ConfirmProvider>
      </ToastProvider>
    </AppProviders>
  );
}
