import { Button } from "./Button";
import { StatusMark, type StatusMarkState } from "./StatusMark";
import "./preflight-checklist.css";

export type PreflightStatus = "ok" | "warn" | "error";

export interface PreflightItem {
  id: string;
  label: string;
  detail: string;
  status: PreflightStatus;
  /** Screen-reader wording for the status shape; the visible detail already says it. */
  statusLabel?: string;
  fixLabel?: string;
  onFix?: () => void;
}

export interface PreflightInput {
  hasIssue: boolean;
  accountName?: string | null;
  javaPath?: string | null;
  javaAutoDownload?: boolean;
  memoryMode?: "auto" | "manual" | null;
  maxMemoryMb?: number | null;
}

/** Evaluates launch readiness across files, account, Java, and memory without invented stages. */
export function evaluatePreflightStatuses(
  input: PreflightInput,
): Record<"files" | "account" | "java" | "memory", PreflightStatus> {
  return {
    files: input.hasIssue ? "error" : "ok",
    account: input.accountName ? "ok" : "warn",
    java: input.javaPath || input.javaAutoDownload !== false ? "ok" : "warn",
    memory: input.memoryMode === "auto" || !input.maxMemoryMb || input.maxMemoryMb >= 2048 ? "ok" : "warn",
  };
}

const STATUS_MARK: Record<PreflightStatus, StatusMarkState> = {
  ok: "ok",
  warn: "warn",
  error: "error",
};

/**
 * Launch readiness inside one well: a StatusMark shape, the check's name and
 * its real value, and a Fix action on a failing row. There are no per-cell
 * borders or cards; the column layout belongs to the caller's container.
 */
export function PreflightChecklist({
  title,
  items,
  className,
}: {
  title: string;
  items: readonly PreflightItem[];
  className?: string;
}) {
  return (
    <div className={className ? `vx-preflight ${className}` : "vx-preflight"} role="region" aria-label={title}>
      <div className="vx-preflight__header">
        <h2 className="vx-preflight__title">{title}</h2>
      </div>
      <ul className="vx-preflight__list">
        {items.map((item) => (
          <li key={item.id} className="vx-preflight__item" data-status={item.status}>
            <StatusMark
              state={STATUS_MARK[item.status]}
              size="sm"
              label={item.statusLabel ?? item.status}
            />
            <div className="vx-preflight__copy">
              <span className="vx-preflight__label">{item.label}</span>
              <span className="vx-preflight__detail" title={item.detail}>{item.detail}</span>
            </div>
            {item.status !== "ok" && item.onFix ? (
              <Button
                className="vx-preflight__fix"
                size="sm"
                variant="ghost"
                onClick={item.onFix}
              >
                {item.fixLabel}
              </Button>
            ) : null}
          </li>
        ))}
      </ul>
    </div>
  );
}
