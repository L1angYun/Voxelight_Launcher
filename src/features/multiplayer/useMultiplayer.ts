import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { command, events, type Instance } from "../../lib/launcher";
import { normalizeError, type LauncherError } from "../../lib/errors";
import { useLauncher } from "../../app/controller/LauncherProvider";

export interface ServerEntry {
  index: number;
  name: string;
  address: string;
  icon?: string;
  hideAddress: boolean;
  snapshot: string;
}

/**
 * The game environment is one instance: its servers.dat is listed and edited,
 * and Join launches exactly that instance.
 */
interface ServerEnvironment {
  instanceId: string;
  versionId: string;
  gameDirectory: string;
  versionIsolation: boolean;
}

/**
 * The selected instance, or for a version-only choice the version-folder
 * instance the backend itself resolves for that version (visible and in the
 * active game folder). Hidden loader parents have no such record.
 */
export function multiplayerInstance(
  instances: Instance[],
  selectedInstance: Instance | undefined,
  selectedVersionId: string,
): Instance | undefined {
  if (selectedInstance) return selectedInstance;
  if (!selectedVersionId) return undefined;
  return instances.find((instance) => instance.kind === "version" && instance.versionId === selectedVersionId);
}

interface ServerView {
  environment: ServerEnvironment;
  rows: ServerEntry[] | null;
  loading: boolean;
}

interface ServerFeedback {
  environment: ServerEnvironment;
  error: LauncherError | null;
  notice: string;
}

interface ServerActivity {
  environment: ServerEnvironment;
  key: string;
}

export interface ServerStatus {
  online: boolean;
  latencyMs?: number;
  version?: string;
  playersOnline?: number | null;
  playersMax?: number | null;
  description: string;
  error?: string | null;
  errorCode?: string | null;
}

export interface LanWorld {
  motd: string;
  address: string;
  port: number;
}

export interface ServerSettings {
  port: number;
  maxPlayers: number;
  onlineMode: boolean;
  whitelist: boolean;
  motd: string;
  difficulty: string;
  gamemode: string;
  viewDistance: number;
  maxMemoryMb: number;
  bindAddress: string;
}

export interface ManagedServer {
  id: string;
  name: string;
  versionId: string;
  createdAt: string;
  directory: string;
  settings: ServerSettings;
  eulaAccepted: boolean;
  eulaUrl: string;
  installed: boolean;
  status: string;
  pid: number | null;
  exitCode: number | null;
  consoleSaveFailed?: boolean;
  error: string | null;
  javaMajor: number | null;
  source: "vanilla" | "imported";
  software: string | null;
  jar: string | null;
  argsFile?: string | null;
  /** The port players connect to; an imported arguments file's `--port` wins over settings.port. */
  launchPort?: number;
  /** The imported arguments file sets the port, so settings.port has no effect. */
  portOverridden?: boolean;
}

export type ServerImportKind = "jar" | "folder";

export interface ServerImportInspection {
  kind: ServerImportKind;
  software: string | null;
  minecraftVersion: string | null;
  jars: string[];
  /** What each JAR says about itself, in the order of `jars`. */
  details: { jar: string; software: string | null; minecraftVersion: string | null }[];
  defaultJar: string | null;
  argsFile?: string | null;
  totalBytes: number;
  fileCount: number;
  unsupported: "installer" | "argsFile" | "noJar" | "needsFolder" | null;
}

export interface ManagedServerImportRequest {
  kind: ServerImportKind;
  path: string;
  name: string;
  versionId: string;
  jar: string;
  argsFile?: string | null;
}

export interface ServerLog {
  serverId: string;
  timestamp: string;
  stream: string;
  message: string;
}

export type NatType =
  | "openInternet"
  | "endpointIndependent"
  | "addressPortDependent"
  | "behindNat"
  | "unreachable"
  | "proxied";

export type Ipv6Status =
  | "globalPublic"
  | "behindNat6"
  | "localOnly"
  | "unavailable";

export interface NetworkAdvice {
  code: string;
  severity: "good" | "info" | "warn";
}

export interface Ipv4Report {
  available: boolean;
  localIp: string | null;
  publicIp: string | null;
  localPort: number | null;
  mappedPort: number | null;
  probesSucceeded: number;
  /** STUN servers that were asked; the rest could not be resolved or reached in time. */
  probesAttempted?: number;
  resolutionFailures?: number;
  rttMs: number | null;
  /** Whether every STUN server saw one public IPv4 address, tunnel or not; null below two answers. */
  publicIpConsistent?: boolean | null;
}

