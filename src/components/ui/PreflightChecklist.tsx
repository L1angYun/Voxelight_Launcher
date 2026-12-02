import "./preflight-checklist.css";

export type PreflightStatus = "ok" | "warn" | "error";

export interface PreflightItem {
  id: string;
  label: string;
  detail: string;
  status: PreflightStatus;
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

/**
 * Compact preflight readiness strip rendering real instance configuration
 * checks with multi-status indicator pips.
 */
export function PreflightChecklist({
  title,
  items,
}: {
  title: string;
  items: readonly PreflightItem[];
}) {
  return (
    <div className="vx-preflight" role="region" aria-label={title}>
      <div className="vx-preflight__header">
        <h3 className="vx-preflight__title">{title}</h3>
      </div>
      <ul className="vx-preflight__list">
        {items.map((item) => (
          <li key={item.id} className="vx-preflight__item" data-status={item.status}>
            <span className="vx-preflight__pip" data-status={item.status} aria-hidden="true" />
            <div className="vx-preflight__copy">
              <span className="vx-preflight__label">{item.label}</span>
              <span className="vx-preflight__detail" title={item.detail}>{item.detail}</span>
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}
