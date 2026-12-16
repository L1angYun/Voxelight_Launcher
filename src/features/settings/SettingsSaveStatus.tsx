import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/Button";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { StatusMark, type StatusMarkState } from "../../components/ui/StatusMark";
import { ICON } from "../../design/icons";
import { cn } from "../../lib/utils";
import "./settings.css";

/** The four visual states of the rail save indicator (spec §3.9). */
export type SettingsSavePhase = "idle" | "saving" | "saved" | "error";

const STATE: Record<Exclude<SettingsSavePhase, "idle" | "saved">, StatusMarkState> = {
  saving: "busy",
  error: "error",
};

/**
 * One live region for the auto-save controller, pinned under the rail nav so it
 * stays in view while the panel scrolls. A failed save keeps its reason and a
 * Retry action here instead of pushing the section content down; an invalid
 * field uses the same region for its one-line summary.
 */
export function SettingsSaveStatus({
  phase,
  detail,
  onRetry,
  className,
}: {
  phase: SettingsSavePhase;
  detail?: string;
  onRetry?: () => void;
  className?: string;
}) {
  const { t } = useTranslation();
  const label = phase === "saving"
    ? t("settings:saving")
    : phase === "saved"
      ? t("settings:saved")
      : t("settings:notSaved");
  return (
    <div
      className={cn("vx-settings-save-status", className)}
      data-state={phase}
    >
      {/* A retry or a reason takes more room than "Saved": the status grows to it. */}
      <SizeGlide>
        <div
          className="vx-settings-save-status__live"
          role="status"
          aria-live="polite"
          aria-atomic="true"
        >
          {phase === "idle" ? null : (
            <div className="vx-settings-save-status__line">
              <span className="vx-settings-save-status__mark">
                {phase === "saved"
                  ? <Check key="saved" className="vx-settle vx-check-draw" size={ICON.sm} aria-hidden="true" />
                  : <StatusMark state={STATE[phase]} size="sm" />}
              </span>
              <span className="vx-settings-save-status__label">{label}</span>
              {phase === "error" && onRetry ? (
                <Button variant="secondary" size="sm" onClick={onRetry}>
                  {t("common:actions.retry")}
                </Button>
              ) : null}
            </div>
          )}
          {detail ? <p className="vx-settings-save-status__detail">{detail}</p> : null}
        </div>
        {phase === "idle" ? <p className="vx-settings-save-status__hint">{t("settings:autoSaveIdle")}</p> : null}
      </SizeGlide>
    </div>
  );
}