export interface Ipv6Report {
  status: Ipv6Status;
  localIp: string | null;
  publicIp: string | null;
  mappedPort: number | null;
  probesSucceeded: number;
  probesAttempted?: number;
  resolutionFailures?: number;
  rttMs: number | null;
}

export interface NetworkCheckReport {
  checkedAt: string;
  ipv4: Ipv4Report;
  ipv6: Ipv6Report;
  natType: NatType;
  cgnatSuspected: boolean;
  directConnectIpv4: string | null;
  directConnectIpv6: string | null;
  stunHostsQueried: string[];
  advice: NetworkAdvice[];
}

export const defaultServerSettings: ServerSettings = {
  port: 25565,
  maxPlayers: 20,
  onlineMode: true,
  whitelist: false,
  motd: "A Minecraft Server",
  difficulty: "normal",
  gamemode: "survival",
  viewDistance: 10,
  maxMemoryMb: 2048,
  bindAddress: "",
};

function mergeLogs(previous: ServerLog[], incoming: ServerLog[]): ServerLog[] {
  const all = new Map(
    [...previous, ...incoming].map((log) => [
      `${log.serverId}|${log.timestamp}|${log.stream}|${log.message}`,
      log,
    ]),
  );
  return [...all.values()].sort((a, b) => a.timestamp.localeCompare(b.timestamp)).slice(-500);
}

