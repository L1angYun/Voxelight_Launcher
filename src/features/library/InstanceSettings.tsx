import { useEffect, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { pickLauncherPath } from "../../lib/nativePaths";
import { command, type Instance } from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import { focusIsLost } from "../../lib/useHeldFocus";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Dialog } from "../../components/ui/Dialog";
import { Field } from "../../components/ui/Field";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { Segmented } from "../../components/ui/Segmented";
import { Select } from "../../components/ui/Select";
import { StatusMark } from "../../components/ui/StatusMark";
import { useToast } from "../../components/ui/ToastProvider";
import { MemoryOverviewHint } from "../../components/MemoryOverviewHint";
import { InstanceIcon } from "../../components/InstanceIcon";
import { OptifineManualHint } from "./OptifineManualHint";
import { defaultLoaderVersion } from "../../lib/loaderTypes";
import type { Loader, LoaderResult, LoaderVersion } from "./types";
import { errorText, loaderDisplayName } from "./utils";
import { useInstanceDiscardCheck } from "./instanceDiscardGuard";
import { instanceOverrides } from "./instanceOverrides";
import { useLeaveGuard, useSharedSave } from "../../app/leaveGuard";

function normalizeLoader(value?: string): Loader {
  const lower = (value ?? "").trim().toLowerCase();
  if (lower === "fabric" || lower === "quilt" || lower === "forge" || lower === "neoforge" || lower === "optifine") return lower;
  return "vanilla";
}

type MemoryMode = "inherit" | "auto" | "manual";

const fromInstance = (row: Instance): MemoryMode => row.memoryMode === "auto"
  ? "auto"
  : row.memoryMode === "manual" || row.maxMemoryMb != null || row.minMemoryMb != null ? "manual" : "inherit";

/** The saved values of the instance as the form holds them, for reset and the unsaved-changes check. */
const formOf = (row: Instance) => ({
  name: row.name,
  category: row.category,
  notes: row.notes,
  iconPath: row.iconPath ?? "",
  memoryMode: fromInstance(row),
  maxMemoryMb: row.maxMemoryMb?.toString() ?? "",
  minMemoryMb: row.minMemoryMb?.toString() ?? "",
  javaPath: row.javaPath ?? "",
  jvmArguments: row.jvmArguments ?? "",
  gameProxyMode: row.gameProxyMode ?? "default",
  screenWidth: row.screenWidth?.toString() ?? "",
  screenHeight: row.screenHeight?.toString() ?? "",
});

type InstanceForm = ReturnType<typeof formOf>;

/** What a save stored, until the list is read again and brings a new object for
    the instance. That can take a moment or fail, and a form opened meanwhile
    must not offer the old values, or its next save writes them back. */
const storedSince = new WeakMap<Instance, InstanceForm>();
const currentForm = (instance: Instance) => storedSince.get(instance) ?? formOf(instance);

/** Take the newly saved values for the fields nobody edited since `base`, and keep the edits. */
function mergeForm(draft: InstanceForm, base: InstanceForm, saved: InstanceForm): InstanceForm {
  const keys = Object.keys(saved) as (keyof InstanceForm)[];
  return Object.fromEntries(keys.map((key) => [key, draft[key] === base[key] ? saved[key] : draft[key]])) as InstanceForm;
}

