//! Non-streaming controls for exact deployments. Reviewed 2026-12-15.
//! Keep the choices, default and wire encoding in the same rule. The model
//! string is a deployment identifier. Never infer a family from a prefix.

use crate::models::assistant::{Effort, ModelProfile};
use serde_json::{json, Value};
use Effort::*;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Incompatibility {
    UnsupportedEffort,
    RequiresStreaming,
}

pub(super) struct Capabilities {
    pub allowed: Vec<Effort>,
    pub default_label: &'static str,
}

enum Encoding {
    Provider,
    Level,
    Toggle,
    AdaptiveToggle,
    EnabledLevel,
    OptionalLevel,
    QwenLevel,
    SeparateBudget,
    BudgetOnly,
    SharedBudget,
    StreamingThinking,
    DeepSeekMessages,
    ManualMessages,
    AdaptiveMessages,
}

struct Rule {
    encoding: Encoding,
    allowed: &'static [Effort],
    default_label: &'static str,
}

const fn rule(encoding: Encoding, default_label: &'static str, allowed: &'static [Effort]) -> Rule {
    Rule {
        encoding,
        default_label,
        allowed,
    }
}

const UNKNOWN: Rule = rule(Encoding::Provider, "provider", &[Auto]);
const THREE: &[Effort] = &[Auto, Low, Medium, High];
const FIVE: &[Effort] = &[Auto, Low, Medium, High, Xhigh, Max];
const SWITCH: &[Effort] = &[Auto, Off, On];
const BUDGET: &[Effort] = &[Auto, Off, Low, Medium, High];

// https://developers.openai.com/api/docs/guides/deployment-checklist
// https://developers.openai.com/api/docs/guides/reasoning?api-mode=chat
// These deployments need Responses for tool use. Only advertise text on Chat.
pub(super) fn supports_tools(profile: &ModelProfile) -> bool {
    if profile.route.preset_id() != Some("openai") || profile.route.validate().is_err() {
        return true;
    }
    match profile.model.as_str() {
        "gpt-6-astra" | "gpt-6.1-sol" | "gpt-6.2-astra" | "gpt-6.2-sol" | "gpt-6.3-astra"
        | "gpt-6.1-terra" => false,
        "gpt-6-luna" => profile.thinking == Off,
        _ => true,
    }
}

pub(super) fn capabilities(profile: &ModelProfile) -> Capabilities {
    let row = deployment(profile);
    Capabilities {
        allowed: row.allowed.to_vec(),
        default_label: row.default_label,
    }
}

