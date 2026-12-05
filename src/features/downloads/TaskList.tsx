import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import {
  Pause,
  Play,
  RotateCcw,
  X,
} from "lucide-react";
import {
  downloadKindRegistry,
  downloadStageRegistry,
  type Registry,
} from "../../app/registry";
import { Button } from "../../components/ui/Button";
import { MatrixDigits } from "../../components/ui/MatrixDigits";
import { RateOscilloscope } from "../../components/ui/RateOscilloscope";
import { StatusWeave, type StatusWeaveKind } from "../../components/ui/StatusWeave";
import { MOTION, motionDuration, type MotionTier } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import type { LatticeStatus } from "../../visual/lattice/model";
import { formatBytes, formatDate, formatNumber } from "../../i18n/format";
import {
  taskActions,
  type DownloadTask,
  type DownloadTaskAction,
} from "./useDownloadTasks";

function registeredLabel(registry: Registry, id: string): string {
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

function safeTargetLabel(task: DownloadTask): string {
  if (task.kind === "default-skin") {
    return task.target.toLowerCase() === "alex" ? "Alex" : task.target.toLowerCase() === "steve" ? "Steve" : "";
  }
  // Prefer a native display name; old journals only carry an opaque target or file path.
  const target = (task.displayTarget || task.target).trim().replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, "");
  const leaf = target.split(/[\\/]/).filter(Boolean).at(-1) ?? "";
  if (/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(leaf) || /^[0-9a-f]{32}$/i.test(leaf)) return "";
  return leaf === "." || leaf === ".." || /^[a-z]:$/i.test(leaf) ? "" : leaf;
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
  /** A finished active card that is collapsing; the history row now owns the task's identity. */
  leaving?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const titleId = useId();
  const kind = t(registeredLabel(downloadKindRegistry, task.kind), {
    ns: "downloads",
  });
  const target = safeTargetLabel(task);
  const title = target ? t("downloads:taskTitle", { kind, target }) : kind;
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
  const actions = taskActions(task.status, task.retryable);
  const actionButtons = actions.map(action => {
    const Icon = actionIcons[action], label = t(`common:actions.${action}`);
    return <Button key={action} variant="ghost" size="sm" icon={<Icon />}
      loading={busyTaskId === task.id} disabled={busyTaskId !== null} aria-label={`${label}: ${title}`}
      onClick={() => onAction(task, action)}>{label}</Button>;
  });

  if (compact) return <article className="vx-task-row vx-task-row--history"
    data-task-id={task.id} data-status={task.status} data-stage={task.stage}
    data-bytes-completed={task.bytesCompleted} data-bytes-total={task.bytesTotal} data-progress-basis={progressBasis}
    data-visual-owner="lattice" aria-busy={busyTaskId === task.id || undefined} aria-labelledby={titleId}>
    <header className="vx-task-row__header"><h3 id={titleId} title={title}>{title}</h3></header>
    <span className="vx-task-row__status" data-status={task.status}><StatusIcon status={task.status} />{status}</span>
    <span className="vx-task-row__summary">{bytesTotalKnown ? `${bytesCompleted} / ${bytesTotal}`
      : safeBytesCompleted > 0 ? bytesCompleted : t("downloads:historyFiles", { count: safeFilesCompleted })}</span>
    <time dateTime={task.updatedAt}>{formatDate(task.updatedAt, i18n.language)}</time>
    <div className="vx-task-row__actions">{actionButtons}</div>
  </article>;

  return (
    <article
      className="vx-task-row"
      data-task-id={leaving ? undefined : task.id}
      data-status={task.status}
      data-stage={task.stage}
      data-bytes-completed={task.bytesCompleted}
      data-bytes-total={task.bytesTotal}
      data-progress-basis={progressBasis}
      data-visual-owner="lattice"
      aria-busy={busyTaskId === task.id || undefined}
      aria-labelledby={titleId}
    >
      <header className="vx-task-row__header">
        <div className="vx-task-row__identity">
          <h3 id={titleId} title={title}>
            {title}
          </h3>
          <p className="vx-task-row__stage" data-status={task.status}>
            <StatusIcon status={task.status} />
            {task.status === "running" && stageKnown ? stage : status}
          </p>
        </div>
        {task.status === "running" && stageKnown ? <span className="sr-only">{status}</span> : null}
        {actions.length ? <div className="vx-task-row__actions">{actionButtons}</div> : <span />}
      </header>

      <div className="vx-task-row__progress">
        <div className="vx-task-row__readout">
          <div className="vx-task-row__bytes-block">
            {bytesTotalKnown ? (
              <strong className="vx-task-row__bytes">
                {bytesCompleted} / {bytesTotal}
              </strong>
            ) : safeBytesCompleted > 0 ? (
              <strong className="vx-task-row__bytes">
                {t("downloads:progress.bytesCompleted", {
                  completed: bytesCompleted,
                })}
              </strong>
            ) : (
              <strong className="vx-task-row__bytes">
                {t("downloads:progress.sizePending")}
              </strong>
            )}
          </div>
          {percentText !== null ? (
            <strong className="vx-task-row__percent">
              {/* Every tier draws the same dot readout (L-17 acceptance); calm tiers get it static. */}
              <MatrixDigits
                text={percentText}
                animated={fullMotion && task.status === "running"}
                size="lg"
              />
            </strong>
          ) : null}
        </div>
        <LatticeProgress
          completed={progressCompleted}
          total={progressTotal}
          status={latticeStatus(task.status)}
          label={progressLabel}
          unit={progressBasis === "bytes" ? "bytes" : "items"}
          animated={animated}
        />
        <div className="vx-task-row__meta">
          <span className="vx-task-row__stage-copy">
            {fileTotalKnown
              ? t("downloads:progress.files", {
                  completed: filesCompleted,
                  total: filesTotal,
                })
              : t("downloads:progress.completedUnknown", {
                  completed: filesCompleted,
                })}
          </span>
          {rate !== undefined &&
          Number.isFinite(rate) &&
          rate > 0 &&
          task.status === "running" ? (
            <>
              <span className="vx-task-row__rate">
                {t("downloads:progress.rate", {
                  rate: formatBytes(rate, i18n.language),
                })}
              </span>
              {fullMotion ? (
                <RateOscilloscope rate={rate} animated={fullMotion} />
              ) : null}
            </>
          ) : null}
          <time className="vx-task-row__updated" dateTime={task.updatedAt}>
            {formatDate(task.updatedAt, i18n.language)}
          </time>
        </div>
      </div>

      {task.status === "failed" ? (
        <p className="vx-task-row__message">
          {t("downloads:errors.taskFailed")}
        </p>
      ) : null}
      {task.status === "interrupted" ? (
        <p className="vx-task-row__message">
          {t(task.retryable ? "downloads:interruptedDescription" : "downloads:interruptedNoRetry")}
        </p>
      ) : null}
    </article>
  );
}

