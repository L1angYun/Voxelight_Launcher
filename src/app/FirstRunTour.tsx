import { useOverlayGlass } from "../visual/glass/glassContext";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { afterOverlayExit } from "./modalPresence";
import { useTranslation } from "react-i18next";
import { Cpu, Download, FolderOpen, Globe, Layers, Library, LogIn, Monitor, Moon, Mountain, Play, Plus, Radar, RefreshCw, RotateCcw, Search, Settings, Sun, Sunrise, UserPlus, UserRound, Users } from "lucide-react";
import { Button } from "../components/ui/Button";
import { ChoiceCard, ChoiceGroup } from "../components/ui/ChoiceCard";
import { LumenStar } from "../components/ui/LumenStar";
import { StatusMark, type StatusMarkState } from "../components/ui/StatusMark";
import { PlayerAvatar } from "../components/PlayerAvatar";
import { LoginDialog } from "../features/accounts/LoginDialog";
import { PurchaseNote } from "../features/accounts/PurchaseNote";
import { Notice } from "../components/ui/Notice";
import { Collapse } from "../components/ui/Collapse";
import { focusOrder } from "../components/ui/focusOrder";
import { Segmented } from "../components/ui/Segmented";
import { Select } from "../components/ui/Select";
import { useWorldAvailability, useWorldPaused } from "../components/world/worldAvailability";
import { useIntroStage } from "../components/world/introStage";
import { canReplayWorldIntro, requestWorldIntroReplay } from "../components/world/worldReplay";
import { LOCALE_LABELS, SUPPORTED_LOCALES } from "../i18n";
import { useMotionTier } from "../design/useMotionTier";
import { useAppearance } from "./AppearanceProvider";
import { normalizeError } from "../lib/errors";
import {
  command,
  desktop,
  type AppearancePatch,
  type Config,
  type DetectedProxy,
  type JavaRuntime,
  type LocalProxyReport,
  type MemoryOverview,
} from "../lib/launcher";
import { useLauncher } from "./controller/LauncherProvider";
import { assistantShortcut } from "./useShortcuts";
import { SetupProgress } from "./SetupProgress";
import { UpdateHighlights, UpdateStart, UpdateTourGate, updateSteps, updateTourDue } from "./UpdateTour";
import "./tour.css";

const oobeSteps = (["welcome", "account", "environment", "lumen", "ready"] as const).map((id) => ({
  id,
  titleKey: `shell:tour.oobe.${id}.title`,
  bodyKey: `shell:tour.oobe.${id}.body`,
  shortKey: `shell:tour.oobe.${id}.short`,
}));

const themeChoices = [
  { value: "system", icon: Monitor },
  { value: "dark", icon: Moon },
  { value: "light", icon: Sun },
] as const;

const sceneChoices = [
  { value: "horizon", icon: Sunrise },
  { value: "massif", icon: Mountain },
] as const;

/** Players listed on the card before the rest are counted. */
const SHOWN_PLAYERS = 3;

const destinationItems = [
  { id: "home", icon: Play },
  { id: "library", icon: Library },
  { id: "discover", icon: Globe },
  { id: "multiplayer", icon: Users },
  { id: "settings", icon: Settings },
] as const;

const barLayerItems = [
  { id: "search", icon: Search },
  { id: "downloads", icon: Download },
  { id: "accounts", icon: UserRound },
] as const;

function proxyHostKey(host: string) {
  const name = host.trim().toLowerCase();
  if (!/^\[[\da-f:.]+\]$/.test(name)) return name;
  // Detection compresses IPv6 addresses. A saved host can still be expanded.
  try {
    return new URL(`http://${name}`).hostname;
  } catch {
    return name;
  }
}

const COVERED = ".vx-skip-link, .vx-app-body > :not(.vx-window-chrome), .vx-window-chrome__bar > :not(.vx-window-chrome__identity, .vx-window-chrome__controls)";

/** A drawer that was open under the setup is still the active layer. */
function focusCoveredLayer() {
  (document.querySelector<HTMLElement>('.vx-app-body [role="dialog"][aria-modal="true"]')
    ?? document.querySelector<HTMLElement>("main"))?.focus({ preventScroll: true });
}

