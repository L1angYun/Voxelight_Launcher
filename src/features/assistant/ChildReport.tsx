import { ChevronRight } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { StepTrajectory, type StepTrajectoryStatus } from "../../components/ui/StepTrajectory";
import { ICON } from "../../design/icons";
import type { AssistantChildState, AssistantChildTrace } from "../../lib/assistantTypes";
import { mapTraceStatus, visibleSummary } from "./traceSteps";

const STATE_TONE: Record<AssistantChildState, StepTrajectoryStatus> = {
  queued: "running",
  running: "running",
  completed: "ok",
  partial: "warn",
  denied: "warn",
  cancelled: "idle",
  failed: "error",
};

/** A sub-agent's report under the step that started it. The model wrote
    every word of it, so it is shown as plain text and never sent back.
    Its findings and its own steps stay closed until asked for. */
export function ChildReport({ child, toolLabel }: { child: AssistantChildTrace; toolLabel: (name: string) => string }) {
  const { t } = useTranslation();
  const panelId = useId();
  const [open, setOpen] = useState(false);
  const hasDetails = child.facts.length > 0 || child.unknowns.length > 0 || child.calls.length > 0;

  return (
    <section className="vx-assistant-child" data-state={child.state} data-open={open ? "true" : "false"}
      aria-label={t("shell:assistant.child.label")}>
      <div className="vx-assistant-child__head">
        <span className="vx-assistant-child__tag">{t("shell:assistant.child.label")}</span>
        <span className="vx-assistant-child__state" data-tone={STATE_TONE[child.state]}>
          {t(`shell:assistant.child.states.${child.state}`)}
        </span>
      </div>
      <p className="vx-assistant-child__task">{child.task}</p>
      {child.summary ? <p className="vx-assistant-child__summary">{child.summary}</p> : null}
      {hasDetails ? (
        <button type="button" className="vx-assistant-child__toggle" aria-expanded={open} aria-controls={panelId}
          onClick={() => setOpen((current) => !current)}>
          <ChevronRight size={ICON.sm} aria-hidden="true" className="vx-assistant-child__chevron" />
          {t("shell:assistant.child.details")}
        </button>
      ) : null}
      {open ? (
        <div id={panelId} className="vx-assistant-child__details">
          {child.facts.length ? (
            <div className="vx-assistant-child__group">
              <p className="vx-assistant-child__heading">{t("shell:assistant.child.found")}</p>
              <ul className="vx-assistant-child__list">
                {child.facts.map((fact, index) => (
                  <li key={index} className="vx-assistant-child__fact">
                    <span>{fact.value}</span>
                    <span className="vx-assistant-child__source">{toolLabel(fact.source)}</span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          {child.unknowns.length ? (
            <div className="vx-assistant-child__group">
              <p className="vx-assistant-child__heading">{t("shell:assistant.child.notFound")}</p>
              <ul className="vx-assistant-child__list">
                {child.unknowns.map((unknown, index) => <li key={index}>{unknown}</li>)}
              </ul>
            </div>
          ) : null}
          {child.calls.length ? (
            <StepTrajectory
              steps={child.calls.map((call) => ({
                id: `${child.id}-${call.id}`,
                label: toolLabel(call.name),
                title: call.name,
                status: mapTraceStatus(call.status),
                rawStatus: call.status,
                statusLabel: t(`shell:assistant.traceStatus.${call.status}`),
                summary: visibleSummary(call, t),
              }))}
              ariaLabel={t("shell:assistant.child.calls")}
              expandLabel={(count) => t("shell:assistant.stepsExpand", { count })}
              collapseLabel={t("shell:assistant.stepsCollapse")}
              className="vx-assistant-traces vx-assistant-child__calls"
              itemClassName="vx-assistant-trace"
              nameClassName="vx-assistant-trace__name"
              statusClassName="vx-assistant-trace__status"
              summaryClassName="vx-assistant-trace__summary"
            />
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
