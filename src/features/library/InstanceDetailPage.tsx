import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { LayoutGroup } from "motion/react";
import { useTranslation } from "react-i18next";
import {
  ArrowLeft,
  Box,
  CircleStop,
  FileText,
  Globe2,
  Play,
  Settings2,
  SlidersHorizontal,
} from "lucide-react";
import { command, type Instance } from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { instanceTabRegistry } from "../../app/registry";
import { Button, IconButton } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { InstanceOverview } from "./InstanceOverview";
import { InstanceContent } from "./InstanceContent";
import { InstanceWorlds } from "./InstanceWorlds";
import { InstanceLogs } from "./InstanceLogs";
import { InstanceSettings } from "./InstanceSettings";
import type { InstanceTab } from "./types";
import { InstanceIdentity } from "./InstanceIdentity";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { Segmented } from "../../components/ui/Segmented";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Dialog } from "../../components/ui/Dialog";
import "./instance-detail.css";
import { cn } from "../../lib/utils";
import { loaderText } from "./utils";
import { errorText } from "./utils";
import { instanceIssueBlocksLaunch } from "../../lib/gameFolders";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { ICON } from "../../design/icons";

const tabIcons = {
  overview: Box,
  content: SlidersHorizontal,
  worlds: Globe2,
  logs: FileText,
  settings: Settings2,
};

function InstanceManageMenu({ label, title, removeLabel, onRemove, deleteLabel, onDelete }: {
  label: string; title: string; removeLabel: string; onRemove: () => void;
  deleteLabel?: string; onDelete?: () => void;
}) {
  return (
    <MenuButton label={label} title={title} size="md" className="vx-detail-manage"
      popupClassName="vx-detail-manage__popover" surfaceClassName="vx-detail-manage__menu">
      <MenuItem onSelect={onRemove}>{removeLabel}</MenuItem>
      {deleteLabel && onDelete ? <MenuItem tone="danger" onSelect={onDelete}>{deleteLabel}</MenuItem> : null}
    </MenuButton>
  );
}

