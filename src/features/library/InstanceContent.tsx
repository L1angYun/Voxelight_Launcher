import { useTranslation } from "react-i18next";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import {
  Download,
  FileText,
  FolderOpen,
  History as HistoryIcon,
  Package,
  Plus,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { command } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import type { LocalResource, ResourceHistory, ResourceUpdate } from "./types";
import { Button } from "../../components/ui/Button";
import { ICON } from "../../design/icons";
import { EmptyState } from "../../components/ui/Feedback";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { useToast } from "../../components/ui/ToastProvider";
import { PageToolbar } from "../../components/ui/PageToolbar";
import { SearchField } from "../../components/ui/SearchField";
import { focusBesideTrigger } from "../../components/ui/focusOrder";
import { Segmented } from "../../components/ui/Segmented";
import { Select } from "../../components/ui/Select";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { FluidActionTray, sumSelectedBytes } from "../../components/ui/FluidActionTray";
import { AnchoredPopup, useAnchoredPopup } from "../../components/ui/AnchoredListbox";
import { LoadingSwap } from "../../components/ui/LoadingSwap";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { cn } from "../../lib/utils";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { dismissRows } from "../../visual/lattice/crumble";
import { useMotionTier } from "../../design/useMotionTier";
import { useWorkspaceContent, workspaceFileKey, workspaceRowKeys, type WorkspaceResourceKind } from "./useInstanceContent";
import { useFileDrop } from "../../app/FileDropContext";
import { displayName, visibleResources } from "./localContentFilter";
import { errorText, noticeText, sizeText } from "./utils";
import { formatDate, formatNumber } from "../../i18n/format";
import { loaderFamily, loaderFamilyForVersionDirectory } from "../../lib/instanceLoader";
import { focusIsLost, useHeldFocus } from "../../lib/useHeldFocus";

const WORKSPACE_KIND_ORDER: readonly WorkspaceResourceKind[] = ["all", "mod", "resourcepack", "shader"];

function LocalModIcon({ fileName, versionId, instanceId, hasIcon }: { fileName: string; versionId: string; instanceId?: string; hasIcon: boolean }) {
  const container = useRef<HTMLSpanElement>(null);
  const [icon, setIcon] = useState<string | null>(null);
  useEffect(() => {
    const target = container.current;
    if (!hasIcon || !target || typeof IntersectionObserver === "undefined") return;
    let disposed = false;
    let started = false;
    const observer = new IntersectionObserver((entries) => {
      if (disposed || started || !entries.some((entry) => entry.isIntersecting)) return;
      started = true;
      observer.disconnect();
      void command<string | null>("read_local_mod_icon", { fileName, versionId, instanceId }).then((value) => {
        if (!disposed && value?.startsWith("data:image/png;base64,")) setIcon(value);
      }).catch(() => {});
    });
    observer.observe(target.closest(".vx-content-row") ?? target);
    return () => { disposed = true; observer.disconnect(); };
  }, [fileName, versionId, instanceId, hasIcon]);
  return <span ref={container} className="vx-content-icon vx-resource-icon" aria-hidden="true">{icon
    ? <img src={icon} alt="" width={24} height={24} onError={() => setIcon(null)} />
    : <span data-testid="local-mod-icon-placeholder"><Package size={ICON.xl} strokeWidth={1.3} /></span>}</span>;
}

/** An immediate on/off state. The visual switch carries no repeated state word. */
export function ResourceSwitch({ checked, disabled, onToggle, label, showLabel = true }: {
  checked: boolean;
  disabled?: boolean;
  onToggle: () => void;
  label?: string;
  showLabel?: boolean;
}) {
  const { t } = useTranslation();
  const control = useRef<HTMLButtonElement>(null);
  useHeldFocus(control, Boolean(disabled));
  return <button ref={control} type="button" role="switch" className="vx-switch" aria-checked={checked}
    aria-label={label} disabled={disabled} onClick={onToggle}>
    {showLabel ? <span>{checked ? t("library:enabled") : t("library:disabled")}</span> : null}
    <span className="vx-switch__track" aria-hidden="true" />
  </button>;
}

/** Rows on their way. A longer wait, such as an update check, says what it is. */
function ContentSkeleton({ rows, text }: { rows: number; text?: string }) {
  return <div className="vx-content-skeleton">
    {text ? <p className="vx-content-skeleton__text">{text}</p> : null}
    {Array.from({ length: rows }, (_, index) => (
      <div className="vx-content-skeleton__row" key={index}>
        <LatticePlaceholder active rows={1} delayMs={0} minHoldMs={0} />
      </div>
    ))}
  </div>;
}

function LocalFileName({ file, versionId, instanceId, update }: {
  file: LocalResource;
  versionId: string;
  instanceId?: string;
  update?: ResourceUpdate;
}) {
  const { t, i18n } = useTranslation();
  const meta = file.metadata;
  return <div className="vx-content-name">
    <LocalModIcon
      key={`${versionId}:${instanceId ?? ""}:${file.fileName}:${file.size}:${file.modifiedMs ?? ""}`}
      fileName={file.fileName}
      versionId={versionId}
      instanceId={instanceId}
      hasIcon={file.kind === "mod" && Boolean(meta?.hasIcon)}
    />
    <div>
      <strong>{meta?.name || file.name}</strong>
      <small title={file.fileName}>{file.fileName} <span>{sizeText(file.size, i18n.language)}</span></small>
      {update ? <small className="vx-content-update">
        <span>{t(`library:source.${update.source}`)}</span>{" "}
        <span>{update.currentVersion} → {update.newVersion}</span>
      </small> : null}
    </div>
  </div>;
}

/** A few names say which files are meant; the rest is a number. */
function shortList(names: readonly string[], most = 4) {
  const shown = names.slice(0, most).join(", ");
  return names.length > most ? `${shown} +${names.length - most}` : shown;
}

interface AddContentItem {
  id: string;
  label: string;
  icon: ReactNode;
  onSelect: () => void;
  disabled?: boolean;
}

/** A secondary Add content button opening the DL-06 anchored popup. */
function AddContentMenu({ label, items }: { label: string; items: readonly AddContentItem[] }) {
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [active, setActive] = useState(0);
  const popup = useAnchoredPopup({
    triggerRef,
    count: items.length,
    row: "md",
    minimumWidth: 220,
    align: "end",
    onClose: () => triggerRef.current?.focus({ preventScroll: true }),
  });
  const { open, show, close } = popup;

  useEffect(() => {
    if (!open) return;
    const first = popup.scrollRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)');
    first?.focus({ preventScroll: true });
  }, [open, popup.scrollRef]);

  const closeAndFocus = () => {
    close();
    triggerRef.current?.focus({ preventScroll: true });
  };

  const choose = (item: AddContentItem) => {
    closeAndFocus();
    item.onSelect();
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeAndFocus();
      return;
    }
    if (event.key === "Tab") {
      // An open popup holds back the drawer's own keys, so leaving it closes it.
      closeAndFocus();
      if (focusBesideTrigger(triggerRef.current, event.shiftKey)) event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp" && event.key !== "Home" && event.key !== "End") return;
    event.preventDefault();
    const buttons = [...(popup.scrollRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
    if (!buttons.length) return;
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "Home" ? 0
      : event.key === "End" ? buttons.length - 1
        : (buttons.length + index + (event.key === "ArrowDown" ? 1 : -1)) % buttons.length;
    buttons[next]?.focus();
    setActive(next);
  };

  return <>
    <Button
      ref={triggerRef}
      variant="secondary"
      icon={<Plus size={ICON.md} />}
      aria-haspopup="menu"
      aria-expanded={open}
      onFocus={() => popup.prewarm()}
      onClick={() => open ? close() : show()}
      onKeyDown={(event) => {
        if (event.key === "Escape" && open) {
          event.preventDefault();
          event.stopPropagation();
          closeAndFocus();
        } else if (!open && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
          event.preventDefault();
          show();
        }
      }}
    >
      {label}
    </Button>
    <AnchoredPopup popup={popup} className="vx-menu-popover">
      <GlassSurface variant="menu" className="vx-menu__surface vx-overlay-motion">
        <div ref={(node) => { popup.scrollRef.current = node; }} className="vx-content-menu vx-menu vx-anchored-popup__scroll" role="menu" aria-label={label} onKeyDown={onKeyDown}>
          {items.map((item, index) => (
            <button
              key={item.id}
              type="button"
              role="menuitem"
              className="vx-menu__item"
              tabIndex={index === active ? 0 : -1}
              disabled={item.disabled}
              onFocus={() => setActive(index)}
              onClick={() => choose(item)}
            >
              <span className="vx-content-menu__item">{item.icon}{item.label}</span>
            </button>
          ))}
        </div>
      </GlassSurface>
    </AnchoredPopup>
  </>;
}

/**
 * One file. While it waits to be deleted its state cell says so. Once deleted it
 * stays as it last looked, out of reach, until the list has seen it off.
 */
function ResourceRow({ pending, leaving, children }: { pending: boolean; leaving: boolean; children: (pendingLabel: ReactNode) => ReactNode }) {
  const { t } = useTranslation();
  const kept = useRef<ReactNode>(null);
  if (!leaving) kept.current = children(pending
    ? <span className="vx-content-pending">{t("library:workspace.deleting")}</span> : null);
  return (
    <div className="vx-content-row vx-resource-row vx-resource-file-row" role="row"
      data-pending={pending || leaving ? "" : undefined} aria-busy={pending || undefined}
      data-leaving={leaving ? "" : undefined} inert={leaving || undefined} aria-hidden={leaving || undefined}>
      {kept.current}
    </div>
  );
}

export function InstanceContent({
  versionId,
  instanceId,
  loader,
  directoryRevision,
  onBrowseContent,
  onOpenSettings,
}: {
  versionId: string;
  instanceId?: string;
  loader?: string;
  directoryRevision?: number;
  onBrowseContent?: () => void;
  onOpenSettings?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { run, running: runningGames = [] } = useLauncher();
  const { notify } = useToast();
  const instanceRunning = runningGames.some((game) => instanceId
    ? game.instanceId === instanceId || (game.instanceId == null && game.versionId === versionId)
    : game.versionId === versionId);
  const manager = useWorkspaceContent(versionId, instanceId, {
    autoCheckBlocked: instanceRunning, loader, directoryRevision,
  });
  const {
    kind, setKind, view, setView, files, updates, history, checkingUpdates, busy, error, readError, notice, noticeParams,
    selectedFiles, selectedKeys, selectFile, selectVisible, clearSelection, toggleMany, deleteMany,
    deletingKeys, leavingFiles, forgetLeaving,
    refresh, toggle, checkUpdates, showHistory, rollback, recover, clearHistory, applyUpdate, applyUpdates, importFiles, importPaths, unfinished,
  } = manager;
  // The rows close up over a deleted one; a message unfolding above them would push them back.
  const deletedMessage = notice === "resourceDeleted" ? noticeText(notice, t, noticeParams) : "";
  useEffect(() => {
    if (deletedMessage) notify({ message: deletedMessage, kind: "success", id: "library-content-deleted" });
  }, [deletedMessage, notify]);
  const id = useId();
  const selectAllId = `${id}-select-all`;
  const searchRef = useRef<HTMLInputElement>(null);
  const selectAllRef = useRef<HTMLInputElement>(null);
  const deleteRef = useRef<HTMLButtonElement>(null);
  const [query, setQuery] = useState("");
  const [searchActive, setSearchActive] = useState(false);
  const [shownKind, setShownKind] = useState<WorkspaceResourceKind>(kind);
  const [shownHadRows, setShownHadRows] = useState(false);
  const [focusAfterDelete, setFocusAfterDelete] = useState(false);
  const vanilla = loader !== undefined && loaderFamily(loader) === "vanilla" && loaderFamilyForVersionDirectory(versionId) === "vanilla";
  useFileDrop((dropped) => {
    const paths = [...dropped.mods, ...dropped.zips];
    if (!paths.length) return false;
    if (busy) {
      notify({ message: t("library:workspace.dropBusy"), kind: "warning", id: "library-content-drop" });
      return true;
    }
    void importPaths(paths, dropped.modpacks.length + dropped.skins.length + dropped.unsupported);
    return true;
  }, { priority: 20, hintKey: "shell:drop.hintInstanceContent" });

  const counts = {
    all: files.length,
    mod: files.filter((file) => file.kind === "mod").length,
    resourcepack: files.filter((file) => file.kind === "resourcepack").length,
    shader: files.filter((file) => file.kind === "shader").length,
  };
  const kindFiles = useMemo(() => kind === "all" ? files : files.filter((file) => file.kind === kind), [files, kind]);
  const listed = useMemo(() => ({ query, state: "all", sort: "name" } as const), [query]);
  const visible = useMemo(() => visibleResources(kindFiles, listed), [kindFiles, listed]);
  // Deleted files keep their places while they leave. One that is already back
  // under the same name waits for its place.
  const leaving = new Set<LocalResource>(leavingFiles.filter((file) => kind === "all" || file.kind === kind));
  const leavingKeys = new Set([...leaving].map(workspaceFileKey));
  const rows = leaving.size
    ? visibleResources([...kindFiles.filter((file) => !leavingKeys.has(workspaceFileKey(file))), ...leaving], listed) : visible;
  const { tier } = useMotionTier();
  const listRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!leavingFiles.length) return;
    const gone = [...listRef.current?.querySelectorAll<HTMLElement>(".vx-resource-file-row[data-leaving]") ?? []];
    // A row on its way out drops the keyboard focus with it.
    if (gone.some((row) => row.contains(document.activeElement))) setFocusAfterDelete(true);
    return dismissRows(gone, tier, forgetLeaving);
  }, [forgetLeaving, leavingFiles, tier]);
  const selectableUpdates = (updates ?? []).filter((update) => !update.manualOnly);
  const manualOnlyUpdates = (updates ?? []).filter((update) => update.manualOnly).length;
  const selectedUpdates = selectableUpdates.filter((update) => selectedKeys.has(workspaceFileKey(update)));
  const updatesByKey = new Map((updates ?? []).map((update) => [workspaceFileKey(update), update]));
  const updateFor = (file: LocalResource) => updatesByKey.get(workspaceFileKey(file));
  const rowKey = workspaceRowKeys(leaving.size ? [...files, ...leaving] : files);
  const isSelected = (file: LocalResource) => selectedKeys.has(workspaceFileKey(file));
  const allVisibleSelected = visible.length > 0 && visible.every(isSelected);
  const someVisibleSelected = visible.some(isSelected);
  const selectedTotalBytes = sumSelectedBytes(selectedFiles);

  // The header goes with the last row in view.
  const remaining = visible.length > 0;
  useEffect(() => {
    if (!focusAfterDelete) return;
    setFocusAfterDelete(false);
    // The list stays where it is: the change was made here, not at its top.
    const selectAll = remaining ? selectAllRef.current : null;
    (selectAll ?? searchRef.current)?.focus({ preventScroll: true });
  }, [files, focusAfterDelete, remaining]);

  // The question names the file: another one can be ticked at the same time.
  const deleteFile = async (file: LocalResource) => {
    if (await deleteMany([file], t("library:deleteFileConfirm", { name: file.fileName })) && focusIsLost()) {
      setFocusAfterDelete(true);
    }
  };
  // Recover focus when the Update button disappears, unless the user moved elsewhere.
  const updateFile = async (update: ResourceUpdate, button: HTMLButtonElement) => {
    const applied = await applyUpdate(update);
    if (applied && (document.activeElement === button || focusIsLost())) setFocusAfterDelete(true);
  };

  const deleteSelected = async () => {
    const hadFocus = document.activeElement === deleteRef.current;
    const deleted = await deleteMany(selectedFiles, t("library:batchDeleteConfirm", { count: selectedFiles.length }));
    if (deleted && (hadFocus || document.activeElement === deleteRef.current || document.activeElement === document.body)) {
      setFocusAfterDelete(true);
    }
  };

  const changeKind = (value: string) => {
    const next = value as typeof kind;
    if (next === kind) return;
    setShownHadRows(visible.length > 0);
    setKind(next);
    setQuery("");
    setSearchActive(false);
  };
  const clearSelectionAndFocus = () => {
    clearSelection();
    (visible.length ? selectAllRef.current : searchRef.current)?.focus();
  };
  const kindCount = (name: string, count: number) =>
    t("library:workspace.kindCount", { kind: name, total: formatNumber(count, i18n.language) });
  const kindOptions = [
    { value: "all" as const, label: kindCount(t("library:workspace.all"), counts.all) },
    { value: "mod" as const, label: kindCount(t("library:mods"), counts.mod) },
    { value: "resourcepack" as const, label: kindCount(t("library:resourcepacks"), counts.resourcepack) },
    { value: "shader" as const, label: kindCount(t("library:shaders"), counts.shader) },
  ];
  const addItems: AddContentItem[] = [];
  if (onBrowseContent) {
    addItems.push({ id: "browse", label: t("library:workspace.browseDiscover"), icon: <Download size={ICON.md} aria-hidden="true" />, onSelect: () => onBrowseContent?.() });
  }
  addItems.push({
    id: "check",
    label: t("library:checkUpdates"),
    icon: <RefreshCw size={ICON.md} aria-hidden="true" />,
    disabled: !files.length || Boolean(busy) || checkingUpdates,
    onSelect: () => void checkUpdates(),
  });
  addItems.push({
    id: "updates",
    label: t("library:updates"),
    icon: <RefreshCw size={ICON.md} aria-hidden="true" />,
    onSelect: () => setView("updates"),
  });
  addItems.push({
    id: "history",
    label: t("library:history"),
    icon: <HistoryIcon size={ICON.md} aria-hidden="true" />,
    disabled: Boolean(busy),
    onSelect: () => void showHistory(),
  });
  addItems.push({ id: "import", disabled: Boolean(busy), label: t("library:importResources"), icon: <Plus size={ICON.md} aria-hidden="true" />, onSelect: () => void importFiles() });
  addItems.push({
    id: "files",
    label: t("library:files"),
    icon: <FileText size={ICON.md} aria-hidden="true" />,
    onSelect: () => setView("files"),
  });

  const retry = t("common:actions.retry");
  const errorAction = error?.action === "import" ? { label: t("library:importResources"), run: importFiles }
    : error?.action === "updates" ? { label: retry, run: checkUpdates }
      : error?.action === "history" ? { label: retry, run: showHistory }
        : { label: error ? t("library:refresh") : retry, run: refresh };
  const checkFailedUpdates = updates === null && !checkingUpdates && error?.action === "updates";
  const checkIncomplete = manager.updatesIncomplete || manager.curseforgeFailed || manager.curseforgeSkipped;
  const canCheckUpdates = files.length > 0 && !busy && !checkingUpdates;
  const updateAction = checkingUpdates
    ? { label: t("library:checkUpdates"), disabled: true, loading: true, onClick: () => {} }
    : checkFailedUpdates
      ? { label: t("library:workspace.retryCheck"), disabled: !canCheckUpdates, loading: false, onClick: () => void checkUpdates() }
      : updates === null
        ? { label: t("library:checkUpdates"), disabled: !canCheckUpdates, loading: false, onClick: () => void checkUpdates() }
        : selectableUpdates.length > 0
          ? {
            label: t("library:workspace.updateAllCount", { count: selectableUpdates.length }),
            disabled: Boolean(busy), loading: false, onClick: () => void applyUpdates(selectableUpdates),
          }
          : manualOnlyUpdates > 0
            ? {
              label: t("library:workspace.manualUpdatesCount", { count: manualOnlyUpdates }),
              disabled: Boolean(busy), loading: false, onClick: () => setView("updates"),
            }
            : checkIncomplete
              ? {
                label: t("library:workspace.retryCheck"),
                disabled: !canCheckUpdates, loading: false, onClick: () => void checkUpdates(),
              }
              : {
                label: t("library:workspace.noUpdatesCheckAgain"),
                disabled: !canCheckUpdates, loading: false, onClick: () => void checkUpdates(),
              };

  // An interrupted update still needs its files, so it is neither counted nor cleared.
  const finishedUpdates = view === "history" ? (history ?? []).filter((entry) => !entry.canRecover && entry.status !== "unreadable") : [];
  const historySize = sizeText(finishedUpdates.reduce((sum, entry) => sum + (entry.sizeBytes ?? 0), 0), i18n.language);

  const toolbar = (
    <>
    <PageToolbar
      className="vx-content-toolbar vx-toolbar"
      label={t("library:workspace.contentToolbar")}
      search={view === "files" ? <SearchField
        ref={searchRef}
        className="vx-resource-search"
        label={t("library:resourceSearch")}
        placeholder={t("library:resourceSearchPlaceholder")}
        value={query}
        onChange={(value) => {
          setQuery(value);
          setSearchActive(true);
        }}
        registerCtrlF
        shortcutPriority={3}
      /> : undefined}
      filters={view === "files" ? <>
        <Segmented<typeof kind>
          className="vx-content-kinds"
          semantic="toggle"
          label={t("library:resourceKind")}
          value={kind}
          onChange={changeKind}
          options={kindOptions}
        />
        <Select
          className="vx-content-kinds-select vx-resource-kind-select"
          aria-label={t("library:resourceKind")}
          value={kind}
          disabled={Boolean(busy) && busy !== "files"}
          onChange={changeKind}
          options={kindOptions}
        />
      </> : finishedUpdates.length ? <>
        <span className="vx-content-history__used">{t("library:historyUsed", { size: historySize })}</span>
        <Button variant="secondary" disabled={Boolean(busy)}
          onClick={() => void clearHistory(t("library:clearHistoryConfirm", { size: historySize }))}>
          {t("library:clearHistory")}
        </Button>
      </> : undefined}
      secondary={<>
        <Button
          variant="secondary"
          disabled={updateAction.disabled}
          loading={updateAction.loading}
          onClick={updateAction.onClick}
        >
          {updateAction.label}
        </Button>
        <AddContentMenu label={t("library:workspace.addContent")} items={addItems} />
      </>}
    />
    {checkingUpdates && view !== "updates"
      ? <span className="sr-only" role="status">{t("settings:updates.status.checking")}</span>
      : null}
    </>
  );

  // The first scan and a search with no matches can leave no panel to
  // animate out. A freshly mounted panel has no onArrive callback. Real
  // rows always need their column grid, even before the first hand-off.
  const leavingRows = shownKind !== kind && shownHadRows;
  const showHeader = view === "files" && (rows.length > 0 || leavingRows);
  const showEmpty = (!busy || busy === "import") && !error && !readError && kindFiles.length === 0 && !leaving.size;
  const showFilesArea = showHeader || (view === "files" && showEmpty);

  return (
    <div className="vx-content vx-resource-files">
      {toolbar}
      <Collapse open={Boolean(error || readError)}>
        <Notice tone="danger" actions={<Button variant="secondary" disabled={Boolean(busy)}
          onClick={() => void errorAction.run()}>{errorAction.label}</Button>}>
          {error ? errorText(error.cause.code, t, error.cause.params) : null}
          {unfinished?.completed?.names.length ? " " + t("library:batchCompleted." + unfinished.completed.action, {
            names: shortList(unfinished.completed.names, 12),
          }) : null}
          {unfinished?.names.length ? " " + t(error?.action === "update" ? "library:updatesFailed" : "library:batchUnfinished", {
            done: unfinished.done,
            total: unfinished.total,
            names: shortList(unfinished.names, unfinished.completed ? 12 : 4),
          }) : null}
          {readError ? " " + errorText(readError.code, t, readError.params) : null}
        </Notice>
      </Collapse>
      <Collapse open={Boolean(notice) && !deletedMessage}>
        {notice && !deletedMessage ? <Notice tone="success" live="status">{noticeText(notice, t, typeof noticeParams?.bytes === "number"
          ? { size: sizeText(noticeParams.bytes, i18n.language) } : noticeParams)}</Notice> : null}
      </Collapse>
      <Collapse open={view === "files" && vanilla && kind === "mod"}>
        <Notice
          tone="info"
          live="off"
          actions={onOpenSettings ? <Button variant="ghost" size="sm" onClick={() => onOpenSettings?.()}>{t("library:workspace.changeLoader")}</Button> : undefined}
        >
          {t("library:vanillaModsHint")}
        </Notice>
      </Collapse>
      {!checkingUpdates && updates !== null && checkIncomplete ? (
        <div className="vx-content-check-notices">
          {manager.curseforgeSkipped ? <Notice tone="info" live="off" className="vx-curseforge-notice">{t("library:curseforgeSkipped")}</Notice> : null}
          {manager.curseforgeFailed ? <Notice tone="warning" live="off" className="vx-curseforge-notice">{t("library:curseforgeFailed")}</Notice> : null}
          {manager.updatesIncomplete ? <Notice tone="warning" live="off" className="vx-curseforge-notice">{t("shell:updatesIncomplete")}</Notice> : null}
        </div>
      ) : null}

      {view === "files" && busy === "files" && !files.length ? <span className="sr-only" role="status">{t("common:status.loading")}</span> : null}
      {/* The skeleton rows dissolve while the files (or the empty row) arrive under them. */}
      <LoadingSwap loading={view === "files" && busy === "files" && !files.length} placeholder={<ContentSkeleton rows={8} />}>
        {showFilesArea ? (
          <div
            ref={listRef}
            className={showHeader ? "vx-content-table vx-content-table--files vx-resource-list" : "vx-content-empty"}
            role={showHeader ? "table" : undefined}
            aria-label={showHeader ? t("library:workspace.contentTable") : undefined}
          >
            {showHeader ? (
              <div className="vx-content-table__head vx-resource-list__header" role="row">
                <div role="columnheader">
                  <label className="vx-content-check" htmlFor={selectAllId}>
                    <input
                      id={selectAllId}
                      ref={(node) => {
                        selectAllRef.current = node;
                        if (node) node.indeterminate = someVisibleSelected && !allVisibleSelected;
                      }}
                      type="checkbox"
                      checked={allVisibleSelected}
                      disabled={Boolean(busy)}
                      onChange={(event) => selectVisible(visible, event.target.checked)}
                    />
                    <span className="sr-only">{t("library:selectAllCount", { count: visible.length })}</span>
                  </label>
                </div>
                <span role="columnheader">{t("library:workspace.nameColumn")}</span>
                <span role="columnheader" className="vx-content-version">{t("library:workspace.versionColumn")}</span>
                <span role="columnheader" className="vx-content-source">{t("library:workspace.sourceColumn")}</span>
                <span role="columnheader" className="vx-content-state">{t("library:stateColumn")}</span>
                <span role="columnheader" aria-hidden="true" />
              </div>
            ) : null}
            <SectionPanel
              selectionKey={kind}
              order={WORKSPACE_KIND_ORDER.indexOf(kind)}
              axis="x"
              rows={rows.length > 0}
              onArrive={() => setShownKind(kind)}
              role={showHeader ? "rowgroup" : undefined}
              className={cn(
                "vx-content-table__rows",
                rows.length > 0 && !searchActive && "vx-row-arrive",
              )}
            >
              {showEmpty ? (
                <div className="vx-content-row vx-content-row--empty">
                  <div className="vx-panel">
                    <EmptyState
                      title={t("library:noResources")}
                      description={t("library:noResourcesDescription")}
                      action={<div className="vx-empty__actions">
                        {onBrowseContent ? <Button variant="secondary" disabled={Boolean(busy)} onClick={() => onBrowseContent?.()}>{t("library:workspace.browseDiscover")}</Button> : null}
                        <Button variant="ghost" disabled={Boolean(busy)} onClick={() => void importFiles()}>{t("library:importResources")}</Button>
                      </div>}
                    />
                  </div>
                </div>
              ) : rows.map((file) => {
                const label = displayName(file);
                const update = updateFor(file);
                return (
                  <ResourceRow key={rowKey(file)} leaving={leaving.has(file)} pending={deletingKeys.has(workspaceFileKey(file))}>{(pendingLabel) => <>
                    <div role="cell">
                      <label className="vx-content-check">
                        <input
                          type="checkbox"
                          aria-label={t("library:workspace.selectFile", { name: label })}
                          checked={isSelected(file)}
                          disabled={Boolean(busy)}
                          onChange={(event) => selectFile(file, event.target.checked)}
                        />
                      </label>
                    </div>
                    <div role="cell"><LocalFileName file={file} versionId={versionId} instanceId={instanceId} update={update} /></div>
                    <span role="cell" className="vx-content-version">{file.metadata?.version || "—"}</span>
                    <span role="cell" className="vx-content-source">{t("library:workspace.localSource")}</span>
                    <span role="cell" className="vx-content-state">
                      {pendingLabel}
                      {update ? (update.manualOnly
                        ? update.projectUrl ? <ExternalLink url={update.projectUrl}>{t("library:manualDownload")}</ExternalLink> : null
                        : <Button variant="secondary" size="sm" disabled={Boolean(busy)} onClick={(event) => void updateFile(update, event.currentTarget)}>{t("library:update")}</Button>) : null}
                      <ResourceSwitch
                        checked={file.enabled}
                        disabled={Boolean(busy)}
                        label={t("library:workspace.toggleResource", { name: label })}
                        showLabel={false}
                        onToggle={() => void toggle(file)}
                      />
                    </span>
                    <span role="cell"><MenuButton
                      label={t("library:workspace.fileActions", { name: label })}
                      title={t("library:moreActions")}
                      size="md"
                      minimumWidth={180}
                      className="vx-content-more"
                    >
                      <MenuItem onSelect={() => void run("folder.open", () => command("open_folder", { kind: "instance", instanceId }))}>
                        <span className="vx-detail-menu__item"><FolderOpen size={ICON.md} aria-hidden="true" />{t("library:openFolder")}</span>
                      </MenuItem>
                      <MenuItem tone="danger" disabled={Boolean(busy)} onSelect={() => void deleteFile(file)}>
                        <span className="vx-detail-menu__item"><Trash2 size={ICON.md} aria-hidden="true" />{t("library:batchDelete")}</span>
                      </MenuItem>
                    </MenuButton></span>
                  </>}</ResourceRow>
                );
              })}
            </SectionPanel>
          </div>
        ) : null}
      </LoadingSwap>

      {view === "files" && !busy && !error && !readError && kindFiles.length > 0 && visible.length === 0 ? (
        <p className="vx-content-no-match vx-resource-no-match">{t("library:resourceNoMatch")}</p>
      ) : null}

      {view === "files" && selectedFiles.length > 0 ? (
        <FluidActionTray
          empty={false}
          sticky
          statusText={t("library:selectedCount", { count: selectedFiles.length })}
          sizeLabel={selectedTotalBytes > 0 ? sizeText(selectedTotalBytes, i18n.language) : undefined}
        >
          <Button variant="secondary" disabled={Boolean(busy)} onClick={() => void toggleMany(selectedFiles, true)}>{t("library:batchEnable")}</Button>
          <Button variant="secondary" disabled={Boolean(busy)} onClick={() => void toggleMany(selectedFiles, false)}>{t("library:batchDisable")}</Button>
          <Button
            variant="secondary"
            disabled={Boolean(busy) || selectedUpdates.length === 0}
            onClick={() => void applyUpdates(selectedUpdates)}
          >
            {t("library:update")}
          </Button>
          <Button ref={deleteRef} variant="secondary" tone="danger" disabled={Boolean(busy)} onClick={() => void deleteSelected()}>{t("library:batchDelete")}</Button>
          <Button variant="ghost" disabled={Boolean(busy)} onClick={clearSelectionAndFocus}>{t("library:batchClear")}</Button>
        </FluidActionTray>
      ) : null}

      {view === "updates" ? (
        <div className="vx-content-updates">
          {checkingUpdates ? <p className="sr-only" role="status">{t("settings:updates.status.checking")}</p> : null}
          {(updates?.length ?? 0) > 0 && selectableUpdates.length === 0 && !checkingUpdates ? (
            <Notice tone="info" live="off">{t("library:manualOnlyHint")}</Notice>
          ) : null}
          <LoadingSwap loading={checkingUpdates} placeholder={<ContentSkeleton rows={4} text={t("settings:updates.status.checking")} />}>
          {!checkingUpdates && !error && !readError && updates === null ? (
            <div className="vx-panel"><EmptyState
              title={t("library:updatesNotChecked")}
              action={<Button variant="secondary" disabled={!canCheckUpdates} onClick={() => void checkUpdates()}>{t("library:checkUpdates")}</Button>}
            /></div>
          ) : null}
          {!checkingUpdates && !checkIncomplete && updates?.length === 0 ? (
            <div className="vx-panel"><EmptyState title={t("library:noUpdates")} /></div>
          ) : null}
          {updates?.length ? (
            <div className="vx-content-table vx-resource-list vx-arrive" role="table" aria-label={t("library:workspace.contentTable")}>
              {updates.map((update) => (
                <div className="vx-content-row vx-content-row--entry vx-resource-row" role="row" key={`${update.kind ?? ""}:${update.fileName}:${update.newVersionId}`}>
                  <div className="vx-content-name">
                    <div>
                      <strong>{update.name}</strong>
                      <small className="vx-resource-meta"><span>{t(`library:source.${update.source}`)}</span>{" "}<span>{update.currentVersion} → {update.newVersion}</span></small>
                      {update.manualOnly ? <small>{t("library:manualOnlyHint")}</small> : null}
                    </div>
                  </div>
                  <span role="cell">
                    {update.manualOnly
                      ? update.projectUrl ? <ExternalLink url={update.projectUrl}>{t("library:manualDownload")}</ExternalLink> : null
                      : <Button variant="secondary" disabled={Boolean(busy)} onClick={() => void applyUpdate(update)}>{t("library:update")}</Button>}
                  </span>
                </div>
              ))}
            </div>
          ) : null}
          </LoadingSwap>
        </div>
      ) : null}

      {view === "history" ? (
        <div className="vx-content-history">
          {busy === "history" ? <p className="sr-only" role="status">{t("common:status.loading")}</p> : null}
          {busy !== "history" && !error && !readError && history === null ? (
            <div className="vx-panel"><EmptyState title={t("library:historyNotLoaded")} /></div>
          ) : null}
          {busy !== "history" && history?.length === 0 ? (
            <div className="vx-panel"><EmptyState title={t("library:noHistory")} /></div>
          ) : null}
          {history?.length ? (
            <div className="vx-content-table vx-resource-list vx-arrive" role="table" aria-label={t("library:workspace.contentTable")}>
              {history.map((entry) => <HistoryRow key={entry.updateId} entry={entry} busy={Boolean(busy)}
                rollback={rollback} recover={recover} />)}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function HistoryRow({ entry, busy, rollback, recover }: Pick<ReturnType<typeof useWorkspaceContent>, "rollback" | "recover"> & {
  entry: ResourceHistory;
  busy: boolean;
}) {
  const { t, i18n } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  if (entry.status === "unreadable") {
    return <div className="vx-content-row vx-content-row--entry vx-resource-row" role="row">
      <div className="vx-content-name" role="cell">
        <strong>{t("shell:errors.resource.historyUnreadable", { path: entry.name })}</strong>
      </div>
    </div>;
  }
  const { items } = entry;
  const name = items?.length ? t(items.length === 1 ? "library:historyBatchOne" : "library:historyBatch", {
    total: formatNumber(items.length, i18n.language),
  }) : entry.name;
  const cleanup = entry.updateId.startsWith("batch/") && ["committed", "rolledBack", "recovered"].includes(entry.status);
  const canUndo = !entry.canRecover && entry.status === "committed";
  return <>
    <div className="vx-content-row vx-content-row--entry vx-resource-row" role="row">
      <div className="vx-content-name" role="cell">
        <div>
          <strong>{name}</strong>
          <small className="vx-resource-meta"><span>{formatDate(entry.createdAt, i18n.language)}</span>{" "}<span>{t(`library:historyStatus.${entry.status}`)}</span>{entry.sizeBytes ? <>{" "}<span>{sizeText(entry.sizeBytes, i18n.language)}</span></> : null}</small>
        </div>
      </div>
      <span role="cell" className="vx-content-state">
        {items?.length ? <Button variant="ghost" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          {t(expanded ? "library:hideHistoryItems" : "library:showHistoryItems")}
        </Button> : null}
        {entry.canRecover ? (
          <Button variant="secondary" disabled={busy}
            onClick={() => void recover(entry, cleanup ? t("library:retryCleanupConfirm") : t("library:recoverTransactionConfirm", { name }))}>
            {t(cleanup ? "library:retryCleanup" : "library:recoverTransaction")}
          </Button>
        ) : canUndo ? (
          <Button variant="ghost" disabled={busy} onClick={() => void rollback(entry, t("library:rollbackConfirm", { name }))}>
            {t("library:rollback")}
          </Button>
        ) : null}
      </span>
    </div>
    {items?.length ? <Collapse open={expanded}>
      <div role="list" aria-label={name}>
        {items.map((item, index) => (
          <div className="vx-content-row vx-content-row--entry" key={item.fileName} role="listitem">
            <div className="vx-content-name">
              <div>
                <strong title={item.name}>{item.name}</strong>
                <small>
                  <span>{item.fileName}</span>
                  {item.undone ? <span>{t("library:historyStatus.rolledBack")}</span>
                    : item.shared && canUndo ? <span>{t("library:historySharedFiles")}</span> : null}
                </small>
              </div>
            </div>
            {canUndo && !item.undone && !item.shared && items.length > 1 ? (
              <Button variant="ghost" disabled={busy} aria-label={t("library:rollback") + " " + item.name}
                onClick={() => void rollback(entry, t("library:rollbackConfirm", { name: item.name }), index)}>
                {t("library:rollback")}
              </Button>
            ) : null}
          </div>
        ))}
      </div>
    </Collapse> : null}
  </>;
}
