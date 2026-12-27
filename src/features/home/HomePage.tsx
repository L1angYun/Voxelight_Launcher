import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, FolderInput, FolderOpen, Plus, RotateCcw, Upload, UserRound } from "lucide-react";
import { assistantTarget } from "../../lib/assistantTarget";
import { command } from "../../lib/launcher";
import { gameFolderHolding, homeInstance, sameGameFolderPath } from "../../lib/gameFolders";
import { useDefaultSkin } from "../../lib/defaultSkin";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { copyText } from "../../lib/clipboard";
import { useToast } from "../../components/ui/ToastProvider";
import { useAppearance } from "../../app/AppearanceProvider";
import { LiteIsland } from "../../components/ui/LiteIsland";
import { useLumen } from "../../app/controller/LumenProvider";
import { useOverture } from "../../visual/overture/OvertureProvider";
import { gateOpensInMs } from "../../components/world/launchStage";
import { CharacterCanvas, type CharacterAnimation } from "../../visual/character/CharacterCanvas";
import { Button, IconButton } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/Feedback";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { StatusMark } from "../../components/ui/StatusMark";
import { PlayerAvatar } from "../../components/PlayerAvatar";
import { InstanceIcon } from "../../components/InstanceIcon";
import { InstanceSwitcher, useInstanceSwitcher, type PopupPlacement } from "../../components/InstanceSwitcher";
import { AccountPopover } from "../../app/topbar/AccountPopover";
import { useEverOpened } from "../../components/ui/useEverOpened";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { CreateInstanceDialog } from "../library/CreateInstanceDialog";
import { LauncherImportDialog } from "../library/LauncherSources";
import { folderDisplayName } from "../library/useLibraryInstances";
import { diagnosisText } from "../library/diagnosis";
import type { Diagnosis } from "../library/types";
import { PatchedLwjglLearnMore, usePatchedLwjgl } from "../lwjgl/PatchedLwjgl";
import { patchedLwjglFailure } from "../lwjgl/patchedLwjglNotice";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { LaunchLights } from "./LaunchLights";
import { LaunchConsole } from "./LaunchConsole";
import { QuickPlay, type QuickPlayTarget } from "./QuickPlay";
import { HomeHotbar } from "./HomeHotbar";
import { HomeWeather } from "./HomeWeather";
import { HomeAnimationSelector } from "./HomeAnimationSelector";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { useIntroStage } from "../../components/world/introStage";
import { WORLD_ISLAND_TOP_EVENT, type WorldIslandTopDetail } from "../../components/world/islandAnchor";
import { interruptWorldGlyph, requestWorldGlyph, resolveGlyphFamily } from "../../components/world/glyphConstellation";
import { instanceSummary, instanceVersionLine } from "./instanceSummary";
import { useInstanceGameVersion } from "../../lib/useInstanceGameVersion";
import { useAddGameFolder } from "./useAddGameFolder";
import { useJellyControl } from "./useJellyControl";
import "./home.css";

/**
 * A text swap that keeps the outgoing title during its 80 ms fade, so a switch
 * never shows a one-frame hole in the display line.
 */
function useTitleSwap(value: string, instant = false) {
  const [swap, setSwap] = useState<{ current: string; previous?: string }>({ current: value });
  const readyAt = useRef(0);
  useLayoutEffect(() => {
    if (instant) {
      readyAt.current = 0;
      setSwap({ current: value });
      return;
    }
    if (value === swap.current) return;
    // A title still fading in cannot yet leave at full opacity. Keep only
    // the latest request until the delay and entrance in home.css finish.
    const start = () => {
      readyAt.current = performance.now() + (MOTION.duration.exit / 2 + MOTION.duration.content) * 1000;
      setSwap({ current: value, previous: swap.current });
    };
    const wait = readyAt.current - performance.now();
    if (wait <= 0) return start();
    const pending = setTimeout(start, wait);
    return () => clearTimeout(pending);
  }, [instant, value, swap.current]);

  useLayoutEffect(() => {
    if (swap.previous === undefined) return;
    const timer = setTimeout(() => setSwap({ current: swap.current }), MOTION.duration.slow * 1000 + 40);
    return () => clearTimeout(timer);
  }, [swap.current, swap.previous]);
  return swap;
}

/** The details that came with the instance shown now; a detail that loads later marks nothing. */
function useChangedDetails(id: string | undefined, details: readonly string[]): readonly string[] {
  const shown = useRef<{ id: string | undefined; details: readonly string[]; changed: readonly string[] }>({ id, details, changed: [] });
  const last = shown.current;
  if (last.id !== id) {
    shown.current = { id, details, changed: last.id ? details.filter((detail) => !last.details.includes(detail)) : [] };
  } else if (last.details !== details) {
    shown.current = { ...last, details };
  }
  return shown.current.changed;
}

