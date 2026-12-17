import { useCallback, useEffect, useId, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { useTranslation } from "react-i18next";
import { Activity, Bot, Copy, KeyRound, Play, RefreshCw, Square } from "lucide-react";
import { command } from "../../lib/launcher";
import {
  clearLegacyKey, clearProfileKey, confirmLegacyKey, listProfileModels, onProfileTested,
  saveProfileKey, testProfileConnection, updateProfile,
} from "../../lib/assistantCommands";
import { useLeaveGuard, useSharedSave } from "../../app/leaveGuard";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { Notice } from "../../components/ui/Notice";
import { Select } from "../../components/ui/Select";
import { Segmented } from "../../components/ui/Segmented";
import { StatusMark } from "../../components/ui/StatusMark";
import { useToast } from "../../components/ui/ToastProvider";
import { useLumen } from "../../app/controller/LumenProvider";
import { motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import type {
  AssistantConnectionReport, AssistantFailure, AssistantModelInfo, Effort, ProfileTarget, AssistantPermission, AssistantProvider,
  AssistantStatus, McpStatus,
} from "../../lib/assistantTypes";
import { LauncherError } from "../../lib/errors";
import { SettingsFieldError } from "./FieldFeedback";
import { openAssistantLabel } from "./settingsIndex";
import { ModelPicker } from "./ModelPicker";
import { serviceWords } from "../assistant/serviceWords";
import { LumenProfiles, draftPending, profilePatch, savedDefaultProfile } from "./LumenProfiles";
import {
  CUSTOM_PRESET, DEFAULT_BASE_URL, effectiveBaseUrl, isLoopbackAddress, orderedPresets, presetById, presetHost, serviceFor,
  type AssistantPreset,
} from "./assistantPresets";
import type { SettingsSectionProps } from "./types";

/** The origin an API address sends the key to; null for text that is not an address yet. */
function endpointOrigin(provider: AssistantProvider, baseUrl: string): string | null {
  try {
    return new URL(effectiveBaseUrl(provider, baseUrl)).origin;
  } catch {
    return null;
  }
}

/** A failed list or test as the backend classified it; a refusal before any request has its own code. */
function failureOf(cause: unknown): AssistantFailure {
  if (cause instanceof LauncherError || (typeof cause === "object" && cause !== null && "code" in cause)) {
    const error = cause as { code: string; params?: Record<string, unknown>; detail?: string };
    const kind = typeof error.params?.kind === "string" ? error.params.kind
      : error.code === "assistant.apiKeyRequired" ? "keyMissing"
      : error.code === "assistant.unsupportedEffort" ? "unsupportedEffort"
        : error.code === "assistant.apiKeyUnconfirmed" ? "keyUnconfirmed"
          : error.code === "assistant.invalidBaseUrl" ? "address"
            : error.code === "assistant.modelRequired" ? "modelMissing"
              : "unknown";
    const status = Number(error.params?.status);
    return { kind, status: Number.isFinite(status) && status > 0 ? status : null, message: error.code === "assistant.providerError" ? error.detail ?? "" : "" };
  }
  return { kind: "unknown", status: null, message: "" };
}

type ModelListState =
  | { key: string; state: "loading" }
  | { key: string; state: "ready"; models: AssistantModelInfo[] }
  | { key: string; state: "failed"; failure: AssistantFailure };

type ConnectionTest =
  | { key: string; state: "running" }
  | { key: string; state: "done"; report: AssistantConnectionReport };

/** The connection test's separate results: reaching the service, the
    thinking setting, reasoning in the reply and a tool round trip. */
function ConnectionChecks({ report, thinking, busy, onUseAuto }: {
  report: AssistantConnectionReport; thinking: Effort; busy: boolean; onUseAuto: () => void;
}) {
  const { t } = useTranslation();
  const rows: { key: string; state: "ok" | "error" | "unknown"; label: string }[] = [
    report.reachable === null
      ? { key: "reach", state: "unknown", label: t("shell:assistant.probe.connectionSkipped") }
      : { key: "reach", state: report.reachable ? "ok" : "error", label: t(`settings:assistant.checks.${report.reachable ? "reached" : "notReached"}`) },
  ];
  if (report.reachable) {
    const received = report.ok || report.tools || report.signalObserved;
    rows.push(
      report.fieldAccepted === null
        ? { key: "field", state: "unknown", label: thinking === "auto" && report.latencyMs !== null
          ? t("settings:assistant.checks.fieldAuto") : t("shell:assistant.probe.settingSkipped") }
        : { key: "field", state: report.fieldAccepted ? "ok" : "error", label: t(`settings:assistant.checks.${report.fieldAccepted ? "fieldAccepted" : "fieldRefused"}`) },
      { key: "signal", state: report.signalObserved ? "ok" : "unknown", label: received
        ? t(`settings:assistant.checks.${report.signalObserved ? "signal" : "noSignal"}`) : t("shell:assistant.probe.signalSkipped") },
      report.toolExchangeVerified || report.toolResultSubmitted
        ? { key: "tools", state: report.toolExchangeVerified ? "ok" : "error", label: t(`settings:assistant.checks.${report.toolExchangeVerified ? "tools" : "noTools"}`) }
        : { key: "tools", state: "unknown", label: report.ok && !report.tools
          ? t("shell:assistant.probe.toolsUnsupported") : t("shell:assistant.probe.toolsSkipped") },
    );
  }
  const autoWorks = report.fieldAccepted === false && report.baselineAccepted === true && thinking !== "auto";
  return (
    <div className="vx-assistant-checks-wrap">
      <ul className="vx-assistant-checks">
        {rows.map((row) => (
          <li key={row.key}>
            <StatusMark state={row.state} size="sm" />
            <span>{row.label}</span>
          </li>
        ))}
      </ul>
      {autoWorks ? (
        <p className="vx-assistant-checks__auto">
          <span>{t("settings:assistant.checks.autoWorks")}</span>
          <Button size="sm" variant="secondary" disabled={busy} onClick={onUseAuto}>{t("settings:assistant.checks.useAuto")}</Button>
        </p>
      ) : null}
    </div>
  );
}

export function AssistantSettings({
  config,
  onChange,
  onPersistedPatch,
  onError,
  onNotice,
  onOpenAssistant,
  requestKeyChange,
  onModelCommit,
  flushAssistant,
}: SettingsSectionProps & {
  flushAssistant: () => Promise<SettingsSectionProps["config"] | null>;
  requestKeyChange: () => Promise<boolean>;
  onOpenAssistant?: () => void;
  onModelCommit: (input: HTMLInputElement) => void;
}) {
  const { t, i18n } = useTranslation();
  const { tier } = useMotionTier();
  const lumen = useLumen();
  const confirm = useConfirm();
  const { dismiss } = useToast();
  const apiKeyInputId = useId();
  const [keyDraft, setKeyDraft] = useState<{ destination: string; secret: string } | null>(null);
  const latestConfig = useRef(config);
  latestConfig.current = config;
  const [localStatus, setLocalStatus] = useState<AssistantStatus | null>(null);
  const [mcpOverride, setMcpOverride] = useState<McpStatus | null>(null);
  const [busyKey, setBusyKey] = useState(false);
  const [busyMcp, setBusyMcp] = useState(false);
  const mountedRef = useRef(true);
  const loadGenRef = useRef(0);
  const keySave = useSharedSave<boolean>();
  const modelHintId = useId();
  const profileId = config.assistant?.defaultProfileId ?? "";
  const [customProfile, setCustomProfile] = useState<string | null>(null);
  const customChosen = customProfile === profileId;
  const [addressDraft, setAddressDraft] = useState<{ profileId: string; value: string } | null>(null);
  const [modelList, setModelList] = useState<ModelListState | null>(null);
  const [listTick, setListTick] = useState(0);
  const [connection, setConnection] = useState<ConnectionTest | null>(null);
  const [statusTick, setStatusTick] = useState(0);
  const [busyEffort, setBusyEffort] = useState(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const loadStandaloneStatus = useCallback(async () => {
    const gen = ++loadGenRef.current;
    try {
      const next = await command<AssistantStatus>("get_assistant_status");
      if (!mountedRef.current || gen !== loadGenRef.current) return;
      setLocalStatus(next);
    } catch (cause) {
      if (mountedRef.current && gen === loadGenRef.current) onError(cause);
    }
  }, [onError]);

  useEffect(() => {
    if (lumen.managed) {
      setMcpOverride(null);
    }
  }, [lumen.managed, lumen.status]);

  const refreshStatus = lumen.managed ? lumen.refreshStatus : loadStandaloneStatus;
  useEffect(() => {
    void refreshStatus();
  }, [refreshStatus]);

  useEffect(() => onProfileTested(() => {
    setStatusTick((tick) => tick + 1);
    if (!lumen.managed) void loadStandaloneStatus();
  }), [lumen.managed, loadStandaloneStatus]);

  const effectiveStatus = lumen.managed ? lumen.status : localStatus;
  // A saved key belongs to one address. The address on screen may not be saved
  // yet, so it is compared here and not through the saved settings' status.
  const apiKeyEndpoint = effectiveStatus?.apiKeyEndpoint ?? null;
  const apiKeyUnreadable = effectiveStatus?.apiKeyUnreadable;
  const currentOrigin = endpointOrigin(config.assistantProvider, config.assistantBaseUrl);
  const apiKeyConfigured = !effectiveStatus?.apiKeyUnconfirmed && apiKeyEndpoint !== null && currentOrigin === apiKeyEndpoint
    && effectiveBaseUrl(config.assistantProvider, config.assistantBaseUrl) === effectiveBaseUrl(effectiveStatus!.provider, effectiveStatus!.baseUrl);
  // Confirming uses the saved address, which may differ from the one on screen.
  const unconfirmedEndpoint = effectiveStatus?.apiKeyUnconfirmed
    ? endpointOrigin(effectiveStatus.provider, effectiveStatus.baseUrl) ?? effectiveStatus.baseUrl
    : null;
  // The launcher's hint leads here; once the notice itself is on screen, the
  // hint would only cover it.
  useEffect(() => {
    if (unconfirmedEndpoint !== null) dismiss("assistant-key");
  }, [dismiss, unconfirmedEndpoint]);
  const ready = Boolean(effectiveStatus?.ready);
  const tools = effectiveStatus?.tools ?? [];
  const mcp: McpStatus = mcpOverride ?? effectiveStatus?.mcp ?? {
    running: false,
    port: config.assistantMcpPort || 25590,
    url: null,
    tokenMasked: null,
  };

  // The service on screen: a known one fills in the API style and address.
  const savedProfile = config.assistant?.profiles.find((p) => p.id === config.assistant?.defaultProfileId);
  const savedRoute = savedProfile?.route.style === config.assistantProvider
    && savedProfile.route.baseUrl === config.assistantBaseUrl ? savedProfile.route : null;
  const derivedService = savedRoute?.kind === "preset" ? { id: savedRoute.presetId, plan: savedRoute.plan }
    : savedRoute ? { id: CUSTOM_PRESET, plan: false } : serviceFor(config.assistantProvider, config.assistantBaseUrl);
  const derivedPreset = derivedService.id;
  const presetId = customChosen ? CUSTOM_PRESET : derivedPreset;
  const preset = presetById(presetId);
  // A service with a coding or token plan answers on a second address.
  const onPlan = !customChosen && derivedService.plan;
  const shownAddress = effectiveBaseUrl(config.assistantProvider, config.assistantBaseUrl);
  const loopback = isLoopbackAddress(shownAddress);
  const modelName = config.assistantModel.trim();
  // A list or test result belongs to the style, address and model it was made for.
  const saved = savedProfile;
  const ref = saved ?? (effectiveStatus && { id: effectiveStatus.profileId, revision: effectiveStatus.revision });
  const endpoint = { style: config.assistantProvider, baseUrl: shownAddress };
  const target: ProfileTarget | null = ref && {
    id: ref.id, revision: ref.revision, model: modelName,
    route: savedRoute && !customChosen ? savedRoute : presetId === CUSTOM_PRESET ? { kind: "custom", ...endpoint }
      : { kind: "preset", presetId, plan: onPlan, ...endpoint },
  };
  const destination = JSON.stringify([ref?.id, target?.route]);
  const apiKey = keyDraft?.destination === destination ? keyDraft.secret : "";
  const keyProtected = Boolean(target && effectiveStatus?.retirementProfileId === target.id);
  const keyPending = Boolean(apiKey.trim()) || busyKey;

  const { profileSwitchGuard } = lumen;
  useEffect(() => {
    if (!profileSwitchGuard || !keyPending) return;
    profileSwitchGuard.current = requestKeyChange;
    return () => { profileSwitchGuard.current = null; };
  }, [profileSwitchGuard, keyPending, requestKeyChange]);

  function changeDestination(change: () => void) {
    if (!keyPending) change();
    else void requestKeyChange().then((allowed) => {
      if (allowed && mountedRef.current) change();
    });
  }

  async function flushedTarget(): Promise<ProfileTarget | null> {
    if (!target) return null;
    const latest = await flushAssistant();
    // Keep the destination the user chose. Never redirect a pending action
    // to a different profile, endpoint or model while awaiting the save.
    if (!mountedRef.current || !latest || latest.assistant?.defaultProfileId !== config.assistant?.defaultProfileId
      || latest.assistantProvider !== config.assistantProvider || latest.assistantModel.trim() !== modelName
      || effectiveBaseUrl(latest.assistantProvider, latest.assistantBaseUrl) !== shownAddress) return null;
    return { ...target, revision: savedDefaultProfile(latest)?.revision ?? target.revision };
  }

  const listKeyFor = (revision?: number) => `${ref?.id}|${revision}|${presetId}|${config.assistantProvider}|${shownAddress}`;
  const listKey = listKeyFor(ref?.revision);
  const testGeneration = useRef(0);
  const testKey = `${listKey}|${modelName}`;
  const currentTestKey = useRef(testKey);
  currentTestKey.current = testKey;
  // Thinking belongs to the saved profile: the levels on offer are the saved
  // model's, so the choice waits while a model change is being saved.
  const thinking: Effort = savedDefaultProfile(config)?.thinking ?? "auto";
  const allowedEfforts: Effort[] = effectiveStatus?.allowed?.length ? effectiveStatus.allowed : ["auto"];
  const effortPending = draftPending(config);
  const effortLabel = useCallback((effort: Effort) => {
    if (effort !== "auto") return t(`settings:assistant.thinking.values.${effort}`);
    const label = effectiveStatus?.defaultLabel;
    return label && i18n.exists(`settings:assistant.thinking.values.${label}`)
      ? t("settings:assistant.thinking.autoWith", { effort: t(`settings:assistant.thinking.values.${label}`) })
      : t("settings:assistant.thinking.values.auto");
  }, [effectiveStatus?.defaultLabel, i18n, t]);
  const plainEffort = (effort: Effort) => t(`settings:assistant.thinking.values.${effort}`);
  const thinkingHint = effortPending ? t("settings:assistant.thinking.pending")
    : allowedEfforts.length === 1 && allowedEfforts[0] === "off" ? t("settings:assistant.thinking.onlyOff")
      : allowedEfforts.length === 1 ? t("settings:assistant.thinking.onlyAuto")
        : t("settings:assistant.thinking.hint");

  async function chooseEffort(next: Effort) {
    const profile = savedDefaultProfile(config);
    if (!profile || busyEffort) return;
    setBusyEffort(true);
    try {
      const result = await updateProfile({ ...profile, thinking: next });
      if (mountedRef.current) {
        await onPersistedPatch(profilePatch(result.config));
        onNotice("assistantThinkingSaved", { effort: plainEffort(next) });
      }
      await refreshStatus();
    } catch (cause) {
      if (mountedRef.current) onError(cause);
      await refreshStatus();
    } finally {
      if (mountedRef.current) setBusyEffort(false);
    }
  }
  const canList = currentOrigin !== null && (apiKeyConfigured || loopback);

  function choosePreset(id: string) {
    if (id === CUSTOM_PRESET) {
      setCustomProfile(profileId);
      return;
    }
    const next = presetById(id);
    if (!next) return;
    setCustomProfile(null);
    setAddressDraft(null);
    if (next.id === derivedPreset) return;
    // A model name belongs to one service; the new one's list offers its own.
    // Someone on a plan most likely has the next service's plan too.
    const endpoint = onPlan && next.plan ? next.plan : next;
    onChange({ ...latestConfig.current, assistantProvider: endpoint.provider, assistantBaseUrl: endpoint.baseUrl, assistantModel: endpoint.exampleModel ?? next.exampleModel ?? "" });
  }

  function chooseBilling(service: AssistantPreset, plan: boolean) {
    if (!service.plan || plan === onPlan) return;
    setAddressDraft(null);
    const endpoint = plan ? service.plan : service;
    // A plan may name its models differently; an example it documents replaces
    // the old one, and the plan's own example goes when leaving the plan.
    const leaving = plan ? service.exampleModel : service.plan.exampleModel;
    const model = endpoint.exampleModel
      ?? (modelName && modelName !== leaving ? config.assistantModel : service.exampleModel ?? "");
    onChange({ ...latestConfig.current, assistantProvider: endpoint.provider, assistantBaseUrl: endpoint.baseUrl, assistantModel: model });
  }

  useEffect(() => {
    if (!canList || !target) return;
    let cancelled = false;
    // Typing an address waits for a pause before the list is asked for.
    const timer = window.setTimeout(() => {
      setModelList({ key: listKey, state: "loading" });
      listProfileModels(target)
        .then((list) => { if (!cancelled && mountedRef.current) setModelList({ key: listKey, state: "ready", models: list.models }); })
        .catch((cause) => { if (!cancelled && mountedRef.current) setModelList({ key: listKey, state: "failed", failure: failureOf(cause) }); });
    }, 450);
    return () => { cancelled = true; window.clearTimeout(timer); };
    // The list depends on the address and key, not on every other setting.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canList, listKey, listTick]);

  const currentList = canList && modelList?.key === listKey ? modelList : null;
  const listedModels = currentList?.state === "ready" ? currentList.models : [];
  const currentTest = connection?.key === testKey ? connection : null;
  const testResultKey = currentTest?.state === "done" ? `${testKey}|${currentTest.report.ok}|${currentTest.report.failure?.kind ?? ""}` : "hint";

  async function testConnection() {
    if (!target) return;
    const generation = ++testGeneration.current;
    setConnection({ key: testKey, state: "running" });
    const next = await flushedTarget();
    if (!mountedRef.current || generation !== testGeneration.current) return;
    if (!next) {
      setConnection(null);
      return;
    }
    const key = `${listKeyFor(next.revision)}|${modelName}`;
    if (key !== testKey) setConnection({ key, state: "running" });
    // A quick reply can arrive before React renders the saved revision.
    const stillCurrent = () => currentTestKey.current === key || currentTestKey.current === testKey;
    let report: AssistantConnectionReport;
    try {
      report = await testProfileConnection(next);
    } catch (cause) {
      report = {
        reachable: null, fieldAccepted: null, signalObserved: false, toolResultSubmitted: false, toolExchangeVerified: false, baselineAccepted: null,
        ok: false, endpoint: currentOrigin ?? "", model: modelName, answeredModel: null, latencyMs: null, listed: null, tools: false,
        failure: failureOf(cause),
      };
    }
    if (mountedRef.current && generation === testGeneration.current) {
      setConnection(stillCurrent() ? { key, state: "done", report } : null);
    }
  }

  function failureText(failure: AssistantFailure): string {
    if (failure.kind === "unsupportedEffort") return t("shell:errors.assistant.unsupportedEffort");
    const known = i18n.exists(`shell:assistant.failures.${failure.kind}`);
    return t(known ? `shell:assistant.failures.${failure.kind}` : "shell:assistant.failures.unknown", {
      status: failure.status ?? "",
      style: t(`settings:assistant.providers.${config.assistantProvider}`),
    });
  }

  function saveApiKey(secret: string): Promise<boolean> {
    return keySave.run(async () => {
      setBusyKey(true);
      try {
        if (secret.trim() && keyDraft?.destination !== destination) return false;
        const next = await flushedTarget();
        if (!next) return false;
        const result = secret.trim()
          ? await saveProfileKey(next, currentOrigin ?? "", secret)
          : effectiveStatus?.legacyRecovery ? await clearLegacyKey() : await clearProfileKey(next);
        if (mountedRef.current) {
          setKeyDraft((draft) => draft === keyDraft && draft?.secret === secret ? null : draft);
          await onPersistedPatch(profilePatch(result.config));
        }
        await refreshStatus();
        if (!mountedRef.current) return true;
        if (secret.trim()) {
          onNotice("assistantKeySaved");
        } else {
          onNotice("assistantKeyCleared");
        }
        return true;
      } catch (cause) {
        if (mountedRef.current) onError(cause);
        return false;
      } finally {
        if (mountedRef.current) setBusyKey(false);
      }
    });
  }

  async function removeOldKey() {
    if (busyKey || !effectiveStatus?.retirementNeedsReview) return;
    const accepted = await confirm(t("shell:assistant.oldKey.confirm"), {
      confirmLabel: t("shell:assistant.oldKey.remove"),
      tone: "danger",
    });
    if (!accepted || !mountedRef.current) return;
    setBusyKey(true);
    try {
      await clearLegacyKey();
    } catch (cause) {
      if (mountedRef.current) onError(cause);
    } finally {
      if (mountedRef.current) {
        setStatusTick((tick) => tick + 1);
        setBusyKey(false);
      }
      await refreshStatus();
    }
  }

  async function confirmApiKey(expectedOrigin: string) {
    setBusyKey(true);
    try {
      if (!ref) return;
      const result = saved && !effectiveStatus?.legacyRecovery
        ? await updateProfile(saved, true)
        : await confirmLegacyKey(ref, expectedOrigin);
      if (mountedRef.current) await onPersistedPatch(profilePatch(result.config));
      await refreshStatus();
      if (mountedRef.current) onNotice("assistantKeySaved");
    } catch (cause) {
      await refreshStatus();
      if (mountedRef.current) onError(cause);
    } finally {
      if (mountedRef.current) setBusyKey(false);
    }
  }

  async function toggleMcp() {
    setBusyMcp(true);
    try {
      const next = mcp.running
        ? await command<McpStatus>("stop_mcp_server")
        : await command<McpStatus>("start_mcp_server", { port: config.assistantMcpPort });
      if (!mountedRef.current) return;
      setMcpOverride(next);
      if (lumen.managed) {
        void lumen.refreshStatus();
      } else {
        setLocalStatus((prev) => (prev ? { ...prev, mcp: next } : prev));
      }
      onNotice(next.running ? "mcpStarted" : "mcpStopped", { port: next.port });
    } catch (cause) {
      if (mountedRef.current) onError(cause);
    } finally {
      if (mountedRef.current) setBusyMcp(false);
    }
  }

  async function rotateToken() {
    setBusyMcp(true);
    try {
      const next = await command<McpStatus>("rotate_mcp_token");
      if (!mountedRef.current) return;
      setMcpOverride(next);
      if (lumen.managed) {
        void lumen.refreshStatus();
      } else {
        setLocalStatus((prev) => (prev ? { ...prev, mcp: next } : prev));
      }
      onNotice("mcpTokenRotated");
    } catch (cause) {
      if (mountedRef.current) onError(cause);
    } finally {
      if (mountedRef.current) setBusyMcp(false);
    }
  }

  async function copyMcpConfig() {
    try {
      const token = await command<string | null>("get_mcp_token");
      if (!token || !mcp.url) return;
      const snippet = JSON.stringify(
        {
          mcpServers: {
            "voxelight-lumen": {
              type: "http",
              url: mcp.url,
              headers: {
                Authorization: `Bearer ${token}`,
              },
            },
          },
        },
        null,
        2,
      );
      await navigator.clipboard.writeText(snippet);
      onNotice("mcpConfigCopied");
    } catch (cause) {
      onError(cause);
    }
  }

  const baseUrlPlaceholder = DEFAULT_BASE_URL[config.assistantProvider] ?? DEFAULT_BASE_URL.openai;
  const modelPlaceholder = preset?.exampleModel
    ? t("settings:assistant.modelExample", { model: preset.exampleModel })
    : t("settings:assistant.modelPlaceholder");
  const modelHint = !canList
    ? (currentOrigin === null ? null : t("settings:assistant.models.needKey"))
    : currentList === null || currentList.state === "loading"
      ? t("settings:assistant.models.loading")
      : currentList.state === "ready"
        ? (currentList.models.length ? t("settings:assistant.models.ready", { count: currentList.models.length }) : t("settings:assistant.models.empty"))
        // A service that answers chats but has no list (404, or not a list)
        // is not a wrong address: the test says whether the address works.
        : ["address", "invalidResponse", "badRequest"].includes(String(currentList.failure.kind))
          ? t("settings:assistant.models.unavailable")
          : t("settings:assistant.models.failed", { reason: failureText(currentList.failure) });
  const readOnlyCount = tools.filter((item) => item.tier === "readOnly").length;
  const controlledCount = tools.filter((item) => item.tier === "controlled").length;
  const lumenActive = ready && (!lumen.managed || lumen.configured);
  // The API key is component-local: it is not part of the shared settings draft,
  // so this section registers its own unsaved text with the leave guard. The
  // provider fields are in the draft, which the page itself guards and which
  // survives a section switch, so they must not make a switch ask.
  useLeaveGuard(apiKey.trim().length > 0, {
    save: async () => {
      const running = keySave.current();
      if (running) return (await running) ? { ok: true } : { ok: false };
      if (!apiKey.trim()) return { ok: true };
      return (await saveApiKey(apiKey)) ? { ok: true } : { ok: false };
    },
    discard: () => setKeyDraft(null),
    running: keySave.current,
  });

  return (
    <div className="vx-settings-section">
      <header className="vx-settings-section__header--status">
        <h2>{t("settings:section.assistant")}</h2>
        <p>{t("settings:assistant.description")}</p>
        <div className="vx-settings-section__actions" data-settings-target="assistant-status">
          {lumenActive ? (
            <>
              <Badge tone="success" className="vx-settings-ready">
                <StatusMark state="ok" size="sm" />
                {t("settings:assistant.ready")}
              </Badge>
              {onOpenAssistant ? (
                <Button variant="ghost" size="sm" icon={<Bot size={14} />} onClick={onOpenAssistant}>
                  {openAssistantLabel(t)}
                </Button>
              ) : null}
            </>
          ) : null}
        </div>
      </header>

      <LumenProfiles
        config={config}
        onPersistedPatch={onPersistedPatch}
        onError={onError}
        onNotice={onNotice}
        onStatusChanged={refreshStatus}
        effortLabel={plainEffort}
        statusTick={statusTick}
        keyPending={keyPending}
        beforeSwitch={keyPending ? requestKeyChange : undefined}
      />

      <section className="vx-settings-group">
        <h3>{t("settings:assistant.providerTitle")}</h3>
        <p>{t("settings:assistant.providerDescription")}</p>

        <div className="vx-settings-fields">
          <label data-settings-target="assistant-provider">
            {t("settings:assistant.vendor")}
            <Select
              aria-label={t("settings:assistant.vendor")}
              value={presetId}
              onChange={(id) => changeDestination(() => choosePreset(id))}
              options={[
                ...orderedPresets(i18n.resolvedLanguage ?? i18n.language).map((item) => ({
                  value: item.id,
                  label: t(`settings:assistant.vendors.${item.id}`),
                  metadata: item.local
                    ? t("settings:assistant.vendorLocal", { host: presetHost(item) })
                    : item.plan ? t("settings:assistant.vendorWithPlan", { host: presetHost(item), plan: item.plan.name }) : presetHost(item),
                  group: t(`settings:assistant.vendorGroups.${item.group}`),
                })),
                {
                  value: CUSTOM_PRESET, label: t("settings:assistant.vendors.custom"), metadata: t("settings:assistant.vendorCustom"),
                  group: t("settings:assistant.vendorGroups.other"),
                },
              ]}
            />
          </label>
          {preset?.plan ? (
            <div className="vx-settings-labelled" data-settings-target="assistant-billing">
              <span>{t("settings:assistant.billing")}</span>
              <Segmented
                semantic="toggle"
                label={t("settings:assistant.billing")}
                value={onPlan ? "plan" : "usage"}
                onChange={(value) => changeDestination(() => chooseBilling(preset, value === "plan"))}
                options={[
                  { value: "usage", label: t("settings:assistant.billingUsage") },
                  { value: "plan", label: preset.plan.name },
                ]}
              />
            </div>
          ) : null}
          {presetId === CUSTOM_PRESET ? (
            <label data-settings-target="assistant-api-style">
              {t("settings:assistant.provider")}
              <Select
                aria-label={t("settings:assistant.provider")}
                value={config.assistantProvider}
                onChange={(value) => changeDestination(() => onChange({ ...latestConfig.current, assistantProvider: value as AssistantProvider }))}
                options={[
                  { value: "openai", label: t("settings:assistant.providers.openai") },
                  { value: "anthropic", label: t("settings:assistant.providers.anthropic") },
                ]}
              />
            </label>
          ) : null}
        </div>
        {preset?.plan ? (
          <p className="vx-assistant-billing-hint">
            {onPlan ? t("settings:assistant.billingPlanHint", { plan: preset.plan.name }) : t("settings:assistant.billingUsageHint")}
          </p>
        ) : null}

        <label data-settings-target="assistant-base-url">
          {t("settings:assistant.baseUrl")}
          <input
            aria-label={t("settings:assistant.baseUrl")}
            value={addressDraft?.profileId === profileId ? addressDraft.value : shownAddress}
            placeholder={baseUrlPlaceholder}
            spellCheck={false}
            onFocus={() => setAddressDraft({ profileId, value: shownAddress })}
            onBlur={() => setAddressDraft(null)}
            onChange={(event) => {
              const value = event.target.value;
              changeDestination(() => {
                setAddressDraft({ profileId, value });
                onChange({ ...latestConfig.current, assistantBaseUrl: value });
              });
            }}
          />
        </label>
        <p>{t("settings:assistant.baseUrlHint")}</p>

        <div className="vx-settings-labelled" data-settings-target="assistant-api-key">
          <label htmlFor={apiKeyInputId}>{t("settings:assistant.apiKey")}</label>
          <span className="vx-settings-input-action">
            <input
              id={apiKeyInputId}
              aria-label={t("settings:assistant.apiKey")}
              type="password"
              autoComplete="off"
              disabled={loopback || !target || busyKey || keyProtected}
              value={apiKey}
              placeholder={
                apiKeyConfigured
                  ? t("settings:service.keyConfiguredPlaceholder")
                  : t("settings:assistant.apiKeyPlaceholder")
              }
              onChange={(event) => setKeyDraft({ destination, secret: event.target.value })}
            />
            <Button
              variant="secondary"
              icon={<KeyRound size={14} />}
              data-settings-target="assistant-save-key"
              loading={busyKey}
              disabled={!apiKey.trim() || loopback || !target || keyProtected}
              onClick={() => void saveApiKey(apiKey)}
            >
              {t("settings:service.saveKey")}
            </Button>
          </span>
        </div>
        <p>{t("settings:assistant.apiKeyHint")}</p>
        {unconfirmedEndpoint !== null ? (
          <Notice
            tone="warning"
            actions={
              <>
                <Button
                  variant="secondary"
                  size="sm"
                  data-settings-target="assistant-confirm-key"
                  disabled={busyKey || keyProtected || currentOrigin !== unconfirmedEndpoint}
                  onClick={() => void confirmApiKey(unconfirmedEndpoint)}
                >
                  {t("settings:assistant.apiKeyConfirm")}
                </Button>
                <Button variant="ghost" size="sm" data-settings-target="assistant-clear-key" disabled={busyKey || keyProtected} onClick={() => void saveApiKey("")}>
                  {t("settings:service.clearKey")}
                </Button>
              </>
            }
          >
            {t("settings:assistant.apiKeyUnconfirmed", { endpoint: unconfirmedEndpoint })}
          </Notice>
        ) : null}
        {effectiveStatus?.retirementNeedsReview ? (
          <p role="status">
            {t("shell:assistant.oldKey.review")}{" "}
            <Button variant="ghost" disabled={busyKey} onClick={() => void removeOldKey()}>
              {t("shell:assistant.oldKey.remove")}
            </Button>
          </p>
        ) : null}
        {apiKeyEndpoint !== null || apiKeyUnreadable ? (
          <p role="status">
            {apiKeyUnreadable
              ? t("settings:service.keyUnreadable")
              : apiKeyConfigured
                ? t("settings:service.configured")
                : t("settings:assistant.apiKeyElsewhere", { endpoint: apiKeyEndpoint })}{" "}
            <Button variant="ghost" data-settings-target="assistant-clear-key" disabled={busyKey || keyProtected} onClick={() => void saveApiKey("")}>
              {t("settings:service.clearKey")}
            </Button>
          </p>
        ) : null}

        <div className="vx-settings-labelled" data-settings-target="assistant-model">
          <label htmlFor={`${modelHintId}-input`}>{t("settings:assistant.model")}</label>
          <ModelPicker
            id={`${modelHintId}-input`}
            value={config.assistantModel}
            onChange={(value) => onChange({ ...config, assistantModel: value })}
            onCommit={onModelCommit}
            models={listedModels}
            label={t("settings:assistant.model")}
            listLabel={t("settings:assistant.modelList")}
            placeholder={modelPlaceholder}
            describedBy={modelHint ? modelHintId : undefined}
          />
        </div>
        {modelHint ? (
          <p id={modelHintId} className="vx-assistant-model-hint" role="status">
            <AnimatePresence mode="popLayout" initial={false}>
              <motion.span key={modelHint} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
                transition={{ duration: motionDuration(tier, "enter"), ease: [0.23, 1, 0.32, 1] }}>
                {modelHint}
              </motion.span>
            </AnimatePresence>
            {canList && currentList && currentList.state !== "loading" ? (
              <Button variant="ghost" size="sm" icon={<RefreshCw size={14} />} data-settings-target="assistant-model-refresh"
                onClick={() => setListTick((tick) => tick + 1)}>
                {currentList.state === "failed" ? t("settings:assistant.models.retry") : t("settings:assistant.models.refresh")}
              </Button>
            ) : null}
          </p>
        ) : null}

        {savedDefaultProfile(config) ? (
          <>
            <label data-settings-target="assistant-thinking" className="vx-assistant-effort">
              {t("settings:assistant.thinking.label")}
              <Select
                aria-label={t("settings:assistant.thinking.label")}
                value={allowedEfforts.includes(thinking) ? thinking : allowedEfforts[0]}
                disabled={effortPending || busyEffort || allowedEfforts.length < 2}
                onChange={(value) => void chooseEffort(value as Effort)}
                options={allowedEfforts.map((effort) => ({ value: effort, label: effortLabel(effort) }))}
              />
            </label>
            <p className="vx-assistant-model-hint">{thinkingHint}</p>
            {effectiveStatus?.notReadyReason === "unsupportedEffort" ? (
              <Notice
                tone="warning"
                title={t("settings:assistant.thinking.unsupported", { effort: plainEffort(thinking) })}
                actions={effectiveStatus.recoveryEffort ? (
                  <Button size="sm" variant="secondary" disabled={busyEffort}
                    onClick={() => void chooseEffort(effectiveStatus.recoveryEffort!)}>
                    {t("settings:assistant.thinking.useRecovery", { effort: plainEffort(effectiveStatus.recoveryEffort) })}
                  </Button>
                ) : undefined}
              />
            ) : null}
          </>
        ) : null}

        <div className="vx-assistant-test" data-settings-target="assistant-test">
          <Button
            variant="secondary"
            icon={<Activity size={14} />}
            loading={currentTest?.state === "running"}
            disabled={currentOrigin === null || !modelName || (!apiKeyConfigured && !loopback)}
            onClick={() => void testConnection()}
          >
            {currentTest?.state === "running" ? t("settings:assistant.test.running") : t("settings:assistant.test.button")}
          </Button>
          <div className="vx-assistant-test__result" role="status" aria-live="polite">
            <AnimatePresence mode="popLayout" initial={false}>
              <motion.div key={testResultKey} className="vx-assistant-test__line"
                initial={{ opacity: 0, y: tier === "full" ? 3 : 0 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }}
                transition={{ duration: motionDuration(tier, "enter"), ease: [0.23, 1, 0.32, 1] }}>
                {currentTest?.state === "done" && currentTest.report.ok ? (
                  <>
                    <span className="vx-assistant-test__mark"><StatusMark state="ok" /></span>
                    <span>
                      <strong>{t("settings:assistant.test.ok")}</strong>
                      <small>
                        {t("settings:assistant.test.okDetail", {
                          model: currentTest.report.answeredModel || currentTest.report.model,
                          ms: currentTest.report.latencyMs ?? 0,
                        })}
                        {currentTest.report.listed === false ? ` ${t("settings:assistant.test.notListed")}` : ""}
                      </small>
                    </span>
                  </>
                ) : currentTest?.state === "done" ? (
                  <>
                    <span className="vx-assistant-test__mark"><StatusMark state="error" /></span>
                    <span>
                      <strong>{currentTest.report.failure ? failureText(currentTest.report.failure) : t("shell:assistant.failures.unknown")}</strong>
                      {currentTest.report.failure?.message ? (
                        <small className="vx-assistant-test__said">{t("shell:assistant.failureSaid", { message: serviceWords(currentTest.report.failure.message) })}</small>
                      ) : null}
                    </span>
                  </>
                ) : (
                  <small>{t("settings:assistant.test.hint", { host: currentOrigin ?? shownAddress })}</small>
                )}
              </motion.div>
            </AnimatePresence>
            {currentTest?.state === "done" && currentTest.report.reachable !== undefined ? (
              <ConnectionChecks report={currentTest.report} thinking={thinking} busy={busyEffort}
                onUseAuto={() => void chooseEffort("auto")} />
            ) : null}
          </div>
        </div>

        <div className="vx-settings-labelled" data-settings-target="assistant-permission">
          <span>{t("settings:assistant.permission")}</span>
          <Segmented
            semantic="toggle"
            label={t("settings:assistant.permission")}
            value={config.assistantPermission}
            onChange={(value) => onChange({ ...config, assistantPermission: value as AssistantPermission })}
            options={[
              { value: "readOnly", label: t("settings:assistant.permissions.readOnly") },
              { value: "controlled", label: t("settings:assistant.permissions.controlled") },
              { value: "fullAccess", label: t("settings:assistant.permissions.fullAccess") },
            ]}
          />
        </div>
        <p>{t(`settings:assistant.permissionHints.${config.assistantPermission}`)}</p>
        {tools.length > 0 ? (
          <p>
            {t("settings:assistant.toolSummary", {
              total: tools.length,
              readOnly: readOnlyCount,
              controlled: controlledCount,
            })}
          </p>
        ) : null}

        <label className="vx-settings-check" data-settings-target="assistant-proactive">
          <input
            type="checkbox"
            aria-label={t("settings:assistant.proactive")}
            checked={config.assistantProactive}
            onChange={(event) => onChange({ ...config, assistantProactive: event.target.checked })}
          />
          <span>
            {t("settings:assistant.proactive")}
            <small>{t("settings:assistant.proactiveDescription")}</small>
          </span>
        </label>
      </section>

      <section className="vx-settings-group">
        <h3>{t("settings:assistant.mcpTitle")}</h3>
        <p>{t("settings:assistant.mcpDescription")}</p>

        <label data-settings-target="assistant-mcp-port">
          {t("settings:assistant.mcpPort")}
          <input
            aria-label={t("settings:assistant.mcpPort")}
            type="number"
            min={1024}
            max={65535}
            value={config.assistantMcpPort}
            onChange={(event) => {
              const parsed = Number(event.target.value);
              onChange({
                ...config,
                assistantMcpPort: Number.isFinite(parsed) ? Math.trunc(parsed) : config.assistantMcpPort,
              });
            }}
          />
          <SettingsFieldError target="assistant-mcp-port" />
        </label>

        {/* The status row holds only the state and its start or stop action, so both stay on one line;
            the running server's details and their actions sit in the well below. */}
        <div className="vx-mcp-server" data-testid="mcp-status-card">
          <div className="vx-mcp-status">
            <span className="vx-mcp-status__badge" role="status" data-running={mcp.running || undefined}>
              <span className="vx-status-pixel" aria-hidden="true" />
              <span>{mcp.running ? t("settings:assistant.mcpRunningShort") : t("settings:assistant.mcpStopped")}</span>
            </span>
            <div className="vx-action-row" data-settings-target="assistant-mcp-actions">
              <Button
                variant="secondary"
                data-settings-primary=""
                icon={mcp.running ? <Square size={14} /> : <Play size={14} />}
                loading={busyMcp}
                onClick={() => void toggleMcp()}
              >
                {mcp.running ? t("settings:assistant.mcpStop") : t("settings:assistant.mcpStart")}
              </Button>
            </div>
          </div>

          {mcp.running ? (
            <div className="vx-mcp-details">
              {mcp.url || mcp.tokenMasked ? (
                <dl>
                  {mcp.url ? (
                    <div>
                      <dt>{t("settings:assistant.mcpEndpoint")}</dt>
                      <dd><code>{mcp.url}</code></dd>
                    </div>
                  ) : null}
                  {mcp.tokenMasked ? (
                    <div>
                      <dt>{t("settings:assistant.mcpToken")}</dt>
                      <dd><code>{mcp.tokenMasked}</code></dd>
                    </div>
                  ) : null}
                </dl>
              ) : null}
              <div className="vx-action-row">
                <Button
                  variant="secondary"
                  icon={<Copy size={14} />}
                  data-settings-target="assistant-mcp-copy"
                  disabled={busyMcp}
                  onClick={() => void copyMcpConfig()}
                >
                  {t("settings:assistant.mcpCopyConfig")}
                </Button>
                <Button
                  variant="ghost"
                  icon={<RefreshCw size={14} />}
                  data-settings-target="assistant-mcp-rotate"
                  disabled={busyMcp}
                  onClick={() => void rotateToken()}
                >
                  {t("settings:assistant.mcpRotateToken")}
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      </section>
    </div>
  );
}
