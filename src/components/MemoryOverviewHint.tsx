import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "./ui/Button";
import { command, type MemoryOverview } from "../lib/launcher";

export function MemoryOverviewHint({ instanceId }: { instanceId?: string }) {
  const { t, i18n } = useTranslation("settings");
  const [overview, setOverview] = useState<{ instanceId?: string; value?: MemoryOverview; failed: boolean }>();
  const [revision, refresh] = useState(0);

  useEffect(() => {
    let active = true;
    void command<MemoryOverview>("get_memory_overview", instanceId ? { instanceId } : undefined)
      .then((value) => { if (active) setOverview({ instanceId, value, failed: false }); })
      .catch(() => {
        // The last reading stays, and so does the button that asks again.
        if (active) setOverview((last) => ({ instanceId, value: last?.instanceId === instanceId ? last?.value : undefined, failed: true }));
      });
    return () => { active = false; };
  }, [instanceId, revision]);

  const shown = overview?.instanceId === instanceId ? overview : undefined;
  if (!shown) return null;
  const { value, failed } = shown;
  const known = value && value.totalMb != null && value.availableMb != null;
  const gb = new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 });
  return <div className="vx-action-row">
    <small aria-live="polite">{[
      !known ? "" : value.recommendedMb == null
        ? t("memory.overviewFallback", {
          total: gb.format(value.totalMb! / 1024), available: gb.format(value.availableMb! / 1024),
          fallback: value.fallbackMb,
        })
        : t("memory.overview", {
          total: gb.format(value.totalMb! / 1024), available: gb.format(value.availableMb! / 1024),
          recommended: value.recommendedMb,
        }),
      !known ? t("memory.unavailable") : failed ? t("memory.stale") : "",
    ].filter(Boolean).join(" ")}</small>
    <Button type="button" size="sm" variant="secondary" onClick={() => refresh((value) => value + 1)}>{t("memory.refresh")}</Button>
  </div>;
}
