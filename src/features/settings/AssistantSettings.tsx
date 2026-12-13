import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Bot, Copy, KeyRound, Play, RefreshCw, Square } from "lucide-react";
import { command } from "../../lib/launcher";
import { useLeaveGuard, useSharedSave } from "../../app/leaveGuard";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { Notice } from "../../components/ui/Notice";
import { Select } from "../../components/ui/Select";
import { Segmented } from "../../components/ui/Segmented";
import { StatusMark } from "../../components/ui/StatusMark";
import { useToast } from "../../components/ui/ToastProvider";
import { useLumen } from "../../app/controller/LumenProvider";
import type { AssistantPermission, AssistantProvider, AssistantStatus, McpStatus } from "../../lib/assistantTypes";
import { SettingsFieldError } from "./FieldFeedback";
import { openAssistantLabel } from "./settingsIndex";
import type { SettingsSectionProps } from "./types";

const DEFAULT_BASE_URL: Record<AssistantProvider, string> = {
  openai: "https://api.openai.com/v1",
  anthropic: "https://api.anthropic.com",
};

/** The origin an API address sends the key to; null for text that is not an address yet. */
function endpointOrigin(provider: AssistantProvider, baseUrl: string): string | null {
  try {
    return new URL(baseUrl.trim() || DEFAULT_BASE_URL[provider] || DEFAULT_BASE_URL.openai).origin;
  } catch {
    return null;
  }
}

export function AssistantSettings({
  config,
  onChange,
  onError,
  onNotice,
  onOpenAssistant,
}: SettingsSectionProps & { onOpenAssistant?: () => void }) {
  const { t } = useTranslation();
  const lumen = useLumen();
  const { dismiss } = useToast();
  const apiKeyInputId = useId();
  const [apiKey, setApiKey] = useState("");
  const [localStatus, setLocalStatus] = useState<AssistantStatus | null>(null);
  const [mcpOverride, setMcpOverride] = useState<McpStatus | null>(null);
  const [busyKey, setBusyKey] = useState(false);
  const [busyMcp, setBusyMcp] = useState(false);
  const mountedRef = useRef(true);
  const loadGenRef = useRef(0);
  const keySave = useSharedSave<boolean>();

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

  const effectiveStatus = lumen.managed ? lumen.status : localStatus;
  // A saved key belongs to one address. The address on screen may not be saved
  // yet, so it is compared here and not through the saved settings' status.
  const apiKeyEndpoint = effectiveStatus?.apiKeyEndpoint ?? null;
  const apiKeyUnreadable = effectiveStatus?.apiKeyUnreadable;
  const currentOrigin = endpointOrigin(config.assistantProvider, config.assistantBaseUrl);
  const apiKeyConfigured = apiKeyEndpoint !== null && currentOrigin === apiKeyEndpoint;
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

  function saveApiKey(secret: string): Promise<boolean> {
    return keySave.run(async () => {
      setBusyKey(true);
      try {
        await command<boolean>("set_assistant_api_key", {
          secret,
          provider: config.assistantProvider,
          baseUrl: config.assistantBaseUrl,
        });
        await refreshStatus();
        if (!mountedRef.current) return true;
        if (secret.trim()) {
          // A newer key may have been typed while this one was being saved.
          setApiKey((typed) => typed === secret ? "" : typed);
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

  async function confirmApiKey(expectedOrigin: string) {
    setBusyKey(true);
    try {
      const next = await command<AssistantStatus>("confirm_assistant_api_key", { expectedOrigin });
      if (lumen.managed) {
        await lumen.refreshStatus();
      } else if (mountedRef.current) {
        loadGenRef.current += 1;
        setLocalStatus(next);
      }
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
    discard: () => setApiKey(""),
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

      <section className="vx-settings-group">
        <h3>{t("settings:assistant.providerTitle")}</h3>
        <p>{t("settings:assistant.providerDescription")}</p>

        <div className="vx-settings-fields">
          <label data-settings-target="assistant-provider">
            {t("settings:assistant.provider")}
            <Select
              aria-label={t("settings:assistant.provider")}
              value={config.assistantProvider}
              onChange={(value) => onChange({ ...config, assistantProvider: value as AssistantProvider })}
              options={[
                { value: "openai", label: t("settings:assistant.providers.openai") },
                { value: "anthropic", label: t("settings:assistant.providers.anthropic") },
              ]}
            />
          </label>
          <label data-settings-target="assistant-model">
            {t("settings:assistant.model")}
            <input
              aria-label={t("settings:assistant.model")}
              value={config.assistantModel}
              placeholder={t("settings:assistant.modelPlaceholder")}
              onChange={(event) => onChange({ ...config, assistantModel: event.target.value })}
            />
          </label>
        </div>

        <label data-settings-target="assistant-base-url">
          {t("settings:assistant.baseUrl")}
          <input
            aria-label={t("settings:assistant.baseUrl")}
            value={config.assistantBaseUrl}
            placeholder={baseUrlPlaceholder}
            onChange={(event) => onChange({ ...config, assistantBaseUrl: event.target.value })}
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
              value={apiKey}
              placeholder={
                apiKeyConfigured
                  ? t("settings:service.keyConfiguredPlaceholder")
                  : t("settings:assistant.apiKeyPlaceholder")
              }
              onChange={(event) => setApiKey(event.target.value)}
            />
            <Button
              variant="secondary"
              icon={<KeyRound size={14} />}
              data-settings-target="assistant-save-key"
              loading={busyKey}
              disabled={!apiKey.trim()}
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
                  disabled={busyKey || currentOrigin !== unconfirmedEndpoint}
                  onClick={() => void confirmApiKey(unconfirmedEndpoint)}
                >
                  {t("settings:assistant.apiKeyConfirm")}
                </Button>
                <Button variant="ghost" size="sm" data-settings-target="assistant-clear-key" disabled={busyKey} onClick={() => void saveApiKey("")}>
                  {t("settings:service.clearKey")}
                </Button>
              </>
            }
          >
            {t("settings:assistant.apiKeyUnconfirmed", { endpoint: unconfirmedEndpoint })}
          </Notice>
        ) : null}
        {apiKeyEndpoint !== null || apiKeyUnreadable ? (
          <p role="status">
            {apiKeyUnreadable
              ? t("settings:service.keyUnreadable")
              : apiKeyConfigured
                ? t("settings:service.configured")
                : t("settings:assistant.apiKeyElsewhere", { endpoint: apiKeyEndpoint })}{" "}
            <Button variant="ghost" data-settings-target="assistant-clear-key" disabled={busyKey} onClick={() => void saveApiKey("")}>
              {t("settings:service.clearKey")}
            </Button>
          </p>
        ) : null}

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
