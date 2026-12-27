/**
 * listenAssistantChildren(sessionId, onProgress) subscribes to lumen://child
 * for this window. Payload is { sessionId, turnGeneration, childId, seq,
 * state, toolLabel?, elapsedMs }. Subscribe before sending. Call reconcile
 * with each response, including pauses. Replace progress with traces[].child,
 * which is authoritative. Call close on Stop, session change or unmount.
 * Show condensed.recap and child text as plain untrusted data only.
 *
 * Turn replies include steps in provider order. Fetch plain text only when
 * expanding a step with hasText. Clear the text on collapse or session end.
 * getAssistantReasoning(sessionId, stepId) never returns replay material.
 *
 * For confirmDefault, show defaultConfirmation.saved and .recovered.
 * If saved is null, offer .candidates alongside recovered. Each choice
 * carries name, host, model, id and revision. Pass the explicit choice
 * to setDefaultProfile. No profile is ready until the choice commits.
 *
 * listProfiles returns config.profiles and statuses joined by id. Use the
 * selected profile's revision for edits and tests. Replace both lists from
 * the mutation result. Only offer status.allowed and label Auto with
 * status.defaultLabel. Pass a route and model together to test a draft.
 * Adopt the returned revision even when cleanupPending is true. Refresh
 * listProfiles to retry cleanup. Do not repeat the committed change.
 * For retirementNeedsReview use clearLegacyKey only on explicit removal.
 * No reply includes a key. A duplicate always starts without one.
 *
 * openAssistantSession binds the selected profile and revision. Call
 * assistantChat with that ID and each new prompt. resumeAssistantTurn takes
 * decisions for the pending cards. retryAssistantAnswer takes the handle
 * returned with a failed answer. Each handle is single-use. Discard the ID
 * with cancelAssistantSession on clear, close or a profile change.
 * For a separate read-only turn on the default profile, open with
 * { wake: true }, pass its ID to assistantWake and cancel on replacement.
 * Send that ID as afterWake on the first prompt of a fresh matching chat
 * when wakeContextAvailable is true, including assistant.replyTruncated.
 * Rust quotes only the prompt and answer with a cutoff marker if partial.
 * An explicit retry with { useAuto: true } keeps the conversation and
 * leaves the saved effort unchanged. Never retry a tool or approval this way.
 * testProfileConnection returns reachability, field acceptance, observed
 * signal and inert tool verification separately. Auto has null acceptance.
 */
import { listen } from "@tauri-apps/api/event";
import { command } from "./launcher";
import type {
  AssistantAnswerRetry, AssistantChildProgress, AssistantConnectionReport, AssistantModelList, AssistantTurnRequest,
  AssistantTurnResponse, AssistantTurnResume, Effort, ModelProfile, ProfileList,
  ProfileRef, ProfileTarget, Route,
} from "./assistantTypes";

type Change =
  | { kind: "create"; name: string }
  | { kind: "clearLegacy" }
  | (ProfileRef & (
    | { kind: "duplicate" | "rename"; name: string }
    | { kind: "delete"; replacement?: string }
    | { kind: "setDefault" | "clearKey" }
    | { kind: "update"; route: Route; model: string; thinking: Effort; reuseKey: boolean }
    | { kind: "saveKey"; secret: string; expectedOrigin: string; route?: Route; model?: string }
    | { kind: "confirmLegacy"; expectedOrigin: string }
  ));

const ref = ({ id, revision }: ProfileRef) => ({ id, revision });
const edit = (change: Change) => command<ProfileList>("edit_assistant_profile", { change });

export const listProfiles = () => command<ProfileList>("list_assistant_profiles");
export const createProfile = (name: string) => edit({ kind: "create", name });
export const renameProfile = (p: ProfileRef, name: string) => edit({ kind: "rename", ...ref(p), name });
export const duplicateProfile = (p: ProfileRef, name: string) => edit({ kind: "duplicate", ...ref(p), name });
export const deleteProfile = (p: ProfileRef, replacement?: string) => edit({ kind: "delete", ...ref(p), replacement });
export const setDefaultProfile = (p: ProfileRef) => edit({ kind: "setDefault", ...ref(p) });
export const updateProfile = (p: Omit<ModelProfile, "name">, reuseKey = false) =>
  edit({ kind: "update", ...ref(p), route: p.route, model: p.model, thinking: p.thinking, reuseKey });
export const saveProfileKey = (p: ProfileTarget, expectedOrigin: string, secret: string) =>
  edit({ kind: "saveKey", ...ref(p), route: p.route, model: p.model, expectedOrigin, secret });
export const clearProfileKey = (p: ProfileRef) => edit({ kind: "clearKey", ...ref(p) });
export const confirmLegacyKey = (p: ProfileRef, expectedOrigin: string) =>
  edit({ kind: "confirmLegacy", ...ref(p), expectedOrigin });
export const clearLegacyKey = () => edit({ kind: "clearLegacy" });
const draft = (p: ProfileTarget) => ({ ...ref(p), route: p.route, model: p.model });
export const listProfileModels = (p: ProfileTarget) =>
  command<AssistantModelList>("list_assistant_models", { target: draft(p) });
