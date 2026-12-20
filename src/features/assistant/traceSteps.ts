import type { TFunction } from "i18next";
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
    case "deferred":
      return "idle";
  }
}

// The model receives these exact English texts as tool results. The trace
// line is for the player, so known launcher refusals follow the interface
// language instead of showing the model-facing sentence.
const REFUSAL_SUMMARIES: Record<string, string> = {
  "Action blocked because permission is now Read-only.": "readOnlyBlocked",
  "Approval expired or was never issued for this call. Ask the user again.": "approvalExpired",
  "User denied this action.": "userDenied",
  "One request can call at most 40 tools.": "turnCallLimit",
  "This call did not run because this request reached its tool round limit.": "roundLimit",
  "This request ran out of time.": "turnExpired",
  "This automatic check is read-only. Explain the fix and let the user ask for it.": "wakeBlocked",
  "Tool not offered for this request.": "toolNotOffered",
  "This turn is too large to pause for approval. Ask the user to send the request again with fewer steps.": "turnTooLarge",
};

// Successful tools often summarize their result as raw JSON, which is not a
// human-readable trace line. Failures keep their plain-text reason unless it
// is a launcher-written refusal.
export function visibleSummary(trace: ToolTraceItem, t?: TFunction): string | undefined {
  if (trace.status === "deferred") return undefined;
  const refusal = REFUSAL_SUMMARIES[trace.summary.trim()];
  if (refusal) return t ? t(`shell:assistant.traceRefusal.${refusal}`) : undefined;
  const raw = trace.summary.trim();
  if (trace.status === "error" && raw === "instance.loaderSwitchShared") {
    return t?.("shell:errors.instance.loaderSwitchShared");
  }
  const ok = trace.status === "executed" || trace.status === "approved";
  return ok && /^[[{]/.test(raw) ? undefined : trace.summary;
}
