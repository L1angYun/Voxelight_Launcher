//! Per-child send admission. No request borrows from another child or the
//! parent's answer budget. Count replayed tokens again on every send.

use crate::{assistant::controls, models::assistant::ModelProfile};
use serde_json::Value;
use std::time::{Duration, Instant};


const REQUESTS: u64 = 3;
const INPUT: u64 = 12_288;
const GENERATED: u64 = 6_144;

pub(super) fn enabled(profile: &ModelProfile) -> bool {
    output_field(profile).is_some()
}

// Only direct deployments whose output field includes hidden reasoning.
// Reuse the exact model, endpoint, tool and effort checks in controls.
// Unknown models only advertise Auto, even on a recognized endpoint.
fn output_field(profile: &ModelProfile) -> Option<&'static str> {
    let route = &profile.route;
    route.validate().ok()?;
    let patch = controls::resolve_controls(profile, profile.thinking).ok()?;
    #[cfg(test)]
    if reqwest::Url::parse(route.base_url()).is_ok_and(|url| crate::models::assistant::is_loopback_url(&url)) {
        return Some("max_tokens");
    }
    if route.plan()
        || !controls::supports_tools(profile)
        || controls::capabilities(profile).allowed.len() <= 1
    {
        return None;
    }

    // Manual thinking must leave answer space even on the smallest send.
    let manual = patch
        .pointer("/thinking/budget_tokens")
        .or_else(|| patch.get("thinking_budget"));
    if manual.is_some_and(|value| value.as_u64().is_none_or(|n| n >= GENERATED / REQUESTS)) {
        return None;
    }
    match (route.preset_id()?, route.style(), profile.model.as_str()) {
        ("openai", "openai", _) => Some("max_completion_tokens"),
        ("deepseek", "openai" | "anthropic", "deepseek-flash" | "deepseek-v4-pro")
        | ("anthropic", "anthropic", _)
        | ("qianfan", "openai", "ernie-5.1") => Some("max_tokens"),
        _ => None,
    }
}

struct Reservation {
    input: u64,
    generated: u64,
}

pub(super) struct Budget {
    pub(super) deadline: Instant,
    field: &'static str,
    requests_left: u64,
    input_left: u64,
    generated_left: u64,
    pending: Option<Reservation>,
}

impl Budget {
    pub(super) fn new(
        profile: &ModelProfile,
        parent_deadline: Instant,
        now: Instant,
    ) -> Option<Self> {
        Some(Self {
            deadline: parent_deadline.min(now + Duration::from_secs(60)),
            field: output_field(profile)?,
            requests_left: REQUESTS,
            input_left: INPUT,
            generated_left: GENERATED,
            pending: None,
        })
    }

    /// Reserve the complete payload, including tools, control fields and
    /// replay. Split remaining generation evenly over possible requests.
    pub(super) fn reserve(&mut self, payload: &mut Value, now: Instant) -> bool {
        if self.pending.is_some() || now >= self.deadline || self.requests_left == 0 {
            return false;
        }
        let generated = self.generated_left / self.requests_left;
        payload[self.field] = generated.into();
        let Ok(bytes) = serde_json::to_vec(payload) else {
            return false;
        };
        // Conservative estimate only. Include framing and escape expansion
        // without assuming a tokenizer for a particular deployment.
        let bytes = bytes.len() as u64;
        let input = bytes + bytes.div_ceil(8) + 64;
        if input > self.input_left {
            return false;
        }
        self.requests_left -= 1;
        self.input_left -= input;
        self.generated_left -= generated;
        self.pending = Some(Reservation { input, generated });
        true
    }

    /// Missing counts keep their full reservation. Reject contradictory
    /// reports and exhausted limits before any further dispatch.
    pub(super) fn settle(&mut self, response: &Value) -> bool {
        let Some(reserved) = self.pending.take() else {
            return false;
        };
        let (input, reported) = reported(&response["usage"]);
        let input = input.unwrap_or(reserved.input);
        // A zero total cannot justify a refund or include positive reasoning.
        let generated = reported.filter(|&n| n > 0).unwrap_or(reserved.generated);
        let overrun = super::replay::REASONING_TOKEN_PATHS
            .iter()
            .filter_map(|path| response.pointer(path)?.as_u64())
            .any(|n| n > reported.unwrap_or(reserved.generated));
        let available = self.input_left + reserved.input;
        if input > available || generated > reserved.generated || overrun {
            self.requests_left = 0;
            return false;
        }
        self.input_left = available - input;
        self.generated_left += reserved.generated - generated;
        true
    }
}

