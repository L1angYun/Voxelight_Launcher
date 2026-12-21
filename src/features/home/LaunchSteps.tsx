import { Boxes, CircleX, Coffee, FileSearch, FolderDown, Play, UserRoundCheck } from "lucide-react";
import type { CSSProperties } from "react";
import { launchRoute } from "../../lib/launchProgress";
import { useTranslation } from "react-i18next";

const icons = {
  metadata: FileSearch,
  files: FolderDown,
  java: Coffee,
  environment: Boxes,
  account: UserRoundCheck,
  starting: Play,
};

type Step = keyof typeof icons;

export function LaunchSteps({ current, failed, checkAccount }: {
  current: Step;
  failed: boolean;
  checkAccount: boolean;
}) {
  const { t } = useTranslation();
  const steps = launchRoute(checkAccount || current === "account");
  const index = steps.indexOf(current);
  const labels = steps.map(step => t(`home:launchSteps.${step}`));
  return (
    <div className="vx-launch-steps">
      <ol aria-label={t("home:progress")} style={{ "--step-position": index / (steps.length - 1) } as CSSProperties}>
        {steps.map((step, i) => {
          const active = step === current;
          const state = active ? (failed ? "failed" : "active") : i < index ? "past" : "pending";
          const Icon = state === "failed" ? CircleX : icons[step];
          return (
            <li key={step} data-launch-step={step} data-state={state}
              aria-current={active ? "step" : undefined} title={labels[i]}>
              {i > 0 && <span className="vx-launch-steps__link" aria-hidden="true" />}
              <span className="vx-launch-steps__node" aria-hidden="true"><Icon /></span>
              <span className="sr-only">{labels[i]}</span>
            </li>
          );
        })}
      </ol>
      <span aria-hidden="true" className="vx-launch-steps__label" data-state={failed ? "failed" : "active"}>
        {labels.map((label, i) => (
          <span key={steps[i]} data-hidden={i !== index || undefined}>{i + 1}/{steps.length} {label}</span>
        ))}
      </span>
    </div>
  );
}
