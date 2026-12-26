import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { AnimatePresence } from "motion/react";
import {
  Archive,
  Boxes,
  CircleUserRound,
  Coffee,
  Copy,
  Download,
  Package,
  Pause,
  Play,
  RotateCcw,
  Rocket,
  Server,
  X,
} from "lucide-react";
import {
  downloadKindRegistry,
  downloadStageRegistry,
  type Registry,
} from "../../app/registry";
import { Badge } from "../../components/ui/Badge";
import { IconButton } from "../../components/ui/Button";
import { Fold } from "../../components/ui/Fold";
import { RollingDigits } from "../../components/ui/RollingDigits";
import { RateOscilloscope } from "../../components/ui/RateOscilloscope";
import { StatusWeave, type StatusWeaveKind } from "../../components/ui/StatusWeave";
import { ICON } from "../../design/icons";
import { useMotionTier } from "../../design/useMotionTier";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import type { LatticeStatus } from "../../visual/lattice/model";
import { formatBytes, formatDate, formatNumber } from "../../i18n/format";
import {
  taskActions,
  type DownloadTask,
  type DownloadTaskAction,
} from "./useDownloadTasks";
import { taskFailure, updateBatchTitle } from "./taskText";

export function registeredLabel(registry: Registry, id: string): string {
  return registry.get(registry.ids().includes(id) ? id : "unknown").labelKey;
}

function latticeStatus(status: string): LatticeStatus {
  if (status === "completed") return "done";
  if (status === "failed") return "error";
  if (status === "paused" || status === "interrupted") return "paused";
  if (status === "cancelled") return "unknown";
  return "active";
}

function weaveStatus(status: string): StatusWeaveKind {
  if (status === "completed") return "ready";
  if (status === "failed" || status === "interrupted") return "error";
  if (status === "queued" || status === "paused" || status === "cancelled") return "paused";
  return "downloading";
}

function StatusIcon({ status }: { status: string }) {
  return <StatusWeave status={weaveStatus(status)} />;
}

const actionIcons = {
  pause: Pause,
  resume: Play,
  cancel: X,
  retry: RotateCcw,
};

/** One icon per task family, because the row's kind is read before its text. */
const kindIcons: Record<string, typeof Download> = {
  install: Download,
  resource: Boxes,
  modpack: Package,
  java: Coffee,
  server: Server,
  launch: Rocket,
  loader: Package,
  clone: Copy,
  backup: Archive,
  restore: Archive,
  "modpack-update": Package,
  "modpack-update-plan": Package,
  export: Package,
  "world-backup": Archive,
  "world-import": Archive,
  "local-resource-import": Boxes,
  "resource-check": Boxes,
  "resource-update": Boxes,
  "server-install": Server,
  "server-import": Server,
  "server-start": Server,
  "default-skin": CircleUserRound,
  "instance-create": Copy,
  "launcher-import": Package,
};

function KindIcon({ kind }: { kind: string }) {
  const Icon = kindIcons[kind] ?? Download;
  return (
    <span className="vx-task-row__kind-icon" aria-hidden="true">
      <Icon size={ICON.md} />
    </span>
  );
}

export function safeTargetLabel(task: DownloadTask): string {
  if (task.kind === "default-skin") {
    return task.target.toLowerCase() === "alex" ? "Alex" : task.target.toLowerCase() === "steve" ? "Steve" : "";
  }
  // Prefer a native display name; old journals only carry an opaque target or file path.
  const target = (task.displayTarget || task.target).trim().replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, "");
  const leaf = target.split(/[\\/]/).filter(Boolean).at(-1) ?? "";
  if (/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(leaf) || /^[0-9a-f]{32}$/i.test(leaf)) return "";
  return leaf === "." || leaf === ".." || /^[a-z]:$/i.test(leaf) ? "" : leaf;
}

/** The row's visible name; the kind badge carries the kind instead of repeating it. */
export function downloadTaskName(task: DownloadTask, kind: string, t: TFunction): string {
  return updateBatchTitle(task, t) || safeTargetLabel(task) || kind;
}