/// Input and output tokens as the service counts them.
fn reported(usage: &Value) -> (Option<u64>, Option<u64>) {
    let input = usage["prompt_tokens"].as_u64().or_else(|| {
        // Messages reports cache hits and fills outside input_tokens.
        let mut count = usage["input_tokens"].as_u64()?;
        for key in ["cache_read_input_tokens", "cache_creation_input_tokens"] {
            if let Some(value) = usage.get(key) {
                count = count.saturating_add(value.as_u64()?);
            }
        }
        Some(count)
    }).filter(|&n| n > 0);
    (input, usage["completion_tokens"].as_u64().or_else(|| usage["output_tokens"].as_u64()))
}

/// What one turn of the conversation used, for the launcher's log.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Usage { requests: u64, input: u64, cached: u64, output: u64 }

impl Usage {
    pub(super) fn add(&mut self, usage: &Value) {
        let (input, output) = reported(usage);
        let cached = ["/prompt_cache_hit_tokens", "/prompt_tokens_details/cached_tokens", "/cache_read_input_tokens"]
            .iter().find_map(|path| usage.pointer(path)?.as_u64());
        self.requests += 1;
        self.input = self.input.saturating_add(input.unwrap_or(0));
        self.output = self.output.saturating_add(output.unwrap_or(0));
        self.cached = self.cached.saturating_add(cached.unwrap_or(0));
    }

