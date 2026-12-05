import { useTranslation } from "react-i18next";
import { Eye, ScrollText, Square } from "lucide-react";
import { Button } from "../../components/ui/Button";
import { StatusMark } from "../../components/ui/StatusMark";
import { ICON } from "../../design/icons";
import type { LibraryStrip } from "./useLibraryInstances";
import { formatElapsed } from "./useLibraryInstances";

/**
 * The page's one running readout: the same size whether the instance is
 * preparing or running, so a state change never moves the workspace. The
 * elapsed clock is visual only; the announcement names the state once.
 */
export function RunningStrip({
  strip,
  now,
  onCancel,
  onStop,
  onLogs,
  onShow,
}: {
  strip: LibraryStrip | null;
  now: number;
  onCancel: () => void;
  onStop: () => void;
  onLogs: () => void;
  onShow: () => void;
}) {
  const { t } = useTranslation();
  const open = strip !== null;
  const elapsed = strip?.kind === "running" ? formatElapsed(strip.startedAt, now) : "";
  return (
    <div
      className="vx-library-strip-slot"
      data-open={open || undefined}
      aria-hidden={!open || undefined}
      inert={!open || undefined}
    >
      <div className="vx-library-strip-slot__inner">
        {strip ? (
          <div className="vx-running-strip">
            <div className="vx-running-strip__state">
              <StatusMark state={strip.kind === "preparing" ? "starting" : "running"} />
              <span className="vx-running-strip__label">
                {strip.kind === "preparing"
                  ? t("library:startingStrip", { name: strip.name })
                  : t("library:runningStrip", { name: strip.name })}
              </span>
              {elapsed ? <span className="vx-running-strip__elapsed">{elapsed}</span> : null}
            </div>
            <div className="vx-running-strip__actions">
              {strip.kind === "preparing" ? (
                <Button variant="secondary" size="sm" onClick={onCancel}>
                  {t("common:actions.cancel")}
                </Button>
              ) : (
                <Button
                  variant="secondary"
                  size="sm"
                  tone="danger"
                  icon={<Square size={ICON.sm} />}
                  onClick={onStop}
                >
                  {t("library:stop")}
                </Button>
              )}
              <Button
                variant="ghost"
                size="sm"
                icon={<ScrollText size={ICON.sm} />}
                onClick={onLogs}
                disabled={strip.kind === "preparing"}
              >
                {t("library:logs")}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                icon={<Eye size={ICON.sm} />}
                onClick={onShow}
                disabled={!strip.instance}
              >
                {t("library:show")}
              </Button>
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}
