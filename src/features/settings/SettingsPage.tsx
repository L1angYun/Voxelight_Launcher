import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, ArrowUpRight, Bot, Coffee, Download, Gamepad2, Info, Palette, RotateCcw, SlidersHorizontal } from "lucide-react";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { settingsSectionRegistry } from "../../app/registry";
import { LeaveGuardScope, useLeaveGuard, useLeaveGuardScope, type LeaveGuardSaveResult } from "../../app/leaveGuard";
import { useViewState } from "../../app/viewState";
import { appearanceFields, command, configChanges, defaults, type AppearancePatch, type Config } from "../../lib/launcher";
import { normalizeError, type LauncherError } from "../../lib/errors";
import { localizedErrorParams } from "../../lib/errorReasons";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { Rail, Workspace } from "../../components/ui/Workspace";
import { RailNav } from "../../components/ui/RailNav";
import { SearchField } from "../../components/ui/SearchField";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { ICON } from "../../design/icons";
import { GeneralSettings } from "./GeneralSettings";
import { AppearanceSettings } from "./AppearanceSettings";
import { GameSettings } from "./GameSettings";
import { JavaSettings } from "./JavaSettings";
import { DownloadSettings } from "./DownloadSettings";
import { AssistantSettings } from "./AssistantSettings";
import { AboutSettings } from "./AboutSettings";
import { SettingsSaveStatus, type SettingsSavePhase } from "./SettingsSaveStatus";
import {
  SETTINGS_FIELD_ERROR_ID as FIELD_ERROR_ID,
  SettingsFieldFeedbackContext,
} from "./FieldFeedback";
import { searchSettings, type SettingsEntry, type SettingsSectionId } from "./settingsIndex";
import "./settings.css";

type Section = SettingsSectionId;

const sectionIcons = {
  general: SlidersHorizontal,
  appearance: Palette,
  game: Gamepad2,
  java: Coffee,
  downloads: Download,
  assistant: Bot,
  about: Info,
} as const;

/** Fields each section takes back to launcher defaults (folders and secrets stay out). */
const sectionResetKeys: Record<Section, readonly (keyof Config)[]> = {
  general: ["microsoftClientId"],
  appearance: appearanceFields,
  game: ["versionIsolation", "screenWidth", "screenHeight"],
  java: ["javaPath", "memoryMode", "maxMemoryMb", "minMemoryMb", "jvmArguments", "javaAutoDownload"],
  downloads: ["downloadSource", "downloadConcurrency", "downloadLimitKib", "proxyMode", "proxyScheme", "proxyHost", "proxyPort", "gameProxyMode"],
  assistant: ["assistantProvider", "assistantBaseUrl", "assistantModel", "assistantPermission", "assistantMcpPort", "assistantProactive"],
  about: ["checkForUpdates", "updateSource", "updateChannel"],
};

type FieldError = { field: string; message: string; target: string };