export function FirstRunTour({
  reopen = false,
  deferUpdate = false,
  onDismissed,
  onSetUpLumen,
  onInstallVersion,
}: {
  reopen?: boolean;
  deferUpdate?: boolean;
  onDismissed?: () => void;
  onSetUpLumen?: () => void;
  /** Leads on to installing a first version once the setup is saved. */
  onInstallVersion?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { bootstrapped, config, data, setConfig, saveConfig, setTourCompleted, refresh } = useLauncher();
  const { tier, sceneStatic } = useMotionTier();
  const appearance = useAppearance();
  const availability = useWorldAvailability();
  const worldPaused = useWorldPaused();
  const { stage: introStage } = useIntroStage();
  const [step, setStepState] = useState(0);
  /** The furthest step opened, so the way back can also lead forward again. */
  const [reached, setReached] = useState(0);
  /** Which way the last move went: the new step arrives from that side. */
  const [direction, setDirection] = useState<"forward" | "back">("forward");
  const [loginOpen, setLoginOpen] = useState(false);
  const setStep = (next: number) => {
    // Leave the failed action behind, keeping the draft for the next save.
    setUnsaved(null);
    setDirection(next < step ? "back" : "forward");
    setStepState(next);
    setReached((previous) => Math.max(previous, next));
  };
  const [dismissed, setDismissed] = useState(false);
  const [present, setPresent] = useState(false);
  const [draft, setDraft] = useState<Config>(config);
  const [offlineName, setOfflineName] = useState("");
  const [accountBusy, setAccountBusy] = useState(false);
  const [addedPlayer, setAddedPlayer] = useState("");
  const [accountError, setAccountError] = useState<{ key: string; params?: Record<string, unknown> } | null>(null);
  const [javaList, setJavaList] = useState<JavaRuntime[] | null>(null);
  const [javaBusy, setJavaBusy] = useState(desktop);
  const [memoryOverview, setMemoryOverview] = useState<MemoryOverview | null>(null);
  const [proxyReport, setProxyReport] = useState<LocalProxyReport | null>(null);
  const [finishing, setFinishing] = useState(false);
  /** Why the choices could not be saved, and where Finish was going to lead. */
  const [unsaved, setUnsaved] = useState<{ key?: string; params: Record<string, unknown>; after?: () => void } | null>(null);

  const cardRef = useRef<HTMLDivElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const nextRef = useRef<HTMLButtonElement>(null);
  const closing = useRef(false);
  const focusNextAfterBack = useRef(false);
  const initialConfigRef = useRef<Config>(config);
  const draftRef = useRef<Config>(config);
  const appearancePatchRef = useRef<AppearancePatch>({});
  const otherPatchRef = useRef<Partial<Config>>({});
  const prevTourCompleted = useRef(config.tourCompleted);
  const bodyId = useId();
  // Keep the selected steps through the exit animation, even if the write has returned.
  const [update, setUpdate] = useState(false);
  const updateRecorded = useRef(false);
  const startUpdate = useCallback(() => {
    updateRecorded.current = false;
    setStepState(0);
    setUpdate(true);
  }, []);
  const due = updateTourDue(config);
  const steps = update ? updateSteps : oobeSteps;
  const tourOpen = bootstrapped && !dismissed && (reopen || !config.tourCompleted || update);
  const visible = tourOpen && introStage === "off";
  const presenting = visible || (present && introStage === "off");
  useOverlayGlass(cardRef, "sheet", presenting);
  // The setup is modal: what it covers cannot be reached or read behind it. The title
  // bar keeps its window buttons and still drags the window; only its pages are locked.
  // First of the effects, so the page is live again before focus returns there.
  useLayoutEffect(() => {
    if (!visible) return;
    const covered = [...document.querySelectorAll<HTMLElement>(COVERED)].filter((element) => !element.inert);
    for (const element of covered) element.inert = true;
    return () => { for (const element of covered) element.inert = false; };
  }, [visible]);
  useLayoutEffect(() => {
    if (visible) {
      setPresent(true);
      return;
    }
    const card = cardRef.current;
    if (!card) {
      setPresent(false);
      return;
    }
    focusCoveredLayer();
    return afterOverlayExit(card, () => setPresent(false), tier === "none" ? 0 : undefined);
  }, [tier, visible]);
  const current = steps[step];
  const last = step === steps.length - 1;
  const isLumen = current.id === "lumen";
  const accounts = data?.accounts ?? [];
  const hasMicrosoftAccount = accounts.some((account) => account.type === "microsoft");

  const revertPreview = useCallback(() => {
    if (Object.keys(appearancePatchRef.current).length > 0) {
      setConfig?.(initialConfigRef.current);
      appearancePatchRef.current = {};
    }
    otherPatchRef.current = {};
  }, [setConfig]);

  const acknowledge = useCallback(async () => {
    if (update && updateRecorded.current) return;
    if (update) updateRecorded.current = true;
    try {
      await setTourCompleted(true);
    } catch {
      // Retry on dismissal, but never trap the player here on a failed write.
      updateRecorded.current = false;
    }
  }, [setTourCompleted, update]);

  // Closing the window while reading the update also counts as seeing it.
  // Initial setup still waits for an explicit skip or a successful finish.
  useEffect(() => {
    if (update && visible) void acknowledge();
  }, [acknowledge, update, visible]);

  const skip = useCallback((after?: () => void) => {
    if (closing.current) return;
    closing.current = true;
    revertPreview();
    setUnsaved(null);
    setDismissed(true);
    onDismissed?.();
    after?.();
    void acknowledge();
  }, [acknowledge, onDismissed, revertPreview]);

  const finish = useCallback(async (after?: () => void) => {
    if (closing.current) return;
    closing.current = true;
    setFinishing(true);
    setUnsaved(null);
    try {
      // What is saved becomes the new starting point, so a retry sends only the rest.
      if (Object.keys(appearancePatchRef.current).length > 0) {
        const appearancePatch = { ...appearancePatchRef.current };
        initialConfigRef.current = await saveConfig({ ...initialConfigRef.current, ...appearancePatch }, { appearancePatch });
        appearancePatchRef.current = {};
      }
      if (Object.keys(otherPatchRef.current).length > 0) {
        // Player can save a client ID independently of this tour's preview.
        const saved = await command<Config>("get_config");
        initialConfigRef.current = await saveConfig({ ...saved, ...otherPatchRef.current }, { preserveAppearance: true });
        otherPatchRef.current = {};
      }
    } catch (cause) {
      // The choices stay on the card: the user retries, or leaves without them.
      closing.current = false;
      const { code, params } = normalizeError(cause);
      const key = [`shell:errors.${code}`, `settings:errors.${code}`].find((candidate) => i18n.exists(candidate));
      setUnsaved({ key, params, after });
      return;
    } finally {
      setFinishing(false);
    }
    setDismissed(true);
    onDismissed?.();
    after?.();
    void acknowledge();
  }, [acknowledge, i18n, onDismissed, saveConfig]);

  const skipRef = useRef(skip);
  skipRef.current = skip;

  const goBack = () => {
    if (step === 0) return;
    focusNextAfterBack.current = step === 1;
    setStep(step - 1);
  };

  const themeOriginRef = useRef<{ x: number; y: number } | undefined>(undefined);
  function previewAppearance<K extends keyof AppearancePatch>(key: K, value: NonNullable<AppearancePatch[K]>) {
    if (Object.is(draftRef.current[key], value)) return;
    const next = { ...draftRef.current, [key]: value };
    draftRef.current = next;
    setDraft(next);
    if (Object.is(initialConfigRef.current[key], value)) {
      delete appearancePatchRef.current[key];
    } else {
      appearancePatchRef.current[key] = value;
    }
    setConfig?.(next);
  }

  function setDownloadSource(source: Config["downloadSource"]) {
    const next = { ...draftRef.current, downloadSource: source };
    draftRef.current = next;
    setDraft(next);
    if (initialConfigRef.current.downloadSource === source) {
      delete otherPatchRef.current.downloadSource;
    } else {
      otherPatchRef.current.downloadSource = source;
    }
  }

  async function addOfflinePlayer() {
    const trimmed = offlineName.trim();
    if (!/^[A-Za-z0-9_]{3,16}$/.test(trimmed)) {
      setAccountError({ key: "shell:tour.oobe.account.invalidName" });
      setAddedPlayer("");
      return;
    }
    const fromButton = document.activeElement instanceof HTMLButtonElement;
    setAccountBusy(true);
    setAccountError(null);
    setAddedPlayer("");
    try {
      await command("add_offline_account", { username: trimmed });
      setOfflineName("");
      setAddedPlayer(trimmed);
      // The emptied name turns the pressed button off; the next step is Next.
      if (fromButton) nextRef.current?.focus({ preventScroll: true });
      await refresh();
    } catch (cause) {
      const err = normalizeError(cause);
      const key = [`accounts:errors.${err.code}`, `shell:errors.${err.code}`, `settings:errors.${err.code}`].find((candidate) => i18n.exists(candidate));
      setAccountError({ key: key ?? "common:errors.internalUnexpected", params: err.params });
    } finally {
      setAccountBusy(false);
    }
  }

  function adoptLocalProxy(proxy: DetectedProxy) {
    const next = {
      ...draftRef.current,
      proxyMode: "custom",
      proxyScheme: proxy.scheme,
      proxyHost: proxy.host,
      proxyPort: proxy.port,
    };
    draftRef.current = next;
    setDraft(next);
    otherPatchRef.current.proxyMode = "custom";
    otherPatchRef.current.proxyScheme = proxy.scheme;
    otherPatchRef.current.proxyHost = proxy.host;
    otherPatchRef.current.proxyPort = proxy.port;
  }

  const probeGenRef = useRef(0);
  const probeInFlightRef = useRef(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      probeGenRef.current += 1;
    };
  }, []);

  const probeEnvironment = useCallback(async () => {
    if (!desktop || probeInFlightRef.current) return;
    const gen = ++probeGenRef.current;
    probeInFlightRef.current = true;
    setJavaBusy(true);
    const current = () => mountedRef.current && gen === probeGenRef.current;
    // Re-scan becomes available as soon as Java detection finishes.
    const javaDetection = command<JavaRuntime[]>("detect_java").catch(() => null);
    void command<MemoryOverview>("get_memory_overview").then((mem) => {
      if (current()) setMemoryOverview(mem);
    }).catch(() => {});
    void command<LocalProxyReport>("detect_local_proxies").then((proxies) => {
      if (current()) setProxyReport(proxies);
    }).catch(() => {});
    const javas = await javaDetection;
    probeInFlightRef.current = false;
    if (!current()) return;
    if (javas) setJavaList(javas);
    setJavaBusy(false);
  }, []);

  useLayoutEffect(() => {
    if (reopen) {
      setUpdate(false);
      setDismissed(false);
    }
  }, [reopen]);

  // Re-open OOBE immediately when factory reset sets tourCompleted back to false.
  useLayoutEffect(() => {
    if (prevTourCompleted.current && !config.tourCompleted) {
      setUpdate(false);
      setDismissed(false);
    }
    prevTourCompleted.current = config.tourCompleted;
  }, [config.tourCompleted]);

  useLayoutEffect(() => {
    if (!tourOpen) return;
    setStepState(0);
    setReached(0);
    setDirection("forward");
    setLoginOpen(false);
    setUnsaved(null);
    initialConfigRef.current = config;
    draftRef.current = config;
    appearancePatchRef.current = {};
    otherPatchRef.current = {};
    setDraft(config);
    setAddedPlayer("");
    setAccountError(null);
    setOfflineName("");
    setJavaList(null);
    setJavaBusy(desktop);
    setMemoryOverview(null);
    setProxyReport(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- snapshot once per tour, including across intro replay
  }, [tourOpen]);

  useEffect(() => {
    if (visible && current.id === "environment" && javaList === null && desktop) {
      void probeEnvironment();
    }
  }, [visible, current.id, javaList, probeEnvironment]);

  useLayoutEffect(() => {
    if (!visible) return;
    closing.current = false;
    const focusCard = () => {
      const target = headingRef.current?.isConnected ? headingRef.current : cardRef.current;
      if (target?.isConnected) target.focus({ preventScroll: true });
    };
    focusCard();
    const closingDialog = document.querySelector<HTMLDialogElement>("dialog[open]");
    const finishDialogClose = () => {
      if (document.querySelector("dialog[open]")) return;
      focusCard();
    };
    closingDialog?.addEventListener("close", finishDialogClose, { once: true });
    return () => {
      closingDialog?.removeEventListener("close", finishDialogClose);
      focusCoveredLayer();
    };
  }, [visible]);

  // The step body is keyed so each step replays its entrance, which also
  // remounts the heading. If focus was resting there it is dropped to <body>
  // or a detached node; return it to the new heading so a step change never
  // leaves the card.
  useLayoutEffect(() => {
    if (!visible) return;
    const active = document.activeElement;
    if (active && active !== document.body && active !== document.documentElement && active.isConnected) return;
    const target = headingRef.current?.isConnected ? headingRef.current : cardRef.current;
    target?.focus({ preventScroll: true });
  }, [step, visible]);

  useLayoutEffect(() => {
    if (!focusNextAfterBack.current) return;
    focusNextAfterBack.current = false;
    nextRef.current?.focus({ preventScroll: true });
  }, [step]);

  useEffect(() => {
    if (!visible) return;
    function onKeyDown(event: KeyboardEvent) {
      // A dialog on top of the setup owns the keyboard until it closes.
      if (event.defaultPrevented || document.querySelector("dialog[open]")) return;
      if (event.key === "Escape") {
        event.preventDefault();
        // Only the final setup step owns choices Escape must not discard.
        if (update || !last) skipRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const card = cardRef.current;
      if (!card) return;
      const items = focusOrder(card);
      if (!items.length) {
        event.preventDefault();
        card.focus({ preventScroll: true });
        return;
      }
      const first = items[0];
      const lastItem = items[items.length - 1];
      const active = document.activeElement;
      // Outside the card, or on the card frame, Tab enters the controls from
      // the matching end.
      if (!card.contains(active) || active === card) {
        event.preventDefault();
        (event.shiftKey ? lastItem : first).focus();
        return;
      }
      // A non-tabbable target inside the card (the step title) keeps reading
      // order: Tab moves to the next control after it, Shift+Tab to the one
      // before it, and only the ends wrap.
      if (active && !items.includes(active as HTMLElement)) {
        const position = (item: HTMLElement) => active.compareDocumentPosition(item);
        const target = event.shiftKey
          ? items.filter((item) => position(item) & Node.DOCUMENT_POSITION_PRECEDING).pop() ?? lastItem
          : items.find((item) => position(item) & Node.DOCUMENT_POSITION_FOLLOWING) ?? first;
        event.preventDefault();
        target.focus();
        return;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        lastItem.focus();
      } else if (!event.shiftKey && active === lastItem) {
        event.preventDefault();
        first.focus();
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [visible, update, last]);

  if (!presenting) {
    return bootstrapped && !dismissed && !reopen && due && !deferUpdate && introStage === "off"
      ? <UpdateTourGate onReady={startUpdate} />
      : null;
  }

  const gb = new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 });
  const highestJava = javaList && javaList.length > 0
    ? Math.max(...javaList.map((item) => item.major))
    : null;
  const canReplayIntro = canReplayWorldIntro({
    effects: draft.effects === "lite" || appearance.effects === "lite" ? "lite" : "full",
    material: draft.worldMaterial,
    scene: draft.worldScene,
    reducedMotion: Boolean(appearance.reducedMotion),
    highContrast: Boolean(appearance.highContrast),
    sceneStatic,
    availability,
    paused: worldPaused,
  });

  const destinationLabels = {
    home: t("common:navigation.home"),
    library: t("common:navigation.library"),
    discover: t("common:navigation.discover"),
    multiplayer: t("common:navigation.multiplayer"),
    settings: t("common:navigation.settings"),
  } as const;
  const destinationBodies = {
    home: t("shell:tour.steps.home.body"),
    library: t("shell:tour.steps.library.body"),
    discover: t("shell:tour.steps.discover.body"),
    multiplayer: t("shell:tour.steps.multiplayer.body"),
    settings: t("shell:tour.steps.settings.body"),
  } as const;
  const barLayerLabels = {
    search: t("shell:topbar.search"),
    downloads: t("common:navigation.downloads"),
    accounts: t("common:navigation.accounts"),
  } as const;
  const barLayerBodies = {
    search: t("shell:tour.steps.search.body"),
    downloads: t("shell:tour.steps.downloads.body"),
    accounts: t("shell:tour.steps.accounts.body"),
  } as const;

  const selectedPlayer = accounts.find((account) => account.isSelected) ?? accounts[0];
  const shownPlayers = accounts.slice(0, SHOWN_PLAYERS);
  const morePlayers = accounts.length - shownPlayers.length;
  const javaState: StatusMarkState = javaBusy ? "busy" : javaList && javaList.length > 0 ? "ok" : "unknown";
  const showNetwork = Boolean(proxyReport) || desktop;
  const candidate = !proxyReport?.systemProxy ? proxyReport?.candidates[0] : undefined;
  const customProxy = draft.proxyMode === "custom" && draft.proxyHost.trim();
  const selectedProxy = Boolean(candidate && customProxy
    && draft.proxyScheme.trim().toLowerCase() === candidate.scheme
    && proxyHostKey(customProxy) === proxyHostKey(candidate.host)
    && draft.proxyPort === candidate.port);
  const proxyStatus = draft.proxyMode === "none"
    ? t("shell:tour.oobe.environment.proxyOff")
    : !proxyReport
      ? t("shell:tour.oobe.environment.proxyChecking")
      : customProxy
        ? t("shell:tour.oobe.environment.proxyCustom", { url: `${draft.proxyScheme}://${customProxy}:${draft.proxyPort}` })
        : proxyReport.systemProxy
          ? t("shell:tour.oobe.environment.proxySystem", { url: proxyReport.systemProxy.url })
          : candidate ? "" : t("shell:tour.oobe.environment.proxyDirect");
  const noVersions = (data?.instances.length ?? 0) === 0;
  const lumenKeys = assistantShortcut(t);
  const finishLabel = update ? "shell:tour.update.finish" : unsaved ? "common:actions.retry" : "shell:tour.finish";
  const advance = () => {
    if (!last) setStep(step + 1);
    else if (update) skip();
    else void finish(unsaved?.after);
  };

  return (
    <div className="vx-tour" data-present={visible} inert={!visible || undefined} aria-hidden={!visible || undefined}>
      <div
        ref={cardRef}
        className="vx-tour__card vx-overlay-surface vx-overlay-motion"
        data-present={visible}
        role="dialog"
        aria-modal="true"
        aria-label={t(update ? "shell:tour.update.highlights.title" : "shell:tour.title")}
        aria-describedby={bodyId}
        tabIndex={-1}
        data-motion-tier={tier}
        data-tour-kind={update ? "update" : "setup"}
        data-tour-step={step + 1}
        data-tour-total={steps.length}
      >
        <span className="sr-only" role="status" aria-live="polite" aria-atomic="true">
          {t("shell:tour.announcement", {
            current: step + 1,
            total: steps.length,
            title: t(current.titleKey),
            body: t(current.bodyKey),
          })}
        </span>

        <div className="vx-tour__head">
          <SetupProgress
            steps={steps.map((item) => ({ id: item.id, label: t(item.shortKey) }))}
            current={step}
            reached={reached}
            label={t("shell:tour.step", { current: step + 1, total: steps.length })}
            onSelect={(index) => { if (!finishing) setStep(index); }}
          />
          {last && !update ? null : <Button variant="ghost" size="sm" onClick={() => skip()}>{t("shell:tour.skip")}</Button>}
        </div>

        <div className="vx-tour__scroll" key={current.id} data-direction={direction}>
        <div className="vx-oobe__header">
          <h2 ref={headingRef} className="vx-tour__heading" tabIndex={-1}>{t(last && unsaved ? "shell:tour.unsavedTitle" : current.titleKey)}</h2>
          <p className="vx-tour__body" id={bodyId}>{t(current.bodyKey)}</p>
        </div>

        {current.id === "highlights" ? <UpdateHighlights /> : null}
        {current.id === "start" ? <UpdateStart /> : null}

        {current.id === "welcome" ? (
          <div className="vx-oobe__stack vx-arrive">
            <div
              className="vx-oobe__field"
              onPointerDown={(event) => {
                themeOriginRef.current = { x: event.clientX, y: event.clientY };
              }}
            >
              <span className="vx-oobe__label" id={`${bodyId}-theme`}>{t("settings:fields.theme")}</span>
              <ChoiceGroup
                className="vx-oobe__tiles"
                labelledBy={`${bodyId}-theme`}
                value={draft.theme}
                onChange={(value) => {
                  const origin = themeOriginRef.current;
                  themeOriginRef.current = undefined;
                  const apply = () => previewAppearance("theme", value as Config["theme"]);
                  if (appearance.transitionTheme) appearance.transitionTheme(apply, origin);
                  else apply();
                }}
              >
                {themeChoices.map(({ value, icon: Icon }) => (
                  <ChoiceCard key={value} value={value} className="vx-oobe__tile" icon={<Icon size={18} />} title={t(`settings:theme.${value}`)} />
                ))}
              </ChoiceGroup>
            </div>

            <div className="vx-oobe__field">
              <div className="vx-oobe__row">
                <span className="vx-oobe__label" id={`${bodyId}-scene`}>{t("settings:fields.worldScene")}</span>
                {canReplayIntro ? (
                  <Button
                    variant="ghost"
                    size="sm"
                    icon={<RotateCcw size={14} />}
                    data-world-intro-replay=""
                    aria-label={t("settings:worldPreview.replayIntro")}
                    onClick={requestWorldIntroReplay}
                  >
                    {t("settings:worldPreview.replayIntro")}
                  </Button>
                ) : null}
              </div>
              <ChoiceGroup
                className="vx-oobe__tiles"
                labelledBy={`${bodyId}-scene`}
                value={draft.worldScene}
                onChange={(value) => previewAppearance("worldScene", value as Config["worldScene"])}
              >
                {sceneChoices.map(({ value, icon: Icon }) => (
                  <ChoiceCard key={value} value={value} className="vx-oobe__tile" icon={<Icon size={18} />} title={t(`settings:worldScene.${value}`)} />
                ))}
              </ChoiceGroup>
            </div>

            <div className="vx-oobe__grid">
              <div className="vx-oobe__field">
                <span className="vx-oobe__label">{t("settings:fields.language")}</span>
                <Select
                  aria-label={t("settings:fields.language")}
                  value={draft.language}
                  onChange={(value) => previewAppearance("language", value as Config["language"])}
                  options={[
                    { value: "system", label: t("settings:language.system") },
                    ...SUPPORTED_LOCALES.map((code) => ({ value: code, label: LOCALE_LABELS[code] })),
                  ]}
                />
              </div>
              <div className="vx-oobe__field">
                <span className="vx-oobe__label">{t("settings:fields.worldMaterial")}</span>
                <Segmented
                  semantic="toggle"
                  label={t("settings:fields.worldMaterial")}
                  value={draft.worldMaterial}
                  onChange={(value) => previewAppearance("worldMaterial", value as Config["worldMaterial"])}
                  options={[
                    { value: "lattice", label: t("settings:worldMaterial.lattice") },
                    { value: "solid", label: t("settings:worldMaterial.solid") },
                  ]}
                />
              </div>
              <div className="vx-oobe__field vx-oobe__field--wide">
                <span className="vx-oobe__label">{t("settings:fields.effects")}</span>
                <Segmented
                  semantic="toggle"
                  label={t("settings:fields.effects")}
                  value={draft.effects}
                  onChange={(value) => previewAppearance("effects", value as Config["effects"])}
                  options={[
                    { value: "full", label: t("settings:effects.full") },
                    { value: "lite", label: t("settings:effects.lite") },
                  ]}
                />
              </div>
            </div>
          </div>
        ) : null}

        {current.id === "account" ? (
          <div className="vx-oobe__stack vx-arrive">
            <section className="vx-oobe__panel" aria-labelledby={`${bodyId}-players`}>
              <h3 className="vx-oobe__label" id={`${bodyId}-players`}>{t("shell:tour.oobe.account.existing")}</h3>
              {accounts.length > 0 ? (
                <ul className="vx-oobe__players">
                  {shownPlayers.map((account) => (
                    <li key={account.id} className="vx-oobe__player">
                      <PlayerAvatar skinUrl={account.skinUrl} username={account.username} size={28} />
                      <span className="vx-oobe__player-name">{account.username}</span>
                      <span className="vx-oobe__muted">{t(`accounts:type.${account.type}`, { defaultValue: t("accounts:type.unknown") })}</span>
                    </li>
                  ))}
                  {morePlayers > 0 ? (
                    <li className="vx-oobe__muted">{t("shell:tour.oobe.account.more", { count: morePlayers })}</li>
                  ) : null}
                </ul>
              ) : (
                <p className="vx-oobe__muted">{t("shell:tour.oobe.account.none")}</p>
              )}
            </section>

            <div className="vx-oobe__field">
              <span className="vx-oobe__label">{t("shell:tour.oobe.account.offlineLabel")}</span>
              <form
                className="vx-oobe__inline-form"
                onSubmit={(event) => {
                  event.preventDefault();
                  void addOfflinePlayer();
                }}
              >
                <input
                  aria-label={t("shell:tour.oobe.account.offlineLabel")}
                  placeholder={t("shell:tour.oobe.account.offlinePlaceholder")}
                  value={offlineName}
                  maxLength={16}
                  onChange={(event) => setOfflineName(event.target.value)}
                />
                <Button
                  type="submit"
                  variant="secondary"
                  icon={<UserPlus size={14} />}
                  loading={accountBusy}
                  disabled={!offlineName.trim()}
                >
                  {t("shell:tour.oobe.account.addOffline")}
                </Button>
              </form>
              {addedPlayer ? <p className="vx-oobe__status" role="status">{t("shell:tour.oobe.account.added", { name: addedPlayer })}</p> : null}
              {accountError ? <p className="vx-oobe__error" role="alert">{t(accountError.key, accountError.params)}</p> : null}
              <PurchaseNote hasMicrosoftAccount={hasMicrosoftAccount} />
            </div>

            <div className="vx-oobe__panel vx-oobe__offer">
              <span className="vx-oobe__offer-text">
                <span className="vx-oobe__offer-title">{t("shell:tour.oobe.account.signInTitle")}</span>
                <span className="vx-oobe__muted">{t("shell:tour.oobe.account.signInBody")}</span>
              </span>
              <Button variant="secondary" icon={<LogIn size={14} />} onClick={() => setLoginOpen(true)}>
                {t("shell:tour.oobe.account.signIn")}
              </Button>
            </div>
          </div>
        ) : null}

        {current.id === "environment" ? (
          <div className="vx-oobe__stack vx-arrive">
            <div className="vx-oobe__field">
              <span className="vx-oobe__label">{t("settings:fields.downloadSource")}</span>
              <Segmented
                semantic="toggle"
                label={t("settings:fields.downloadSource")}
                value={draft.downloadSource}
                onChange={(value) => setDownloadSource(value as Config["downloadSource"])}
                options={[
                  { value: "official", label: t("shell:tour.oobe.environment.sources.official") },
                  { value: "auto", label: t("shell:tour.oobe.environment.sources.auto") },
                  { value: "bmclapi", label: t("shell:tour.oobe.environment.sources.bmclapi") },
                ]}
              />
              <p className="vx-oobe__muted vx-settle" key={draft.downloadSource}>
                {t(`shell:tour.oobe.environment.sourceHints.${draft.downloadSource}`)}
              </p>
            </div>

            <ul className="vx-oobe__panel vx-oobe__checks">
              <li className="vx-oobe__check">
                <StatusMark state={javaState} />
                <span className="vx-oobe__check-text">
                  <span className="vx-oobe__check-title"><Cpu size={14} aria-hidden="true" />{t("shell:tour.oobe.environment.javaTitle")}</span>
                  <span className="vx-oobe__muted">
                    {javaBusy
                      ? t("shell:tour.oobe.environment.javaChecking")
                      : javaList && javaList.length > 0 && highestJava
                        ? t("shell:tour.oobe.environment.javaFound", { count: javaList.length, major: highestJava })
                        : t("shell:tour.oobe.environment.javaNone")}
                  </span>
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<RefreshCw size={13} />}
                  loading={javaBusy}
                  onClick={() => void probeEnvironment()}
                >
                  {t("shell:tour.oobe.environment.redetect")}
                </Button>
              </li>

              <li className="vx-oobe__check">
                <StatusMark state="ok" />
                <span className="vx-oobe__check-text">
                  <span className="vx-oobe__check-title"><Layers size={14} aria-hidden="true" />{t("shell:tour.oobe.environment.memoryTitle")}</span>
                  <span className="vx-oobe__muted">
                    {memoryOverview && memoryOverview.totalMb != null && memoryOverview.recommendedMb != null
                      ? t("shell:tour.oobe.environment.memorySummary", {
                        total: gb.format(memoryOverview.totalMb / 1024),
                        recommended: memoryOverview.recommendedMb,
                      })
                      : t("shell:tour.oobe.environment.memoryAuto")}
                  </span>
                </span>
              </li>

              {showNetwork ? (
                <li className="vx-oobe__check">
                  <StatusMark state={proxyReport ? "ok" : "busy"} />
                  <span className="vx-oobe__check-text">
                    <span className="vx-oobe__check-title"><Radar size={14} aria-hidden="true" />{t("shell:tour.oobe.environment.proxyTitle")}</span>
                    <span className="vx-oobe__muted">
                      {proxyStatus}
                      {candidate && !selectedProxy && (
                        <>
                          {proxyStatus && " "}
                          {candidate.source === "environment"
                            ? t("shell:tour.oobe.environment.proxyEnvironmentFound", { url: candidate.url, label: candidate.label })
                            : candidate.label
                              ? t("shell:tour.oobe.environment.proxyLocalFound", { url: candidate.url, label: candidate.label })
                              : t("shell:tour.oobe.environment.proxyLocalFoundPlain", { url: candidate.url })}
                        </>
                      )}
                    </span>
                  </span>
                  {candidate ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={selectedProxy}
                      onClick={() => adoptLocalProxy(candidate)}
                    >
                      {selectedProxy ? t("shell:tour.oobe.environment.proxyApplied") : t("shell:tour.oobe.environment.proxyUse")}
                    </Button>
                  ) : null}
                </li>
              ) : null}

              {draft.gameDirectory ? (
                <li className="vx-oobe__check vx-oobe__path-row">
                  <FolderOpen size={14} aria-hidden="true" />
                  <span className="vx-oobe__check-text">
                    <span className="vx-oobe__check-title">{t("shell:tour.oobe.environment.gameDir")}</span>
                    <code>{draft.gameDirectory}</code>
                  </span>
                </li>
              ) : null}
            </ul>
          </div>
        ) : null}

        {isLumen ? (
          <div className="vx-oobe__stack vx-arrive">
            <div className="vx-oobe__panel vx-oobe__lumen">
              <LumenStar className="vx-oobe__lumen-star" />
              <div className="vx-oobe__lumen-text">
                <p className="vx-oobe__lumen-services">{t("shell:tour.oobe.lumen.services")}</p>
                <ul className="vx-oobe__lumen-points">
                  <li>{t("shell:tour.oobe.lumen.ownKey")}</li>
                  <li>{t("shell:tour.oobe.lumen.readOnly")}</li>
                  <li>{t("shell:tour.oobe.lumen.asksFirst")}</li>
                </ul>
              </div>
            </div>
            <p className="vx-oobe__keys">
              <span>{t("shell:tour.oobe.lumen.openAnyTime")}</span>
              <span className="vx-oobe__combo">
                {lumenKeys.map((key) => <kbd key={key}>{key}</kbd>)}
              </span>
            </p>
            <div className="vx-oobe__lumen-actions">
              <Button variant="secondary" loading={finishing} onClick={() => void finish(onSetUpLumen)}>
                {unsaved ? t("common:actions.retry") : t("shell:tour.oobe.lumen.setUp")}
              </Button>
            </div>
          </div>
        ) : null}

        {current.id === "ready" ? (
          <div className="vx-oobe__stack vx-arrive">
            {noVersions && onInstallVersion ? (
              <div className="vx-oobe__panel vx-oobe__offer">
                <span className="vx-oobe__offer-text">
                  <span className="vx-oobe__offer-title">{t("shell:tour.oobe.ready.installTitle")}</span>
                  <span className="vx-oobe__muted">{t("shell:tour.oobe.ready.installBody")}</span>
                </span>
                <Button variant="secondary" icon={<Plus size={14} />} loading={finishing} onClick={() => void finish(onInstallVersion)}>
                  {t("shell:tour.oobe.ready.install")}
                </Button>
              </div>
            ) : (
              <div className="vx-oobe__chips">
                {selectedPlayer ? <span className="vx-oobe__chip">{selectedPlayer.username}</span> : null}
                <span className="vx-oobe__chip">{t(`settings:theme.${draft.theme}`)}</span>
                <span className="vx-oobe__chip">{t(`settings:worldScene.${draft.worldScene}`)}</span>
                <span className="vx-oobe__chip">{t(`shell:tour.oobe.environment.sources.${draft.downloadSource}`)}</span>
              </div>
            )}
            <div className="vx-oobe__map">
              <section className="vx-oobe__map-group" aria-labelledby="tour-map-destinations">
                <h3 id="tour-map-destinations" className="vx-oobe__map-heading">
                  {t("shell:tour.destinations")}
                </h3>
                <ul className="vx-oobe__map-list">
                  {destinationItems.map((item) => {
                    const Icon = item.icon;
                    return (
                      <li key={item.id} className="vx-oobe__map-item" data-tour-destination={item.id}>
                        <span className="vx-oobe__map-icon" aria-hidden="true">
                          <Icon size={16} />
                        </span>
                        <span className="vx-oobe__map-text">
                          <span className="vx-oobe__map-title">{destinationLabels[item.id]}</span>
                          <span className="vx-oobe__map-body">{destinationBodies[item.id]}</span>
                        </span>
                      </li>
                    );
                  })}
                </ul>
              </section>
              <section className="vx-oobe__map-group" aria-labelledby="tour-map-bar">
                <h3 id="tour-map-bar" className="vx-oobe__map-heading">
                  {t("shell:tour.barLayers")}
                </h3>
                <ul className="vx-oobe__map-list">
                  {barLayerItems.map((item) => {
                    const Icon = item.icon;
                    return (
                      <li key={item.id} className="vx-oobe__map-item" data-tour-layer={item.id}>
                        <span className="vx-oobe__map-icon" aria-hidden="true">
                          <Icon size={16} />
                        </span>
                        <span className="vx-oobe__map-text">
                          <span className="vx-oobe__map-title">{barLayerLabels[item.id]}</span>
                          <span className="vx-oobe__map-body">{barLayerBodies[item.id]}</span>
                        </span>
                      </li>
                    );
                  })}
                </ul>
              </section>
            </div>
          </div>
        ) : null}
        </div>

        <Collapse open={Boolean(unsaved)} className="vx-tour__unsaved-slot">
          {unsaved ? (
            <Notice className="vx-tour__unsaved" tone="danger" actions={
              <Button variant="secondary" size="sm" onClick={() => skip(unsaved.after)}>{t("shell:tour.leaveUnsaved")}</Button>
            }>
              {t("shell:tour.unsaved")}{unsaved.key ? ` ${t(unsaved.key, unsaved.params)}` : ""}
            </Notice>
          ) : null}
        </Collapse>
        <div className="vx-tour__actions">
          <Button variant="ghost" disabled={step === 0 || finishing} onClick={goBack}>
            {t("shell:tour.back")}
          </Button>
          <Button ref={nextRef} variant="primary" loading={finishing} onClick={advance}>
            {t(last ? finishLabel : "shell:tour.next")}
          </Button>
        </div>
      </div>
      {loginOpen ? (
        <LoginDialog
          open
          onOpenChange={setLoginOpen}
          config={config}
          builtinClientId={data?.capabilities.microsoftBuiltinClientId === true}
          hasMicrosoftAccount={hasMicrosoftAccount}
          onChanged={async () => { await refresh(); }}
        />
      ) : null}
    </div>
  );
}
