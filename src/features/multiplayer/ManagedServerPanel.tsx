import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, CircleStop, Copy, Play, RefreshCw, Server, SlidersHorizontal, Upload } from "lucide-react";
import { Button, IconButton } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { EmptyState } from "../../components/ui/Feedback";
import { Field } from "../../components/ui/Field";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { Rail, RailList, RailListItem, Workspace } from "../../components/ui/Workspace";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { Select } from "../../components/ui/Select";
import { StatusMark, type StatusMarkState } from "../../components/ui/StatusMark";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { useToast } from "../../components/ui/ToastProvider";
import { useLeaveGuard, useSharedSave } from "../../app/leaveGuard";
import { copyText } from "../../lib/clipboard";
import { loaderDisplayName } from "../../lib/formatters";
import { ICON } from "../../design/icons";
import { formatDate } from "../../i18n/format";
import { ImportServerDialog } from "./ImportServerDialog";
import { defaultServerSettings, type ManagedServer, type ServerSettings, type useMultiplayer } from "./useMultiplayer";

/** Settings are editable as one draft: a changed field means unsaved edits. */
function sameSettings(left: ServerSettings, right: ServerSettings) {
  const keys = Object.keys(defaultServerSettings) as (keyof ServerSettings)[];
  return keys.every((key) => left[key] === right[key]);
}

function managedMark(status: string): StatusMarkState {
  switch (status) {
    case "running": return "running";
    case "starting": return "starting";
    case "stopping": return "busy";
    case "error": return "error";
    case "stopped": return "stopped";
    default: return "unknown";
  }
}

