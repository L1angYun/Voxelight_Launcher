import {
  memo,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type MouseEvent,
  type Ref,
  type RefObject,
} from "react";
import { AnimatePresence, LayoutGroup, usePresence } from "motion/react";
import { useTranslation } from "react-i18next";
import {
  FolderOpen,
  Grid2X2,
  List,
  ListChecks,
  Plus,
  RotateCcw,
  SearchX,
  Upload,
} from "lucide-react";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useOverture } from "../../visual/overture/OvertureProvider";
import { command, type Config } from "../../lib/launcher";
import { errorText } from "../../lib/formatters";
import { normalizeError } from "../../lib/errors";
import type { LauncherImportResult, LauncherSource } from "../../lib/launcherSources";
import { Button, IconButton } from "../../components/ui/Button";
import { useCardGlowContainer } from "../../components/ui/CardGlow";
import { useConfirm, type ConfirmOptions } from "../../components/ui/ConfirmDialog";
import { Dialog } from "../../components/ui/Dialog";
import { useEverOpened } from "../../components/ui/useEverOpened";
import { EmptyState } from "../../components/ui/Feedback";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { LoadingSwap } from "../../components/ui/LoadingSwap";
import { Field } from "../../components/ui/Field";
import { FluidActionTray } from "../../components/ui/FluidActionTray";
import {
  InstanceCompareSheet,
  type CompareFieldSpec,
  type CompareInstanceColumn,
} from "../../components/ui/InstanceCompareSheet";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { PageToolbar } from "../../components/ui/PageToolbar";
import { SearchField } from "../../components/ui/SearchField";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Segmented } from "../../components/ui/Segmented";
import { Select } from "../../components/ui/Select";
import { useToast } from "../../components/ui/ToastProvider";
import { Workspace } from "../../components/ui/Workspace";
import { InstanceIcon } from "../../components/InstanceIcon";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { formatDate } from "../../i18n/format";
import { ICON } from "../../design/icons";
import { motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import type { Instance } from "../../lib/launcher";
import { InstanceCard } from "./InstanceCard";
import { LibraryGroup } from "./LibraryGroup";
import { InstanceDetailDrawer } from "./InstanceDetailDrawer";
import { InstanceDetailPage, type InstanceDetailPageProps } from "./InstanceDetailPage";
import { LibraryRail } from "./LibraryRail";
import { RunningStrip } from "./RunningStrip";
import { CreateInstanceDialog } from "./CreateInstanceDialog";
import { LauncherImportDialog } from "./LauncherSources";
import { InstanceIdentityProvider } from "./InstanceIdentity";
import { InterruptedInstances } from "./InterruptedInstances";
import { formatPlaytime, loaderText } from "./utils";
import {
  LIBRARY_BATCH,
  LIBRARY_FILTERS,
  folderNameFromPath,
  requestServerFolderImport,
  useLibraryInstances,
  type LibraryFolderRow,
} from "./useLibraryInstances";
import { flyDrawerIdentity, readDrawerIdentity, type DrawerIdentity, type DrawerIdentityFlight } from "./drawerIdentityFlight";
import { expandDetailWithTransition } from "./detailExpandTransition";
import { createInstanceDiscardGuard, InstanceDiscardGuardContext } from "./instanceDiscardGuard";
import type { InstanceTab } from "./types";
import "./library-grid.css";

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

type AddFolderRequest = { path: string; mode: "new" | "existing"; name: string };

function LibrarySkeleton() {
  return (
    <div className="vx-library-skeleton" aria-busy="true">
      <div className="vx-instance-sheet">
        {Array.from({ length: 6 }, (_, index) => (
          <div className="vx-instance-card vx-instance-card--skeleton" key={index} aria-hidden="true">
            <LatticePlaceholder active rows={1} delayMs={0} minHoldMs={0} />
          </div>
        ))}
      </div>
    </div>
  );
}

interface LibraryCardActions {
  openDetail: (id: string) => void;
  launchInstance: (instance: Instance) => void;
  stop: (id: string) => void;
  cancelPreparation: () => void;
  openLogs: (instance: Instance) => void;
  openFolder: (instance: Instance) => void;
  hideInstance: (instance: Instance) => void;
  recycleInstance: (id: string) => void;
  activateInstance: (instance: Instance, index: number, event: MouseEvent<HTMLButtonElement>) => void;
  toggleSelected: (id: string, index: number) => void;
}

const LibraryCardItem = memo(function LibraryCardItem({
  instance,
  index,
  view,
  current,
  running,
  preparing,
  runningStartedAt,
  now,
  checked,
  selectionMode,
  crystallizing,
  layoutOrder,
  actionsRef,
  ref,
}: {
  instance: Instance;
  index: number;
  view: "grid" | "list";
  current: boolean;
  running: boolean;
  preparing: boolean;
  runningStartedAt?: string;
  now: number;
  checked: boolean;
  selectionMode: boolean;
  crystallizing: boolean;
  layoutOrder?: string;
  actionsRef: RefObject<LibraryCardActions>;
  /** AnimatePresence measures a leaving card through it. */
  ref?: Ref<HTMLElement>;
}) {
  const onOpen = useCallback(() => actionsRef.current.openDetail(instance.id), [actionsRef, instance.id]);
  const onLaunch = useCallback(() => actionsRef.current.launchInstance(instance), [actionsRef, instance]);
  const onStop = useCallback(() => actionsRef.current.stop(instance.id), [actionsRef, instance.id]);
  const onCancel = useCallback(() => actionsRef.current.cancelPreparation(), [actionsRef]);
  const onLogs = useCallback(() => actionsRef.current.openLogs(instance), [actionsRef, instance]);
  const onOpenFolder = useCallback(() => actionsRef.current.openFolder(instance), [actionsRef, instance]);
  const onHide = useCallback(() => actionsRef.current.hideInstance(instance), [actionsRef, instance]);
  const onRecycle = useCallback(() => actionsRef.current.recycleInstance(instance.id), [actionsRef, instance.id]);
  const onActivate = useCallback(
    (event: MouseEvent<HTMLButtonElement>) => actionsRef.current.activateInstance(instance, index, event),
    [actionsRef, index, instance],
  );
  const onToggle = useCallback(() => actionsRef.current.toggleSelected(instance.id, index), [actionsRef, index, instance.id]);

  return (
    <InstanceCard
      ref={ref}
      instance={instance}
      view={view}
      current={current}
      running={running}
      preparing={preparing}
      runningStartedAt={runningStartedAt}
      now={now}
      checked={checked}
      selectionMode={selectionMode}
      crystallizing={crystallizing}
      layoutOrder={layoutOrder}
      onOpen={onOpen}
      onLaunch={onLaunch}
      onStop={onStop}
      onCancel={onCancel}
      onLogs={onLogs}
      onOpenFolder={onOpenFolder}
      onHide={onHide}
      onRecycle={onRecycle}
      onActivate={onActivate}
      onToggle={onToggle}
    />
  );
});

export function LibraryPage({
  navResetTick = 0,
  onDownloads,
  onBrowseContent,
  onOpenSettings,
  detailPresentation = "drawer",
  detailRequest,
}: {
  navResetTick?: number;
  onDownloads?: () => void;
  /** Opens Discover in bound mode for the instance whose Content tab is open. */
  onBrowseContent?: (instanceId: string) => void;
  /** Leaves for Settings › Game while keeping the instance's return path. */
  onOpenSettings?: () => void;
  detailPresentation?: "drawer" | "page";
  detailRequest?: {
    instanceId: string;
    tab?: "overview" | "content" | "worlds" | "logs" | "settings";
    report?: boolean;
    presentation?: "drawer" | "page";
    requestId: number;
  };
}) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const confirm = useConfirm();
  const { tier } = useMotionTier();
  const contentDuration = motionDuration(tier, "content");
  const {
    data,
    config,
    running,
    reload,
    refresh,
    selectInstance,
    launch,
    preparing,
    preparingInstanceId,
    selectedInstance: activeInstance,
    cancelPreparation,
    stop,
    run,
    saveConfig,
  } = useLauncher();
  const groupId = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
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
  const pendingFocusRef = useRef<{ waitingFrom?: Element | null } | null>(null);
  const [focusRequest, setFocusRequest] = useState(0);
  const tabRequestId = useRef(0);
  const [tabRequest, setTabRequest] = useState<InstanceDetailPageProps["tabRequest"]>();
  const [selectedId, setSelectedId] = useState<string>();
  const [forcePage, setForcePage] = useState(false);
  /** The drawer header read just before it grows into the full page. */
  const [expandedFromDrawer, setExpandedFromDrawer] = useState(false);
  const [recessOrigin, setRecessOrigin] = useState<number | null>(null);
  // The drawer closes with the page (spec §2.6 line 182: page exit 80 ms), so
  // the close state has to follow the stage's presence, not a local flag.
  // The same call registers the page as an exit participant; the drawer
  // releases it once its own exit has finished (see InstanceDetailDrawer).
  const [present, safeToRemove] = usePresence();
  const discardGuard = useMemo(createInstanceDiscardGuard, []);
  const [createOpen, showCreate] = useState(false);
  const [importOpen, showImport] = useState(false);
  // The creation dialog closes in the same tick its background install starts,
  // before a render could tell.
  const creating = useRef(false);
  const setCreateOpen = useCallback((open: boolean) => { creating.current = open; showCreate(open); }, []);
  const setImportOpen = useCallback((open: boolean) => { creating.current = open; showImport(open); }, []);
  const [launcherOpen, setLauncherOpen] = useState(false);
  const [launcherSource, setLauncherSource] = useState<LauncherSource | null>(null);
  const [pendingImport, setPendingImport] = useState<LauncherImportResult | null>(null);
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const [hiddenInstances, setHiddenInstances] = useState<Instance[]>([]);
  const [hiddenError, setHiddenError] = useState("");
  const [hiddenLoading, setHiddenLoading] = useState(false);
  const batchBusy = useRef(false);
  const folderRef = useRef(config.gameDirectory);
  folderRef.current = config.gameDirectory;
  const [batchPending, setBatchPending] = useState(false);
  const [revealListing, setRevealListing] = useState(false);
  const [compareOpen, setCompareOpen] = useState(false);
  const [compareIds, setCompareIds] = useState<string[]>([]);
  const [addRequest, setAddRequest] = useState<AddFolderRequest | null>(null);
  const [folderName, setFolderName] = useState("");
  const [renameTarget, setRenameTarget] = useState<LibraryFolderRow | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [removeTarget, setRemoveTarget] = useState<LibraryFolderRow | null>(null);
  const hiddenMounted = useEverOpened(hiddenOpen);
  const createMounted = useEverOpened(createOpen);
  const importMounted = useEverOpened(importOpen);
  const launcherMounted = useEverOpened(launcherOpen);
  const compareMounted = useEverOpened(compareOpen);
  const addFolderMounted = useEverOpened(addRequest !== null);
  const renameFolderMounted = useEverOpened(renameTarget !== null);
  const removeFolderMounted = useEverOpened(removeTarget !== null);
  const [removeCleanup, setRemoveCleanup] = useState(false);
  const [folderBusy, setFolderBusy] = useState(false);
  const [pageNow, setPageNow] = useState(() => Date.now());
  const { current: overtureCurrent, play } = useOverture();

  const model = useLibraryInstances({
    config,
    instances: data.instances,
    running,
    preparing,
    activeInstanceId: activeInstance?.id,
    preparingInstanceId,
    reload,
    saveConfig,
  });
  const {
    setQuery: modelSetQuery,
    clearSelection: modelClearSelection,
    exitSelection: modelExitSelection,
  } = model;
  const currentFolder = model.folders.find((folder) => folder.current);
  const disconnected = currentFolder?.available === false;
  const selectedInstance = disconnected ? undefined : data.instances.find((instance) => instance.id === selectedId);
  const detailKey = selectedInstance ? `instance:${selectedInstance.id}` : null;
  const isFullPageActive = Boolean(selectedInstance && (forcePage || detailPresentation === "page"));
  const isDrawerActive = Boolean(selectedInstance && !isFullPageActive);
  const visibleIds = model.visibleInstances.map((instance) => instance.id);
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
    if (historyState().vxDrawerSession !== session) return;
    window.history.replaceState(
      { ...historyState(), vxLibraryDrawer: instanceId, vxDrawerSession: session } satisfies DrawerHistoryState,
      "",
    );
  }, []);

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
    return [...(root?.querySelectorAll<HTMLElement>(".vx-instance-card") ?? [])]
      .find((card) => card.dataset.instanceId === id);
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
    const drawerBounds = drawer.getBoundingClientRect();
    const hostBounds = host.getBoundingClientRect();
    const shift = drawerBounds.right - hostBounds.right;
    const target = readDrawerIdentity(drawer.querySelector<HTMLElement>(".vx-detail-header__identity"), "header",
      ({ x, y, width, height }) => ({ x: x - shift, y, width, height }));
    if (target) flightRef.current = flyDrawerIdentity(host, origin, target, "open", layer, clearFlight, hostBounds);
  }, [clearFlight, tier]);

  // The drawer sheet grows into the full page (detailExpandTransition). The
  // page's icon stays out of the shared layout, which would otherwise fly it in
  // from the card hidden behind the drawer.
  const openFullPage = useCallback<NonNullable<InstanceDetailPageProps["onOpenFullPage"]>>((tab, report) => {
    cancelIdentityFlight();
    expandDetailWithTransition(() => {
      setTabRequest({ tab, report, id: ++tabRequestId.current });
      setExpandedFromDrawer(true);
      setForcePage(true);
    }, tier === "full");
  }, [cancelIdentityFlight, tier]);

  useLayoutEffect(() => {
    if (!isFullPageActive && expandedFromDrawer) setExpandedFromDrawer(false);
  }, [expandedFromDrawer, isFullPageActive]);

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

  const openDetail = useCallback((id: string, page = forcePage, tab?: InstanceTab, report?: boolean) => {
    if (!detailKey) {
      listScroll.current = rootRef.current?.closest("main")?.scrollTop ?? 0;
      openerIdRef.current = id;
      if (!page && detailPresentation !== "page") {
        cancelIdentityFlight();
        if (tier === "full" && typeof Element.prototype.animate === "function") {
          flightOriginRef.current = readDrawerIdentity(findCard(id), "card");
        }
        measureRecessOrigin();
      }
    }
    resetReturn.current = false;
    setTabRequest(tab ? { tab, report, id: ++tabRequestId.current } : undefined);
    setSelectedId(id);
    if (!page && detailPresentation !== "page") pushDrawerHistory(id);
  }, [cancelIdentityFlight, detailKey, detailPresentation, findCard, forcePage, measureRecessOrigin, pushDrawerHistory, tier]);

  const openDetailRef = useRef(openDetail);
  openDetailRef.current = openDetail;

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
    setForcePage(false);
  }, [cancelIdentityFlight, releaseDrawerHistory, tier]);

  /** The full page's Back: unsaved settings are asked about first, as the drawer does. */
  const leaveFullPage = useCallback(() => {
    const leaving = previousDetail.current?.key;
    const allowed = discardGuard.confirm();
    if (allowed === true) closeDetail();
    else void allowed.then((ok) => { if (ok && previousDetail.current?.key === leaving) closeDetail(); });
  }, [closeDetail, discardGuard]);

  useEffect(() => {
    listenForDrawerBack();
    const onPopState = (event: PopStateEvent) => {
      if (drawerHistory.consumed.has(event)) return;
      const session = drawerSessionRef.current;
      const state = event.state as DrawerHistoryState | null;
      if (session === null || state?.vxDrawerSession === session) return;
      if (discardGuard.isDirty() || pendingBackConfirmRef.current === session) {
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
      if (detailKey && discardGuard.isDirty()) {
        leaveFullPage();
        return;
      }
      if (main) main.scrollTop = 0;
      resetReturn.current = true;
      releaseDrawerHistory();
      setSelectedId(undefined);
      setForcePage(false);
      if (detailKey) return;
      modelSetQuery("");
      modelClearSelection();
      modelExitSelection();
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
  }, [
    clearFlight, contentDuration, detailKey, discardGuard, findCard, isFullPageActive, leaveFullPage, modelClearSelection,
    modelExitSelection, modelSetQuery, navResetTick, pushDrawerHistory, releaseDrawerHistory,
    selectedId, selectedInstance,
  ]);

  // Keep the background marks in step with ArrowUp and ArrowDown in the drawer.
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
  }, [drawerCardId, findCard, measureRecessOrigin, model.visibleInstances, model.view]);

  // An explicit instance intent (bar anchor, palette, Settings override) opens
  // the drawer or full page and its requested tab without changing the drawer's
  // own history contract.
  const handledIntent = useRef(0);
  useEffect(() => {
    if (!detailRequest || detailRequest.requestId === handledIntent.current) return;
    handledIntent.current = detailRequest.requestId;
    const page = detailRequest.presentation === "page" || detailPresentation === "page";
    setForcePage(page);
    openDetail(detailRequest.instanceId, page, detailRequest.tab, detailRequest.report);
  }, [detailPresentation, detailRequest, openDetail]);

  // After a batch action the tray leaves and focus goes to the first remaining
  // card, or the page heading when the folder is empty.
  const firstVisibleId = model.visibleInstances[0]?.id;
  const takePendingFocus = useCallback(() => {
    const pending = pendingFocusRef.current;
    if (!pending) return;
    const root = rootRef.current, active = document.activeElement;
    // Whoever types, or went elsewhere while the request waited, keeps the focus.
    if (active?.matches("input, textarea") || ("waitingFrom" in pending && active !== pending.waitingFrom && active !== document.body)) {
      pendingFocusRef.current = null;
      return;
    }
    // Not the first one in the document: the hidden card is still fading out there.
    const card = firstVisibleId && findCard(firstVisibleId)?.querySelector<HTMLElement>(".vx-instance-card__select");
    // While the list changes its view or loads, its cards cannot take the focus,
    // and a new one is not there yet. The next list asks again.
    if (firstVisibleId && (card || root?.querySelector(".vx-library-listing"))?.closest("[inert]")) {
      if (!("waitingFrom" in pending)) pending.waitingFrom = active;
      return;
    }
    pendingFocusRef.current = null;
    const heading = root?.querySelector<HTMLElement>(".vx-library-page h1");
    (card || heading)?.focus({ preventScroll: true });
  }, [findCard, firstVisibleId]);
  useLayoutEffect(takePendingFocus, [takePendingFocus, focusRequest, model.visibleInstances, model.selectionMode, model.busyPath]);

  useEffect(() => {
    if (!model.strip || model.strip.kind !== "running") return;
    const timer = window.setInterval(() => setPageNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [model.strip?.kind, model.strip?.startedAt]);

  async function launchInstance(instance: Instance) {
    // One launch is prepared at a time. A second press keeps the selection, and
    // the controller answers it with the name of the game it is preparing.
    if (!preparing) selectInstance(instance.id);
    await launch(instance.id);
  }

  function activateInstance(instance: Instance, index: number, event: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }) {
    if (model.selectionMode || event.ctrlKey || event.metaKey || event.shiftKey) {
      model.toggleSelected(instance.id, index, event.shiftKey);
      return;
    }
    openDetail(instance.id);
  }

  function openInstanceAtTab(instance: Instance | undefined, tab: InstanceTab) {
    if (instance) openDetail(instance.id, forcePage, tab);
  }

  function onGridKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.defaultPrevented) return;
    if (event.target instanceof Element
      && event.target.closest("input, textarea, select, [contenteditable='true'], dialog[open]")) return;
    if (event.key === "Escape" && model.selectionMode) {
      event.preventDefault();
      if (model.selectedCount > 0) model.clearSelection();
      else model.exitSelection();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a" && model.selectionMode) {
      event.preventDefault();
      model.selectAllVisible();
      return;
    }
    const target = event.target instanceof HTMLElement
      ? event.target.closest<HTMLButtonElement>(".vx-instance-card__select")
      : null;
    if (!target) return;
    const id = target.closest<HTMLElement>("[data-instance-id]")?.dataset.instanceId;
    const index = id ? visibleIds.indexOf(id) : -1;
    if (index < 0) return;
    if (event.key === " " && model.selectionMode) {
      event.preventDefault();
      model.toggleSelected(id!, index);
      return;
    }
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const grid = gridRef.current?.querySelector<HTMLElement>(".vx-instance-sheet");
    const columns = grid
      ? Math.max(1, getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean).length)
      : 1;
    const next = event.key === "Home" ? 0
      : event.key === "End" ? visibleIds.length - 1
        : event.key === "ArrowLeft" ? Math.max(0, index - 1)
          : event.key === "ArrowRight" ? Math.min(visibleIds.length - 1, index + 1)
            : event.key === "ArrowUp" ? Math.max(0, index - columns)
              : Math.min(visibleIds.length - 1, index + (model.view === "list" ? 1 : columns));
    const nextId = visibleIds[next];
    if (!nextId) return;
    findCard(nextId)?.querySelector<HTMLElement>(".vx-instance-card__select")?.focus();
  }

  /**
   * Applies one command to each instance in turn. The ones done before a
   * failure stay done, so the list is always read again and only the rest
   * stays selected for another try.
   */
  async function applyToInstances(labelKey: string, ids: readonly string[], act: (id: string) => Promise<unknown>) {
    if (!ids.length || batchBusy.current) return;
    batchBusy.current = true;
    setBatchPending(true);
    const from = document.activeElement, folder = folderRef.current;
    let done = 0;
    try {
      await run(labelKey, async () => {
        for (const id of ids) {
          await act(id);
          done += 1;
        }
      });
      if (done > 0) await refresh();
    } finally {
      batchBusy.current = false;
      setBatchPending(false);
    }
    if (done < ids.length) return;
    model.exitSelection();
    // Whoever went to another folder or another instance meanwhile keeps the
    // focus. The tick box of that instance leaves with the selection mode.
    const active = document.activeElement, other = active?.closest<HTMLElement>("[data-instance-id]");
    if (folderRef.current !== folder) return;
    if (active !== from && other && !ids.includes(other.dataset.instanceId!)) {
      if (active!.matches("input")) other.querySelector<HTMLElement>(".vx-instance-card__select")?.focus({ preventScroll: true });
      return;
    }
    pendingFocusRef.current = {};
    setFocusRequest((count) => count + 1);
  }

  /** Hiding keeps the record and the files; Show hidden instances brings the instance back. */
  const hideInstances = (instances: readonly Instance[]) => applyToInstances("instance.hide",
    instances.map((instance) => instance.id), (id) => command("remove_instance", { instanceId: id, hide: true }));

  const recycle = (ids: readonly string[]) => applyToInstances("instance.delete", ids, (id) =>
    command("delete_instance", { instanceId: id, confirmed: true, permanent: false }));

  async function recycleSelected() {
    if (model.selectedCount === 0 || batchBusy.current) return;
    const count = model.selectedCount;
    const options: ConfirmOptions = {
      title: t("library:recycleTitle", { count }),
      message: t("library:deleteRecycleHint"),
      confirmLabel: t("library:recycle"),
      cancelLabel: t("common:actions.cancel"),
      tone: "danger",
    };
    if (!(await confirm(options.message, options))) return;
    await recycle(model.selectedInstances.map((instance) => instance.id));
  }

  async function openHidden() {
    setHiddenError("");
    setHiddenLoading(true);
    try {
      setHiddenInstances(await command<Instance[]>("list_hidden_instances"));
    } catch (cause) {
      const normalized = normalizeError(cause);
      setHiddenInstances([]);
      setHiddenError(errorText(normalized.code, t, normalized.params));
    } finally {
      setHiddenLoading(false);
      setHiddenOpen(true);
    }
  }

  const hiddenClose = useRef<HTMLButtonElement>(null);

  async function restoreHidden(instance: Instance, trigger: HTMLButtonElement) {
    await run("instance.restore", async () => {
      await command("restore_instance", { instanceId: instance.id });
      if (trigger.isConnected && document.activeElement === trigger && trigger.closest("dialog[open]")) {
        const row = trigger.closest("li");
        const next = row?.nextElementSibling ?? row?.previousElementSibling;
        (next?.querySelector<HTMLButtonElement>("button") ?? hiddenClose.current)?.focus();
      }
      setHiddenInstances((list) => list.filter((item) => item.id !== instance.id));
      await refresh();
    });
  }

  // Read when a background install ends, long after the render that started it.
  const pageIdle = useRef<() => boolean>(() => false);
  pageIdle.current = () => rootRef.current !== null && !creating.current && selectedId === undefined
    && !model.selectionMode && !launcherOpen && !compareOpen && !hiddenOpen
    && !addRequest && !renameTarget && !removeTarget;

  /** The creation dialog has already read the list again and settled the selection. */
  function installed(versionId: string, instanceId?: string) {
    // Open the new instance only where the user still waits for it; anything
    // they opened meanwhile, with its unsaved edits, stays.
    if (instanceId && pageIdle.current()) openDetailRef.current(instanceId);
    play({
      id: `instance-installed-${instanceId ?? versionId}-${Date.now()}`,
      kind: "instance-installed",
      targetId: instanceId,
    });
  }

  async function addGameFolder(source: LauncherSource, activate = false): Promise<boolean> {
    const saved = await model.addFolder(source.path, source.label || folderNameFromPath(source.path));
    if (saved && activate) await model.switchFolder(source.path);
    return saved;
  }

  async function imported(result: LauncherImportResult, isCurrent: () => boolean) {
    await refresh();
    if (!isCurrent()) return;
    selectInstance(result.instance.id);
    play({ id: `instance-imported-${result.instance.id}`, kind: "instance-installed", targetId: result.instance.id });
    if (result.warnings.length === 0) {
      setLauncherOpen(false);
      openDetail(result.instance.id);
      return;
    }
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

  async function chooseFolder(mode: "new" | "existing") {
    try {
      const picked = await command<string[] | null>("choose_launcher_path", {
        purpose: "gameDirectory",
        suggestedName: undefined,
      });
      const path = Array.isArray(picked) ? picked[0] : undefined;
      if (!path) return;
      setAddRequest({ path, mode, name: folderNameFromPath(path) });
      setFolderName(folderNameFromPath(path));
    } catch (cause) {
      const normalized = normalizeError(cause);
      toast.notify({ message: errorText(normalized.code, t, normalized.params), kind: "error" });
    }
  }

  function addFolder(mode: "new" | "existing") {
    void chooseFolder(mode);
  }

  async function submitAddFolder() {
    if (!addRequest || !folderName.trim()) return;
    setFolderBusy(true);
    const ok = await model.addFolder(addRequest.path, folderName.trim());
    setFolderBusy(false);
    if (ok) setAddRequest(null);
  }

  async function submitRename() {
    if (!renameTarget || !renameValue.trim()) return;
    setFolderBusy(true);
    const ok = await model.renameFolder(renameTarget.path, renameValue.trim());
    setFolderBusy(false);
    if (ok) setRenameTarget(null);
  }

  async function submitRemove() {
    if (!removeTarget) return;
    setFolderBusy(true);
    const ok = await model.removeFolder(removeTarget.path, removeCleanup);
    setFolderBusy(false);
    if (!ok) return;
    setRemoveTarget(null);
    focusFolderAfterRemoval.current = true;
  }
  // The dialog gives focus back to the menu of the row it was opened from, and
  // that row is gone with the folder.
  const focusFolderAfterRemoval = useRef(false);
  useEffect(() => {
    if (!focusFolderAfterRemoval.current || removeTarget) return;
    focusFolderAfterRemoval.current = false;
    const active = document.activeElement;
    if (active && active !== document.body && !active.closest("dialog:not([open])")) return;
    (rootRef.current?.querySelector<HTMLElement>('.vx-library-folder [role="option"][aria-selected="true"]')
      ?? rootRef.current?.querySelector<HTMLElement>(".vx-library-page h1"))?.focus({ preventScroll: true });
  }, [removeTarget]);

  const compareFields = useMemo<CompareFieldSpec[]>(() => [
    { key: "version", label: t("library:compare.fields.version") },
    { key: "loader", label: t("library:compare.fields.loader") },
    { key: "playtime", label: t("library:compare.fields.playtime") },
    { key: "lastPlayed", label: t("library:compare.fields.lastPlayed") },
    { key: "memory", label: t("library:compare.fields.memory") },
  ], [t]);
  const compareColumns = useMemo<CompareInstanceColumn[]>(() => {
    if (!compareOpen) return [];
    return model.folderInstances.map((instance) => {
      const memory = instance.memoryMode === "auto"
        ? t("library:compare.memoryAuto")
        : instance.maxMemoryMb
          ? `${instance.maxMemoryMb} MB`
          : t("library:compare.memoryInherit");
      return {
        id: instance.id,
        name: instance.name,
        icon: <InstanceIcon instance={instance} />,
        profile: instance,
        values: {
          version: "",
          loader: loaderText(instance, t),
          playtime: formatPlaytime(instance.totalPlayTime, t),
          lastPlayed: instance.lastPlayed
            ? formatDate(instance.lastPlayed, i18n.language)
            : t("library:compare.neverPlayed"),
          memory,
        },
      };
    });
  }, [compareOpen, i18n.language, model.folderInstances, t]);

  const summary = t("library:summary", {
    folder: currentFolder?.name ?? (config.gameDirectory || t("library:folders")),
    count: model.totalCount,
    running: model.runningCount,
  });
  const folderNamePlaceholder = t("library:folderName.placeholder");
  const headingId = useId();
  // The empty folder hides the toolbar, so its folder actions move up to the
  // page header; the non-empty toolbar keeps the same menu in its overflow slot.
  const moreMenu = (
    <MenuButton className="vx-library-toolbar__more vx-library-more" label={t("library:moreActions")} size="sm" minimumWidth={224}>
      <MenuItem onSelect={() => void openHidden()}>{t("library:showHiddenInstances")}</MenuItem>
      <MenuItem onSelect={() => void model.openFolder(config.gameDirectory)}>{t("library:openFolder")}</MenuItem>
      <MenuItem onSelect={() => void model.rescan(config.gameDirectory)}>{t("library:refresh")}</MenuItem>
    </MenuButton>
  );

  const cardActionsRef = useRef<LibraryCardActions>(null!);
  cardActionsRef.current = {
    openDetail: (id) => openDetail(id),
    launchInstance: (instance) => { void launchInstance(instance); },
    stop: (id) => { void stop(id); },
    cancelPreparation: () => { void cancelPreparation(); },
    openLogs: (instance) => openInstanceAtTab(instance, "logs"),
    openFolder: (instance) => { void model.openFolder(instance.gameFolder || config.gameDirectory); },
    hideInstance: (instance) => void hideInstances([instance]),
    recycleInstance: (id) => {
      const options: ConfirmOptions = {
        title: t("library:recycleTitle", { count: 1 }),
        message: t("library:deleteRecycleHint"),
        confirmLabel: t("library:recycle"),
        cancelLabel: t("common:actions.cancel"),
        tone: "danger",
      };
      void confirm(options.message, options).then((allowed) => { if (allowed) void recycle([id]); });
    },
    activateInstance,
    toggleSelected: (id, index) => model.toggleSelected(id, index),
  };

  // Groups and cards glide to their new places together, so a heading never
  // arrives before its cards. A long list is not measured for every change: it
  // moves only when it becomes a short one, or the other way round.
  const layoutOrder = tier !== "full" ? undefined
    : visibleIds.length > 40 ? "long" : [model.sort, model.view, model.groupBy, ...visibleIds].join(" ");
  const visibleIndex = new Map(visibleIds.map((id, index) => [id, index]));
  const cardNode = (instance: Instance) => {
    const index = visibleIndex.get(instance.id) ?? 0;
    const runningGame = running.find((game) => game.instanceId === instance.id);
    return (
      <LibraryCardItem
        key={instance.id}
        instance={instance}
        index={index}
        view={model.view}
        current={instance.id === activeInstance?.id}
        running={Boolean(runningGame)}
        preparing={preparing && preparingInstanceId === instance.id}
        runningStartedAt={runningGame?.startedAt}
        now={runningGame ? pageNow : 0}
        checked={model.selectedIds.has(instance.id)}
        selectionMode={model.selectionMode}
        crystallizing={overtureCurrent?.kind === "instance-installed" && overtureCurrent.targetId === instance.id}
        layoutOrder={layoutOrder}
        actionsRef={cardActionsRef}
      />
    );
  };

  const listing = (
    <div className="vx-library-content" data-view={model.view}>
      {disconnected ? (
        <div className="vx-panel vx-library-empty-panel">
          <EmptyState
            icon={<FolderOpen size={ICON.lg} />}
            title={t("library:driveDisconnected")}
            description={t("library:driveHint")}
            action={
              <Button variant="secondary" icon={<RotateCcw size={ICON.md} />} onClick={() => void model.rescan(config.gameDirectory)}>
                {t("library:refresh")}
              </Button>
            }
          />
        </div>
      ) : !model.totalCount ? (
        <div className="vx-panel vx-library-empty-panel">
          <EmptyState
            graphic="blueprint"
            title={t("library:emptyFolder")}
            description={t("library:emptyBody")}
            action={
              <div className="vx-library-empty-actions">
                <Button
                  variant="primary"
                  icon={<Plus size={ICON.md} />}
                  onClick={() => setCreateOpen(true)}
                >
                  {t("library:createInstance")}
                </Button>
                <Button variant="secondary" icon={<Upload size={ICON.md} />} onClick={() => setImportOpen(true)}>
                  {t("library:importPack")}
                </Button>
                <Button variant="ghost" onClick={() => setLauncherOpen(true)}>
                  {t("library:addOrImport.importGame")}
                </Button>
              </div>
            }
          />
        </div>
      ) : (
        <>
          {model.filteredCount === 0 ? (
            <div className="vx-library-no-results vx-arrive">
              <EmptyState
                variant="inline"
                icon={<SearchX size={ICON.lg} />}
                title={model.query.trim()
                  ? t("library:noSearchResults", { query: model.query.trim() })
                  : t("library:noFilterResults")}
                description={t("library:noSearchDescription")}
                action={
                  <Button
                    variant="secondary"
                    size="md"
                    onClick={() => {
                      model.setQuery("");
                      model.setFilter("all");
                    }}
                  >
                    {t("library:clearSearch")}
                  </Button>
                }
              />
            </div>
          ) : null}
          {/* What a search drops fades where it stood, out of the others' way. The mode
              stays the same for every length and tier: a card that mounted in another
              one could not be taken out of the flow later. */}
          <AnimatePresence initial={false} mode="popLayout" presenceAffectsLayout={false}>
            {model.groups.map((group) => (
              <LibraryGroup
                key={group.id}
                layoutOrder={layoutOrder}
                headingId={`${headingId}-${group.id}`}
                label={group.label}
                count={group.instances.length}
              >
                <div
                  className={cn("vx-instance-sheet vx-arrive", `vx-instance-sheet--${model.view}`, model.view === "list" && "vx-instance-sheet--list")}
                  data-view={model.view}
                >
                  <AnimatePresence initial={false} mode="popLayout" presenceAffectsLayout={false} propagate>{group.instances.map(cardNode)}</AnimatePresence>
                </div>
              </LibraryGroup>
            ))}
          </AnimatePresence>
          {model.hasMore ? (
            <div className="vx-library-more-row">
              <Button variant="secondary" size="md" onClick={() => { model.showMore(); }}>
                {t("library:showMore", {
                  count: Math.min(LIBRARY_BATCH, model.filteredCount - model.visibleInstances.length),
                  remaining: model.filteredCount - model.visibleInstances.length,
                })}
              </Button>
            </div>
          ) : null}
        </>
      )}
    </div>
  );

  const content = isFullPageActive && selectedInstance ? (
    <InstanceDiscardGuardContext.Provider value={discardGuard}>
      <InstanceDetailPage
        key={detailKey}
        instance={selectedInstance}
        running={model.runningIds.has(selectedInstance.id)}
        tabRequest={tabRequest}
        onBack={leaveFullPage}
        onDeleted={closeDetail}
        onChanged={reload}
        onLaunch={() => void launchInstance(selectedInstance)}
        onBrowseContent={onBrowseContent ? () => onBrowseContent(selectedInstance.id) : undefined}
        onOpenSettings={onOpenSettings}
        sharedIdentity={!expandedFromDrawer}
      />
    </InstanceDiscardGuardContext.Provider>
  ) : (
    <>
      <PageShell
        className="vx-library-page vx-library-stage"
        data-drill-return={revealListing && contentDuration > 0 ? "" : undefined}
        data-drawer-recessed={isDrawerActive ? "true" : undefined}
        data-library-view={model.view}
        data-folder-path={config.gameDirectory}
        inert={isDrawerActive || undefined}
        style={recessOrigin === null ? undefined : { "--vx-recess-origin": `${recessOrigin}px` } as CSSProperties}
        onAnimationEnd={(event) => { if (event.animationName === "vx-library-content-reveal") setRevealListing(false); }}
        onKeyDown={(event) => {
          if (event.defaultPrevented || !model.selectionMode) return;
          const target = event.target instanceof Element ? event.target : null;
          if (target?.closest("dialog[open], .vx-anchored-popup")) return;
          if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
          if (event.key === "Escape") {
            event.preventDefault();
            if (model.selectedCount > 0) model.clearSelection();
            else model.exitSelection();
          } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a") {
            event.preventDefault();
            model.selectAllVisible();
          }
        }}
      >
        <PageHeader
          title={t("library:title")}
          description={disconnected ? currentFolder.name : summary}
          actions={
            <div className="vx-library-commandbar__actions">
              <MenuButton
                className="vx-library-import"
                label={t("library:import.action")}
                size="md"
                minimumWidth={224}
              >
                <MenuItem onSelect={() => { setLauncherSource(null); setPendingImport(null); setLauncherOpen(true); }}>
                  {t("library:import.game")}
                </MenuItem>
                <MenuItem onSelect={() => setImportOpen(true)}>{t("library:import.modpackFile")}</MenuItem>
                <MenuItem onSelect={() => requestServerFolderImport(t)}>{t("library:import.server")}</MenuItem>
              </MenuButton>
              {model.totalCount > 0 ? (
                <Button
                  variant="primary"
                  size="md"
                  icon={<Plus size={ICON.md} />}
                  onClick={() => setCreateOpen(true)}
                >
                  {t("library:createInstance")}
                </Button>
              ) : moreMenu}
            </div>
          }
        />
        {model.totalCount > 0 ? (
        <PageToolbar
          className="vx-library-toolbar vx-library-commandbar"
          label={t("library:toolbar")}
          search={
            model.totalCount > 0 ? (
              <SearchField
                label={t("library:search")}
                placeholder={t("library:searchPlaceholder")}
                value={model.query}
                onChange={(value) => { model.setQuery(value); }}
                registerCtrlF
                shortcutPriority={2}
              />
            ) : undefined
          }
          filters={
            model.totalCount > 0 ? (
              <>
                <Select
                  className="vx-library-group-select"
                  aria-label={t("library:group.label")}
                  value={model.groupBy}
                  onChange={(value) => { model.setGroupBy(value as "category" | "loader" | "none"); }}
                  options={[
                    { value: "category", label: t("library:group.category") },
                    { value: "loader", label: t("library:group.loader") },
                    { value: "none", label: t("library:group.none") },
                  ]}
                />
                <Select
                  className="vx-library-sort-select"
                  aria-label={t("library:sort")}
                  value={model.sort}
                  onChange={(value) => { model.setSort(value as "recent" | "name" | "version"); }}
                  options={[
                    { value: "recent", label: t("library:sortRecent") },
                    { value: "name", label: t("library:sortName") },
                    { value: "version", label: t("library:sortVersion") },
                  ]}
                />
                <Segmented
                  className="vx-library-view"
                  semantic="toggle"
                  label={t("library:viewLabel")}
                  value={model.view}
                  onChange={(value) => { model.setView(value); }}
                  options={[
                    { value: "grid", label: <span className="sr-only">{t("library:gridView")}</span>, icon: <Grid2X2 size={ICON.md} /> },
                    { value: "list", label: <span className="sr-only">{t("library:listView")}</span>, icon: <List size={ICON.md} /> },
                  ]}
                />
                <IconButton
                  size="sm"
                  variant="secondary"
                  label={t("library:select")}
                  aria-pressed={model.selectionMode}
                  icon={<ListChecks size={ICON.md} />}
                  onClick={() => {
                    if (model.selectionMode) model.exitSelection();
                    else model.beginSelection();
                  }}
                />
              </>
            ) : undefined
          }
          overflow={moreMenu}
        />
        ) : null}
        <RunningStrip
          strip={model.strip}
          now={pageNow}
          onCancel={() => void cancelPreparation()}
          onStop={() => void stop(model.strip?.instance?.id)}
          onLogs={() => openInstanceAtTab(model.strip?.instance, "logs")}
          onShow={() => { if (model.strip?.instance) openDetail(model.strip.instance.id); }}
        />
        <Collapse open={Boolean(model.folderError)}>
          <Notice
            tone="danger"
            className="vx-library-error"
            actions={
              <>
                <Button variant="secondary" size="sm" onClick={() => void model.retryFolderAction()}>
                  {t("common:actions.retry")}
                </Button>
                <Button variant="ghost" size="sm" icon={<FolderOpen size={ICON.sm} />} onClick={() => void model.openFolder(config.gameDirectory)}>
                  {t("library:openFolder")}
                </Button>
              </>
            }
          >
            {model.folderError}
          </Notice>
        </Collapse>
        <InterruptedInstances instances={data.instances} onRecovered={refresh} />
        <Workspace className="vx-library-workspace">
          <LibraryRail
            folders={model.folders}
            busyPath={model.busyPath}
            filter={model.filter}
            onFilter={model.setFilter}
            onSwitch={(path) => void model.switchFolder(path)}
            onRename={(folder) => { setRenameTarget(folder); setRenameValue(folder.label || folder.name); }}
            onRestore={(folder) => void model.restoreName(folder.path)}
            onMove={(from, to) => void model.reorderFolder(from, to)}
            onOpen={(folder) => void model.openFolder(folder.path)}
            onRescan={(folder) => void model.rescan(folder.path)}
            onRemove={(folder) => { setRemoveTarget(folder); setRemoveCleanup(false); }}
            onHidden={() => void openHidden()}
            onAddFolder={(mode) => addFolder(mode)}
            onImportLauncher={() => { setLauncherSource(null); setPendingImport(null); setLauncherOpen(true); }}
            onImportModpack={() => setImportOpen(true)}
          />
          <div
            className="vx-library-main"
            ref={gridRef}
            onKeyDown={onGridKeyDown}
          >
            {/* A folder switch fades the old cards out under the skeleton, and the
                skeleton dissolves over the new cards as they arrive. The swap sits
                outside the keyed panel, so the panel's remount on the new folder
                does not take the skeleton with it. */}
            <LoadingStatus active={Boolean(model.busyPath)} visuallyHidden>{t("library:loading")}</LoadingStatus>
            <LoadingSwap loading={Boolean(model.busyPath)} placeholder={<LibrarySkeleton />}>
              <SectionPanel
                key={config.gameDirectory}
                order={LIBRARY_FILTERS.indexOf(model.filter)}
                axis="y"
                className="vx-library-listing"
                selectionKey={`${config.gameDirectory}\u0000${model.groupBy}\u0000${model.filter}\u0000${model.view}`}
                aria-busy={model.busyPath !== null || undefined}
                onArrive={takePendingFocus}
              >
                {listing}
              </SectionPanel>
            </LoadingSwap>
            {model.selectionMode ? (
              <FluidActionTray
                sticky
                empty={model.selectedCount === 0}
                statusText={model.selectedCount > 0
                  ? t("library:selected", { count: model.selectedCount })
                  : t("library:selectHint")}
              >
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={model.selectedCount < 2 || model.selectedCount > 3}
                  onClick={() => { setCompareIds(model.selectedInstances.map((instance) => instance.id)); setCompareOpen(true); }}
                >
                  {t("library:compare.action")}
                </Button>
                <Button variant="secondary" size="sm" disabled={model.selectedCount === 0 || batchPending} onClick={() => void hideInstances(model.selectedInstances)}>
                  {t("library:hide")}
                </Button>
                <Button variant="ghost" size="sm" tone="danger" disabled={model.selectedCount === 0 || batchPending} onClick={() => void recycleSelected()}>
                  {t("library:recycle")}
                </Button>
                <Button variant="ghost" size="sm" onClick={model.exitSelection}>
                  {t("library:batchClear")}
                </Button>
              </FluidActionTray>
            ) : null}
          </div>
        </Workspace>
        {hiddenMounted ? (
          <Dialog
            open={hiddenOpen}
            onOpenChange={setHiddenOpen}
            title={t("library:hiddenInstancesTitle")}
            description={t("library:hiddenInstancesDescription")}
            footer={<Button ref={hiddenClose} variant="ghost" onClick={() => setHiddenOpen(false)}>{t("common:actions.close")}</Button>}
          >
            {hiddenError ? (
              <Notice tone="danger" actions={<Button variant="secondary" size="sm" loading={hiddenLoading} onClick={() => void openHidden()}>{t("common:actions.retry")}</Button>}>
                {hiddenError}
              </Notice>
            ) : null}
            {hiddenInstances.length ? (
              <ul className="vx-hidden-instances">
                {hiddenInstances.map((instance) => (
                  <li key={instance.id}>
                    <span>
                      <strong>{instance.name}</strong>
                      <small>{instance.versionId}</small>
                    </span>
                    <Button
                      variant="secondary"
                      size="sm"
                      icon={<RotateCcw size={ICON.sm} />}
                      onClick={event => void restoreHidden(instance, event.currentTarget)}
                    >
                      {t("library:restoreInstance")}
                    </Button>
                  </li>
                ))}
              </ul>
            ) : hiddenError ? null : <p>{t("library:noHiddenInstances")}</p>}
          </Dialog>
        ) : null}
        {createMounted ? (
          <CreateInstanceDialog
            open={createOpen}
            onOpenChange={setCreateOpen}
            onInstalled={installed}
            onDownloads={onDownloads}
          />
        ) : null}
        {importMounted ? (
          <CreateInstanceDialog
            open={importOpen}
            onOpenChange={setImportOpen}
            onInstalled={installed}
            onDownloads={onDownloads}
            initialMode="import"
            onImportFromLauncher={() => {
              setImportOpen(false);
              setLauncherSource(null);
              setPendingImport(null);
              setLauncherOpen(true);
            }}
          />
        ) : null}
        {launcherMounted ? (
          <LauncherImportDialog
            open={launcherOpen}
            onOpenChange={closeLauncher}
            initialSource={launcherSource}
            configuredFolders={
              config.gameFolders.length ? config.gameFolders.map((folder) => folder.path) : [config.gameDirectory]
            }
            activeFolder={config.gameDirectory}
            onAddGameFolder={addGameFolder}
            onImported={imported}
          />
        ) : null}
        {compareMounted ? (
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
            initialSelection={compareIds}
          />
        ) : null}
        {addFolderMounted ? (
          <Dialog
            open={addRequest !== null}
            onOpenChange={(open) => { if (!open && !folderBusy) setAddRequest(null); }}
            title={addRequest?.mode === "new" ? t("library:folderName.newTitle") : t("library:folderName.existingTitle")}
            description={t("library:folderName.description")}
            closeLabel={t("common:a11y.closeDialog")}
            footer={
              <>
                <Button variant="ghost" disabled={folderBusy} onClick={() => setAddRequest(null)}>
                  {t("common:actions.cancel")}
                </Button>
                <Button
                  variant="primary"
                  disabled={folderBusy || !folderName.trim()}
                  onClick={() => void submitAddFolder()}
                >
                  {t("library:folderName.add")}
                </Button>
              </>
            }
          >
            <Field label={t("library:folderName.label")} htmlFor="vx-library-folder-name">
              <input
                id="vx-library-folder-name"
                value={folderName}
                placeholder={folderNamePlaceholder}
                maxLength={60}
                onChange={(event) => setFolderName(event.target.value)}
                onKeyDown={(event) => { if (event.key === "Enter") void submitAddFolder(); }}
              />
            </Field>
            <p className="vx-library-dialog-path" title={addRequest?.path}>{addRequest?.path}</p>
          </Dialog>
        ) : null}
        {renameFolderMounted ? (
          <Dialog
            open={renameTarget !== null}
            onOpenChange={(open) => { if (!open && !folderBusy) setRenameTarget(null); }}
            title={t("library:renameFolder.title")}
            description={t("library:renameFolder.description")}
            closeLabel={t("common:a11y.closeDialog")}
            footer={
              <>
                <Button variant="ghost" disabled={folderBusy} onClick={() => setRenameTarget(null)}>
                  {t("common:actions.cancel")}
                </Button>
                <Button
                  variant="primary"
                  disabled={folderBusy || !renameValue.trim()}
                  onClick={() => void submitRename()}
                >
                  {t("library:renameFolder.save")}
                </Button>
              </>
            }
          >
            <Field label={t("library:renameFolder.label")} htmlFor="vx-library-rename">
              <input
                id="vx-library-rename"
                value={renameValue}
                maxLength={60}
                onChange={(event) => setRenameValue(event.target.value)}
                onKeyDown={(event) => { if (event.key === "Enter") void submitRename(); }}
              />
            </Field>
            <p className="vx-library-dialog-path" title={renameTarget?.path}>{renameTarget?.path}</p>
          </Dialog>
        ) : null}
        {removeFolderMounted ? (
          <Dialog
            open={removeTarget !== null}
            onOpenChange={(open) => { if (!open && !folderBusy) setRemoveTarget(null); }}
            title={t("library:removeFolder.title", { name: removeTarget?.name ?? "" })}
            description={t("library:removeFolder.body")}
            closeLabel={t("common:a11y.closeDialog")}
            footer={
              <>
                <Button variant="ghost" disabled={folderBusy} onClick={() => setRemoveTarget(null)}>
                  {t("common:actions.cancel")}
                </Button>
                <Button variant="primary" tone="danger" loading={folderBusy} onClick={() => void submitRemove()}>
                  {t("library:removeFolder.remove")}
                </Button>
              </>
            }
          >
            <fieldset className="vx-library-remove-choice">
              <legend>{t("library:removeFolder.also")}</legend>
              <label>
                <input
                  type="radio"
                  name="vx-library-remove-settings"
                  checked={!removeCleanup}
                  onChange={() => setRemoveCleanup(false)}
                />
                <span>{t("library:removeFolder.keep")}</span>
              </label>
              <label>
                <input
                  type="radio"
                  name="vx-library-remove-settings"
                  checked={removeCleanup}
                  onChange={() => setRemoveCleanup(true)}
                />
                <span>{t("library:removeFolder.removeSettings")}</span>
              </label>
            </fieldset>
          </Dialog>
        ) : null}
      </PageShell>
      <InstanceDetailDrawer
        open={isDrawerActive && present}
        instance={isDrawerActive ? selectedInstance : undefined}
        instances={model.visibleInstances}
        runningInstanceIds={model.runningIds}
        discardGuard={discardGuard}
        tabRequest={tabRequest}
        onIdentityReady={onIdentityReady}
        onExitComplete={finishPageExit}
        onClose={closeDetail}
        onSelectInstance={switchDrawerInstance}
        onChanged={reload}
        onLaunch={(instance) => void launchInstance(instance)}
        onOpenFullPage={openFullPage}
        onBrowseContent={onBrowseContent ? (id) => onBrowseContent(id) : undefined}
        onOpenSettings={onOpenSettings}
      />
    </>
  );
  return (
    <LayoutGroup id={groupId}>
      <InstanceIdentityProvider
        tier={tier}
        returningIdentity={isFullPageActive === false && previousDetail.current?.fullPage ? previousDetail.current.key : undefined}
      >
        <div
          className="vx-library-drill"
          ref={rootRef}
          data-content-motion={contentDuration > 0 ? "" : undefined}
          style={{ "--vx-drill-content-duration": `${contentDuration}s` } as CSSProperties}
        >
          {content}
        </div>
      </InstanceIdentityProvider>
    </LayoutGroup>
  );
}