export function useMultiplayer() {
  const {
    data,
    manifest,
    selectedInstance,
    selectedVersionId,
    selectInstance,
    launchMultiplayer,
    notice: launchNotice,
    dismissNotice,
  } = useLauncher();
  const [tab, setTab] = useState<"servers" | "managed" | "network">("servers");
  const environmentInstance = multiplayerInstance(data.instances, selectedInstance, selectedVersionId);
  const environmentInstanceId = environmentInstance?.id ?? "";
  const environmentVersionId = environmentInstance?.versionId ?? "";
  const environment = useMemo<ServerEnvironment>(() => ({
    instanceId: environmentInstanceId,
    versionId: environmentVersionId,
    gameDirectory: data.config.gameDirectory,
    versionIsolation: data.config.versionIsolation,
  }), [environmentInstanceId, environmentVersionId, data.config.gameDirectory, data.config.versionIsolation]);
  const target = useMemo(
    () => ({ versionId: environment.versionId, instanceId: environment.instanceId }),
    [environment],
  );
  const environmentRef = useRef(environment);
  const serverGeneration = useRef(0);
  const currentView = useRef<ServerView | null>(null);
  const currentActivity = useRef<ServerActivity | null>(null);
  const [serverView, setServerView] = useState<ServerView | null>(null);
  const [serverActivity, setServerActivity] = useState<ServerActivity | null>(null);
  const [serverFeedback, setServerFeedback] = useState<ServerFeedback | null>(null);
  const [serverStatus, setServerStatus] = useState<{ environment: ServerEnvironment; results: Record<string, ServerStatus> } | null>(null);
  const [serverLan, setServerLan] = useState<{ environment: ServerEnvironment; results: LanWorld[] } | null>(null);
  const [managedServers, setManagedServers] = useState<ManagedServer[]>([]);
  const [managedRead, setManagedRead] = useState<"pending" | "ready" | LauncherError>("pending");
  const [selectedManagedId, setSelectedManagedId] = useState("");
  const [logs, setLogs] = useState<ServerLog[]>([]);
  const [networkReport, setNetworkReport] = useState<NetworkCheckReport | null>(null);
  const [networkBusy, setNetworkBusy] = useState(false);
  const [networkError, setNetworkError] = useState<LauncherError | null>(null);
  const [pending, setPending] = useState<{ key: string }[]>([]);
  // Force stop remains available during ordinary operations, but cannot
  // release their controls when its own refresh finishes first.
  const busy = (pending.find(item => item.key === "force-stop-managed") ?? pending.at(-1))?.key ?? "";
  const [error, setError] = useState<LauncherError | null>(null);
  const [notice, setNotice] = useState("");
  const mounted = useRef(true);
  const logGeneration = useRef(0);
  const managedError = error ?? (typeof managedRead === "string" ? null : managedRead);
  const currentManaged = managedServers.find((server) => server.id === selectedManagedId);
  const visibleView = serverView?.environment === environment ? serverView : null;
  const visibleFeedback = serverFeedback?.environment === environment ? serverFeedback : null;
  const visibleActivity = serverActivity?.environment === environment ? serverActivity : null;
  const relevantStatus = serverStatus?.environment === environment ? serverStatus.results : {};
  const relevantLan = serverLan?.environment === environment ? serverLan.results : null;

  useLayoutEffect(() => {
    environmentRef.current = environment;
  }, [environment]);

  const acceptsEnvironment = useCallback(() => mounted.current && environmentRef.current === environment, [environment]);
  const publishView = useCallback((view: ServerView) => {
    currentView.current = view;
    setServerView(view);
  }, []);
  const report = useCallback((cause: unknown) => {
    if (mounted.current) setError(normalizeError(cause));
  }, []);

  const perform = useCallback(async <T,>(
    key: string,
    action: () => Promise<T>,
    successNotice = "",
  ): Promise<T | undefined> => {
    const operation = { key };
    setPending(previous => [...previous, operation]);
    setError(null);
    setNotice("");
    try {
      const result = await action();
      if (mounted.current && successNotice) setNotice(successNotice);
      return result;
    } catch (cause) {
      if (mounted.current) setError(normalizeError(cause));
      return undefined;
    } finally {
      if (mounted.current) setPending(previous => previous.filter(item => item !== operation));
    }
  }, []);

  const refreshServers = useCallback(async (preserveFeedback = false) => {
    if (!environment.instanceId || !acceptsEnvironment()) return;
    const generation = ++serverGeneration.current;
    const accepts = () => acceptsEnvironment() && serverGeneration.current === generation;
    publishView({ environment, rows: null, loading: true });
    if (!preserveFeedback) setServerFeedback(null);
    try {
      const rows = await command<ServerEntry[]>("list_servers", target);
      if (accepts()) publishView({ environment, rows, loading: false });
    } catch (cause) {
      if (accepts()) {
        publishView({ environment, rows: null, loading: false });
        if (!preserveFeedback) setServerFeedback({ environment, error: normalizeError(cause), notice: "" });
      }
    }
  }, [acceptsEnvironment, environment, publishView, target]);

  const managedGeneration = useRef(0);
  const refreshManaged = useCallback(async () => {
    const generation = ++managedGeneration.current;
    setManagedRead("pending");
    const current = () => mounted.current && generation === managedGeneration.current;
    try {
      const values = await command<ManagedServer[]>("list_managed_servers");
      if (!current()) return;
      setManagedServers(values);
      setManagedRead("ready");
      setSelectedManagedId((previous) => values.some((value) => value.id === previous) ? previous : values[0]?.id ?? "");
      return values;
    } catch (cause) {
      if (current()) setManagedRead(normalizeError(cause));
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    void refreshManaged();
    const stateDisposer = events<{ serverId: string }>("launcher://server-state", () => {
      if (mounted.current) void refreshManaged();
    });
    return () => {
      mounted.current = false;
      void stateDisposer.then((dispose) => dispose());
    };
  }, [refreshManaged]);

  useEffect(() => {
    void refreshServers();
    return () => { serverGeneration.current++; };
  }, [refreshServers]);

  useEffect(() => {
    const request = ++logGeneration.current;
    setLogs([]);
    if (tab !== "managed" || !selectedManagedId) return;
    const current = () => mounted.current && logGeneration.current === request;
    let pending: ServerLog[] = [];
    let timer: number | undefined;
    const flush = () => {
      timer = undefined;
      const batch = pending;
      pending = [];
      if (current()) setLogs(previous => mergeLogs(previous, batch));
    };
    const logDisposer = events<ServerLog>("launcher://server-log", log => {
      if (!current() || log.serverId !== selectedManagedId) return;
      pending.push(log);
      if (pending.length > 500) pending.shift();
      timer ??= window.setTimeout(flush, 50);
    });
    void logDisposer.then(() => {
      if (!current()) return;
      void command<ServerLog[]>("read_managed_server_logs", { serverId: selectedManagedId, limit: 500 })
        .then((values) => {
          if (current()) setLogs((previous) => mergeLogs(previous, values));
        })
        .catch((cause) => {
          if (current()) setError(normalizeError(cause));
        });
    });
    return () => {
      logGeneration.current++;
      window.clearTimeout(timer);
      void logDisposer.then(dispose => dispose());
    };
  }, [selectedManagedId, tab]);

  const managedRun = useCallback(async <T,>(key: string, action: () => Promise<T>, successNotice = "") => {
    return perform(key, async () => {
      try {
        return await action();
      } finally {
        await refreshManaged();
      }
    }, successNotice);
  }, [perform, refreshManaged]);

  const runServerAction = useCallback(async <T,>(
    key: string,
    action: () => Promise<T>,
    publishResult: (result: T) => void,
    successNotice = "",
  ): Promise<T | undefined> => {
    if (!acceptsEnvironment() || currentActivity.current?.environment === environment) return;
    const activity = { environment, key };
    currentActivity.current = activity;
    setServerActivity(activity);
    setServerFeedback(null);
    const accepts = () => acceptsEnvironment() && currentActivity.current === activity;
    try {
      const result = await action();
      if (!accepts()) return;
      publishResult(result);
      if (successNotice) setServerFeedback({ environment, error: null, notice: successNotice });
      return result;
    } catch (cause) {
      if (accepts()) {
        const failure = normalizeError(cause);
        setServerFeedback({ environment, error: failure, notice: "" });
        if (failure.code === "server.snapshotChanged") await refreshServers(true);
      }
      return undefined;
    } finally {
      if (currentActivity.current === activity) {
        currentActivity.current = null;
        if (mounted.current) setServerActivity(null);
      }
    }
  }, [acceptsEnvironment, environment, refreshServers]);

  const currentRows = () => {
    const view = currentView.current;
    return view?.environment === environment ? view.rows : null;
  };
  const hasBookmark = (bookmark: ServerEntry) => currentRows()
    ?.some((row) => row.index === bookmark.index && row.snapshot === bookmark.snapshot);
  const publishUpdatedList = (rows: ServerEntry[]) => {
    serverGeneration.current++;
    publishView({ environment, rows, loading: false });
  };

  const saveServer = (name: string, address: string) => currentRows() !== null ? runServerAction(
    "save-server",
    () => command<ServerEntry[]>("save_server", {
      ...target,
      entry: { name, address, hideAddress: false },
    }),
    publishUpdatedList,
    "serverSaved",
  ) : Promise.resolve(undefined);

  // The backend replaces one row in place when it receives the index and the
  // snapshot it was read from; an edited bookmark never moves or duplicates. A
  // stale snapshot is the backend's to refuse, so the reason reaches the page.
  const editServer = (bookmark: ServerEntry, name: string, address: string) => currentRows() !== null ? runServerAction(
    `edit-${bookmark.index}`,
    () => command<ServerEntry[]>("save_server", {
      ...target,
      entry: { name, address, hideAddress: bookmark.hideAddress },
      index: bookmark.index,
      expected: { index: bookmark.index, snapshot: bookmark.snapshot },
    }),
    publishUpdatedList,
    "serverUpdated",
  ) : Promise.resolve(undefined);

  const removeServer = (bookmark: ServerEntry) => hasBookmark(bookmark) ? runServerAction(
    "remove-server",
    () => command<ServerEntry[]>("remove_server", {
      ...target,
      index: bookmark.index,
      expected: { index: bookmark.index, snapshot: bookmark.snapshot },
    }),
    publishUpdatedList,
    "serverRemoved",
  ) : Promise.resolve(undefined);

  const pingServer = (bookmark: ServerEntry) => hasBookmark(bookmark) ? runServerAction(
    `ping-${bookmark.address}`,
    () => command<ServerStatus>("ping_server", { address: bookmark.address }),
    (result) => setServerStatus((previous) => ({
      environment,
      results: { ...(previous?.environment === environment ? previous.results : {}), [bookmark.address]: result },
    })),
  ) : Promise.resolve(undefined);

  const discoverLan = () => runServerAction(
    "lan",
    () => command<LanWorld[]>("discover_lan"),
    (results) => setServerLan({ environment, results }),
  );

  const createManaged = useCallback((name: string, versionId: string) => managedRun(
    "create-managed",
    async () => {
      const result = await command<ManagedServer>("create_managed_server", {
        request: { name: name.trim(), versionId, settings: { ...defaultServerSettings } },
      });
      setSelectedManagedId(result.id);
      if (mounted.current && result.installed && !result.error) setNotice("serverCreated");
      return result;
    },
  ), [managedRun]);

  const inspectImport = useCallback((kind: ServerImportKind, path: string) => perform(
    "inspect-import",
    () => command<ServerImportInspection>("inspect_server_import", { kind, path }),
  ), [perform]);

  const importManaged = useCallback((request: ManagedServerImportRequest) => managedRun(
    "import-managed",
    () => command<ManagedServer>("import_managed_server", { request }),
    "serverImported",
  ), [managedRun]);

  const updateManaged = useCallback((
    settings: ServerSettings,
    base: ServerSettings,
    onConflict: (fresh: ServerSettings) => void,
  ) => perform(
    "update-managed",
    async () => {
      try {
        const saved = await command<ManagedServer>("update_managed_server", { serverId: selectedManagedId, settings, base });
        await refreshManaged();
        return saved;
      } catch (cause) {
        const servers = await refreshManaged();
        const fresh = servers?.find((server) => server.id === selectedManagedId);
        if (fresh && normalizeError(cause).code === "server.settingsConflict") onConflict(fresh.settings);
        throw cause;
      }
    },
    "settingsSaved",
  ), [perform, refreshManaged, selectedManagedId]);

  const setEula = useCallback((accepted: boolean) => managedRun(
    "eula-managed",
    () => command("set_managed_server_eula", { serverId: selectedManagedId, accepted }),
  ), [managedRun, selectedManagedId]);

  const startManaged = useCallback(() => managedRun(
    "start-managed",
    () => command("start_managed_server", { serverId: selectedManagedId }),
  ), [managedRun, selectedManagedId]);

  const stopManaged = useCallback((force: boolean) => managedRun(
    force ? "force-stop-managed" : "stop-managed",
    () => command("stop_managed_server", { serverId: selectedManagedId, force }),
    force ? "forceStopRequested" : "stopRequested",
  ), [managedRun, selectedManagedId]);

  const sendManagedCommand = useCallback((value: string) => managedRun(
    "command-managed",
    () => command("send_managed_server_command", { serverId: selectedManagedId, command: value }),
    "commandSent",
  ), [managedRun, selectedManagedId]);

  const runNetworkCheck = useCallback(async () => {
    setNetworkBusy(true);
    setNetworkError(null);
    try {
      const result = await command<NetworkCheckReport>("check_network_environment");
      if (mounted.current) setNetworkReport(result);
      return result;
    } catch (cause) {
      if (mounted.current) setNetworkError(normalizeError(cause));
      return undefined;
    } finally {
      if (mounted.current) setNetworkBusy(false);
    }
  }, []);

  return {
    tab,
    setTab,
    servers: visibleView?.rows ?? [],
    serverEnvironment: environment,
    serverLoading: Boolean(environment.instanceId) && (visibleView === null || visibleView.loading),
    serverReady: visibleView?.rows != null,
    status: relevantStatus,
    lan: relevantLan ?? [],
    lanSearched: relevantLan !== null,
    managedServers,
    // A background refresh leaves the last successful list on screen.
    managedReady: managedServers.length > 0 || managedRead === "ready",
    managedLoading: managedRead === "pending" && !managedServers.length,
    selectedManagedId,
    setSelectedManagedId,
    currentManaged,
    logs,
    networkReport,
    networkBusy,
    runNetworkCheck,
    busy: tab === "servers" ? visibleActivity?.key ?? "" : tab === "network" ? (networkBusy ? "network-check" : "") : busy,
    error: tab === "servers" ? visibleFeedback?.error ?? null : tab === "network" ? networkError : managedError,
    notice: tab === "servers" ? visibleFeedback?.notice ?? "" : tab === "network" ? "" : notice,
    launchNotice,
    dismissNotice,
    report,
    manifest,
    // Visible instances of the active game folder; hidden loader parents and
    // missing folders are not environments.
    environments: data.instances,
    environmentId: environment.instanceId,
    selectEnvironment: (instanceId: string) => selectInstance(instanceId || undefined),
    refreshServers: () => currentActivity.current?.environment === environment ? undefined : refreshServers(),
    refreshManaged,
    saveServer,
    editServer,
    removeServer,
    pingServer,
    discoverLan,
    join: (address: string) => acceptsEnvironment() && environment.instanceId
      ? launchMultiplayer(environment.instanceId, address) : undefined,
    joinBookmark: (bookmark: ServerEntry) => hasBookmark(bookmark) && acceptsEnvironment() && environment.instanceId
      ? launchMultiplayer(environment.instanceId, bookmark.address) : undefined,
    createManaged,
    inspectImport,
    importManaged,
    updateManaged,
    setEula,
    startManaged,
    stopManaged,
    sendManagedCommand,
  };
}
