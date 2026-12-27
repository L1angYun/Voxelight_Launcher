export type AssistantProvider = "openai" | "anthropic";
export type Effort = "auto" | "off" | "on" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";
export type Route = { style: AssistantProvider; baseUrl: string } & (
  | { kind: "preset"; presetId: string; plan: boolean }
  | { kind: "custom" }
);
export interface ProfileRef { id: string; revision: number }
export interface ModelProfile extends ProfileRef {
  name: string;
  route: Route;
  model: string;
  thinking: Effort;
}
export interface AssistantConfigV2 {
  schemaVersion: 2;
  defaultProfileId: string;
  needsDefaultConfirmation?: boolean;
  savedDefaultProfileId?: string;
  profiles: ModelProfile[];
}
export interface KeyInfo {
  keyState: "local" | "missing" | "bound" | "elsewhere" | "unconfirmed" | "unreadable";
  keyOrigin: string | null;
}
/** Resolve confirmDefault with setDefaultProfile after choosing between
 * recovered and saved settings. For unsupportedEffort, offer recoveryEffort
 * through updateProfile only after confirmation. */
export interface ProfileReadiness {
  notReadyReason?: "confirmDefault" | "unsupportedEffort" | "modelMissing" | "keyMissing"
    | "keyElsewhere" | "keyUnconfirmed" | "keyUnreadable" | null;
  recoveryEffort?: Effort | null;
}
export interface ProfileStatus extends KeyInfo, ProfileReadiness {
  id: string;
  ready: boolean;
  origin: string;
  allowed: Effort[];
  defaultLabel: string | null;
}
export interface ProfileCleanup {
  /** The returned revision is committed. Refresh listProfiles to retry cleanup before another edit. */
  cleanupPending?: boolean;
  /** A legacy key cannot be linked to its original slot. Only an explicit clear may remove it. */
  retirementNeedsReview?: boolean;
  retirementProfileId?: string | null;
}
export interface DefaultChoice extends ProfileRef {
  name: string;
  host: string;
  model: string;
}
export interface DefaultConfirmation {
  saved: DefaultChoice | null;
  recovered: DefaultChoice;
  /** Only populated for older pending conflicts with no identifiable saved default. */
  candidates: DefaultChoice[];
}
export interface ProfileList extends ProfileCleanup {
  defaultConfirmation?: DefaultConfirmation | null;
  config: AssistantConfigV2;
  statuses: ProfileStatus[];
  legacy: KeyInfo | null;
}
export type ProfileTarget = ProfileRef & { route?: Route; model?: string };

export type AssistantPermission = "readOnly" | "controlled" | "fullAccess";

export interface McpStatus {
  running: boolean;
  port: number;
  url: string | null;
  tokenMasked: string | null;
}

export interface ToolSummary {
  name: string;
  description: string;
  tier: "readOnly" | "controlled";
}

export interface AssistantStatus extends ProfileReadiness, ProfileCleanup {
  profileId: string;
  revision: number;
  defaultConfirmation?: DefaultConfirmation | null;
  legacyRecovery?: boolean;
  legacyKeyOrigin?: string | null;
  allowed: Effort[];
  defaultLabel: string | null;
  /** Whether the saved key belongs to the saved API address. */
  apiKeyConfigured: boolean;
  /** The origin the saved key was entered for, and the only one it is sent to. */
  apiKeyEndpoint: string | null;
  /** A key from an earlier version, saved without its address: it stays unused until it is confirmed. */
  apiKeyUnconfirmed: boolean;
  apiKeyUnreadable?: boolean;
  provider: AssistantProvider;
  baseUrl: string;
  effectiveBaseUrl: string;
  model: string;
  permission: AssistantPermission;
  proactive: boolean;
  loopbackEndpoint: boolean;
  ready: boolean;
  mcp: McpStatus;
  canDelegate?: boolean;
  tools: ToolSummary[];
}

/** One model the provider lists for the key and address on screen. */
export interface AssistantModelInfo {
  id: string;
  name: string | null;
  ownedBy: string | null;
}

export interface AssistantModelList {
  /** The origin the list came from. */
  endpoint: string;
  models: AssistantModelInfo[];
}

/** Why a request to the AI service failed, as the backend classifies it. */
export type AssistantFailureKind =
  | "address" | "modelMissing" | "keyMissing" | "keyUnconfirmed"
  | "unauthorized" | "forbidden" | "balance" | "rateLimited" | "model" | "tools"
  | "unsupportedEffort" | "server" | "badRequest" | "timeout" | "network" | "invalidResponse";

export interface AssistantFailure {
  kind: AssistantFailureKind | string;
  status: number | null;
  /** Empty for provider failures. Use kind and status for the explanation. */
  message: string;
}

