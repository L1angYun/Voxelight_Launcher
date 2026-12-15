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
  profiles: ModelProfile[];
}
export interface KeyInfo {
  keyState: "local" | "missing" | "bound" | "elsewhere" | "unconfirmed" | "unreadable";
  keyOrigin: string | null;
}
export interface ProfileStatus extends KeyInfo {
  id: string;
  ready: boolean;
  origin: string;
  allowed: Effort[];
  defaultLabel: string | null;
}
export interface ProfileList {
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

export interface AssistantStatus {
  profileId: string;
  revision: number;
  legacyRecovery?: boolean;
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
  | "server" | "badRequest" | "timeout" | "network" | "invalidResponse";

export interface AssistantFailure {
  kind: AssistantFailureKind | string;
  status: number | null;
  /** The provider's own words, without the key; empty when it said nothing. */
  message: string;
}

export interface AssistantConnectionReport {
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

export interface ToolTraceItem {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
  tier: string;
  status: "executed" | "approved" | "denied" | "blocked" | "expired" | "error";
  summary: string;
}

/** Fields the backend resolves for an approval card; each has a translated label. */
export type ApprovalDetailField =
  | "instance"
  | "project"
  | "resourceType"
  | "resourceVersion"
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

export interface PendingContinuation {
  provider: string;
  providerMessages: unknown[];
  completedResults: unknown[];
  pendingCalls: PendingToolCall[];
  round: number;
  wake?: boolean;
  unapprovedWrites?: number;
}

export interface AssistantTurnRequest {
  messages: ChatMessage[];
  approvedCallIds?: string[];
  deniedCallIds?: string[];
  pendingContinuation?: PendingContinuation;
  /** Set only for a prompt the launcher sends by itself; the backend keeps that turn read-only. */
  wake?: boolean;
}

export interface AssistantTurnResponse {
  reply: string;
  traces: ToolTraceItem[];
  pendingApprovals: PendingToolCall[];
  continuation: PendingContinuation | null;
  model: string;
  provider: string;
  /** Tools ran, then the service failed: the results are real, only the reply is missing. */
  error?: { code: string; params: Record<string, unknown> };
}
