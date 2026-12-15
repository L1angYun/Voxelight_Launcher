import type { AssistantProvider } from "../../lib/assistantTypes";

/** A service Lumen knows the address of. Choosing one fills in the API style and address. */
export interface AssistantPreset {
  id: string;
  provider: AssistantProvider;
  baseUrl: string;
  /** Other addresses of the same service that count as this preset. */
  aliases?: { provider: AssistantProvider; baseUrl: string }[];
  /** A model name to show as an example; only names the service documents. */
  exampleModel?: string;
  /** Runs on this computer and needs no key. */
  local?: boolean;
}

export const CUSTOM_PRESET = "custom";

export const ASSISTANT_PRESETS: AssistantPreset[] = [
  { id: "deepseek", provider: "openai", baseUrl: "https://api.deepseek.com", exampleModel: "deepseek-flash",
    aliases: [{ provider: "openai", baseUrl: "https://api.deepseek.com/v1" }, { provider: "anthropic", baseUrl: "https://api.deepseek.com/anthropic" }] },
  { id: "dashscope", provider: "openai", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1" },
  { id: "moonshot", provider: "openai", baseUrl: "https://api.moonshot.cn/v1", aliases: [{ provider: "openai", baseUrl: "https://api.moonshot.ai/v1" }] },
  { id: "zhipu", provider: "openai", baseUrl: "https://open.bigmodel.cn/api/paas/v4" },
  { id: "volcengine", provider: "openai", baseUrl: "https://ark.cn-beijing.volces.com/api/v3" },
  { id: "siliconflow", provider: "openai", baseUrl: "https://api.siliconflow.cn/v1" },
  { id: "openai", provider: "openai", baseUrl: "https://api.openai.com/v1" },
  { id: "anthropic", provider: "anthropic", baseUrl: "https://api.anthropic.com", exampleModel: "claude-haiku-5-5" },
  { id: "gemini", provider: "openai", baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai" },
  { id: "openrouter", provider: "openai", baseUrl: "https://openrouter.ai/api/v1" },
  { id: "ollama", provider: "openai", baseUrl: "http://127.0.0.1:11434/v1", local: true,
    aliases: [{ provider: "openai", baseUrl: "http://localhost:11434/v1" }] },
  { id: "lmstudio", provider: "openai", baseUrl: "http://127.0.0.1:1234/v1", local: true,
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

/** The preset the saved style and address belong to, or `custom`. */
export function presetFor(provider: AssistantProvider, baseUrl: string): string {
  const address = comparable(effectiveBaseUrl(provider, baseUrl));
  const match = ASSISTANT_PRESETS.find((preset) =>
    [{ provider: preset.provider, baseUrl: preset.baseUrl }, ...(preset.aliases ?? [])]
      .some((entry) => entry.provider === provider && comparable(entry.baseUrl) === address));
  return match?.id ?? CUSTOM_PRESET;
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
