import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./step-trajectory.css";

export type StepTrajectoryStatus = "idle" | "running" | "ok" | "warn" | "error";

export interface StepTrajectoryItem {
  id: string;
  label: string;
  title?: string;
  status: StepTrajectoryStatus;
  rawStatus?: string;
  statusLabel: string;
  summary?: string;
  /** More about this step, under its summary (a sub-agent's report). */
  detail?: ReactNode;
}

export type PartitionedTrajectoryEntry =
  | { kind: "step"; step: StepTrajectoryItem; index: number }
  | { kind: "collapsed"; id: string; count: number };

const HC_GLYPHS: Record<StepTrajectoryStatus, string> = {
  ok: "[ok]",
  running: "[..]",
  warn: "[!]",
  error: "[x]",
  idle: "[ ]",
};

function isPinnedStep(step: StepTrajectoryItem, index: number, total: number): boolean {
  if (index === 0 || index >= total - 2) return true;
  return step.status === "error" || step.status === "warn" || step.status === "running";
}

/** Keeps start, tail, and active/problematic steps visible while grouping routine middle steps. */
export function partitionTrajectorySteps(
  steps: readonly StepTrajectoryItem[],
  collapseThreshold = 5,
): PartitionedTrajectoryEntry[] {
  if (steps.length <= collapseThreshold) {
    return steps.map((step, index) => ({ kind: "step", step, index }));
  }

  const out: PartitionedTrajectoryEntry[] = [];
  let hiddenRun: StepTrajectoryItem[] = [];

  const flushHidden = (beforeIndex: number) => {
    if (hiddenRun.length === 0) return;
    if (hiddenRun.length === 1) {
      out.push({ kind: "step", step: hiddenRun[0], index: beforeIndex - 1 });
    } else {
      out.push({
        kind: "collapsed",
        id: `collapsed-${beforeIndex - hiddenRun.length}`,
        count: hiddenRun.length,
      });
    }
    hiddenRun = [];
  };

  for (let i = 0; i < steps.length; i++) {
    const step = steps[i];
    if (isPinnedStep(step, i, steps.length)) {
      flushHidden(i);
      out.push({ kind: "step", step, index: i });
    } else {
      hiddenRun.push(step);
    }
  }
  flushHidden(steps.length);
  return out;
}

export function trajectoryOutcome(
  steps: readonly Pick<StepTrajectoryItem, "status">[],
): "failed" | "complete" | "active" {
  if (steps.some((step) => step.status === "error")) return "failed";
  if (steps.length > 0 && steps.every((step) => step.status === "ok")) return "complete";
  return "active";
}

/** Context-free voxel lattice step trajectory with collapsible long runs and HC markers. */
export function StepTrajectory({
  steps,
  ariaLabel,
  expandLabel,
  collapseLabel,
  collapseThreshold = 5,
  className,
  itemClassName,
  nameClassName,
  statusClassName,
  summaryClassName,
}: {
  steps: readonly StepTrajectoryItem[];
  ariaLabel: string;
  expandLabel: (hiddenCount: number) => string;
  collapseLabel: string;
  collapseThreshold?: number;
  className?: string;
  itemClassName?: string;
  nameClassName?: string;
  statusClassName?: string;
  summaryClassName?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const [expandedFrom, setExpandedFrom] = useState<string>();
  const toggleFocus = useRef<HTMLButtonElement>(null);
  const restoreToggleFocus = useRef(false);
  useLayoutEffect(() => {
    if (!restoreToggleFocus.current) return;
    restoreToggleFocus.current = false;
    toggleFocus.current?.focus();
  }, [expanded]);
  if (steps.length === 0) return null;

  const collapsedEntries = partitionTrajectorySteps(steps, collapseThreshold);
  const firstCollapse = collapsedEntries.find((entry) => entry.kind === "collapsed");
  const returnToggleId = collapsedEntries.some((entry) => entry.kind === "collapsed" && entry.id === expandedFrom)
    ? expandedFrom : firstCollapse?.id;
  const entries: PartitionedTrajectoryEntry[] = expanded
    ? steps.map((step, index) => ({ kind: "step", step, index }))
    : collapsedEntries;
  const canCollapse = expanded && Boolean(firstCollapse);
  const outcome = trajectoryOutcome(steps);

  return (
    <ol
      className={cn("vx-step-trajectory", className)}
      aria-label={ariaLabel}
      data-outcome={outcome}
    >
      {entries.map((entry) => {
        if (entry.kind === "collapsed") {
          return (
            <li className="vx-step-trajectory__collapsed" key={entry.id}>
              <span className="vx-step-trajectory__rail vx-step-trajectory__rail--collapsed" aria-hidden="true">
                <span className="vx-step-trajectory__connector vx-step-trajectory__connector--full" />
              </span>
              <button
                ref={entry.id === returnToggleId ? toggleFocus : undefined}
                type="button"
                className="vx-step-trajectory__toggle"
                aria-expanded={false}
                onClick={(event) => {
                  restoreToggleFocus.current = document.activeElement === event.currentTarget;
                  setExpandedFrom(entry.id);
                  setExpanded(true);
                }}
              >
                {expandLabel(entry.count)}
              </button>
            </li>
          );
        }

        const { step } = entry;
        return (
          <li
            key={step.id}
            className={cn("vx-step-trajectory__item", itemClassName)}
            data-step-status={step.status}
            data-status={step.rawStatus ?? step.status}
          >
            <span className="vx-step-trajectory__rail" aria-hidden="true">
              <span className="vx-step-trajectory__node" />
              <span className="vx-step-trajectory__connector" />
            </span>
            <div className="vx-step-trajectory__content">
              <div className="vx-step-trajectory__head">
                <span
                  className={cn("vx-step-trajectory__name", nameClassName)}
                  title={step.title ?? step.label}
                >
                  {step.label}
                </span>
                <span
                  className={cn("vx-step-trajectory__status", statusClassName)}
                  data-step-status={step.status}
                  data-status={step.rawStatus ?? step.status}
                >
                  <span className="vx-step-trajectory__hc-glyph" aria-hidden="true">
                    {HC_GLYPHS[step.status]}
                  </span>
                  <span>{step.statusLabel}</span>
                </span>
              </div>
              {step.summary ? (
                <span className={cn("vx-step-trajectory__summary", summaryClassName)}>
                  {step.summary}
                </span>
              ) : null}
              {step.detail}
            </div>
          </li>
        );
      })}
      {canCollapse ? (
        <li className="vx-step-trajectory__collapsed">
          <span className="vx-step-trajectory__rail vx-step-trajectory__rail--collapsed" aria-hidden="true" />
          <button
            ref={toggleFocus}
            type="button"
            className="vx-step-trajectory__toggle"
            aria-expanded={true}
            onClick={(event) => {
              restoreToggleFocus.current = document.activeElement === event.currentTarget;
              setExpanded(false);
            }}
          >
            {collapseLabel}
          </button>
        </li>
      ) : null}
    </ol>
  );
}
