import { useTranslation } from "react-i18next";
import { useLayoutEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useIsPresent } from "motion/react";
import { Button } from "../../components/ui/Button";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import type { Progress } from "../../lib/launcher";

/** Preparing progress and its cancel action. A running game is shown by its card and detail header. */
export function LibraryLaunchStatus({
  preparing,
  progress,
  onCancel,
}: {
  preparing: boolean;
  progress: Progress | null;
  onCancel: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const present = useIsPresent();
  const [host, setHost] = useState<Element | null>(null);
  useLayoutEffect(() => { setHost(document.querySelector(".vx-glass-provider")); }, []);
  if (!preparing) return null;
  const percent = progress && progress.total > 0 ? Math.round((progress.completed / progress.total) * 100) : null;
  const content = (
    <div className="vx-launch-status" role="status" inert={!present} data-exiting={!present}>
      <div className="vx-launch-status__summary">
        <strong>{t("home:preparing")}</strong>
        {progress ? <LatticeProgress completed={progress.completed} total={progress.total} status={present ? "active" : "paused"} label={t("home:progress")} /> : null}
        {percent !== null ? <span>{percent}%</span> : null}
      </div>
      <Button variant="secondary" onClick={onCancel}>{t("home:cancelPreparation")}</Button>
    </div>
  );
  return host ? createPortal(content, host) : content;
}
