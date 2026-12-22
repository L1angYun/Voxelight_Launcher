import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { patchedLwjglFailure } from "../../features/lwjgl/patchedLwjglNotice";
import { onProfileTested } from "../../lib/assistantCommands";
import { assistantTarget } from "../../lib/assistantTarget";
import { command, desktop } from "../../lib/launcher";
import { useLauncher } from "./LauncherProvider";
import type { AssistantStatus } from "../../lib/assistantTypes";

export interface LumenWakeRequest {
  id: number;
  reason?: string;
  prompt?: string;
  autoSend?: boolean;
  instanceId?: string;
  instanceName?: string;
  /** From the exit notice, never inferred from the prompt or current selection. */
  crashInstanceId?: string;
}

export interface LumenContextValue {
  /** True inside LumenProvider; false in standalone unit tests without a provider. */
  managed: boolean;
  /** True only once the user has configured Lumen (model + API key or local loopback endpoint). */
  configured: boolean;
  proactive: boolean;
  status: AssistantStatus | null;
  /** The selected instance, only while the saved and active write permissions agree. */
  writableInstanceId?: string;
  open: boolean;
  wakeRequest: LumenWakeRequest | null;
  /** Settings owns the credential and its leave prompt, even when chat initiates a switch. */
  profileSwitchGuard?: RefObject<(() => Promise<boolean>) | null>;
  refreshStatus: () => Promise<AssistantStatus | null>;
  openLumen: (request?: Omit<LumenWakeRequest, "id">) => void;
  closeLumen: () => void;
  consumeWakeRequest: () => void;
}

const inactiveContext: LumenContextValue = {
  managed: false,
  configured: false,
  proactive: false,
  status: null,
  open: false,
  wakeRequest: null,
  refreshStatus: async () => null,
  openLumen: () => {},
  closeLumen: () => {},
  consumeWakeRequest: () => {},
};

const LumenContext = createContext<LumenContextValue>(inactiveContext);

/** The launcher already named this crash's cause to the player; Lumen starts from it. */
function withKnownCause(prompt: string, hint: unknown, patchedLwjgl: unknown, t: TFunction): string {
  if (patchedLwjgl && typeof patchedLwjgl === "object") {
    const kept = (patchedLwjgl as { persisted?: unknown }).persisted === true;
    return `${prompt} ${t(kept ? "shell:assistant.wake.knownCause.patchedLwjglKept" : "shell:assistant.wake.knownCause.patchedLwjglNotKept")}`;
  }
  if (hint === "graphicsLibraryRace") return `${prompt} ${t("shell:assistant.wake.knownCause.graphicsLibraryRace")}`;
  return prompt;
}