    pub(super) fn summary(&self) -> Option<String> {
        if self.requests == 0 { return None; }
        Some(if self.input == 0 && self.output == 0 {
            format!("Lumen 请求 {} 次，服务没有返回用量", self.requests)
        } else {
            format!("Lumen 请求 {} 次，输入 {} token（缓存命中 {}），输出 {} token", self.requests, self.input, self.cached, self.output)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_adds_up_what_each_service_reports() {
        let mut usage = Usage::default();
        assert_eq!(usage.summary(), None);
        usage.add(&Value::Null);
        assert_eq!(usage.summary().unwrap(), "Lumen 请求 1 次，服务没有返回用量");
        usage.add(&serde_json::json!({"prompt_tokens": 900, "prompt_cache_hit_tokens": 640, "completion_tokens": 50}));
        usage.add(&serde_json::json!({"input_tokens": 100, "cache_read_input_tokens": 300, "output_tokens": 7}));
        assert_eq!(usage.summary().unwrap(), "Lumen 请求 3 次，输入 1300 token（缓存命中 940），输出 57 token");
    }
    use crate::models::assistant::{Effort::*, Route};
    use serde_json::json;

    fn fixture(style: &str, base: &str, model: &str) -> ModelProfile {
        ModelProfile {
            id: "fixture".into(),
            revision: 1,
            name: "Fixture".into(),
            route: Route::from_endpoint(style, base).unwrap(),
            model: model.into(),
            thinking: Auto,
        }
    }

    fn child(now: Instant) -> Budget {
        Budget::new(
            &fixture("openai", "https://api.deepseek.com", "deepseek-flash"),
            now + Duration::from_secs(300),
            now,
        )
        .unwrap()
    }

    #[test]
    fn direct_routes_preserve_effort_and_bound_reasoning_with_the_answer() {
        for (style, base) in [
            ("openai", "https://api.deepseek.com"),
            ("openai", "https://api.deepseek.com/v1"),
            ("anthropic", "https://api.deepseek.com/anthropic"),
        ] {
            for model in ["deepseek-flash", "deepseek-v4-pro"] {
                let mut profile = fixture(style, base, model);
                for effort in [Auto, Off, Low, High, Max] {
                    profile.thinking = effort;
                    assert!(enabled(&profile));
                    let mut body = controls::resolve_controls(&profile, effort).unwrap();
                    let patch = body.clone();
                    let now = Instant::now();
                    let mut budget =
                        Budget::new(&profile, now + Duration::from_secs(60), now).unwrap();
                    assert!(budget.reserve(&mut body, now));
                    assert_eq!(
                        body.as_object_mut().unwrap().remove("max_tokens"),
                        Some(json!(2048))
                    );
                    assert_eq!(body, patch);
                }
                profile.thinking = Medium;
                assert!(!enabled(&profile));
            }
        }
    }

    #[test]
    fn unverified_caps_and_separately_metered_thinking_are_ineligible() {
        let mut profile = fixture("openai", "https://api.deepseek.com", "deepseek-flash");
        assert!(enabled(&profile));
        if let Route::Preset { base_url, .. } = &mut profile.route {
            *base_url = "https://example.org".into();
        }
        assert!(!enabled(&profile));
        for (base, model) in [
            ("https://api.deepseek.com", "deepseek-flash-future"),
            ("https://example.org", "deepseek-flash"),
            (
                "https://api.siliconflow.cn/v1",
                "Pro/deepseek-ai/DeepSeek-V4",
            ),
            (
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen-plus",
            ),
            ("https://coding.dashscope.aliyuncs.com/v1", "qwen-plus"),
        ] {
            assert!(!enabled(&fixture("openai", base, model)));
        }
    }

    #[test]
    fn direct_openai_requires_chat_tools_and_a_shared_completion_limit() {
        let now = Instant::now();
        let mut profile = fixture("openai", "https://api.openai.com/v1", "gpt-5.4");
        profile.thinking = Xhigh;
        let mut budget = Budget::new(&profile, now + Duration::from_secs(60), now).unwrap();
        let mut body = controls::resolve_controls(&profile, profile.thinking).unwrap();
        assert!(budget.reserve(&mut body, now));
        assert_eq!(
            body,
            json!({"reasoning_effort":"xhigh","max_completion_tokens":2048})
        );
        profile.thinking = Auto;
        for model in ["gpt-6-astra", "unverified-model"] {
            profile.model = model.into();
            assert!(!enabled(&profile));
        }
    }

    #[test]
    fn refuse_manual_budgets_that_would_require_silently_reducing_effort() {
        let now = Instant::now();
        for mut profile in [
            fixture(
                "anthropic",
                "https://api.anthropic.com",
                "claude-sonnet-4-5",
            ),
            fixture("openai", "https://qianfan.baidubce.com/v2", "ernie-5.1"),
        ] {
            profile.thinking = Low;
            let mut body = controls::resolve_controls(&profile, Low).unwrap();
            let mut expected = body.clone();
            expected["max_tokens"] = json!(2048);
            let mut budget = Budget::new(&profile, now + Duration::from_secs(60), now).unwrap();
            assert!(budget.reserve(&mut body, now));
            assert_eq!(body, expected);
            for effort in [Medium, High] {
                profile.thinking = effort;
                assert!(Budget::new(&profile, now + Duration::from_secs(60), now).is_none());
            }
        }
        let mut profile = fixture(
            "anthropic",
            "https://api.anthropic.com",
            "claude-sonnet-4-6",
        );
        profile.thinking = Max;
        assert!(enabled(&profile));
    }

    #[test]
    fn requests_are_serial_and_the_third_consumes_the_remaining_output() {
        let now = Instant::now();
        let mut budget = child(now);
        let mut body = json!({});
        assert!(budget.reserve(&mut body, now));
        assert!(!budget.reserve(&mut body, now));
        assert_eq!(body["max_tokens"], 2048);
        // The 192 thinking tokens are already part of completion_tokens.
        assert!(budget.settle(&json!({"usage":{
            "prompt_tokens":201,"completion_tokens":256,
            "completion_tokens_details":{"reasoning_tokens":192}
        }})));
        assert!(!budget.settle(&json!({})));
        assert!(budget.reserve(&mut body, now));
        assert_eq!(body["max_tokens"], 2944);
        assert!(budget.settle(&json!({"usage":{"input_tokens":500,"output_tokens":512}})));
        assert!(budget.reserve(&mut body, now));
        assert_eq!(body["max_tokens"], 6144 - 256 - 512);
        assert!(budget.settle(&json!({})));
        assert!(!budget.reserve(&mut body, now));
    }

    #[test]
    fn repeated_serialized_inputs_and_unknown_usage_keep_their_full_charge() {
        let now = Instant::now();
        let mut budget = child(now);
        let mut body = json!({"messages":[{"content":"\n\"".repeat(1100)}]});
        assert!(budget.reserve(&mut body, now));
        assert!(budget.settle(&json!({})));
        assert!(budget.reserve(&mut body, now));
        assert_eq!(body["max_tokens"], 2048);
        assert!(budget.settle(&json!({"usage":{"prompt_tokens":"?","completion_tokens":null}})));
        assert!(!budget.reserve(&mut body, now));
        assert!(budget.reserve(&mut json!({}), now));
        let mut large = json!({"tools":[{"description":"界".repeat(3800)}]});
        assert!(!child(now).reserve(&mut large, now));
    }

    #[test]
    fn input_refunds_include_cache_and_overruns_close_admission() {
        let now = Instant::now();
        let mut budget = child(now);
        let mut body = json!({"messages":["a".repeat(6000)]});
        assert!(budget.reserve(&mut body, now));
        assert!(budget.settle(&json!({"usage":{"input_tokens":64}})));
        assert!(budget.reserve(&mut body, now));
        assert!(budget.settle(&json!({"usage":{
            "input_tokens":4300,"cache_read_input_tokens":7800,"cache_creation_input_tokens":124
        }})));
        assert!(!budget.reserve(&mut json!({}), now));

        for usage in [
            json!({"prompt_tokens":12289}),
            json!({"completion_tokens":2049}),
            json!({"completion_tokens":40,"completion_tokens_details":{"reasoning_tokens":3000}}),
            json!({"input_tokens":u64::MAX,"cache_read_input_tokens":10}),
        ] {
            let mut budget = child(now);
            assert!(budget.reserve(&mut json!({}), now));
            assert!(!budget.settle(&json!({"usage":usage})));
            assert!(!budget.reserve(&mut json!({}), now));
        }
    }

    #[test]
    fn r9_contradictory_reasoning_counts_close_child_admission() {
        let now = Instant::now();
        for usage in [
            json!({"output_tokens":100,"output_tokens_details":{"reasoning_tokens":1500}}),
            json!({"completion_tokens":100,"completion_tokens_details":{"reasoning_tokens":101}}),
            json!({"completion_tokens":100,"reasoning_tokens":101}),
            json!({"output_tokens":100,"thinking_tokens":101}),
            json!({"completion_tokens":100,"completion_tokens_details":{"reasoning_tokens":80},
                "output_tokens_details":{"reasoning_tokens":101}}),
            json!({"output_tokens":0,"thinking_tokens":1}),
        ] {
            let mut budget = child(now);
            assert!(budget.reserve(&mut json!({}), now));
            assert!(!budget.settle(&json!({"usage":usage})), "{usage}");
            assert!(!budget.reserve(&mut json!({}), now));
        }

        // Reasoning may consume the entire output. Do not charge it twice.
        let mut budget = child(now);
        let mut body = json!({});
        assert!(budget.reserve(&mut body, now));
        assert!(budget.settle(&json!({"usage":{"output_tokens":100,"thinking_tokens":100}})));
        assert!(budget.reserve(&mut body, now));
        assert_eq!(body["max_tokens"], 3022);
    }

    #[test]
    fn fake_clock_cannot_extend_parent_or_child_deadlines() {
        let now = Instant::now();
        for remaining in [0, 9, 60, 300] {
            let mut budget = Budget::new(
                &fixture("openai", "https://api.deepseek.com", "deepseek-flash"),
                now + Duration::from_secs(remaining),
                now,
            )
            .unwrap();
            let end = now + Duration::from_secs(remaining.min(60));
            assert_eq!(budget.deadline, end);
            if remaining > 0 {
                assert!(budget.reserve(&mut json!({}), end - Duration::from_millis(1)));
                assert!(budget.settle(&json!({})));
            }
            assert!(!budget.reserve(&mut json!({}), end));
        }
    }
}