export function ManagedServerPanel({
  model,
  importOpen,
  onImportOpenChange,
}: {
  model: ReturnType<typeof useMultiplayer>;
  importOpen: boolean;
  onImportOpenChange: (open: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const { notify } = useToast();
  const confirm = useConfirm();
  const {
    managedServers,
    managedReady,
    managedLoading,
    selectedManagedId,
    setSelectedManagedId,
    currentManaged: current,
    logs,
    busy,
    manifest,
    refreshManaged,
    createManaged,
    updateManaged,
    setEula,
    startManaged,
    stopManaged,
    sendManagedCommand,
  } = model;
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState(t("multiplayer:defaultServerName"));
  const [versionId, setVersionId] = useState(manifest?.latestRelease ?? "");
  const [settings, setSettings] = useState<ServerSettings>({ ...defaultServerSettings });
  // The saved settings the draft started from: a refresh replaces a clean draft
  // and leaves an edited one alone.
  const draftBase = useRef<{ serverId: string; settings: ServerSettings } | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [consoleInput, setConsoleInput] = useState("");
  const [player, setPlayer] = useState("");
  const [playerAction, setPlayerAction] = useState("whitelist add");
  const [autoScroll, setAutoScroll] = useState(true);
  const [copied, setCopied] = useState(false);
  const logEnd = useRef<HTMLDivElement>(null);
  const nameInput = useRef<HTMLInputElement>(null);
  const createTrigger = useRef<HTMLButtonElement>(null);
  const startTrigger = useRef<HTMLButtonElement>(null);
  const acceptedLine = useRef<HTMLDivElement>(null);
  const focusStartAfterAccept = useRef(false);
  const settingsBodyId = useId();
  const formId = useId();
  const startReasonId = useId();
  const survivingId = useId();
  // A previous session's console is gone, so only Force stop is available.
  const surviving = Boolean(current?.pid) && current?.status === "error";
  const alive = Boolean(current?.pid) && !surviving;
  // An imported server whose JAR is gone cannot start; there is nothing to install.
  const jarMissing = current?.source === "imported" && !current.installed;
  const eulaBlocked = Boolean(current && !current.eulaAccepted);
  const eulaBlocksStart = eulaBlocked && !alive;
  const versions = manifest?.versions.map((version) => version.id) ?? [];
  const dirty = current ? !sameSettings(settings, current.settings) : false;
  const controlsDisabled = (Boolean(busy) && busy !== "import-managed") || alive || surviving;

  useEffect(() => {
    if (!versionId && manifest) setVersionId(manifest.latestRelease || manifest.versions[0]?.id || "");
  }, [manifest, versionId]);
  useEffect(() => {
    if (!current) return;
    const base = draftBase.current;
    const saved = current.settings;
    if (base?.serverId === current.id && !sameSettings(settings, base.settings) && !sameSettings(settings, saved)) return;
    draftBase.current = { serverId: current.id, settings: saved };
    setSettings(saved);
  }, [current?.id, current?.settings]);
  useEffect(() => {
    setConsoleInput("");
    setPlayer("");
    setCopied(false);
  }, [current?.id]);
  useEffect(() => {
    if (autoScroll) logEnd.current?.scrollIntoView?.({ block: "nearest" });
  }, [logs, autoScroll]);
  useEffect(() => {
    // The form takes the workbench's place at the same top, so focusing it must not scroll the page.
    if (creating) nameInput.current?.focus({ preventScroll: true });
  }, [creating]);
  useEffect(() => {
    // Accepting swaps the checkbox row for the quiet meta line, which would
    // otherwise drop focus to <body>; wait for the command to settle, then
    // hand focus to the action the step unlocks.
    if (current?.eulaAccepted && !busy && focusStartAfterAccept.current) {
      const start = startTrigger.current;
      if (start && !start.disabled) start.focus();
      else acceptedLine.current?.querySelector<HTMLAnchorElement>("a")?.focus();
      focusStartAfterAccept.current = false;
    }
  }, [current?.eulaAccepted, busy]);

  async function canReplaceServer() {
    return !dirty || await confirm(t("common:leaveGuard.sectionDescription"), {
      title: t("common:leaveGuard.title"),
      confirmLabel: t("common:leaveGuard.discard"),
      cancelLabel: t("common:leaveGuard.stay"),
      tone: "danger",
    });
  }

  async function chooseServer(server: ManagedServer) {
    if (server.id !== selectedManagedId && await canReplaceServer()) setSelectedManagedId(server.id);
  }

  async function openCreate() {
    if (await canReplaceServer()) setCreating(true);
  }

  async function openImport() {
    if (await canReplaceServer()) onImportOpenChange(true);
  }

  function closeCreate() {
    setCreating(false);
    createTrigger.current?.focus();
  }

  async function create() {
    const result = await createManaged(name, versionId);
    if (result !== undefined) closeCreate();
  }

  const saves = useSharedSave<boolean>();
  const saveSettings = () => saves.run(async () => {
    const submitted = settings;
    const serverId = selectedManagedId;
    const base = draftBase.current;
    if (!base || base.serverId !== serverId) return false;
    const saved = await updateManaged(submitted, base.settings, (fresh) => {
      if (draftBase.current?.serverId !== serverId) return;
      draftBase.current = { serverId, settings: fresh };
      // Retrying must not turn unrelated external changes into edits.
      setSettings((draft) => {
        const merged = { ...fresh };
        for (const key of Object.keys(defaultServerSettings) as (keyof ServerSettings)[]) {
          if (draft[key] !== base.settings[key]) Object.assign(merged, { [key]: draft[key] });
        }
        return merged;
      });
    });
    if (!saved) return false;
    if (draftBase.current?.serverId === serverId) {
      draftBase.current = { serverId, settings: saved.settings };
      setSettings((draft) => sameSettings(draft, submitted) ? saved.settings : draft);
    }
    return true;
  });
  useLeaveGuard(dirty, {
    save: saveSettings,
    discard: () => {
      if (current) {
        draftBase.current = { serverId: current.id, settings: current.settings };
        setSettings(current.settings);
      }
    },
    running: saves.current,
  });

  /** The server runs with what the form shows, so an edited draft is saved first. */
  async function start() {
    if (dirty && !await saveSettings()) return;
    await startManaged();
  }

  const selectedServer = useRef(selectedManagedId);
  selectedServer.current = selectedManagedId;
  async function send(value: string, clear: () => void) {
    const result = await sendManagedCommand(value);
    if (result !== undefined && selectedServer.current === selectedManagedId) clear();
  }

  async function forceStop() {
    if (surviving && !await confirm(t("shell:errors.server.forceStopOnly"), {
      title: current?.name,
      confirmLabel: t("multiplayer:forceStop"),
      tone: "danger",
    })) return;
    await stopManaged(true);
  }

  async function copyPath() {
    if (!current) return;
    const done = await copyText(current.directory);
    setCopied(done);
    if (!done) notify({ id: "clipboard", message: t("common:errorPanel.copyFailed"), kind: "error" });
  }

  const importedLabel = (server: ManagedServer) => server.software ?? t("multiplayer:importedServer");
  const statusText = (server: ManagedServer) => t(`multiplayer:managedStatus.${server.status}`, { defaultValue: t("multiplayer:managedStatus.unknown") });
  const addressOf = (server: ManagedServer) => `${server.settings.bindAddress.trim() || "0.0.0.0"}:${server.launchPort ?? server.settings.port}`;

  return (
    <div className="vx-managed-servers">
      <LoadingStatus active={Boolean(busy) || managedLoading}>
        {busy ? t("multiplayer:managedBusy") : t("common:status.loading")}
      </LoadingStatus>

      <Workspace className="vx-managed-workspace">
        <Rail className="vx-managed-rail vx-managed-list" label={t("multiplayer:managedList")}>
          <SectionHeading
            className="vx-managed-rail__heading"
            title={t("multiplayer:managedRailTitle")}
            count={managedReady ? managedServers.length : undefined}
            actions={managedReady ? (
              <Button
                ref={createTrigger}
                variant="secondary"
                size="sm"
                aria-expanded={creating}
                disabled={Boolean(busy)}
                onClick={openCreate}
              >
                {t("multiplayer:add")}
              </Button>
            ) : !managedLoading && (
              <IconButton size="sm" label={t("multiplayer:refresh")} icon={<RefreshCw />} disabled={Boolean(busy)} onClick={() => void refreshManaged()} />
            )}
          />
          {managedServers.length ? (
            <RailList label={t("multiplayer:managedList")}>
              {managedServers.map((server) => (
                <RailListItem
                  key={server.id}
                  selected={selectedManagedId === server.id}
                  onSelect={() => void chooseServer(server)}
                  icon={<StatusMark size="sm" state={managedMark(server.status)} label={statusText(server)} />}
                  title={<span title={server.name}>{server.name}</span>}
                  meta={
                    <>
                      <span className="vx-managed-rail__address vx-mono">{addressOf(server)}</span>
                      <span className="vx-managed-rail__status">{statusText(server)}</span>
                    </>
                  }
                />
              ))}
            </RailList>
          ) : managedReady && <p className="vx-managed-rail__empty">{t("multiplayer:noManaged")}</p>}
        </Rail>

        {creating ? (
          <form
            className="vx-panel vx-managed-create"
            onSubmit={(event) => {
              event.preventDefault();
              void create();
            }}
          >
            <h2>{t("multiplayer:createTitle")}</h2>
            <div className="vx-managed-create__fields">
              <Field label={t("multiplayer:fields.serverName")} htmlFor={`${formId}-name`}>
                <input
                  ref={nameInput}
                  id={`${formId}-name`}
                  aria-label={t("multiplayer:fields.serverName")}
                  value={name}
                  maxLength={80}
                  required
                  onChange={(event) => setName(event.target.value)}
                />
              </Field>
              <Field label={t("multiplayer:serverVersion")} htmlFor={`${formId}-version`}>
                {versions.length ? (
                  <Select
                    id={`${formId}-version`}
                    aria-label={t("multiplayer:serverVersion")}
                    value={versionId}
                    onChange={setVersionId}
                    options={versions.map((value) => ({ value, label: value }))}
                  />
                ) : (
                  <input
                    id={`${formId}-version`}
                    aria-label={t("multiplayer:serverVersion")}
                    value={versionId}
                    required
                    onChange={(event) => setVersionId(event.target.value)}
                  />
                )}
              </Field>
            </div>
            <p className="vx-managed-create__note">{t("multiplayer:createNotice")}</p>
            <div className="vx-action-row">
              <Button variant="primary" type="submit" loading={busy === "create-managed"} disabled={!name.trim() || !versionId || Boolean(busy)}>
                {t("multiplayer:installServer")}
              </Button>
              <Button variant="ghost" onClick={closeCreate}>{t("common:actions.cancel")}</Button>
            </div>
          </form>
        ) : current ? (
          <div className="vx-panel vx-managed-workbench">
            <section className="vx-managed-overview">
              <header className="vx-managed-workbench__head">
                <div className="vx-managed-workbench__identity">
                  <h2>{current.name}</h2>
                  <p className="vx-managed-meta">
                    <StatusMark size="md" state={managedMark(current.status)} label={statusText(current)} hideLabel={false} />
                    <span className="vx-mono">{addressOf(current)}</span>
                    {current.source === "imported" ? (
                      <>
                        <span>{importedLabel(current)}</span>{" "}
                        <span>{current.versionId}</span>
                      </>
                    ) : <span>{loaderDisplayName("vanilla", t)} {current.versionId}</span>}{" "}
                    <span>Java {current.javaMajor ?? t("multiplayer:javaAuto")}</span>
                  </p>
                </div>
                <div className="vx-managed-eula-block">
                  {eulaBlocksStart ? (
                    <p className="vx-managed-start-reason" id={startReasonId}>
                      {t("multiplayer:errors.server.eulaRequiredBefore")}
                      <ExternalLink url={current.eulaUrl}>Minecraft EULA</ExternalLink>
                      {t("multiplayer:errors.server.eulaRequiredAfter")}
                    </p>
                  ) : null}
                  {current.eulaAccepted || alive ? (
                    <div className="vx-managed-eula-accepted" ref={acceptedLine}>
                      <span>{t("multiplayer:eula.accepted")}</span>
                      <ExternalLink url={current.eulaUrl}>Minecraft EULA</ExternalLink>
                    </div>
                  ) : (
                    <div className="vx-managed-eula">
                      <label className="vx-managed-checkbox">
                        <input
                          type="checkbox"
                          aria-label={t("multiplayer:eula.accept")}
                          checked={current.eulaAccepted}
                          disabled={Boolean(busy) || alive}
                          onChange={(event) => {
                            focusStartAfterAccept.current = event.target.checked;
                            void setEula(event.target.checked);
                          }}
                        />
                        <span>{t("multiplayer:eula.consent")}</span>
                      </label>
                    </div>
                  )}
                </div>
                <div className="vx-managed-workbench__actions">
                  {alive ? (
                    <Button
                      variant="secondary"
                      tone="danger"
                      icon={<CircleStop />}
                      disabled={Boolean(busy) || current.status === "stopping"}
                      onClick={() => void stopManaged(false)}
                    >
                      {t("multiplayer:saveAndStop")}
                    </Button>
                  ) : (
                    <Button
                      ref={startTrigger}
                      variant="primary"
                      icon={<Play />}
                      aria-describedby={eulaBlocksStart ? startReasonId : surviving ? survivingId : undefined}
                      disabled={Boolean(busy) || !current.eulaAccepted || jarMissing || surviving}
                      onClick={() => void start()}
                    >
                      {current.installed || current.source === "imported" ? t("multiplayer:startServer") : t("multiplayer:installAndStart")}
                    </Button>
                  )}
                  <Button
                    variant="ghost"
                    icon={<SlidersHorizontal />}
                    aria-expanded={settingsOpen}
                    aria-controls={settingsOpen ? settingsBodyId : undefined}
                    onClick={() => setSettingsOpen((value) => !value)}
                  >
                    {t("multiplayer:serverSettings")}
                  </Button>
                </div>
                {/* Workbench tools act on every managed server, not this one: they
                    sit apart from Start and Settings (beside the title at 1050), so
                    the EULA step keeps its width. The empty state below still
                    uses the text Import button. */}
                <div className="vx-managed-workbench__tools">
                  <IconButton
                    size="sm"
                    label={t("multiplayer:refresh")}
                    icon={<RefreshCw />}
                    disabled={Boolean(busy)}
                    onClick={() => void refreshManaged()}
                  />
                  <IconButton
                    size="sm"
                    label={t("multiplayer:importServer")}
                    icon={<Upload />}
                    disabled={Boolean(busy)}
                    onClick={openImport}
                  />
                </div>
              </header>

              <Collapse open={Boolean(surviving || current.error)}>
                {surviving ? (
                  <Notice tone="warning" live="off">
                    <span id={survivingId}>{t("shell:errors.server.stillRunning", { pid: current.pid })}</span>
                  </Notice>
                ) : current.error ? (
                  <Notice tone="danger" live="off">
                    {current.error === "server.settingsRecovery"
                      ? t("shell:errors.server.settingsRecovery")
                      : current.source === "vanilla" && !current.installed
                        ? t("multiplayer:errors.installFailed", { action: t("multiplayer:installAndStart") })
                        : t("multiplayer:errors.processFailed")}
                  </Notice>
                ) : null}
              </Collapse>
              <Collapse open={Boolean(jarMissing)}>
                {jarMissing ? (
                  <Notice tone="danger" live="off">
                    {current.argsFile ? t("multiplayer:errors.server.importedArgsMissing") : t("multiplayer:errors.server.importedJarMissing")}
                  </Notice>
                ) : null}
              </Collapse>

              <div className="vx-well vx-managed-path">
                <span className="vx-managed-path__label">{t("multiplayer:pathTitle")}</span>
                <code className="vx-mono" title={current.directory}>{current.directory}</code>
                <IconButton
                  size="sm"
                  label={copied ? t("multiplayer:pathCopied") : t("multiplayer:copyPath")}
                  icon={copied ? <Check /> : <Copy />}
                  onClick={() => void copyPath()}
                />
              </div>

              <div className="vx-managed-runtime">
                <Field className="vx-managed-runtime__field" label={t("multiplayer:fields.maxMemory")} htmlFor={`${formId}-memory`}>
                  <input
                    id={`${formId}-memory`}
                    aria-label={t("multiplayer:fields.maxMemory")}
                    type="number"
                    min={512}
                    max={65536}
                    step={512}
                    value={settings.maxMemoryMb}
                    disabled={controlsDisabled}
                    onChange={(event) => setSettings({ ...settings, maxMemoryMb: Number(event.target.value) })}
                  />
                </Field>
                <Field className="vx-managed-runtime__field" label={t("multiplayer:fields.port")} htmlFor={`${formId}-port`}>
                  <input
                    id={`${formId}-port`}
                    aria-label={t("multiplayer:fields.port")}
                    type="number"
                    min={1}
                    max={65535}
                    value={current.portOverridden ? current.launchPort ?? settings.port : settings.port}
                    disabled={controlsDisabled || Boolean(current.portOverridden)}
                    onChange={(event) => setSettings({ ...settings, port: Number(event.target.value) })}
                  />
                </Field>
                <div className="vx-managed-runtime__actions">
                  <Button variant="secondary" disabled={!dirty || controlsDisabled} onClick={() => void saveSettings()}>
                    {t("multiplayer:saveSettings")}
                  </Button>
                  {alive ? <p>{t("multiplayer:settingsWhileRunning")}</p> : null}
                </div>
              </div>

              <Collapse open={settingsOpen}>
                <div className="vx-managed-settings__body" id={settingsBodyId}>
                  <div className="vx-managed-fields">
                    <Field label={t("multiplayer:fields.maxPlayers")} htmlFor={`${formId}-max-players`}>
                      <input
                        id={`${formId}-max-players`}
                        aria-label={t("multiplayer:fields.maxPlayers")}
                        type="number"
                        min={1}
                        max={10000}
                        value={settings.maxPlayers}
                        disabled={controlsDisabled}
                        onChange={(event) => setSettings({ ...settings, maxPlayers: Number(event.target.value) })}
                      />
                    </Field>
                    <Field label={t("multiplayer:fields.viewDistance")} htmlFor={`${formId}-view-distance`}>
                      <input
                        id={`${formId}-view-distance`}
                        aria-label={t("multiplayer:fields.viewDistance")}
                        type="number"
                        min={2}
                        max={32}
                        value={settings.viewDistance}
                        disabled={controlsDisabled}
                        onChange={(event) => setSettings({ ...settings, viewDistance: Number(event.target.value) })}
                      />
                    </Field>
                    <Field label={t("multiplayer:fields.gamemode")} htmlFor={`${formId}-gamemode`}>
                      <Select
                        id={`${formId}-gamemode`}
                        aria-label={t("multiplayer:fields.gamemode")}
                        value={settings.gamemode}
                        disabled={controlsDisabled}
                        onChange={(gamemode) => setSettings({ ...settings, gamemode })}
                        options={["survival", "creative", "adventure", "spectator"].map((value) => ({ value, label: t(`multiplayer:gamemode.${value}`) }))}
                      />
                    </Field>
                    <Field label={t("multiplayer:fields.difficulty")} htmlFor={`${formId}-difficulty`}>
                      <Select
                        id={`${formId}-difficulty`}
                        aria-label={t("multiplayer:fields.difficulty")}
                        value={settings.difficulty}
                        disabled={controlsDisabled}
                        onChange={(difficulty) => setSettings({ ...settings, difficulty })}
                        options={["peaceful", "easy", "normal", "hard"].map((value) => ({ value, label: t(`multiplayer:difficulty.${value}`) }))}
                      />
                    </Field>
                    <Field className="vx-managed-fields__wide" label={t("multiplayer:fields.bindAddress")} htmlFor={`${formId}-bind`}>
                      <input
                        id={`${formId}-bind`}
                        aria-label={t("multiplayer:fields.bindAddress")}
                        value={settings.bindAddress}
                        disabled={controlsDisabled}
                        onChange={(event) => setSettings({ ...settings, bindAddress: event.target.value })}
                        placeholder="127.0.0.1"
                      />
                    </Field>
                    <Field className="vx-managed-fields__wide" label={t("multiplayer:fields.motd")} htmlFor={`${formId}-motd`}>
                      <input
                        id={`${formId}-motd`}
                        aria-label={t("multiplayer:fields.motd")}
                        value={settings.motd}
                        maxLength={256}
                        disabled={controlsDisabled}
                        onChange={(event) => setSettings({ ...settings, motd: event.target.value })}
                      />
                    </Field>
                    <label className="vx-managed-checkbox">
                      <input
                        type="checkbox"
                        checked={settings.onlineMode}
                        disabled={controlsDisabled}
                        onChange={(event) => setSettings({ ...settings, onlineMode: event.target.checked })}
                      />
                      {t("multiplayer:fields.onlineMode")}
                    </label>
                    <label className="vx-managed-checkbox">
                      <input
                        type="checkbox"
                        checked={settings.whitelist}
                        disabled={controlsDisabled}
                        onChange={(event) => setSettings({ ...settings, whitelist: event.target.checked })}
                      />
                      {t("multiplayer:fields.whitelist")}
                    </label>
                  </div>
                  <div className="vx-managed-settings__footer">
                    {/* Force stop is the way out of a stop or a command that never
                        returns, so a pending request does not disable it. */}
                    <Button variant="ghost" tone="danger" disabled={!current.pid || busy === "force-stop-managed"} onClick={() => void forceStop()}>
                      {t("multiplayer:forceStop")}
                    </Button>
                  </div>
                </div>
              </Collapse>
            </section>

            <section className="vx-managed-console">
              <header className="vx-managed-section__header">
                <h2>{t("multiplayer:console")}</h2>
                <label className="vx-managed-checkbox">
                  <input type="checkbox" checked={autoScroll} onChange={(event) => setAutoScroll(event.target.checked)} />
                  {t("multiplayer:autoScroll")}
                </label>
              </header>
              {current.consoleSaveFailed && (
                <Notice tone="warning" live="off">{t("multiplayer:consoleSaveFailed")}</Notice>
              )}
              {alive ? (
                <div className="vx-well vx-managed-log" role="log" tabIndex={0} data-focus-mode="inset" aria-label={t("multiplayer:consoleLog")}>
                  {logs.map((log, index) => current.consoleSaveFailed && log.stream === "launcher" && log.message === "consoleSaveFailed" ? null : (
                    <div className={log.stream === "stderr" ? "stderr" : log.stream === "command" ? "command" : ""} key={`${log.timestamp}-${index}`}>
                      <time dateTime={log.timestamp}>{formatDate(log.timestamp, i18n.language, { dateStyle: undefined, timeStyle: "medium", timeZone: "UTC" })}</time>{" "}
                      {log.stream === "launcher" && log.message === "consoleSaveFailed"
                        ? t("multiplayer:consoleSaveFailed")
                        : log.message}
                    </div>
                  ))}
                  <div ref={logEnd} />
                </div>
              ) : surviving ? (
                <Notice tone="warning" live="off">{t("shell:errors.server.forceStopOnly")}</Notice>
              ) : (
                <div className="vx-well vx-managed-console__empty">{t("multiplayer:consoleEmpty")}</div>
              )}
              <form
                className="vx-managed-command"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (!busy && alive && consoleInput.trim()) void send(consoleInput, () => setConsoleInput(draft => draft === consoleInput ? "" : draft));
                }}
              >
                <input
                  aria-label={t("multiplayer:consoleCommand")}
                  value={consoleInput}
                  onChange={(event) => setConsoleInput(event.target.value)}
                  disabled={!alive || Boolean(busy)}
                  maxLength={2048}
                  placeholder={t("multiplayer:consolePlaceholder")}
                />
                <Button variant="secondary" type="submit" disabled={!alive || Boolean(busy) || !consoleInput.trim()}>
                  {t("multiplayer:sendCommand")}
                </Button>
              </form>
              <div className="vx-managed-player">
                <Select
                  className="vx-managed-player__action"
                  aria-label={t("multiplayer:playerAction")}
                  value={playerAction}
                  onChange={setPlayerAction}
                  disabled={!alive || Boolean(busy)}
                  options={["whitelist add", "whitelist remove", "op", "deop", "ban", "pardon"].map((value) => ({ value, label: t(`multiplayer:playerActions.${value}`) }))}
                />
                <input
                  aria-label={t("multiplayer:playerName")}
                  value={player}
                  onChange={(event) => setPlayer(event.target.value)}
                  disabled={!alive || Boolean(busy)}
                  maxLength={16}
                  placeholder={t("multiplayer:playerNamePlaceholder")}
                />
                <Button
                  variant="secondary"
                  disabled={!alive || Boolean(busy) || !/^[A-Za-z0-9_]{3,16}$/.test(player)}
                  onClick={() => void send(`${playerAction} ${player}`, () => setPlayer(draft => draft === player ? "" : draft))}
                >
                  {t("multiplayer:managePlayer")}
                </Button>
              </div>
            </section>
          </div>
        ) : managedReady && (
          <EmptyState
            variant="panel"
            className="vx-managed-empty"
            icon={<Server size={ICON.xl} />}
            title={t("multiplayer:emptyManaged.title")}
            description={t("multiplayer:emptyManaged.description")}
            action={
              <div className="vx-action-row">
                <Button variant="primary" onClick={openCreate}>{t("multiplayer:createServer")}</Button>
                <Button variant="secondary" icon={<Upload />} disabled={Boolean(busy)} onClick={openImport}>
                  {t("multiplayer:importServer")}
                </Button>
                <IconButton size="sm" label={t("multiplayer:refresh")} icon={<RefreshCw />} disabled={Boolean(busy)} onClick={() => void refreshManaged()} />
              </div>
            }
          />
        )}
      </Workspace>

      <ImportServerDialog open={importOpen} onOpenChange={onImportOpenChange} model={model} />
    </div>
  );
}
