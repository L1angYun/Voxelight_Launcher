import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  Archive,
  ArrowLeft,
  CircleStop,
  Copy,
  FolderOpen,
  Maximize2,
  Play,
  Trash2,
  X,
} from "lucide-react";
import { command, type Instance } from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Button, IconButton } from "../../components/ui/Button";
import { useToast } from "../../components/ui/ToastProvider";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Dialog } from "../../components/ui/Dialog";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { PageShell } from "../../components/ui/PageShell";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { instanceTabRegistry } from "../../app/registry";
import { Select } from "../../components/ui/Select";
import { StatusMark } from "../../components/ui/StatusMark";
import { Chip } from "../../components/ui/Chip";
import { ICON } from "../../design/icons";
import { formatDate } from "../../i18n/format";
import { instanceIssueBlocksLaunch } from "../../lib/gameFolders";
import { GameVersion } from "../../lib/useInstanceGameVersion";
import { cn } from "../../lib/utils";
import { InstanceOverview } from "./InstanceOverview";
import { InstanceContent } from "./InstanceContent";
import { InstanceWorlds } from "./InstanceWorlds";
import { InstanceLogs } from "./InstanceLogs";
import { InstanceSettings } from "./InstanceSettings";
import { InstanceIdentity } from "./InstanceIdentity";
import { InstanceTabStrip } from "./InstanceTabStrip";
import type { InstanceTab } from "./types";
import type {
  BackupRecoveryPaths,
  InstanceBackup,
  RecoverInstanceRestoreResult,
  RestoreInstanceBackupResult,
} from "./types";
import { errorText, loaderText, sizeText } from "./utils";
import { useInstanceWork } from "./useInstanceWork";
import { useInstanceBackups } from "./useInstanceContent";
import { RecoveryPaths, recoveryPathsOf, restoreFailureText } from "./restoreRecovery";
import { InstanceDiscardGuardContext } from "./instanceDiscardGuard";
import { formatElapsed } from "./useLibraryInstances";
import "./instance-detail.css";

type PendingReport = { id: number; gameId: string | undefined };

function requestedReport(request: InstanceDetailPageProps["tabRequest"], gameId: string | undefined) {
  if (!request?.report) return null;
  // Only a fresh request belongs to the current run. Expansion can finish after a restart.
  return request.report === true ? { id: request.id, gameId } : request.report;
}

export interface InstanceDetailPageProps {
  instance: Instance;
  running?: boolean;
  mode?: "page" | "drawer";
  titleId?: string;
  headerSwitcher?: ReactNode;
  /** Paint the workspace skeleton for one frame while the sheet starts sliding. */
  deferContent?: boolean;
  /** Opens this tab; a new `id` asks again for an instance that is already open. */
  tabRequest?: { tab: InstanceTab; id: number; report?: boolean | PendingReport };
  onBack: () => void;
  /** Native deletion leaves no draft to save. */
  onDeleted?: () => void;
  onChanged: () => Promise<void>;
  onLaunch: () => void;
  onBrowseContent?: () => void;
  onOpenSettings?: () => void;
  /** Pass the original run through the deferred page transition. */
  onOpenFullPage?: (tab: InstanceTab, report?: PendingReport) => void;
  /**
   * Whether the page's icon joins the Library's shared layout. Off when the
   * page grows out of the drawer: the drawer's own header flies there instead
   * of the card hidden behind it.
   */
  sharedIdentity?: boolean;
}

// Archive timestamps are UTC instants. Match the user's local clock in the
// list, the confirmation and the recovery receipt, including seconds.
function backupTime(value: string, locale: string) {
  return value ? formatDate(value, locale, { timeStyle: "medium", timeZone: undefined }) : "—";
}

function backupOptions(backups: InstanceBackup[], instanceId: string, locale: string, beforeSwitch: string) {
  const choices = backups.filter(item => item.instanceId === instanceId && item.id)
    .map(item => ({ item, label: backupTime(item.createdAt, locale) }));
  const times = new Map<string, number>();
  for (const { label } of choices) times.set(label, (times.get(label) ?? 0) + 1);
  return choices.map(({ item, label }) => ({
    value: item.id,
    label,
    metadata: [
      sizeText(item.size, locale),
      item.loaderSwitch ? beforeSwitch : undefined,
      (times.get(label) ?? 0) > 1 ? item.id : undefined,
      item.versionId,
    ].filter(Boolean).join(" / "),
  }));
}