export function HomePage({
  returning = false,
  showLaunchLights = false,
  onCommitted,
  onDownloads,
  onOpenAccounts,
  onOpenLibrary,
  onOpenInstance,
  onChooseWeatherPlace,
}: {
  returning?: boolean;
  showLaunchLights?: boolean;
  onCommitted?: () => void;
  onDownloads?: () => void;
  onOpenAccounts?: () => void;
  onOpenLibrary?: () => void;
  onOpenInstance?: (instanceId: string, tab?: "logs", report?: boolean) => void;
  onChooseWeatherPlace?: () => void;
}) {
  const { t } = useTranslation();
  const {
    data,
    config,
    activeAccount,
    accountAppearance,
    selectedInstance,
    selectedRunningGame,
    running: runningGames,
    progress,
    failedLaunch,
    preparingInstanceId,
    preparing,
    startingAgain,
    busy,
    gamePid,
    lastLaunchedGameId,
    selectedGamePid,
    selectInstance,
    watchSelection,
    launch,
    launchMultiplayer,
    stop,
    cancelPreparation,
    run,
    reload,
    refresh,
    notice,
    dismissNotice,
    logs,
  } = useLauncher();
  const { effects } = useAppearance();
  const { tier, sceneStatic: staticScene } = useMotionTier();
  const lumen = useLumen();
  const { notify } = useToast();
  const intro = useIntroStage();
  const introHidden = intro.mode === "cold" && (intro.stage === "pending" || intro.stage === "word" || intro.stage === "world");
  useLayoutEffect(() => {
    onCommitted?.();
  }, [onCommitted]);
  const { play } = useOverture();
  const [createOpen, setCreateOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [launcherOpen, setLauncherOpen] = useState(false);
  const createMounted = useEverOpened(createOpen);
  const importMounted = useEverOpened(importOpen);
  const launcherMounted = useEverOpened(launcherOpen);
  const [launchRequested, setLaunchRequested] = useState(false);
  const addGameFolder = useAddGameFolder();
  const [manualAnimation, setManualAnimation] = useState<CharacterAnimation | null>(null);
  const [charAreaHovered, setCharAreaHovered] = useState(false);
  const [headPointer, setHeadPointer] = useState<{ x: number; y: number } | null>(null);
  const homeRef = useRef<HTMLDivElement>(null);
  const characterAreaRef = useRef<HTMLDivElement>(null);
  const characterRectRef = useRef<DOMRect | null>(null);
  const characterPanelRef = useRef<HTMLElement>(null);
  const animControlsRef = useRef<HTMLDivElement>(null);
  const layoutRef = useRef<HTMLDivElement>(null);
  const pickerRef = useRef<HTMLButtonElement>(null);
  const accountRef = useRef<HTMLButtonElement>(null);
  const [accountOpen, setAccountOpen] = useState(false);
  const pickerLayer = useInstanceSwitcher(pickerRef, "above");
  const pickerJelly = useJellyControl<HTMLDivElement>(staticScene);
  const accountJelly = useJellyControl<HTMLDivElement>(staticScene);
  const pillHoveredRef = useRef(false);
  const pillSuppressUntilRef = useRef(performance.now() + 1000);
  const pillShowTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pillHideTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const clearPillTimers = () => {
    if (pillShowTimerRef.current !== null) { clearTimeout(pillShowTimerRef.current); pillShowTimerRef.current = null; }
    if (pillHideTimerRef.current !== null) { clearTimeout(pillHideTimerRef.current); pillHideTimerRef.current = null; }
  };
  const suppressPillFor = (ms = 1000) => {
    clearPillTimers();
    pillHoveredRef.current = false;
    setCharAreaHovered(false);
    pillSuppressUntilRef.current = Math.max(pillSuppressUntilRef.current, performance.now() + ms);
  };
  useEffect(() => () => clearPillTimers(), []);
  // Only the current instance's own game counts: after switching to another
  // instance while one runs, the console offers Launch for the new one.
  const running = Boolean(selectedRunningGame || selectedGamePid);
  const runningInstanceIds = useMemo(() => {
    const ids = new Set<string>();
    for (const game of runningGames) {
      if (game.instanceId) ids.add(game.instanceId);
      else if (game.versionId) {
        for (const inst of data.instances) {
          if (inst.versionId === game.versionId) ids.add(inst.id);
        }
      }
    }
    return ids;
  }, [runningGames, data.instances]);
  const anyRunning = running || runningGames.length > 0 || Boolean(gamePid);
  const launchActive = anyRunning || preparing;
  const wasActive = useRef(launchActive);
  const previousGameId = useRef(lastLaunchedGameId);
  const previousIntroStage = useRef(intro.stage);
  // A running game gets the GPU: shortly after it starts, the character rests
  // and stops drawing. Another launch wakes it for that launch.
  const launching = preparing || launchRequested;
  const [characterResting, setCharacterResting] = useState(anyRunning && !launching);
  const resting = characterResting && anyRunning && !launching;

  useEffect(() => {
    if (intro.stage !== "off") {
      clearPillTimers();
      pillHoveredRef.current = false;
      setCharAreaHovered(false);
    } else if (previousIntroStage.current !== "off") {
      suppressPillFor(1000);
    }
    previousIntroStage.current = intro.stage;
  }, [intro.stage]);

  useEffect(() => {
    const onFocus = () => suppressPillFor(1000);
    const onVisibility = () => { if (!document.hidden) suppressPillFor(1000); };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, []);

  useEffect(() => {
    // The overture remembers cue IDs across launches, and the OS can reuse a PID.
    if (lastLaunchedGameId && previousGameId.current !== lastLaunchedGameId) {
      const staged = showLaunchLights && document.hasFocus();
      play({ id: `game-launched-${lastLaunchedGameId}`, kind: "game-launched", soundDelayMs: staged ? gateOpensInMs() : 0 });
    }
    previousGameId.current = lastLaunchedGameId;
    if (wasActive.current && !launchActive) suppressPillFor(1000);
    wasActive.current = launchActive;
  }, [lastLaunchedGameId, launchActive, play, showLaunchLights]);

  useEffect(() => {
    if (!anyRunning || launching) { setCharacterResting(false); return; }
    if (characterResting) return;
    const timer = setTimeout(() => setCharacterResting(true), MOTION.delay.characterIdleMs);
    return () => clearTimeout(timer);
  }, [anyRunning, launching, characterResting]);

  useLayoutEffect(() => {
    let active = true;
    const publishAnchor = () => {
      if (!active) return;
      window.dispatchEvent(new Event("vx:world-anchor"));
      characterRectRef.current = characterAreaRef.current?.getBoundingClientRect() ?? null;
    };
    publishAnchor();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(publishAnchor);
    if (layoutRef.current) observer?.observe(layoutRef.current);
    if (!observer) window.addEventListener("resize", publishAnchor);
    return () => {
      active = false;
      observer?.disconnect();
      window.removeEventListener("resize", publishAnchor);
    };
  }, [data.instances.length > 1, activeAccount?.type]);

  // The island publishes its projected top centre; the character's feet sit on
  // it. Convert the viewport point into this column's coordinates once and let
  // CSS place the panel, so a resize or a re-projected island keeps the feet
  // planted without a fixed pixel offset in the component.
  useLayoutEffect(() => {
    const last = { x: Number.NaN, y: Number.NaN };
    const apply = (x: number, y: number) => {
      const root = homeRef.current, area = characterAreaRef.current;
      if (!root || !area || !Number.isFinite(x) || !Number.isFinite(y)) return;
      const rect = area.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const localX = x - rect.left, localY = y - rect.top;
      if (Math.abs(localX - last.x) < .25 && Math.abs(localY - last.y) < .25) return;
      last.x = localX; last.y = localY;
      root.style.setProperty("--home-feet-x", `${localX.toFixed(2)}px`);
      root.style.setProperty("--home-feet-y", `${localY.toFixed(2)}px`);
    };
    const readPublished = () => {
      const host = document.querySelector<HTMLElement>(".world-scene");
      apply(Number(host?.dataset.worldIslandTopX), Number(host?.dataset.worldIslandTopY));
    };
    const onIslandTop = (event: Event) => {
      const detail = (event as CustomEvent<WorldIslandTopDetail | undefined>).detail;
      if (detail) apply(detail.x, detail.y);
    };
    readPublished();
    window.addEventListener(WORLD_ISLAND_TOP_EVENT, onIslandTop);
    window.addEventListener("vx:world-anchor", readPublished);
    window.addEventListener("resize", readPublished);
    return () => {
      window.removeEventListener(WORLD_ISLAND_TOP_EVENT, onIslandTop);
      window.removeEventListener("vx:world-anchor", readPublished);
      window.removeEventListener("resize", readPublished);
    };
  }, []);

  const activeFolder = config.gameFolders.find(folder => sameGameFolderPath(folder.path, config.gameDirectory));
  const disconnected = activeFolder?.available === false;
  const currentInstance = homeInstance(config, data.instances, selectedInstance);
  const currentGameVersion = useInstanceGameVersion(currentInstance);
  const currentVersion = useMemo(
    () => data.installedVersions.find((version) => version.id === currentInstance?.versionId),
    [currentInstance?.versionId, data.installedVersions],
  );

  const onlineAccount =
    activeAccount?.type === "microsoft" || activeAccount?.type === "authlib";
  const {
    skin: defaultSkin,
    loading: defaultLoading,
    error: defaultError,
    refresh: refreshDefault,
  } = useDefaultSkin(
    data.config.defaultSkin,
    currentInstance?.versionId ?? "",
    !onlineAccount,
  );

  const previewUnavailable = onlineAccount
    ? !accountAppearance.skinUrl
    : !defaultSkin.dataUrl;
  const previewLoading = onlineAccount
    ? accountAppearance.loading
    : defaultLoading;
  const previewError = onlineAccount
    ? Boolean(accountAppearance.error || accountAppearance.errorCode)
    : Boolean(defaultError);
  const retryPreview = onlineAccount
    ? accountAppearance.refresh
    : refreshDefault;

  useEffect(() => {
    if (currentInstance && !selectedInstance)
      selectInstance(currentInstance.id);
  }, [currentInstance, selectInstance, selectedInstance]);

  const dismissPicker = pickerLayer.dismiss;
  useEffect(() => {
    if (!currentInstance && pickerLayer.open) dismissPicker();
  }, [currentInstance, dismissPicker, pickerLayer.open]);

  const versionLabel = currentInstance?.versionId ?? "";
  const javaLabel = currentVersion?.javaMajor
    ? t("home:javaVersion", { major: currentVersion.javaMajor })
    : t("home:javaUnknown");

  const previewLabel = onlineAccount
    ? t("home:accountPreview", { username: activeAccount?.username })
    : t("home:defaultPreview");

  const preparingHere = preparing && (!preparingInstanceId || preparingInstanceId === currentInstance?.id);
  const currentProgress = preparingHere && progress?.versionId === currentInstance?.versionId ? progress : null;
  let otherPreparation: string | undefined;
  if (preparing && !preparingHere) {
    const owner = data.instances.find(item => item.id === preparingInstanceId);
    otherPreparation = owner ? t("library:startingStrip", { name: owner.name }) : t("shell:operations.game.prepare");
  }

  // A launch walks, and the first moments of its game too, so the start changes nothing on screen.
  const currentAnimation: CharacterAnimation =
    resting ? "idle" : launchActive || launchRequested ? "walk" : manualAnimation ?? "idle";

  function onPillZonePointerMove() {
    if (intro.stage !== "off" || anyRunning || preparing || staticScene) return;
    if (performance.now() < pillSuppressUntilRef.current) return;
    pillHoveredRef.current = true;
    if (pillHideTimerRef.current !== null) {
      clearTimeout(pillHideTimerRef.current);
      pillHideTimerRef.current = null;
    }
    if (!charAreaHovered && pillShowTimerRef.current === null) {
      pillShowTimerRef.current = setTimeout(() => {
        pillShowTimerRef.current = null;
        if (pillHoveredRef.current) setCharAreaHovered(true);
      }, 120);
    }
  }

  function onPillZonePointerLeave(e: ReactPointerEvent<HTMLElement>) {
    const related = e.relatedTarget;
    if (related instanceof Node && (characterPanelRef.current?.contains(related) || animControlsRef.current?.contains(related))) {
      return;
    }
    pillHoveredRef.current = false;
    if (pillShowTimerRef.current !== null) {
      clearTimeout(pillShowTimerRef.current);
      pillShowTimerRef.current = null;
    }
    if (pillHideTimerRef.current === null) {
      pillHideTimerRef.current = setTimeout(() => {
        pillHideTimerRef.current = null;
        if (!pillHoveredRef.current) setCharAreaHovered(false);
      }, 400);
    }
  }

  function refreshCharacterRect() {
    characterRectRef.current = characterAreaRef.current?.getBoundingClientRect() ?? null;
  }

  function onCharPointerMove(e: ReactPointerEvent<HTMLDivElement>) {
    if (staticScene || anyRunning) return;
    // No layout reads on the pointer path: the rect is cached on enter and on
    // resize, so head tracking never forces a synchronous layout per move.
    const rect = characterRectRef.current;
    if (!rect) return;
    setHeadPointer({
      x: ((e.clientX - rect.left) / rect.width) * 2 - 1,
      y: ((e.clientY - rect.top) / rect.height) * 2 - 1,
    });
  }

  const canAnimateSelection = !launchActive && !launchRequested && effects === "full" && !staticScene
    && tier === "full" && intro.stage === "off" && !(config.customBackground && config.backgroundWorld === false);
  const pendingSelection = useRef<{ id: string; direction: -1 | 1; isCurrent: () => boolean } | null>(null);

  function chooseInstanceFromPicker(id?: string) {
    pendingSelection.current = null;
    selectInstance(id);
    if (!canAnimateSelection || !id || !currentInstance || id === currentInstance.id) return;
    // The hotbar moves the selected slot to the front. Keep both pickers on
    // the same stable order so going back reverses the sweep.
    const from = data.instances.findIndex(item => item.id === currentInstance.id);
    const to = data.instances.findIndex(item => item.id === id);
    if (from < 0 || to < 0) return;
    pendingSelection.current = { id, direction: to > from ? 1 : -1, isCurrent: watchSelection() };
  }

  // Only a committed picker choice owns a transition. Startup selection,
  // imports and a superseding selection elsewhere never replay a stale pick.
  useEffect(() => {
    const pending = pendingSelection.current;
    if (!pending) return;
    pendingSelection.current = null;
    if (canAnimateSelection && pending.isCurrent() && selectedInstance?.id === pending.id && currentInstance?.id === pending.id) {
      requestWorldGlyph(resolveGlyphFamily(currentInstance), pending.direction);
    }
  }, [canAnimateSelection, currentInstance, selectedInstance]);

  function installed(_versionId: string, instanceId?: string) {
    play({
      id: `instance-installed-${instanceId ?? Date.now()}`,
      kind: "instance-installed",
    });
  }

  async function beginLaunch(destination?: QuickPlayTarget) {
    if (destination && currentInstance?.id !== destination.instanceId) return;
    if (crashNotice) closeCrash();
    interruptWorldGlyph();
    setLaunchRequested(true);
    try {
      if (destination?.kind === "server") await launchMultiplayer(destination.instanceId, destination.address);
      else if (destination?.kind === "world") await launch(destination.instanceId, destination);
      else await launch();
    } finally {
      setLaunchRequested(false);
    }
  }

  const characterFallback = previewUnavailable ? (
    <div className="vx-character-placeholder" data-loading={previewLoading || undefined}>
      <UserRound size={40} strokeWidth={1.3} />
      <strong role="status">
        {previewLoading
          ? t(onlineAccount ? "home:previewLoading" : "home:defaultPreviewLoading")
          : previewError
            ? onlineAccount
              ? t("home:previewUnavailable")
              : t("home:defaultPreviewUnavailable")
            : onlineAccount
              ? t("home:previewEmpty")
              : t("home:defaultPreviewEmpty")}
      </strong>
      {!previewLoading ? (
        <Button variant="secondary" size="md" onClick={retryPreview}>
          {onlineAccount
            ? t("home:retryAppearance")
            : t("home:retryDefaultPreview")}
        </Button>
      ) : null}
    </div>
  ) : undefined;

  const title = currentInstance?.name ?? t("home:title");
  const titleSwap = useTitleSwap(title, tier === "none");
  const stageTitle = currentInstance?.name ?? (versionLabel || t("home:title"));
  const metaTokens = useMemo(
    () => (currentInstance ? [...instanceSummary(currentInstance, t, currentGameVersion), javaLabel] : []),
    [currentInstance, currentGameVersion, javaLabel, t],
  );
  const changedDetails = useChangedDetails(currentInstance?.id, metaTokens);
  const stageState = running
    ? "running"
    : preparingHere
      ? "preparing"
      : currentInstance
        ? "ready"
        : "empty";
  const folderEmpty = !currentInstance && config.gameFolders.length > 1;
  const emptyTitle = disconnected ? t("library:driveDisconnected") : folderEmpty ? t("home:emptyFolder") : t("home:emptyTitle");
  const emptyBody = disconnected ? t("library:driveHint") : folderEmpty ? undefined : t("home:emptyBody");
  // The status sentence belongs in the empty state's description, above its
  // actions, not as a separate line below three buttons.
  const emptyDescription = disconnected ? emptyBody : [emptyBody, t("home:nothingWillLaunch")].filter(Boolean).join(" ");

  // Named as the Library names it ("Official launcher folder"), never as a raw path.
  const folderName = activeFolder ? folderDisplayName(activeFolder.path, activeFolder.label, t) : config.gameDirectory;
  const instanceLine = currentInstance ? instanceVersionLine(currentInstance, t, currentGameVersion) : "";
  const renewalNeeded = activeAccount?.expiresAt != null && activeAccount.expiresAt * 1000 <= Date.now();
  const accountType = activeAccount
    ? t(`home:accountType.${activeAccount.type}`, { defaultValue: t("home:accountType.unknown") })
    : t("home:signIn");
  const accountLabel = activeAccount
    ? t("home:launchAs", { name: activeAccount.username })
    : t("home:signIn");
  const effectiveMemoryMode = currentInstance?.memoryMode
    ?? (currentInstance?.maxMemoryMb != null ? "manual" : config.memoryMode);
  const effectiveMaxMemory = currentInstance?.maxMemoryMb ?? config.maxMemoryMb;
  const memoryStatus = effectiveMemoryMode === "auto" || !effectiveMaxMemory
    ? t("library:preflight.memoryAuto")
    : t("library:workspace.gbValue", { value: Math.round((effectiveMaxMemory / 1024) * 10) / 10 });
  // The dock's top line already names Java, so a running game's line says
  // only the memory it was given.
  const runningStatus = <span>{t("library:preflight.memory")} {memoryStatus}</span>;

  const otherRunning = useMemo(() => {
    if (running || preparing) return undefined;
    const game = runningGames.find(item => item.instanceId && item.instanceId !== currentInstance?.id);
    if (!game?.instanceId) return undefined;
    return { id: game.instanceId, gameDirectory: game.gameDirectory };
  }, [currentInstance?.id, data.instances, preparing, running, runningGames]);

  // The card does not name the game, so it shows only a crash of the instance in
  // the dock; any other crash keeps its named notification.
  const crashNotice = notice?.code === "game.crashed" && currentInstance
    && notice.params?.instanceId === currentInstance.id ? notice : null;
  const exitedCode = !crashNotice && notice
    && (notice.code === "game.exited" || notice.code === "game.exitedNamed")
    && notice.params?.requestedStop !== true
    ? String(notice.params?.code ?? "—")
    : null;
  const logText = logs.map(entry => {
    const output = entry.output;
    const text = output ? [
      output.skipped ? t("home:outputSkipped", { lines: output.skipped }) : "",
      output.pageFailed || output.fileFailed || output.truncated ? t("home:outputIncomplete") : "",
    ].filter(Boolean).join(" ") : entry.message;
    return `[${entry.level}] ${text}`;
  }).join("\n");
  // The launcher's own exit line repeats the title and is not translated.
  const firstError = [...logs].reverse()
    .find(entry => !/^Minecraft PID \d+ /.test(entry.message)
      && (/error|fatal/i.test(entry.level) || /\/(ERROR|FATAL)\]/i.test(entry.message)))?.message;
  // A failed patched LWJGL load can end the game without an exit code.
  const noticeCode = String(notice?.params?.code ?? "—");
  const crashParam = (key: string) => {
    const value = crashNotice?.params?.[key];
    return typeof value === "string" && value ? value : undefined;
  };
  const crashInstanceId = crashParam("instanceId");
  // The game stopped while its graphics library loaded: a timing fault, so a new start usually works.
  const graphicsRace = crashParam("hint") === "graphicsLibraryRace";
  // Voxelight's patched lwjgl.dll did not load. When the launcher saved that,
  // the next start of this instance uses the original file.
  const lwjglFailure = patchedLwjglFailure(crashNotice);
  // The launcher's own rules name the mod, file or setting without Lumen. Until
  // they answer, and when they are not sure, the card shows the last error.
  const [crashCause, setCrashCause] = useState<Diagnosis | null>(null);
  const crashVersionId = crashNotice && !graphicsRace && !lwjglFailure ? currentInstance?.versionId : undefined;
  useEffect(() => {
    setCrashCause(null);
    if (!crashVersionId) return;
    let current = true;
    command<Diagnosis | null>("diagnose_instance", { versionId: crashVersionId, instanceId: crashInstanceId })
      .then(answer => { if (current && answer?.finding) setCrashCause(answer); }, () => {});
    return () => { current = false; };
  }, [crashNotice, crashVersionId, crashInstanceId]);
  const crashText = crashCause && {
    title: diagnosisText(crashCause, "title", t),
    step: diagnosisText(crashCause, "firstSuggestion", t),
  };
  // "Delete this file" needs the file: some texts leave the name to the reason, which has no room here.
  const { subject: crashSubject = "", file: crashFile } = crashCause?.finding ?? {};
  const crashTarget = crashText && !crashText.title.includes(crashSubject) && !crashText.step.includes(crashSubject)
    ? crashFile ?? crashSubject : undefined;
  const canStartAgain = (graphicsRace || lwjglFailure?.persisted === true) && !anyRunning && !preparing;
  // The one-time note that this start used the patched lwjgl.dll, for the
  // instance in the dock; a crash card of that instance comes first. The
  // notice bridge records where the note was shown; once it went to a toast,
  // the card stays away.
  const patchedLwjgl = usePatchedLwjgl();
  const lwjglNote = !crashNotice && currentInstance && patchedLwjgl.firstUse?.shown !== "toast"
    && patchedLwjgl.firstUse?.instanceId === currentInstance.id ? patchedLwjgl.firstUse : null;

  function openLogs() {
    if (currentInstance && onOpenInstance) onOpenInstance(currentInstance.id, "logs");
  }

  /** Opens an instance's details; one from another game folder opens that folder first. */
  async function showInstance(id: string, gameDirectory?: string, crashReport = false) {
    if (!data.instances.some((item) => item.id === id)) {
      const path = gameFolderHolding(config, gameDirectory);
      const opened = path !== undefined && await run("folder.open", async () => {
        await command("set_active_game_folder", { path });
        await reload();
        return true;
      });
      if (!opened) {
        if (path === undefined) onOpenLibrary?.();
        return;
      }
    }
    if (crashReport) onOpenInstance?.(id, "logs", true);
    else onOpenInstance?.(id);
  }

  async function copyLog() {
    const copied = await copyText(logText);
    notify({ id: "log-copied", message: t(copied ? "home:logCopied" : "common:errorPanel.copyFailed"), kind: copied ? "success" : "error" });
  }

  // The dock sits at the bottom of Home, so its panels open upward.
  const accountPlacement: PopupPlacement = "above";
  const accountSlot = (
    <>
      <div ref={accountJelly.ref} className="vx-jelly-control vx-home__account-wrap" {...accountJelly.handlers}>
        <GlassSurface variant="control" className="vx-home__account-glass">
          <button
            ref={accountRef}
            type="button"
            className="vx-home__account"
            data-home-account
            aria-haspopup="dialog"
            aria-expanded={accountOpen}
            data-opens={accountPlacement === "above" ? "up" : "down"}
            aria-controls={accountOpen ? "home-account-popover" : undefined}
            aria-label={accountLabel}
            title={accountLabel}
            onClick={() => setAccountOpen(value => !value)}
          >
            {activeAccount ? (
              <PlayerAvatar username={activeAccount.username} skinUrl={accountAppearance?.skinUrl} size={24} />
            ) : (
              <span className="vx-home__account-avatar" aria-hidden="true"><UserRound size={16} /></span>
            )}
            <span className="vx-home__account-name">{activeAccount?.username ?? t("home:noAccount")}</span>
            <span className="vx-home__account-type" title={accountType}>{accountType}</span>
            {renewalNeeded ? (
              <span className="vx-home__account-renew">
                <StatusMark state="warn" size="sm" />
                <span>{t("shell:topbar.signInAgain")}</span>
              </span>
            ) : null}
            <ChevronDown size={16} className="vx-home__account-chevron vx-disclosure-chevron" aria-hidden="true" />
          </button>
        </GlassSurface>
      </div>
      <AccountPopover
        anchorRef={accountRef}
        open={accountOpen}
        onOpenChange={setAccountOpen}
        id="home-account-popover"
        placement={accountPlacement}
        align="start"
        onManage={() => { setAccountOpen(false); onOpenAccounts?.(); }}
        renewalNeeded={renewalNeeded}
      />
    </>
  );

  const pickerSlot = (
    <div className="vx-home__picker-row">
      <div ref={pickerJelly.ref} className="vx-jelly-control vx-home__picker-wrap" {...pickerJelly.handlers}>
        <GlassSurface variant="control" className="vx-home__picker-glass">
          <button
            ref={pickerRef}
            type="button"
            className="vx-home__picker"
            data-home-picker
            aria-haspopup="dialog"
            aria-expanded={pickerLayer.open}
            data-opens={pickerLayer.opens}
            aria-controls={pickerLayer.open ? pickerLayer.id : undefined}
            aria-label={`${currentInstance?.name ?? t("home:instance")}, ${instanceLine}`}
            title={t("home:switchInstance")}
            aria-disabled={preparing || undefined}
            onClick={() => {
              if (preparing) return;
              if (!pickerLayer.open) interruptWorldGlyph();
              pickerLayer.toggle();
            }}
          >
            {currentInstance ? (
              <span className="vx-home__picker-icon" aria-hidden="true">
                <InstanceIcon instance={currentInstance} />
              </span>
            ) : null}
            <span className="vx-home__picker-label">{instanceLine}</span>
            <ChevronDown size={16} className="vx-disclosure-chevron" aria-hidden="true" />
          </button>
        </GlassSurface>
      </div>
      <GlassSurface variant="control" className="vx-home__folder">
        <IconButton
          size="md"
          label={t("home:openFolder")}
          icon={<FolderOpen size={16} />}
          onClick={() => void run("folder.open", () => command("open_folder", currentInstance
            ? { kind: "instance", instanceId: currentInstance.id }
            : { kind: "game" }))}
        />
      </GlassSurface>
    </div>
  );

  function focusLaunchAction() {
    // The console keeps the outgoing action inert during the phase transition.
    homeRef.current?.querySelector<HTMLElement>("[data-launch-content]:not([inert]) [data-launch-action]")
      ?.focus({ preventScroll: true });
  }

  function closeCrash() {
    dismissNotice();
    focusLaunchAction();
  }

  function closeLwjglNote() {
    patchedLwjgl.closeFirstUse();
    focusLaunchAction();
  }

  // The collapse plays the card's way in and out, so the dock never jumps; a
  // crash that follows the note dissolves into its place.
  const dockCard = crashNotice ? "crash" : lwjglNote ? "lwjgl" : null;
  const noticeSlot = <Collapse open={dockCard !== null}><SizeGlide swapKey={dockCard ?? "none"}>{crashNotice ? (
    <div className="vx-home__dock-notice-slot"><Notice
      tone="danger"
      live="alert"
      className="vx-home__dock-notice"
      title={t("home:crashed", { code: noticeCode })}
      onDismiss={closeCrash}
      dismissLabel={t("home:dismissCrash")}
      actions={(
        <>
          {canStartAgain ? (
            <Button size="sm" variant="secondary" onClick={() => void beginLaunch()}>{t("home:startAgain")}</Button>
          ) : null}
          {onOpenInstance && crashInstanceId ? (
            <Button size="sm" variant="secondary" onClick={() => void showInstance(crashInstanceId, crashParam("gameDirectory"), true)}>{t("home:openCrashReport")}</Button>
          ) : null}
          <Button size="sm" variant="ghost" onClick={() => void copyLog()}>{t("home:copyLog")}</Button>
          {lumen.configured ? (
            <Button size="sm" variant="ghost" onClick={() => lumen.openLumen({
              instanceId: crashInstanceId,
              instanceName: data.instances.find(item => item.id === crashInstanceId)?.name ?? crashParam("name"),
              prompt: t("home:crashPrompt", { name: assistantTarget(crashInstanceId), code: noticeCode }),
            })}>{t("home:askLumen")}</Button>
          ) : null}
        </>
      )}
    >
      {lwjglFailure ? (
        <span>{t(lwjglFailure.persisted ? "home:crashPatchedLwjglKept" : "home:crashPatchedLwjglNotKept")} <PatchedLwjglLearnMore /></span>
      ) : (
        <SizeGlide swapKey={crashText ? "cause" : "log"}>
          {crashText ? <span className="vx-home__crash-cause">{crashText.title}</span> : null}
          {crashTarget ? <span className="vx-home__crash-target">{crashTarget}</span> : null}
          <span className="vx-home__crash-line">{crashText ? crashText.step
            : graphicsRace ? t("home:crashGraphicsRace") : firstError ?? t("home:crashBody")}</span>
        </SizeGlide>
      )}
    </Notice></div>
  ) : lwjglNote ? (
    <div className="vx-home__dock-notice-slot"><Notice
      tone="info"
      live="status"
      className="vx-home__dock-notice"
      title={t("home:patchedLwjglTitle")}
      onDismiss={closeLwjglNote}
      dismissLabel={t("home:dismissPatchedLwjgl")}
    >
      {t("home:patchedLwjglBody")} <PatchedLwjglLearnMore />
    </Notice></div>
  ) : null}</SizeGlide></Collapse>;

  return (
    <div
      className="vx-home"
      ref={homeRef}
      data-effects={effects}
      data-motion={staticScene ? "reduced" : "full"}
      data-motion-tier={tier}
      data-returning={returning}
      data-state={stageState}
    >
      {!staticScene && !introHidden && !anyRunning && !preparing && !launchRequested
        && !(config.customBackground && config.backgroundWorld === false) ? <HomeWeather onChoosePlace={onChooseWeatherPlace} /> : null}
      <div className="vx-home__layout" ref={layoutRef}>
        <section className="vx-home__stage" aria-labelledby="home-instance-title">
          <div className="vx-home__identity" data-picker-open={pickerLayer.open || accountOpen} data-no-world-hover
            inert={introHidden || undefined}>
            <h1 id="home-instance-title" className="vx-home__console-name" title={title}>
              <span key={titleSwap.current} className="vx-home__title-swap" data-swap={titleSwap.previous ? "true" : undefined}>
                {titleSwap.previous ? (
                  <span className="vx-home__title-line" data-swap="out" aria-hidden="true">{titleSwap.previous}</span>
                ) : null}
                <span className="vx-home__title-line" data-swap="in">{titleSwap.current}</span>
              </span>
            </h1>
          </div>

          <div className="vx-home__dock-wrap vx-home__console-wrap" data-no-world-hover inert={introHidden || undefined}>
            {currentInstance ? (
              <GlassSurface variant="bar" container className="vx-home__dock" data-home-dock>
                <div className="vx-home__dock-inner">
                  {noticeSlot}
                  <LaunchConsole
                    instance={currentInstance}
                    runningGame={selectedRunningGame}
                    onLaunch={beginLaunch}
                    quickPlay={<QuickPlay
                      key={JSON.stringify([currentInstance.id, currentInstance.versionId, currentInstance.gameDirectory,
                        currentInstance.gameFolder, config.gameDirectory, config.versionIsolation])}
                      instance={currentInstance}
                      onPlay={beginLaunch}
                    />}
                    onStop={stop}
                    onCancel={cancelPreparation}
                    onOpenLogs={onOpenInstance ? openLogs : undefined}
                    busy={busy}
                    preparing={preparingHere}
                    startingAgain={preparingHere && startingAgain}
                    otherPreparation={otherPreparation}
                    running={running}
                    progress={currentProgress}
                    checkAccount={activeAccount?.type !== "offline"}
                    failedStage={failedLaunch && failedLaunch.instanceId === currentInstance.id ? failedLaunch.stage : undefined}
                    exitedCode={exitedCode}
                    meta={metaTokens.length > 0 ? (
                      <ul className="vx-home__meta" aria-label={`${t("home:instance")} ${stageTitle}`}>
                        {metaTokens.map((token, index) => <li key={`${index}:${token}`} data-changed={changedDetails.includes(token) ? tier : undefined}>{token}</li>)}
                      </ul>
                    ) : undefined}
                    picker={pickerSlot}
                    account={accountSlot}
                    runningStatus={runningStatus}
                    otherRunning={otherRunning ? (
                      <div className="vx-launch-console__other-line" role="status">
                        <StatusMark state="running" size="sm" />
                        <span>{t("home:anotherRunning")}</span>
                        <Button size="sm" variant="ghost" onClick={() => void showInstance(otherRunning.id, otherRunning.gameDirectory)}>{t("home:show")}</Button>
                      </div>
                    ) : undefined}
                  />
                </div>
              </GlassSurface>
            ) : (
              <GlassSurface variant="bar" container className="vx-home__dock vx-home__dock--empty" data-home-dock>
                <div className="vx-home__dock-inner vx-home__dock-inner--empty">
                  <EmptyState
                    variant="inline"
                    className="vx-home__empty"
                    title={emptyTitle}
                    description={emptyDescription}
                    action={disconnected ? (
                      // Creating or importing would target the missing drive.
                      <div className="vx-home__empty-actions">
                        <Button variant="secondary" size="md" icon={<RotateCcw size={16} />} onClick={() => void run("bootstrap", reload)}>
                          {t("library:refresh")}
                        </Button>
                        <Button variant="ghost" size="sm" onClick={() => onOpenLibrary?.()}>
                          {t("home:openLibrary")}
                        </Button>
                      </div>
                    ) : (
                      <div className="vx-home__empty-actions">
                        <Button variant="primary" size="md" icon={<Plus size={16} />} onClick={() => setCreateOpen(true)}>
                          {t("home:createInstance")}
                        </Button>
                        <Button variant="secondary" size="sm" icon={<Upload size={16} />} onClick={() => setImportOpen(true)}>
                          {t("home:importPack")}
                        </Button>
                        {folderEmpty ? (
                          <Button variant="ghost" size="sm" onClick={() => onOpenLibrary?.()}>
                            {t("home:openLibrary")}
                          </Button>
                        ) : (
                          <Button variant="ghost" size="sm" icon={<FolderInput size={16} />} onClick={() => setLauncherOpen(true)}>
                            {t("home:importGame")}
                          </Button>
                        )}
                      </div>
                    )}
                  />
                </div>
              </GlassSurface>
            )}
          </div>
        </section>

        {/* §4.2: the hotbar slots come before the animation pill in focus order.
            The bar is absolutely positioned, so its DOM slot is free. */}
        <HomeHotbar
          instances={disconnected ? [] : data.instances}
          selectedId={currentInstance?.id}
          onSelect={chooseInstanceFromPicker}
          onCreate={() => setCreateOpen(true)}
          disabled={preparing || launchRequested}
          hidden={introHidden || !currentInstance}
        />

        <div
          className="vx-home__char-col"
          ref={characterAreaRef}
          onPointerEnter={refreshCharacterRect}
          onPointerLeave={() => { setHeadPointer(null); characterRectRef.current = null; }}
          onPointerMove={onCharPointerMove}
        >
          <span className="vx-home__island-seat" data-island-seat aria-hidden="true" />
          <section ref={characterPanelRef} className="vx-home__character-panel" aria-label={previewLabel}
            data-no-world-hover
            inert={introHidden || undefined}
            data-character-reveal={returning && tier !== "none" && !staticScene && !previewUnavailable ? "on" : "off"}
            onPointerMove={onPillZonePointerMove}
            onPointerLeave={onPillZonePointerLeave}>
            <div className="vx-home__character-orbit" aria-hidden="true">
              {effects === "lite" ? <LiteIsland /> : <span className="vx-home__character-floor" />}
              {showLaunchLights && currentInstance && !previewUnavailable && (
                <LaunchLights key={currentInstance.id} instanceId={currentInstance.id} requested={launchRequested} />
              )}
            </div>
            <span className="vx-home__feet" data-world-anchor aria-hidden="true" />
            {!previewUnavailable ? (
              <CharacterCanvas
                className="vx-home__character"
                skinUrl={onlineAccount ? accountAppearance.skinUrl : defaultSkin.dataUrl}
                capeUrl={onlineAccount ? accountAppearance.capeUrl : null}
                model={onlineAccount ? accountAppearance.model : defaultSkin.model}
                deferMs={returning && tier !== "none" && !staticScene ? MOTION.delay.characterMs : 0}
                paused={staticScene || resting}
                freeze={staticScene}
                keepWarm
                animation={currentAnimation}
                headPointer={anyRunning ? null : headPointer}
                spin={!staticScene && !preparing && !launchRequested}
                label={previewLabel}
              />
            ) : characterFallback}
            <div ref={animControlsRef} className="vx-home__animation-controls" data-no-world-hover
              inert={introHidden || undefined}
              onPointerMove={(event) => { event.stopPropagation(); onPillZonePointerMove(); }}
              onPointerLeave={(event) => { event.stopPropagation(); onPillZonePointerLeave(event); }}>
              <HomeAnimationSelector value={currentAnimation === "none" ? "idle" : currentAnimation}
                onChange={setManualAnimation} visible={charAreaHovered} disabled={anyRunning || preparing || staticScene} />
            </div>
          </section>
        </div>
      </div>

      <InstanceSwitcher
        layer={pickerLayer}
        instances={data.instances}
        selectedId={currentInstance?.id}
        runningIds={runningInstanceIds}
        folderName={folderName}
        folderPath={config.gameDirectory}
        disabled={preparing}
        onSelect={chooseInstanceFromPicker}
        onManageFolders={() => onOpenLibrary?.()}
        onViewDetails={(id) => onOpenInstance?.(id)}
        onCreate={() => setCreateOpen(true)}
      />

      {createMounted ? (
        <CreateInstanceDialog
          open={createOpen}
          onOpenChange={setCreateOpen}
          onInstalled={installed} onDownloads={onDownloads}
        />
      ) : null}
      {importMounted ? (
        <CreateInstanceDialog
          open={importOpen}
          onOpenChange={setImportOpen}
          onInstalled={installed} onDownloads={onDownloads}
          initialMode="import"
        />
      ) : null}
      {launcherMounted ? (
        <LauncherImportDialog
          open={launcherOpen}
          onOpenChange={setLauncherOpen}
          configuredFolders={
            config.gameFolders.length
              ? config.gameFolders.map((folder) => folder.path)
              : [config.gameDirectory]
          }
          activeFolder={config.gameDirectory}
          onAddGameFolder={(source) => addGameFolder(source, true)}
          onImported={async (result, isCurrent) => {
            await refresh();
            if (!isCurrent()) return;
            selectInstance(result.instance.id);
            installed(result.instance.versionId, result.instance.id);
            // With warnings the result view stays open: it is the only place the
            // skipped links or unsupported loader parts are explained.
            if (result.warnings.length === 0) setLauncherOpen(false);
          }}
        />
      ) : null}
    </div>
  );
}