// A probe can update effort support after the Settings section that started it has gone.
const probeListeners = new Set<() => void>();
export function onProfileTested(listener: () => void) {
  probeListeners.add(listener);
  return () => { probeListeners.delete(listener); };
}
export const testProfileConnection = (p: ProfileTarget) =>
  command<AssistantConnectionReport>("test_assistant_connection", { target: draft(p) })
    .finally(() => { for (const listener of probeListeners) listener(); });

export const openAssistantSession = (
  { id, revision }: ProfileRef, options: { wake?: boolean; useAuto?: boolean } = {},
) => command<string>("open_assistant_session", {
  profileId: id, revision, ...(options.wake && { wake: true }), ...(options.useAuto && { useAuto: true }),
});
export interface AnswerPreview {
  signal: AbortSignal;
  show: (text: string) => void;
}

interface AnswerSnapshot {
  sessionId: string;
  streamId: string;
  seq: number;
  text: string;
}

/** A preview is disposable. Only the command result may enter conversation history. */
async function turn(
  invoke: (args: { request: Record<string, unknown>; streamId?: string }) => Promise<AssistantTurnResponse>,
  request: { sessionId: string } & Record<string, unknown>, preview?: AnswerPreview,
): Promise<AssistantTurnResponse> {
  if (!preview) return invoke({ request });
  const streamId = crypto.randomUUID();
  const { signal, show } = preview;
  let sequence = 0;
  let closed = false;
  const unlisten = await listen<AnswerSnapshot>("lumen://answer", ({ payload }) => {
    if (closed || signal.aborted || payload?.sessionId !== request.sessionId || payload.streamId !== streamId
      || !Number.isSafeInteger(payload.seq) || payload.seq <= sequence || typeof payload.text !== "string") return;
    sequence = payload.seq;
    show(payload.text);
  }).catch(() => null);
  function close() {
    if (closed) return;
    closed = true;
    signal.removeEventListener("abort", close);
    unlisten?.();
  }
  try {
    signal.throwIfAborted();
    signal.addEventListener("abort", close, { once: true });
    // A window that could not subscribe can still request a regular answer.
    return await invoke({ request, ...(unlisten && { streamId }) });
  } finally {
    close();
  }
}

export const assistantChat = ({ sessionId, prompt, images, afterWake, useAuto }: AssistantTurnRequest, preview?: AnswerPreview) =>
  turn(args => command<AssistantTurnResponse>("assistant_chat", args),
    { sessionId, prompt, ...(images?.length && { images }), ...(afterWake && { afterWake }), ...(useAuto && { useAuto }) }, preview);
export const resumeAssistantTurn = ({ sessionId, handle, approved, denied }: AssistantTurnResume, preview?: AnswerPreview) =>
  turn(args => command<AssistantTurnResponse>("resume_assistant_turn", args),
    { sessionId, handle, approved, denied }, preview);
export const retryAssistantAnswer = ({ sessionId, handle }: AssistantAnswerRetry, preview?: AnswerPreview) =>
  turn(args => command<AssistantTurnResponse>("retry_assistant_answer", args),
    { sessionId, handle }, preview);
export const assistantWake = ({ sessionId, prompt, crashInstance }: Omit<AssistantTurnRequest, "afterWake" | "images">, preview?: AnswerPreview) =>
  turn(args => command<AssistantTurnResponse>("assistant_wake", args),
    { sessionId, prompt, ...(crashInstance ? { crashInstance } : {}) }, preview);
export const cancelAssistantSession = (sessionId: string) =>
  command<void>("cancel_assistant_session", { sessionId });

export const getAssistantReasoning = (sessionId: string, stepId: string) =>
  command<string | null>("get_assistant_reasoning", { sessionId, stepId });

export async function listenAssistantChildren(
  sessionId: string, onProgress: (progress: AssistantChildProgress) => void,
) {
  let closed = false;
  let generation = 0;
  const seen = new Map<string, number>();
  function accept(turn: number) {
    if (closed || turn < generation) return false;
    if (turn > generation) {
      generation = turn;
      seen.clear();
    }
    return true;
  }
  const unlisten = await listen<AssistantChildProgress>("lumen://child", ({ payload }) => {
    if (payload.sessionId !== sessionId || !accept(payload.turnGeneration)) return;
    if (payload.seq <= (seen.get(payload.childId) ?? 0)) return;
    const terminal = payload.state !== "queued" && payload.state !== "running";
    seen.set(payload.childId, terminal ? Infinity : payload.seq);
    onProgress(payload);
  });
  return {
    reconcile(reply: AssistantTurnResponse) {
      if (reply.sessionId !== sessionId || !accept(reply.turnGeneration ?? generation)) return;
      if (!reply.handle) {
        generation++;
        seen.clear();
        return;
      }
      for (const trace of reply.traces) {
        if (trace.child) seen.set(trace.child.id, Infinity);
      }
    },
    close() {
      if (closed) return;
      closed = true;
      unlisten();
    },
  };
}
