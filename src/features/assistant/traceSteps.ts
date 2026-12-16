import type { StepTrajectoryStatus } from "../../components/ui/StepTrajectory";
import type { ToolTraceItem } from "../../lib/assistantTypes";

export function mapTraceStatus(status: ToolTraceItem["status"]): StepTrajectoryStatus {
  switch (status) {
    case "executed":
    case "approved":
      return "ok";
    case "error":
      return "error";
    case "blocked":
    case "denied":
    case "expired":
      return "warn";
  }
}

// Successful tools often summarize their result as raw JSON, which is not a
// human-readable trace line. Failures keep their plain-text reason.
export function visibleSummary(trace: ToolTraceItem): string | undefined {
  const raw = trace.summary.trim();
  const ok = trace.status === "executed" || trace.status === "approved";
  return ok && /^[[{]/.test(raw) ? undefined : trace.summary;
}