#[rustfmt::skip]
fn deployment(profile: &ModelProfile) -> Rule {
    use Encoding::*;
    let route = &profile.route;
    let Some(id) = route.preset_id() else { return UNKNOWN };
    // Recheck origin, scheme, path, style and plan against the preset catalog.
    if route.validate().is_err() { return UNKNOWN; }
    let model = profile.model.as_str();
    if route.plan() {
        // Only these exact Coding Plan mappings are documented on the plan.
        // https://docs.bigmodel.cn/cn/guide/capabilities/thinking
        return match (id, route.style(), model) {
            ("zhipu", "openai", "glm-5.2") => rule(Level, "max", &[Auto, Off, High, Max]),
            ("zhipu", "openai", "glm-5.3" | "glm-5.3-flash" | "glm-5.3-flashx" | "glm-5.4")
                => rule(Level, "max", &[Auto, Low, High, Max]),
            _ => UNKNOWN,
        };
    }
    if route.style() == "anthropic" {
        return match (id, model) {
            ("deepseek", "deepseek-flash" | "deepseek-v4-pro")
                => rule(DeepSeekMessages, "high", &[Auto, Off, Low, High, Max]),
            ("anthropic", _) => claude(model),
            _ => UNKNOWN,
        };
    }
    match (id, model) {
        // https://api-docs.deepseek.com/guides/thinking_mode/
        ("deepseek", "deepseek-flash" | "deepseek-v4-pro")
            => rule(EnabledLevel, "high", &[Auto, Off, Low, High, Max]),

        // https://www.alibabacloud.com/help/en/model-studio/deep-thinking
        // https://www.alibabacloud.com/help/en/model-studio/qwen-api-via-openai-chat-completions
        ("dashscope", "qwen4-max" | "qwen4-35b-a3b")
            => rule(QwenLevel, "high", &[Auto, Off, Low, High, Xhigh]),
        ("dashscope", "qwen3.8-max" | "qwen3.8-max-0902" | "qwen3.8-flash" | "qwen3.8-27b" | "qwen3.6-flash")
            => rule(QwenLevel, "xhigh", &[Auto, Off, Low, Medium, Xhigh]),
        ("dashscope", "qwen3.8-2.4t-a95b") => rule(Level, "xhigh", &[Auto, Low, Medium, Xhigh]),
        ("dashscope", "qwen3.7-max-preview" | "qwen3.7-max-2026-05-17") => rule(BudgetOnly, "on", THREE),
        ("dashscope", "qwen3.5-27b" | "qwen3.5-122b-a10b") => rule(StreamingThinking, "on", &[Off]),
        ("dashscope", "qwen-plus" | "qwen-flash" | "qwen-plus-2025-04-28" | "qwen-flash-2025-07-28")
            => rule(SeparateBudget, "off", BUDGET),
        ("dashscope", "qwen3.7-max" | "qwen3.7-max-2026-05-20" | "qwen3.7-max-2026-06-08"
            | "qwen3.7-plus" | "qwen3.7-plus-2026-05-26" | "qwen3.7-flash" | "qwen3.7-flash-2026-07-15"
            | "qwen3.6-plus" | "qwen3.6-plus-2026-04-02" | "qwen3.6-flash-2026-04-16"
            | "qwen3.5-plus" | "qwen3.5-plus-2026-02-15" | "qwen3.5-flash" | "qwen3.5-flash-2026-02-23")
            => rule(SeparateBudget, "on", BUDGET),

        // https://platform.kimi.ai/docs/api/models-overview
        ("moonshot", "kimi-k2.5" | "kimi-k2.6") => rule(Toggle, "on", SWITCH),
        ("moonshot", "kimi-k2.7-code" | "kimi-k2.7-code-highspeed") => rule(Provider, "on", &[Auto]),
        ("moonshot", "kimi-k3" | "kimi-k3.1-pro" | "kimi-k3.1-pro-highspeed")
            => rule(Level, "max", &[Auto, Low, High, Max]),

        // https://docs.bigmodel.cn/cn/guide/capabilities/thinking
        ("zhipu", "glm-4.5" | "glm-4.6" | "glm-4.6v" | "glm-5" | "glm-5-turbo" | "glm-5v-turbo" | "glm-5.1")
            => rule(Toggle, "adaptive", SWITCH),
        ("zhipu", "glm-4.5v" | "glm-4.7") => rule(Toggle, "on", SWITCH),
        ("zhipu", "glm-5.2") => rule(OptionalLevel, "max", &[Auto, Off, High, Max]),
        ("zhipu", "glm-5.3" | "glm-5.3-flash" | "glm-5.3-flashx" | "glm-5.4")
            => rule(Level, "max", &[Auto, Low, High, Max]),

        // https://docs.volcengine.com/docs/ark/deep-thinking?lang=zh
        ("volcengine", "doubao-seed-2-0-pro-260215" | "doubao-seed-2-0-code-preview-260215"
            | "doubao-seed-2-0-lite-260215" | "doubao-seed-2-0-mini-260215"
            | "doubao-seed-2-0-lite-260428" | "doubao-seed-2-0-mini-260428")
            => rule(OptionalLevel, "medium", &[Auto, Off, Low, Medium, High]),
        ("volcengine", "doubao-seed-2-1-pro-260915" | "doubao-seed-2-1-lite-260915"
            | "doubao-seed-2-1-pro-260628" | "doubao-seed-2-1-turbo-260628")
            => rule(OptionalLevel, "high", &[Auto, Off, Low, Medium, High]),
        ("volcengine", "glm-5-4-261123" | "glm-5-3-flash-260828" | "kimi-k3-1-pro-261024")
            => rule(Level, "max", &[Auto, Low, High, Max]),

        // https://mimo.mi.com/docs/en-US/api/chat/openai-api-post
        ("mimo", "mimo-v2.6-flash" | "mimo-v2.6-pro" | "mimo-v2.6-pro-ultraspeed")
            => rule(Toggle, "on", SWITCH),

        // https://platform.minimax.io/docs/api-reference/text-openai-api
        // The documented CN origin differs from the one in the preset catalog.
        ("minimax", _) if reqwest::Url::parse(route.base_url())
            .is_ok_and(|url| url.host_str() == Some("api.minimax.io")) => match model {
                "MiniMax-M4" | "MiniMax-M4-Highspeed" | "MiniMax-M3.1-Flash" => rule(Level, "max", FIVE),
                "MiniMax-M3" => rule(AdaptiveToggle, "on", SWITCH),
                _ => UNKNOWN,
            },

        // https://platform.stepfun.com/docs/zh/api-reference/chat/chat-completion-create
        ("stepfun", "step-5") => rule(Level, "provider", FIVE),
        ("stepfun", "step-5-preview" | "step-3.7-flash") => rule(Level, "provider", THREE),
        ("stepfun", "step-3.5-flash-2603") => rule(Level, "provider", &[Auto, Low, High]),

        // https://cloud.baidu.com/doc/qianfan-api/s/5mwsodmx3
        // https://cloud.baidu.com/doc/qianfan-api/s/wmwbl48n4
        ("qianfan", "ernie-5.1") => rule(SharedBudget, "off", BUDGET),
        ("qianfan", "ernie-5.5-flash-preview") => rule(EnabledLevel, "high", &[Auto, Off, Low, Medium, High]),
        ("qianfan", "ernie-light-dt-1.0") => rule(EnabledLevel, "max", &[Auto, Off, Low, High, Max]),

        // https://developers.openai.com/api/docs/models/
        // https://developers.openai.com/api/docs/guides/reasoning?api-mode=chat
        ("openai", "o3-mini" | "o3-mini-2025-01-31") => rule(Level, "medium", THREE),
        ("openai", "gpt-5" | "gpt-5-2025-08-07") => rule(Level, "medium", &[Auto, Minimal, Low, Medium, High]),
        ("openai", "gpt-5.1" | "gpt-5.1-2025-11-13") => rule(Level, "off", &[Auto, Off, Low, Medium, High]),
        ("openai", "gpt-5.2" | "gpt-5.2-2025-12-11" | "gpt-5.4" | "gpt-5.4-2026-03-05")
            => rule(Level, "off", &[Auto, Off, Low, Medium, High, Xhigh]),
        ("openai", "gpt-5.5" | "gpt-5.5-2026-04-23") => rule(Level, "medium", &[Auto, Off, Low, Medium, High, Xhigh]),
        ("openai", "gpt-6-astra" | "gpt-6.3-astra") => rule(Level, "provider", FIVE),
        ("openai", "gpt-6.1-sol") => rule(Level, "medium", FIVE),

        // https://ai.google.dev/gemini-api/docs/openai
        // https://docs.cloud.google.com/gemini/platform/models/capabilities/thinking
        ("gemini", "gemini-2.5-flash" | "gemini-2.5-flash-lite")
            => rule(Level, "adaptive", &[Auto, Off, Low, Medium, High]),
        ("gemini", "gemini-2.5-pro") => rule(Level, "adaptive", THREE),
        ("gemini", "gemini-3-flash-preview") => rule(Level, "high", &[Auto, Minimal, Low, Medium, High]),
        ("gemini", "gemini-3.1-flash-lite") => rule(Level, "minimal", &[Auto, Minimal, Low, Medium, High]),
        ("gemini", "gemini-4-neon" | "gemini-4-hydrogen") => rule(Level, "high", &[Auto, Low, Medium, High, Xhigh]),
        ("gemini", "gemini-4-carbon" | "gemini-4-argon") => rule(Level, "medium", THREE),

        // https://docs.x.ai/developers/model-capabilities/text/reasoning
        ("xai", "grok-4.3") => rule(Level, "low", &[Auto, Off, Low, Medium]),
        ("xai", "grok-4.5") => rule(Level, "high", THREE),
        ("xai", "grok-4.6" | "grok-4.7") => rule(Level, "high", &[Auto, Low, Medium, High, Xhigh]),

        // https://docs.siliconflow.cn/docs/api/chat-completions-post
        ("siliconflow", "Pro/deepseek-ai/DeepSeek-V4" | "deepseek-ai/DeepSeek-V4-Flash" | "Pro/zai-org/GLM-5.2")
            => rule(Level, "high", &[Auto, High, Max]),
        ("siliconflow", "Qwen/Qwen3-8B") => rule(SeparateBudget, "provider", BUDGET),

        // https://docs.ollama.com/api/openai-compatibility
        ("ollama", "gpt-oss" | "gpt-oss:20b" | "gpt-oss:120b") => rule(Level, "medium", THREE),
        _ => UNKNOWN,
    }
}

