import { useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { Archive, Box, Coffee, Download, Globe, Package, Pause, Play, X } from "lucide-react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../controller/LauncherProvider";
import { LauncherPopover, useLauncherPopover } from "../../components/InstanceSwitcher";
import { Button, IconButton } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/Feedback";
import { ListRow } from "../../components/ui/ListRow";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Notice } from "../../components/ui/Notice";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { StatusMark } from "../../components/ui/StatusMark";
import { ICON } from "../../design/icons";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { groupDownloadTasks, taskActions, useDownloadTasks, type DownloadTask, type DownloadTaskAction, type DownloadTasksModel } from "../../features/downloads/useDownloadTasks";
import { formatNumber } from "../../i18n/format";
import { normalizeError } from "../../lib/errors";
import type { Instance } from "../../lib/launcher";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";

const kinds: Record<string, typeof Download> = {
  launch: Box, install: Box, loader: Box, "instance-create": Box, java: Coffee,
  resource: Package, modpack: Package, backup: Archive, "world-backup": Archive, "server-install": Globe,
};

function taskInstance(task: DownloadTask, instances: Instance[]) {
  const exact = instances.find(instance => task.target === instance.id || task.target === instance.gameDirectory);
  if (exact) return exact;
  if (!["launch", "install", "loader", "instance-create", "modpack", "modpack-update", "clone", "launcher-import"].includes(task.kind)) return undefined;
  const matches = instances.filter(instance => task.target === instance.versionId
    || task.target === instance.name || task.displayTarget === instance.name);
  return matches.length === 1 ? matches[0] : undefined;
}

function QueueRowMotion({ children }: { children: ReactNode }) {
  const { tier } = useMotionTier();
  const present = useIsPresent();
  if (tier === "none") return <div>{children}</div>;
  return <motion.div inert={!present || undefined} aria-hidden={!present || undefined}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0, transition: { duration: MOTION.duration.exit } }}
    transition={{ duration: MOTION.duration.content, ease: MOTION.ease }}>
    {children}
  </motion.div>;
}