// Deliver a completed operation to the current view, including after expansion.
const backupReaders = new Map<string, (replaced: boolean) => Promise<void>>();

function folderLabel(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

/**
 * One frame of the overview's geometry while the drawer shell slides in. It is
 * aria-hidden (the real content is a frame away) and keeps the same two-column
 * rhythm so the page does not resize when the wells mount.
 */
function WorkspaceSkeleton() {
  return (
    <div className="vx-detail-skeleton" aria-hidden="true">
      <div className="vx-detail-skeleton__well">
        <span className="vx-detail-skeleton__line" />
        <span className="vx-detail-skeleton__line vx-detail-skeleton__line--short" />
        <span className="vx-detail-skeleton__block" />
      </div>
      <div className="vx-detail-skeleton__well">
        <span className="vx-detail-skeleton__line" />
        <span className="vx-detail-skeleton__block" />
        <span className="vx-detail-skeleton__line vx-detail-skeleton__line--short" />
      </div>
    </div>
  );
}

/**
 * The instance workspace in both presentations. The drawer mounts it inside
 * the FX-14 sheet; the full page mounts it in the reading shell. Both use the
 * same 88 px header, the same 44 px horizontal tab band and one scroll area.
 */
export function InstanceDetailPage({
  instance,
  running = false,
  mode = "page",
  sharedIdentity = true,
  titleId,
  headerSwitcher,
  deferContent = false,
  tabRequest,
  onBack,
  onDeleted = onBack,
  onChanged,
  onLaunch,
  onBrowseContent,
  onOpenSettings,
  onOpenFullPage,
}: InstanceDetailPageProps) {
  const { t, i18n } = useTranslation();
  const confirm = useConfirm();
  const { notify } = useToast();
  const { run, stop, config, refresh, running: runningGames = [], lastGameId } = useLauncher();
  const [tab, setTab] = useState<InstanceTab>(tabRequest?.tab ?? "overview");
  // The request whose crash report is still to be shown. Coming back to the logs later shows only the log.
  const gameId = runningGames.find((game) => game.instanceId === instance.id)?.gameId
    ?? lastGameId?.(instance.versionId, instance.id);
  const [report, setReport] = useState(() => requestedReport(tabRequest, gameId));
  const reportTaken = useCallback((taken: number) => setReport((current) => current?.id === taken ? null : current), []);
  // A restart also cancels the handoff to the full page, even before the logs mount.
  if (report && report.gameId !== gameId) setReport(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [dependants, setDependants] = useState<string[]>([]);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState("");
  const [recycleUnavailable, setRecycleUnavailable] = useState(false);
  const [directoryRevision, setDirectoryRevision] = useState(0);
  const [backupOpen, setBackupOpen] = useState(false);
  const [selectedBackup, setSelectedBackup] = useState("");
  const [backupFeedback, setBackupFeedback] = useState<
    { failed?: boolean; text: string; paths?: BackupRecoveryPaths; previousBackup?: InstanceBackup | null; preservedDirectory?: string | null } | null
  >(null);
  const [now, setNow] = useState(() => Date.now());
  const contentRef = useRef<HTMLDivElement>(null);
  const backup = useInstanceBackups(instance.id);
  // The drawer swaps instances without remounting this page, so an answer that
  // arrives late must check that its instance is still the one on screen.
  const shownId = useRef<string | null>(instance.id);
  useLayoutEffect(() => {
    shownId.current = instance.id;
    const read = (replaced: boolean) => {
      if (replaced) setDirectoryRevision((revision) => revision + 1);
      if (backupOpen) return backup.refresh();
      return Promise.resolve();
    };
    backupReaders.set(instance.id, read);
    return () => {
      shownId.current = null;
      if (backupReaders.get(instance.id) === read) backupReaders.delete(instance.id);
    };
  }, [instance.id, backup.refresh, backupOpen]);
  const stillShown = () => shownId.current === instance.id;
  // Settings and Overview can change the loader, isolation or instance kind; none of those
  // may reuse an update check from the folder they replaced.
  const instanceChanged = useCallback(async () => {
    setDirectoryRevision((revision) => revision + 1);
    await onChanged();
  }, [onChanged]);
  const { busy: backupPending, start: runBackupWork } = useInstanceWork(instance.id, "backup");
  const copy = useInstanceWork(instance.id, "copy");
  const refreshBackups = async (replaced = false) => {
    await backupReaders.get(instance.id)?.(replaced);
  };
  const openBackups = () => {
    setSelectedBackup("");
    void backup.refresh();
    setBackupOpen(true);
  };

  // Another tab unmounts the settings form, so its unsaved edits are asked about first.
  const discardGuard = useContext(InstanceDiscardGuardContext);
  const changeTab = useCallback((next: InstanceTab, pending: PendingReport | null = null) => {
    const open = () => {
      setTab(next);
      setReport(pending);
    };
    const allowed = next === tab || (discardGuard?.confirm() ?? true);
    if (allowed === true) {
      open();
      return;
    }
    void allowed.then((ok) => { if (ok && shownId.current === instance.id) open(); });
  }, [discardGuard, instance.id, tab]);
  // The control that asks for the settings leaves with its section, so the focus goes to their tab.
  const openInstanceSettings = () => {
    document.getElementById("instance-tab-settings")?.focus({ preventScroll: true });
    setTab("settings");
  };
  const handledTabRequest = useRef(tabRequest?.id);
  useEffect(() => {
    if (!tabRequest || tabRequest.id === handledTabRequest.current) return;
    handledTabRequest.current = tabRequest.id;
    changeTab(tabRequest.tab, requestedReport(tabRequest, gameId));
  }, [changeTab, gameId, tabRequest]);

  // State that belongs to one instance resets in the same render as the
  // switch; the drawer keeps the open tab, the full page starts at Overview.
  const [stateInstanceId, setStateInstanceId] = useState(instance.id);
  if (stateInstanceId !== instance.id) {
    setStateInstanceId(instance.id);
    if (mode !== "drawer") setTab("overview");
    setReport(null);
    setDeleteOpen(false);
    setDeleteBusy(false);
    setDependants([]);
    setDeleteError("");
    setRecycleUnavailable(false);
    setBackupOpen(false);
    setSelectedBackup("");
    setBackupFeedback(null);
  }

  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [running]);

  const scrollToTop = useCallback(() => {
    const scroll = contentRef.current?.closest<HTMLElement>(".vx-detail-drawer__scroll")
      ?? contentRef.current?.closest<HTMLElement>(".vx-app-main");
    if (scroll) scroll.scrollTop = 0;
  }, []);
  useEffect(scrollToTop, [scrollToTop]);

  const runningGame = runningGames.find((game) => game.instanceId === instance.id
    || (game.instanceId == null && game.versionId === instance.versionId));
  const elapsed = running ? formatElapsed(runningGame?.startedAt, now) : "";
  const blockedText = instance.issue ? t(`library:instanceIssue.${instance.issue}`) : "";
  const blocksLaunch = instanceIssueBlocksLaunch(instance.issue);
  const folder = instance.gameFolder || config?.gameDirectory || instance.gameDirectory;

  const openFolder = useCallback(() => {
    void run("folder.open", () => command("open_folder", { kind: "instance", instanceId: instance.id }));
  }, [instance.id, run]);

  const duplicate = () =>
    void copy.start("instance.clone", async () => {
      await command("copy_instance", { instanceId: instance.id });
      await onChanged();
    });

  const remove = async () => {
    if (!await confirm(t("library:removeConfirm", { name: instance.name }), { tone: "danger" })) return;
    void run("instance.remove", async () => {
      await command("remove_instance", { instanceId: instance.id });
      await onChanged();
      if (stillShown()) onBack();
    });
  };

  const removeFiles = () => {
    void run("instance.delete", async () => {
      setDeleteError("");
      setRecycleUnavailable(false);
      const names = await command<string[]>("list_instance_dependants", { instanceId: instance.id });
      if (!stillShown()) return;
      setDependants(names);
      setDeleteOpen(true);
    });
  };

  const destroy = async (permanent: boolean) => {
    if (permanent && !await confirm(t("library:deletePermanentConfirm", { name: instance.name }), { tone: "danger" })) return;
    void run("instance.delete", async () => {
      setDeleteBusy(true);
      try {
        await command("delete_instance", { instanceId: instance.id, confirmed: true, permanent });
      } catch (cause) {
        if (!stillShown()) throw cause;
        const fault = normalizeError(cause);
        setDeleteError(errorText(fault.code, t, fault.params));
        if (fault.code === "instance.recycleUnavailable") setRecycleUnavailable(true);
        return;
      } finally {
        if (stillShown()) setDeleteBusy(false);
      }
      if (stillShown()) {
        setDeleteOpen(false);
        onDeleted();
      }
      await refresh();
    });
  };

  const beforeSwitch = t("library:backupBeforeSwitch");
  const choices = useMemo(() => backupOptions(backup.backups, instance.id, i18n.language, beforeSwitch),
    [backup.backups, instance.id, i18n.language, beforeSwitch]);
  const chosenBackup = choices.find(item => item.value === selectedBackup);
  const backupRestriction = running || runningGame ? t("library:backupWhileRunning")
    : instance.kind === "version" && instance.isolated === false ? t("library:backupShared") : "";
  const blocked = Boolean(backupRestriction || backup.busy || backupPending || backup.error);
  const canWrite = backupOpen && !blocked && !backup.recovery;
  // The drawer can change targets or receive a new running state while a
  // confirmation is open. An approval belongs only to the displayed snapshot.
  const backupGuard = useRef({ canWrite, chosenBackup, recovery: backup.recovery });
  backupGuard.current = { canWrite, chosenBackup, recovery: backupOpen && !blocked ? backup.recovery : null };

  const createBackup = () => {
    if (!canWrite) return;
    void runBackupWork("instance.backup", async () => {
      await command("backup_instance", { instanceId: instance.id });
      if (stillShown()) {
        setSelectedBackup("");
        setBackupFeedback({ text: t("library:notice.backupCreated") });
      }
      await refreshBackups();
    });
  };

  const reportRestoreFailure = (error: unknown) => {
    if (!stillShown()) throw error;
    const fault = normalizeError(error);
    setBackupFeedback({
      failed: true,
      text: restoreFailureText(fault.code, fault.params, t),
      paths: recoveryPathsOf(fault.code, fault.params, instance.gameDirectory),
    });
  };

  const restore = async () => {
    if (!canWrite || !chosenBackup || !await confirm(
      t("library:backupRestoreConfirm", {
        name: instance.name,
        date: chosenBackup.label + " (" + chosenBackup.metadata + ")",
      }),
      { tone: "danger" },
    )) return;
    if (!stillShown() || !backupGuard.current.canWrite || chosenBackup !== backupGuard.current.chosenBackup) return;
    void runBackupWork("instance.restore", async () => {
      setSelectedBackup("");
      setBackupFeedback(null);
      try {
        const result = await command<RestoreInstanceBackupResult>("restore_instance_backup", {
          instanceId: instance.id,
          backupId: chosenBackup.value,
        });
        if (stillShown()) setBackupFeedback({
          text: t("library:notice.backupRestored"),
          previousBackup: result.previousBackup,
          preservedDirectory: result.previousDirectory,
        });
      } catch (error) {
        reportRestoreFailure(error);
        await refreshBackups();
        return;
      }
      await refreshBackups(true);
      await onChanged();
    });
  };

  const recover = async () => {
    if (!backup.recovery || blocked) return;
    const packUpdate = backup.recovery.kind === "packUpdate";
    if (!await confirm(t(packUpdate ? "library:modpackUpdate.recoverConfirm" : "library:backupRecoverConfirm", { name: instance.name }))) return;
    if (!stillShown() || backupGuard.current.recovery !== backup.recovery) return;
    void runBackupWork("instance.restore", async () => {
      setBackupFeedback(null);
      try {
        const result = await command<RecoverInstanceRestoreResult>("recover_instance_restore", { instanceId: instance.id });
        if (stillShown()) setBackupFeedback({
          text: t(packUpdate ? "library:modpackUpdate.recovered" : "library:backupRecovered"),
          previousBackup: result.previousBackup,
          preservedDirectory: result.preservedDirectory,
        });
      } catch (error) {
        reportRestoreFailure(error);
        await refreshBackups();
        return;
      }
      await refreshBackups(true);
      await onChanged();
    });
  };

  const headerActions = (
    <div className="vx-detail-header__actions">
      {headerSwitcher}
      {running ? (
        <>
          <span className="vx-detail-header__running">
            <StatusMark state="running" />
            <span>{t("library:running")}</span>
            {elapsed ? <span className="vx-detail-header__elapsed">{elapsed}</span> : null}
          </span>
          <Button variant="secondary" tone="danger" icon={<CircleStop size={ICON.md} />} onClick={() => void stop(instance.id)}>
            {t("home:stop")}
          </Button>
        </>
      ) : (
        <Button
          variant="primary"
          icon={<Play size={ICON.md} />}
          disabled={blocksLaunch}
          title={blocksLaunch ? blockedText : undefined}
          onClick={onLaunch}
        >
          {t("common:actions.launch")}
        </Button>
      )}
      {mode === "drawer" && onOpenFullPage ? (
        <IconButton label={t("library:workspace.openFullPage")} icon={<Maximize2 />} onClick={() => onOpenFullPage(tab, report ?? undefined)} />
      ) : null}
      <MenuButton
        key={instance.id}
        label={t("library:manageInstance", { name: instance.name })}
        title={t("library:moreActions")}
        size="md"
        className="vx-detail-manage"
        minimumWidth={224}
        popupClassName="vx-detail-manage__popover"
        surfaceClassName="vx-detail-manage__menu"
      >
        <MenuItem onSelect={openFolder}>
          <span className="vx-detail-menu__item"><FolderOpen size={ICON.md} aria-hidden="true" />{t("library:openFolder")}</span>
        </MenuItem>
        <MenuItem disabled={copy.busy} onSelect={duplicate}>
          <span className="vx-detail-menu__item"><Copy size={ICON.md} aria-hidden="true" />{t("library:copyInstance")}</span>
        </MenuItem>
        <MenuItem onSelect={openBackups}>
          <span className="vx-detail-menu__item"><Archive size={ICON.md} aria-hidden="true" />{t("library:backups")}</span>
        </MenuItem>
        <MenuItem onSelect={remove}>
          <span className="vx-detail-menu__item"><Trash2 size={ICON.md} aria-hidden="true" />{t("library:remove")}</span>
        </MenuItem>
        {instance.kind === "version" ? (
          <MenuItem tone="danger" onSelect={removeFiles}>
            <span className="vx-detail-menu__item"><Trash2 size={ICON.md} aria-hidden="true" />{t("library:deleteFiles")}</span>
          </MenuItem>
        ) : null}
      </MenuButton>
    </div>
  );

  // Only the tab contents fade and slide. The page's bordered panel stays in place.
  const workspace = (panel: ReactNode) => mode === "page"
    ? <SizeGlide className="vx-detail-workspace vx-panel">{panel}</SizeGlide>
    : panel;

  return (
    <PageShell
      className={cn("vx-detail-page", mode === "drawer" ? "vx-detail-page--drawer" : "vx-detail-page--page")}
      data-mode={mode}
    >
      <header className="vx-detail-header">
        {mode === "drawer" ? (
          <IconButton size="sm" label={t("common:actions.close")} icon={<X />} onClick={onBack} />
        ) : (
          <IconButton size="sm" label={t("common:actions.back")} icon={<ArrowLeft />} onClick={onBack} />
        )}
        <div className="vx-detail-header__identity">
          <InstanceIdentity placement="detail" instance={instance} sharedLayout={mode === "page" && sharedIdentity} />
          <div className="vx-detail-header__text">
            <h1 id={titleId} tabIndex={-1} title={instance.name}>{instance.name}</h1>
            <p className="vx-detail-header__meta">
              <GameVersion instance={instance} />
              <span>{loaderText(instance, t)}</span>
              <Chip className="vx-detail-header__folder" label={<><FolderOpen size={ICON.xs} aria-hidden="true" />{folderLabel(folder)}</>} title={folder} />
            </p>
          </div>
        </div>
        {headerActions}
      </header>

      <InstanceTabStrip value={tab} onChange={(next) => changeTab(next)} />

      <div ref={contentRef} className="vx-detail-content vx-detail-layout">
        <Collapse open={blocksLaunch}>
          <Notice tone="warning" live="off" className="vx-detail-content__notice">{blockedText}</Notice>
        </Collapse>
        {workspace(<SectionPanel
          selectionKey={tab}
          order={instanceTabRegistry.ids().indexOf(tab)}
          onArrive={scrollToTop}
          id="instance-detail-panel"
          role="tabpanel"
          aria-labelledby={`instance-tab-${tab}`}
          className={mode === "drawer" ? "vx-detail-workspace" : undefined}
        >
          {deferContent ? <WorkspaceSkeleton /> : (
            <>
              {tab === "overview" ? (
                <InstanceOverview
                  instance={instance}
                  onChanged={instanceChanged}
                  onOpenBackups={openBackups}
                  onRequestBackup={(id, message) => {
                    if (shownId.current === id) openBackups();
                    else notify({
                      kind: "warning",
                      message: t("shell:queuePopover.taskStatus", { name: instance.name, status: message }),
                    });
                  }}
                  onBackupsChanged={refreshBackups}
                  onBrowseContent={onBrowseContent}
                  onOpenSettings={openInstanceSettings}
                />
              ) : null}
              {tab === "content" ? (
                <InstanceContent
                  key={instance.id + ":" + directoryRevision}
                  versionId={instance.versionId}
                  instanceId={instance.id}
                  loader={instance.loader}
                  directoryRevision={directoryRevision}
                  onBrowseContent={onBrowseContent}
                  onOpenSettings={openInstanceSettings}
                />
              ) : null}
              {tab === "worlds" ? (
                <InstanceWorlds
                  key={instance.id + ":" + directoryRevision}
                  versionId={instance.versionId}
                  instanceId={instance.id}
                />
              ) : null}
              {tab === "logs" ? (
                <InstanceLogs
                  key={instance.id}
                  versionId={instance.versionId}
                  instanceId={instance.id}
                  report={report?.id}
                  onReportTaken={reportTaken}
                />
              ) : null}
              {tab === "settings" ? (
                <InstanceSettings
                  key={instance.id}
                  instance={instance}
                  running={running}
                  onChanged={instanceChanged}
                  onBrowseContent={onBrowseContent}
                  onOpenSettings={onOpenSettings}
                  onRequestBackup={openBackups}
                  onBackupsChanged={refreshBackups}
                  onRequestDelete={instance.kind === "version" ? removeFiles : remove}
                />
              ) : null}
            </>
          )}
        </SectionPanel>)}
      </div>

      <Dialog
        open={backupOpen}
        onOpenChange={(open) => { if (!open) setBackupOpen(false); }}
        title={t("library:backups")}
        description={t("library:backupFor", { name: instance.name })}
        className="vx-detail-backup-dialog"
        footer={
          <>
            <Button variant="ghost" onClick={() => setBackupOpen(false)}>{t("common:actions.close")}</Button>
            <Button variant="secondary" disabled={!canWrite} aria-busy={backupPending || undefined} onClick={createBackup}>{t("library:createBackup")}</Button>
            <Button variant="secondary" disabled={!chosenBackup || !canWrite} onClick={() => void restore()}>
              {t("library:restoreBackup")}
            </Button>
          </>
        }
      >
        {backupRestriction ? <Notice tone="warning" live="off">{backupRestriction}</Notice> : null}
        {backup.error ? (
          <Notice tone="danger" actions={<Button variant="secondary" size="sm" onClick={openBackups}>{t("common:actions.retry")}</Button>}>
            {errorText(backup.error, t)}
          </Notice>
        ) : null}
        {backup.warnings.length ? (
          <Notice tone="warning">
            <p>{t("library:backupWarnings")}</p>
            <ul>{backup.warnings.map((warning) => (
              <li key={warning.fileName}>{t(`library:backupWarning.${warning.reason}`, { file: warning.fileName })}</li>
            ))}</ul>
          </Notice>
        ) : null}
        {backup.recovery ? (
          <Notice tone="warning" live="off" actions={
            <Button variant="secondary" onClick={recover} disabled={blocked}>
              {t(backup.recovery.kind === "packUpdate" ? "library:modpackUpdate.recover" : "library:backupRecover")}
            </Button>
          }>
            <p>{t(backup.recovery.kind === "packUpdate" ? "library:modpackUpdate.interrupted" : "library:backupInterrupted")}</p>
            <RecoveryPaths paths={backup.recovery} />
          </Notice>
        ) : null}
        {backupFeedback ? (
          <Notice tone={backupFeedback.failed ? "danger" : "success"}>
            <p>{backupFeedback.text}</p>
            {backupFeedback.paths ? <RecoveryPaths paths={backupFeedback.paths} /> : null}
            {backupFeedback.preservedDirectory ? (
              <p className="vx-path">{t("library:backupPreservedPath", { path: backupFeedback.preservedDirectory })}</p>
            ) : null}
            {backupFeedback.previousBackup ? (
              <p>{t("library:backupPreviousDate", { date: backupTime(backupFeedback.previousBackup.createdAt, i18n.language) })}</p>
            ) : null}
          </Notice>
        ) : null}
        {backup.busy ? <p className="vx-detail-muted" role="status">{t("common:status.loading")}</p>
          : backup.error ? null : choices.length ? (
            <Select
              aria-label={t("library:backupToRestore")}
              value={selectedBackup}
              onChange={setSelectedBackup}
              showSelectedMetadata
              disabled={backupPending}
              options={[{ value: "", label: t("library:selectBackup") }, ...choices]}
            />
          ) : <p className="vx-detail-muted">{t("library:workspace.noBackups")}</p>}
      </Dialog>

      <Dialog
        open={deleteOpen}
        onOpenChange={(open) => { if (!open) setDeleteOpen(false); }}
        title={t("library:workspace.deleteTitle", { name: instance.name })}
        description={t("library:deleteConfirm", { name: instance.name })}
        className="vx-detail-confirm-dialog"
        footer={<>
          <Button variant="ghost" onClick={() => setDeleteOpen(false)}>{t("common:actions.cancel")}</Button>
          {dependants.length === 0 ? (
            <>
              <Button variant="secondary" tone="danger" disabled={deleteBusy} data-delete-permanent
                data-delete-permanent-fallback={recycleUnavailable || undefined}
                {...(recycleUnavailable ? { "data-dialog-autofocus": true } : {})}
                onClick={() => destroy(true)}>
                {t("library:deletePermanently")}
              </Button>
              {recycleUnavailable ? null : (
                <Button variant="primary" disabled={deleteBusy} data-delete-recycle data-dialog-autofocus onClick={() => destroy(false)}>
                  {t("library:moveToRecycleBin")}
                </Button>
              )}
            </>
          ) : null}
        </>}
      >
        {dependants.length ? (
          <Notice tone="warning" live="off">
            <p>{t("library:deleteDependants")}</p>
            <ul>{dependants.map((name) => <li key={name}>{name}</li>)}</ul>
          </Notice>
        ) : (
          <p>{t(recycleUnavailable ? "library:deleteRecycleUnavailable" : "library:deleteRecycleHint")}</p>
        )}
        {deleteError ? <Notice tone="danger">{deleteError}</Notice> : null}
      </Dialog>
    </PageShell>
  );
}