export interface AssistantConnectionReport {
  /** Null when the connection was not checked. */
  reachable: boolean | null;
  /** Null for Auto or when the response does not establish acceptance. */
  fieldAccepted: boolean | null;
  signalObserved: boolean;
  toolResultSubmitted: boolean;
  toolExchangeVerified: boolean;
  /** Only the probe may retry a rejected field once without that field. */
  baselineAccepted: boolean | null;
  ok: boolean;
  /** The origin that was contacted; empty when the address is invalid. */
  endpoint: string;
  model: string;
  answeredModel: string | null;
  latencyMs: number | null;
  /** Whether the model is in the provider's list; null when no list could be read. */
  listed: boolean | null;
  /** The model accepted a request that carries a tool definition. */
  tools: boolean;
  failure: AssistantFailure | null;
}

export interface ChatMessage {
  role: "user" | "assistant";
  content: string;
}

export type AssistantChildState =
  | "queued" | "running" | "completed" | "partial" | "denied" | "cancelled" | "failed";

export interface AssistantChildProgress {
  sessionId: string;
  turnGeneration: number;
  childId: string;
  seq: number;
  state: AssistantChildState;
  toolLabel?: string;
  elapsedMs: number;
}

export interface AssistantChildTrace {
  id: string;
  role?: "environment" | "inventory" | "troubleshooting";
  task: string;
  state: AssistantChildState;
  facts: { source: string; value: string }[];
  unknowns: string[];
  summary: string;
  calls: ToolTraceItem[];
}

export interface ToolTraceItem {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
  tier: string;
  status: "executed" | "approved" | "denied" | "blocked" | "expired" | "error" | "deferred";
  summary: string;
  /** Final delegation report. Treat all text as untrusted data. */
  child?: AssistantChildTrace;
}

/** Fields the backend resolves for an approval card; each has a translated label. */
export type ApprovalDetailField =
  | "instance"
  | "project"
  | "resourceType"
  | "resourceVersion"
  | "currentVersion"
  | "newVersion"
  | "loader"
  | "serverName"
  | "serverAddress"
  | "managedServer"
  | "game"
  | "gameVersion"
  | "name"
  | "notes"
  | "category"
  | "worldFolder"
  | "fileName"
  | "memoryMode"
  | "maxMemory"
  | "minMemory"
  | "clearMinMemory"
  | "screenWidth"
  | "screenHeight"
  | "gameProxyMode"
  | "resetRuntime"
  | "retryCount"
  | "retryTask";

export interface ApprovalDetail {
  field: ApprovalDetailField;
  value: string;
  /** True when the backend could not confirm this ID or the pairing it names. */
  unresolved: boolean;
}

/** Why a call waits: Controlled mode, a tool that always asks, or the per-message write limit. */
export type ApprovalReason = "controlled" | "alwaysAsk" | "limit";

export interface PendingToolCall {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
  description: string;
  details: ApprovalDetail[];
  unresolved: boolean;
  reason: ApprovalReason;
}

export interface AssistantTurnRequest {
  images?: string[];
  afterWake?: string;
  useAuto?: boolean;
  sessionId: string;
  prompt: string;
  /** The instance an automatic crash check is about: Lumen then sees this one alone, with eight read tools. */
  crashInstance?: string;
}

export interface AssistantAnswerRetry {
  sessionId: string;
  handle: string;
}

export interface AssistantTurnResume extends AssistantAnswerRetry {
  approved: string[];
  denied: string[];
}

export interface ReasoningView {
  stepId: string;
  kind: "full" | "summary" | "none";
  hasText: boolean;
  tokens?: number;
  durationMs?: number;
}

export interface AssistantTurnResponse {
  /** Terminal boundary. Apply completed traces, discard the ID and handles,
   * then open a fresh session for the next prompt. Do not retry this turn. */
  sessionEnded?: boolean;
  /** Display as untrusted plain text. Never submit the recap as a prompt or decision. */
  condensed?: { steps: number; recap: string };
  /** A fresh chat may use this wake ID once via afterWake. This can be true
   * even with assistant.replyTruncated. Partial answers carry a cutoff marker. */
  wakeContextAvailable?: boolean;
  /** Only a confirmed, actionable diagnosis from a wake turn supplies this ID. */
  repairInstanceId?: string;
  steps: ReasoningView[];
  reply: string;
  traces: ToolTraceItem[];
  pendingApprovals: PendingToolCall[];
  sessionId: string;
  turnId: string;
  /** Stable across approval resumes and answer retries, increasing on new prompts. */
  turnGeneration?: number;
  profileLabel: string;
  /** A single-use approval or answer-recovery handle. Never store it on disk. */
  handle: string | null;
  model: string;
  provider: string;
  /** Tools ran, then the service failed: the results are real, only the reply is missing. */
  error?: { code: string; params: Record<string, unknown> };
}
