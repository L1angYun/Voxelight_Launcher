import { Box, FileText, Globe2, Settings2, SlidersHorizontal } from "lucide-react";
import { useTranslation } from "react-i18next";
import { instanceTabRegistry } from "../../app/registry";
import { ICON } from "../../design/icons";
import { cn } from "../../lib/utils";
import { Segmented } from "../../components/ui/Segmented";
import type { InstanceTab } from "./types";
import "./instance-tab-strip.css";

const TAB_ICONS = {
  overview: Box,
  content: SlidersHorizontal,
  worlds: Globe2,
  logs: FileText,
  settings: Settings2,
} as const;

export interface InstanceTabStripProps {
  value: InstanceTab;
  onChange: (tab: InstanceTab) => void;
  idPrefix?: string;
  panelId?: string;
  className?: string;
}

/**
 * The workspace's one horizontal tab row: five 16 px icons over their labels in
 * the shared Segmented control. The wrapper is the 44 px sticky band; the
 * control inside keeps its normal 38 px height so it stays the same control as
 * every other tab group.
 */
export function InstanceTabStrip({
  value,
  onChange,
  idPrefix = "instance-tab",
  panelId = "instance-detail-panel",
  className,
}: InstanceTabStripProps) {
  const { t } = useTranslation();
  const tabs = instanceTabRegistry.enabled({});
  return (
    <div className={cn("vx-instance-tabstrip vx-detail-context", className)}>
      <Segmented
        className="vx-instance-tabstrip__control vx-detail-selection"
        semantic="tabs"
        label={t("library:detailTabs")}
        value={value}
        onChange={onChange}
        idPrefix={idPrefix}
        panelId={panelId}
        fill
        options={tabs.map((item) => {
          const id = item.id as InstanceTab;
          const Icon = TAB_ICONS[id];
          return {
            value: id,
            icon: <Icon size={ICON.md} aria-hidden="true" />,
            label: t(`library:${item.labelKey}`),
            ariaLabel: id === "settings" ? t("settings:instanceSettings") : undefined,
          };
        })}
      />
    </div>
  );
}
