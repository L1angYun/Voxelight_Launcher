import type { AssistantProvider } from "../../lib/assistantTypes";

/** One address of a service, in an API style. */
export interface AssistantEndpoint {
  provider: AssistantProvider;
  baseUrl: string;
}

/**
 * A subscription some services sell beside the pay-as-you-go API (a coding or
 * token plan). It has its own address, and often its own key; calls to the
 * ordinary address are billed by use and never count against the plan.
 */
export interface AssistantPlan extends AssistantEndpoint {
  /** The service's own name for the plan; a product name, not translated. */
  name: string;
  aliases?: AssistantEndpoint[];
  exampleModel?: string;
}

/** What kind of service it is: a company's own models, a platform that serves many, or a program on this computer.
 * Never a country: services come from many places, and "abroad" depends on the reader. */
export type AssistantPresetGroup = "makers" | "platform" | "local";

/** A service Lumen knows the address of. Choosing one fills in the API style and address. */
export interface AssistantPreset extends AssistantEndpoint {
  id: string;
  group: AssistantPresetGroup;
  /** Other addresses of the same service that count as this preset. */
  aliases?: AssistantEndpoint[];
  /** A model name to show as an example; only names the service documents. */
  exampleModel?: string;
  plan?: AssistantPlan;
  /** Runs on this computer and needs no key. */
  local?: boolean;
  /** From a company in China. Only the order uses it: Chinese readers see these first. */
  china?: boolean;
}

export const CUSTOM_PRESET = "custom";

const GROUP_ORDER: AssistantPresetGroup[] = ["makers", "platform", "local"];

/** The presets by kind. Inside a kind, Chinese readers see the services from China first, as those are the ones
 * they reach without trouble; every other reader sees them after the rest. */
export function orderedPresets(language: string): AssistantPreset[] {
  const chineseFirst = language.toLowerCase().startsWith("zh");
  const rank = (item: AssistantPreset) => GROUP_ORDER.indexOf(item.group) * 2 + (Boolean(item.china) === chineseFirst ? 0 : 1);
  return ASSISTANT_PRESETS.map((item, index) => ({ item, index }))
    .sort((a, b) => rank(a.item) - rank(b.item) || a.index - b.index)
    .map(({ item }) => item);
}

