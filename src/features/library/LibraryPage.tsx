import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { LayoutGroup, usePresence } from "motion/react";
import { useTranslation } from "react-i18next";
import {
  Grid2X2,
  List,
  MoreHorizontal,
  Plus,
  RotateCcw,
  Search,
  Upload,
} from "lucide-react";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useViewState } from "../../app/viewState";
import { useOverture } from "../../visual/overture/OvertureProvider";
import { command, type Config } from "../../lib/launcher";
import { gameFolderChoices, instancesInGameFolder, sameGameFolderPath } from "../../lib/gameFolders";
import type { LauncherImportResult, LauncherSource } from "../../lib/launcherSources";
import { Button } from "../../components/ui/Button";
import { useCardGlowContainer } from "../../components/ui/CardGlow";
import { EmptyState } from "../../components/ui/Feedback";
import { Select } from "../../components/ui/Select";
import { PageShell, PageHeader } from "../../components/ui/PageShell";
import { Segmented } from "../../components/ui/Segmented";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Dialog } from "../../components/ui/Dialog";
import { InstanceCompareSheet, type CompareFieldSpec, type CompareInstanceColumn } from "../../components/ui/InstanceCompareSheet";
import { formatDate } from "../../i18n/format";
import { formatPlaytime, loaderText } from "./utils";
import { InstanceCard } from "./InstanceCard";
import { InstanceDetailDrawer } from "./InstanceDetailDrawer";
import { InstanceDetailPage } from "./InstanceDetailPage";
import { flyDrawerIdentity, readDrawerIdentity, type DrawerIdentity, type DrawerIdentityFlight } from "./drawerIdentityFlight";
import { createInstanceDiscardGuard } from "./instanceDiscardGuard";
import { CreateInstanceDialog } from "./CreateInstanceDialog";
import { LauncherImportDialog, LauncherSourcesEmpty } from "./LauncherSources";
import { LibraryLaunchStatus } from "./LibraryLaunchStatus";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import { InstanceIdentityProvider } from "./InstanceIdentity";
import { motionDuration } from "../../design/motion";
import { ICON } from "../../design/icons";
import { useMotionTier } from "../../design/useMotionTier";
import type { Instance } from "../../lib/launcher";
import "./library-grid.css";

const LIBRARY_BATCH = 48;

// The drawer owns one browser-history entry while it is open, so Back closes
// it. Every opening gets its own session id, unique across Library visits and
// page loads, so an old entry can never be taken for the open drawer's.
const DRAWER_SESSION_PREFIX = Math.random().toString(36).slice(2, 10);
let drawerSessionCount = 0;
function nextDrawerSession(): string {
  drawerSessionCount += 1;
  return `${DRAWER_SESSION_PREFIX}-${drawerSessionCount}`;
}

type DrawerHistoryState = { vxLibraryDrawer?: string; vxDrawerSession?: string };

function historyState(): Record<string, unknown> {
  const state = window.history.state;
  return state && typeof state === "object" ? state as Record<string, unknown> : {};
}

// Closing from the UI pops the drawer's own entry with history.back(). Until
// that popstate arrives, a drawer opened in the meantime waits to push its
// entry, or the pending traversal would close it. The tracker is shared by all
// Library mounts because the traversal can outlive the page that asked for it.
const DRAWER_BACK_SETTLE_MS = 500;
const drawerHistory: {
  pendingBack: { timer: number; push: (() => void) | null } | null;
  consumed: WeakSet<Event>;
  listening: boolean;
} = { pendingBack: null, consumed: new WeakSet(), listening: false };

function settleDrawerBack() {
  const pending = drawerHistory.pendingBack;
  if (!pending) return;
  drawerHistory.pendingBack = null;
  window.clearTimeout(pending.timer);
  pending.push?.();
}

function listenForDrawerBack() {
  if (drawerHistory.listening || typeof window === "undefined") return;
  drawerHistory.listening = true;
  window.addEventListener("popstate", (event) => {
    if (!drawerHistory.pendingBack) return;
    drawerHistory.consumed.add(event);
    settleDrawerBack();
  });
}

function popDrawerEntry() {
  if (drawerHistory.pendingBack) window.clearTimeout(drawerHistory.pendingBack.timer);
  drawerHistory.pendingBack = { timer: window.setTimeout(settleDrawerBack, DRAWER_BACK_SETTLE_MS), push: null };
  window.history.back();
}

