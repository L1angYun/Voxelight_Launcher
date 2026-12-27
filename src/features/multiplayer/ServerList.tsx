import { Fragment, useEffect, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  CircleDashed,
  Globe,
  Pencil,
  Play,
  Plus,
  Radar,
  RefreshCw,
  Server,
  Trash2,
  Upload,
  WifiOff,
  Network,
} from "lucide-react";
import { Button, IconButton } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/Feedback";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { Notice } from "../../components/ui/Notice";
import { PageToolbar } from "../../components/ui/PageToolbar";
import { Rail, RailList, RailListItem, Workspace } from "../../components/ui/Workspace";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { Select } from "../../components/ui/Select";
import { StatusMark, latencyBandToStatus } from "../../components/ui/StatusMark";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { LatencyRadar, type LatencyRadarEntry } from "../../components/ui/LatencyRadar";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { ICON } from "../../design/icons";
import { baseGameVersion } from "../../lib/instanceVersion";
import { classifyLatency, type LatencyBand } from "./latency";
import type { ServerEntry, useMultiplayer } from "./useMultiplayer";

function readableAddress(address: string) {
  return address.split(/([.@:])/).map((part, index) => <Fragment key={index}>{part}{/^[.@:]$/.test(part) ? <wbr /> : null}</Fragment>);
}

function addressLabel(server: ServerEntry, hidden: string) {
  return server.hideAddress ? hidden : server.address;
}

interface ServerFormState {
  /** The bookmark as it was when editing began; null adds a new one. */
  bookmark: ServerEntry | null;
  name: string;
  address: string;
}

/** The edited bookmark in a list that may have been read again since. Rows move
 * when the game rewrites its list, so an index alone can name another server:
 * only the same snapshot, or the one row still carrying the same details, is
 * the bookmark the form was opened on. */
function editedRow(rows: ServerEntry[], bookmark: ServerEntry) {
  const unchanged = rows.find((row) => row.index === bookmark.index && row.snapshot === bookmark.snapshot);
  if (unchanged) return unchanged;
  const same = rows.filter((row) => row.name === bookmark.name && row.address === bookmark.address);
  return same.length === 1 ? same[0] : undefined;
}