export const ASSISTANT_PRESETS: AssistantPreset[] = [
  { id: "deepseek", group: "makers", china: true, provider: "openai", baseUrl: "https://api.deepseek.com", exampleModel: "deepseek-flash",
    aliases: [{ provider: "openai", baseUrl: "https://api.deepseek.com/v1" }, { provider: "anthropic", baseUrl: "https://api.deepseek.com/anthropic" }] },
  { id: "dashscope", group: "makers", china: true, provider: "openai", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    plan: { name: "Coding Plan", provider: "openai", baseUrl: "https://coding.dashscope.aliyuncs.com/v1",
      aliases: [{ provider: "anthropic", baseUrl: "https://coding.dashscope.aliyuncs.com/apps/anthropic" }] } },
  { id: "moonshot", group: "makers", china: true, provider: "openai", baseUrl: "https://api.moonshot.cn/v1", aliases: [{ provider: "openai", baseUrl: "https://api.moonshot.ai/v1" }],
    plan: { name: "Kimi Code", provider: "openai", baseUrl: "https://api.kimi.com/coding/v1", exampleModel: "kimi-for-coding",
      aliases: [{ provider: "anthropic", baseUrl: "https://api.kimi.com/coding" }] } },
  { id: "zhipu", group: "makers", china: true, provider: "openai", baseUrl: "https://open.bigmodel.cn/api/paas/v4",
    plan: { name: "GLM Coding Plan", provider: "openai", baseUrl: "https://open.bigmodel.cn/api/coding/paas/v4" } },
  { id: "volcengine", group: "makers", china: true, provider: "openai", baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
    plan: { name: "Coding Plan", provider: "openai", baseUrl: "https://ark.cn-beijing.volces.com/api/coding/v3", exampleModel: "ark-code-latest",
      aliases: [{ provider: "anthropic", baseUrl: "https://ark.cn-beijing.volces.com/api/coding" }] } },
  { id: "mimo", group: "makers", china: true, provider: "openai", baseUrl: "https://api.xiaomimimo.com/v1",
    aliases: [{ provider: "anthropic", baseUrl: "https://api.xiaomimimo.com/anthropic" }],
    plan: { name: "Token Plan", provider: "openai", baseUrl: "https://token-plan-cn.xiaomimimo.com/v1",
      aliases: [
        { provider: "openai", baseUrl: "https://token-plan-sgp.xiaomimimo.com/v1" },
        { provider: "openai", baseUrl: "https://token-plan-ams.xiaomimimo.com/v1" },
        { provider: "anthropic", baseUrl: "https://token-plan-cn.xiaomimimo.com/anthropic" },
      ] } },
  { id: "minimax", group: "makers", china: true, provider: "openai", baseUrl: "https://api.minimaxi.com/v1",
    aliases: [{ provider: "openai", baseUrl: "https://api.minimax.io/v1" }, { provider: "anthropic", baseUrl: "https://api.minimaxi.com/anthropic" }] },
  { id: "stepfun", group: "makers", china: true, provider: "openai", baseUrl: "https://api.stepfun.com/v1",
    plan: { name: "Step Plan", provider: "openai", baseUrl: "https://api.stepfun.com/step_plan/v1",
      aliases: [{ provider: "anthropic", baseUrl: "https://api.stepfun.com/step_plan" }] } },
  { id: "qianfan", group: "makers", china: true, provider: "openai", baseUrl: "https://qianfan.baidubce.com/v2",
    plan: { name: "Coding Plan", provider: "openai", baseUrl: "https://qianfan.baidubce.com/v2/coding", exampleModel: "qianfan-code-latest",
      aliases: [{ provider: "anthropic", baseUrl: "https://qianfan.baidubce.com/anthropic/coding" }] } },
  { id: "openai", group: "makers", provider: "openai", baseUrl: "https://api.openai.com/v1" },
  { id: "anthropic", group: "makers", provider: "anthropic", baseUrl: "https://api.anthropic.com", exampleModel: "claude-haiku-5-5" },
  { id: "gemini", group: "makers", provider: "openai", baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai" },
  { id: "xai", group: "makers", provider: "openai", baseUrl: "https://api.x.ai/v1" },
  { id: "mistral", group: "makers", provider: "openai", baseUrl: "https://api.mistral.ai/v1" },
  { id: "siliconflow", group: "platform", china: true, provider: "openai", baseUrl: "https://api.siliconflow.cn/v1" },
  { id: "openrouter", group: "platform", provider: "openai", baseUrl: "https://openrouter.ai/api/v1" },
  { id: "ollama", group: "local", provider: "openai", baseUrl: "http://127.0.0.1:11434/v1", local: true,
    aliases: [{ provider: "openai", baseUrl: "http://localhost:11434/v1" }] },
  { id: "lmstudio", group: "local", provider: "openai", baseUrl: "http://127.0.0.1:1234/v1", local: true,
    aliases: [{ provider: "openai", baseUrl: "http://localhost:1234/v1" }] },
];

/** The address used when the field is empty, as the backend resolves it. */
export const DEFAULT_BASE_URL: Record<AssistantProvider, string> = {
  openai: "https://api.openai.com/v1",
  anthropic: "https://api.anthropic.com",
};

export function effectiveBaseUrl(provider: AssistantProvider, baseUrl: string): string {
  return baseUrl.trim() || DEFAULT_BASE_URL[provider] || DEFAULT_BASE_URL.openai;
}

/** Scheme and host in lower case, no trailing slash: two spellings of one address compare equal. */
function comparable(url: string): string {
  const trimmed = url.trim().replace(/\/+$/, "");
  try {
    const parsed = new URL(trimmed);
    return `${parsed.protocol}//${parsed.host}${parsed.pathname.replace(/\/+$/, "")}`.toLowerCase();
  } catch {
    return trimmed.toLowerCase();
  }
}

function matches(entries: AssistantEndpoint[], provider: AssistantProvider, address: string): boolean {
  return entries.some((entry) => entry.provider === provider && comparable(entry.baseUrl) === address);
}

/** The service and billing the saved style and address belong to; `custom` when no preset has them. */
export function serviceFor(provider: AssistantProvider, baseUrl: string): { id: string; plan: boolean } {
  const address = comparable(effectiveBaseUrl(provider, baseUrl));
  for (const preset of ASSISTANT_PRESETS) {
    if (matches([preset, ...(preset.aliases ?? [])], provider, address)) return { id: preset.id, plan: false };
    if (preset.plan && matches([preset.plan, ...(preset.plan.aliases ?? [])], provider, address)) return { id: preset.id, plan: true };
  }
  return { id: CUSTOM_PRESET, plan: false };
}

/** The preset the saved style and address belong to, or `custom`. */
export function presetFor(provider: AssistantProvider, baseUrl: string): string {
  return serviceFor(provider, baseUrl).id;
}

export function presetById(id: string): AssistantPreset | undefined {
  return ASSISTANT_PRESETS.find((preset) => preset.id === id);
}

/** The host a preset sends to, shown beside its name. */
export function presetHost(preset: AssistantPreset): string {
  try {
    return new URL(preset.baseUrl).host;
  } catch {
    return preset.baseUrl;
  }
}

/** An address on this computer: no key is needed and none is sent. */
export function isLoopbackAddress(url: string): boolean {
  try {
    return ["127.0.0.1", "localhost", "[::1]"].includes(new URL(url.trim()).hostname);
  } catch {
    return false;
  }
}
