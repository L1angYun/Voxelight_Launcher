import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { FolderInput, Plus, Upload, UserRound } from "lucide-react";
import { command } from "../../lib/launcher";
import { useDefaultSkin } from "../../lib/defaultSkin";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useAppearance } from "../../app/AppearanceProvider";
import { useOverture } from "../../visual/overture/OvertureProvider";
import { CharacterCanvas, type CharacterAnimation } from "../../visual/character/CharacterCanvas";
import { Button } from "../../components/ui/Button";
import { CreateInstanceDialog } from "../library/CreateInstanceDialog";
import { LauncherImportDialog } from "../library/LauncherSources";
import { LaunchConsole } from "./LaunchConsole";
import { RecentInstances } from "./RecentInstances";
import { HomeAnimationSelector } from "./HomeAnimationSelector";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { useIntroStage } from "../../components/world/introStage";
import { interruptWorldGlyph, requestWorldGlyph, resolveGlyphFamily } from "../../components/world/glyphConstellation";
import { instanceSummary } from "./instanceSummary";
import { useInstanceGameVersion } from "./useInstanceGameVersion";
import { useAddGameFolder } from "./useAddGameFolder";
import "./home.css";

export function HomePage({ returning = false, onCommitted, onDownloads }: { returning?: boolean; onCommitted?: () => void; onDownloads?: () => void }) {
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
    preparing,
    busy,
    gamePid,
    selectInstance,
    launch,
    stop,
    cancelPreparation,
    run,
    reload,
  } = useLauncher();
  const { effects } = useAppearance();
  const { tier, sceneStatic: staticScene } = useMotionTier();
  const intro = useIntroStage();
  const introHidden = intro.mode === "cold" && (intro.stage === "pending" || intro.stage === "word" || intro.stage === "world");
  useLayoutEffect(() => {
    onCommitted?.();
  }, [onCommitted]);
  const { play } = useOverture();
  const [createOpen, setCreateOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [launcherOpen, setLauncherOpen] = useState(false);
  const [launchRequested, setLaunchRequested] = useState(false);
  const addGameFolder = useAddGameFolder();
  const [pickerOpen, setPickerOpen] = useState(false);
  const [manualAnimation, setManualAnimation] = useState<CharacterAnimation | null>(null);
  const [charAreaHovered, setCharAreaHovered] = useState(false);
  const [headPointer, setHeadPointer] = useState<{ x: number; y: number } | null>(null);
  const characterAreaRef = useRef<HTMLDivElement>(null);
  const characterPanelRef = useRef<HTMLElement>(null);
  const animControlsRef = useRef<HTMLDivElement>(null);
  const layoutRef = useRef<HTMLDivElement>(null);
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
  const running = Boolean(selectedRunningGame || gamePid);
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
  const anyRunning = running || runningGames.length > 0;
  const launchPhase = anyRunning ? "running" : preparing ? "preparing" : "idle";
  const previousLaunchPhase = useRef(launchPhase);
  const previousIntroStage = useRef(intro.stage);
  const [characterResting, setCharacterResting] = useState(anyRunning);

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
    if (previousLaunchPhase.current === "preparing" && launchPhase === "running") {
      const pid = gamePid ?? selectedRunningGame?.pid ?? runningGames[0]?.pid;
      if (pid) play({ id: `game-launched-${pid}`, kind: "game-launched" });
    }
    if (previousLaunchPhase.current !== "idle" && launchPhase === "idle") {
      suppressPillFor(1000);
    }
    previousLaunchPhase.current = launchPhase;
  }, [gamePid, selectedRunningGame, runningGames, launchPhase, play]);

  useEffect(() => {
    if (!anyRunning) { setCharacterResting(false); return; }
    if (characterResting) return;
    const timer = setTimeout(() => setCharacterResting(true), MOTION.delay.characterIdleMs);
    return () => clearTimeout(timer);
  }, [anyRunning, characterResting]);

  useLayoutEffect(() => {
    let active = true;
    const publishAnchor = () => { if (active) window.dispatchEvent(new Event("vx:world-anchor")); };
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

  const currentInstance = useMemo(
    () => selectedInstance ?? data.instances[0],
    [data.instances, selectedInstance],
  );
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

  const versionLabel = currentInstance?.versionId ?? "";
  const javaLabel = currentVersion?.javaMajor
    ? t("home:javaVersion", { major: currentVersion.javaMajor })
    : t("home:javaUnknown");

  const previewLabel = onlineAccount
    ? t("home:accountPreview", { username: activeAccount?.username })
    : t("home:defaultPreview");

  const currentProgress =
    preparing && progress?.versionId === currentInstance?.versionId ? progress : null;

  // Animation: running/preparing take priority; then manual choice; then idle
  const currentAnimation: CharacterAnimation =
    anyRunning ? characterResting ? "idle" : "run" :
    preparing || launchRequested ? "walk" :
    manualAnimation ?? "idle";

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

  function onCharPointerMove(e: ReactPointerEvent<HTMLDivElement>) {
    if (staticScene || characterResting) return;
    const rect = characterAreaRef.current?.getBoundingClientRect();
    if (!rect) return;
    setHeadPointer({
      x: ((e.clientX - rect.left) / rect.width)  * 2 - 1,
      y: ((e.clientY - rect.top)  / rect.height) * 2 - 1,
    });
  }

  function chooseInstance(id?: string) {
    interruptWorldGlyph();
    selectInstance(id);
  }

  function chooseInstanceFromPicker(id?: string) {
    selectInstance(id);
    if (!id || id === currentInstance?.id || preparing || anyRunning || launchRequested) return;
    if (effects !== "full" || staticScene || tier !== "full" || intro.stage !== "off") return;
    const next = data.instances.find((item) => item.id === id);
    if (!next) return;
    requestWorldGlyph(resolveGlyphFamily(next));
  }

  function handlePickerOpenChange(open: boolean) {
    if (open) interruptWorldGlyph();
    setPickerOpen(open);
  }

  async function installed(_versionId: string, instanceId?: string) {
    await reload();
    if (instanceId) selectInstance(instanceId);
    play({
      id: `instance-installed-${instanceId ?? Date.now()}`,
      kind: "instance-installed",
    });
  }

  async function beginLaunch() {
    interruptWorldGlyph();
    setLaunchRequested(true);
    try {
      await launch();
    } finally {
      setLaunchRequested(false);
    }
  }

  const characterFallback = previewUnavailable ? (
    <div className="vx-character-placeholder">
      <UserRound size={40} strokeWidth={1.3} />
      <strong role="status">
        {previewLoading
          ? t("home:previewLoading")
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

  const stageTitle = currentInstance?.name ?? (versionLabel || t("home:title"));
  const metaTokens = useMemo(
    () => (currentInstance ? [...instanceSummary(currentInstance, t, currentGameVersion), javaLabel] : []),
    [currentInstance, currentGameVersion, javaLabel, t],
  );
  const stageState = running
    ? "running"
    : preparing
      ? "preparing"
      : currentInstance
        ? "ready"
        : "empty";

  return (
    <div
      className="vx-home"
      data-effects={effects}
      data-motion={staticScene ? "reduced" : "full"}
      data-motion-tier={tier}
      data-returning={returning}
      data-state={stageState}
    >
      <div className="vx-home__layout" ref={layoutRef}>
        <section className="vx-home__stage" aria-labelledby="home-instance-title" data-no-world-hover>
          <div className="vx-home__identity" data-picker-open={pickerOpen}
            inert={introHidden || undefined}>
            <h1 id="home-instance-title" className="vx-home__console-name" title={stageTitle}>
              {currentInstance ? stageTitle : t("home:noInstance")}
            </h1>
            {currentInstance && metaTokens.length > 0 ? (
              <ul className="vx-home__meta" aria-label={`${t("home:instance")} ${stageTitle}`}>
                {metaTokens.map((token, index) => <li key={`${index}:${token}`}>{token}</li>)}
              </ul>
            ) : null}
          </div>
          <div className="vx-home__console-wrap" inert={introHidden || undefined}>
            {currentInstance ? (
              <LaunchConsole
                instance={currentInstance}
                instances={data.instances}
                runningGame={selectedRunningGame}
                onSelectInstance={chooseInstanceFromPicker}
                pickerOpen={pickerOpen}
                onPickerOpenChange={handlePickerOpenChange}
                onLaunch={beginLaunch}
                onStop={stop}
                onCancel={cancelPreparation}
                onOpenFolder={() => void run("folder.open", () => command("open_folder", currentInstance
                  ? { kind: "instance", instanceId: currentInstance.id }
                  : { kind: "game" }))}
                busy={busy}
                preparing={preparing}
                running={running}
                progress={currentProgress}
              />
            ) : (
              <div className="vx-home__empty vx-empty">
                <p>{t("home:noInstanceDescription")}</p>
                <div className="vx-empty__actions">
                  <Button variant="primary" icon={<Plus size={16} />} onClick={() => setCreateOpen(true)}>
                    {t("home:createInstance")}
                  </Button>
                  <Button variant="secondary" icon={<Upload size={16} />} onClick={() => setImportOpen(true)}>
                    {t("home:importPack")}
                  </Button>
                  <Button variant="ghost" icon={<FolderInput size={16} />} onClick={() => setLauncherOpen(true)}>
                    {t("home:importFromLauncher")}
                  </Button>
                </div>
              </div>
            )}
          </div>
        </section>

        <div
          className="vx-home__char-col"
          ref={characterAreaRef}
          data-no-world-hover
          onPointerLeave={() => { setHeadPointer(null); }}
          onPointerMove={onCharPointerMove}
        >
          <section ref={characterPanelRef} className="vx-home__character-panel" aria-label={previewLabel}
            inert={introHidden || undefined}
            data-character-reveal={returning && tier !== "none" && !previewUnavailable ? "on" : "off"}
            onPointerMove={onPillZonePointerMove}
            onPointerLeave={onPillZonePointerLeave}>
            <div className="vx-home__character-orbit" aria-hidden="true">
              <span className="vx-home__character-floor" />
            </div>
            <span className="vx-home__feet" data-world-anchor aria-hidden="true" />
            {!previewUnavailable ? (
              <CharacterCanvas
                className="vx-home__character"
                skinUrl={onlineAccount ? accountAppearance.skinUrl : defaultSkin.dataUrl}
                capeUrl={onlineAccount ? accountAppearance.capeUrl : null}
                model={onlineAccount ? accountAppearance.model : defaultSkin.model}
                deferMs={returning && tier !== "none" ? MOTION.delay.characterMs : 0}
                paused={staticScene || (anyRunning && characterResting)}
                freeze={staticScene}
                animation={currentAnimation}
                headPointer={anyRunning ? null : headPointer}
                label={previewLabel}
              />
            ) : characterFallback}
          </section>
          {!onlineAccount ? <p className="vx-home__preview-source">
            <UserRound size={14} aria-hidden="true" />
            {previewLabel}
          </p> : null}
        </div>

        {data.instances.length > 1 ? <div className="vx-home__recent" data-no-world-hover inert={introHidden || undefined}>
          <RecentInstances
            instances={data.instances}
            selectedId={currentInstance?.id}
            runningIds={runningInstanceIds}
            onSelect={chooseInstance}
          />
        </div> : null}
        <div ref={animControlsRef} className="vx-home__animation-controls" data-no-world-hover
          onPointerMove={onPillZonePointerMove} onPointerLeave={onPillZonePointerLeave}>
          <HomeAnimationSelector value={currentAnimation === "none" ? "idle" : currentAnimation}
            onChange={setManualAnimation} visible={charAreaHovered} disabled={anyRunning || preparing || staticScene} />
        </div>
      </div>

      <CreateInstanceDialog
        open={createOpen}
        onOpenChange={setCreateOpen}
        onInstalled={installed} onDownloads={onDownloads}
      />
      <CreateInstanceDialog
        open={importOpen}
        onOpenChange={setImportOpen}
        onInstalled={installed} onDownloads={onDownloads}
        initialMode="import"
      />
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
        onImported={async (result) => {
          await installed(result.instance.versionId, result.instance.id);
          // With warnings the result view stays open: it is the only place the
          // skipped links or unsupported loader parts are explained.
          if (result.warnings.length === 0) setLauncherOpen(false);
        }}
      />
    </div>
  );
}
