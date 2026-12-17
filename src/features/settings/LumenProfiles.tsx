import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, PenLine, Plus, Trash2 } from "lucide-react";
import { Button } from "../../components/ui/Button";
import { ChoiceCard, ChoiceGroup } from "../../components/ui/ChoiceCard";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Dialog } from "../../components/ui/Dialog";
import { Notice } from "../../components/ui/Notice";
import { StatusMark } from "../../components/ui/StatusMark";
import {
  createProfile, deleteProfile, duplicateProfile, listProfiles, renameProfile, setDefaultProfile,
} from "../../lib/assistantCommands";
import type { AssistantConfigV2, Effort, ModelProfile, ProfileList, ProfileStatus } from "../../lib/assistantTypes";
import type { Config } from "../../lib/launcher";

/** The flat service fields an older launcher reads mirror the default profile.
    A profile change updates them together with it, so a later Settings save
    cannot write the previous service over the new default. */
export function profilePatch(next: AssistantConfigV2 | null | undefined): Partial<Config> {
  if (!next) return {};
  const profile = next.profiles.find((item) => item.id === next.defaultProfileId);
  if (!profile) return { assistant: next };
  return {
    assistant: next,
    assistantProvider: profile.route.style,
    assistantBaseUrl: profile.route.baseUrl,
    assistantModel: profile.model,
  };
}

/** The default profile, as last saved. */
export function savedDefaultProfile(config: Config): ModelProfile | undefined {
  return config.assistant?.profiles.find((item) => item.id === config.assistant?.defaultProfileId);
}

/** Whether the service fields on screen hold an edit the page has not saved yet. */
export function draftPending(config: Config): boolean {
  const profile = savedDefaultProfile(config);
  if (!profile) return false;
  return profile.route.style !== config.assistantProvider
    || profile.route.baseUrl !== config.assistantBaseUrl
    || profile.model !== config.assistantModel;
}

const MAX_NAME = 80;

function hostOf(baseUrl: string): string {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl;
  }
}

type NameRequest = { mode: "create" | "rename" | "duplicate"; profile?: ModelProfile; initial: string };

function NameDialog({ request, busy, onSubmit, onClose }: {
  request: NameRequest; busy: boolean; onSubmit: (name: string) => void; onClose: () => void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState(request.initial);
  const inputId = useId();
  const trimmed = name.trim();
  const valid = trimmed.length > 0 && [...trimmed].length <= MAX_NAME;
  const titleKey = request.mode === "create" ? "newTitle" : request.mode === "rename" ? "renameTitle" : "duplicateTitle";
  const submitKey = request.mode === "rename" ? "save" : "create";
  return (
    <Dialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title={t(`settings:assistant.profiles.${titleKey}`)}
      closeLabel={t("common:a11y.closeDialog")}
      className="vx-lumen-profile-name"
      footer={(
        <>
          <Button variant="ghost" onClick={onClose}>{t("common:actions.cancel")}</Button>
          <Button variant="primary" loading={busy} disabled={!valid} onClick={() => onSubmit(trimmed)}>
            {t(`settings:assistant.profiles.${submitKey}`)}
          </Button>
        </>
      )}
    >
      <label className="vx-lumen-profile-name__field" htmlFor={inputId}>
        {t("settings:assistant.profiles.nameLabel")}
        <input
          id={inputId}
          autoFocus
          value={name}
          maxLength={MAX_NAME}
          spellCheck={false}
          onChange={(event) => setName(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && valid && !busy) {
              event.preventDefault();
              onSubmit(trimmed);
            }
          }}
        />
      </label>
      {request.mode === "duplicate" ? <p>{t("settings:assistant.profiles.duplicateHint")}</p> : null}
    </Dialog>
  );
}

