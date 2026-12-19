import { lazy, Suspense, useEffect, useId, useRef, useState } from "react";
import { Download } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/Button";
import { StatusMark } from "../../components/ui/StatusMark";
import { motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { CompletionFlight } from "../../visual/lattice/CompletionFlight";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import { taskTitle } from "../../features/downloads/taskText";
import type { DownloadTask, DownloadTasksModel } from "../../features/downloads/useDownloadTasks";

const loadQueuePopover = () => import("./QueuePopover");
const QueuePopover = lazy(() => loadQueuePopover().then(module => ({ default: module.QueuePopover })));
// Load the popover chunk when the app is idle, so the first open shows at once
// instead of after the chunk arrives (about 350 ms on a cold production start).
if (typeof window !== "undefined") {
  const idle = (window as Window & { requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number }).requestIdleCallback;
  if (idle) idle(() => void loadQueuePopover().catch(() => {}), { timeout: 4000 });
  else window.setTimeout(() => void loadQueuePopover().catch(() => {}), 2000);
}

export function QueueIndicator({
  activeCount, attentionCount, progress, recentlyCompleted, selected, onOpen, onBrowse, onOpenInstance,
  flightEnabled, tasks, model, onLibraryArrival,
}: {
  activeCount: number;
  attentionCount: number;
  progress?: Pick<DownloadTask, "bytesCompleted" | "bytesTotal" | "completed" | "total" | "status"> & { id?: string; stage?: string };
  recentlyCompleted: boolean;
  selected: boolean;
  onOpen: () => void;
  onBrowse: () => void;
  onOpenInstance: (id: string) => void;
  flightEnabled?: boolean;
  tasks: readonly DownloadTask[];
  model?: DownloadTasksModel;
  onLibraryArrival?: () => void;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const anchorRef = useRef<HTMLButtonElement>(null);
  const id = useId();
  const [open, setOpen] = useState(false);
  const [used, setUsed] = useState(false);
  function toggle() {
    setUsed(true);
    setOpen(current => !current);
  }
  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      const key = event.key.toLowerCase();
      if (event.defaultPrevented || !event.ctrlKey || event.altKey || event.metaKey || event.shiftKey
        || event.isComposing || (key !== "j" && event.code !== "KeyJ")) return;
      // The shell's window listener also handles shortcuts. Consume Ctrl+J here
      // before it reaches that listener, including when a modal owns the keys.
      event.preventDefault();
      if (event.repeat || anchorRef.current?.closest("[inert]") || document.querySelector("dialog[open], .vx-tour[data-present='true'], .vx-detail-drawer-layer[data-state='open']")) return;
      toggle();
    };
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  }, []);
  const bytes = Boolean(progress && progress.bytesTotal > 0);
  const completed = (bytes ? progress?.bytesCompleted : progress?.completed) ?? 0;
  const total = (bytes ? progress?.bytesTotal : progress?.total) ?? 0;
  const status = attentionCount ? "attention" : activeCount ? "active" : recentlyCompleted ? "done" : "idle";
  const liveTasks = tasks.filter(task => ["queued", "running", "paused"].includes(task.status));
  const downloading = activeCount > 0 && (
    liveTasks.length > 0
      ? liveTasks.some(task => task.stage !== "complete")
      : progress?.stage !== "complete"
  );
  const [lastWork, setLastWork] = useState({ count: activeCount, progress });
  if (downloading && (lastWork.count !== activeCount || lastWork.progress !== progress)) {
    setLastWork({ count: activeCount, progress });
  }
  const clearMs = motionDuration(tier, "slow") * 1000;
  useEffect(() => {
    if (downloading) return;
    if (lastWork.count === 0 && lastWork.progress === undefined) return;
    if (clearMs <= 0) {
      setLastWork({ count: 0, progress: undefined });
      return;
    }
    const timer = setTimeout(() => setLastWork({ count: 0, progress: undefined }), clearMs);
    return () => clearTimeout(timer);
  }, [clearMs, downloading, lastWork.count, lastWork.progress]);
  // New keys make a live region speak again when the same task fails twice.
  const [announcements, setAnnouncements] = useState<readonly { key: number; text: string }[]>([]);
  const announced = useRef(0);
  const statuses = useRef<ReadonlyMap<string, string>>(new Map());
  useEffect(() => {
    const ended = tasks.filter(task => ["running", "queued", "paused"].includes(statuses.current.get(task.id) ?? "")
      && ["completed", "failed", "interrupted"].includes(task.status));
    statuses.current = new Map(tasks.map(task => [task.id, task.status]));
    if (ended.length) setAnnouncements(ended.map(task => ({
      key: ++announced.current,
      text: t("shell:queuePopover.taskStatus", { name: taskTitle(task, t), status: t(`downloads:status.${task.status}`) }),
    })));
  }, [t, tasks]);
  const displayProgress = downloading ? progress : lastWork.progress;
  const displayBytes = downloading ? bytes : Boolean(displayProgress && displayProgress.bytesTotal > 0);
  const displayedCount = downloading ? activeCount : lastWork.count;
  const showCount = status === "active" && downloading && displayedCount > 0;
  const showProgress = downloading && displayedCount > 0;
  // The last work's bar stays until the underline has faded out.
  const keepsProgress = showProgress || (lastWork.count > 0 && lastWork.progress !== undefined);
  const label = status === "attention" ? t("shell:topbar.downloadsAttention", { count: attentionCount })
    : status === "active" ? t("shell:topbar.downloadsActive", { count: activeCount })
    : status === "done" ? t("shell:topbar.downloadsDone") : t("shell:topbar.downloadsIdle");

  return <>
    <Button ref={anchorRef} className="vx-bar-control vx-topbar__queue" variant="ghost" data-layer="downloads" data-tour-anchor="downloads"
      data-queue-state={status} data-has-work={activeCount > 0 ? "" : undefined} data-slide={tier === "full"} icon={<Download />}
      aria-current={selected ? "page" : undefined} aria-keyshortcuts="Control+6 Control+J" aria-label={label} title={label}
      aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? id : undefined} onClick={toggle}>
      <span className="vx-topbar__marker vx-topbar__marker-motion" data-visible={status === "attention"} aria-hidden="true">
        <StatusMark state="error" size="sm" />
      </span>
      <span className="vx-topbar__marker vx-topbar__marker-motion" data-visible={status === "done"} aria-hidden="true">
        <StatusMark state="ok" size="sm" />
      </span>
      <span className="vx-topbar__count vx-topbar__marker-motion" data-visible={showCount} aria-hidden="true">
        {displayedCount > 0 ? <span key={displayedCount}>{displayedCount > 99 ? "99+" : displayedCount}</span> : null}
      </span>
      <span className="vx-topbar__progress" data-visible={showProgress} aria-hidden="true">
        {keepsProgress ? <LatticeProgress variant="compact"
          taskId={displayProgress?.id}
          completed={downloading ? completed : (displayBytes ? displayProgress?.bytesCompleted : displayProgress?.completed) ?? 0}
          total={downloading ? total : (displayBytes ? displayProgress?.bytesTotal : displayProgress?.total) ?? 0}
          unit={displayBytes ? "bytes" : "items"} label={label} status={displayProgress?.status === "paused" ? "paused" : "active"} /> : null}
      </span>
    </Button>
    {/* Always mounted: a screen reader hears the end of a download on every page. */}
    <div className="sr-only" role="status">{announcements.map(({ key, text }) => <p key={key}>{text}</p>)}</div>
    {used ? <Suspense fallback={null}>
      <QueuePopover anchorRef={anchorRef} id={id} open={open} onOpenChange={setOpen} tasks={tasks} model={model}
        onOpenDownloads={onOpen} onBrowse={onBrowse} onOpenInstance={onOpenInstance} />
    </Suspense> : null}
    {tier === "full" && <div className="vx-topbar-flight" hidden={!flightEnabled} aria-hidden="true">
      <CompletionFlight enabled={flightEnabled === true} items={tasks}
        fallbackOriginSelector='[data-layer="downloads"]' onArrive={onLibraryArrival} />
    </div>}
  </>;
}