export function InstanceSettings({
  instance,
  running = false,
  onChanged,
  onOpenSettings,
  onRequestBackup,
  onBackupsChanged,
  onRequestDelete,
}: {
  instance: Instance;
  running?: boolean;
  onChanged: () => Promise<void>;
  onBrowseContent?: () => void;
  onOpenSettings?: () => void;
  onRequestBackup?: () => void;
  onBackupsChanged?: () => Promise<void>;
  onRequestDelete?: () => void;
}) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const toast = useToast();
  const { run, busy, config } = useLauncher();
  const currentLoader = normalizeLoader(instance.loader);
  const [form, setForm] = useState(() => currentForm(instance));
  // The values the draft is compared with: what the instance held when it was
  // last read, or what a save that just succeeded stored.
  const [base, setBase] = useState(form);
  const { name, category, notes, iconPath, memoryMode, maxMemoryMb, minMemoryMb, javaPath, jvmArguments, gameProxyMode, screenWidth, screenHeight } = form;
  // The fields edited while a save runs. When it is done they keep their edit;
  // the others take what was stored, also the ones discarded in the meantime.
  const editedSince = useRef(new Set<keyof InstanceForm>());
  const edit = (changes: Partial<InstanceForm>) => {
    for (const key of Object.keys(changes) as (keyof InstanceForm)[]) editedSince.current.add(key);
    setForm((current) => ({ ...current, ...changes }));
  };
  const [iconPreview, setIconPreview] = useState<{ path: string; src: string } | null>(null);
  const [saveError, setSaveError] = useState("");
  const [isolationOpen, setIsolationOpen] = useState(false);
  const [loaderOpen, setLoaderOpen] = useState(false);

  const [baseGameVersion, setBaseGameVersion] = useState(currentLoader === "vanilla" ? instance.versionId : "");
  const [targetLoader, setTargetLoader] = useState<Loader>(currentLoader);
  const [loaderVersions, setLoaderVersions] = useState<LoaderVersion[]>([]);
  const [targetLoaderVersion, setTargetLoaderVersion] = useState(instance.loaderVersion ?? "");
  const [loaderLoading, setLoaderLoading] = useState(false);
  const [loaderFailed, setLoaderFailed] = useState(false);
  const [loaderAttempt, retryLoader] = useState(0);
  const loaderGen = useRef(0);
  const formRef = useRef<HTMLFormElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const saving = useSharedSave<boolean>();
  const [savePending, setSavePending] = useState(false);

  // Every reload brings a new object for the same instance (a launch, a save,
  // an isolation change). Only the fields without edits follow it.
  const [loaded, setLoaded] = useState(instance);
  if (loaded !== instance) {
    setLoaded(instance);
    const saved = currentForm(instance);
    const same = loaded.id === instance.id;
    setForm(same ? mergeForm(form, base, saved) : saved);
    setBase(saved);
    if (!same) {
      setSaveError("");
      setIconPreview(null);
      setIsolationOpen(false);
    }
    if (!same || loaded.loader !== instance.loader || loaded.loaderVersion !== instance.loaderVersion) {
      setTargetLoader(normalizeLoader(instance.loader));
      setTargetLoaderVersion(instance.loaderVersion ?? "");
      setLoaderOpen(false);
    }
  }

  const dirty = (Object.keys(base) as (keyof InstanceForm)[]).some((key) => form[key] !== base[key]);
  // The bar leaves with its focused button, so focus goes back to the field it
  // came from instead of falling to the page, or to the form's first heading
  // when that field is gone. The button is disabled while the save runs, which
  // already drops its focus.
  const inSaveBar = () => Boolean(document.activeElement?.closest(".vx-detail-savebar"));
  const lastField = useRef<HTMLElement | null>(null);
  const leaveSaveBar = () => {
    const field = lastField.current;
    if (field?.isConnected && !field.matches(":disabled")) field.focus({ preventScroll: true });
    else headingRef.current?.focus();
  };
  // A question can stay open while a save finishes, so what it decides about is read afterwards.
  const latest = useRef({ base, dirty, savePending });
  latest.current = { base, dirty, savePending };
  // Whoever leaves while a save is written waits for it, so that no second form
  // opens on the old values and an edit made meanwhile is still asked about.
  const afterSave = useRef<(() => void)[]>([]);
  useEffect(() => {
    if (!savePending) return;
    return () => { for (const go of afterSave.current.splice(0)) go(); };
  }, [savePending]);
  const discard = () => {
    if (inSaveBar()) leaveSaveBar();
    editedSince.current.clear();
    setForm(latest.current.base);
    setIconPreview(null);
    setSaveError("");
  };
  const confirmDiscardEdits = async () => {
    if (latest.current.savePending) await new Promise<void>((go) => { afterSave.current.push(go); });
    const allowed = !latest.current.dirty || await confirm(t("common:leaveGuard.sectionDescription"), {
      title: t("common:leaveGuard.title"),
      confirmLabel: t("library:discardChanges"),
      cancelLabel: t("common:leaveGuard.stay"),
      tone: "danger",
    });
    // The form stays on screen while it fades out; Ctrl+S must find nothing to save there.
    if (allowed && latest.current.dirty) discard();
    return allowed;
  };
  useInstanceDiscardCheck(dirty || savePending, confirmDiscardEdits);
  useLeaveGuard(dirty, { save: () => save(), discard, running: () => saving.current() });

  useEffect(() => {
    if (!dirty) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== "s") return;
      if (document.querySelector("dialog[open]")) return;
      event.preventDefault();
      // A section on its way out is only a picture of itself.
      if (formRef.current?.closest("[inert]")) return;
      formRef.current?.requestSubmit();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [dirty]);

  const isolated = instance.kind === "version" ? instance.isolated !== false : true;
  const formOverrides = instanceOverrides({
    ...instance,
    memoryMode: memoryMode === "inherit" ? null : memoryMode,
    maxMemoryMb: maxMemoryMb ? Number(maxMemoryMb) : null,
    minMemoryMb: minMemoryMb ? Number(minMemoryMb) : null,
    javaPath: javaPath || null,
    jvmArguments: jvmArguments || null,
    screenWidth: screenWidth ? Number(screenWidth) : null,
    screenHeight: screenHeight ? Number(screenHeight) : null,
  });
  const memoryCustom = formOverrides.includes("memory");
  const javaCustom = formOverrides.includes("java");
  const windowCustom = formOverrides.includes("window");
  const gb = (value: number) => t("library:workspace.gbValue", { value: Math.round((value / 1024) * 10) / 10 });
  const inherited = (value: string | number | null | undefined) => value === undefined || value === null || value === ""
    ? t("library:workspace.launcherDefault")
    : t("library:workspace.launcherDefaultValue", { value });
  const memoryPlaceholder = (value: number | null | undefined) => value == null
    ? t("library:workspace.launcherDefault")
    : inherited(gb(value));
  const defaultMemory = config?.memoryMode === "auto"
    ? t("library:preflight.memoryAuto")
    : memoryPlaceholder(config?.maxMemoryMb);
  const badge = (custom: boolean) => <Badge variant="outline">{custom ? t("library:workspace.inheritanceCustomised") : t("library:workspace.inheritanceDefaultBadge")}</Badge>;
  const reset = (custom: boolean, action: () => void) => custom
    ? <Button type="button" variant="ghost" size="sm" disabled={running} onClick={action}>{t("library:workspace.reset")}</Button>
    : null;

  useEffect(() => {
    let active = true;
    const fallback = currentLoader === "vanilla" ? instance.versionId : "";
    setBaseGameVersion(fallback);
    void command<{ gameVersion: string; loader?: string | null }>("get_resource_context", {
      versionId: instance.versionId,
      instanceId: instance.id,
    }).then((ctx) => {
      if (active && ctx?.gameVersion) setBaseGameVersion(ctx.gameVersion);
    }).catch(() => {
      if (active && !fallback) setBaseGameVersion(instance.versionId);
    });
    return () => { active = false; };
  }, [currentLoader, instance.id, instance.versionId]);

  useEffect(() => {
    const request = ++loaderGen.current;
    if (targetLoader === "vanilla" || targetLoader === "optifine" || !baseGameVersion) {
      setLoaderVersions([]);
      setLoaderLoading(false);
      setLoaderFailed(false);
      return;
    }
    setLoaderLoading(true);
    setLoaderFailed(false);
    setLoaderVersions([]);
    void command<LoaderVersion[]>("list_loader_versions", {
      loader: targetLoader,
      gameVersion: baseGameVersion,
    }).then((versions) => {
      if (loaderGen.current !== request) return;
      const list = Array.isArray(versions) ? versions : [];
      setLoaderVersions(list);
      const preferred = (targetLoader === currentLoader && instance.loaderVersion && list.some((v) => v.id === instance.loaderVersion))
        ? instance.loaderVersion
        : defaultLoaderVersion(list);
      setTargetLoaderVersion(preferred);
    }).catch(() => {
      if (loaderGen.current === request) setLoaderFailed(true);
    }).finally(() => {
      if (loaderGen.current === request) setLoaderLoading(false);
    });
    return () => { ++loaderGen.current; };
  }, [baseGameVersion, currentLoader, instance.loaderVersion, loaderAttempt, targetLoader]);

  const loaderUnchanged = targetLoader === currentLoader
    && (targetLoader === "vanilla" || targetLoaderVersion === (instance.loaderVersion ?? ""));
  const canApplyLoader = Boolean(
    baseGameVersion
    && targetLoader !== "optifine"
    && !loaderUnchanged
    && !busy
    && (targetLoader === "vanilla" || (!loaderLoading && !loaderFailed && targetLoaderVersion)),
  );

  const loaderNames: Record<Loader, string> = {
    vanilla: t("library:vanilla"),
    fabric: "Fabric",
    quilt: "Quilt",
    forge: "Forge",
    neoforge: "NeoForge",
    optifine: "OptiFine",
  };

  const withBackupChoice = async <T,>(attempt: (skipBackup: boolean) => Promise<T>): Promise<T> => {
    try {
      return await attempt(false);
    } catch (error) {
      const refused = normalizeError(error);
      if (!refused.code.startsWith("loader.switchBackup") || refused.params?.backupRequired) throw error;
      const reason = errorText(refused.code, t, refused.params);
      if (!await confirm(t("library:loaderChange.skipBackupConfirm", { reason }), { tone: "danger" })) throw error;
      return attempt(true);
    }
  };

  const changeLoader = async () => {
    if (!canApplyLoader) return;
    if (targetLoader !== currentLoader && !await confirm(t("library:loaderChange.confirm", {
      name: instance.name,
      loader: loaderNames[targetLoader],
    }), { tone: "danger" })) return;
    void run("instance.loader", async () => {
      const result = await withBackupChoice((skipBackup) => command<Instance & { backupId?: string | null }>("change_instance_loader", {
        instanceId: instance.id,
        loader: targetLoader,
        loaderVersion: targetLoader === "vanilla" ? null : targetLoaderVersion,
        skipBackup,
      }));
      toast.notify({ message: t(result?.backupId ? "library:notice.loaderChangedBackup" : "library:notice.loaderChanged"), kind: "success" });
      await onBackupsChanged?.();
      await onChanged();
    });
  };

  const importOptifine = async () => {
    if (busy || !baseGameVersion) return;
    void run("instance.loader", async () => {
      const path = await pickLauncherPath("optifineInstaller");
      if (!path) return;
      const result = await withBackupChoice((skipBackup) => command<LoaderResult>("install_optifine_installer", {
        path,
        instanceId: instance.id,
        skipBackup,
      }));
      toast.notify({ message: t(result?.backupId ? "library:notice.loaderChangedBackup" : "library:notice.loaderChanged"), kind: "success" });
      await onBackupsChanged?.();
      await onChanged();
    });
  };

  const chooseIcon = () => void run("instance.settings", async () => {
    const choice = await command<[string, string | null] | null>("choose_instance_icon");
    if (!choice) return;
    const [path, src] = choice;
    setIconPreview(src ? { path, src } : null);
    edit({ iconPath: path });
  });

  const save = () => saving.run(async () => {
    const submitted = form;
    editedSince.current.clear();
    const fromBar = inSaveBar();
    setSaveError("");
    setSavePending(true);
    const stored = await run("instance.settings", async () => {
      try {
        const updated = await command<Instance>("update_instance", {
          instanceId: instance.id,
          name,
          category,
          notes,
          iconPath,
          memoryMode,
          minMemoryMb: minMemoryMb ? Number(minMemoryMb) : null,
          clearMinMemory: !minMemoryMb,
          maxMemoryMb: maxMemoryMb ? Number(maxMemoryMb) : null,
          clearMaxMemory: !maxMemoryMb,
          javaPath,
          jvmArguments,
          gameProxyMode,
          clearWindowSize: !screenWidth || !screenHeight,
          screenWidth: screenWidth ? Number(screenWidth) : null,
          screenHeight: screenHeight ? Number(screenHeight) : null,
        });
        return updated ? formOf(updated) : submitted;
      } catch (cause) {
        const fault = normalizeError(cause);
        setSaveError(errorText(fault.code, t, fault.params));
        return false;
      }
    });
    setSavePending(false);
    if (!stored) return false;
    if (fromBar && (inSaveBar() || focusIsLost())) leaveSaveBar();
    storedSince.set(instance, stored);
    // The saved icon has a managed path. Keep only edits made during the save.
    setBase(stored);
    const edited = [...editedSince.current];
    setForm((current) => ({
      ...stored,
      ...Object.fromEntries(edited.filter((key) => current[key] !== submitted[key]).map((key) => [key, current[key]])),
    }));
    setIconPreview((current) => current?.path === submitted.iconPath ? null : current);
    toast.notify({ message: t("library:notice.settingsSaved"), kind: "success" });
    // The save stands even when the list cannot be read again right after it.
    await run("instance.settings", onChanged);
    return true;
  });
  const submit = (event: FormEvent) => {
    event.preventDefault();
    void save();
  };

  const switchIsolation = async (next: "isolated" | "isolated-empty" | "shared") => {
    setIsolationOpen(false);
    if (next === "shared" && !await confirm(t("library:isolationShareConfirm", { name: instance.name }))) return;
    void run("instance.isolation", async () => {
      await command("set_instance_isolation", {
        instanceId: instance.id,
        isolated: next !== "shared",
        copyWorlds: next === "isolated",
      });
      await onChanged();
    });
  };

  const resetMemory = () => edit({ memoryMode: "inherit", maxMemoryMb: "", minMemoryMb: "" });
  const resetJava = () => edit({ javaPath: "", jvmArguments: "" });
  const resetWindow = () => edit({ screenWidth: "", screenHeight: "" });

  return (
    <form ref={formRef} className="vx-settings-form" onSubmit={submit} noValidate
      onFocus={(event) => { if (!event.target.closest(".vx-detail-savebar")) lastField.current = event.target; }}>
      <div className="vx-inheritance">
        <StatusMark state="ok" size="sm" />
        <span>
          {formOverrides.length
            ? t("library:workspace.inheritanceCount", { count: formOverrides.length })
            : t("library:workspace.inheritanceDefault")}
        </span>
        {onOpenSettings ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={onOpenSettings}
          >
            {t("library:workspace.openLauncher")}
          </Button>
        ) : null}
      </div>

      <Collapse open={Boolean(saveError)}>
        {saveError ? <Notice tone="danger">{saveError}</Notice> : null}
      </Collapse>

      <section className="vx-settings-group" aria-labelledby="instance-identity-heading">
        <h2 id="instance-identity-heading" ref={headingRef} tabIndex={-1}>{t("library:workspace.identity")}</h2>
        <Field label={t("library:instanceName")} htmlFor="instance-name">
          <input id="instance-name" required maxLength={80} value={name} onChange={(event) => edit({ name: event.target.value })} />
        </Field>
        <Field label={t("library:category")} htmlFor="instance-category">
          <input id="instance-category" maxLength={64} value={category} onChange={(event) => edit({ category: event.target.value })} />
        </Field>
        <div className="vx-settings-group__row">
          <span className="vx-settings-group__label">{t("library:workspace.icon")}</span>
          <div className="vx-settings-icon">
            <span className="vx-settings-icon__preview" aria-hidden="true">
              <InstanceIcon instance={{ ...instance, iconPath: iconPath || null }} preview={iconPreview?.path === iconPath ? iconPreview.src : undefined} />
            </span>
            <Button type="button" variant="secondary" onClick={chooseIcon}>
              {t("library:chooseIcon")}
            </Button>
            {iconPath ? <Button type="button" variant="ghost" onClick={() => edit({ iconPath: "" })}>{t("library:workspace.reset")}</Button> : null}
          </div>
        </div>
        <Field label={t("library:notes")} htmlFor="instance-notes">
          <textarea id="instance-notes" value={notes} onChange={(event) => edit({ notes: event.target.value })} rows={3} />
        </Field>
      </section>

      <section className="vx-settings-group" aria-labelledby="instance-runtime-heading">
        <div className="vx-settings-group__heading">
          <h2 id="instance-runtime-heading">{t("library:workspace.runtime")}</h2>
          {badge(memoryCustom)}
          {reset(memoryCustom, resetMemory)}
        </div>
        {running ? <Notice tone="warning" live="off">{t("library:workspace.stopToEdit")}</Notice> : null}
        <div className="vx-settings-group__row">
          <span className="vx-settings-group__label">{t("settings:memory.mode")}</span>
          <Segmented
            semantic="toggle"
            label={t("settings:memory.mode")}
            value={memoryMode}
            onChange={(next) => {
              if (next === "inherit") resetMemory();
              else edit({ memoryMode: next });
            }}
            options={[
              { value: "inherit", label: t("library:workspace.useDefault"), disabled: running },
              { value: "auto", label: t("library:preflight.memoryAuto"), disabled: running },
              { value: "manual", label: t("library:workspace.custom"), disabled: running },
            ]}
          />
        </div>
        <div className="vx-settings-inline-fields">
          <Field label={t("library:maxMemory")} htmlFor="instance-memory">
            <input id="instance-memory" type="number" min={512} max={65536} disabled={running || memoryMode !== "manual"}
              placeholder={defaultMemory} value={maxMemoryMb}
              onChange={(event) => edit({ maxMemoryMb: event.target.value })} />
          </Field>
          <Field label={t("settings:memory.initial")} htmlFor="instance-min-memory">
            <input id="instance-min-memory" type="number" min={256} max={65536} disabled={running || memoryMode !== "manual"}
              placeholder={memoryPlaceholder(config?.minMemoryMb)} value={minMemoryMb}
              onChange={(event) => edit({ minMemoryMb: event.target.value })} />
          </Field>
        </div>
        <MemoryOverviewHint instanceId={instance.id} />
        <div className="vx-settings-group__heading">
          <h3>{t("library:preflight.java")}</h3>
          {badge(javaCustom)}
          {reset(javaCustom, resetJava)}
        </div>
        <Field label={t("library:javaPath")} htmlFor="instance-java">
          <div className="vx-detail-input-action">
            <input id="instance-java" disabled={running} placeholder={config?.javaPath || t("library:workspace.launcherDefault")} value={javaPath} onChange={(event) => edit({ javaPath: event.target.value })} />
            <Button type="button" variant="secondary" disabled={running} onClick={() => void run("instance.settings", () => pickLauncherPath("java").then((path) => { if (typeof path === "string") edit({ javaPath: path }); }))}>{t("library:chooseJava")}</Button>
          </div>
        </Field>
        <Field label={t("library:jvmArguments")} htmlFor="instance-jvm">
          <input id="instance-jvm" className="vx-mono" disabled={running} placeholder={config?.jvmArguments || t("library:workspace.launcherDefault")} value={jvmArguments} onChange={(event) => edit({ jvmArguments: event.target.value })} />
        </Field>
      </section>

      <section className="vx-settings-group" aria-labelledby="instance-window-heading">
        <div className="vx-settings-group__heading">
          <h2 id="instance-window-heading">{t("library:workspace.window")}</h2>
          {badge(windowCustom)}
          {reset(windowCustom, resetWindow)}
        </div>
        <div className="vx-settings-inline-fields">
          <Field label={t("library:windowWidth")} htmlFor="instance-width">
            <input id="instance-width" type="number" min={320} max={16384} disabled={running} placeholder={inherited(config?.screenWidth)} value={screenWidth} onChange={(event) => edit({ screenWidth: event.target.value })} />
          </Field>
          <Field label={t("library:windowHeight")} htmlFor="instance-height">
            <input id="instance-height" type="number" min={240} max={16384} disabled={running} placeholder={inherited(config?.screenHeight)} value={screenHeight} onChange={(event) => edit({ screenHeight: event.target.value })} />
          </Field>
        </div>
      </section>

      <section className="vx-settings-group" aria-labelledby="instance-launch-heading">
        <h2 id="instance-launch-heading">{t("library:workspace.launch")}</h2>
        <div className="vx-settings-group__row">
          <span className="vx-settings-group__label">{t("library:isolation")}</span>
          <div className="vx-settings-isolation">
            <span>{isolated ? t("library:isolatedDirectory") : t("library:sharedDirectory")}</span>
            {instance.kind === "version" ? (
              <Button type="button" variant="ghost" size="sm" disabled={running} onClick={() => setIsolationOpen(true)}>{t("library:workspace.change")}</Button>
            ) : null}
          </div>
        </div>
        <Field label={t("settings:proxy.gameMode")} htmlFor="instance-game-proxy">
          <Select id="instance-game-proxy" aria-label={t("settings:proxy.gameMode")} value={gameProxyMode} onChange={(value) => edit({ gameProxyMode: value })} disabled={running}
            options={["default", "system", "off", "launcher"].map((value) => ({ value, label: t(`settings:proxy.gameModes.${value}`) }))} />
        </Field>
      </section>

      <section className="vx-settings-group" aria-labelledby="instance-maintenance-heading">
        <h2 id="instance-maintenance-heading">{t("library:workspace.maintenance")}</h2>
        <div className="vx-settings-group__row">
          <span className="vx-settings-group__label">{t("library:loader")}</span>
          <div className="vx-settings-maintenance">
            <span>{loaderDisplayName(instance.loader, t)}{instance.loaderVersion ? ` ${instance.loaderVersion}` : ""}</span>
            <Button type="button" variant="secondary" size="sm" onClick={() => setLoaderOpen((open) => !open)}>{t("library:workspace.changeLoader")}</Button>
          </div>
        </div>
        {loaderOpen ? (
          <div className="vx-settings-loader">
            <Segmented semantic="toggle" label={t("library:loader")} value={targetLoader} onChange={setTargetLoader}
              options={(["vanilla", "fabric", "quilt", "forge", "neoforge", "optifine"] as const).map((value) => ({ value, label: loaderNames[value] }))} />
            {targetLoader === "optifine" ? <OptifineManualHint /> : null}
            {targetLoader !== "vanilla" && targetLoader !== "optifine" ? (
              loaderFailed ? (
                <div className="vx-action-row">
                  <span>{t("library:createMetadata.failedLoader", { loader: loaderNames[targetLoader] })}</span>
                  <Button type="button" size="sm" variant="ghost" onClick={() => retryLoader((n) => n + 1)}>{t("common:actions.retry")}</Button>
                </div>
              ) : (
                <Field label={t("library:loaderVersion")} htmlFor="instance-loader-version">
                  <Select id="instance-loader-version" aria-label={t("library:loaderVersion")} value={targetLoaderVersion}
                    onChange={setTargetLoaderVersion} disabled={loaderLoading || loaderVersions.length === 0}
                    options={[
                      ...(defaultLoaderVersion(loaderVersions) ? [] : [{ value: "", label: loaderLoading ? t("common:status.loading") : t("library:noLoaderVersions") }]),
                      ...loaderVersions.map((item) => ({
                        value: item.id, label: item.id, disabled: item.supported === false,
                        metadata: item.supported === false ? t("library:loaderVersionUnsupported") : item.recommended ? t("library:recommended") : undefined,
                      })),
                    ]} />
                </Field>
              )
            ) : null}
            <div className="vx-action-row">
              {targetLoader === "optifine" ? (
                <Button type="button" variant="secondary" disabled={Boolean(busy) || !baseGameVersion} onClick={() => void importOptifine()}>{t("library:optifineImportJar")}</Button>
              ) : (
                <Button type="button" variant="secondary" disabled={!canApplyLoader} onClick={() => void changeLoader()}>{t("library:workspace.applyLoader")}</Button>
              )}
            </div>
          </div>
        ) : null}
        <div className="vx-settings-maintenance-actions">
          {onRequestBackup ? <Button type="button" variant="secondary" onClick={() => onRequestBackup?.()}>{t("library:createBackup")}</Button> : null}
          {onRequestDelete ? <Button type="button" variant="secondary" tone="danger" onClick={() => onRequestDelete?.()}>{t(instance.kind === "version" ? "library:workspace.deleteInstance" : "library:remove")}</Button> : null}
        </div>
      </section>

      {dirty ? (
        <div className="vx-settings-savebar vx-detail-savebar">
          <span className="vx-settings-savebar__status" role="status">{t("library:unsavedChanges")}</span>
          <Button type="button" variant="ghost" onClick={discard}>{t("library:discardChanges")}</Button>
          <Button type="submit" variant="primary" loading={savePending}>{t("common:actions.save")}</Button>
        </div>
      ) : null}

      <Dialog
        open={isolationOpen}
        onOpenChange={(open) => { if (!open) setIsolationOpen(false); }}
        title={isolated ? t("library:isolatedDirectory") : t("library:isolationChoiceTitle", { name: instance.name })}
        description={t(isolated ? "library:isolationDedicatedExplain" : "library:isolationExplain", { name: instance.name })}
        footer={<>
          <Button type="button" variant="ghost" onClick={() => setIsolationOpen(false)}>{t("common:actions.cancel")}</Button>
          <Button type="button" variant="secondary" onClick={() => void switchIsolation("isolated-empty")}>
            {t(isolated ? "library:isolationChoiceKeep" : "library:isolationChoiceEmpty")}
          </Button>
          <Button type="button" variant="primary" onClick={() => void switchIsolation("isolated")}>
            {t(isolated ? "library:isolationCopySharedWorlds" : "library:isolationChoiceCopy")}
          </Button>
        </>}
      >
        <div className="vx-action-row">
          <Button type="button" variant="ghost" onClick={() => void switchIsolation("shared")}>{t("library:sharedDirectory")}</Button>
        </div>
      </Dialog>
    </form>
  );
}
