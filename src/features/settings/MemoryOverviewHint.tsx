import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { command, type MemoryOverview } from "../../lib/launcher";

/**
 * Settings › Java keeps the machine-memory summary as one 12/18 meta line. The
 * shared refresh action would wrap below the sentence at 1050 in Russian and
 * push the memory fields down; this section reads the values once on mount.
 */
export function MemoryOverviewHint({ instanceId }: { instanceId?: string }) {
  const { t, i18n } = useTranslation("settings");
  const [overview, setOverview] = useState<{ instanceId?: string; value: MemoryOverview }>();

  useEffect(() => {
    let active = true;
    void command<MemoryOverview>("get_memory_overview", instanceId ? { instanceId } : undefined)
      .then((value) => { if (active) setOverview({ instanceId, value }); })
      .catch(() => { if (active) setOverview(undefined); });
    return () => { active = false; };
  }, [instanceId]);

  const value = overview?.instanceId === instanceId ? overview?.value : undefined;
  const text = value && value.totalMb != null && value.availableMb != null
    ? t("memory.overview", {
      total: new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 }).format(value.totalMb / 1024),
      available: new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 }).format(value.availableMb / 1024),
      recommended: value.recommendedMb,
    })
    : "";
  // The slot is always rendered, so the summary arriving over IPC never moves
  // the fields below it.
  return (
    <div className="vx-action-row vx-settings-memory-line">
      <small aria-live="polite">{text}</small>
    </div>
  );
}
