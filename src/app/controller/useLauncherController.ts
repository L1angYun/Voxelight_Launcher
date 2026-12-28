import { rememberServer } from "../../lib/quickPlay";
import { measureLaunch, type LaunchProgress } from "../../lib/launchProgress";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  acknowledgeGameLog,
  appearanceFields,
  command,
  configChanges,
  defaults,
  events,
  withConfigDefaults,
  type Bootstrap,
  type Config,
  type GameExitEvent,
  type GameLogBatch,
  type LogEntry,
  type LaunchResult,
  type GameStopResult,
  type Instance,
  type Progress,
  type RunningGame,
  type VersionManifest,
} from "../../lib/launcher";
import type { DownloadTaskSnapshot } from "../../features/downloads/useDownloadTasks";
import { normalizeError } from "../../lib/errors";
import { sameGameFolderPath } from "../../lib/gameFolders";
import { useAccountSkin } from "../../lib/accountSkin";
import { recheckInstanceGameVersions } from "../../lib/useInstanceGameVersion";
import type { LauncherContextValue, LauncherNotice } from "./types";

const previewFields = [...appearanceFields, "customBackground"] as const;
const PROGRESS_COALESCE_MS = 100;

interface LaunchRequest {
  checkAccount: boolean;
  target: LaunchTarget;
  graphicsRetry: boolean;
  settings: string;
  gameId?: string;
  earlyExit?: () => void;
  reservation: Promise<string>;
  name: string;
  id?: string;
  /** When the player asked (an automatic restart keeps the time of the first start). */
  since: number;
  /** Games that already ran then; they are not something the player did since. */
  gamesBefore: ReadonlySet<string>;
  /** The scheduler task of the start an automatic restart repeats. */
  earlierTask?: string;
  /** Tasks created since the request, seen before our own reservation id was known. */
  observedTasks: Set<string>;
  /** The notice of the crash an automatic restart follows. */
  reportCrash?: () => void;
  /** Something other than the player's own Cancel called the automatic restart off. */
  abandoned?: boolean;
  cancelRequested: boolean;
  cancellation?: Promise<boolean>;
}

interface LaunchTarget {
  versionId: string;
  instanceId?: string;
  accountId: string;
  serverAddress?: string;
  worldFolder?: string;
}

// launch_game reads the saved settings again. Do not silently retry with a
// different configuration. Play time, account selection and appearance can change.
function launchSettings(config: Config, instance?: Instance) {
  if (!instance) return "";
  return JSON.stringify([
    instance.versionId, instance.gameDirectory, instance.gameFolder, instance.isolated,
    instance.loader, instance.loaderVersion, config.gameDirectory, config.versionIsolation,
    instance.javaPath, instance.jvmArguments, instance.maxMemoryMb, instance.minMemoryMb,
    instance.memoryMode, instance.screenWidth, instance.screenHeight, instance.gameProxyMode,
    config.javaPath, config.javaAutoDownload, config.jvmArguments, config.maxMemoryMb, config.minMemoryMb, config.memoryMode,
    config.screenWidth, config.screenHeight, config.gameProxyMode, config.usePatchedLwjgl,
    config.proxyMode, config.proxyScheme, config.proxyHost, config.proxyPort,
  ]);
}

/**
 * The instance and version the launcher targets. A selected instance always
 * names its own version; `versionOnly` marks an explicit "this version, no
 * instance" choice (made through `selectVersion`) that a reload keeps.
 */
interface Selection {
  versionId: string;
  instanceId?: string;
  versionOnly: boolean;
}

const TARGET_STORAGE_KEY = "vx:launch-target";

// Restore only an identifier. Bootstrap checks it against the current library
// and supplies the instance's current version, even after a loader change.
function readSelection(): Selection {
  try {
    const value = window.localStorage.getItem(TARGET_STORAGE_KEY);
    if (value?.startsWith("instance:")) return { instanceId: value.slice("instance:".length), versionId: "", versionOnly: false };
    if (value?.startsWith("version:")) return { versionId: value.slice("version:".length), versionOnly: true };
  } catch { /* Storage can be unavailable in a restricted WebView. */ }
  return { versionId: "", versionOnly: false };
}

/** Reconcile the selection with a fresh Bootstrap so both halves stay one pair. */
function reconcileSelection(previous: Selection, result: Bootstrap): Selection {
  const kept = previous.instanceId === undefined
    ? undefined
    : result.instances.find((instance) => instance.id === previous.instanceId);
  if (kept) return { instanceId: kept.id, versionId: kept.versionId, versionOnly: false };
  const installed = (id: string) => Boolean(id) && result.installedVersions.some((version) => version.id === id);
  if (previous.versionOnly && installed(previous.versionId)) return previous;
  const first = result.instances[0];
  if (first) return { instanceId: first.id, versionId: first.versionId, versionOnly: false };
  return {
    versionId: installed(previous.versionId) ? previous.versionId : (result.installedVersions[0]?.id ?? ""),
    versionOnly: false,
  };
}