export function InstanceDetailPage({
  instance,
  running = false,
  mode = "page",
  titleId,
  headerSwitcher,
  tabOrientation = "vertical",
  onBack,
  onChanged,
  onLaunch,
}: {
  instance: Instance;
  running?: boolean;
  mode?: "page" | "drawer";
  titleId?: string;
  headerSwitcher?: ReactNode;
  tabOrientation?: "vertical" | "horizontal";
  onBack: () => void;
  onChanged: () => Promise<void>;
  onLaunch: () => void;
}) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const { run, stop } = useLauncher();
  const [tab, setTab] = useState<InstanceTab>("overview");
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [dependants, setDependants] = useState<string[]>([]);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState("");
  const [recycleUnavailable, setRecycleUnavailable] = useState(false);
  // The drawer keeps this page mounted while ArrowUp/ArrowDown switch instances, so state
  // that belongs to one instance resets in the same render as the switch. The
  // open tab stays in the drawer: browsing the same tab across instances keeps
  // the content panel in place instead of remounting it.
  const [stateInstanceId, setStateInstanceId] = useState(instance.id);
  if (stateInstanceId !== instance.id) {
    setStateInstanceId(instance.id);
    if (mode !== "drawer") setTab("overview");
    setDeleteOpen(false);
    setDependants([]);
    setDeleteError("");
    setRecycleUnavailable(false);
  }
  const tabs = instanceTabRegistry.enabled({});
  const remove = async () => {
    if (!await confirm(t("library:removeConfirm", { name: instance.name }), { tone: "danger" }))
      return;
    void run("instance.remove", async () => {
      await command("remove_instance", { instanceId: instance.id });
      await onChanged();
      onBack();
    });
  };
  const removeFiles = () => {
    void run("instance.delete", async () => {
      setDeleteError("");
      setRecycleUnavailable(false);
      setDependants(await command<string[]>("list_instance_dependants", { instanceId: instance.id }));
      setDeleteOpen(true);
    });
  };
  const destroy = async (permanent: boolean) => {
    if (permanent && !await confirm(t("library:deletePermanentConfirm", { name: instance.name }), { tone: "danger" })) return;
    void run("instance.delete", async () => {
      setDeleteBusy(true);
      try {
        await command("delete_instance", { instanceId: instance.id, confirmed: true, permanent });
        setDeleteOpen(false);
        await onChanged();
        onBack();
      } catch (cause) {
        const fault = normalizeError(cause);
        setDeleteError(errorText(fault.code, t, fault.params));
        if (fault.code === "instance.recycleUnavailable") setRecycleUnavailable(true);
      } finally {
        setDeleteBusy(false);
      }
    });
  };
  const blockedText = instance.issue ? t(`library:instanceIssue.${instance.issue}`) : "";
  const blocksLaunch = instanceIssueBlocksLaunch(instance.issue);
  const headerActions = <>
    {headerSwitcher}
    {running ? (
      <Button variant="secondary" tone="danger" icon={<CircleStop />} onClick={() => void stop(instance.id)}>
        {t("home:stop")}
      </Button>
    ) : (
      <Button variant="primary" icon={<Play />} disabled={blocksLaunch}
        title={blocksLaunch ? blockedText : undefined} onClick={onLaunch}>
        {t("common:actions.launch")}
      </Button>
    )}
    <InstanceManageMenu key={instance.id} label={t("library:manageInstance", { name: instance.name })}
      title={t("common:actions.manage")} removeLabel={t("library:remove")} onRemove={remove}
      deleteLabel={instance.kind === "version" ? t("library:deleteFiles") : undefined}
      onDelete={instance.kind === "version" ? removeFiles : undefined} />
  </>;
  const tabRail = (
    <aside className="vx-detail-context">
      <Segmented className="vx-detail-selection" semantic="tabs" orientation={tabOrientation} fill
        label={t("library:detailTabs")} value={tab} onChange={setTab}
        idPrefix="instance-tab" panelId="instance-detail-panel"
        options={tabs.map((item) => {
          const id = item.id as typeof tab;
          const Icon = tabIcons[id];
          return { value: id, icon: <Icon size={ICON.md} aria-hidden="true" />, label: t(`library:${item.labelKey}`) };
        })} />
    </aside>
  );
  return (
    <PageShell className={cn("vx-detail-page", mode === "drawer" && "vx-detail-page--drawer")} data-mode={mode}>
      <PageHeader className="vx-detail-header">
        <IconButton
          label={t("common:actions.back")}
          icon={<ArrowLeft />}
          onClick={onBack}
        />
        <div className="vx-detail-header__identity">
          <InstanceIdentity placement="detail" instance={instance} sharedLayout={mode === "page"} />
          <div>
            <h1 id={titleId} tabIndex={-1} title={instance.name}>{instance.name}</h1>
            <p className="vx-detail-header__meta">
              <span>{instance.versionId}</span>{" "}
              <span className="vx-detail-header__meta-secondary">{loaderText(instance, t)}</span>
            </p>
          </div>
        </div>
        {mode === "drawer" ? <div className="vx-detail-header__actions">{headerActions}</div> : headerActions}
      </PageHeader>
      {instance.issue ? <p className="vx-inline-notice" role="alert">{blockedText}</p> : null}
      <div className="vx-detail-layout vx-workspace" data-tab-orientation={tabOrientation}>
        {/* In the drawer, ArrowUp/ArrowDown swap the identity and the tab content
            while the tab rail stays. Motion re-measures every node of a layout group
            when one leaves it, so the rail keeps its own group: otherwise its
            selection mark would trail behind whenever the header changes height. */}
        {mode === "drawer" ? <LayoutGroup inherit={false}>{tabRail}</LayoutGroup> : tabRail}
        <SectionPanel selectionKey={tab}
          id="instance-detail-panel"
          role="tabpanel"
          aria-labelledby={`instance-tab-${tab}`}
          className="vx-detail-workspace"
        >
          {tab === "overview" ? (
            <InstanceOverview instance={instance} onChanged={onChanged} />
          ) : null}
          {tab === "content" ? (
            <InstanceContent
              key={instance.id}
              versionId={instance.versionId}
              instanceId={instance.id}
              loader={instance.loader}
            />
          ) : null}
          {tab === "worlds" ? (
            <InstanceWorlds
              key={instance.id}
              versionId={instance.versionId}
              instanceId={instance.id}
            />
          ) : null}
          {tab === "logs" ? (
            <InstanceLogs
              key={instance.id}
              versionId={instance.versionId}
              instanceId={instance.id}
            />
          ) : null}
          {tab === "settings" ? (
            <InstanceSettings key={instance.id} instance={instance} onChanged={onChanged} />
          ) : null}
        </SectionPanel>
      </div>
      <Dialog open={deleteOpen} onOpenChange={(open) => { if (!open) setDeleteOpen(false); }}
        title={t("library:deleteFiles")}
        description={t("library:deleteConfirm", { name: instance.name })}
        footer={<>
          <Button variant="ghost" onClick={() => setDeleteOpen(false)}>{t("common:actions.cancel")}</Button>
          {dependants.length === 0 ? (
            <>
              <Button variant="secondary" tone="danger" disabled={deleteBusy} data-delete-permanent
                data-delete-permanent-fallback={recycleUnavailable || undefined}
                {...(recycleUnavailable ? { "data-dialog-autofocus": true } : {})} onClick={() => destroy(true)}>
                {t("library:deletePermanently")}
              </Button>
              {recycleUnavailable ? null : (
                <Button variant="primary" disabled={deleteBusy} data-delete-recycle data-dialog-autofocus onClick={() => destroy(false)}>
                  {t("library:moveToRecycleBin")}
                </Button>
              )}
            </>
          ) : null}
        </>}>
        {dependants.length ? (
          <div role="alert">
            <p>{t("library:deleteDependants")}</p>
            <ul>{dependants.map((name) => <li key={name}>{name}</li>)}</ul>
          </div>
        ) : (
          <p>{t(recycleUnavailable ? "library:deleteRecycleUnavailable" : "library:deleteRecycleHint")}</p>
        )}
        {deleteError ? <p role="alert">{deleteError}</p> : null}
      </Dialog>
    </PageShell>
  );
}
