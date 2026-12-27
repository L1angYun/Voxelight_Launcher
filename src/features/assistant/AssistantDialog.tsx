import { useCallback, useEffect, useLayoutEffect, useId, useMemo, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import { exitHandoff } from "../../app/exitWrites";
import { createPortal } from "react-dom";
import { useMotionTier } from "../../design/useMotionTier";
import { MOTION } from "../../design/motion";
import { useNewConversationFlight } from "./useNewConversationFlight";
import {
  ConversationTabs, useConversations, useConversationSwitch, conversationVisual,
  type ConversationVisual, type ThreadSummary,
} from "./ConversationDeck";
import { useTranslation } from "react-i18next";
import { AlertTriangle, Check, ChevronRight, Lock, Maximize2, Minimize2, Plus, Send, Sparkles, Trash2, Wrench, X } from "lucide-react";
import { command } from "../../lib/launcher";
import { notifyLumen, useNotificationClick } from "../../app/notifications";
import { playSound } from "../../lib/sounds";
import {
  assistantChat, assistantWake, cancelAssistantSession, getAssistantReasoning, listProfiles, listenAssistantChildren, onProfileTested, openAssistantSession,
  resumeAssistantTurn, retryAssistantAnswer, setDefaultProfile, updateProfile,
} from "../../lib/assistantCommands";
import { composing } from "../../lib/composition";
import { normalizeError, LauncherError } from "../../lib/errors";
import { Badge } from "../../components/ui/Badge";
import { Button, IconButton } from "../../components/ui/Button";
import { Collapse } from "../../components/ui/Collapse";
import { Dialog } from "../../components/ui/Dialog";
import { LumenMark, LumenStar } from "../../components/ui/LumenStar";
import { MarkdownText } from "../../components/ui/MarkdownText";
import { Notice } from "../../components/ui/Notice";
import { Select } from "../../components/ui/Select";
import { StatusMark } from "../../components/ui/StatusMark";
import { StepTrajectory } from "../../components/ui/StepTrajectory";
import { useLumen, type LumenWakeRequest } from "../../app/controller/LumenProvider";
import { localizedErrorParams } from "../../lib/errorReasons";
import { ICON } from "../../design/icons";
import type {
  ApprovalDetailField,
  AssistantChildProgress,
  AssistantStatus,
  ReasoningView,
  AssistantAnswerRetry,
  AssistantTurnResume,
  AssistantTurnResponse,
  ChatMessage,
  ModelProfile,
  ProfileStatus,
  ProfileList,
  PendingToolCall,
  ToolTraceItem,
} from "../../lib/assistantTypes";
import { serviceWords } from "./serviceWords";
import { ChildReport } from "./ChildReport";
import { mapTraceStatus, visibleSummary } from "./traceSteps";
import { useLumenFlight } from "./useLumenFlight";
import { ChildLine } from "./ChildLine";
import { useAssistantGlide } from "./useAssistantGlide";
import { useFollowLatest } from "./useFollowLatest";
import { useSentMessage } from "./useSentMessage";
import { CUSTOM_PRESET, presetFor } from "../settings/assistantPresets";
import { useFinalInk, type InkHandoff } from "./streamInk";
import { createLiveAnswer, LiveAnswer } from "./LiveAnswer";
import { ImageStrip, type Preview } from "./ImageStrip";
import { useImageDraft, type DraftImage } from "./useImageDraft";
import { fitsChat, saveRows, useImageHistory, useSaveChat, type History, type SavedChat } from "./imageHistory";
import "./assistant.css";

interface TranscriptEntry extends ChatMessage {
  images?: DraftImage[];
  imageState?: "pending" | "declined";
  id: string;
  traces?: ToolTraceItem[];
  steps?: ReasoningView[];
  sessionId?: string;
  /** The model stopped at its length limit; what it wrote is shown with this note. */
  cutOff?: LauncherError;
  /** How far the preview got; its length is 0 when the reply came in one piece. */
  streamed?: InkHandoff;
  repairable?: boolean;
}

/** Keep the text at its preview position when the final tool and reasoning rows arrive. */
function MessageText({ entry }: { entry: TranscriptEntry }) {
  const ink = useFinalInk(entry.streamed);
  if (!entry.content) return null;
  return entry.role === "assistant" ? (
    <MarkdownText ref={ink} text={entry.content} headingLevel={2} lineBreaks
      className="vx-assistant-message__body vx-assistant-message__body--markdown" />
  ) : <p className="vx-assistant-message__body">{entry.content}</p>;
}

/** Why a conversation ended: another service, a fresh start (the dialog
    closed, or a failure that cannot be retried), or Lumen's own limit. The profile names the service the next one uses. */
type BoundaryReason = "service" | "fresh" | "limit";
type TranscriptItem =
  | TranscriptEntry
  | { id: string; role: "boundary"; reason: BoundaryReason; profileId?: string }
  | { id: string; role: "wake" }
  | { id: string; role: "auto" }
  | { id: string; role: "condensed"; recap: string };
type ChildWatch = Awaited<ReturnType<typeof listenAssistantChildren>>;
interface RepairTarget {
  instanceId: string;
  service: string;
  permission: "controlled" | "fullAccess";
}

interface RepairOffer {
  target: RepairTarget;
  entryId: string;
  wakeId: string;
  expires: number;
  draft?: string;
}

/** An explicit Auto retry changes this conversation only. */
type Retryable =
  | { kind: "prompt"; prompt: string; images?: DraftImage[]; entryId: string; useAuto?: boolean; suggested?: boolean }
  | { kind: "wake"; prompt: string; crashName?: string; crashInstance?: string; useAuto?: boolean }
  | { kind: "retry"; request: AssistantAnswerRetry };
type TurnAction = Retryable | { kind: "resume"; request: AssistantTurnResume };

/** Rust lets a conversation go 30 minutes after its last turn. A minute less
    here, so a message is never sent into one that is just expiring. */
const CONVERSATION_IDLE_MS = 29 * 60 * 1000;

const SWITCH_OFFSET_PX = MOTION.conversation.offsetPx;
const SWITCH_OUT_MS = MOTION.duration.exit * 1000;
const SWITCH_IN_MS = MOTION.launch.inMs;
const SWITCH_EASE = `cubic-bezier(${MOTION.ease.join(",")})`;
const SWITCH_EASE_EXIT = `cubic-bezier(${MOTION.easeExit.join(",")})`;

function readLayerStart(element: HTMLElement) {
  const style = getComputedStyle(element);
  const opacity = Number.parseFloat(style.opacity);
  let x = 0;
  if (style.transform && style.transform !== "none") {
    const match = /^matrix(3d)?\((.+)\)$/.exec(style.transform);
    if (match) {
      const values = match[2].split(",").map(Number);
      x = match[1] ? values[12] : values[4];
    }
  }
  return { opacity: Number.isFinite(opacity) ? opacity : 1, x };
}

const CONTEXT_PAGES = ["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"] as const;
type ContextPage = (typeof CONTEXT_PAGES)[number];

interface DialogContext {
  page: ContextPage | null;
  instanceName: string | null;
}

/** The shell writes the current destination on `.vx-app-body`; read it without a new global store. */
function readContextPage(): ContextPage | null {
  if (typeof document === "undefined") return null;
  const value = document.querySelector<HTMLElement>(".vx-app-body")?.dataset.currentPage
    ?? document.querySelector<HTMLElement>("#main-content")?.dataset.currentPage;
  return CONTEXT_PAGES.includes(value as ContextPage) ? value as ContextPage : null;
}

/** The bar's instance anchor already holds the current instance; use its name when it has one. */
function readInstanceName(currentInstanceLabel: string): string | null {
  if (typeof document === "undefined") return null;
  const name = document.querySelector<HTMLElement>(".vx-topbar__instance-name")?.textContent?.trim();
  return name && name !== currentInstanceLabel ? name : null;
}

function readDialogContext(currentInstanceLabel: string): DialogContext {
  return { page: readContextPage(), instanceName: readInstanceName(currentInstanceLabel) };
}

function useDialogContext(open: boolean, currentInstanceLabel: string): DialogContext {
  const [context, setContext] = useState<DialogContext>(() => readDialogContext(currentInstanceLabel));
  useEffect(() => {
    if (!open) return;
    setContext(readDialogContext(currentInstanceLabel));
    if (typeof MutationObserver === "undefined") return;
    const host = document.querySelector<HTMLElement>(".vx-app-body");
    if (!host) return;
    const observer = new MutationObserver(() => setContext(readDialogContext(currentInstanceLabel)));
    observer.observe(host, { attributes: true, attributeFilter: ["data-current-page"] });
    return () => observer.disconnect();
  }, [open, currentInstanceLabel]);
  return context;
}

function formatArgValue(value: unknown): string {
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return JSON.stringify(value);
}

/** What Lumen thought before an answer: one closed row with the time and
    tokens; opening it asks Rust for the text, closing it lets the text go. */
function ReasoningRow({ steps, sessionId }: { steps: ReasoningView[]; sessionId?: string }) {
  const { t, i18n } = useTranslation();
  const panelId = useId();
  const [open, setOpen] = useState(false);
  const [texts, setTexts] = useState<string[] | null>(null);
  const [loading, setLoading] = useState(false);
  const request = useRef(0);
  const durations = steps.filter((step) => step.durationMs !== undefined);
  const counted = steps.filter((step) => step.tokens !== undefined);
  const textual = steps.filter((step) => step.hasText);
  if (!durations.length && !counted.length && !textual.length) return null;
  const ms = durations.reduce((sum, step) => sum + (step.durationMs ?? 0), 0);
  const tokens = counted.reduce((sum, step) => sum + (step.tokens ?? 0), 0);
  const seconds = new Intl.NumberFormat(i18n.language, { maximumFractionDigits: ms < 10_000 ? 1 : 0 }).format(ms / 1000);
  // No time is made up: without one the row names what was kept.
  const summaryOnly = steps.every((step) => step.kind !== "full");
  const label = durations.length ? t("shell:assistant.reasoning.thoughtFor", { seconds })
    : t(summaryOnly && textual.length ? "shell:assistant.reasoning.summary" : "shell:assistant.reasoning.thought");
  const tokenLabel = counted.length
    ? t("shell:assistant.reasoning.tokens", { count: tokens, tokens: new Intl.NumberFormat(i18n.language).format(tokens) })
    : null;
  const canOpen = Boolean(sessionId) && textual.length > 0;
  const summary = (
    <>
      <span>{label}</span>
      {tokenLabel ? <span className="vx-assistant-reasoning__tokens">{tokenLabel}</span> : null}
    </>
  );

  async function toggle() {
    const ticket = ++request.current;
    if (open) {
      setOpen(false);
      setTexts(null);
      setLoading(false);
      return;
    }
    setOpen(true);
    setLoading(true);
    const found: string[] = [];
    for (const step of textual) {
      try {
        const text = await getAssistantReasoning(sessionId!, step.stepId);
        if (text?.trim()) found.push(text.trim());
      } catch {
        // A step Rust no longer holds is simply missing.
      }
      if (ticket !== request.current) return;
    }
    setTexts(found);
    setLoading(false);
  }

  return (
    <div className="vx-assistant-reasoning" data-open={open ? "true" : "false"}>
      {canOpen ? (
        <button type="button" className="vx-assistant-reasoning__toggle" aria-expanded={open} aria-controls={panelId}
          onClick={() => void toggle()}>
          <ChevronRight size={ICON.sm} aria-hidden="true" className="vx-assistant-reasoning__chevron" />
          {summary}
        </button>
      ) : (
        <span className="vx-assistant-reasoning__summary">{summary}</span>
      )}
      {open ? (
        <div id={panelId} className="vx-assistant-reasoning__text" aria-busy={loading || undefined}>
          {loading ? <span>{t("common:status.loading")}</span>
            : texts?.length ? texts.map((text, index) => <p key={index}>{text}</p>)
              : <span>{t("shell:assistant.reasoning.gone")}</span>}
        </div>
      ) : null}
    </div>
  );
}

/** Rust folded older steps of this conversation to stay within its limits.
    The line says so; opening it shows the factual record it kept. */
function CondensedMark({ recap }: { recap: string }) {
  const { t } = useTranslation();
  const panelId = useId();
  const [open, setOpen] = useState(false);
  return (
    <div className="vx-assistant-condensed" data-open={open ? "true" : "false"}>
      <div className="vx-assistant-divider">
        <button type="button" className="vx-assistant-condensed__toggle" aria-expanded={open} aria-controls={panelId}
          onClick={() => setOpen((current) => !current)}>
          <ChevronRight size={ICON.sm} aria-hidden="true" className="vx-assistant-condensed__chevron" />
          {t("shell:assistant.condensed")}
        </button>
      </div>
      {open ? <p id={panelId} className="vx-assistant-condensed__recap">{recap}</p> : null}
    </div>
  );
}

interface AssistantDialogProps {
  notificationsEnabled?: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onConfigure: () => void;
  onMutated: () => Promise<void>;
  /** The saved profiles, from the launcher's config; the header switches between them. */
  profiles?: ModelProfile[];
  wakeRequest?: LumenWakeRequest | null;
  onConsumeWake?: () => void;
}

export function AssistantDialog(props: AssistantDialogProps) {
  const history = useImageHistory();
  return history && <AssistantDeck {...props} history={history} />;
}

function AssistantDeck(props: AssistantDialogProps & { history: History }) {
  const { t } = useTranslation();
  const { open, onOpenChange, history } = props;
  const [storageFailed, setStorageFailed] = useState(history.failed);
  const warn = useCallback(() => setStorageFailed(true), []);
  const deck = useConversations(open, props.wakeRequest, history.chats.map(chat => chat.id), id => {
    if (history.db) void saveRows(history.db, id, []).catch(warn);
  });
  const [preview, setPreview] = useState<Preview>();
  const [viewing, setViewing] = useState(false);
  const view = useCallback((image: Preview) => { setPreview(image); setViewing(true); }, []);
  useEffect(() => { if (!open) setViewing(false); }, [open]);
  useEffect(() => {
    if (!preview || viewing) return;
    // Leave the native dialog in place through its overlay exit.
    const timer = window.setTimeout(() => setPreview(undefined), MOTION.duration.exit * 1000);
    return () => window.clearTimeout(timer);
  }, [preview, viewing]);
  useNotificationClick(id => {
    const match = /^(?:reply|approval)-([1-9]\d*)$/.exec(id);
    if (!match) return;
    deck.select(Number(match[1]));
    onOpenChange(true);
  });
  const deckSwitch = useConversationSwitch(deck.selected, deck.threads);
  // Read the shared service once when the dialog opens. Moving between
  // conversations must not refetch it and invalidate every Lumen consumer.
  const { managed, refreshStatus } = useLumen();
  useEffect(() => {
    if (open && managed) void refreshStatus();
  }, [open, managed, refreshStatus]);
  const activeTranscript = useRef<HTMLDivElement>(null);
  const [profileSlot, setProfileSlot] = useState<HTMLDivElement | null>(null);
  const { maximized, sheetMaximized, dialogRef, toggleMaximized } = useAssistantGlide(open, activeTranscript);
  const flyFrom = useNewConversationFlight(dialogRef, deck.selected, open, maximized);
  return (<>
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      glide={false}
      dialogRef={dialogRef}
      surfaceClassName="vx-assistant-surface"
      dialogLayers={<>
        <div className="vx-assistant-shadow" aria-hidden="true" />
        <div className="vx-assistant-frame" aria-hidden="true">
          <i className="vx-assistant-frame__top" />
          <i className="vx-assistant-frame__top-rim" />
          <i className="vx-assistant-frame__bottom" />
          <i className="vx-assistant-frame__left" />
          <i className="vx-assistant-frame__right" />
          <i className="vx-assistant-frame__tl" />
          <i className="vx-assistant-frame__tr" />
          <i className="vx-assistant-frame__bl" />
          <i className="vx-assistant-frame__br" />
        </div>
      </>}
      title={t("shell:assistant.title")}
      description={deck.current.service}
      closeLabel={t("common:a11y.closeDialog")}
      className={sheetMaximized ? "vx-assistant-dialog vx-assistant-dialog--maximized" : "vx-assistant-dialog"}
      titleIcon={<LumenMark width={20} height={20} activity={deck.current.phase} />}
      headerActions={<>
        <div className="vx-threads__profile" ref={setProfileSlot} />
        <IconButton label={t("shell:assistant.threads.new")} icon={<Plus />}
          title={t(deck.full ? "shell:assistant.threads.limit" : "shell:assistant.threads.new")}
          disabled={deck.full || deck.switching} onClick={event => { flyFrom(event.currentTarget); deck.add(); }} />
        <IconButton
          label={maximized ? t("common:actions.restore") : t("common:actions.maximize")}
          icon={maximized ? <Minimize2 size={18} /> : <Maximize2 size={18} />}
          aria-pressed={maximized}
          onClick={toggleMaximized}
        />
      </>}
    >
      <Collapse open={Boolean(storageFailed)}>
        <Notice tone="danger">{t("shell:errors.assistant.imageStorage")}</Notice>
      </Collapse>
      <Collapse open={deck.threads.length > 1}><ConversationTabs deck={deck} /></Collapse>
      <div className="vx-threads__stage">
        {deck.threads.map(item => {
          const active = item.id === deck.selected;
          const visual = conversationVisual(deckSwitch, item.id);
          return <AssistantConversation key={item.id} {...props}
            open={open && active} wakeRequest={active ? deck.wake : null}
            active={active} visual={visual} direction={deckSwitch.direction} threadId={item.id}
            db={history.db} saved={history.chats.find(chat => chat.id === item.id)} onStorageError={warn}
            onView={view} report={deck.report} maximized={maximized}
            activeTranscript={activeTranscript} profileSlot={profileSlot}
            blockProfileChange={deck.blockProfileChange} />;
        })}
      </div>
    </Dialog>
    {/* Keep the dialog mounted so delayed image cleanup cannot restore
        focus a second time after the user has moved to another control. */}
    <Dialog open={open && viewing} title={preview?.label ?? ""} className="vx-lumen-preview"
      glide={false} onOpenChange={setViewing}>
      {preview && <img src={preview.url} alt={preview.label} />}
    </Dialog>
  </>);
}

interface ConversationProps extends AssistantDialogProps {
  db?: IDBDatabase;
  saved?: SavedChat;
  onStorageError: () => void;
  onView: (image: Preview) => void;
  active: boolean;
  visual: ConversationVisual;
  direction: 1 | -1;
  threadId: number;
  maximized: boolean;
  activeTranscript: React.RefObject<HTMLDivElement | null>;
  profileSlot: HTMLDivElement | null;
  blockProfileChange: boolean;
  report: (id: number, summary: ThreadSummary) => void;
}

// Each keyed controller owns its transcript, draft, approval handle, streams
// and cancellation. The outer window survives switches and owns the glide.
const emptyProfiles: ModelProfile[] = [];

function AssistantConversation({
  open, onOpenChange, onConfigure, onMutated, notificationsEnabled, wakeRequest, onConsumeWake, profiles = emptyProfiles,
  db, saved, onStorageError, active, visual, direction, threadId, onView, report, maximized,
  activeTranscript, profileSlot, blockProfileChange,
}: ConversationProps) {
  const { tier } = useMotionTier();
  const { t, i18n } = useTranslation();
  const { managed, status: contextStatus, refreshStatus, profileSwitchGuard, writableInstanceId } = useLumen();
  const [readinessTick, setReadinessTick] = useState(0);
  const [localStatus, setLocalStatus] = useState<AssistantStatus | null>(null);
  const [changingDefault, setSwitching] = useState(false);
  const [pendingService, setPendingService] = useState<string | null>(null);
  const status = managed ? contextStatus : localStatus;
  const [entries, setEntries] = useState<TranscriptItem[]>(() => {
    if (!saved) return [];
    const rows = saved.rows.map((row): TranscriptItem => {
      const id = `saved-${row.index}`;
      if (row.role === "boundary") return { id, role: "boundary", reason: "fresh" };
      return { id, role: row.role, content: row.content, images: row.images?.map((url, id) => ({ url, id })) };
    });
    if (rows.at(-1)?.role !== "boundary") rows.push({ id: "restored", role: "boundary", reason: "fresh" });
    return rows;
  });
  const [input, setInput] = useState("");
  const { images, preparing, issue, overLimit, paste, remove, reset: resetImages, restore: restoreImages } = useImageDraft();
  const [repair, setRepair] = useState<RepairOffer | null>(null);
  const [busy, setBusy] = useState(false);
  useSaveChat(db, threadId, saved, entries, onStorageError);
  const [answerPhase, setAnswerPhase] = useState<"waiting" | "writing" | null>(null);
  const liveAnswer = useRef<ReturnType<typeof createLiveAnswer> | null>(null);
  const [requestError, setError] = useState<LauncherError | null>(null);
  const [refreshError, setRefreshError] = useState<LauncherError | null>(null);
  const error = requestError ?? refreshError;
  const [pendingApprovals, setPendingApprovals] = useState<PendingToolCall[]>([]);
  const [allowedIds, setAllowedIds] = useState<ReadonlySet<string>>(() => new Set());
  const [approvalHandle, setApprovalHandle] = useState<string | null>(null);
  const [wakeReason, setWakeReason] = useState<string | null>(null);
  const [approvalSnapshot, setApprovalSnapshot] = useState<PendingToolCall[] | null>(null);
  const [approvalClosing, setApprovalClosing] = useState(false);
  /** What a sub-agent is doing now, from Rust's progress events; the reply's trace replaces it. */
  const [childLive, setChildLive] = useState<AssistantChildProgress | null>(null);
  const { page, instanceName } = useDialogContext(open, t("shell:topbar.currentInstance"));
  const approvalTimer = useRef<number | undefined>(undefined);
  const prevPendingRef = useRef<PendingToolCall[]>([]);
  const entriesRef = useRef<TranscriptItem[]>(entries);
  entriesRef.current = entries;
  const mountedRef = useRef(true);
  const inFlightRef = useRef(false);
  const handledWakeId = useRef<number>(0);
  const lastRequestRef = useRef<Retryable | null>(null);
  // A change Lumen made that the rest of the launcher has not read yet. Its retry
  // reads again; it never repeats the request that made the change.
  const refreshNeededRef = useRef(false);
  const statusFailedRef = useRef(false);
  const transcriptRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const shellRef = useRef<HTMLDivElement>(null);
  const paneRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLDivElement>(null);
  const layerAnimations = useRef<Animation[]>([]);
  const previousVisual = useRef<ConversationVisual>(visual);
  const approvalHeadingRef = useRef<HTMLHeadingElement>(null);
  const approvalBaseId = useId();
  const lockedHintId = useId();
  const prevBusyRef = useRef(false);
  const prevPendingCountRef = useRef(0);
  // Backend revisions change with the destination, model, key or effort.
  // A rename alone keeps the same session.
  const service = status ? `${status.profileId}:${status.revision}` : undefined;
  // A newer status read can supersede the one awaited by switchProfile.
  const switching = changingDefault || (pendingService !== null && pendingService !== service);
  useEffect(() => {
    if (pendingService === service) setPendingService(null);
  }, [pendingService, service]);
  const serviceRef = useRef(service);
  const generationRef = useRef(0);
  const sessionIdRef = useRef<string | null>(null);
  // When the conversation last finished a turn; Rust times it out from there.
  const lastTurnAtRef = useRef(0);
  const captureStar = useLumenFlight(transcriptRef, open, entries.length === 0, maximized);
  const { atLatest, follow, jump, toLatest, settle } = useFollowLatest(transcriptRef);
  const captureSent = useSentMessage({ shell: shellRef, transcript: transcriptRef, field: textareaRef, entries, open: open && active });
  const wakeIdRef = useRef<string | null>(null);
  const afterWakeRef = useRef<{ id: string; useAuto?: boolean } | undefined>(undefined);
  const childWatchRef = useRef<{ sessionId: string; watch: Promise<ChildWatch | null> } | null>(null);

  // A switch away and back must not revive a diagnosis, even if its reply was still in flight.
  const permission = status?.permission ?? "readOnly";
  const repairTarget = useMemo<RepairTarget | undefined>(() =>
    writableInstanceId && service && status?.ready && (permission === "controlled" || permission === "fullAccess")
      ? { instanceId: writableInstanceId, service, permission } : undefined,
  [writableInstanceId, service, status?.ready, permission]);
  const currentRepair = repair && repair.target === repairTarget && repair.wakeId === afterWakeRef.current?.id
    && repair.entryId === entries.at(-1)?.id && !input && !error && !switching && !pendingApprovals.length
    ? repair : null;
  // An untouched suggestion belongs to this wake only. Typing takes ownership of the draft.
  const message = currentRepair?.draft ?? input;
  useEffect(() => {
    if (!repair) return;
    if (!currentRepair) {
      setRepair(null);
      return;
    }
    const timer = window.setTimeout(() => setRepair(null), Math.max(0, repair.expires - Date.now()));
    return () => window.clearTimeout(timer);
  }, [currentRepair, repair]);

  const stopChildWatch = useCallback(() => {
    const current = childWatchRef.current;
    childWatchRef.current = null;
    setChildLive(null);
    if (current) void current.watch.then((watch) => watch?.close());
  }, []);

  /** One subscription per conversation, made before its first request. */
  const watchChildren = useCallback((sessionId: string) => {
    const current = childWatchRef.current;
    if (current?.sessionId === sessionId) return current.watch;
    stopChildWatch();
    const watch = listenAssistantChildren(sessionId, (progress) => {
      if (childWatchRef.current?.sessionId !== sessionId) return;
      const working = progress.state === "queued" || progress.state === "running";
      setChildLive((shown) => working ? progress : shown?.childId === progress.childId ? null : shown);
    }).catch(() => null);
    childWatchRef.current = { sessionId, watch };
    return watch;
  }, [stopChildWatch]);

  const invalidateSession = useCallback(() => {
    stopChildWatch();
    liveAnswer.current?.stop();
    liveAnswer.current = null;
    setAnswerPhase(null);
    generationRef.current += 1;
    inFlightRef.current = false;
    const wake = wakeIdRef.current;
    wakeIdRef.current = null;
    afterWakeRef.current = undefined;
    setRepair(null);
    if (wake) void cancelAssistantSession(wake).catch(() => {});
    const previous = sessionIdRef.current;
    sessionIdRef.current = null;
    if (previous) void cancelAssistantSession(previous).catch(() => {});
  }, [stopChildWatch]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      invalidateSession();
    };
  }, [invalidateSession]);

  const startSession = useCallback((clear = false, reason: BoundaryReason = "service", profileId?: string) => {
    if (approvalTimer.current !== undefined) {
      window.clearTimeout(approvalTimer.current);
      approvalTimer.current = undefined;
    }
    invalidateSession();
    // The reasoning text lives in Rust's session, so only its summary stays.
    const history = entriesRef.current.map((entry) =>
      entry.role === "assistant" ? { ...entry, sessionId: undefined } : entry,
    );
    if (clear) entriesRef.current = [];
    else if (history.length && history.at(-1)?.role !== "boundary") {
      entriesRef.current = [...history, { id: `boundary-${generationRef.current}`, role: "boundary", reason, profileId }];
    } else entriesRef.current = history;
    prevPendingRef.current = [];
    lastRequestRef.current = null;
    setBusy(false);
    setEntries(entriesRef.current);
    setPendingApprovals([]);
    setAllowedIds(new Set());
    setApprovalHandle(null);
    setError(null);
    setWakeReason(null);
    setApprovalSnapshot(null);
    setApprovalClosing(false);
  }, [invalidateSession]);

  // Run before automatic prompts. Keep prior messages only for display.
  useEffect(() => {
    const previous = serviceRef.current;
    serviceRef.current = service;
    if (previous && previous !== service) startSession(false, "service", status?.profileId);
    // Only a change of service starts a new conversation. Closing the dialog
    // keeps it, and a reply still being written goes on; Clear ends it.
  }, [service, startSession]);

  // A conversation left longer than Rust keeps it starts over quietly, with
  // the earlier messages still shown above a "new conversation" line.
  const expireIdleConversation = useCallback(() => {
    const held = sessionIdRef.current !== null || afterWakeRef.current !== undefined;
    if (held && !inFlightRef.current && Date.now() - lastTurnAtRef.current > CONVERSATION_IDLE_MS) {
      startSession(false, "fresh", status?.profileId);
    }
  }, [startSession, status?.profileId]);

  useEffect(() => {
    if (open) expireIdleConversation();
  }, [open, expireIdleConversation]);

  // Standalone usage (e.g. unit tests outside LumenProvider) fetches status directly.
  const loadLocalStatus = useCallback(async () => {
    const generation = generationRef.current;
    try {
      const next = await command<AssistantStatus>("get_assistant_status");
      if (!mountedRef.current || generation !== generationRef.current) return;
      if (next) setLocalStatus(next);
      if (statusFailedRef.current) setError(null);
      statusFailedRef.current = false;
    } catch (cause) {
      if (!mountedRef.current || generation !== generationRef.current) return;
      statusFailedRef.current = true;
      setError(normalizeError(cause));
    }
  }, []);

  useEffect(() => {
    if (open && !managed) void loadLocalStatus();
  }, [open, managed, loadLocalStatus]);

  // Keep the approval card mounted for its exit so the transcript grows
  // smoothly instead of jumping; reduced motion zeroes the CSS duration.
  useEffect(() => {
    const previous = prevPendingRef.current;
    prevPendingRef.current = pendingApprovals;
    if (approvalTimer.current !== undefined) {
      window.clearTimeout(approvalTimer.current);
      approvalTimer.current = undefined;
    }
    if (pendingApprovals.length > 0) {
      setApprovalSnapshot(pendingApprovals);
      setApprovalClosing(false);
      return;
    }
    if (previous.length > 0) {
      setApprovalSnapshot(previous);
      setApprovalClosing(true);
      approvalTimer.current = window.setTimeout(() => {
        approvalTimer.current = undefined;
        setApprovalSnapshot(null);
        setApprovalClosing(false);
      }, MOTION.duration.enter * 1000);
    }
  }, [pendingApprovals]);

  useEffect(() => () => {
    if (approvalTimer.current !== undefined) window.clearTimeout(approvalTimer.current);
  }, []);

  useLayoutEffect(() => {
    if (open) jump();
  }, [open, jump]);
  useLayoutEffect(() => {
    if (open) follow();
  }, [entries.length, pendingApprovals.length, busy, error, open, follow]);

  useEffect(() => {
    const wasBusy = prevBusyRef.current;
    const prevPending = prevPendingCountRef.current;
    prevBusyRef.current = busy;
    prevPendingCountRef.current = pendingApprovals.length;
    if (!open || busy) return;
    if (pendingApprovals.length > 0 && (wasBusy || prevPending === 0)) {
      // Focus the card heading, never an action button, so a stray key press cannot approve.
      approvalHeadingRef.current?.focus();
    } else if (wasBusy && pendingApprovals.length === 0) {
      textareaRef.current?.focus();
    }
  }, [open, busy, pendingApprovals.length]);

  function errorMessage(cause: LauncherError): string {
    const key = [
      `shell:errors.${cause.code}`,
      `settings:errors.${cause.code}`,
    ].find((candidate) => i18n.exists(candidate));
    if (key) {
      const translated = t(key, localizedErrorParams(cause.code, cause.params, t));
      if (cause.code === "assistant.providerError") {
        // The backend names why the service refused. Only an HTTP error has the
        // service's own words; anything else stays a plain detail.
        const kind = typeof cause.params?.kind === "string" ? cause.params.kind : "";
        const code = typeof cause.params?.status === "number" ? cause.params.status : null;
        if (kind && i18n.exists(`shell:assistant.failures.${kind}`)) {
          const reason = t(`shell:assistant.failures.${kind}`, { status: code ?? "", style: t(`settings:assistant.providers.${status?.provider ?? "openai"}`) });
          return cause.detail && code !== null && (code < 200 || code >= 300)
            ? `${reason} ${t("shell:assistant.failureSaid", { message: serviceWords(cause.detail) })}`
            : reason;
        }
        if (cause.detail) return `${translated} (${cause.detail})`;
      }
      return translated;
    }
    return cause.detail || t("common:errors.internalUnexpected");
  }

  // A tab switch can commit before the browser delivers the last scroll
  // event. Sample the outgoing pane while it still has its layout.
  useLayoutEffect(() => {
    if (!active) settle();
  }, [active, settle]);

  /** Reads again what Lumen changed. What is still unread stays marked for the next try. */
  const refreshChanges = useCallback(async () => {
    if (!refreshNeededRef.current) return;
    try {
      await onMutated();
      refreshNeededRef.current = false;
      if (mountedRef.current) setRefreshError(null);
    } catch (cause) {
      if (mountedRef.current) setRefreshError(normalizeError(cause));
    }
  }, [onMutated]);

  const notification = useRef({ notificationsEnabled, t });
  notification.current = { notificationsEnabled, t };
  const applyResponse = useCallback(async (response: AssistantTurnResponse, session: number, streamed: InkHandoff, target?: RepairTarget, crashName?: string) => {
    if (response.traces.some((item) => item.tier === "controlled" && (item.status === "approved" || item.status === "executed"))) {
      refreshNeededRef.current = true;
    }
    if (!mountedRef.current || session !== generationRef.current) {
      // The answer belongs to a closed conversation; what its tools changed is real.
      await refreshChanges();
      return;
    }
    const assistantText = response.reply.trim();
    const failure = response.error ? normalizeError(response.error) : null;
    // An answer without its end is still an answer, so it gets a note and no Retry.
    const cutOff = assistantText && failure ? failure : undefined;
    const recap = response.condensed && response.condensed.steps > 0 ? response.condensed.recap.trim() : "";
    if (recap) {
      entriesRef.current = [...entriesRef.current, { id: `condensed-${Date.now()}-${entriesRef.current.length}`, role: "condensed", recap }];
      setEntries(entriesRef.current);
    }
    if (assistantText || response.traces.length > 0 || response.steps?.length) {
      const repairable = Boolean(target && target.instanceId === response.repairInstanceId
        && assistantText && !failure && !response.sessionEnded && response.wakeContextAvailable === true
        && response.sessionId && response.sessionId === afterWakeRef.current?.id && !response.handle && !response.pendingApprovals.length
        && response.traces.every(trace => trace.tier === "readOnly" && trace.status === "executed"
          && (!trace.child || trace.child.state === "completed")));
      const entry: TranscriptEntry = {
        id: `assistant-${Date.now()}-${entriesRef.current.length}`,
        role: "assistant",
        content: assistantText,
        traces: response.traces,
        sessionId: response.sessionEnded ? undefined : response.sessionId,
        steps: response.steps,
        cutOff, streamed, repairable,
      };
      if (target && repairable) {
        setRepair({ target, entryId: entry.id, wakeId: response.sessionId, expires: Date.now() + CONVERSATION_IDLE_MS });
      }
      entriesRef.current = [...entriesRef.current, entry];
      setEntries(entriesRef.current);
    }
    if (notification.current.notificationsEnabled && (response.pendingApprovals.length || assistantText)) {
      notifyLumen(notification.current.t, threadId, response.pendingApprovals.length, crashName);
    }
    if (response.sessionEnded) {
      // Rust closed this conversation at its limit: what ran stays, nothing
      // is retried, and the next message opens a new one.
      startSession(false, "limit", status?.profileId);
      await refreshChanges();
      return;
    }
    if (!failure || cutOff) playSound("reply");
    setPendingApprovals(response.pendingApprovals);
    setAllowedIds(new Set());
    setApprovalHandle(response.pendingApprovals.length ? response.handle : null);
    // After a failed reply the tools are done: only the answer is asked for again.
    lastRequestRef.current = response.error && response.handle
      ? { kind: "retry", request: { sessionId: response.sessionId, handle: response.handle } }
      : null;
    await refreshChanges();
    if (!mountedRef.current || session !== generationRef.current) return;
    if (failure && !cutOff) setError(failure);
  }, [refreshChanges, startSession, status?.profileId, threadId]);

  const runTurn = useCallback(async (action: TurnAction, crash?: { requestId: number; target: RepairTarget }) => {
    if (switching || inFlightRef.current || !status?.ready) return;
    const generation = generationRef.current;
    inFlightRef.current = true;
    setRepair(null);
    lastRequestRef.current = null;
    setError(null);
    setBusy(true);
    function markSubmission(imageState?: TranscriptEntry["imageState"]) {
      if (action.kind !== "prompt" || !action.images?.length) return;
      entriesRef.current = entriesRef.current.map(entry => entry.role === "user" && entry.id === action.entryId
        ? { ...entry, imageState } : entry);
      setEntries(entriesRef.current);
    }
    if (action.kind === "prompt" && action.useAuto) markSubmission("pending");
    const live = createLiveAnswer(writing => setAnswerPhase(writing ? "writing" : "waiting"));
    liveAnswer.current = live;
    setAnswerPhase("waiting");
    const preview = {
      signal: live.signal,
      show(text: string) {
        if (live.signal.aborted || liveAnswer.current !== live) return;
        live.show(text);
      },
    };
    function endPreview() {
      live.stop();
      if (liveAnswer.current !== live) return;
      liveAnswer.current = null;
      setAnswerPhase(null);
    }
    let writePossible = false;
    let watch: ChildWatch | null = null;
    try {
      let response: AssistantTurnResponse;
      if (action.kind === "wake") {
        const sessionId = await openAssistantSession({ id: status.profileId, revision: status.revision }, { wake: true, useAuto: action.useAuto });
        if (!mountedRef.current || generation !== generationRef.current) {
          void cancelAssistantSession(sessionId).catch(() => {});
          return;
        }
        afterWakeRef.current = undefined;
        const previous = wakeIdRef.current;
        if (previous) {
          void cancelAssistantSession(previous).catch(() => {});
          setEntries((items) => items.map((entry) => entry.role === "assistant" && entry.sessionId === previous
            ? { ...entry, steps: undefined, sessionId: undefined } : entry));
        }
        wakeIdRef.current = sessionId;
        response = await assistantWake({ sessionId, prompt: action.prompt, crashInstance: action.crashInstance }, preview);
        if (mountedRef.current && generation === generationRef.current && response.wakeContextAvailable) {
          // The next question starts from the diagnosis, never a previously
          // active chat. Rust owns and consumes the two plain strings.
          const old = sessionIdRef.current;
          sessionIdRef.current = null;
          if (old) void cancelAssistantSession(old).catch(() => {});
          afterWakeRef.current = { id: sessionId, useAuto: action.useAuto };
        }
      } else if (action.kind === "resume") {
        // Consume the handle locally even if the command fails in transit.
        setApprovalHandle(null);
        setPendingApprovals([]);
        setAllowedIds(new Set());
        writePossible = true;
        watch = await watchChildren(action.request.sessionId);
        response = await resumeAssistantTurn(action.request, preview);
      } else if (action.kind === "retry") {
        watch = await watchChildren(action.request.sessionId);
        response = await retryAssistantAnswer(action.request, preview);
      } else {
        const useAuto = action.useAuto || afterWakeRef.current?.useAuto;
        const sessionId = sessionIdRef.current
          ?? await openAssistantSession({ id: status.profileId, revision: status.revision }, { useAuto });
        const autoId = `auto-${sessionId}`;
        if (useAuto && mountedRef.current && generation === generationRef.current
          && !entriesRef.current.some((entry) => entry.id === autoId)) {
          entriesRef.current = [...entriesRef.current, { id: autoId, role: "auto" }];
          setEntries(entriesRef.current);
        }
        if (!mountedRef.current || generation !== generationRef.current) {
          void cancelAssistantSession(sessionId).catch(() => {});
          return;
        }
        sessionIdRef.current = sessionId;
        watch = await watchChildren(sessionId);
        if (!mountedRef.current || generation !== generationRef.current) return;
        writePossible = status.permission !== "readOnly";
        const afterWake = afterWakeRef.current?.id;
        if (afterWake) {
          // Rust moves the published diagnosis steps before contacting the provider.
          afterWakeRef.current = undefined;
          wakeIdRef.current = null;
          entriesRef.current = entriesRef.current.map(entry => entry.role === "assistant" && entry.sessionId === afterWake
            ? { ...entry, sessionId } : entry);
          setEntries(entriesRef.current);
        }
        response = await assistantChat({
          sessionId, prompt: action.prompt.trim(), images: action.images?.map(image => image.url),
          afterWake, useAuto: action.useAuto,
        }, preview);
      }
      while (exitHandoff()) await exitHandoff();
      if (mountedRef.current && generation === generationRef.current) markSubmission();
      // The reply's traces are the record; progress of this turn ends here.
      watch?.reconcile(response);
      if (generation === generationRef.current) setChildLive(null);
      endPreview();
      const target = action.kind === "wake" && crash?.requestId === handledWakeId.current ? crash.target : undefined;
      await applyResponse(response, generation, live.ink.handoff(), target, action.kind === "wake" ? action.crashName : undefined);
    } catch (cause) {
      endPreview();
      // A cancelled or lost reply can hide a committed write. Refresh after
      // the worker settles, even if its conversation has already closed.
      if (writePossible) {
        refreshNeededRef.current = true;
        await refreshChanges();
      }
      while (exitHandoff()) await exitHandoff();
      if (!mountedRef.current || generation !== generationRef.current) return;
      const failure = normalizeError(cause);
      // Only known pre-tool failures can repeat a prompt. A lost IPC reply
      // could hide a completed action, and a spent handle is never reusable.
      const beforeTools = [
        "assistant.sessionLimit", "assistant.providerError", "assistant.apiKeyRequired", "assistant.replyTruncated", "assistant.emptyReply", "assistant.textToolCall",
      ].includes(failure.code);
      if (action.kind === "prompt" && action.images?.length && (
        beforeTools || (action.useAuto && failure.code === "assistant.unsupportedEffort")
        || failure.code === "assistant.imageRefused" || failure.code === "assistant.imageTooLarge"
        || failure.code === "assistant.invalidSession" || failure.code === "assistant.invalidReplay"
      )) {
        // Undo only this optimistic bubble. A committed tool exchange instead
        // returns a reply with a single-use answer handle via applyResponse.
        entriesRef.current = entriesRef.current.filter(item => item.id !== action.entryId && item.id !== `wake-${action.entryId}`);
        setEntries(entriesRef.current);
        if (failure.code === "assistant.invalidSession" || failure.code === "assistant.invalidReplay"
          || failure.code === "assistant.sessionLimit") startSession(false, "fresh");
        restoreImages(action.images);
        if (!action.suggested) setInput(draft => draft ? `${action.prompt}\n\n${draft}` : action.prompt);
      } else if (failure.code === "assistant.unsupportedEffort" && (action.kind === "prompt" || action.kind === "wake") && !action.useAuto) {
        markSubmission("declined");
        // Update the switcher without closing the chat that can still use Auto.
        setReadinessTick((tick) => tick + 1);
        // Chat retains its history. A failed wake must reopen as a read-only wake.
        lastRequestRef.current = { ...action, useAuto: true };
      } else if (!beforeTools || action.kind === "resume" || action.kind === "retry") {
        startSession(false, "fresh");
        // The new conversation never saw the message, so it returns to the composer.
        if (action.kind === "prompt" && !action.suggested
          && (failure.code === "assistant.invalidSession" || failure.code === "assistant.invalidReplay")) {
          // Only restore the player's own words. A suggested repair needs its original diagnosis.
          setInput((draft) => draft ? `${action.prompt}\n\n${draft}` : action.prompt);
        }
        if (managed) void refreshStatus();
        else void loadLocalStatus();
      } else {
        // The session already switched to Auto before the provider request.
        lastRequestRef.current = action.kind === "prompt" && action.useAuto && sessionIdRef.current
          ? { ...action, useAuto: false }
          : action;
      }
      setError(failure);
    } finally {
      endPreview();
      if (generation === generationRef.current) {
        inFlightRef.current = false;
        lastTurnAtRef.current = Date.now();
        if (mountedRef.current) {
          setBusy(false);
          setChildLive(null);
        }
      }
    }
  }, [applyResponse, status, switching, startSession, managed, refreshStatus, loadLocalStatus, refreshChanges, watchChildren, restoreImages]);

  const sendPrompt = useCallback(async (rawPrompt: string, wake?: LumenWakeRequest, textOnly = false) => {
    const content = rawPrompt.trim();
    const attachments = !wake && !textOnly && images.length ? images : undefined;
    if ((!content && !attachments) || (!wake && preparing) || switching || inFlightRef.current) return;
    if (attachments && overLimit) return;
    if (attachments && !fitsChat(entriesRef.current, attachments)) {
      setError(new LauncherError("assistant.imageLimit"));
      return;
    }
    if (lastRequestRef.current?.kind === "retry") startSession(false, "fresh");
    else expireIdleConversation();
    const currentEntries = entriesRef.current;
    const nextUser: TranscriptEntry = {
      id: `user-${Date.now()}-${currentEntries.length}`,
      role: "user", images: attachments, imageState: attachments ? "pending" : undefined,
      // The diagnostic request identifies the instance to the tool, not to the transcript.
      content: wake?.crashInstanceId ? t("shell:assistant.wake.diagnose") : content,
    };
    // The first question after a diagnosis carries it; a line says so.
    const continues = !wake && afterWakeRef.current
      ? [{ id: `wake-${nextUser.id}`, role: "wake" as const }] : [];
    const nextEntries = [...currentEntries, ...continues, nextUser];
    if (!wake) {
      if (!currentEntries.length) captureStar();
      captureSent(true);
    }
    entriesRef.current = nextEntries;
    setEntries(nextEntries);
    // A wake prompt is the launcher's: what the user had typed stays.
    if (!wake) {
      setInput("");
      resetImages();
    }
    toLatest();
    if (wake) {
      // This evidence belongs to one automatic request, never to a retry or another wake.
      const crash = repairTarget && wake.crashInstanceId === repairTarget.instanceId && !input && !images.length && !preparing
        ? { target: repairTarget, requestId: wake.id } : undefined;
      await runTurn({ kind: "wake", prompt: content, crashName: wake.crashInstanceId ? wake.instanceName : undefined, crashInstance: wake.crashInstanceId }, crash);
    } else {
      await runTurn({
        kind: "prompt", prompt: rawPrompt, images: attachments, entryId: nextUser.id,
        suggested: Boolean(currentRepair?.draft),
      });
    }
  }, [runTurn, startSession, switching, expireIdleConversation, captureStar, captureSent, toLatest, repairTarget, currentRepair, input, images, preparing, overLimit, resetImages, t]);

  useEffect(() => {
    if (!open || switching || !wakeRequest || handledWakeId.current === wakeRequest.id) return;
    if (!status?.ready) return;
    // Keep the banner and follow-up context on the same diagnosis until the
    // next automatic diagnostic request can actually start a read-only turn.
    if (wakeRequest.instanceId && wakeRequest.autoSend
      && (busy || inFlightRef.current || pendingApprovals.length > 0)) return;
    handledWakeId.current = wakeRequest.id;
    setRepair(null);
    setWakeReason(wakeRequest.reason ?? null);
    onConsumeWake?.();
    if (wakeRequest.prompt) {
      if (wakeRequest.autoSend && !busy && pendingApprovals.length === 0) {
        // A prompt the launcher sends by itself runs as a read-only wake turn.
        void sendPrompt(wakeRequest.prompt, wakeRequest);
      } else if (!wakeRequest.crashInstanceId) {
        const prompt = wakeRequest.prompt;
        setInput((draft) => (draft.trim() ? `${draft}\n\n${prompt}` : prompt));
      }
    }
  }, [open, switching, wakeRequest, status?.ready, busy, pendingApprovals.length, onConsumeWake, sendPrompt]);

  async function resolveApprovals(approvedIds: readonly string[]) {
    if (visual === "pending" || visual === "out" || visual === "hidden") return;
    const sessionId = sessionIdRef.current;
    if (!sessionId || !approvalHandle || inFlightRef.current) return;
    const ids = pendingApprovals.map((item) => item.id);
    const approved = new Set(approvedIds);
    await runTurn({
      kind: "resume",
      request: {
        sessionId,
        handle: approvalHandle,
        approved: ids.filter((id) => approved.has(id)),
        denied: ids.filter((id) => !approved.has(id)),
      },
    });
  }

  async function retryLastRequest() {
    if (switching || inFlightRef.current) return;
    const request = lastRequestRef.current;
    if (request) {
      await runTurn(request);
      return;
    }
    const session = generationRef.current;
    inFlightRef.current = true;
    setBusy(true);
    try {
      if (refreshNeededRef.current) {
        await refreshChanges();
      } else if (!managed) {
        await loadLocalStatus();
      }
    } finally {
      if (session === generationRef.current) {
        inFlightRef.current = false;
        if (mountedRef.current) setBusy(false);
      }
    }
  }

  function prepareRepair() {
    const field = textareaRef.current;
    if (!currentRepair || !field || field.value || field.disabled || inFlightRef.current
      || currentRepair.expires <= Date.now() || afterWakeRef.current?.id !== currentRepair.wakeId) return;
    setRepair({ ...currentRepair, draft: t("shell:assistant.wake.repairPrompt") });
    field.focus();
  }

  function sendMessage(textOnly = false) {
    if (!open || !active || busy || pendingApprovals.length > 0 || !status?.ready) return;
    if (currentRepair?.draft && (currentRepair.expires <= Date.now() || afterWakeRef.current?.id !== currentRepair.wakeId)) {
      setRepair(null);
      return;
    }
    void sendPrompt(message, undefined, textOnly);
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    sendMessage();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Enter" && !event.shiftKey && !composing(event.nativeEvent)) {
      event.preventDefault();
      sendMessage();
    }
  }

  function toggleAllowed(id: string, allowed: boolean) {
    setAllowedIds((current) => {
      const next = new Set(current);
      if (allowed) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  function detailLabel(field: ApprovalDetailField): string {
    const key = `shell:assistant.approvalFields.${field}`;
    return i18n.exists(key) ? t(key) : field;
  }

  function toolLabel(name: string): string {
    const key = `shell:assistant.tools.${name}`;
    return i18n.exists(key) ? t(key) : name;
  }

  function toolDescription(name: string): string | undefined {
    const key = `shell:assistant.toolDescriptions.${name}`;
    return i18n.exists(key) ? t(key) : undefined;
  }

  function reasonNote(call: PendingToolCall): string | null {
    if (call.reason === "alwaysAsk") return t("shell:assistant.approvalReason.alwaysAsk");
    if (call.reason === "limit") return t("shell:assistant.approvalReason.limit");
    return null;
  }

  const [readiness, setReadiness] = useState(new Map<string, ProfileStatus>());
  useEffect(() => onProfileTested(() => setReadinessTick((tick) => tick + 1)), []);
  const readinessGeneration = useRef(0);
  const adoptReadiness = useCallback((list: ProfileList) => {
    setReadiness(new Map(list.statuses.map((item) => [item.id, item])));
  }, []);
  const profileKey = profiles.length > 1 ? profiles.map((item) => `${item.id}:${item.revision}`).join(",") : "";
  useEffect(() => {
    if (!open || !profileKey) return;
    const gen = ++readinessGeneration.current;
    setReadiness(new Map());
    void listProfiles().then((list) => {
      if (gen === readinessGeneration.current) adoptReadiness(list);
    }).catch((cause) => {
      if (gen === readinessGeneration.current) setError(normalizeError(cause));
    });
    return () => { readinessGeneration.current += 1; };
  }, [open, profileKey, readinessTick, adoptReadiness]);

  async function recoverEffort() {
    if (switching || status?.notReadyReason !== "unsupportedEffort" || !status.recoveryEffort) return;
    const profile = profiles.find(item => item.id === status.profileId && item.revision === status.revision);
    if (!profile) return;
    setSwitching(true);
    try {
      if (profileSwitchGuard?.current && !await profileSwitchGuard.current()) return;
      if (!mountedRef.current) return;
      adoptReadiness(await updateProfile({ ...profile, thinking: status.recoveryEffort }));
      refreshNeededRef.current = true;
      await refreshChanges();
      if (managed) await refreshStatus();
      else await loadLocalStatus();
    } catch (cause) {
      if (mountedRef.current) setError(normalizeError(cause));
    } finally {
      if (mountedRef.current) setSwitching(false);
    }
  }

  async function switchProfile(id: string) {
    const next = profiles.find((item) => item.id === id);
    if (!next?.model || !readiness.get(id)?.ready || id === status?.profileId || switching || inFlightRef.current) return;
    setSwitching(true);
    try {
      if (profileSwitchGuard?.current && !await profileSwitchGuard.current()) return;
      if (!mountedRef.current) return;
      // Effort probes can change readiness without bumping a profile revision.
      const gen = ++readinessGeneration.current;
      const latest = await listProfiles();
      if (!mountedRef.current || gen !== readinessGeneration.current) return;
      adoptReadiness(latest);
      if (!latest.statuses.some((item) => item.id === id && item.ready)
        || !latest.config.profiles.some((item) => item.id === id && item.revision === next.revision)) return;
      const result = await setDefaultProfile(next);
      if (mountedRef.current) {
        readinessGeneration.current += 1;
        adoptReadiness(result);
        serviceRef.current = `${next.id}:${next.revision}`;
        if (managed) setPendingService(serviceRef.current);
        startSession(false, "service", id);
      }
      refreshNeededRef.current = true;
      await refreshChanges();
      if (managed) await refreshStatus();
      else {
        await loadLocalStatus();
        if (mountedRef.current && statusFailedRef.current) setLocalStatus(null);
      }
    } catch (cause) {
      if (mountedRef.current) setError(normalizeError(cause));
    } finally {
      if (mountedRef.current) setSwitching(false);
    }
  }

  function boundaryText(entry: { reason: BoundaryReason; profileId?: string }): string {
    if (entry.reason === "limit") return t("shell:assistant.sessionLimit");
    const name = profiles.find((item) => item.id === entry.profileId)?.name;
    if (entry.reason === "fresh") return t("shell:assistant.newConversation");
    return name ? t("shell:assistant.newSessionWith", { name }) : t("shell:assistant.newSession");
  }

  function configureLumen() {
    onOpenChange(false);
    onConfigure();
  }

  const quickPrompts = [
    t("shell:assistant.prompts.instances"),
    t("shell:assistant.prompts.resources"),
    t("shell:assistant.prompts.servers"),
  ];

  const permissionLabels = {
    readOnly: t("shell:assistant.permission.readOnly"),
    controlled: t("shell:assistant.permission.controlled"),
    fullAccess: t("shell:assistant.permission.fullAccess"),
  } as const;

  const contextPageLabels = {
    home: t("common:navigation.home"),
    library: t("common:navigation.library"),
    discover: t("common:navigation.discover"),
    multiplayer: t("common:navigation.multiplayer"),
    downloads: t("common:navigation.downloads"),
    accounts: t("common:navigation.accounts"),
    settings: t("common:navigation.settings"),
  } as const;

  const providerLabels = {
    openai: t("settings:assistant.providers.openai"),
    anthropic: t("settings:assistant.providers.anthropic"),
  } as const;

  const ready = Boolean(status?.ready);
  const provider = status?.provider ?? "openai";
  // A known service is named; any other address keeps its API format.
  const servicePreset = status ? presetFor(provider, status.baseUrl) : CUSTOM_PRESET;
  const serviceLabel = servicePreset === CUSTOM_PRESET ? providerLabels[provider] : t(`settings:assistant.vendors.${servicePreset}`);
  // With the profile menu beside it, the header names only the service.
  const switcher = profiles.length > 1 && Boolean(status);
  const headerMeta = status
    ? status.model && !switcher
      ? `${serviceLabel} ${status.model}`
      : serviceLabel
    : "";
  const locked = pendingApprovals.length > 0;
  const sendVariant = ready && !locked ? "primary" : "secondary";

  const activeToolCount = status?.tools
    ? status.permission === "readOnly"
      ? status.tools.filter((item) => item.tier === "readOnly").length
      : status.tools.length
    : 0;
  const shownApprovals = pendingApprovals.length > 0 ? pendingApprovals : approvalSnapshot ?? [];

  const titleEntry = entries.find(item => item.role === "user");
  const title = titleEntry?.role === "user" ? Array.from(titleEntry.content.trim().split("\n", 1)[0]).slice(0, 36).join("") : "";
  const occupied = Boolean(entries.length || input || images.length || preparing || busy || locked);
  // Applying a tool result can outlive the last streamed fragment.
  const phase = answerPhase ?? (busy ? "waiting" : null);
  useLayoutEffect(() => {
    report(threadId, { title, occupied, locked, switching, service: headerMeta, phase });
  }, [threadId, report, title, occupied, locked, switching, headerMeta, phase]);
  useLayoutEffect(() => {
    if (active) activeTranscript.current = transcriptRef.current;
  }, [activeTranscript, active, open]);
  const bornHere = useRef(threadId !== 1 && active && !wakeRequest);
  useLayoutEffect(() => {
    if (bornHere.current) textareaRef.current?.focus({ preventScroll: true });
    bornHere.current = false;
  }, []);
  useLayoutEffect(() => {
    const layers = [paneRef.current, composerRef.current]
      .filter((element): element is HTMLDivElement => element !== null);
    const previous = previousVisual.current;
    previousVisual.current = visual;
    const starts = layers.map(element => ({ element, ...readLayerStart(element) }));
    for (const animation of layerAnimations.current) animation.cancel();
    layerAnimations.current = [];
    if (tier !== "full" || layers.length !== 2) return;
    if (visual !== "out" && visual !== "in") return;
    if (!layers.every(element => typeof element.animate === "function")) return;
    const animate = (element: HTMLElement, from: { opacity: number; x: number },
      to: { opacity: number; x: number }, duration: number, easing: string) =>
      element.animate([
        { opacity: from.opacity, transform: `translateX(${from.x.toFixed(2)}px)` },
        { opacity: to.opacity, transform: `translateX(${to.x.toFixed(2)}px)` },
      ], { duration, easing, fill: "both" });
    for (const { element, opacity, x } of starts) {
      if (visual === "out") {
        layerAnimations.current.push(animate(element, { opacity, x },
          { opacity: 0, x: -direction * SWITCH_OFFSET_PX }, SWITCH_OUT_MS, SWITCH_EASE_EXIT));
        continue;
      }
      const reversing = previous === "out" || previous === "in";
      const from = reversing && opacity > 0.001
        ? { opacity, x }
        : { opacity: 0, x: direction * SWITCH_OFFSET_PX };
      layerAnimations.current.push(animate(element, from,
        { opacity: 1, x: 0 }, SWITCH_IN_MS, SWITCH_EASE));
    }
  }, [visual, direction, tier]);
  useEffect(() => () => {
    for (const animation of layerAnimations.current) animation.cancel();
    layerAnimations.current = [];
  }, []);
  // Draft edits do not change completed messages or their tool trajectories.
  const transcriptRows = useMemo(() => (
    entries.map((entry) => entry.role === "assistant" && !entry.content && !entry.traces?.length
      && !entry.steps?.some((step) => step.hasText || step.tokens !== undefined || step.durationMs !== undefined) ? null
      : entry.role === "boundary" ? (
      <p key={entry.id} role="status" className="vx-assistant-divider">{boundaryText(entry)}</p>
    ) : entry.role === "wake" ? (
      <p key={entry.id} className="vx-assistant-divider vx-assistant-divider--wake">{t("shell:assistant.continuedFromWake")}</p>
    ) : entry.role === "auto" ? (
      <p key={entry.id} className="vx-assistant-divider">{t("shell:assistant.autoHere")}</p>
    ) : entry.role === "condensed" ? (
      <CondensedMark key={entry.id} recap={entry.recap} />
    ) : (
      <article
        key={entry.id}
        data-streamed={entry.streamed?.length ? true : undefined}
        className={`vx-assistant-message vx-assistant-message--${entry.role}`}
      >
        {entry.role === "user" ? null : (
          <span className="vx-assistant-avatar" aria-hidden="true"><LumenMark width={16} height={16} /></span>
        )}
        <div className="vx-assistant-message__content">
        {/* The bubble's side already says who wrote it; the name stays for screen readers. */}
        <span className={entry.role === "user" ? "vx-assistant-message__role sr-only" : "vx-assistant-message__role"}>
          {entry.role === "user"
            ? t("shell:assistant.roleUser")
            : t("shell:assistant.roleAssistant")}
        </span>
        {entry.images?.length ? <ImageStrip images={entry.images} onView={onView} /> : null}
        {entry.streamed?.length ? <MessageText entry={entry} /> : null}
        {entry.role === "assistant" && entry.steps?.length ? (
          // A closed conversation takes its reasoning text with it.
          <ReasoningRow key={entry.sessionId ? "live" : "closed"} steps={entry.steps} sessionId={entry.sessionId} />
        ) : null}
        {entry.traces && entry.traces.length > 0 ? (
          <StepTrajectory
            steps={entry.traces.map((trace) => ({
              id: `${entry.id}-${trace.id}`,
              label: toolLabel(trace.name),
              title: trace.name,
              status: mapTraceStatus(trace.status),
              rawStatus: trace.status,
              statusLabel: t(`shell:assistant.traceStatus.${trace.status}`),
              // A sub-agent's report carries its own summary.
              summary: trace.child ? undefined : visibleSummary(trace, t),
              detail: trace.child ? <ChildReport child={trace.child} toolLabel={toolLabel} transcript={transcriptRef} /> : undefined,
            }))}
            ariaLabel={t("shell:assistant.toolActivity")}
            expandLabel={(count) => t("shell:assistant.stepsExpand", { count })}
            collapseLabel={t("shell:assistant.stepsCollapse")}
            className="vx-assistant-traces"
            itemClassName="vx-assistant-trace"
            nameClassName="vx-assistant-trace__name"
            statusClassName="vx-assistant-trace__status"
            summaryClassName="vx-assistant-trace__summary"
          />
        ) : null}
        {entry.streamed?.length ? null : <MessageText entry={entry} />}
        {entry.repairable ? (
          <Collapse className="vx-assistant-repair" open={currentRepair?.entryId === entry.id && !currentRepair.draft && !busy}>
            <Button variant="ghost" size="sm" icon={<Wrench size={ICON.sm} />} onClick={prepareRepair}>
              {t("shell:assistant.wake.repair")}
            </Button>
          </Collapse>
        ) : null}
        {entry.cutOff ? (
          <span className="vx-assistant-message__role">{errorMessage(entry.cutOff)}</span>
        ) : null}
        </div>
      </article>
    ))
  ), [entries, profiles, t, i18n, status?.provider, currentRepair, busy, onView]);

  return <>
    {active && profileSlot && switcher && status ? createPortal(
          <Select
            aria-label={t("shell:assistant.profile")}
            className="vx-assistant-profile"
            value={status.profileId}
            disabled={blockProfileChange || switching || busy || locked}
            onChange={(value) => void switchProfile(value)}
            options={profiles.map((item) => {
              const state = readiness.get(item.id);
              const metadata = state?.notReadyReason ? t(`settings:assistant.profiles.state.${state.notReadyReason}`)
                : item.model || t("shell:assistant.profileNoModel");
              return { value: item.id, label: item.name, metadata, disabled: !item.model || !state?.ready };
            })}
          />,
      profileSlot) : null}
    <div className="vx-threads__slot" inert={!active} aria-hidden={!active} data-switch={visual}
      style={{ "--vx-switch-direction": direction, "--vx-switch-offset": `${SWITCH_OFFSET_PX}px` } as CSSProperties}>
      <div ref={shellRef} className="vx-assistant-shell" data-testid="assistant-dialog-body" data-answer-phase={answerPhase ?? undefined}>
        <div ref={paneRef} className="vx-threads__pane">
        <div className="vx-assistant-bar">
          <span className="vx-assistant-status" data-ready={ready ? "true" : "false"}>
            <StatusMark state={status ? (ready ? "ok" : "warning") : "busy"} size="sm" />
            <span>{status ? (ready ? t("shell:assistant.ready") : t("shell:assistant.notConfigured")) : t("common:status.loading")}</span>
          </span>
          {status?.notReadyReason === "unsupportedEffort" && status.recoveryEffort
            && profiles.some(item => item.id === status.profileId && item.revision === status.revision) ? (
            <Button size="sm" variant="secondary" disabled={blockProfileChange || switching}
              onClick={() => void recoverEffort()}>
              {t("settings:assistant.thinking.useRecovery", { effort: t(`settings:assistant.thinking.values.${status.recoveryEffort}`) })}
            </Button>
          ) : null}
          <div className="vx-assistant-context">
            {page ? (
              <Badge variant="outline">{t("shell:assistant.contextPage", { page: contextPageLabels[page] })}</Badge>
            ) : null}
            {instanceName ? (
              <Badge variant="outline" className="vx-assistant-context-instance">
                {t("shell:assistant.contextInstance", { name: instanceName })}
              </Badge>
            ) : null}
            <Badge variant="outline">{permissionLabels[permission]}</Badge>
            {activeToolCount > 0 ? (
              <span className="vx-assistant-tools">{t("shell:assistant.toolCount", { count: activeToolCount })}</span>
            ) : null}
          </div>
        </div>

        {wakeReason ? (
          <div className="vx-assistant-wake" role="status" data-testid="lumen-wake-banner">
            <Sparkles size={ICON.sm} aria-hidden="true" />
            <span>{wakeReason}</span>
          </div>
        ) : null}

        <div className="vx-assistant-transcript-box">
          <div
            ref={transcriptRef}
            className="vx-assistant-transcript vx-well"
            role="log"
            tabIndex={0}
            data-focus-mode="inset"
            aria-label={t("shell:assistant.transcript")}
            aria-live="polite"
            onScroll={settle}
          >
            <div className="vx-assistant-transcript-content">
            {entries.length === 0 ? (
              <div className="vx-assistant-empty">
                <LumenStar />
                {status ? (
                  <p>
                    {status.ready
                      ? t("shell:assistant.emptyReady")
                      : t("shell:assistant.emptyUnconfigured")}
                  </p>
                ) : null}
                {status?.ready ? (
                  <div className="vx-assistant-prompts">
                    {quickPrompts.map((prompt) => (
                      <Button
                        key={prompt}
                        variant="secondary"
                        disabled={busy}
                        onClick={() => {
                          setInput(prompt);
                          textareaRef.current?.focus();
                        }}
                      >
                        <span>{prompt}</span>
                        <ChevronRight size={ICON.sm} aria-hidden="true" />
                      </Button>
                    ))}
                  </div>
                ) : status ? (
                  <Button variant="primary" onClick={configureLumen}>
                    {t("shell:assistant.configure")}
                  </Button>
                ) : null}
              </div>
            ) : (
              transcriptRows
            )}

            {answerPhase === "writing" && liveAnswer.current ? (
              <LiveAnswer answer={liveAnswer.current} follow={follow} />
            ) : answerPhase === "waiting" ? (
              <div className="vx-assistant-thinking" role="status">
                <span className="vx-assistant-avatar" aria-hidden="true"><LumenMark activity="waiting" /></span>
                <span className="vx-assistant-thinking__dots" aria-hidden="true"><i /><i /><i /></span>
                <span>{t("shell:assistant.thinking")}</span>
                <ChildLine text={!childLive ? null
                  : childLive.toolLabel ? t("shell:assistant.child.checking", { tool: toolLabel(childLive.toolLabel) })
                    : t(childLive.state === "queued" ? "shell:assistant.child.starting" : "shell:assistant.child.working")} />
              </div>
            ) : null}

            {error ? (
              <Notice
                tone="danger"
                className="vx-assistant-error"
                actions={images.length > 0 && requestError && !lastRequestRef.current ? (
                  <Button size="sm" variant="secondary" disabled={busy || switching || preparing || locked || !ready || !message.trim()}
                    onClick={() => sendMessage(true)}>{t("shell:assistant.images.textOnly")}</Button>
                ) : (lastRequestRef.current || refreshNeededRef.current || statusFailedRef.current) && (
                  <Button size="sm" variant="secondary" disabled={busy || switching || (!ready && Boolean(lastRequestRef.current))} onClick={() => void retryLastRequest()}>
                    {error.code === "assistant.unsupportedEffort" && lastRequestRef.current && lastRequestRef.current.kind !== "retry" && lastRequestRef.current.useAuto
                      ? t("shell:assistant.useAutoHere") : t("common:actions.retry")}
                  </Button>
                )}
              >
                {errorMessage(error)}
              </Notice>
            ) : null}
            </div>
          </div>

          <i className="vx-assistant-transcript-rim" aria-hidden="true" />

          <Button
            className="vx-assistant-jump"
            size="sm"
            variant="secondary"
            data-visible={!atLatest && entries.length > 0 ? "true" : undefined}
            tabIndex={!atLatest && entries.length > 0 ? 0 : -1}
            aria-hidden={!atLatest && entries.length > 0 ? undefined : true}
            onClick={toLatest}
          >
            {t("shell:assistant.jumpToLatest")}
          </Button>
        </div>

        {shownApprovals.length > 0 ? (
          <section
            className="vx-assistant-approval"
            role="region"
            aria-labelledby={`${approvalBaseId}-heading`}
            data-testid="lumen-approval"
            data-present={locked ? "true" : "false"}
          >
            <h3 id={`${approvalBaseId}-heading`} ref={approvalHeadingRef} tabIndex={-1}>
              {t("shell:assistant.approvalTitle")}
            </h3>
            <p>
              {shownApprovals.every((call) => (call.reason ?? "controlled") === "controlled")
                ? t("shell:assistant.approvalDescription")
                : t("shell:assistant.approvalDescriptionFullAccess")}
            </p>
            <ul className="vx-assistant-approval__list">
              {shownApprovals.map((call, index) => {
                const argEntries = call.arguments && typeof call.arguments === "object" && !Array.isArray(call.arguments)
                  ? Object.entries(call.arguments as Record<string, unknown>)
                  : [];
                const details = call.details ?? [];
                const itemId = `${approvalBaseId}-call-${index}`;
                const note = reasonNote(call);
                // Never fall back to the backend's English call.description.
                const description = toolDescription(call.name);
                return (
                  <li className="vx-assistant-approval__item" key={call.id} data-call-id={call.id}>
                    <div className="vx-assistant-approval__head">
                      <span className="vx-assistant-trace__name" id={`${itemId}-name`} title={call.name}>{toolLabel(call.name)}</span>
                      {shownApprovals.length > 1 ? (
                        <label className="vx-assistant-approval__allow">
                          <input
                            type="checkbox"
                            checked={allowedIds.has(call.id)}
                            disabled={busy || approvalClosing}
                            aria-labelledby={`${itemId}-allow ${itemId}-name`}
                            onChange={(event) => toggleAllowed(call.id, event.target.checked)}
                          />
                          <span id={`${itemId}-allow`}>{t("shell:assistant.approvalAllow")}</span>
                        </label>
                      ) : null}
                    </div>
                    {note ? <p className="vx-assistant-approval__reason">{note}</p> : null}
                    {details.length > 0 ? (
                      <dl className="vx-assistant-approval__details">
                        {details.map((detail, detailIndex) => (
                          <div key={`${detail.field}-${detailIndex}`} data-unresolved={detail.unresolved ? "true" : undefined}>
                            <dt>{detailLabel(detail.field)}</dt>
                            <dd>
                              {detail.value === "" ? t("shell:assistant.approvalEmptyValue") : detail.value}
                              {detail.unresolved ? (
                                <span className="vx-assistant-approval__unconfirmed">
                                  {t("shell:assistant.approvalUnconfirmed")}
                                </span>
                              ) : null}
                            </dd>
                          </div>
                        ))}
                      </dl>
                    ) : null}
                    {description ? <p>{description}</p> : null}
                    {call.unresolved ? (
                      <p className="vx-assistant-approval__warning" role="note">
                        <AlertTriangle size={ICON.sm} aria-hidden="true" />
                        <span>{t("shell:assistant.approvalUnresolved")}</span>
                      </p>
                    ) : null}
                    <details className="vx-assistant-approval__technical">
                      <summary>{t("shell:assistant.approvalTechnical")}</summary>
                      <p className="vx-assistant-approval__tool-id"><code>{call.name}</code></p>
                      {argEntries.length > 0 ? (
                        <dl className="vx-assistant-approval__args">
                          {argEntries.map(([key, value]) => (
                            <div key={key}>
                              <dt>{key}</dt>
                              <dd>{formatArgValue(value)}</dd>
                            </div>
                          ))}
                        </dl>
                      ) : (
                        <pre>{JSON.stringify(call.arguments, null, 2)}</pre>
                      )}
                    </details>
                  </li>
                );
              })}
            </ul>
            {shownApprovals.length === 1 ? (
              <div className="vx-action-row">
                <Button
                  variant="primary"
                  icon={<Check size={ICON.sm} />}
                  loading={busy}
                  disabled={approvalClosing}
                  onClick={() => void resolveApprovals([shownApprovals[0].id])}
                >
                  {t("shell:assistant.approveAction")}
                </Button>
                <Button
                  variant="secondary"
                  icon={<X size={ICON.sm} />}
                  disabled={busy || approvalClosing}
                  onClick={() => void resolveApprovals([])}
                >
                  {t("shell:assistant.denyAction")}
                </Button>
              </div>
            ) : (
              <div className="vx-action-row">
                <Button
                  variant="primary"
                  icon={<Check size={ICON.sm} />}
                  loading={busy}
                  disabled={approvalClosing || allowedIds.size === 0}
                  onClick={() => void resolveApprovals([...allowedIds])}
                >
                  {t("shell:assistant.approvalRunAllowed")}
                </Button>
                <Button
                  variant="secondary"
                  icon={<X size={ICON.sm} />}
                  disabled={busy || approvalClosing}
                  onClick={() => void resolveApprovals([])}
                >
                  {t("shell:assistant.approvalDenyAll")}
                </Button>
              </div>
            )}
          </section>
        ) : null}
        </div>

        <form className="vx-assistant-composer" data-dialog-actions onSubmit={handleSubmit}>
          {shownApprovals.length > 0 ? (
            <p
              className="vx-assistant-locked"
              id={lockedHintId}
              data-present={locked ? "true" : "false"}
            >
              <Lock size={ICON.sm} aria-hidden="true" />
              <span>{t("shell:assistant.composerLocked")}</span>
            </p>
          ) : null}
          <div className="vx-assistant-composer__field" data-disabled={busy || locked || undefined}>
          <span className="vx-assistant-composer__signal" aria-hidden="true"><i /><i /><i /><i /></span>
          <div ref={composerRef} className="vx-threads__composer">
          <Collapse className="vx-lumen-tray" open={Boolean(images.length || preparing || issue)}>
            <ImageStrip images={images} onView={onView} onRemove={id => {
              remove(id);
              textareaRef.current?.focus();
            }} />
            <span role="status">
              {issue && t(`shell:assistant.images.${issue}`)}
              {issue && images.length > 0 && " "}
              {preparing && !issue ? t("shell:assistant.images.preparing")
                : images.length > 0 && t("shell:assistant.images.saved")}
            </span>
          </Collapse>
          <textarea
            ref={textareaRef}
            onPaste={event => {
              if (!active || busy || locked) return;
              paste(event, text => { setRepair(null); setInput(text); });
            }}
            data-dialog-autofocus={active ? "" : undefined}
            aria-label={t("shell:assistant.inputLabel")}
            aria-describedby={locked ? lockedHintId : undefined}
            placeholder={
              status?.ready
                ? t("shell:assistant.inputPlaceholder")
                : t("shell:assistant.inputUnconfiguredPlaceholder")
            }
            value={message}
            disabled={busy || locked}
            onChange={(event) => {
              setRepair(null);
              setInput(event.target.value);
            }}
            onKeyDown={handleKeyDown}
          />
          <div className="vx-assistant-composer__actions">
            <Button
              variant="ghost"
              size="sm"
              icon={<Trash2 size={ICON.sm} />}
              // While a reply is being written, Clear is how to stop it.
              disabled={locked || (!busy && entries.length === 0 && pendingApprovals.length === 0)}
              onClick={() => { captureStar(); captureSent(false); startSession(true); }}
            >
              {t("shell:assistant.clear")}
            </Button>
            <span className="vx-assistant-composer__hint" aria-hidden="true">{t("shell:assistant.sendHint")}</span>
            <Button
              type="submit"
              size="sm"
              variant={sendVariant}
              icon={<Send size={ICON.sm} />}
              loading={busy}
              disabled={(!message.trim() && !images.length) || preparing || overLimit || switching || locked || !status?.ready}
            >
              {t("shell:assistant.send")}
            </Button>
          </div>
          </div>
          </div>
        </form>
      </div>
    </div>
  </>;
}
