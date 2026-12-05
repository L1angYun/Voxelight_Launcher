import { Box, ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { InstanceIcon } from "../../components/InstanceIcon";
import { Button } from "../../components/ui/Button";
import { ICON } from "../../design/icons";
import type { Instance } from "../../lib/launcher";
import { loaderText } from "../../features/library/utils";

export function InstanceAnchor({ instance, visible, onOpen }: { instance?: Instance; visible: boolean; onOpen: () => void }) {
  const { t } = useTranslation();
  const label = t("shell:topbar.currentInstance");
  return (
    <Button className="vx-bar-control vx-topbar__instance" variant="ghost" data-hidden={visible ? undefined : ""}
      inert={visible ? undefined : true} aria-hidden={visible ? undefined : true}
      aria-label={label} title={instance ? `${label}: ${instance.name}` : label} onClick={onOpen}>
      <span className="vx-topbar__instance-icon" aria-hidden="true">
        {instance ? <InstanceIcon instance={instance} /> : <Box size={ICON.xl} />}
      </span>
      <span className="vx-topbar__instance-copy" aria-hidden="true">
        <span className="vx-topbar__instance-name">{instance?.name ?? label}</span>
        {instance ? <span className="vx-topbar__instance-meta"><span>{instance.versionId}</span><span>{loaderText(instance, t)}</span></span> : null}
      </span>
      <ChevronDown className="vx-topbar__instance-chevron" size={ICON.md} aria-hidden="true" />
    </Button>
  );
}