export function ServerList({ model, onImport }: {
  model: ReturnType<typeof useMultiplayer>;
  onImport: () => void;
}) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const {
    servers,
    serverEnvironment,
    serverLoading,
    serverReady,
    status,
    lan,
    lanSearched,
    busy,
    environments,
    environmentId,
    selectEnvironment,
    refreshServers,
    saveServer,
    editServer,
    removeServer,
    pingServer,
    discoverLan,
    join,
    joinBookmark,
  } = model;
  const [form, setForm] = useState<ServerFormState | null>(null);
  const [formNonce, setFormNonce] = useState(0);
  const [selection, setSelection] = useState<{ environment: typeof serverEnvironment; index: number } | null>(null);
  const [scanKey, setScanKey] = useState(0);
  const nameInput = useRef<HTMLInputElement>(null);
  const addTrigger = useRef<HTMLButtonElement>(null);
  const formReturn = useRef<HTMLElement | null>(null);
  const selected = selection?.environment === serverEnvironment
    ? servers.find((server) => server.index === selection.index)
    : undefined;
  const current = selected ?? servers[0];
  const currentStatus = current ? status[current.address] : undefined;
  const band = classifyLatency(currentStatus?.online, currentStatus?.latencyMs);
  const currentLatency = currentStatus?.online && currentStatus.latencyMs !== undefined
    ? t("multiplayer:latency", { value: currentStatus.latencyMs })
    : "";
  const radarEntries: LatencyRadarEntry[] = servers.map((server) => {
    const ping = status[server.address];
    return {
      id: String(server.index),
      name: server.name,
      online: ping?.online,
      latencyMs: ping?.latencyMs,
    };
  });
  const bandLabel = (value: LatencyBand) => value === "offline"
    ? t("multiplayer:status.offline")
    : value === "unknown"
      ? t("multiplayer:status.unknown")
      : t("multiplayer:status.online");

  // A new environment has its own list and selection; a form from the old one
  // would save against a bookmark that no longer exists.
  useEffect(() => {
    setForm(null);
  }, [serverEnvironment]);

  useEffect(() => {
    if (formNonce > 0) nameInput.current?.focus();
  }, [formNonce]);

  function openForm(next: ServerFormState, opener: HTMLElement | null) {
    formReturn.current = opener ?? addTrigger.current;
    setForm(next);
    setFormNonce((nonce) => nonce + 1);
  }

  function closeForm() {
    setForm(null);
    const opener = formReturn.current;
    formReturn.current = null;
    if (opener?.isConnected) opener.focus();
    else addTrigger.current?.focus();
  }

  function startAdd(opener: HTMLElement | null) {
    if (form) {
      closeForm();
      return;
    }
    openForm({ bookmark: null, name: "", address: "" }, opener);
  }

  function startEdit(bookmark: ServerEntry) {
    const active = document.activeElement;
    openForm(
      { bookmark, name: bookmark.name, address: bookmark.address },
      active instanceof HTMLElement && active !== document.body ? active : addTrigger.current,
    );
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!form || !serverReady || busy || !form.name.trim() || !form.address.trim()) return;
    // A bookmark that is gone keeps its own snapshot: the save is refused with
    // the reason, and the draft stays.
    const result = form.bookmark
      ? await editServer(editedRow(servers, form.bookmark) ?? form.bookmark, form.name.trim(), form.address.trim())
      : await saveServer(form.name.trim(), form.address.trim());
    if (result !== undefined) closeForm();
  }

  async function remove(bookmark: ServerEntry) {
    const removed = await confirm(t("multiplayer:confirmRemove"), {
      title: t("multiplayer:confirmRemoveTitle", { name: bookmark.name }),
      confirmLabel: t("multiplayer:confirmRemoveAction"),
      tone: "danger",
    });
    if (removed && await removeServer(bookmark) !== undefined) {
      // The More trigger lives inside the removed article; focus a control that
      // survives the update rather than leaving focus on <body>.
      if (current?.index === bookmark.index) addTrigger.current?.focus();
    }
  }

  function scanServers() {
    setScanKey((currentKey) => currentKey + 1);
    void refreshServers();
  }

  function check(bookmark: ServerEntry) {
    setScanKey((currentKey) => currentKey + 1);
    void pingServer(bookmark);
  }

  function select(bookmark: ServerEntry) {
    setSelection({ environment: serverEnvironment, index: bookmark.index });
  }

  const formBusy = Boolean(form && (busy === "save-server" || busy.startsWith("edit-")));
  const formTitle = !form?.bookmark ? t("multiplayer:addTitle") : t("multiplayer:editTitle");

  return (
    <div className="vx-server-list-page">
      <PageToolbar
        className="vx-multiplayer-toolbar vx-servers-toolbar"
        filters={
          <div className="vx-multiplayer-environment">
            <span className="vx-multiplayer-environment__label">{t("multiplayer:environment")}</span>
            <Select
              compact
              aria-label={t("multiplayer:environment")}
              value={environmentId}
              onChange={(id) => selectEnvironment(id)}
              options={[
                { value: "", label: t("multiplayer:chooseEnvironment") },
                ...environments.map((instance) => ({
                  value: instance.id,
                  label: instance.name,
                  metadata: baseGameVersion(instance),
                  metadataTitle: instance.versionId,
                })),
              ]}
            />
          </div>
        }
        secondary={
          <>
            <IconButton size="sm" label={t("multiplayer:refresh")} icon={<RefreshCw />} disabled={!environmentId || Boolean(busy)} onClick={scanServers} />
            <Button
              ref={addTrigger}
              variant="secondary"
              icon={<Plus />}
              aria-expanded={Boolean(form)}
              disabled={!serverReady || Boolean(busy)}
              onClick={(event) => startAdd(event.currentTarget)}
            >
              {t("multiplayer:addServer")}
            </Button>
            <Button variant="secondary" icon={<Upload />} disabled={Boolean(busy)} onClick={() => { setForm(null); onImport(); }}>
              {t("multiplayer:importServer")}
            </Button>
          </>
        }
      />

      {!environmentId ? <Notice className="vx-server-list__notice" tone="info" live="off">{t("multiplayer:noEnvironment")}</Notice> : null}

      {environmentId ? (
        <>
          {servers.length ? (
            <LatencyRadar
              className="vx-server-radar"
              entries={radarEntries}
              selectedId={current ? String(current.index) : undefined}
              onSelect={(id) => {
                const target = servers.find((server) => String(server.index) === id);
                if (target) select(target);
              }}
              title={t("multiplayer:radarTitle")}
              idleHint={t("multiplayer:radarIdleHint")}
              scanKey={scanKey}
              metricText={(entry) => {
                if (entry.online === undefined) return t("multiplayer:nodeUnknown");
                if (!entry.online) return t("multiplayer:nodeOffline");
                if (entry.latencyMs !== undefined) return t("multiplayer:latency", { value: entry.latencyMs });
                return t("multiplayer:status.online");
              }}
            />
          ) : null}

          <Workspace className="vx-server-workspace">
            <Rail className="vx-server-inventory" label={t("multiplayer:tab.servers")}>
              <section className="vx-lan-section" aria-labelledby="multiplayer-lan-heading">
                <SectionHeading
                  id="multiplayer-lan-heading"
                  className="vx-lan-heading"
                  title={t("multiplayer:lanTitle")}
                  actions={
                    <IconButton
                      size="sm"
                      label={t("multiplayer:discoverLan")}
                      icon={<Radar />}
                      loading={busy === "lan"}
                      disabled={!environmentId || Boolean(busy)}
                      onClick={() => void discoverLan()}
                    />
                  }
                />
                {lan.length ? lan.map((world) => (
                  <div className="vx-lan-row" key={world.address}>
                    <span className="vx-lan-row__icon" aria-hidden="true"><Network size={ICON.md} /></span>
                    <div className="vx-lan-row__copy">
                      <div className="vx-lan-row__title">
                        <strong title={world.motd}>{world.motd}</strong>
                        <IconButton
                          size="sm"
                          label={t("multiplayer:joinWorldNamed", { name: world.motd })}
                          icon={<Play />}
                          disabled={!environmentId || Boolean(busy)}
                          onClick={() => void join(world.address)}
                        />
                      </div>
                      <span className="vx-lan-row__address vx-mono" title={world.address}>{world.address}</span>
                    </div>
                  </div>
                )) : <p className="vx-lan-section__hint">{t(lanSearched ? "multiplayer:lanEmpty" : "multiplayer:lanHint")}</p>}
              </section>

              <div className="vx-server-rail__saved">
                <SectionHeading className="vx-saved-heading" title={t("multiplayer:savedServers")} count={serverReady ? servers.length : undefined} />
                {servers.length ? (
                  <RailList label={t("multiplayer:savedServers")} className="vx-server-rail vx-arrive">
                    {servers.map((server) => {
                      const ping = status[server.address];
                      const itemBand = classifyLatency(ping?.online, ping?.latencyMs);
                      const latency = ping?.online && ping.latencyMs !== undefined
                        ? t("multiplayer:latency", { value: ping.latencyMs })
                        : null;
                      return (
                        <RailListItem
                          key={server.index}
                          selected={current?.index === server.index}
                          onSelect={() => select(server)}
                          icon={<StatusMark size="sm" state={latencyBandToStatus(itemBand)} label={bandLabel(itemBand)} />}
                          title={
                            <>
                              <span className="vx-server-rail__name" title={server.name}>{server.name}</span>
                              {latency ? <span className="vx-server-rail__latency">{latency}</span> : null}
                            </>
                          }
                          meta={
                            <span className="vx-server-rail__address vx-mono" title={server.hideAddress ? undefined : server.address}>
                              {addressLabel(server, t("multiplayer:hiddenAddress"))}
                            </span>
                          }
                        />
                      );
                    })}
                  </RailList>
                ) : null /* the main panel's empty state says how to add one; the count above says 0 */}
              </div>
            </Rail>

            <div className="vx-server-detail">
              {form ? (
                <form className="vx-panel vx-server-form" onSubmit={(event) => void save(event)} onKeyDown={(event) => {
                  if (event.key === "Escape") {
                    event.preventDefault();
                    event.stopPropagation();
                    closeForm();
                  }
                }}>
                  <h2>{formTitle}</h2>
                  <div className="vx-server-form__fields">
                    <label>
                      <span>{t("multiplayer:fields.serverName")}</span>
                      <input
                        ref={nameInput}
                        aria-label={t("multiplayer:fields.serverName")}
                        value={form.name}
                        readOnly={formBusy}
                        maxLength={256}
                        required
                        onChange={(event) => setForm({ ...form, name: event.target.value })}
                      />
                    </label>
                    <label>
                      <span>{t("multiplayer:fields.serverAddress")}</span>
                      <input
                        aria-label={t("multiplayer:fields.serverAddress")}
                        value={form.address}
                        readOnly={formBusy}
                        maxLength={300}
                        required
                        placeholder="example.org:25565"
                        onChange={(event) => setForm({ ...form, address: event.target.value })}
                      />
                    </label>
                  </div>
                  <div className="vx-action-row">
                    <Button type="submit" variant="primary" loading={formBusy} disabled={formBusy || !serverReady || Boolean(busy) || !form.name.trim() || !form.address.trim()}>
                      {t("multiplayer:saveServer")}
                    </Button>
                    <Button variant="ghost" onClick={closeForm}>{t("common:actions.cancel")}</Button>
                  </div>
                </form>
              ) : current ? (
                <article className="vx-panel vx-server-row" data-server-address={current.address} aria-label={current.name}>
                  <header className="vx-server-row__header">
                    <span className="vx-server-row__icon" aria-hidden="true">
                      {current.icon?.startsWith("data:image/")
                        ? <img src={current.icon} alt="" />
                        : <Server size={ICON.xl} />}
                    </span>
                    <div className="vx-server-row__copy">
                      <h2 title={current.name}>{current.name}</h2>
                      <p>{current.hideAddress ? t("multiplayer:hiddenAddress") : readableAddress(current.address)}</p>
                      <span className="vx-server-row__state">
                        <StatusMark size="md" state={latencyBandToStatus(band)} label={bandLabel(band)} hideLabel={false} />
                        {currentLatency ? <span key={currentLatency} className="vx-server-row__latency vx-mono vx-settle">{currentLatency}</span> : null}
                      </span>
                    </div>
                    <MenuButton label={t("multiplayer:more")} className="vx-server-row__more">
                      <MenuItem onSelect={() => startEdit(current)} disabled={Boolean(busy)}>
                        <Pencil size={ICON.sm} aria-hidden="true" />
                        {t("multiplayer:editServer")}
                      </MenuItem>
                      <MenuItem tone="danger" onSelect={() => void remove(current)} disabled={Boolean(busy)}>
                        <Trash2 size={ICON.sm} aria-hidden="true" />
                        {t("multiplayer:removeServer")}
                      </MenuItem>
                    </MenuButton>
                  </header>

                  <div className="vx-server-row__actions">
                    <Button variant="primary" icon={<Play />} disabled={Boolean(busy)} onClick={() => void joinBookmark(current)}>
                      {t("multiplayer:join")}
                    </Button>
                    {/* The status probe keeps its slot through every state, so
                        querying never moves the action beside Join. */}
                    <Button variant="secondary" icon={<Activity />} loading={busy === `ping-${current.address}`} disabled={Boolean(busy)} onClick={() => check(current)}>
                      {t("multiplayer:checkStatus")}
                    </Button>
                  </div>

                  {!currentStatus ? (
                    <div className="vx-well vx-server-unchecked">
                      <CircleDashed className="vx-server-unchecked__icon" size={ICON.lg} aria-hidden="true" />
                      <p>{t("multiplayer:checkHint")}</p>
                    </div>
                  ) : currentStatus.online ? (
                    <>
                      <div className="vx-well vx-server-row__motd">
                        {currentStatus.description
                          ? currentStatus.description.replace(/§./g, "")
                          : t("multiplayer:noMotd")}
                      </div>
                      {currentStatus.version ? (
                        <p className="vx-server-row__version">
                          <span>{t("library:version")}</span>
                          <span className="vx-mono">{currentStatus.version}</span>
                        </p>
                      ) : null}
                      {currentStatus.playersOnline != null && currentStatus.playersMax != null ? (
                        <ServerPlayers online={currentStatus.playersOnline} max={currentStatus.playersMax} />
                      ) : null}
                    </>
                  ) : (
                    <div className="vx-well vx-server-unchecked">
                      <WifiOff className="vx-server-unchecked__icon" size={ICON.lg} aria-hidden="true" />
                      <p>{t(currentStatus.errorCode === "server.invalidStatus"
                        ? "multiplayer:errors.server.invalidStatus"
                        : "multiplayer:offlineHint")}</p>
                    </div>
                  )}
                </article>
              ) : !serverReady && environmentId && !serverLoading ? (
                <article className="vx-panel vx-server-row vx-server-row--empty">
                  <EmptyState
                    variant="panel"
                    icon={<WifiOff size={ICON.xl} />}
                    title={t("multiplayer:listUnavailable")}
                    action={
                      <Button variant="primary" onClick={() => void refreshServers()}>{t("common:actions.retry")}</Button>
                    }
                  />
                </article>
              ) : !serverReady ? (
                <article className="vx-panel vx-server-row vx-server-row--empty">
                  <LatticePlaceholder active rows={2} />
                </article>
              ) : (
                <article className="vx-panel vx-server-row vx-server-row--empty">
                  <EmptyState
                    variant="panel"
                    icon={<Globe size={ICON.xl} />}
                    title={t("multiplayer:emptyServers.title")}
                    description={t("multiplayer:emptyServers.description")}
                    action={
                      <div className="vx-action-row">
                        <Button variant="primary" icon={<Plus />} onClick={(event) => startAdd(event.currentTarget)}>
                          {t("multiplayer:addServer")}
                        </Button>
                        <Button variant="secondary" icon={<Radar />} disabled={Boolean(busy)} onClick={() => void discoverLan()}>
                          {t("multiplayer:discoverLan")}
                        </Button>
                      </div>
                    }
                  />
                </article>
              )}
            </div>
          </Workspace>
        </>
      ) : null}
    </div>
  );
}

function ServerPlayers({ online, max }: { online: number; max: number }) {
  const { t } = useTranslation();
  const shown = Math.min(20, Math.max(0, online));
  const extra = Math.max(0, online - 20);
  const label = t("multiplayer:players", { online, max });
  return (
    <div className="vx-server-players">
      <div className="vx-server-players__head"><span>{label}</span></div>
      <div className="vx-server-players__body">
        <div className="vx-server-players__grid" role="img" aria-label={label}>
          {Array.from({ length: 20 }, (_, index) => (
            <span key={index} data-occupied={index < shown || undefined} aria-hidden="true" />
          ))}
        </div>
        {extra > 0 ? <span className="vx-server-players__extra">{t("multiplayer:playersMore", { count: extra })}</span> : null}
      </div>
    </div>
  );
}
