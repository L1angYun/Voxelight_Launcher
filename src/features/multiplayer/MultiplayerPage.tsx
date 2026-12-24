import { useState } from "react";
import { useTranslation } from "react-i18next";
import { LeaveGuardScope, useLeaveGuardScope } from "../../app/leaveGuard";
import { useMultiplayer } from "./useMultiplayer";
import { ServerList } from "./ServerList";
import { ManagedServerPanel } from "./ManagedServerPanel";
import { NetworkCheckPanel } from "./NetworkCheckPanel";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { Segmented } from "../../components/ui/Segmented";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import "./multiplayer.css";

const TABS = ["servers", "managed", "network"] as const;
type MultiplayerTab = typeof TABS[number];

export function MultiplayerPage() {
  const { t, i18n } = useTranslation();
  const model = useMultiplayer();
  const { tab, setTab, error, notice } = model;
  const viewGuard = useLeaveGuardScope();
  const [importing, setImporting] = useState(false);
  const errorKey = error ? [`multiplayer:errors.${error.code}`, `shell:errors.${error.code}`].find((key) => i18n.exists(key)) : undefined;
  const fields = error?.params.fields;
  const params = error?.code === "server.settingsConflict" && Array.isArray(fields)
    ? { fields: new Intl.ListFormat(i18n.language).format(fields.map((field) =>
        t(`multiplayer:fields.${field === "maxMemoryMb" ? "maxMemory" : field}`))) }
    : error?.params;
  const errorText = error
    ? errorKey ? t(errorKey, params) : t("common:errors.internalUnexpected")
    : "";

  async function changeTab(next: MultiplayerTab) {
    if (next !== tab && !await viewGuard.requestLeave()) return;
    setImporting(false);
    setTab(next);
  }

  function changeImporting(open: boolean) {
    setImporting(open);
  }

  function importFromServers() {
    // The Servers toolbar button disappears with its tab. The Managed tab is
    // the stable control the dialog should return focus to after closing.
    setTab("managed");
    document.getElementById("multiplayer-tab-managed")?.focus();
    setImporting(true);
  }

  return (
    <PageShell className="vx-multiplayer-page">
      <PageHeader title={t("multiplayer:title")} description={t("multiplayer:subtitle")}
        actions={<Segmented className="vx-multiplayer-tabs" semantic="tabs" label={t("multiplayer:views")} value={tab} onChange={(next) => void changeTab(next)}
          idPrefix="multiplayer-tab" panelId={(id) => `multiplayer-panel-${id}`}
          options={TABS.map((value) => ({ value, label: t(`multiplayer:tab.${value}`) }))} />} />
      <Collapse open={Boolean(errorText || notice)}>
        <div className="vx-multiplayer-feedback">
          {errorText ? <Notice tone="danger">{errorText}</Notice> : null}
          {notice ? <Notice tone="success" live="status">{t(`multiplayer:notice.${notice}`)}</Notice> : null}
        </div>
      </Collapse>
      <SectionPanel selectionKey={tab} order={TABS.indexOf(tab)} role="tabpanel" id={`multiplayer-panel-${tab}`} aria-labelledby={`multiplayer-tab-${tab}`}>
        <LeaveGuardScope scope={viewGuard}>
          {tab === "servers"
            ? <ServerList model={model} onImport={importFromServers} />
            : tab === "managed"
              ? <ManagedServerPanel model={model} importOpen={importing} onImportOpenChange={changeImporting} />
              : <NetworkCheckPanel model={model} />}
        </LeaveGuardScope>
      </SectionPanel>
    </PageShell>
  );
}