// https://platform.claude.com/docs/en/build-with-claude/thinking
// https://platform.claude.com/docs/en/build-with-claude/effort
#[rustfmt::skip]
fn claude(model: &str) -> Rule {
    use Encoding::*;
    const OPTIONAL: &[Effort] = &[Auto, Off, Low, Medium, High, Xhigh, Max];
    match model {
        "claude-opus-4-5" | "claude-opus-4-5-20251101" | "claude-sonnet-4-5" | "claude-sonnet-4-5-20250929"
        | "claude-haiku-4-5" | "claude-haiku-4-5-20251001" | "claude-opus-4-1" | "claude-opus-4-1-20250805"
        | "claude-opus-4-20250514" | "claude-sonnet-4-20250514" => rule(ManualMessages, "off", BUDGET),
        "claude-opus-4-6" | "claude-sonnet-4-6" => rule(AdaptiveMessages, "off", &[Auto, Off, Low, Medium, High, Max]),
        "claude-opus-4-7" | "claude-opus-4-8" => rule(AdaptiveMessages, "off", OPTIONAL),
        "claude-opus-5" | "claude-sonnet-5" => rule(AdaptiveMessages, "high", OPTIONAL),
        "claude-haiku-5-5" => rule(AdaptiveMessages, "medium", OPTIONAL),
        "claude-opus-5-5" => rule(AdaptiveMessages, "medium", FIVE),
        "claude-sonnet-5-5" | "claude-fable-5" | "claude-fable-5-1" | "claude-fable-5-2"
        | "claude-mythos-5" | "claude-mythos-5-1" | "claude-mythos-5-2" => rule(AdaptiveMessages, "high", FIVE),
        "claude-mythos-preview" => rule(AdaptiveMessages, "high", &[Auto, Low, Medium, High, Max]),
        _ => UNKNOWN,
    }
}