/** The full "kind: target" sentence used for tooltips and accessible labels. */
export function downloadTaskTitle(task: DownloadTask, kind: string, t: TFunction): string {
  const target = updateBatchTitle(task, t) || safeTargetLabel(task);
  return target ? t("downloads:taskTitle", { kind, target }) : kind;
}

function remainingLabel(seconds: number, locale: string): { unit: "seconds" | "minutes"; value: string } {
  const rounded = Math.max(1, Math.round(seconds));
  if (rounded >= 60) {
    return { unit: "minutes", value: formatNumber(Math.max(1, Math.round(rounded / 60)), locale) };
  }
  return { unit: "seconds", value: formatNumber(rounded, locale) };
}

function TaskRow({
  task,
  rate,
  busyTaskId,
  onAction,
  animated,
  fullMotion,
  compact,
  leaving = false,
}: {
  task: DownloadTask;
  rate?: number;
  busyTaskId: string | null;
  onAction: (task: DownloadTask, action: DownloadTaskAction) => void;
  animated: boolean;
  fullMotion: boolean;
  compact: boolean;
  /** A row that is folding shut; another one may own the task's identity by now. */
  leaving?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const titleId = useId();
  const kindId = useId();
  const kind = t(registeredLabel(downloadKindRegistry, task.kind), {
    ns: "downloads",
  });
  const name = downloadTaskName(task, kind, t);
  const title = downloadTaskTitle(task, kind, t);
  const stage = t(registeredLabel(downloadStageRegistry, task.stage), {
    ns: "downloads",
  });
  // A stage the backend does not publish is not a stage: show the status
  // instead of claiming the task is in an "unknown stage".
  const stageKnown = downloadStageRegistry.ids().some((id) => id === task.stage) && task.stage !== "unknown";
  const status = t(`downloads:status.${task.status}`, {
    defaultValue: t("downloads:status.unknown"),
  });
  const fileTotalKnown = Number.isFinite(task.total) && task.total > 0;
  const safeFilesCompleted = Math.max(
    0,
    Math.min(
      Number.isFinite(task.completed) ? task.completed : 0,
      fileTotalKnown ? task.total : Number.POSITIVE_INFINITY,
    ),
  );
  const filesCompleted = formatNumber(safeFilesCompleted, i18n.language);
  const filesTotal = fileTotalKnown
    ? formatNumber(task.total, i18n.language)
    : t("downloads:progress.unknownShort");
  const bytesTotalKnown =
    Number.isFinite(task.bytesTotal) && task.bytesTotal > 0;
  const safeBytesCompleted = bytesTotalKnown
    ? Math.max(
        0,
        Math.min(
          Number.isFinite(task.bytesCompleted) ? task.bytesCompleted : 0,
          task.bytesTotal,
        ),
      )
    : Math.max(
        0,
        Number.isFinite(task.bytesCompleted) ? task.bytesCompleted : 0,
      );
  const bytesCompleted = formatBytes(safeBytesCompleted, i18n.language);
  const bytesTotal = bytesTotalKnown
    ? formatBytes(task.bytesTotal, i18n.language)
    : t("downloads:progress.unknownShort");
  const progressBasis = bytesTotalKnown
    ? "bytes"
    : fileTotalKnown
      ? "items"
      : "unknown";
  const progressCompleted = bytesTotalKnown
    ? safeBytesCompleted
    : fileTotalKnown
      ? safeFilesCompleted
      : 0;
  const progressTotal = bytesTotalKnown
    ? task.bytesTotal
    : fileTotalKnown
      ? task.total
      : 0;
  const percent = bytesTotalKnown
    ? Math.round((safeBytesCompleted / task.bytesTotal) * 100)
    : fileTotalKnown
      ? Math.round((safeFilesCompleted / task.total) * 100)
      : null;
  const percentText = percent !== null
    ? t("downloads:progress.percent", {
        percent: formatNumber(percent, i18n.language),
      })
    : null;
  const progressLabel = bytesTotalKnown
    ? t("downloads:progress.byteLabel", {
        completed: bytesCompleted,
        total: bytesTotal,
      })
    : fileTotalKnown
      ? t("downloads:progress.files", {
          completed: filesCompleted,
          total: filesTotal,
        })
      : t("downloads:progress.byteLabelUnknown", { completed: bytesCompleted });
  const bytesText = bytesTotalKnown
    ? `${bytesCompleted} / ${bytesTotal}`
    : safeBytesCompleted > 0
      ? t("downloads:progress.bytesCompleted", { completed: bytesCompleted })
      : t("downloads:progress.sizePending");
  const filesText = fileTotalKnown
    ? t("downloads:progress.files", {
        completed: filesCompleted,
        total: filesTotal,
      })
    : t("downloads:progress.completedUnknown", { completed: filesCompleted });
  const runningRate = task.status === "running" && rate !== undefined && Number.isFinite(rate) && rate > 0
    ? rate
    : undefined;
  const remainingBytes = task.remainingBytes ?? (task.bytesTotal - safeBytesCompleted);
  const remaining = runningRate && bytesTotalKnown && remainingBytes > 0
    ? remainingLabel(remainingBytes / runningRate, i18n.language)
    : null;
  const actions = taskActions(task.status, task.retryable);
  const actionButtons = actions.filter((action) => !compact || action === "retry").map(action => {
    const Icon = actionIcons[action], label = t(`common:actions.${action}`);
    // Pause turns into Resume in place, so the focus stays on it.
    return <IconButton key={action === "resume" ? "pause" : action} variant="ghost" size="sm" icon={<Icon />}
      loading={busyTaskId === task.id} disabled={busyTaskId !== null}
      label={`${label}: ${title}`} onClick={() => onAction(task, action)} />;
  });
  // A queued task becomes running before its first progress event, so that
  // snapshot still carries the pre-run "queued" stage. A running task must not
  // claim it is waiting in the queue; show its status until a real stage lands.
  const stageText = task.status === "running" && stageKnown && task.stage !== "queued"
    ? stage
    : status;
  const historySize = bytesTotalKnown
    ? task.status === "completed"
      ? bytesTotal
      : `${bytesCompleted} / ${bytesTotal}`
    : safeBytesCompleted > 0
      ? bytesCompleted
      : "—";

  const failure = task.status === "failed" || task.status === "interrupted" ? taskFailure(task, t, i18n.language) : null;

  if (compact) return <article className="vx-task-row vx-task-row--history"
    data-task-id={leaving ? undefined : task.id} data-status={task.status} data-stage={task.stage}
    data-bytes-completed={task.bytesCompleted} data-bytes-total={task.bytesTotal} data-progress-basis={progressBasis}
    data-visual-owner="lattice" aria-busy={busyTaskId === task.id || undefined}
    aria-labelledby={`${titleId} ${kindId}`} tabIndex={-1}>
    <div className="vx-task-row__name">
      <h3 id={titleId} title={title}>{name}</h3>
      {failure ? <p className="vx-task-row__failure" title={task.cause ? failure : task.error || failure}>{failure}</p> : null}
    </div>
    <span className="vx-task-row__kind" id={kindId} title={kind}>{kind}</span>
    <span className="vx-task-row__size">{historySize}</span>
    <time className="vx-task-row__finished" dateTime={task.updatedAt}>{formatDate(task.updatedAt, i18n.language)}</time>
    <span className="vx-task-row__status" data-status={task.status}><StatusIcon status={task.status} />{status}</span>
    <span className="vx-task-row__actions">{actionButtons}</span>
  </article>;

  return (
    <article
      className="vx-task-row vx-well"
      data-task-id={leaving ? undefined : task.id}
      data-status={task.status}
      data-stage={task.stage}
      data-bytes-completed={task.bytesCompleted}
      data-bytes-total={task.bytesTotal}
      data-progress-basis={progressBasis}
      data-visual-owner="lattice"
      aria-busy={busyTaskId === task.id || undefined}
      aria-labelledby={`${titleId} ${kindId}`}
    >
      <header className="vx-task-row__header">
        <KindIcon kind={task.kind} />
        <h3 id={titleId} className="vx-task-row__title" title={title}>{name}</h3>
        <Badge id={kindId} className="vx-task-row__kind" title={kind}>
          <span className="vx-task-row__kind-label">{kind}</span>
        </Badge>
        <div className="vx-task-row__actions">{actionButtons}</div>
      </header>

      <div className="vx-task-row__progress">
        <LatticeProgress
          completed={progressCompleted}
          total={progressTotal}
          bytesPerSecond={runningRate}
          status={latticeStatus(task.status)}
          label={progressLabel}
          unit={progressBasis === "bytes" ? "bytes" : "items"}
          animated={animated}
        />
        {percentText !== null ? (
          <strong className="vx-task-row__percent">
            {/* Every tier draws the same figure; calm tiers get it without the roll. */}
            <RollingDigits
              text={percentText}
              animated={fullMotion && task.status === "running"}
            />
          </strong>
        ) : null}
        {/* A running task keeps the 96x18 instrument mounted before its first
            rate sample; a zero rate draws the silent dot grid, never a hole. */}
        {task.status === "running" && fullMotion ? (
          <RateOscilloscope rate={runningRate ?? 0} animated={fullMotion} />
        ) : null}
      </div>

      <div className="vx-task-row__meta">
        <span className="vx-task-row__bytes">{bytesText}</span>
        <span className="vx-task-row__files">{filesText}</span>
        {runningRate !== undefined ? (
          <span className="vx-task-row__rate">
            {t("downloads:progress.rate", {
              rate: formatBytes(runningRate, i18n.language),
            })}
          </span>
        ) : null}
        {remaining?.unit === "seconds" ? (
          <span className="vx-task-row__remaining">
            {t("downloads:progress.leftSeconds", { seconds: remaining.value })}
          </span>
        ) : remaining?.unit === "minutes" ? (
          <span className="vx-task-row__remaining">
            {t("downloads:progress.leftMinutes", { minutes: remaining.value })}
          </span>
        ) : null}
        <span className="vx-task-row__stage" data-status={task.status}>
          <StatusIcon status={task.status} />{stageText}
        </span>
      </div>
    </article>
  );
}

export function TaskList({
  tasks,
  rates,
  busyTaskId,
  onAction,
  isNew,
  animateFirst = false,
  compact = false,
}: {
  tasks: DownloadTask[];
  rates: Record<string, number>;
  busyTaskId: string | null;
  onAction: (task: DownloadTask, action: DownloadTaskAction) => void;
  /** Whether the task has only just come here. Any other row a filter or a longer list brings comes at its full height. */
  isNew?: (task: DownloadTask) => boolean;
  animateFirst?: boolean;
  compact?: boolean;
}) {
  const { tier } = useMotionTier();
  const fullMotion = tier === "full";
  // Calm tiers keep the rate text only; the graphic is a full-tier instrument.
  const row = (task: DownloadTask, index: number, leaving = false) => (
    <TaskRow
      key={task.id}
      task={task}
      rate={rates[task.id]}
      busyTaskId={busyTaskId}
      onAction={onAction}
      animated={animateFirst && index === 0}
      fullMotion={fullMotion}
      compact={compact}
      leaving={leaving}
    />
  );
  // Every row folds open and shut in its own wrapper, which carries the space to
  // the next card too. A leaving row is inert: its actions belong to a task that
  // is no longer here.
  return (
    <div className={compact ? "vx-task-list vx-task-list--history vx-arrive" : "vx-task-list vx-arrive"}>
      <AnimatePresence initial={false}>
        {tasks.map((task, index) => (
          <Fold key={task.id} className={compact ? "vx-task-list__history-item" : "vx-task-row-slot"} whole={isNew ? !isNew(task) : false}>
            {(leaving) => row(task, index, leaving)}
          </Fold>
        ))}
      </AnimatePresence>
    </div>
  );
}