function gameLogKey(versionId: string, instanceId?: string | null) {
  return instanceId == null ? `version:${versionId}` : `instance:${instanceId}`;
}

export function useLauncherController(): LauncherContextValue {
  const [bootstrapped, setBootstrapped] = useState(false);
  const [bootstrapFailed, setBootstrapFailed] = useState(false);
  const [data, setData] = useState<Bootstrap>({
    config: defaults,
    accounts: [],
    instances: [],
    installedVersions: [],
    capabilities: {},
  });
  const [config, setConfigValue] = useState<Config>(defaults);
  const canonicalConfig = useRef<Config>(defaults);
  const bootstrapGeneration = useRef(0);
  const configRevision = useRef(0);
  const [manifest, setManifest] = useState<VersionManifest | null>(null);
  const [selection, setSelection] = useState<Selection>(readSelection);
  // The latest instance list, so a selection made right after `await reload()`
  // (from a callback created before it) still resolves the new instance.
  const instancesRef = useRef<Instance[]>([]);
  const accountsRef = useRef(data.accounts);
  const [running, setRunningGames] = useState<RunningGame[]>([]);
  const [loadingGames, setLoadingGames] = useState(true);
  const [lastGameIds, setLastGameIds] = useState(() => new Map<string, string>());
  const [preparing, setPreparing] = useState<{ instanceId?: string; graphicsRetry: boolean } | null>(null);
  const [failedLaunch, setFailedLaunch] = useState<LauncherContextValue["failedLaunch"]>();
  const [progress, setProgress] = useState<LaunchProgress | null>(null);
  const [resourceProgress, setResourceProgress] = useState<Progress | null>(null);
  const progressShownRef = useRef<LaunchProgress | null>(null);
  const progressPublishedAt = useRef(-Infinity);
  const pendingProgress = useRef<{ event: LaunchProgress; request: LaunchRequest } | null>(null);
  const progressTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const launchRequest = useRef<LaunchRequest>(undefined);
  // Only the latest player request owns a retry. Lists of games can also
  // contain games launched elsewhere, for which we have no account or server.
  const firstAttempt = useRef<LaunchRequest>(undefined);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const gameLogs = useRef(new Map<string, { lines: LogEntry[]; sequence: number; skipped: number }>());
  const [busy, setBusy] = useState("");
  const [notice, setNotice] = useState<LauncherNotice | null>(null);
  const [lastLaunched, setLastLaunched] = useState<LaunchResult & { instanceId?: string }>();
  const [lastCleanExit, setLastCleanExit] = useState<LauncherContextValue["lastCleanExit"]>();
  const recentlyExitedGames = useRef<string[]>([]);
  const stoppingGames = useRef(new Set<string>());
  const requestedStopGames = useRef(new Set<string>());
  // What a game was started as, kept until its exit: by then the selection, the
  // open folder and the instance list can all name something else.
  const runningGameTargets = useRef(new Map<string, { name: string; instanceId?: string; gameDirectory?: string }>());
  const selectionRevision = useRef(0);
  const gamePid = lastLaunched?.pid;
  const operationCount = useRef(0);

  const clearPendingProgress = useCallback(() => {
    if (progressTimer.current !== null) {
      clearTimeout(progressTimer.current);
      progressTimer.current = null;
    }
    pendingProgress.current = null;
  }, []);

  const publishProgress = useCallback((raw: Progress, request: LaunchRequest) => {
    const shown = progressShownRef.current;
    // Keep the high-water mark even if Home unmounts or a burst is coalesced.
    const last = pendingProgress.current?.event ?? shown;
    const event = { ...raw, launch: measureLaunch(raw, request.checkAccount, last?.launch) };
    const stageChanged = !shown || shown.stage !== event.stage || shown.operation !== event.operation;
    const now = performance.now();
    const since = now - progressPublishedAt.current;
    if (stageChanged || since >= PROGRESS_COALESCE_MS) {
      clearPendingProgress();
      progressShownRef.current = event;
      progressPublishedAt.current = now;
      setProgress(event);
      return;
    }
    pendingProgress.current = { event, request };
    if (progressTimer.current === null) {
      progressTimer.current = setTimeout(() => {
        progressTimer.current = null;
        const pending = pendingProgress.current;
        pendingProgress.current = null;
        if (!pending) return;
        const currentRequest = launchRequest.current;
        if (currentRequest !== pending.request || currentRequest.id !== pending.event.taskId || currentRequest.cancelRequested) return;
        progressShownRef.current = pending.event;
        progressPublishedAt.current = performance.now();
        setProgress(pending.event);
      }, Math.max(1, PROGRESS_COALESCE_MS - since));
    }
  }, [clearPendingProgress]);

  useEffect(() => () => clearPendingProgress(), [clearPendingProgress]);

  const resolveGameName = useCallback((gameId?: string, instanceId?: string, versionId?: string) => {
    const inst = instanceId ? instancesRef.current.find((candidate) => candidate.id === instanceId) : undefined;
    if (inst?.name) return inst.name;
    if (gameId) {
      const remembered = runningGameTargets.current.get(gameId)?.name;
      if (remembered) return remembered;
    }
    return versionId || "";
  }, []);

  const activeAccount = data.accounts.find((account) => account.isSelected);
  const selectedInstanceId = selection.instanceId;
  const selectedInstance = selectedInstanceId === undefined
    ? undefined
    : data.instances.find((instance) => instance.id === selectedInstanceId);
  // A selected instance implies its version, whatever order the two were set in.
  const selectedVersionId = selectedInstance?.versionId ?? selection.versionId;
  const selectedVersion = data.installedVersions.find((version) => version.id === selectedVersionId);
  const target = selectedInstance || (selection.versionOnly && selectedVersion)
    ? gameLogKey(selectedVersionId, selectedInstance?.id)
    : null;
  useEffect(() => {
    if (!bootstrapped) return;
    try {
      if (target) window.localStorage.setItem(TARGET_STORAGE_KEY, target);
      else window.localStorage.removeItem(TARGET_STORAGE_KEY);
    } catch { /* A storage failure must not prevent selection or launch. */ }
  }, [bootstrapped, target]);
  const selectedGamePid = lastLaunched
    && (selectedInstance ? lastLaunched.instanceId === selectedInstance.id : !lastLaunched.instanceId)
    ? lastLaunched.pid : undefined;
  const selectedRunningGame = running.find((game) =>
    selectedInstance
      ? game.instanceId === selectedInstance.id
        || (!game.instanceId && game.versionId === selectedInstance.versionId)
      : game.versionId === selectedVersionId && !game.instanceId,
  );  const accountAppearance = useAccountSkin(activeAccount);

  const publishGames = useCallback((listed: RunningGame[]) => {
    // The first list and the exit events travel apart, so a list can be older.
    const games = listed.filter((game) => !recentlyExitedGames.current.includes(game.gameId));
    for (const game of games) {
      runningGameTargets.current.set(game.gameId, {
        name: resolveGameName(game.gameId, game.instanceId ?? undefined, game.versionId),
        instanceId: game.instanceId ?? undefined,
        gameDirectory: game.gameDirectory,
      });
    }
    setRunningGames(games);
    // React can batch a game's start and exit into one render with no running game.
    if (games.length) setLastGameIds(previous => {
      const next = new Map(previous);
      for (const game of games) next.set(gameLogKey(game.versionId, game.instanceId), game.gameId);
      return next;
    });
  }, [resolveGameName]);

  const showNotice = useCallback(
    (
      code: string,
      kind: LauncherNotice["kind"] = "info",
      params?: Record<string, unknown>,
      error?: LauncherNotice["error"],
      retryKey?: string,
    ) => {
      // The notification that shows it decides when it ends: a timer here would
      // take it away from someone reading it or about to press Retry.
      setNotice({ code, kind, params, error, retryKey });
    },
    [],
  );

  const dismissNotice = useCallback(() => setNotice(null), []);

  const publishConfig = useCallback((saved: Config) => {
    const previous = canonicalConfig.current;
    canonicalConfig.current = saved;
    setConfigValue((current) => ({ ...saved, ...configChanges(previous, current) }));
  }, []);

  const setConfig = useCallback<LauncherContextValue["setConfig"]>((next, options) => {
    if (options?.persistedUpdates) {
      // The following bootstrap may fail or an older read may still be in flight.
      const { checkForUpdates, updateSource, updateChannel } = next;
      const saved = { ...canonicalConfig.current, checkForUpdates, updateSource, updateChannel };
      ++configRevision.current;
      canonicalConfig.current = saved;
      setData((data) => ({ ...data, config: saved }));
    }
    const current = canonicalConfig.current;
    // The rest of the draft is a visual preview. Do not reintroduce stale gameplay fields.
    const visual = Object.fromEntries(
      previewFields.filter((key) => !Object.is(current[key], next[key])).map((key) => [key, next[key]]),
    );
    setConfigValue({ ...current, ...visual });
  }, []);

  const reload = useCallback(async () => {
    const request = ++bootstrapGeneration.current;
    let result: Bootstrap, revision: number;
    do {
      // A config save that lands during the read makes it stale. Read again:
      // the caller is waiting for something new, such as an added account.
      revision = configRevision.current;
      try {
        result = await command<Bootstrap>("bootstrap");
      } catch (error) {
        if (request === bootstrapGeneration.current) throw error;
        return;
      }
      if (request !== bootstrapGeneration.current) return;
    } while (revision !== configRevision.current);
    const normalizedConfig = withConfigDefaults(result.config);
    instancesRef.current = result.instances;
    accountsRef.current = result.accounts;
    setData({ ...result, config: normalizedConfig });
    recheckInstanceGameVersions();
    publishConfig(normalizedConfig);
    setBootstrapped(true);
    setBootstrapFailed(false);
    setSelection((previous) => reconcileSelection(previous, result));
  }, [publishConfig]);

  const refresh = useCallback(async () => {
    try {
      await reload();
      return true;
    } catch (error) {
      const normalized = normalizeError(error);
      showNotice("refresh.failed", "warning", {}, normalized);
      return false;
    }
  }, [reload, showNotice]);

  const trackOperation = useCallback(
    async <T,>(labelKey: string, action: () => Promise<T>): Promise<T> => {
      if (labelKey === "resource.install") setResourceProgress(null);
      operationCount.current += 1;
      setBusy((current) => current || labelKey);
      try {
        return await action();
      } finally {
        operationCount.current -= 1;
        if (operationCount.current === 0) setBusy("");
      }
    },
    [],
  );

  const run = useCallback(async <T,>(labelKey: string, action: () => Promise<T>, retryKey?: string): Promise<T | undefined> => {
    try {
      const result = await trackOperation(labelKey, action);
      if (retryKey) setNotice(current => current?.retryKey === retryKey ? null : current);
      return result;
    } catch (error) {
      const normalized = normalizeError(error);
      showNotice(normalized.code, "error", normalized.params, normalized, retryKey);
      return undefined;
    }
  }, [showNotice, trackOperation]);

  const saveConfig = useCallback<LauncherContextValue["saveConfig"]>((next, options) =>
    trackOperation("settings.save", async () => {
      // Normalize like bootstrap does, so a saved snapshot and the drafts built
      // from it agree on fields an older backend leaves out (memoryMode).
      const before = canonicalConfig.current;
      const value = withConfigDefaults(options && "appearancePatch" in options
        ? await command<Config>("save_appearance_config", { patch: options.appearancePatch })
        : await command<Config>("save_config", { config: next, ...options }));
      // A read initiated before this durable save cannot publish a stale snapshot.
      ++configRevision.current;
      const previous = canonicalConfig.current;
      // A settings response can arrive after the dedicated tour write.
      if (before.tourVersion !== previous.tourVersion || before.tourCompleted !== previous.tourCompleted) {
        value.tourCompleted = previous.tourCompleted;
        value.tourVersion = previous.tourVersion;
      }
      canonicalConfig.current = value;
      setData((current) => ({ ...current, config: value }));
      setConfigValue((current) => {
        const preview = configChanges(previous, current);
        const remaining = configChanges(next, { ...next, ...preview });
        return { ...value, ...remaining };
      });
      return value;
    }), [trackOperation]);

  const setTourCompleted = useCallback(async (completed: boolean) => {
    const { tourCompleted, tourVersion } = await command<Config>("set_tour_completed", { completed });
    // A late tour response must not undo a concurrent save or a local preview.
    ++configRevision.current;
    const tour = { tourCompleted, tourVersion };
    const saved = { ...canonicalConfig.current, ...tour };
    canonicalConfig.current = saved;
    setData((current) => ({ ...current, config: saved }));
    setConfigValue((current) => ({ ...current, ...tour }));
    return saved;
  }, []);

  // This flag may also be acknowledged while a tour write is in flight.
  const markPatchedLwjglNoticeShown = useCallback(async () => {
    const { patchedLwjglNoticeShown } = await command<Config>("mark_patched_lwjgl_notice_shown");
    const value = { ...canonicalConfig.current, patchedLwjglNoticeShown };
    ++configRevision.current;
    const previous = canonicalConfig.current;
    canonicalConfig.current = value;
    setData((current) => ({ ...current, config: value }));
    setConfigValue((current) => ({ ...value, ...configChanges(previous, current) }));
    return value;
  }, []);

  const cancelPreparation = useCallback(async () => {
    const request = launchRequest.current;
    if (!request || request.cancellation) return;
    request.cancelRequested = true;
    request.cancellation = run("preparation.cancel", async () => {
      const taskId = await request.reservation.catch(() => undefined);
      if (!taskId) return false; // The launch itself owns the reservation error.
      await command("cancel_download_task", { taskId });
      // A restart, cancelled or abandoned, reports its crash once it has ended (see startLaunch).
      if (launchRequest.current === request && !request.graphicsRetry) showNotice("preparation.cancelRequested");
      return true;
    }).then(Boolean);
    if (!await request.cancellation && launchRequest.current === request) {
      request.cancelRequested = false;
      request.cancellation = undefined;
    }
  }, [run, showNotice]);

  const abandonRetry = useCallback(() => {
    firstAttempt.current = undefined;
    const restart = launchRequest.current;
    // The player's own Cancel, already under way, stays a cancellation.
    if (!restart?.graphicsRetry || restart.cancellation) return;
    restart.abandoned = true;
    void cancelPreparation();
  }, [cancelPreparation]);

  const watchSelection = useCallback(() => {
    const before = selectionRevision.current;
    return () => selectionRevision.current === before;
  }, []);

  const selectInstance = useCallback((id?: string) => {
    selectionRevision.current += 1;
    abandonRetry();
    setSelection((previous) => {
      // No instance is an explicit version-only choice for the current version.
      if (id === undefined) return { versionId: previous.versionId, versionOnly: true };
      const instance = instancesRef.current.find((candidate) => candidate.id === id);
      return { instanceId: id, versionId: instance?.versionId ?? previous.versionId, versionOnly: false };
    });
  }, [abandonRetry]);

  const selectVersion = useCallback((id: string) => {
    selectionRevision.current += 1;
    abandonRetry();
    setSelection({ versionId: id, versionOnly: true });
  }, [abandonRetry]);

  const settingsFor = useCallback((target: LaunchTarget) => launchSettings(
    canonicalConfig.current, instancesRef.current.find(item => item.id === target.instanceId),
  ), []);

  const startLaunch = useCallback(async (
    target: LaunchTarget,
    restart?: { after: LaunchRequest; reportCrash: () => void },
  ) => {
    if (launchRequest.current) {
      showNotice("preparation.inProgress", "info", { name: launchRequest.current.name });
      return;
    }
    const { versionId, instanceId } = target;
    const graphicsRetry = restart !== undefined;
    const request: LaunchRequest = {
      checkAccount: accountsRef.current.find(account => account.id === target.accountId)?.type !== "offline",
      target, graphicsRetry, settings: settingsFor(target), observedTasks: new Set(),
      since: restart?.after.since ?? Date.now(),
      gamesBefore: restart?.after.gamesBefore ?? new Set(runningGameTargets.current.keys()),
      earlierTask: restart?.after.id,
      reportCrash: restart?.reportCrash,
      reservation: Promise.resolve().then(() =>
        command<string>("reserve_launch_task", { versionId, ...(instanceId ? { instanceId } : {}) })),
      name: resolveGameName(undefined, instanceId, versionId),
      cancelRequested: false,
    };
    firstAttempt.current = graphicsRetry ? undefined : request;
    launchRequest.current = request;
    clearPendingProgress();
    progressShownRef.current = null;
    progressPublishedAt.current = -Infinity;
    setProgress(null);
    setFailedLaunch(undefined);
    setPreparing({ instanceId, graphicsRetry });
    let cancelled = false;
    const result = await run("game.prepare", async () => {
      try {
        request.id = await request.reservation;
        // A task snapshot can arrive before reserve_launch_task returns our id.
        request.observedTasks.delete(request.id);
        if (request.observedTasks.size || (graphicsRetry && request.settings !== settingsFor(target))) {
          abandonRetry();
        }
        if (request.cancelRequested) {
          await request.cancellation;
          cancelled = true;
          return;
        }
        return await command<LaunchResult>("launch_game", {
          ...target, taskId: request.id, ...(graphicsRetry ? { graphicsRetry: true } : {}),
        });
      } catch (error) {
        const normalized = normalizeError(error);
        if (normalized.code !== "download.cancelled") {
          // Capture the owning task before finally clears its progress. A
          // cancellation can race an unrelated error while the task unwinds.
          const last = progressShownRef.current;
          if (instanceId && last && last.taskId === request.id && !request.cancelRequested && launchRequest.current === request) {
            setFailedLaunch({ instanceId, stage: last.stage });
          }
          // The backend normally closes its own row. A dispatch failure can
          // precede admission, so release just this request's reservation.
          if (request.id && !request.cancelRequested) {
            void command("cancel_download_task", { taskId: request.id }).catch(() => {});
          }
          throw normalized;
        }
        cancelled = true;
        if (!request.cancelRequested && !graphicsRetry) showNotice("preparation.cancelRequested");
      }
    }).finally(() => {
      if (launchRequest.current === request) {
        launchRequest.current = undefined;
        clearPendingProgress();
        progressShownRef.current = null;
        progressPublishedAt.current = -Infinity;
        setProgress(null);
        setPreparing(null);
      }
    });
    request.gameId = result?.gameId;
    if (!result && firstAttempt.current === request) firstAttempt.current = undefined;
    request.earlyExit?.();
    request.earlyExit = undefined;
    // A restart that did not start leaves the crash it followed, whoever called it off:
    // the player saw "Starting the game again" and still has to learn why.
    if (!result && (request.abandoned || cancelled)) request.reportCrash?.();
    if (result) {
      // A game can end before its launch reports back; its exit notice stays then.
      if (!recentlyExitedGames.current.includes(result.gameId)) {
        if (target.serverAddress && instanceId && !request.cancelRequested) {
          void rememberServer(instanceId, target.serverAddress);
        }
        setLastLaunched({ ...result, instanceId });
        const name = resolveGameName(result.gameId, instanceId, versionId);
        runningGameTargets.current.set(result.gameId, { ...runningGameTargets.current.get(result.gameId), name, instanceId });
        showNotice(name ? "game.launchedNamed" : "game.launched", "success", {
          gameId: result.gameId, ...(name ? { name } : {}),
        });
      }
      // The game is running whatever the next read of the launcher's data says.
      await refresh();
    }
  }, [abandonRetry, clearPendingProgress, refresh, resolveGameName, run, settingsFor, showNotice]);

  const driveMissing = useCallback((target?: Instance) => {
    const path = target?.gameFolder || config.gameDirectory;
    if (!config.gameFolders.some(folder => folder.available === false && sameGameFolderPath(folder.path, path))) return false;
    showNotice("gameFolder.unavailable", "error", { reason: "driveMissing" });
    return true;
  }, [config.gameDirectory, config.gameFolders, showNotice]);

  const launch = useCallback(async (instanceId?: string, world?: { folderName: string; snapshot: string }) => {
    const targetId = instanceId ?? selectedInstanceId;
    const target = data.instances.find((instance) => instance.id === targetId);
    if (driveMissing(target)) return;
    if (!target) {
      showNotice("instance.required", "error");
      return;
    }
    if (!activeAccount) {
      showNotice("auth.required", "error");
      return;
    }
    if (!target.versionId) {
      showNotice("instance.required", "error");
      return;
    }
    await startLaunch({
      versionId: target.versionId, instanceId: target.id, accountId: activeAccount.id,
      ...(world ? { worldFolder: world.folderName, worldSnapshot: world.snapshot } : {}),
    });
  }, [activeAccount, data.instances, driveMissing, selectedInstanceId, showNotice, startLaunch]);

  const stop = useCallback(async (instanceId?: string) => {
    // A named instance stops its own game, which need not be the selected one.
    const gameId = instanceId
      ? running.find((game) => game.instanceId === instanceId)?.gameId
      : selectedRunningGame?.gameId ?? lastLaunched?.gameId;
    if (!gameId) {
      showNotice("game.notRunning", "error");
      return;
    }
    if (stoppingGames.current.has(gameId)) return;
    stoppingGames.current.add(gameId);
    if (firstAttempt.current?.gameId === gameId) firstAttempt.current = undefined;
    try {
      const result = await run("game.stop", async () => {
        const normal = await command<GameStopResult>("stop_game", { gameId, force: false });
        if (normal.status !== "forceRequired") return normal;
        // The native command presents the save-risk warning and requires consent.
        return command<GameStopResult>("stop_game", { gameId, force: true });
      });
      if (result?.status === "stopped") {
        if (recentlyExitedGames.current.includes(gameId)) return;
        requestedStopGames.current.add(gameId);
        setRunningGames(games => games.filter(game => game.gameId !== gameId));
        setLastLaunched(game => game?.gameId === gameId ? undefined : game);
        showNotice("game.stopped");
      }
    } finally {
      stoppingGames.current.delete(gameId);
    }
  }, [lastLaunched?.gameId, run, running, selectedRunningGame?.gameId, showNotice]);

  const launchMultiplayer = useCallback(async (instanceId: string, serverAddress: string) => {
    // Multiplayer names the exact instance whose servers.dat it showed, so the
    // game that starts is the one that holds the saved server.
    const target = instanceId ? data.instances.find((instance) => instance.id === instanceId) : undefined;
    if (driveMissing(target)) return;
    if (!activeAccount) {
      showNotice("auth.required", "error");
      return;
    }
    if (!target?.versionId) {
      showNotice("instance.required", "error");
      return;
    }
    await startLaunch({
      versionId: target.versionId,
      instanceId: target.id,
      serverAddress,
      accountId: activeAccount.id,
    });
  }, [activeAccount, data.instances, driveMissing, showNotice, startLaunch]);

  useEffect(() => {
    let active = true;
    window.addEventListener("pagehide", abandonRetry);
    window.addEventListener("beforeunload", abandonRetry);
    void reload().catch((error) => {
      if (!active) return;
      setBootstrapFailed(true);
      const normalized = normalizeError(error);
      showNotice(normalized.code, "error", normalized.params, normalized);
    });
    void command<VersionManifest>("list_versions")
      .then(setManifest)
      .catch((error) => {
        const normalized = normalizeError(error);
        if (normalized.code !== "desktop.required") showNotice("versions.unavailable", "error", {}, normalized);
      });
    let gamesReceived = false;
    void command<RunningGame[]>("list_running_games")
      .then((games) => { if (active && !gamesReceived) publishGames(games); })
      .catch(() => {})
      .finally(() => { if (active) setLoadingGames(false); });
    const disposers = [
      events("launcher://pack-icon-changed", () => {
        if (active) void refresh();
      }),
      events("launcher://accounts-changed", () => {
        if (active) void refresh();
      }),
      events<RunningGame[]>("launcher://games", (games) => {
        if (!active) return;
        gamesReceived = true;
        setLoadingGames(false);
        publishGames(games);
        // Only games that started after the player's request call a restart off.
        const first = firstAttempt.current;
        const retry = launchRequest.current;
        if (first?.gameId && games.some(game => game.gameId !== first.gameId && !first.gamesBefore.has(game.gameId))) {
          abandonRetry();
        }
        if (retry?.graphicsRetry && games.some(game =>
          game.instanceId !== retry.target.instanceId && !retry.gamesBefore.has(game.gameId))) abandonRetry();
      }),
      events<DownloadTaskSnapshot>("launcher://tasks", ({ tasks }) => {
        // Any task created since the player's request, a launch from Lumen or an
        // install from Discover alike, can take the operation lock before a restart.
        const request = launchRequest.current ?? firstAttempt.current;
        if (!active || !request) return;
        for (const task of tasks) {
          if (!["queued", "running", "paused"].includes(task.status) || task.id === request.earlierTask
            || Date.parse(task.createdAt) < request.since) continue;
          if (!request.id) request.observedTasks.add(task.id);
          else if (task.id !== request.id) return abandonRetry();
        }
      }),
      events<Progress>("launcher://progress", (event) => {
        if (!active) return;
        if (event.operation === "resource") setResourceProgress(event);
        const request = launchRequest.current;
        if (event.operation === "launch" && request?.id && event.taskId === request.id && !request.cancelRequested) {
          publishProgress(event, request);
        }
      }),
      events<LogEntry | LogEntry[] | GameLogBatch>("launcher://log", (payload) => {
        if (!active) return;
        const batch = !Array.isArray(payload) && "sequence" in payload ? payload : undefined;
        const lines = Array.isArray(payload) ? payload : "lines" in payload ? payload.lines : [payload];
        const gameId = batch?.gameId ?? lines[0]?.gameId;
        if (!gameId) return;
        if (batch?.discard) {
          gameLogs.current.delete(gameId);
          if (!recentlyExitedGames.current.includes(gameId)) {
            recentlyExitedGames.current = [...recentlyExitedGames.current.slice(-31), gameId];
          }
          acknowledgeGameLog(gameId, batch.sequence);
          return;
        }
        if (recentlyExitedGames.current.includes(gameId)) return;
        const buffer = gameLogs.current.get(gameId) ?? { lines: [], sequence: 0, skipped: 0 };
        // An acknowledgement can be lost after the page applied a batch.
        if (!batch || batch.sequence > buffer.sequence) {
          // The native gap marker is for the file. Keep its cumulative count
          // outside the tail so the copied report can translate it exactly once.
          for (const item of batch?.gap ? lines.slice(1) : lines) {
            if (item.gameId === gameId) buffer.lines.push(item);
          }
          if (buffer.lines.length > 400) buffer.lines.splice(0, buffer.lines.length - 400);
          if (batch) {
            buffer.sequence = batch.sequence;
            buffer.skipped = batch.skipped;
          }
          gameLogs.current.set(gameId, buffer);
        }
        if (batch) acknowledgeGameLog(gameId, batch.sequence);
      }),
      events<Omit<GameExitEvent, "requestedStop"> & { requestedStop?: boolean }>("launcher://game-exit", (result) => {
        if (!active || recentlyExitedGames.current.includes(result.gameId)) return;
        recentlyExitedGames.current = [...recentlyExitedGames.current.slice(-31), result.gameId];
        setLastLaunched(game => game?.gameId === result.gameId ? undefined : game);
        setRunningGames(games => games.filter((game) => game.gameId !== result.gameId));
        const buffer = gameLogs.current.get(result.gameId);
        const snapshot = buffer?.lines ?? [];
        const output = { skipped: buffer?.skipped, ...result.output };
        if (output.skipped || output.pageFailed || output.fileFailed || output.truncated) {
          if (snapshot.length >= 400) snapshot.shift();
          snapshot.unshift({ level: "warn", message: "", timestamp: "", output });
        }
        gameLogs.current.delete(result.gameId);
        const locallyRequested = requestedStopGames.current.delete(result.gameId);
        // Pending force-stop consent does not mean a close reached Java.
        const requestedStop = result.requestedStop ?? locallyRequested;
        // Voxelight's patched lwjgl.dll did not load. This comes before the
        // generic crash text, and names the instance even for an unlisted game.
        const lwjglFailure = result.notice?.code === "patchedLwjglLoadFailed" ? result.notice.params : undefined;
        const name = resolveGameName(result.gameId, lwjglFailure?.instanceId);
        const target = runningGameTargets.current.get(result.gameId);
        runningGameTargets.current.delete(result.gameId);
        if (target?.instanceId && result.code === 0 && !requestedStop && !locallyRequested && !result.notice
          && !launchRequest.current && runningGameTargets.current.size === 0) {
          setLastCleanExit({ gameId: result.gameId, instanceId: target.instanceId });
        }
        // The native side has just added this session's playtime to the instance.
        const reloaded = reload().then(() => true, () => false);
        const crashed = !requestedStop && ((result.code !== null && result.code !== 0) || lwjglFailure !== undefined);
        const first = firstAttempt.current;
        if (!crashed && first?.gameId === result.gameId) firstAttempt.current = undefined;
        if (crashed) {
          const reportCrash = () => {
            setLogs(snapshot);
            showNotice(
              name ? "game.crashed" : "game.exited",
              "error",
              {
                ...(name ? { name } : {}),
                instanceId: target?.instanceId ?? lwjglFailure?.instanceId,
                gameDirectory: target?.gameDirectory,
                code: result.code,
                requestedStop: false,
                // Only hints this build can explain reach the notice.
                ...(result.hint === "graphicsLibraryRace" ? { hint: result.hint } : {}),
                ...(lwjglFailure ? {
                  patchedLwjgl: { version: lwjglFailure.version, sha256: lwjglFailure.sha256, persisted: lwjglFailure.persisted === true },
                } : {}),
              },
            );
          };
          if (!first) return reportCrash();
          const retryOrReport = () => {
            if (!active) return;
            if (firstAttempt.current !== first || first.gameId !== result.gameId) return reportCrash();
            if (result.hint !== "graphicsLibraryRace") {
              firstAttempt.current = undefined;
              return reportCrash();
            }
            void reloaded.then(ok => {
              if (!active) return;
              if (firstAttempt.current !== first) return reportCrash();
              firstAttempt.current = undefined;
              const newGame = [...runningGameTargets.current.keys()].some(id => !first.gamesBefore.has(id));
              if (!ok || first.cancelRequested || launchRequest.current || newGame
                || !first.settings || first.settings !== settingsFor(first.target)) return reportCrash();
              // Called off later, the restart still owes the player this notice.
              void startLaunch(first.target, { after: first, reportCrash: () => { if (active) reportCrash(); } });
            });
          };
          // A very fast exit can precede the IPC reply. Match the actual game
          // id before retrying and release the original reservation first.
          if (result.hint === "graphicsLibraryRace" && !first.gameId && launchRequest.current === first
            && !first.earlyExit && target?.instanceId === first.target.instanceId) {
            first.earlyExit = retryOrReport;
          } else {
            retryOrReport();
          }
          return;
        }
        showNotice(
          name ? "game.exitedNamed" : "game.exited",
          "info",
          { ...(name ? { name } : {}), code: result.code ?? "—", requestedStop },
        );
      }),
    ];
    return () => {
      active = false;
      window.removeEventListener("pagehide", abandonRetry);
      window.removeEventListener("beforeunload", abandonRetry);
      abandonRetry();
      ++bootstrapGeneration.current;
      for (const promise of disposers) void promise.then((dispose) => dispose());
    };
  }, [abandonRetry, publishGames, publishProgress, refresh, reload, resolveGameName, settingsFor, showNotice, startLaunch]);

  return {
    bootstrapped,
    bootstrapFailed,
    data,
    config,
    manifest,
    activeAccount,
    accountAppearance,
    selectedInstance,
    selectedVersion,
    selectedVersionId,
    selectedRunningGame,
    running,
    loadingGames,
    lastGameId: (versionId, instanceId) => lastGameIds.get(gameLogKey(versionId, instanceId)),
    preparing: preparing !== null,
    preparingInstanceId: preparing?.instanceId,
    failedLaunch,
    startingAgain: preparing?.graphicsRetry ?? false,
    progress,
    resourceProgress,
    logs,
    busy,
    notice,
    gamePid,
    lastLaunchedGameId: lastLaunched?.gameId,
    lastCleanExit,
    selectedGamePid,
    reload,
    refresh,
    saveConfig,
    setTourCompleted,
    markPatchedLwjglNoticeShown,
    setConfig,
    selectInstance,
    selectVersion,
    watchSelection,
    launch,
    launchMultiplayer,
    stop,
    cancelPreparation,
    run,
    dismissNotice,
  };
}