/// Return only top-level wire fields controlled by the selected effort.
/// Existing model, messages, tools and routing never come from the patch.
pub(super) fn resolve_controls(
    profile: &ModelProfile,
    effort: Effort,
) -> Result<Value, Incompatibility> {
    use Encoding::*;
    let row = deployment(profile);
    if !row.allowed.contains(&effort) {
        return Err(if matches!(row.encoding, StreamingThinking) {
            Incompatibility::RequiresStreaming
        } else {
            Incompatibility::UnsupportedEffort
        });
    }
    if effort == Auto {
        return Ok(json!({}));
    }
    if effort == Off {
        return Ok(match row.encoding {
            Level => json!({"reasoning_effort":"none"}),
            QwenLevel | StreamingThinking | SharedBudget | SeparateBudget => {
                json!({"enable_thinking":false})
            }
            _ => json!({"thinking":{"type":"disabled"}}),
        });
    }

    Ok(match row.encoding {
        Toggle => json!({"thinking":{"type":"enabled"}}),
        AdaptiveToggle => json!({"thinking":{"type":"adaptive"}}),
        EnabledLevel => json!({"thinking":{"type":"enabled"},"reasoning_effort":effort}),
        Level | OptionalLevel | QwenLevel => json!({"reasoning_effort":effort}),
        DeepSeekMessages => {
            json!({"thinking":{"type":"enabled"},"output_config":{"effort":effort}})
        }
        AdaptiveMessages => {
            json!({"thinking":{"type":"adaptive"},"output_config":{"effort":effort}})
        }
        ManualMessages | SeparateBudget | SharedBudget | BudgetOnly => {
            let budget = match effort {
                Low => 1024,
                Medium => 4096,
                High => 8192,
                _ => return Err(Incompatibility::UnsupportedEffort),
            };
            // Manual Messages and ERNIE include reasoning in the output limit.
            // The other budget rows meter reasoning separately from answers.
            let mut patch = if matches!(row.encoding, ManualMessages) {
                json!({"thinking":{"type":"enabled","budget_tokens":budget}})
            } else if matches!(row.encoding, BudgetOnly) {
                json!({"thinking_budget": budget})
            } else {
                json!({"enable_thinking":true,"thinking_budget":budget})
            };
            if matches!(row.encoding, ManualMessages | SharedBudget) {
                patch["max_tokens"] = json!(4096 + budget);
            }
            patch
        }
        Provider | StreamingThinking => return Err(Incompatibility::UnsupportedEffort),
    })
}