export function TaskList({
  tasks,
  rates,
  busyTaskId,
  onAction,
  animateFirst = false,
  compact = false,
}: {
  tasks: DownloadTask[];
  rates: Record<string, number>;
  busyTaskId: string | null;
  onAction: (task: DownloadTask, action: DownloadTaskAction) => void;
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
  // The history list is a subgrid, so its rows must stay direct children.
  if (compact) return <div className="vx-task-list">{tasks.map((task, index) => row(task, index))}</div>;
  const exit = taskRowExit(tier);
  const slots = tasks.map((task, index) => (
    <TaskRowSlot key={task.id} exit={exit}>
      {(leaving) => row(task, index, leaving)}
    </TaskRowSlot>
  ));
  // Reduced motion and high contrast drop a finished card in the same render.
  return (
    <div className="vx-task-list">
      {tier === "none" ? slots : <AnimatePresence initial={false}>{slots}</AnimatePresence>}
    </div>
  );
}

/**
 * How a finished active card leaves the list. Full motion collapses the card
 * and the spacing below it together; Lite only fades; reduced motion and high
 * contrast remove it at once.
 */
export function taskRowExit(tier: MotionTier) {
  if (tier === "full") {
    return {
      height: 0,
      paddingBottom: 0,
      opacity: 0,
      transition: { duration: motionDuration(tier, "enter"), ease: MOTION.easeExit },
    };
  }
  if (tier === "fade") {
    return { opacity: 0, transition: { duration: motionDuration(tier, "content"), ease: MOTION.easeExit } };
  }
  return { opacity: 1, transition: { duration: 0 } };
}

function TaskRowSlot({ exit, children }: {
  exit: ReturnType<typeof taskRowExit>;
  children: (leaving: boolean) => ReactNode;
}) {
  const present = useIsPresent();
  // Clip only while the card collapses, so the resting card keeps its shadow.
  // The collapsing card is inert: its actions belong to a task that has finished.
  return (
    <motion.div className="vx-task-row-slot" data-exiting={present ? undefined : "true"} inert={!present} exit={exit}>
      {children(!present)}
    </motion.div>
  );
}