/** The service, model and thinking a profile uses, and whether it is ready. */
export function LumenProfiles({
  config,
  onPersistedPatch,
  onError,
  onNotice,
  onStatusChanged,
  effortLabel,
  beforeSwitch,
  keyPending,
  statusTick,
}: {
  config: Config;
  onPersistedPatch: (patch: Partial<Config>) => Promise<void>;
  onError: (cause: unknown) => void;
  onNotice: (code: string, params?: Record<string, unknown>) => void;
  onStatusChanged: () => Promise<unknown>;
  effortLabel: (effort: Effort) => string;
  beforeSwitch?: () => Promise<boolean>;
  keyPending?: boolean;
  statusTick?: number;
}) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const headingId = useId();
  const [list, setList] = useState<ProfileList | null>(null);
  const [busy, setBusy] = useState(false);
  const [naming, setNaming] = useState<NameRequest | null>(null);
  const mountedRef = useRef(true);
  const loadRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const saved = config.assistant;
  // Any saved change to a profile gives it a new revision: read the statuses again.
  const savedKey = saved
    ? `${saved.defaultProfileId}|${saved.needsDefaultConfirmation ? 1 : 0}|${saved.profiles.map((p) => `${p.id}:${p.revision}`).join(",")}`
    : "";

  const reload = useCallback(async () => {
    const gen = ++loadRef.current;
    try {
      const next = await listProfiles();
      if (mountedRef.current && gen === loadRef.current) setList(next);
    } catch (cause) {
      if (mountedRef.current && gen === loadRef.current) onError(cause);
    }
  }, [onError]);

  useEffect(() => {
    if (savedKey) void reload();
  }, [reload, savedKey, statusTick]);

  if (!saved) return null;
  const profiles = list?.config.profiles ?? saved.profiles;
  const statuses = new Map<string, ProfileStatus>((list?.statuses ?? []).map((status) => [status.id, status]));
  const defaultId = list?.config.defaultProfileId ?? saved.defaultProfileId;
  const needsChoice = Boolean(list?.config.needsDefaultConfirmation ?? saved.needsDefaultConfirmation);
  // Which profile held the saved choice and which one an older version wrote.
  const choice = needsChoice ? list?.defaultConfirmation : null;
  const choiceTag = (id: string) => choice?.saved?.id === id || choice?.candidates.some((item) => item.id === id)
    ? t("settings:assistant.profiles.savedChoice")
    : choice?.recovered.id === id ? t("settings:assistant.profiles.recoveredChoice") : null;
  const current = profiles.find((p) => p.id === defaultId);
  const pending = draftPending(config);
  const locked = busy || pending;

  async function run(action: () => Promise<ProfileList>, notice?: string, params?: Record<string, unknown>): Promise<boolean> {
    setBusy(true);
    loadRef.current += 1;
    try {
      const result = await action();
      if (!mountedRef.current) return true;
      setList(result);
      // The change is committed; reading the list again retries a cleanup a
      // scanner held up.
      if (result.cleanupPending) void reload();
      await onPersistedPatch(profilePatch(result.config));
      await onStatusChanged();
      if (notice && mountedRef.current) onNotice(notice, params);
      return true;
    } catch (cause) {
      if (mountedRef.current) {
        onError(cause);
        void reload();
      }
      return false;
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function choose(id: string) {
    const profile = profiles.find((p) => p.id === id);
    // A list that greys out for every save would flicker; a choice made while
    // a change is being saved is ignored instead.
    if (!profile || locked || (id === defaultId && !needsChoice)) return;
    if (beforeSwitch && !await beforeSwitch()) return;
    void run(() => setDefaultProfile(profile), "assistantProfileSelected", { name: profile.name });
  }

  async function submitName(name: string) {
    if (!naming) return;
    const { mode, profile } = naming;
    const ok = mode === "create"
      ? await run(() => createProfile(name), "assistantProfileCreated", { name })
      : mode === "rename" && profile
        ? await run(() => renameProfile(profile, name), "assistantProfileRenamed", { name })
        : profile
          ? await run(() => duplicateProfile(profile, name), "assistantProfileCreated", { name })
          : false;
    if (ok && mountedRef.current) setNaming(null);
  }

  async function remove() {
    if (!current || profiles.length < 2) return;
    const next = profiles.find((p) => p.id !== current.id)!;
    const message = [
      t("settings:assistant.profiles.deleteConfirm", { name: current.name }),
      t("settings:assistant.profiles.deleteNext", { name: next.name }),
    ].join("\n\n");
    const accepted = await confirm(message, {
      title: t("settings:assistant.profiles.deleteTitle"),
      confirmLabel: t("settings:assistant.profiles.delete"),
      tone: "danger",
    });
    if (!accepted) return;
    await run(() => deleteProfile(current, next.id), "assistantProfileDeleted", { name: current.name });
  }

  function statusFor(profile: ModelProfile) {
    const status = statuses.get(profile.id);
    if (!status) return <StatusMark state="busy" size="sm" label={t("common:status.loading")} />;
    if (status.ready && !needsChoice) {
      return <StatusMark state="ok" size="sm" label={t("settings:assistant.profiles.state.ready")} />;
    }
    const reason = needsChoice ? "confirmDefault" : status.notReadyReason ?? "keyMissing";
    return <StatusMark state="warning" size="sm" label={t(`settings:assistant.profiles.state.${reason}`)} />;
  }

  return (
    <section className="vx-settings-group vx-lumen-profiles" data-settings-target="assistant-profiles">
      <h3 id={headingId}>{t("settings:assistant.profiles.title")}</h3>
      <p>{t("settings:assistant.profiles.description")}</p>
      {needsChoice ? (
        <Notice tone="warning" title={t("settings:assistant.profiles.confirmTitle")}>
          {t("settings:assistant.profiles.confirmBody")}
        </Notice>
      ) : null}
      <ChoiceGroup
        className="vx-lumen-profiles__list"
        labelledBy={headingId}
        orientation="vertical"
        value={needsChoice ? "" : defaultId}
        onChange={choose}
      >
        {profiles.map((profile) => (
          <ChoiceCard
            key={profile.id}
            value={profile.id}
            title={profile.name}
            badge={statusFor(profile)}
            description={(
              <span className="vx-lumen-profiles__meta">
                {choiceTag(profile.id) ? <span className="vx-lumen-profiles__tag">{choiceTag(profile.id)}</span> : null}
                <span>{hostOf(profile.route.baseUrl)}</span>
                <span>{profile.model || t("settings:assistant.profiles.noModel")}</span>
                {profile.thinking !== "auto" ? (
                  <span>{t("settings:assistant.profiles.thinking", { effort: effortLabel(profile.thinking) })}</span>
                ) : null}
              </span>
            )}
          />
        ))}
      </ChoiceGroup>
      <div className="vx-action-row vx-lumen-profiles__actions">
        <Button size="sm" variant="secondary" icon={<Plus size={14} />} disabled={locked}
          onClick={() => setNaming({ mode: "create", initial: t("settings:assistant.profiles.defaultName", { count: profiles.length + 1 }) })}>
          {t("settings:assistant.profiles.new")}
        </Button>
        <Button size="sm" variant="ghost" icon={<Copy size={14} />} disabled={locked || !current || needsChoice}
          onClick={() => current && setNaming({ mode: "duplicate", profile: current, initial: t("settings:assistant.profiles.copyName", { name: current.name }) })}>
          {t("settings:assistant.profiles.duplicate")}
        </Button>
        <Button size="sm" variant="ghost" icon={<PenLine size={14} />} disabled={locked || !current || needsChoice}
          onClick={() => current && setNaming({ mode: "rename", profile: current, initial: current.name })}>
          {t("settings:assistant.profiles.rename")}
        </Button>
        <Button size="sm" variant="ghost" icon={<Trash2 size={14} />} disabled={locked || keyPending || !current || needsChoice || profiles.length < 2 || current.id === list?.retirementProfileId}
          onClick={() => void remove()}>
          {t("settings:assistant.profiles.delete")}
        </Button>
      </div>
      {naming ? (
        <NameDialog key={`${naming.mode}-${naming.profile?.id ?? "new"}`} request={naming} busy={busy}
          onSubmit={(name) => void submitName(name)} onClose={() => setNaming(null)} />
      ) : null}
    </section>
  );
}