function taskTitle(task: DownloadTask, kind: string) {
  const target = (task.displayTarget || task.target).trim().split(/[\\/]/).filter(Boolean).at(-1) ?? "";
  const targetIsId = /^(?:[0-9a-f]{32}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/i.test(target);
  return target && !targetIsId && target !== "." && target !== ".." ? target : kind;
}

interface QueuePopoverProps {
  tasks: readonly DownloadTask[];
  /**
   * The app's download model. Reading it keeps the popover on the same data as
   * the top bar from the first frame; without it the popover loads its own copy.
   */
  model?: DownloadTasksModel;
  onOpenDownloads: () => void;
  onBrowse: () => void;
  onOpenInstance: (id: string) => void;
}

export function QueuePopover({ anchorRef, open, onOpenChange, id, ...props }: QueuePopoverProps & {
  anchorRef: RefObject<HTMLButtonElement | null>;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  id: string;
}) {
  const layer = useLauncherPopover({ anchorRef, size: [420, 480], compactSize: [380, 440], onClose: () => onOpenChange(false) });
  const { show, open: present, dismiss } = layer;
  useLayoutEffect(() => {
    if (open) show();
    else if (present) dismiss();
  }, [dismiss, open, present, show]);
  return layer.popup.portalRoot ? <QueueContents {...props} layer={layer} id={id} /> : null;
}

type QueueContentsProps = QueuePopoverProps & {
  layer: ReturnType<typeof useLauncherPopover>;
  id: string;
};

function QueueContents(props: QueueContentsProps) {
  return props.model ? <QueueBody {...props} model={props.model} /> : <QueueWithOwnModel {...props} />;
}

function QueueWithOwnModel(props: QueueContentsProps) {
  const model = useDownloadTasks();
  return <QueueBody {...props} model={model} />;
}

function QueueBody({ layer, id, tasks, model, onOpenDownloads, onBrowse, onOpenInstance }: QueueContentsProps & { model: DownloadTasksModel }) {
  const { t, i18n } = useTranslation();
  const { data } = useLauncher();
  const openRef = useRef<HTMLButtonElement>(null);
  const [pausing, setPausing] = useState(false);
  const bulkInProgress = useRef(false);
  // The indicator already has a snapshot. Use it while this layer subscribes,
  // grouped and ordered exactly like the model, so the rows shown first are the
  // rows that stay (a different order swapped the three "done" rows on open and
  // the popover grew while the old rows faded out).
  const snapshot = useMemo(() => groupDownloadTasks(tasks), [tasks]);
  const waiting = model.loading && !model.tasks?.length;
  const active = waiting ? snapshot.active : model.active ?? snapshot.active;
  const history = waiting ? snapshot.history : model.history ?? snapshot.history;
  const attention = history.filter(task => task.status === "failed" || task.status === "interrupted");
  const done = history.filter(task => task.status === "completed").slice(0, 3);
  const currentActive = active;
  const currentAttention = attention;
  const currentDone = done;
  const hasRows = currentActive.length + currentAttention.length + currentDone.length > 0;
  const blocked = model.loading || model.busyTaskId != null || model.bulkBusy || pausing;
  const previous = useRef<Map<string, string>>(new Map(tasks.map(task => [task.id, task.status])));
  const [announcement, setAnnouncement] = useState("");
  const titleFor = (task: DownloadTask) => taskTitle(task, t(`downloads:tasks.kind.${task.kind}`, { defaultValue: t("downloads:tasks.kind.unknown") }));

  useLayoutEffect(() => {
    if (!model.tasks?.length && model.loading) return;
    const next = model.tasks ?? tasks;
    const changed = next.filter(task => {
      const status = previous.current.get(task.id);
      return status && ["running", "queued", "paused"].includes(status) && ["completed", "failed", "interrupted"].includes(task.status);
    });
    previous.current = new Map(next.map(task => [task.id, task.status]));
    const last = changed.at(-1);
    if (!last) return;
    setAnnouncement(t("shell:queuePopover.taskStatus", {
      name: taskTitle(last, t(`downloads:tasks.kind.${last.kind}`, { defaultValue: t("downloads:tasks.kind.unknown") })),
      status: t(`downloads:status.${last.status}`),
    }));
    if (layer.open && document.activeElement === document.body) openRef.current?.focus({ preventScroll: true });
  }, [layer.open, model.loading, model.tasks, t, tasks]);

  function go(action: () => void) {
    layer.dismiss();
    action();
  }

  async function pauseAll() {
    if (bulkInProgress.current || blocked) return;
    bulkInProgress.current = true;
    setPausing(true);
    try {
      for (const task of currentActive) {
        if (taskActions(task.status).includes("pause")) await model.act(task, "pause");
      }
    } finally {
      bulkInProgress.current = false;
      setPausing(false);
    }
  }

  function act(task: DownloadTask, action: DownloadTaskAction, button: HTMLButtonElement) {
    if (blocked || bulkInProgress.current) return;
    // The command can remove or disable the invoking button immediately.
    if (document.activeElement === button) openRef.current?.focus({ preventScroll: true });
    void model.act(task, action);
  }

  return <LauncherPopover layer={layer} id={id} className="vx-queue-popup" label={t("downloads:title")} initialFocus={openRef}>
    <header className="vx-queue-popup__header">
      <SectionHeading as="h2" title={t("downloads:title")}
        count={formatNumber(currentActive.length, i18n.language)} />
      <Button ref={openRef} size="sm" variant="ghost" onClick={() => go(onOpenDownloads)}>{t("shell:queuePopover.openDownloads")}</Button>
    </header>
    <div className="vx-launcher-popover__body vx-queue-popup__body">
      <LoadingStatus active={model.loading && !hasRows}>{t("common:status.loading")}</LoadingStatus>
      {model.error ? <Notice tone="danger" className="vx-launcher-popover__error">
        {t(`downloads:errors.${model.error.code}`, { ...model.error.params, defaultValue: t("common:errors.internalUnexpected") })}
      </Notice> : null}
      {!model.loading && !hasRows ? <EmptyState variant="inline" title={t("shell:queuePopover.empty")}
        action={<Button variant="ghost" size="sm" onClick={() => go(onBrowse)}>{t("downloads:empty.discover")}</Button>} /> : null}
      <AnimatePresence initial={false}>
        {currentActive.length ? <QueueRowMotion key="active">
          <SectionHeading as="h3" variant="overline" title={t("downloads:active")} count={formatNumber(currentActive.length, i18n.language)} />
          <AnimatePresence initial={false}>
            {currentActive.slice(0, 3).map(task => {
              const title = titleFor(task);
              const kind = t(`downloads:tasks.kind.${task.kind}`, { defaultValue: t("downloads:tasks.kind.unknown") });
              const Icon = kinds[task.kind] ?? Download;
              const status = t(`downloads:status.${task.status}`, { defaultValue: t("downloads:status.unknown") });
              const stage = task.status === "running" ? t(`downloads:tasks.stage.${task.stage}`, { defaultValue: status }) : status;
              const bytes = task.bytesTotal > 0;
              const total = bytes ? task.bytesTotal : task.total;
              const completed = bytes ? task.bytesCompleted : task.completed;
              const percent = total > 0 ? t("downloads:progress.percent", { percent: formatNumber(Math.round(100 * Math.min(1, Math.max(0, completed / total))), i18n.language) }) : undefined;
              return <QueueRowMotion key={task.id}>
                <div className="vx-queue-popup__active-row" data-queue-task={task.id}>
                  <ListRow divider={false} leading={<Icon size={ICON.md} aria-label={kind} role="img" />} title={<span title={title}>{title}</span>}
                    description={<span title={stage}>{stage}</span>}
                    meta={percent}
                    actions={taskActions(task.status).map(action => {
                      const ActionIcon = action === "pause" ? Pause : action === "resume" ? Play : X;
                      const label = t(`common:actions.${action}`);
                      return <IconButton key={action === "cancel" ? "cancel" : "toggle"} size="sm" label={`${label}: ${title}`} icon={<ActionIcon />}
                        disabled={blocked} onClick={event => act(task, action, event.currentTarget)} />;
                    })} />
                  <LatticeProgress variant="compact" completed={completed} total={total} unit={bytes ? "bytes" : "items"}
                    label={title} status={task.status === "paused" ? "paused" : "active"} />
                </div>
              </QueueRowMotion>;
            })}
          </AnimatePresence>
        </QueueRowMotion> : null}
        {currentAttention.length ? <QueueRowMotion key="attention">
          <SectionHeading as="h3" variant="overline" title={t("shell:queuePopover.attention")} count={formatNumber(currentAttention.length, i18n.language)} />
          <AnimatePresence initial={false}>
            {currentAttention.map(task => {
              const title = titleFor(task);
              const cause = normalizeError(task.error);
              const fallback = task.status === "interrupted"
                ? t(task.retryable ? "downloads:interruptedDescription" : "downloads:interruptedNoRetry")
                : t("downloads:errors.taskFailed");
              const reason = t(`downloads:errors.${cause.code}`, { ...cause.params, defaultValue: task.error ? cause.detail || fallback : fallback });
              return <QueueRowMotion key={task.id}>
                <ListRow className="vx-queue-popup__attention-row" divider={false} leading={<StatusMark state="error" />}
                  title={<span title={title}>{title}</span>} description={<span title={reason}>{reason}</span>}
                  actions={taskActions(task.status, task.retryable).includes("retry") ? <Button size="sm" variant="secondary" disabled={blocked}
                    onClick={event => act(task, "retry", event.currentTarget)}>{t("common:actions.retry")}</Button> : undefined} />
              </QueueRowMotion>;
            })}
          </AnimatePresence>
        </QueueRowMotion> : null}
        {currentDone.length ? <QueueRowMotion key="done">
          <SectionHeading as="h3" variant="overline" title={t("shell:queuePopover.done")} count={formatNumber(currentDone.length, i18n.language)} />
          <AnimatePresence initial={false}>
            {currentDone.map(task => {
              const title = titleFor(task);
              const instance = taskInstance(task, data.instances ?? []);
              return <QueueRowMotion key={task.id}>
                <ListRow className="vx-queue-popup__done-row" divider={false} leading={<StatusMark state="ok" />}
                  title={<span title={title}>{title}</span>}
                  actions={instance ? <Button size="sm" variant="ghost" onClick={() => go(() => onOpenInstance(instance.id))}>{t("shell:queuePopover.open")}</Button> : undefined} />
              </QueueRowMotion>;
            })}
          </AnimatePresence>
        </QueueRowMotion> : null}
      </AnimatePresence>
    </div>
    <span className="sr-only" role="status">{announcement}</span>
    {currentActive.length ? <footer className="vx-launcher-popover__footer vx-queue-popup__footer">
      <Button size="sm" variant="ghost" disabled={blocked || !currentActive.some(task => task.status === "running")}
        onClick={() => { openRef.current?.focus({ preventScroll: true }); void pauseAll(); }}>{t("shell:queuePopover.pauseAll")}</Button>
    </footer> : null}
  </LauncherPopover>;
}