export function LumenProvider({ children }: { children: ReactNode }) {
  const { t } = useTranslation();
  const { bootstrapped, config, notice, data, selectedInstance } = useLauncher();
  const [status, setStatus] = useState<AssistantStatus | null>(null);
  const [configured, setConfigured] = useState(false);
  const [open, setOpen] = useState(false);
  const [wakes, setWakes] = useState<LumenWakeRequest[]>([]);
  const wakeRequest = wakes[0] ?? null;
  const wakeCounter = useRef(0);
  const profileSwitchGuard = useRef<(() => Promise<boolean>) | null>(null);
  const refreshGen = useRef(0);
  const lastNotice = useRef(notice);

  const refreshStatus = useCallback(async (): Promise<AssistantStatus | null> => {
    const gen = ++refreshGen.current;
    if (!desktop) {
      setConfigured(false);
      setStatus(null);
      setOpen(false);
      setWakes([]);
      return null;
    }
    try {
      const next = await command<AssistantStatus>("get_assistant_status");
      if (gen !== refreshGen.current) return null;
      setStatus(next);
      const available = Boolean(next?.ready || next?.notReadyReason === "unsupportedEffort");
      setConfigured(available);
      if (!available) setOpen(false);
      if (!next?.ready) setWakes([]);
      return next;
    } catch {
      if (gen !== refreshGen.current) return null;
      // Preserve the mounted deck and service identity, never stale send permission.
      setStatus(previous => previous && { ...previous, ready: false });
      setWakes([]);
      return null;
    }
  }, []);

  useEffect(() => {
    if (!bootstrapped) return;
    void refreshStatus();
  }, [
    bootstrapped,
    config.assistantProvider,
    config.assistantBaseUrl,
    config.assistantModel,
    config.assistantPermission,
    config.assistantProactive,
    refreshStatus,
  ]);

  useEffect(() => onProfileTested(refreshStatus), [refreshStatus]);

  const proactive = Boolean(status?.ready && status?.proactive);
  const profiles = config.assistant;
  const currentService = !profiles || (profiles.defaultProfileId === status?.profileId
    && profiles.profiles.some((profile) => profile.id === status.profileId && profile.revision === status.revision));
  const writableInstanceId = currentService && status?.ready && status.permission === config.assistantPermission
    && (status.permission === "controlled" || status.permission === "fullAccess")
    ? selectedInstance?.id : undefined;

  const openLumen = useCallback(
    (request?: Omit<LumenWakeRequest, "id">) => {
      if (!configured) return;
      if (request && (request.prompt || request.reason)) {
        wakeCounter.current += 1;
        const next = { id: wakeCounter.current, ...request };
        setWakes(queue => [...queue, next]);
      }
      setOpen(true);
    },
    [configured],
  );

  const closeLumen = useCallback(() => {
    setOpen(false);
    setWakes([]);
  }, []);

  const consumeWakeRequest = useCallback(() => {
    setWakes(queue => queue[0]?.id === wakeRequest?.id ? queue.slice(1) : queue);
  }, [wakeRequest]);

  // The controller decides whether an exit needs attention or another start.
  // Changing preferences must never send a prompt for an old notice.
  useEffect(() => {
    if (lastNotice.current === notice) return;
    lastNotice.current = notice;
    if (!configured || !proactive || !desktop || notice?.kind !== "error") return;
    if (notice.code !== "game.crashed" && notice.code !== "game.exited") return;
    const { code: exitCode, instanceId, name, requestedStop, hint, patchedLwjgl } = notice.params ?? {};
    if (requestedStop || exitCode === 0 || (typeof exitCode !== "number" && !patchedLwjglFailure(notice))) return;
    const code = typeof exitCode === "number" ? exitCode : "—";
    if (document.querySelector("dialog[open]:not(.vx-assistant-dialog), .vx-tour[data-present='true']")) return;
    const instance = data.instances.find((item) => item.id === instanceId);
    const crashInstanceId = typeof instanceId === "string" ? instanceId : undefined;
    const target = instance?.name ?? (typeof name === "string" ? name : "Minecraft");
    openLumen({
      reason: t("shell:assistant.wake.crashReason", { target, code }),
      crashInstanceId,
      instanceId: crashInstanceId,
      instanceName: target,
      prompt: withKnownCause(t("shell:assistant.wake.crashPrompt", { target: assistantTarget(crashInstanceId), code }), hint, patchedLwjgl, t),
      autoSend: true,
    });
  }, [notice, configured, proactive, data.instances, openLumen, t]);

  const value = useMemo<LumenContextValue>(
    () => ({
      managed: true,
      configured,
      proactive,
      status,
      writableInstanceId,
      open: configured && open,
      wakeRequest,
      profileSwitchGuard,
      refreshStatus,
      openLumen,
      closeLumen,
      consumeWakeRequest,
    }),
    [configured, proactive, status, writableInstanceId, open, wakeRequest, refreshStatus, openLumen, closeLumen, consumeWakeRequest],
  );

  return <LumenContext.Provider value={value}>{children}</LumenContext.Provider>;
}

export function useLumen(): LumenContextValue {
  return useContext(LumenContext);
}
