import { useEffect, useRef, useState } from "react";
import { Box, ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../controller/LauncherProvider";
import { InstanceIcon } from "../../components/InstanceIcon";
import { InstanceSwitcher, useInstanceSwitcher } from "../../components/InstanceSwitcher";
import { Button } from "../../components/ui/Button";
import { ICON } from "../../design/icons";
import { gameFolderChoices, instancesInGameFolder, sameGameFolderPath } from "../../lib/gameFolders";
import type { Instance } from "../../lib/launcher";
import { GameVersion } from "../../lib/useInstanceGameVersion";
import { CreateInstanceDialog } from "../../features/library/CreateInstanceDialog";
import { loaderText } from "../../features/library/utils";
import { folderDisplayName } from "../../features/library/useLibraryInstances";

export function InstanceAnchor({ instance, visible, preparing, onViewDetails, onManageFolders, onDownloads }: {
  instance?: Instance;
  visible: boolean;
  preparing: boolean;
  onViewDetails: (id: string) => void;
  onManageFolders: (onCommit: () => void) => void;
  onDownloads: () => void;
}) {
  const { t } = useTranslation();
  const anchorRef = useRef<HTMLButtonElement>(null);
  const switcher = useInstanceSwitcher(anchorRef);
  const [used, setUsed] = useState(false);
  const label = t("shell:topbar.currentInstance");
  return <>
    <Button ref={anchorRef} className="vx-bar-control vx-topbar__instance" variant="ghost" data-hidden={visible ? undefined : ""}
      inert={visible ? undefined : true} aria-hidden={visible ? undefined : true} aria-disabled={preparing || undefined}
      aria-label={label} aria-description={instance?.name} aria-haspopup="dialog" aria-expanded={switcher.open} data-opens={switcher.opens}
      aria-controls={switcher.open ? switcher.id : undefined}
      title={preparing ? t("shell:instanceSwitcher.wait") : instance ? `${label}: ${instance.name}` : label}
      onClick={() => { if (visible && !preparing) { setUsed(true); switcher.toggle(); } }}>
      <span className="vx-topbar__instance-icon" aria-hidden="true">
        {instance ? <InstanceIcon instance={instance} /> : <Box size={ICON.xl} />}
      </span>
      <span className="vx-topbar__instance-copy" aria-hidden="true">
        <span className="vx-topbar__instance-name">{instance?.name ?? label}</span>
        {instance ? <span className="vx-topbar__instance-meta"><GameVersion instance={instance} /><span>{loaderText(instance, t)}</span></span> : null}
      </span>
      <ChevronDown className="vx-topbar__instance-chevron vx-disclosure-chevron" size={ICON.md} aria-hidden="true" />
    </Button>
    {used ? <ConnectedSwitcher switcher={switcher} instance={instance} available={visible && !preparing}
      onViewDetails={onViewDetails} onManageFolders={onManageFolders} onDownloads={onDownloads} /> : null}
  </>;
}

function ConnectedSwitcher({ switcher, instance, available, onViewDetails, onManageFolders, onDownloads }: {
  switcher: ReturnType<typeof useInstanceSwitcher>;
  instance?: Instance;
  available: boolean;
  onViewDetails: (id: string) => void;
  onManageFolders: (onCommit: () => void) => void;
  onDownloads: () => void;
}) {
  const { t } = useTranslation();
  const { config, data, preparing, busy, running, selectInstance } = useLauncher();
  const [manageRequested, setManageRequested] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  const [createUsed, setCreateUsed] = useState(false);
  const disabled = !available || preparing || busy === "game.prepare";
  const activeFolder = config.gameFolders.find(folder => sameGameFolderPath(folder.path, config.gameDirectory));
  const folderName = activeFolder ? folderDisplayName(activeFolder.path, activeFolder.label, t)
    : gameFolderChoices(config).find(folder => sameGameFolderPath(folder.path, config.gameDirectory))?.label || t("library:gameFolder");
  const runningIds = new Set((running ?? []).flatMap(game => game.instanceId ? [game.instanceId]
    : (data.instances ?? []).filter(item => item.versionId === game.versionId).map(item => item.id)));

  useEffect(() => {
    if (!manageRequested) return;
    const focusFolder = () => {
      const stage = document.querySelector('[data-page-stage="library"]:not([inert])');
      const target = stage?.querySelector<HTMLElement>(".vx-library-folder-select button, [data-library-folder-current]")
        ?? stage?.querySelector<HTMLElement>("h1");
      if (!target) return false;
      if (target.matches("h1")) target.tabIndex = -1;
      target.focus({ preventScroll: true });
      setManageRequested(false);
      return true;
    };
    if (focusFolder()) return;
    const observer = new MutationObserver(() => { if (focusFolder()) observer.disconnect(); });
    const main = document.querySelector("main");
    if (main) observer.observe(main, { childList: true, subtree: true });
    const timeout = window.setTimeout(() => setManageRequested(false), 600);
    return () => { observer.disconnect(); window.clearTimeout(timeout); };
  }, [manageRequested]);

  return <>
    <InstanceSwitcher layer={switcher} instances={instancesInGameFolder(data.instances ?? [], config.gameDirectory)}
      selectedId={instance?.id} folderName={folderName} folderPath={config.gameDirectory} runningIds={runningIds} disabled={disabled}
      onSelect={selectInstance} onViewDetails={onViewDetails} onManageFolders={() => onManageFolders(() => setManageRequested(true))}
      onCreate={() => { setCreateUsed(true); setCreateOpen(true); }} />
    {createUsed ? <CreateInstanceDialog open={createOpen} onOpenChange={setCreateOpen} onInstalled={() => {}} onDownloads={onDownloads} /> : null}
  </>;
}