export function LibraryPage({
  navResetTick = 0,
  onDownloads,
  detailPresentation = "drawer",
}: {
  navResetTick?: number;
  onDownloads?: () => void;
  detailPresentation?: "drawer" | "page";
}) {
  const { t, i18n } = useTranslation();
  const { tier } = useMotionTier();
  const contentDuration = motionDuration(tier, "content");
  const [searching, setSearching] = useState(false);
  const groupId = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  const openerIdRef = useRef<string | null>(null);
  const drawerSessionRef = useRef<string | null>(null);
  const drawerInstanceRef = useRef<string | null>(null);
  const pendingBackConfirmRef = useRef<string | null>(null);
  const flightRef = useRef<DrawerIdentityFlight | undefined>(undefined);
  const flightOriginRef = useRef<DrawerIdentity | undefined>(undefined);
  const previousDrawerIdRef = useRef<string | null>(null);
  const previousDetail = useRef<{ key: string; id: string; fullPage: boolean } | null>(null);
  const previousResetTick = useRef(navResetTick);
  const resetReturn = useRef(false);
  const {
    data,
    config,
    running,
    reload,
    selectInstance,
    launch,
    progress,
    preparing,
    selectedInstance: activeInstance,
    cancelPreparation,
    run,
    saveConfig,
  } = useLauncher();
  const { current: overtureCurrent, play } = useOverture();
  const [query, setQuery] = useViewState("library.query", "");
  const [sort, setSort] = useViewState("library.sort", "recent");
  const [view, setView] = useViewState<"grid" | "list">("library.view", "grid");
  const [visibleLimit, setVisibleLimit] = useState(LIBRARY_BATCH);
  const [selectedId, setSelectedId] = useState<string>();
  // The recess pivots around the visible centre of the list, measured once
  // when the drawer opens, so a deeply scrolled list does not slide away.
  const [recessOrigin, setRecessOrigin] = useState<number | null>(null);
  // The drawer plays its own exit when the Library page leaves.
  const [present, safeToRemove] = usePresence();
  const discardGuard = useMemo(createInstanceDiscardGuard, []);
  const [createOpen, setCreateOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [launcherOpen, setLauncherOpen] = useState(false);
  const [launcherSource, setLauncherSource] = useState<LauncherSource | null>(null);
  const [pendingImport, setPendingImport] = useState<LauncherImportResult | null>(null);
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const [hiddenInstances, setHiddenInstances] = useState<Instance[]>([]);
  const [hiddenError, setHiddenError] = useState("");
  const [revealListing, setRevealListing] = useState(false);
  const [compareOpen, setCompareOpen] = useState(false);
  const folders = useMemo(() => gameFolderChoices(config), [config]);
  const folderInstances = useMemo(
    () => instancesInGameFolder(data.instances, config.gameDirectory),
    [config.gameDirectory, data.instances],
  );
  const compareFields = useMemo<CompareFieldSpec[]>(() => [
    { key: "version", label: t("library:compare.fields.version") },
    { key: "loader", label: t("library:compare.fields.loader") },
    { key: "playtime", label: t("library:compare.fields.playtime") },
    { key: "lastPlayed", label: t("library:compare.fields.lastPlayed") },
    { key: "memory", label: t("library:compare.fields.memory") },
  ], [t]);
  const compareColumns = useMemo<CompareInstanceColumn[]>(() => folderInstances.map((instance) => {
    const playtime = formatPlaytime(instance.totalPlayTime, t);
    const memory = instance.memoryMode === "auto"
      ? t("library:compare.memoryAuto")
      : instance.maxMemoryMb
        ? `${instance.maxMemoryMb} MB`
        : t("library:compare.memoryInherit");
    return {
      id: instance.id,
      name: instance.name,
      values: {
        version: instance.versionId,
        loader: loaderText(instance, t),
        playtime,
        lastPlayed: instance.lastPlayed
          ? formatDate(instance.lastPlayed, i18n.language)
          : t("library:compare.neverPlayed"),
        memory,
      },
    };
  }), [folderInstances, i18n.language, t]);
  const selectedInstance = data.instances.find(
    (instance) => instance.id === selectedId,
  );
  const detailKey = selectedInstance ? `instance:${selectedInstance.id}` : null;
  const isFullPageActive = Boolean(selectedInstance && detailPresentation === "page");
  const isDrawerActive = Boolean(selectedInstance && !isFullPageActive);
  // The drill shell is the stable delegation point for both the grid and list
  // views; disable card glow tracking while the drawer covers the list.
  useCardGlowContainer(rootRef, tier === "full" && !isDrawerActive && !isFullPageActive);

  const pushDrawerHistory = useCallback((instanceId: string) => {
    if (typeof window === "undefined") return;
    drawerInstanceRef.current = instanceId;
    const session = drawerSessionRef.current;
    if (session === null) {
      const opened = nextDrawerSession();
      drawerSessionRef.current = opened;
      const push = () => {
        if (drawerSessionRef.current !== opened) return;
        window.history.pushState(
          { ...historyState(), vxLibraryDrawer: drawerInstanceRef.current ?? instanceId, vxDrawerSession: opened } satisfies DrawerHistoryState,
          "",
        );
      };
      if (drawerHistory.pendingBack) drawerHistory.pendingBack.push = push;
      else push();
      return;
    }
    // Switching replaces the entry; a push that still waits reads the latest id.
    if (historyState().vxDrawerSession !== session) return;
    window.history.replaceState(
      { ...historyState(), vxLibraryDrawer: instanceId, vxDrawerSession: session } satisfies DrawerHistoryState,
      "",
    );
  }, []);

  // Closing from the UI removes the drawer's entry instead of leaving a dead
  // one behind, so a later Back press does what the user expects.
  const releaseDrawerHistory = useCallback(() => {
    if (typeof window === "undefined") return;
    const session = drawerSessionRef.current;
    if (session === null) return;
    drawerSessionRef.current = null;
    drawerInstanceRef.current = null;
    if (historyState().vxDrawerSession === session) popDrawerEntry();
  }, []);

  const findCard = useCallback((id: string) => {
    const root = rootRef.current;
    if (typeof globalThis.CSS?.escape === "function") {
      return root?.querySelector<HTMLElement>(`.vx-instance-card[data-instance-id="${CSS.escape(id)}"]`);
    }
    return [...(root?.querySelectorAll<HTMLElement>(".vx-instance-card") ?? [])].find((card) => card.dataset.instanceId === id);
  }, []);

  const cancelIdentityFlight = useCallback(() => {
    flightRef.current?.cancel();
    flightOriginRef.current = undefined;
  }, []);
  const clearFlight = useCallback(() => { flightRef.current = undefined; }, []);

  const onIdentityReady = useCallback((drawer: HTMLElement) => {
    const host = drawer.closest<HTMLElement>(".vx-app-body");
    const layer = drawer.parentElement;
    const origin = flightOriginRef.current;
    flightOriginRef.current = undefined;
    if (!host || !layer || !origin || tier !== "full") return;
    // The first layout already includes the drawer's starting translation.
    const shift = drawer.getBoundingClientRect().right - host.getBoundingClientRect().right;
    const target = readDrawerIdentity(drawer.querySelector<HTMLElement>(".vx-detail-header__identity"), "header",
      ({ x, y, width, height }) => ({ x: x - shift, y, width, height }));
    if (target) flightRef.current = flyDrawerIdentity(host, origin, target, "open", layer, clearFlight);
  }, [clearFlight, tier]);

  const finishPageExit = useCallback(() => {
    if (!present) safeToRemove?.();
  }, [present, safeToRemove]);

  useLayoutEffect(() => {
    if (!present || tier !== "full") cancelIdentityFlight();
    if (!present && isFullPageActive) finishPageExit();
  }, [cancelIdentityFlight, finishPageExit, isFullPageActive, present, tier]);
  useLayoutEffect(() => cancelIdentityFlight, [cancelIdentityFlight]);

  const measureRecessOrigin = useCallback(() => {
    const root = rootRef.current;
    const main = root?.closest("main");
    const stage = root?.querySelector<HTMLElement>(".vx-library-stage");
    if (!main || !stage) return;
    const viewport = main.getBoundingClientRect();
    const box = stage.getBoundingClientRect();
    const scale = stage.offsetHeight ? box.height / stage.offsetHeight : 1;
    setRecessOrigin(Math.round((viewport.top + main.clientHeight / 2 - box.top) / (scale || 1)));
  }, []);

  const openDetail = useCallback((id: string) => {
    if (!detailKey) {
      listScroll.current = rootRef.current?.closest("main")?.scrollTop ?? 0;
      openerIdRef.current = id;
      if (detailPresentation !== "page") {
        cancelIdentityFlight();
        if (tier === "full" && typeof Element.prototype.animate === "function") {
          flightOriginRef.current = readDrawerIdentity(findCard(id), "card");
        }
        measureRecessOrigin();
      }
    }
    resetReturn.current = false;
    setSelectedId(id);
    if (detailPresentation !== "page") {
      pushDrawerHistory(id);
    }
  }, [cancelIdentityFlight, detailKey, detailPresentation, findCard, measureRecessOrigin, pushDrawerHistory, tier]);

  const switchDrawerInstance = useCallback((id: string) => {
    cancelIdentityFlight();
    setSelectedId(id);
  }, [cancelIdentityFlight]);

  const closeDetail = useCallback(() => {
    let origin: DrawerIdentity | undefined;
    if (tier === "full" && typeof Element.prototype.animate === "function") {
      const header = rootRef.current?.closest(".vx-app-body")?.querySelector<HTMLElement>(
        '.vx-detail-drawer-layer[data-state="open"] .vx-detail-header__identity',
      );
      origin = readDrawerIdentity(header, "header", (bounds, part) => flightRef.current?.position(part) ?? bounds);
    }
    cancelIdentityFlight();
    flightOriginRef.current = origin;
    releaseDrawerHistory();
    setSelectedId(undefined);
  }, [cancelIdentityFlight, releaseDrawerHistory, tier]);

  useEffect(() => {
    listenForDrawerBack();
    const onPopState = (event: PopStateEvent) => {
      if (drawerHistory.consumed.has(event)) return;
      const session = drawerSessionRef.current;
      const state = event.state as DrawerHistoryState | null;
      if (session === null || state?.vxDrawerSession === session) return;
      if (discardGuard.isDirty() || pendingBackConfirmRef.current === session) {
        // Back has already traversed. Recreate this same session entry before
        // presenting the confirmation, including on repeated Back presses.
        window.history.pushState({
          ...historyState(), vxLibraryDrawer: drawerInstanceRef.current ?? undefined, vxDrawerSession: session,
        } satisfies DrawerHistoryState, "");
        if (pendingBackConfirmRef.current === session) return;
        pendingBackConfirmRef.current = session;
        void Promise.resolve(discardGuard.confirm()).then((allowed) => {
          if (pendingBackConfirmRef.current === session) pendingBackConfirmRef.current = null;
          if (allowed && drawerSessionRef.current === session) closeDetail();
        });
        return;
      }
      closeDetail();
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, [closeDetail, discardGuard]);
  useEffect(() => releaseDrawerHistory, [releaseDrawerHistory]);

  useLayoutEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    const main = root.closest("main");
    if (previousResetTick.current !== navResetTick) {
      previousResetTick.current = navResetTick;
      if (main) main.scrollTop = 0;
      resetReturn.current = true;
      releaseDrawerHistory();
      setSelectedId(undefined);
      if (detailKey) return;
      setVisibleLimit(LIBRARY_BATCH);
    }

    const previous = previousDetail.current;
    if (detailKey && selectedInstance) {
      if (previous?.key === detailKey && previous.fullPage === isFullPageActive) return;
      previousDetail.current = { key: detailKey, id: selectedInstance.id, fullPage: isFullPageActive };
      if (isFullPageActive) {
        if (main) main.scrollTop = 0;
        root.querySelector<HTMLElement>(".vx-detail-header h1")?.focus({ preventScroll: true });
      } else if (drawerSessionRef.current !== null && drawerInstanceRef.current !== selectedInstance.id) {
        pushDrawerHistory(selectedInstance.id);
      }
      return;
    }
    const resetting = resetReturn.current;
    resetReturn.current = false;
    if (!previous) return;
    previousDetail.current = null;
    releaseDrawerHistory();
    // An external reload can remove the resolved instance without changing the
    // selected ID. Clear it so a later reload cannot reopen a stale detail.
    if (selectedId !== undefined) setSelectedId(undefined);

    const targetId = openerIdRef.current ?? previous.id;
    openerIdRef.current = null;
    const card = findCard(targetId)?.querySelector<HTMLButtonElement>(".vx-instance-card__select");
    const heading = root.querySelector<HTMLElement>(".vx-library-page h1");
    let focusTarget = card ?? heading;
    if (main) {
      main.scrollTop = card && !resetting ? listScroll.current : 0;
      if (resetting && card) {
        const viewport = main.getBoundingClientRect();
        const bounds = card.getBoundingClientRect();
        if (bounds.height && viewport.height && (bounds.top < viewport.top || bounds.bottom > viewport.bottom)) focusTarget = heading;
      }
    }
    focusTarget?.focus({ preventScroll: true });
    const origin = flightOriginRef.current;
    flightOriginRef.current = undefined;
    const layer = origin?.element.closest<HTMLElement>(".vx-detail-drawer-layer");
    const host = layer?.closest<HTMLElement>(".vx-app-body");
    const stage = root.querySelector<HTMLElement>(".vx-library-stage");
    if (origin && host && layer && stage) {
      const box = stage.getBoundingClientRect();
      const style = getComputedStyle(stage);
      const [pivotX, pivotY] = style.transformOrigin.split(" ").map(Number.parseFloat);
      const scale = style.transform === "none" ? 1 : new DOMMatrixReadOnly(style.transform).a;
      // Restore the list scroll first, then undo the recess scale to find
      // the exact card position once the return transition is complete.
      const destination = readDrawerIdentity(findCard(previous.id), "card", ({ x, y, width, height }) => ({
        x: box.x + (x - box.x) / scale - pivotX * (1 - scale),
        y: box.y + (y - box.y) / scale - pivotY * (1 - scale),
        width: width / scale, height: height / scale,
      }));
      if (destination) {
        flightRef.current = flyDrawerIdentity(host, origin, destination, "close", layer, clearFlight);
      }
    }
    if (previous.fullPage) setRevealListing(contentDuration > 0);
  }, [clearFlight, contentDuration, detailKey, findCard, isFullPageActive, navResetTick, pushDrawerHistory, releaseDrawerHistory, selectedId, selectedInstance]);

  const instances = useMemo(() => {
    const normalized = query.trim().toLowerCase();
    const filtered = folderInstances.filter(
      (instance) =>
        !normalized ||
        [
          instance.name,
          instance.versionId,
          instance.loader,
          instance.category,
        ].some((value) => value.toLowerCase().includes(normalized)),
    );
    return [...filtered].sort((a, b) => {
      if (sort === "name") return a.name.localeCompare(b.name);
      if (sort === "version") return a.versionId.localeCompare(b.versionId);
      return (b.lastPlayed ?? b.createdAt).localeCompare(
        a.lastPlayed ?? a.createdAt,
      );
    });
  }, [folderInstances, query, sort]);
  const remainingCount = Math.max(0, instances.length - visibleLimit);
  const hasInstances = folderInstances.length > 0;

  // The background marks the card the drawer shows and follows ArrowUp and
  // ArrowDown, so the recessed list visibly tracks the switch.
  const drawerCardId = isDrawerActive ? selectedId ?? null : null;
  useLayoutEffect(() => {
    const previousId = previousDrawerIdRef.current;
    previousDrawerIdRef.current = drawerCardId;
    const root = rootRef.current;
    if (!root || drawerCardId === null) return;
    const card = findCard(drawerCardId);
    if (!card) return;
    card.setAttribute("data-drawer-current", "");
    if (previousId !== null && previousId !== drawerCardId) {
      const main = root.closest("main");
      if (main) {
        const viewport = main.getBoundingClientRect();
        const bounds = card.getBoundingClientRect();
        const delta = bounds.top < viewport.top
          ? bounds.top - viewport.top
          : bounds.bottom > viewport.bottom ? Math.min(bounds.bottom - viewport.bottom, bounds.top - viewport.top) : 0;
        if (delta) {
          main.scrollTop += delta;
          measureRecessOrigin();
        }
      }
    }
    return () => card.removeAttribute("data-drawer-current");
  }, [drawerCardId, findCard, instances, measureRecessOrigin, view, visibleLimit]);

  async function launchInstance(instance: Instance) {
    selectInstance(instance.id);
    await launch(instance.id);
  }

  async function switchGameFolder(path: string) {
    if (sameGameFolderPath(path, config.gameDirectory)) return;
    await run("folder.switch", async () => {
      await command<Config>("set_active_game_folder", { path });
      await reload();
      releaseDrawerHistory();
      setSelectedId(undefined);
      setVisibleLimit(LIBRARY_BATCH);
    });
  }

  async function openHidden() {
    try {
      setHiddenError("");
      setHiddenInstances(await command<Instance[]>("list_hidden_instances"));
      setHiddenOpen(true);
    } catch (cause) {
      setHiddenError(cause instanceof Error ? cause.message : String(cause));
    }
  }

  async function restoreHidden(instance: Instance) {
    await run("instance.restore", async () => {
      await command("restore_instance", { instanceId: instance.id });
      await reload();
      setHiddenInstances((list) => list.filter((item) => item.id !== instance.id));
    });
  }

  async function installed(versionId: string, instanceId?: string) {
    await reload();
    if (instanceId) {
      selectInstance(instanceId);
      openDetail(instanceId);
    }
    setCreateOpen(false);
    setImportOpen(false);
    play({
      id: `instance-installed-${instanceId ?? versionId}-${Date.now()}`,
      kind: "instance-installed",
      targetId: instanceId,
    });
  }

  async function addGameFolder(source: LauncherSource, activate = false): Promise<boolean> {
    // Already in use: no save is needed, and the dialog may close.
    if (sameGameFolderPath(source.path, config.gameDirectory)) return true;
    // The save itself is the success point: once the folder is in the saved
    // config, a later activate or reload failure still closes the dialog (the
    // failure is reported as usual), because the folder is already listed.
    let folderSaved = false;
    const saved = await run("folder.add", async () => {
      const current = config.gameFolders.length
        ? config.gameFolders
        : [{ path: config.gameDirectory, label: "", active: true }];
      if (current.some((folder) => sameGameFolderPath(folder.path, source.path))) return true;
      await saveConfig(
        { ...config, gameFolders: [...current, { path: source.path, label: "", active: false }] },
        { preserveAppearance: true },
      );
      folderSaved = true;
      if (activate) {
        // From the empty Library the current folder has no instances. Make the
        // folder the user just added active so its instances appear instead of
        // leaving the same empty state on screen.
        await command<Config>("set_active_game_folder", { path: source.path });
      }
      await reload();
      return true;
    });
    // `run` reports a failed save (including a cancelled native confirmation)
    // as undefined. The dialog must stay open so the user can retry.
    return saved === true || folderSaved;
  }

  async function imported(result: LauncherImportResult) {
    await reload();
    selectInstance(result.instance.id);
    play({ id: `instance-imported-${result.instance.id}`, kind: "instance-installed", targetId: result.instance.id });
    if (result.warnings.length === 0) {
      setLauncherOpen(false);
      openDetail(result.instance.id);
      return;
    }
    // Keep the result view open: it is the only place the skipped links or
    // unsupported loader components are explained.
    setPendingImport(result);
  }

  function closeLauncher(open: boolean) {
    setLauncherOpen(open);
    if (open) return;
    const result = pendingImport;
    setPendingImport(null);
    setLauncherSource(null);
    if (result) openDetail(result.instance.id);
  }

  const runningInstanceIds = useMemo(
    () => new Set(running.map((game) => game.instanceId).filter((id): id is string => Boolean(id))),
    [running],
  );
  // ArrowUp/ArrowDown in the drawer change only the drawer's instance. The card
  // sheet does not depend on it, so it stays the same element and React skips
  // re-rendering every card (and its icon tiles) behind the drawer per switch.
  const openDetailRef = useRef(openDetail);
  openDetailRef.current = openDetail;
  const launchInstanceRef = useRef(launchInstance);
  launchInstanceRef.current = launchInstance;
  const activeInstanceId = activeInstance?.id;
  const instanceSheet = useMemo(() => (
    <div className={`vx-instance-sheet vx-instance-sheet--${view}`}>
      {instances.slice(0, visibleLimit).map((instance) => (
        <InstanceCard
          key={instance.id}
          instance={instance}
          layoutOrder={tier === "full" && instances.length <= 40 && !searching ? `${sort}:${view}` : undefined}
          selected={instance.id === activeInstanceId}
          running={runningInstanceIds.has(instance.id)}
          crystallizing={overtureCurrent?.kind === "instance-installed" && overtureCurrent.targetId === instance.id}
          onOpen={() => openDetailRef.current(instance.id)}
          onLaunch={() => void launchInstanceRef.current(instance)}
        />
      ))}
    </div>
  ), [activeInstanceId, instances, overtureCurrent, runningInstanceIds, searching, sort, tier, view, visibleLimit]);
  const launchStatus = (
    <LibraryLaunchStatus
      preparing={preparing}
      progress={progress}
      onCancel={cancelPreparation}
    />
  );
  const content = isFullPageActive && selectedInstance ? (
    <InstanceDetailPage key={detailKey} instance={selectedInstance}
      running={runningInstanceIds.has(selectedInstance.id)}
      onBack={closeDetail}
      onChanged={reload} onLaunch={() => void launchInstance(selectedInstance)} />
  ) : (<>
    {/* The listing itself is the recessed stage behind the drawer: inert and
        scaled back. Its dialogs stay inside it, as before, and are only ever
        open while the drawer is closed. */}
    <PageShell className="vx-library-page vx-library-stage" data-drill-return={revealListing && contentDuration > 0 ? "" : undefined}
      data-drawer-recessed={isDrawerActive ? "true" : undefined}
      data-library-view={view}
      inert={isDrawerActive || undefined}
      style={recessOrigin === null ? undefined : { "--vx-recess-origin": `${recessOrigin}px` } as CSSProperties}
      onAnimationEnd={(event) => { if (event.animationName === "vx-library-content-reveal") setRevealListing(false); }}>
      <PageHeader title={t("library:title")}
        description={t("library:subtitle", { count: folderInstances.length })} />
      <div className="vx-library-commandbar" data-empty={hasInstances ? undefined : ""}>
        {folders.length > 1 ? (
          <Select
            className="vx-library-folder-select"
            aria-label={t("library:gameFolder")}
            value={folders.find((folder) => sameGameFolderPath(folder.path, config.gameDirectory))?.path ?? folders[0]?.path}
            onChange={(path) => void switchGameFolder(path)}
            options={folders.map((folder) => ({
              value: folder.path,
              label: folder.label,
              metadata: folder.label === folder.path ? undefined : folder.path,
            }))}
          />
        ) : null}
        {hasInstances ? <label className="vx-search">
          <Search size={ICON.md} aria-hidden="true" />
          <input
            type="search"
            aria-label={t("library:search")}
            value={query}
            onFocus={() => setSearching(true)}
            onBlur={() => setSearching(false)}
            onChange={(event) => { setQuery(event.target.value); setVisibleLimit(LIBRARY_BATCH); }}
            placeholder={t("library:searchPlaceholder")}
          />
        </label> : null}
        <div className="vx-library-commandbar__tools">
          {hasInstances ? <>
          <Select
            className="vx-library-sort-select"
            aria-label={t("library:sort")}
            value={sort}
            onChange={(value) => { setSort(value); setVisibleLimit(LIBRARY_BATCH); }}
            options={[
              { value: "recent", label: t("library:sortRecent") },
              { value: "name", label: t("library:sortName") },
              { value: "version", label: t("library:sortVersion") },
            ]}
          />
          <Segmented className="vx-library-view" semantic="toggle" label={t("library:viewLabel")} value={view} onChange={setView}
            options={[{value:"grid",label:<span className="sr-only">{t("library:gridView")}</span>,icon:<Grid2X2 size={ICON.md} />},
              {value:"list",label:<span className="sr-only">{t("library:listView")}</span>,icon:<List size={ICON.md} />}]} />
          </> : null}
          <details className="vx-library-more">
            <summary aria-label={t("library:moreActions")} title={t("library:moreActions")}>
              <MoreHorizontal size={ICON.md} aria-hidden="true" />
            </summary>
            <div className="vx-library-more__menu">
              <button type="button" onClick={() => void openHidden()}>{t("library:showHiddenInstances")}</button>
              {folderInstances.length >= 2 ? (
                <button
                  type="button"
                  onClick={(event) => {
                    const menu = event.currentTarget.closest("details");
                    menu?.querySelector("summary")?.focus();
                    menu?.removeAttribute("open");
                    setCompareOpen(true);
                  }}
                >
                  {t("library:compare.action")}
                </button>
              ) : null}
            </div>
          </details>
          {hiddenError ? <span role="alert">{hiddenError}</span> : null}
        </div>
        <div className="vx-library-commandbar__actions">
          <Button
            variant="secondary"
            size="md"
            icon={<Upload size={ICON.md} />}
            onClick={() => setImportOpen(true)}
          >
            {t("library:importPack")}
          </Button>
          <Button
            variant="primary"
            size="md"
            icon={<Plus size={ICON.md} />}
            onClick={() => setCreateOpen(true)}
          >
            {t("library:createInstance")}
          </Button>
        </div>
      </div>
      <SectionPanel selectionKey={view}>
      {!hasInstances ? (
        <>
          <div className="vx-instance-sheet vx-instance-sheet--create">
            <CreateInstanceTile onCreate={() => setCreateOpen(true)} />
          </div>
          <LauncherSourcesEmpty
            onAddGameFolder={(source) => addGameFolder(source, true)}
            onOpenDialog={(source) => {
              setLauncherSource(source ?? null);
              setPendingImport(null);
              setLauncherOpen(true);
            }}
          />
        </>
      ) : instances.length ? (
        instanceSheet
      ) : (
        <EmptyState
          className="vx-library-empty"
          graphic="blueprint"
          title={t("library:noSearchResults")}
          description={t("library:noSearchDescription")}
          action={
            <Button variant="secondary" onClick={() => { setQuery(""); setVisibleLimit(LIBRARY_BATCH); }}>
              {t("library:clearSearch")}
            </Button>
          }
        />
      )}
      </SectionPanel>
      {remainingCount > 0 && (
        <Button variant="secondary" size="md" onClick={() => setVisibleLimit(limit => limit + LIBRARY_BATCH)}>
          {t("library:showMore", { count: Math.min(LIBRARY_BATCH, remainingCount), remaining: remainingCount })}
        </Button>
      )}
      <Dialog open={hiddenOpen} onOpenChange={setHiddenOpen}
        title={t("library:hiddenInstancesTitle")}
        description={t("library:hiddenInstancesDescription")}
        footer={<Button variant="ghost" onClick={() => setHiddenOpen(false)}>{t("common:actions.close")}</Button>}>
        {hiddenInstances.length ? (
          <ul className="vx-hidden-instances">
            {hiddenInstances.map((instance) => (
              <li key={instance.id}>
                <span>
                  <strong>{instance.name}</strong>
                  <small>{instance.versionId}</small>
                </span>
                <Button variant="secondary" size="sm" icon={<RotateCcw size={ICON.sm} />}
                  onClick={() => void restoreHidden(instance)}>
                  {t("library:restoreInstance")}
                </Button>
              </li>
            ))}
          </ul>
        ) : <p>{t("library:noHiddenInstances")}</p>}
      </Dialog>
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
        onImportFromLauncher={() => {
          setImportOpen(false);
          setLauncherSource(null);
          setPendingImport(null);
          setLauncherOpen(true);
        }}
      />
      <LauncherImportDialog
        open={launcherOpen}
        onOpenChange={closeLauncher}
        initialSource={launcherSource}
        autoPick={!launcherSource}
        configuredFolders={
          config.gameFolders.length
            ? config.gameFolders.map((folder) => folder.path)
            : [config.gameDirectory]
        }
        activeFolder={config.gameDirectory}
        onAddGameFolder={addGameFolder}
        onImported={imported}
      />
      <InstanceCompareSheet
        open={compareOpen}
        onOpenChange={setCompareOpen}
        title={t("library:compare.title")}
        description={t("library:compare.description")}
        selectHint={t("library:compare.selectHint")}
        closeLabel={t("common:actions.close")}
        pinBaselineLabel={t("library:compare.pinBaseline")}
        baselineLabel={t("library:compare.baseline")}
        differsLabel={t("library:compare.differs")}
        instances={compareColumns}
        fields={compareFields}
      />
    </PageShell>
    <InstanceDetailDrawer
      open={isDrawerActive && present}
      instance={isDrawerActive ? selectedInstance : undefined}
      instances={instances}
      runningInstanceIds={runningInstanceIds}
      discardGuard={discardGuard}
      positionCue={view === "grid"}
      onIdentityReady={onIdentityReady}
      onExitComplete={finishPageExit}
      onClose={closeDetail}
      onSelectInstance={switchDrawerInstance}
      onChanged={reload}
      onLaunch={(instance) => void launchInstance(instance)}
    />
  </>);
  return <LayoutGroup id={groupId}>
    <InstanceIdentityProvider tier={tier} returningIdentity={isFullPageActive === false && previousDetail.current?.fullPage ? previousDetail.current.key : undefined}>
      <div className="vx-library-drill" ref={rootRef} data-content-motion={contentDuration > 0 ? "" : undefined}
        style={{ "--vx-drill-content-duration": `${contentDuration}s` } as CSSProperties}>
        {content}
        {launchStatus}
      </div>
    </InstanceIdentityProvider>
  </LayoutGroup>;
}

function CreateInstanceTile({ onCreate }: { onCreate: () => void }) {
  const { t } = useTranslation();
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  return (
    <article
      className="vx-instance-card vx-instance-card--create"
      data-create-instance
      data-visual-owner="lattice"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={(event) =>
        setFocused(event.target.matches(":focus-visible"))
      }
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget))
          setFocused(false);
      }}
    >
      <LatticeFrame
        hovered={hovered}
        focused={focused}
        signature="create-instance"
      />
      <button
        type="button"
        className="vx-instance-card__select vx-instance-create__select"
        aria-label={t("library:createInstance")}
        onClick={onCreate}
      >
        <span className="vx-instance-create__mark" aria-hidden="true">
          <Plus size={ICON.xl} />
          <i />
          <i />
          <i />
          <i />
        </span>
        <span className="vx-instance-card__information">
          <span className="vx-instance-card__name">
            {t("library:createInstance")}
          </span>
          <span className="vx-instance-create__description">
            {t("library:createInstanceDescription")}
          </span>
        </span>
      </button>
    </article>
  );
}