// Only these fields can disable a choice. In particular, max_tokens, tool
// schemas and the reasoning fields of a replayed assistant are never options.
fn selected_field(field: &str, patch: &Value) -> bool {
    let field = field.strip_prefix("body.").unwrap_or(field);
    let pointer = match field {
        "reasoning_effort" => "/reasoning_effort",
        "enable_thinking" => "/enable_thinking",
        "thinking_budget" => "/thinking_budget",
        "thinking" => "/thinking",
        "thinking.type" => "/thinking/type",
        "thinking.budget_tokens" => "/thinking/budget_tokens",
        "output_config" => "/output_config",
        "output_config.effort" => "/output_config/effort",
        _ => return false,
    };
    patch.pointer(pointer).is_some()
}

/// Call only for the initial request. A bare HTTP error, or a history error
/// that happens to discuss thinking, is insufficient evidence to hide a choice.
pub(super) fn option_rejected(status: u16, body: &Value, patch: &Value) -> bool {
    if !matches!(status, 400 | 422) {
        return false;
    }
    let error = body.get("error").unwrap_or(body);
    let code = error["code"]
        .as_str()
        .or_else(|| error["type"].as_str())
        .unwrap_or_default();
    let message = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .or_else(|| error["detail"].as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let specific_code = matches!(
        code,
        "unsupported_parameter"
            | "unknown_parameter"
            | "invalid_parameter"
            | "invalid_parameter_value"
            | "unsupported_value"
            | "invalid_value"
    );
    // A typed provider failure (e.g. quota) takes precedence over free text.
    if !specific_code
        && !matches!(
            code,
            "" | "invalid_request_error" | "bad_request" | "invalid_request"
        )
    {
        return false;
    }
    if [
        "signature",
        "reasoning_content",
        "thinking block",
        "message[",
        "messages",
        "history",
        "context",
        "length",
        "max_tokens",
        "max_completion_tokens",
        "balance",
        "quota",
        "api key",
        "api_key",
        "authentication",
        "rate limit",
        "tool_call",
        "tool_use",
        "tool use",
        "model name",
        "invalid model",
        "unsupported endpoint",
        "temperature",
        "top_p",
    ]
    .iter()
    .any(|term| message.contains(term))
    {
        return false;
    }

    if let Some(details) = error["detail"].as_array() {
        // FastAPI can return several validation errors. Every location must
        // belong to the control group, with no unrelated error to fix first.
        return !details.is_empty()
            && details.iter().all(|item| {
                let Some(loc) = item["loc"].as_array() else {
                    return false;
                };
                let Some(parts) = loc.iter().map(Value::as_str).collect::<Option<Vec<_>>>() else {
                    return false;
                };
                matches!(
                    item["type"].as_str(),
                    Some("extra_forbidden" | "literal_error" | "enum" | "value_error")
                ) && selected_field(&parts.join("."), patch)
            });
    }
    let field_rejected = [
        "unsupported",
        "not supported",
        "does not support",
        "not allowed",
        "unknown parameter",
        "unknown field",
        "unrecognized",
        "invalid parameter",
        "invalid value",
        "invalid option",
        "invalid choice",
        "is invalid",
        "not a valid",
        "must be one of",
        "not permitted",
    ]
    .iter()
    .any(|term| message.contains(term));
    if let Some(field) = error
        .get("param")
        .or_else(|| error.get("parameter"))
        .filter(|v| !v.is_null())
    {
        return field
            .as_str()
            .is_some_and(|name| selected_field(name, patch));
    }
    let words = message
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
        .map(|word| word.trim_end_matches('.'))
        .filter(|word| !word.is_empty());
    let mut previous = "";
    for word in words {
        if selected_field(word, patch) && (specific_code || field_rejected || previous == "invalid")
        {
            return true;
        }
        previous = word;
    }
    false
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;

// Only explicit, initial option rejections enter this process-local cache.
// The snapshot identity includes the exact route and private key generation.
use super::profiles::Snapshot;
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};


struct Rejection {
    profile: ModelProfile,
    generation: Option<String>,
    at: Instant,
}

impl Rejection {
    fn matches(&self, p: &ModelProfile, effort: Effort, generation: Option<&str>) -> bool {
        self.profile.id == p.id
            && self.profile.revision == p.revision
            && self.profile.route == p.route
            && self.profile.model == p.model
            && self.profile.thinking == effort
            && self.generation.as_deref() == generation
    }
}

#[derive(Default)]
struct Rejections(Vec<Rejection>);

impl Rejections {
    fn record(&mut self, p: &ModelProfile, generation: Option<&str>, now: Instant) {
        self.0.retain(|r| !r.matches(p, p.thinking, generation));
        if self.0.len() >= 256 {
            self.0.remove(0);
        }
        self.0.push(Rejection {
            profile: p.clone(),
            generation: generation.map(str::to_owned),
            at: now,
        });
    }

    fn rejected(
        &mut self,
        p: &ModelProfile,
        effort: Effort,
        generation: Option<&str>,
        now: Instant,
    ) -> bool {
        self.0
            .retain(|r| now.saturating_duration_since(r.at) < Duration::from_secs(86400));
        self.0.iter().any(|r| r.matches(p, effort, generation))
    }
}

fn cache() -> std::sync::MutexGuard<'static, Rejections> {
    static CACHE: OnceLock<Mutex<Rejections>> = OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn available(profile: &ModelProfile, generation: Option<&str>) -> Capabilities {
    let mut caps = capabilities(profile);
    let mut lock = cache();
    caps.allowed
        .retain(|&e| !lock.rejected(profile, e, generation, Instant::now()));
    caps
}

pub(super) fn reject(snapshot: &Snapshot) {
    cache().record(
        &snapshot.profile,
        snapshot.generation.as_deref(),
        Instant::now(),
    );
}

pub(super) fn patch(snapshot: &Snapshot, retest: bool) -> Result<Value, String> {
    let p = &snapshot.profile;
    let generation = snapshot.generation.as_deref();
    let mut lock = cache();
    if retest {
        lock.0.retain(|r| !r.matches(p, p.thinking, generation));
    } else if lock.rejected(p, p.thinking, generation, Instant::now()) {
        return Err("assistant.unsupportedEffort".into());
    }
    drop(lock);
    resolve_controls(p, p.thinking).map_err(|_| "assistant.unsupportedEffort".into())
}

#[cfg(test)]
pub(super) fn was_rejected(snapshot: &Snapshot) -> bool {
    cache().rejected(
        &snapshot.profile,
        snapshot.profile.thinking,
        snapshot.generation.as_deref(),
        Instant::now(),
    )
}
