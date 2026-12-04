import { useCallback, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { RotateCcw, Save, SlidersHorizontal, Palette, Gamepad2, Coffee, Download, Bot, Info } from "lucide-react";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { settingsSectionRegistry } from "../../app/registry";
import { LeaveGuardScope, useLeaveGuard, useLeaveGuardScope, useSharedSave, type LeaveGuardSaveResult } from "../../app/leaveGuard";
import { useViewState } from "../../app/viewState";
import { appearanceFields, configChanges, sameConfigValue, type Config } from "../../lib/launcher";
import { normalizeError, type LauncherError } from "../../lib/errors";
import { Button } from "../../components/ui/Button";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { RailNav } from "../../components/ui/RailNav";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { ICON } from "../../design/icons";
import { useToast } from "../../components/ui/ToastProvider";
import { GeneralSettings } from "./GeneralSettings";
import { AppearanceSettings } from "./AppearanceSettings";
import { GameSettings } from "./GameSettings";
import { JavaSettings } from "./JavaSettings";
import { DownloadSettings } from "./DownloadSettings";
import { AssistantSettings } from "./AssistantSettings";
import { AboutSettings } from "./AboutSettings";
import { searchSettings, type SettingsEntry, type SettingsSectionId } from "./settingsIndex";
import { localizedErrorParams } from "../../lib/errorReasons";
import "./settings.css";

type Section = SettingsSectionId;
const sectionIcons = { general: SlidersHorizontal, appearance: Palette, game: Gamepad2, java: Coffee, downloads: Download, assistant: Bot, about: Info };
const appearanceKeys = new Set<keyof Config>(appearanceFields);
type SaveFailure = { ok: false; error: LauncherError };

/** `reviewUpdates` changes when the startup notice asks to review the update. */
export function SettingsPage({
  reviewUpdates = 0,
  focusAssistant = 0,
  onOpenAssistant,
}: {
  reviewUpdates?: number;
  focusAssistant?: number;
  onOpenAssistant?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { notify } = useToast();
  const {
    config,
    data: launcherData,
    setConfig,
    saveConfig,
    reload,
  } = useLauncher();
  // Plain navigation reopens the remembered section. "View update" and
  // "Configure Lumen" pick their section for that visit only, from the first
  // render, and never overwrite what the user chose.
  const [rememberedSection, rememberSection] = useViewState<Section>("settings.section", "general");
  const [section, setShownSection] = useState<Section>(
    reviewUpdates ? "about" : focusAssistant ? "assistant" : rememberedSection,
  );
  const shownSection = useRef(section);
  shownSection.current = section;
  // A section unmounts when another one is shown, and with it any API key or
  // credential typed there (they live outside the settings draft). So every
  // switch asks that section's own leave guards first, as leaving Settings does.
  const sectionGuard = useLeaveGuardScope();
  const switchPending = useRef(false);
  const switchSection = useCallback((next: Section, options: { remember?: boolean; then?: () => void } = {}) => {
    const show = () => {
      setShownSection(next);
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
  // The review request focuses the update action once, not on every return to About.
  // Parent effects run after the child's, so the handled tick is remembered here.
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
  const saveBar = useRef<HTMLDivElement>(null);
  const firstResult = useRef<HTMLButtonElement>(null);
  const revealed = useRef<HTMLElement | null>(null);
  const revealTimer = useRef<number | undefined>(undefined);
  const trimmedQuery = query.trim();
  const results = trimmedQuery ? searchSettings(query, t) : [];
  const searchStatus = !trimmedQuery
    ? ""
    : results.length
      ? t("settings:search.resultCount", { count: results.length })
      : t("settings:search.noMatch");
  const [draft, setDraft] = useState(config);
  const [actionError, setActionError] = useState<LauncherError | null>(null);
  const [actionNotice, setActionNotice] = useState<{ code: string; params?: Record<string, unknown> } | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveResults, setSaveResults] = useState<{ appearance?: SaveFailure; other?: SaveFailure }>({});
  const runningSave = useSharedSave<LeaveGuardSaveResult>();
  const mounted = useRef(true);
  const savedConfig = useRef(launcherData.config);
  const draftRef = useRef(draft);
  const dirty = Object.keys(configChanges(savedConfig.current, draft)).length > 0;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      setConfig(savedConfig.current);
    };
  }, [setConfig]);

  useEffect(() => {
    if (!pendingTarget) return;
    const entry = pendingTarget;
    const focusableSelector = 'button, input, select, textarea, a[href], [tabindex]';
    let cancelled = false;
    let frame = 0;
    let timer: number | undefined;

    function candidates(scope: HTMLElement) {
      // A target that is itself a control (or names one via
      // data-settings-primary) settles only that control. Falling through to
      // its siblings can focus a different action, such as "Cancel update"
      // while "Check for updates" is disabled by a download.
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
        // The search input stays mounted; never let focus fall to <body>.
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
      // Credential fields stay disabled for one IPC round trip. Retry briefly
      // instead of leaving focus on the label before the input enables.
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

  const updateDraft = useCallback((next: Config) => {
    draftRef.current = next;
    setDraft(next);
  }, []);

  const onChange = useCallback((next: typeof draft) => {
    updateDraft(next);
    if (section === "appearance") setConfig(next);
  }, [section, setConfig, updateDraft]);

  const onPersisted = useCallback(async (next: typeof draft) => {
    savedConfig.current = next;
    updateDraft(next);
    setConfig(next);
    await reload();
  }, [reload, setConfig, updateDraft]);

  const onPersistedPatch = useCallback(async (patch: Partial<typeof draft>) => {
    const nextDraft = { ...draftRef.current, ...patch };
    savedConfig.current = { ...savedConfig.current, ...patch };
    updateDraft(nextDraft);
    setConfig(nextDraft);
    await reload();
    if (section === "appearance") setConfig(draftRef.current);
  }, [reload, section, setConfig, updateDraft]);

  const onError = useCallback((cause: unknown) => {
    setActionError(normalizeError(cause));
    setActionNotice(null);
  }, []);
  const onNotice = useCallback((code: string, params?: Record<string, unknown>) => {
    setActionError(null);
    setActionNotice({ code, params });
  }, []);

  /** A save that is already running is shared, so the leave prompt gets its real outcome. */
  function save(): Promise<LeaveGuardSaveResult> {
    return runningSave.run(persistDraft);
  }

  async function persistDraft(): Promise<LeaveGuardSaveResult> {
    const changes = Object.entries(configChanges(savedConfig.current, draftRef.current));
    const appearance = Object.fromEntries(changes.filter(([key]) => appearanceKeys.has(key as keyof Config)));
    const other = Object.fromEntries(changes.filter(([key]) => !appearanceKeys.has(key as keyof Config)));
    if (!changes.length) return { ok: true };
    setSaving(true);
    setActionError(null);
    setActionNotice(null);
    setSaveResults({});
    const failures: LauncherError[] = [];
    async function persist(scope: "appearance" | "other", patch: Partial<Config>) {
      const fields = Object.keys(patch) as (keyof Config)[];
      if (!fields.length) return false;
      const candidate = { ...savedConfig.current, ...patch };
      try {
        const saved = await saveConfig(candidate, scope === "appearance" ? { appearancePatch: patch } : { preserveAppearance: true });
        if (!mounted.current) return true;
        const latest = draftRef.current;
        const remaining = configChanges(savedConfig.current, latest);
        for (const key of fields) {
          if (sameConfigValue(key, latest[key], candidate[key])) delete remaining[key];
          else Object.assign(remaining, { [key]: latest[key] });
        }
        savedConfig.current = saved;
        const next = { ...saved, ...remaining };
        updateDraft(next);
        setConfig(next);
        return true;
      } catch (error) {
        const failure = normalizeError(error);
        failures.push(failure);
        if (mounted.current) setSaveResults((results) => ({ ...results, [scope]: { ok: false, error: failure } }));
        return false;
      }
    }
    try {
      const appearanceSaved = await persist("appearance", appearance);
      const otherSaved = await persist("other", other);
      // One toast names every scope that was written; a second toast would
      // replace the first one before it could be read. It is not tied to the
      // mounted page: a save started by the leave guard still confirms after
      // the page has gone.
      const savedMessages = [
        appearanceSaved ? t("settings:saveResult.appearanceSaved") : "",
        otherSaved ? t("settings:saveResult.otherSaved") : "",
      ].filter(Boolean);
      if (savedMessages.length) notify({ id: "settings-save", kind: "success", message: savedMessages.join(" ") });
      if (otherSaved) {
        try {
          await reload();
        } catch (error) {
          failures.push(normalizeError(error));
          if (mounted.current) onError(error);
        }
      }
    } finally {
      if (mounted.current) setSaving(false);
    }
    return failures.length
      ? { ok: false, message: failures.map((failure) => errorText(failure)).join(" ") }
      : { ok: true };
  }

  function reset() {
    updateDraft(savedConfig.current);
    setConfig(savedConfig.current);
    setActionError(null);
    setActionNotice(null);
    setSaveResults({});
  }

  useLeaveGuard(dirty, { save, discard: reset, running: runningSave.current });

  function chooseSearchResult(entry: SettingsEntry) {
    // Staying in the current section keeps the query and its results.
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
    if (event.key === "ArrowDown" && results.length) {
      event.preventDefault();
      firstResult.current?.focus();
      return;
    }
    if (event.key === "Enter" && results.length) {
      event.preventDefault();
      chooseSearchResult(results[0].entry);
    }
  }

  function errorText(error: LauncherError) {
    const key = [`settings:errors.${error.code}`, `shell:errors.${error.code}`].find((key) => i18n.exists(key));
    return key ? t(key, localizedErrorParams(error.code, error.params, t)) : t("common:errors.internalUnexpected");
  }
  // A saved scope confirms with a toast; only what failed stays in the save bar.
  const saveFailures = ([
    ["appearance", "settings:saveResult.appearanceFailed"],
    ["other", "settings:saveResult.otherFailed"],
  ] as const).flatMap(([scope, failed]) => {
    const result = saveResults[scope];
    return result ? [`${t(failed)} ${errorText(result.error)}`] : [];
  });

  function revealFocusedControl(event: FocusEvent<HTMLDivElement>) {
    const bar = saveBar.current;
    const target = event.target;
    if (!bar || !(target instanceof HTMLElement) || bar.contains(target)) return;
    const scroller = event.currentTarget.closest<HTMLElement>(".vx-app-main");
    if (!scroller?.contains(target) || target.closest("dialog")) return;
    // Tab can focus a control already inside the viewport but covered by the sticky bar.
    requestAnimationFrame(() => {
      if (document.activeElement !== target || !bar.isConnected) return;
      const control = target.getBoundingClientRect();
      const save = bar.getBoundingClientRect();
      if (control.right <= save.left || control.left >= save.right) return;
      const clearance = parseFloat(getComputedStyle(scroller).scrollPaddingBottom) || 0;
      const overlap = control.bottom - Math.min(save.top, scroller.getBoundingClientRect().bottom) + clearance;
      if (overlap > 0) scroller.scrollBy({ top: overlap, behavior: "instant" });
    });
  }

  const sectionProps = {
    config: draft,
    onChange,
    onPersisted,
    onPersistedPatch,
    onError,
    onNotice,
    onReload: reload,
  };

  return (
    <PageShell className="vx-settings-page" onFocusCapture={revealFocusedControl}>
      <PageHeader title={t("settings:title")} description={t("settings:subtitle")} actions={
        dirty ? null : (
          <div className="vx-action-row vx-settings-save">
            <Button variant="ghost" icon={<RotateCcw size={15} />} disabled={!dirty || saving} onClick={reset}>{t("settings:reset")}</Button>
            <Button variant="primary" icon={<Save size={15} />} loading={saving} disabled={!dirty} onClick={() => void save()}>{t("settings:save")}</Button>
          </div>
        )
      } />
      {actionError ? <p className="vx-settings-error" role="alert">{errorText(actionError)}</p> : null}
      {actionNotice ? <p className="vx-settings-notice" role="status">{t(`settings:notice.${actionNotice.code}`, actionNotice.params)}</p> : null}
      <div ref={layout} className="vx-settings-layout vx-workspace">
        <div className="vx-settings-rail">
          <div className="vx-settings-search" role="search">
            <input
              type="search"
              aria-label={t("settings:search.label")}
              placeholder={t("settings:search.placeholder")}
              aria-controls={results.length ? "vx-settings-search-results" : undefined}
              value={query}
              autoComplete="off"
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={onSearchKeyDown}
            />
            <p className="sr-only" role="status" aria-live="polite" data-testid="settings-search-status">
              {searchStatus}
            </p>
            {trimmedQuery ? (
              results.length ? (
                <ul id="vx-settings-search-results" className="vx-settings-search-results" aria-label={t("settings:search.results")}>
                  {results.map((result, index) => (
                    <li key={`${result.entry.section}-${result.entry.target}-${result.entry.labelKey}`}>
                      <button ref={index === 0 ? firstResult : undefined} type="button"
                        data-settings-result={result.entry.target} onClick={() => chooseSearchResult(result.entry)}>
                        <span className="vx-settings-search-result__label">{result.label}</span>
                        <span className="vx-settings-search-result__section">{result.sectionLabel}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              ) : <p className="vx-settings-search-empty">{t("settings:search.noMatch")}</p>
            ) : null}
          </div>
          <RailNav className="vx-settings-nav" label={t("settings:sections")} value={section} onChange={setSection}
            options={settingsSectionRegistry.enabled({}).map((item) => {
              const Icon = sectionIcons[item.id as Section];
              return { value: item.id as Section, icon: <Icon size={ICON.md} aria-hidden="true" />, label: t(item.labelKey.replace(/^settings\./, ""), { ns: "settings" }) };
            })} />
        </div>
        <div className="vx-settings-content vx-panel">
          <SectionPanel selectionKey={section} className="vx-settings-content__inner">
            <LeaveGuardScope scope={sectionGuard}>
              {section === "general" ? <GeneralSettings {...sectionProps} /> : null}
              {section === "appearance" ? <AppearanceSettings {...sectionProps} /> : null}
              {section === "game" ? <GameSettings {...sectionProps} /> : null}
              {section === "java" ? <JavaSettings {...sectionProps} /> : null}
              {section === "downloads" ? <DownloadSettings {...sectionProps} savedConfig={savedConfig.current} /> : null}
              {section === "assistant" ? <AssistantSettings {...sectionProps} savedConfig={savedConfig.current} onOpenAssistant={onOpenAssistant} /> : null}
              {section === "about" ? <AboutSettings {...sectionProps} focusUpdates={focusUpdates} onFocusHandled={focusHandled} /> : null}
            </LeaveGuardScope>
          </SectionPanel>
        </div>
      </div>
      {dirty ? (
        <div ref={saveBar} className="vx-settings-sticky-save">
          {saveFailures.length ? (
            <p className="vx-settings-error" role="alert">{saveFailures.join(" ")}</p>
          ) : (
            <p className="vx-settings-dirty" role="status">{t("settings:unsaved")}</p>
          )}
          <Button variant="ghost" icon={<RotateCcw size={15} />} disabled={saving} onClick={reset}>{t("settings:reset")}</Button>
          <Button variant="primary" icon={<Save size={15} />} loading={saving} onClick={() => void save()}>{t("settings:save")}</Button>
        </div>
      ) : null}
    </PageShell>
  );
}
