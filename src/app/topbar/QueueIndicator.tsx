import { Download } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/Button";
import { StatusMark } from "../../components/ui/StatusMark";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import type { DownloadTask } from "../../features/downloads/useDownloadTasks";

export function QueueIndicator({ activeCount, attentionCount, progress, recentlyCompleted, selected, onOpen, flightOrigins }: {
  activeCount: number;
  attentionCount: number;
  progress?: Pick<DownloadTask, "bytesCompleted" | "bytesTotal" | "completed" | "total" | "status">;
  recentlyCompleted: boolean;
  selected: boolean;
  onOpen: () => void;
  flightOrigins?: readonly string[];
}) {
  const { t } = useTranslation();
  const bytes = Boolean(progress && progress.bytesTotal > 0);
  const completed = (bytes ? progress?.bytesCompleted : progress?.completed) ?? 0;
  const total = (bytes ? progress?.bytesTotal : progress?.total) ?? 0;
  const status = attentionCount ? "attention" : activeCount ? "active" : recentlyCompleted ? "done" : "idle";
  const label = status === "attention" ? t("shell:topbar.downloadsAttention", { count: attentionCount })
    : status === "active" ? t("shell:topbar.downloadsActive", { count: activeCount })
    : status === "done" ? t("shell:topbar.downloadsDone") : t("common:navigation.downloads");

  return (
    <Button className="vx-bar-control vx-topbar__queue" variant="ghost" data-layer="downloads" data-tour-anchor="downloads"
      data-queue-state={status} data-has-work={activeCount > 0 ? "" : undefined} icon={<Download />}
      aria-current={selected ? "page" : undefined} aria-keyshortcuts="Control+6 Control+J" aria-label={label} title={label}
      onClick={onOpen}>
      {status === "attention" || status === "done" ? (
        <StatusMark className="vx-topbar__marker" state={status === "attention" ? "error" : "ok"} size="sm" />
      ) : status === "active" ? (
        <span className="vx-topbar__count vx-topbar__marker" aria-hidden="true">{activeCount > 99 ? "99+" : activeCount}</span>
      ) : null}
      {activeCount > 0 ? (
        <span className="vx-topbar__progress" aria-hidden="true">
          <LatticeProgress variant="compact" completed={completed} total={total} unit={bytes ? "bytes" : "items"}
            label={label} status={progress?.status === "paused" ? "paused" : "active"} />
        </span>
      ) : null}
      {flightOrigins?.map((id) => <span key={id} className="vx-topbar__flight-origin"
        data-task-id={id} aria-hidden="true" />)}
    </Button>
  );
}