/** Removes the page's validation state from one field without touching other hints. */
function clearFieldAssociation(input: HTMLInputElement | null): void {
  if (!input) return;
  input.removeAttribute("aria-invalid");
  const describedBy = (input.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(Boolean);
  const next = describedBy.filter((id) => id !== FIELD_ERROR_ID);
  if (next.length) input.setAttribute("aria-describedby", next.join(" "));
  else input.removeAttribute("aria-describedby");
}

function isDeferredInput(input: HTMLInputElement): boolean {
  return input.type === "text"
    || input.type === "number"
    || input.type === "password"
    || input.type === "url"
    || input.type === "email"
    || input.type === "tel";
}

/**
 * The 40 px "From {name}" bar under the header when Settings was opened from an
 * instance. Its target is passed in, so the shell owns the navigation stack:
 * the coordinator wires `onBackToInstance` (and `fromInstance`) once L-01's
 * App shell lands; this component does not read or write history itself.
 */
export function SettingsReturnBar({ name, onBack }: { name: string; onBack?: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="vx-settings-return" data-testid="settings-return-bar">
      <Button variant="ghost" size="sm" icon={<ArrowLeft size={ICON.sm} />} onClick={onBack}>
        {t("settings:fromInstance", { name })}
      </Button>
    </div>
  );
}

/**
 * Global settings. The page owns one draft and one auto-save controller:
 *
 * - toggles, selects, segments, radios, swatches and colours save after a
 *   short 400 ms coalesce;
 * - text and number fields save on blur or Enter, and an invalid value stays
 *   in its field with an error instead of being written;
 * - ranges preview while dragging and save when the drag ends;
 * - credentials stay explicit in their sections and keep their own leave guards.
 *
 * A failed save, an invalid field or an unsaved credential keeps the draft and
 * registers with the page leave guard; a coalesced save that has not run yet
 * is flushed silently when a leave is requested. Success shows "Saved" in the
 * rail status for two seconds.
 */
export function SettingsPage({
  reviewUpdates = 0,
  focusAssistant = 0,
  onOpenAssistant,
  onOpenLibrary,
  onOpenInstance,
  fromInstance,
  onBackToInstance,
}: {
  reviewUpdates?: number;
  focusAssistant?: number;
  onOpenAssistant?: () => void;
  onOpenLibrary?: () => void;
  onOpenInstance?: (instanceId: string) => void;
  fromInstance?: string;
  onBackToInstance?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { config, data: launcherData, setConfig, saveConfig, reload, selectedInstance } = useLauncher();
  const [rememberedSection, rememberSection] = useViewState<Section>("settings.section", "general");
  const [section, setShownSection] = useState<Section>(
    reviewUpdates ? "about" : focusAssistant ? "assistant" : rememberedSection,
  );
  const shownSection = useRef(section);
  shownSection.current = section;

  const [draft, setDraft] = useState<Config>(config);
  const [phase, setPhase] = useState<SettingsSavePhase>("idle");
  const [failure, setFailure] = useState<LauncherError | null>(null);
  const [fieldError, setFieldError] = useState<FieldError | null>(null);
  const [actionError, setActionError] = useState<LauncherError | null>(null);
  const [actionNotice, setActionNotice] = useState<{ code: string; params?: Record<string, unknown> } | null>(null);
  const [resetOpen, setResetOpen] = useState(false);
  const [resetBusy, setResetBusy] = useState(false);

  const mounted = useRef(true);
  const draftRef = useRef(draft);
  const savedRef = useRef(launcherData.config);
  const runningRef = useRef<Promise<LeaveGuardSaveResult> | null>(null);
  const saveTimer = useRef<number | undefined>(undefined);
  const saveTimerPending = useRef(false);
  const savedTimer = useRef<number | undefined>(undefined);
  const changeSource = useRef<HTMLElement | null>(null);
  const lastTextField = useRef<HTMLInputElement | null>(null);
  const invalidField = useRef<HTMLInputElement | null>(null);

  const sectionGuard = useLeaveGuardScope();
  const switchPending = useRef(false);
  const switchSection = useCallback((next: Section, options: { remember?: boolean; then?: () => void } = {}) => {
    const show = () => {
      setShownSection(next);
      clearFieldAssociation(invalidField.current);
      invalidField.current = null;
      setFieldError(null);
      setActionError(null);
      setActionNotice(null);
      if (options.remember) rememberSection(next);
      options.then?.();
    };
    if (next === shownSection.current || !sectionGuard.blocked()) {
      show();
      return;
    }
    if (switchPending.current) return;
    switchPending.current = true;
    void sectionGuard.requestLeave().then((allowed) => {
      switchPending.current = false;
      if (allowed && mounted.current) show();
    });
  }, [rememberSection, sectionGuard]);
  const setSection = useCallback((next: Section) => switchSection(next, { remember: true }), [switchSection]);

  // "View update" and "Configure Lumen" pick their section for one visit.
  const [focusUpdates, setFocusUpdates] = useState(0);
  const handledReview = useRef(0);
  const handledAssistant = useRef(0);
  const focusHandled = useCallback(() => setFocusUpdates(0), []);
  useEffect(() => {
    if (!reviewUpdates || reviewUpdates === handledReview.current) return;
    handledReview.current = reviewUpdates;
    switchSection("about", { then: () => setFocusUpdates(reviewUpdates) });
  }, [reviewUpdates, switchSection]);
  useEffect(() => {
    if (!focusAssistant || focusAssistant === handledAssistant.current) return;
    handledAssistant.current = focusAssistant;
    switchSection("assistant");
  }, [focusAssistant, switchSection]);

  const [query, setQuery] = useState("");
  const [pendingTarget, setPendingTarget] = useState<SettingsEntry | null>(null);
  const layout = useRef<HTMLDivElement>(null);
  const firstResult = useRef<HTMLButtonElement>(null);
  const resultButtons = useRef<HTMLButtonElement[]>([]);
  const revealed = useRef<HTMLElement | null>(null);
  const revealTimer = useRef<number | undefined>(undefined);
  const trimmedQuery = query.trim();
  const results = trimmedQuery ? searchSettings(query, t) : [];
  const groups = useMemo(() => {
    const ordered: { section: Section; label: string; results: typeof results }[] = [];
    const bySection = new Map<Section, (typeof ordered)[number]>();
    for (const result of results) {
      let group = bySection.get(result.entry.section);
      if (!group) {
        group = { section: result.entry.section, label: t(`settings:section.${result.entry.section}`), results: [] };
        bySection.set(result.entry.section, group);
        ordered.push(group);
      }
      group.results.push(result);
    }
    return ordered;
  }, [results, t]);
  const orderedResults = useMemo(() => groups.flatMap((group) => group.results), [groups]);
  const searchStatus = !trimmedQuery
    ? ""
    : results.length
      ? t("settings:search.resultCount", { count: results.length })
      : t("settings:search.noMatch");

  const dirty = Object.keys(configChanges(savedRef.current, draft)).length > 0;
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;

  const updateDraft = useCallback((next: Config) => {
    draftRef.current = next;
    setDraft(next);
  }, []);

  const clearSaveTimers = useCallback(() => {
    window.clearTimeout(saveTimer.current);
    saveTimerPending.current = false;
    window.clearTimeout(savedTimer.current);
  }, []);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      window.clearTimeout(saveTimer.current);
      saveTimerPending.current = false;
      window.clearTimeout(savedTimer.current);
      clearFieldAssociation(invalidField.current);
    };
  }, []);

  // Another surface (preset import, factory reset, a save from somewhere else)
  // publishes a new canonical config. Adopt it only while this page has no
  // draft of its own, so an in-flight edit is never overwritten.
  useEffect(() => {
    savedRef.current = launcherData.config;
    if (runningRef.current || dirtyRef.current) return;
    const next = launcherData.config;
    if (Object.keys(configChanges(draftRef.current, next)).length) {
      draftRef.current = next;
      setDraft(next);
    }
  }, [launcherData.config]);

  const errorText = useCallback((error: LauncherError) => {
    const key = [`settings:errors.${error.code}`, `shell:errors.${error.code}`].find((candidate) => i18n.exists(candidate));
    return key ? t(key, localizedErrorParams(error.code, error.params, t)) : t("common:errors.internalUnexpected");
  }, [i18n, t]);

  const markSaved = useCallback(() => {
    if (!mounted.current) return;
    setPhase("saved");
    window.clearTimeout(savedTimer.current);
    savedTimer.current = window.setTimeout(() => {
      if (!mounted.current) return;
      setPhase((current) => (current === "saved" ? "idle" : current));
    }, 2000);
  }, []);

  const validateField = useCallback((input: HTMLInputElement): Omit<FieldError, "target"> | null => {
    const numeric = input.type === "number" && input.value.trim() !== "";
    const value = input.valueAsNumber;
    const below = numeric && input.min !== "" && Number.isFinite(value) && value < Number(input.min);
    const above = numeric && input.max !== "" && Number.isFinite(value) && value > Number(input.max);
    const ranged = input.validity.rangeUnderflow || input.validity.rangeOverflow || input.validity.stepMismatch || below || above;
    if (!ranged && input.validity.valid) return null;
    const field = input.getAttribute("aria-label") || t("settings:fieldFallback");
    const message = ranged
      ? t("settings:validation.range", { min: input.min, max: input.max })
      : input.type === "number" || input.validity.badInput
        ? t("settings:validation.number")
        : input.validity.valueMissing
          ? t("settings:validation.required")
          : t("settings:validation.generic");
    return { field, message };
  }, [t]);

  const clearInvalid = useCallback(() => {
    clearFieldAssociation(invalidField.current);
    invalidField.current = null;
    setFieldError(null);
  }, []);

  const showInvalid = useCallback((input: HTMLInputElement, error: Omit<FieldError, "target">) => {
    if (invalidField.current !== input) clearFieldAssociation(invalidField.current);
    invalidField.current = input;
    input.setAttribute("aria-invalid", "true");
    const describedBy = (input.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(Boolean);
    if (!describedBy.includes(FIELD_ERROR_ID)) input.setAttribute("aria-describedby", [...describedBy, FIELD_ERROR_ID].join(" "));
    const target = input.closest<HTMLElement>("[data-settings-target]")?.dataset.settingsTarget
      || input.id
      || input.getAttribute("aria-label")
      || "";
    setFieldError({ ...error, target });
    setPhase("error");
  }, []);

  const pendingBlocker = useCallback((): LeaveGuardSaveResult | null => {
    const input = invalidField.current ?? (lastTextField.current?.isConnected ? lastTextField.current : null);
    if (!input?.isConnected) return null;
    const error = validateField(input);
    if (!error) return null;
    showInvalid(input, error);
    return { ok: false, message: t("settings:validation.summary", { field: error.field, message: error.message }) };
  }, [showInvalid, t, validateField]);

  const persistChanges = useCallback(async (changes: Partial<Config>): Promise<LeaveGuardSaveResult> => {
    if (mounted.current) {
      setPhase("saving");
      setFailure(null);
      setActionError(null);
      setActionNotice(null);
    }
    const appearanceSet = new Set<keyof Config>(appearanceFields);
    const appearancePatch = Object.fromEntries(
      Object.entries(changes).filter(([key]) => appearanceSet.has(key as keyof Config)),
    ) as AppearancePatch;
    const otherPatch = Object.fromEntries(
      Object.entries(changes).filter(([key]) => !appearanceSet.has(key as keyof Config)),
    ) as Partial<Config>;
    const failures: LauncherError[] = [];
    const adoptSaved = (saved: Config, patch: Partial<Config>) => {
      savedRef.current = saved;
      const remaining = configChanges(saved, draftRef.current);
      // The backend may normalize a value it accepted (trimming, clamping,
      // canonical casing). When the field has not been edited again while the
      // write was in flight, adopt the saved value instead of re-sending the
      // raw draft forever.
      for (const key of Object.keys(patch) as (keyof Config)[]) {
        const sent = (patch as Record<string, unknown>)[key];
        if (Object.is(draftRef.current[key], sent)) delete (remaining as Record<string, unknown>)[key];
      }
      const next = { ...saved, ...remaining };
      draftRef.current = next;
      if (mounted.current) {
        setDraft(next);
        setConfig(next);
      }
    };
    if (Object.keys(appearancePatch).length) {
      try {
        const saved = await saveConfig(
          { ...savedRef.current, ...appearancePatch } as Config,
          { appearancePatch },
        );
        adoptSaved(saved, appearancePatch);
      } catch (cause) {
        failures.push(normalizeError(cause));
      }
    }
    if (Object.keys(otherPatch).length) {
      try {
        const saved = await saveConfig(
          { ...savedRef.current, ...otherPatch } as Config,
          { preserveAppearance: true },
        );
        adoptSaved(saved, otherPatch);
        // The write is durable at this point; the data refresh must not delay
        // the "Saved" confirmation measured by the 700 ms status rule.
        void reload().catch((cause) => {
          if (mounted.current) setActionError(normalizeError(cause));
        });
      } catch (cause) {
        failures.push(normalizeError(cause));
      }
    }
    if (failures.length) {
      if (mounted.current) {
        setFailure(failures[0]);
        setPhase("error");
      }
      return { ok: false, message: failures.map((item) => errorText(item)).join(" ") };
    }
    markSaved();
    return { ok: true };
  }, [errorText, markSaved, reload, saveConfig, setConfig]);

  const persistLoop = useCallback(async (): Promise<LeaveGuardSaveResult> => {
    for (let round = 0; round < 16; round += 1) {
      const changes = configChanges(savedRef.current, draftRef.current);
      if (!Object.keys(changes).length) {
        // Nothing left to write (the draft may have been reverted after a
        // failure): the stale failure must not keep blocking navigation.
        if (mounted.current) {
          setFailure(null);
          setPhase((current) => (current === "error" ? "idle" : current));
        }
        return { ok: true };
      }
      const result = await persistChanges(changes);
      if (!result.ok) return result;
    }
    const remaining = Object.keys(configChanges(savedRef.current, draftRef.current));
    if (!remaining.length) return { ok: true };
    const exhausted = normalizeError(new Error("Settings did not reach a saved state"));
    if (mounted.current) {
      setFailure(exhausted);
      setPhase("error");
    }
    return { ok: false, message: errorText(exhausted) };
  }, [errorText, persistChanges]);

  const save = useCallback((): Promise<LeaveGuardSaveResult> => {
    window.clearTimeout(saveTimer.current);
    saveTimerPending.current = false;
    const blocked = pendingBlocker();
    if (blocked) return Promise.resolve(blocked);
    const running = runningRef.current;
    if (running) {
      // A save is already in flight. It may have read the draft before this
      // caller's latest edit (for example Reset while a field was saving), so
      // chain one more pass only when changes remain after it settles.
      return running.then((result) => {
        if (!result.ok) return result;
        if (!Object.keys(configChanges(savedRef.current, draftRef.current)).length) return result;
        return save();
      });
    }
    const promise = persistLoop().finally(() => {
      if (runningRef.current === promise) runningRef.current = null;
    });
    runningRef.current = promise;
    return promise;
  }, [pendingBlocker, persistLoop]);

  const scheduleSave = useCallback((delay = 400) => {
    window.clearTimeout(saveTimer.current);
    saveTimerPending.current = true;
    saveTimer.current = window.setTimeout(() => {
      saveTimerPending.current = false;
      void save();
    }, delay);
  }, [save]);

  const discard = useCallback(() => {
    clearSaveTimers();
    const saved = savedRef.current;
    draftRef.current = saved;
    setDraft(saved);
    setConfig(saved);
    setPhase("idle");
    setFailure(null);
    setActionError(null);
    setActionNotice(null);
    clearInvalid();
    lastTextField.current = null;
  }, [clearInvalid, clearSaveTimers, setConfig]);

  const onChange = useCallback((next: Config) => {
    updateDraft(next);
    setConfig(next);
    setPhase((current) => (current === "saved" ? "idle" : current));
    const source = changeSource.current;
    changeSource.current = null;
    if (source instanceof HTMLInputElement) {
      if (source.type === "range") {
        lastTextField.current = null;
        return;
      }
      if (isDeferredInput(source)) {
        lastTextField.current = source;
        if (invalidField.current && invalidField.current !== source && !invalidField.current.isConnected) clearInvalid();
        if (invalidField.current === source) {
          if (source.validity.valid) clearInvalid();
          return;
        }
        return;
      }
    }
    scheduleSave();
  }, [clearInvalid, scheduleSave, setConfig, updateDraft]);

  const adoptPersisted = useCallback(async (next: Config) => {
    clearSaveTimers();
    savedRef.current = next;
    updateDraft(next);
    setConfig(next);
    setPhase("idle");
    setFailure(null);
    clearInvalid();
    try {
      await reload();
    } catch (cause) {
      if (mounted.current) setActionError(normalizeError(cause));
    }
  }, [clearInvalid, clearSaveTimers, reload, setConfig, updateDraft]);

  const patchPersisted = useCallback(async (patch: Partial<Config>) => {
    const next = { ...draftRef.current, ...patch };
    savedRef.current = { ...savedRef.current, ...patch };
    updateDraft(next);
    setConfig(next);
    try {
      await reload();
    } catch (cause) {
      if (mounted.current) setActionError(normalizeError(cause));
    }
  }, [reload, setConfig, updateDraft]);

  const onError = useCallback((cause: unknown) => {
    setActionError(normalizeError(cause));
    setActionNotice(null);
  }, []);
  const onNotice = useCallback((code: string, params?: Record<string, unknown>) => {
    setActionError(null);
    setActionNotice({ code, params });
  }, []);

  // A successful action confirms briefly in the rail, so it never moves the
  // section content.
  useEffect(() => {
    if (!actionNotice) return;
    const timer = window.setTimeout(() => {
      if (mounted.current) setActionNotice(null);
    }, 4000);
    return () => window.clearTimeout(timer);
  }, [actionNotice]);

  const fieldErrorRef = useRef(fieldError);
  fieldErrorRef.current = fieldError;

  // A coalesced auto-save that has not run yet can be flushed silently by the
  // leave guard, so navigation never asks about a change the page is about to
  // save. An invalid field still prompts; typed credentials register their own
  // guard and have no flushable save here, so they still prompt too.
  const flushPendingSave = useCallback(() => {
    if (runningRef.current) return runningRef.current;
    if (!saveTimerPending.current || fieldErrorRef.current || invalidField.current) return null;
    // Credentials live outside the config draft and register in the section
    // scope; when one is typed or saving, the leave guard must ask, so do not
    // write the config behind that prompt.
    if (sectionGuard.blocked()) return null;
    return save();
  }, [save, sectionGuard]);

  useLeaveGuard(dirty || phase === "saving" || phase === "error" || fieldError !== null, {
    save,
    discard,
    running: flushPendingSave,
  });

  // --- field events -------------------------------------------------------
  function captureSource(event: { target: EventTarget }) {
    if (event.target instanceof HTMLElement) changeSource.current = event.target;
  }

  function onBlurCapture(event: FocusEvent<HTMLDivElement>) {
    const target = event.target;
    if (!(target instanceof HTMLInputElement)) return;
    if (target.type === "range") {
      scheduleSave(0);
      return;
    }
    if (!isDeferredInput(target)) return;
    const error = validateField(target);
    if (error) {
      showInvalid(target, error);
      return;
    }
    if (invalidField.current === target) clearInvalid();
    if (dirtyRef.current) void save();
  }

  function onKeyDownCapture(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
    const target = event.target;
    if (!(target instanceof HTMLInputElement) || !isDeferredInput(target)) return;
    event.preventDefault();
    const error = validateField(target);
    if (error) {
      showInvalid(target, error);
      return;
    }
    if (invalidField.current === target) clearInvalid();
    void save();
  }

  function onRangeRelease(event: { target: EventTarget }) {
    if (event.target instanceof HTMLInputElement && event.target.type === "range") scheduleSave(0);
  }

  // --- search and reveal --------------------------------------------------
  useEffect(() => {
    if (!pendingTarget) return;
    const entry = pendingTarget;
    const focusableSelector = 'button, input, select, textarea, a[href], [tabindex]';
    let cancelled = false;
    let frame = 0;
    let timer: number | undefined;

    function candidates(scope: HTMLElement) {
      const primary = scope.querySelector<HTMLElement>("[data-settings-primary]");
      if (primary) return [primary];
      return scope.matches(focusableSelector) ? [scope] : [...scope.querySelectorAll<HTMLElement>(focusableSelector)];
    }
    function usable(element: HTMLElement) {
      return !element.hasAttribute("disabled") && element.tabIndex >= 0
        && !element.closest("[inert]") && element.getAttribute("aria-hidden") !== "true";
    }
    function findTarget(id: string | undefined) {
      if (!id) return undefined;
      return layout.current?.querySelector<HTMLElement>(`[data-settings-target="${id}"]`) ?? undefined;
    }
    function clearPending() {
      if (!cancelled) setPendingTarget(null);
    }
    function reveal(element: HTMLElement) {
      element.scrollIntoView?.({ block: "center" });
      if (revealed.current !== element) revealed.current?.classList.remove("vx-settings-target-revealed");
      revealed.current = element;
      window.clearTimeout(revealTimer.current);
      element.classList.add("vx-settings-target-revealed");
      revealTimer.current = window.setTimeout(() => {
        element.classList.remove("vx-settings-target-revealed");
        if (revealed.current === element) revealed.current = null;
      }, 1500);
    }
    function focusSectionFallback() {
      const heading = layout.current?.querySelector<HTMLElement>(".vx-settings-section h2");
      if (heading) {
        heading.tabIndex = -1;
        heading.focus();
      } else {
        layout.current?.querySelector<HTMLInputElement>('input[type="search"]')?.focus();
      }
      clearPending();
    }
    function focusRow(element: HTMLElement) {
      element.tabIndex = -1;
      element.focus();
      if (document.activeElement === element) clearPending();
      else focusSectionFallback();
    }
    function focusFallback(element: HTMLElement) {
      const fallback = findTarget(entry.fallbackTarget);
      if (!fallback || fallback === element) return false;
      const control = candidates(fallback).find(usable);
      if (!control) return false;
      reveal(fallback);
      control.focus();
      clearPending();
      return true;
    }
    function settle(element: HTMLElement) {
      const control = candidates(element).find(usable);
      if (control) {
        control.focus();
        clearPending();
        return;
      }
      if (entry.waitForEnabled && candidates(element).some((candidate) => candidate.hasAttribute("disabled"))) {
        const deadline = Date.now() + 500;
        const retry = () => {
          if (cancelled) return;
          const enabled = candidates(element).find(usable);
          if (enabled) {
            enabled.focus();
            clearPending();
            return;
          }
          if (Date.now() < deadline) {
            scheduleRetry(retry);
            return;
          }
          if (!focusFallback(element)) focusRow(element);
        };
        retry();
        return;
      }
      if (!focusFallback(element)) focusRow(element);
    }
    function scheduleRetry(run: () => void) {
      if (typeof requestAnimationFrame === "function") frame = requestAnimationFrame(run);
      else timer = window.setTimeout(run, 25);
    }
    function start() {
      if (cancelled) return;
      const target = findTarget(entry.target) ?? findTarget(entry.fallbackTarget);
      if (!target) {
        focusSectionFallback();
        return;
      }
      reveal(target);
      settle(target);
    }
    if (typeof requestAnimationFrame === "function") frame = requestAnimationFrame(start);
    else timer = window.setTimeout(start, 0);
    return () => {
      cancelled = true;
      if (frame) cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [pendingTarget]);

  useEffect(() => () => {
    window.clearTimeout(revealTimer.current);
    revealed.current?.classList.remove("vx-settings-target-revealed");
  }, []);

  function chooseSearchResult(entry: SettingsEntry) {
    switchSection(entry.section, {
      remember: true,
      then: () => {
        setQuery("");
        setPendingTarget(entry);
      },
    });
  }

  function onSearchKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      if (query) {
        event.preventDefault();
        setQuery("");
      }
      return;
    }
    if ((event.key === "ArrowDown" || event.key === "ArrowUp") && orderedResults.length) {
      event.preventDefault();
      if (event.key === "ArrowDown") firstResult.current?.focus();
      else resultButtons.current[orderedResults.length - 1]?.focus();
      return;
    }
    if (event.key === "Enter" && orderedResults.length) {
      event.preventDefault();
      chooseSearchResult(orderedResults[0].entry);
    }
  }

  function onResultKeyDown(event: ReactKeyboardEvent<HTMLButtonElement>, index: number) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Home" || event.key === "End") {
      event.preventDefault();
      const last = resultButtons.current.length - 1;
      const next = event.key === "Home" ? 0
        : event.key === "End" ? last
          : event.key === "ArrowDown" ? (index + 1) % (last + 1)
            : (index - 1 + last + 1) % (last + 1);
      resultButtons.current[next]?.focus();
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      setQuery("");
      layout.current?.querySelector<HTMLInputElement>('input[type="search"]')?.focus();
    }
  }

  // --- section reset ------------------------------------------------------
  async function confirmSectionReset() {
    if (resetBusy) return;
    setResetBusy(true);
    try {
      if (section === "about") {
        const keys = sectionResetKeys.about;
        const saved = await command<Config>("set_launcher_update_preferences", {
          checkForUpdates: defaults.checkForUpdates,
          updateSource: defaults.updateSource,
          updateChannel: defaults.updateChannel,
        });
        const remaining = configChanges(saved, draftRef.current);
        for (const key of keys) delete (remaining as Record<string, unknown>)[key];
        savedRef.current = saved;
        updateDraft({ ...saved, ...remaining });
        setConfig({ ...saved, ...remaining });
        markSaved();
        await reload();
      } else {
        const next = { ...draftRef.current } as Record<string, unknown>;
        for (const key of sectionResetKeys[section]) next[key] = defaults[key];
        lastTextField.current = null;
        clearInvalid();
        updateDraft(next as unknown as Config);
        setConfig(next as unknown as Config);
        await save();
      }
      setResetOpen(false);
    } catch (cause) {
      if (mounted.current) {
        setResetOpen(false);
        setActionError(normalizeError(cause));
        setPhase("error");
      }
    } finally {
      if (mounted.current) setResetBusy(false);
    }
  }

  const sectionLabel = t(`settings:section.${section}`);
  const sectionProps = {
    config: draft,
    onChange,
    onPersisted: adoptPersisted,
    onPersistedPatch: patchPersisted,
    onError,
    onNotice,
    onReload: reload,
    instances: launcherData.instances,
    scopeName: selectedInstance?.name,
    onOpenLibrary,
    onOpenInstance,
  };
  const resetLabel = t("settings:resetSectionLabel");
  const fieldErrorSummary = fieldError
    ? t("settings:validation.summary", { field: fieldError.field, message: fieldError.message })
    : undefined;
  const saveDetail = failure
    ? `${t("settings:saveFailed")} ${errorText(failure)}`
    : fieldErrorSummary;

  return (
    <PageShell className="vx-settings-page">
      <PageHeader
        title={t("settings:title")}
        description={t("settings:subtitle")}
        actions={
          selectedInstance ? (
            <div className="vx-settings-header-actions">
              <Button
                variant="secondary"
                size="sm"
                icon={<ArrowUpRight size={ICON.sm} />}
                title={selectedInstance.name}
                aria-label={t("settings:openInstance", { name: selectedInstance.name })}
                onClick={() => onOpenInstance?.(selectedInstance.id)}
              >
                {t("settings:instanceSettings")}
              </Button>
            </div>
          ) : undefined
        }
      />
      {!selectedInstance ? <p className="vx-settings-scope">{t("settings:noInstanceScope")}</p> : null}

      {fromInstance ? <SettingsReturnBar name={fromInstance} onBack={onBackToInstance} /> : null}

      <Workspace className="vx-settings-workspace">
        <Rail
          className="vx-settings-rail"
          header={
            <div className="vx-settings-rail__search">
              <SearchField
                label={t("settings:search.label")}
                placeholder={t("settings:search.placeholder")}
                value={query}
                onChange={setQuery}
                onKeyDown={onSearchKeyDown}
                aria-controls={trimmedQuery && results.length ? "vx-settings-search-results" : undefined}
                aria-expanded={trimmedQuery ? results.length > 0 : false}
                role="combobox"
                aria-autocomplete="list"
              />
              <p className="sr-only" role="status" aria-live="polite" data-testid="settings-search-status">
                {searchStatus}
              </p>
              {trimmedQuery ? (
                results.length ? (
                  <div
                    id="vx-settings-search-results"
                    className="vx-settings-search-results"
                    role="listbox"
                    aria-label={t("settings:search.results")}
                  >
                    {groups.map((group) => (
                      <div key={group.section} className="vx-settings-search-group" role="group" aria-label={group.label}>
                        <p className="vx-settings-search-group__label" role="presentation">{group.label}</p>
                        {group.results.map((result) => {
                          const index = orderedResults.indexOf(result);
                          return (
                            <button
                              key={`${result.entry.section}-${result.entry.target}-${result.entry.labelKey}`}
                              ref={(node) => {
                                if (node) {
                                  if (index === 0) {
                                    resultButtons.current = [];
                                    firstResult.current = node;
                                  }
                                  resultButtons.current[index] = node;
                                }
                              }}
                              type="button"
                              role="option"
                              aria-selected={false}
                              data-settings-result={result.entry.target}
                              onClick={() => chooseSearchResult(result.entry)}
                              onKeyDown={(event) => onResultKeyDown(event, index)}
                            >
                              <span className="vx-settings-search-result__label">{result.label}</span>
                            </button>
                          );
                        })}
                      </div>
                    ))}
                  </div>
                ) : <p className="vx-settings-search-empty" role="status">{t("settings:search.noMatch")}</p>
              ) : null}
            </div>
          }
        >
          <RailNav
            className="vx-settings-nav"
            label={t("settings:sections")}
            value={section}
            onChange={setSection}
            options={settingsSectionRegistry.enabled({}).map((item) => {
              const Icon = sectionIcons[item.id as Section];
              return {
                value: item.id as Section,
                icon: <Icon size={ICON.md} aria-hidden="true" />,
                label: t(item.labelKey.replace(/^settings\./, ""), { ns: "settings" }),
              };
            })}
          />
          <SettingsSaveStatus
            phase={phase}
            detail={saveDetail}
            onRetry={failure ? () => void save() : undefined}
          />
          {actionError || actionNotice ? (
            <div className="vx-settings-rail-messages">
              {actionError ? (
                <p className="vx-settings-rail-message" data-tone="danger" role="alert">
                  {errorText(actionError)}
                </p>
              ) : null}
              {actionNotice ? (
                <p className="vx-settings-rail-message" data-tone="success" role="status">
                  {t(`settings:notice.${actionNotice.code}`, actionNotice.params)}
                </p>
              ) : null}
            </div>
          ) : null}
        </Rail>

        <div
          className="vx-settings-content vx-panel"
          onChangeCapture={captureSource}
          onInputCapture={captureSource}
          onBlurCapture={onBlurCapture}
          onKeyDownCapture={onKeyDownCapture}
          onPointerUpCapture={onRangeRelease}
          onMouseUpCapture={onRangeRelease}
          onKeyUpCapture={onRangeRelease}
        >
          <div className="vx-settings-reset-slot">
            <Button
              variant="ghost"
              size="sm"
              icon={<RotateCcw size={ICON.sm} />}
              aria-label={resetLabel}
              onClick={() => setResetOpen(true)}
            >
              {resetLabel}
            </Button>
          </div>

          <div ref={layout} className="vx-settings-layout">
            <SettingsFieldFeedbackContext.Provider
              value={fieldError && fieldErrorSummary
                ? { id: FIELD_ERROR_ID, target: fieldError.target, message: fieldError.message }
                : null}
            >
              <SectionPanel selectionKey={section} className="vx-settings-content__inner">
                <LeaveGuardScope scope={sectionGuard}>
                  {section === "general" ? <GeneralSettings {...sectionProps} /> : null}
                  {section === "appearance" ? <AppearanceSettings {...sectionProps} /> : null}
                  {section === "game" ? <GameSettings {...sectionProps} /> : null}
                  {section === "java" ? <JavaSettings {...sectionProps} /> : null}
                  {section === "downloads" ? <DownloadSettings {...sectionProps} savedConfig={savedRef.current} /> : null}
                  {section === "assistant" ? <AssistantSettings {...sectionProps} savedConfig={savedRef.current} onOpenAssistant={onOpenAssistant} /> : null}
                  {section === "about" ? <AboutSettings {...sectionProps} focusUpdates={focusUpdates} onFocusHandled={focusHandled} /> : null}
                </LeaveGuardScope>
              </SectionPanel>
            </SettingsFieldFeedbackContext.Provider>
          </div>
        </div>
      </Workspace>

      {resetOpen ? (
        <Dialog
          open
          onOpenChange={(open) => { if (!open && !resetBusy) setResetOpen(false); }}
          title={t("settings:resetSection", { section: sectionLabel })}
          description={t("settings:resetSectionDescription")}
          closeLabel={t("common:a11y.closeDialog")}
          footer={
            <>
              <Button variant="ghost" disabled={resetBusy} onClick={() => setResetOpen(false)}>
                {t("common:actions.cancel")}
              </Button>
              <Button variant="primary" loading={resetBusy} onClick={() => void confirmSectionReset()}>
                {resetLabel}
              </Button>
            </>
          }
        />
      ) : null}
    </PageShell>
  );
}
