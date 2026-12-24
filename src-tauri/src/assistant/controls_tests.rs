use crate::{assistant::{controls::*, llm}, models::assistant::Route};

const CHAT: &str = "openai";
const MESSAGES: &str = "anthropic";
const DEEPSEEK: &str = "https://api.deepseek.com";
const QWEN: &str = "https://dashscope.aliyuncs.com/compatible-mode/v1";
const ARK: &str = "https://ark.cn-beijing.volces.com/api/v3";
const OPENAI: &str = "https://api.openai.com/v1";
const CLAUDE: &str = "https://api.anthropic.com";

fn fixture(style: &str, base: &str, model: &str) -> ModelProfile {
    ModelProfile {
        id: "2c000000-7bb5-42d1-8578-a2870041dc34".into(),
        revision: 1,
        name: "Fixture".into(),
        route: Route::from_endpoint(style, base).unwrap(),
        model: model.into(),
        thinking: Auto,
    }
}

// Compare the entire patch, including the absence of sampling and other switches.
// An unsupported value must fail here, before the HTTP client is involved.
fn check(
    style: &str,
    base: &str,
    models: &str,
    default: &str,
    options: &[Effort],
    expected: fn(Effort) -> Value,
) {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for model in models.split_whitespace() {
        let profile = fixture(style, base, model);
        let caps = capabilities(&profile);
        let suffix = if style == CHAT {
            "/chat/completions"
        } else {
            "/v1/messages"
        };
        assert_eq!(
            llm::resolve_endpoint_url(style, profile.route.base_url())
                .unwrap()
                .as_str(),
            format!("{base}{suffix}")
        );
        assert_eq!(caps.default_label, default, "{model}");
        assert_eq!(caps.allowed, options, "{model}");
        for effort in [Auto, Off, On, Minimal, Low, Medium, High, Xhigh, Max] {
            let patch = resolve_controls(&profile, effort);
            if options.contains(&effort) {
                let golden = if effort == Auto {
                    json!({})
                } else {
                    expected(effort)
                };
                let patch = patch.unwrap();
                assert_eq!(patch, golden, "{model} {effort:?}");
                let url = llm::resolve_endpoint_url(style, base).unwrap();
                let req = llm::chat_request(&client, &profile, &url, &[], &[], None, &patch, false);
                let remote = !crate::models::assistant::is_loopback_url(&url);
                let built = llm::authenticate(req, style, remote.then_some("synthetic"))
                    .unwrap()
                    .build()
                    .unwrap();
                assert_eq!(built.url(), &url);
                let headers = built.headers();
                assert_eq!(
                    headers.contains_key("authorization"),
                    remote && style == CHAT
                );
                assert_eq!(
                    headers.contains_key("x-api-key"),
                    remote && style == MESSAGES
                );
                assert_eq!(headers.contains_key("anthropic-version"), style == MESSAGES);
                let mut body: Value =
                    serde_json::from_slice(built.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body["model"], model);
                if style == MESSAGES {
                    assert_eq!(
                        body["max_tokens"].as_u64(),
                        Some(golden["max_tokens"].as_u64().unwrap_or(4096))
                    );
                }
                for field in ["messages", "model", "system"] {
                    body.as_object_mut().unwrap().remove(field);
                }
                if golden.get("max_tokens").is_none() {
                    body.as_object_mut().unwrap().remove("max_tokens");
                }
                assert_eq!(body, golden, "{model} {effort:?}");
            } else {
                assert!(patch.is_err(), "{model} {effort:?}");
            }
        }
    }
}

fn level(e: Effort) -> Value {
    json!({"reasoning_effort": if e == Off { "none" } else { e.as_str() }})
}

fn toggle(e: Effort) -> Value {
    json!({"thinking":{"type":if e == Off {"disabled"} else {"enabled"}}})
}

fn enabled_level(e: Effort) -> Value {
    if e == Off {
        toggle(Off)
    } else {
        json!({"thinking":{"type":"enabled"}, "reasoning_effort": e.as_str()})
    }
}

fn switch_or_budget(e: Effort) -> Value {
    match e {
        Off => json!({"enable_thinking":false}),
        Low => json!({"enable_thinking":true, "thinking_budget":1024}),
        Medium => json!({"enable_thinking":true, "thinking_budget":4096}),
        High => json!({"enable_thinking":true, "thinking_budget":8192}),
        _ => unreachable!(),
    }
}

fn qwen_level(e: Effort) -> Value {
    if e == Off {
        json!({"enable_thinking":false})
    } else {
        level(e)
    }
}

fn optional_level(e: Effort) -> Value {
    if e == Off {
        toggle(Off)
    } else {
        level(e)
    }
}

#[test]
fn deepseek_direct_styles_use_different_effort_fields_and_no_duplicate_levels() {
    let models = "deepseek-flash deepseek-v4-pro";
    let options = &[Auto, Off, Low, High, Max];
    for base in [DEEPSEEK, "https://api.deepseek.com/v1"] {
        check(CHAT, base, models, "high", options, enabled_level);
    }
    check(
        MESSAGES,
        "https://api.deepseek.com/anthropic",
        models,
        "high",
        options,
        |e| {
            if e == Off {
                toggle(Off)
            } else {
                json!({"thinking":{"type":"enabled"}, "output_config":{"effort":e.as_str()}})
            }
        },
    );
    let p = fixture(CHAT, "https://API.DEEPSEEK.COM:443/v1/", "deepseek-flash");
    assert_eq!(
        resolve_controls(&p, Low).unwrap(),
        json!({"thinking":{"type":"enabled"},"reasoning_effort":"low"})
    );
}

#[test]
fn dashscope_hybrids_and_non_streaming_restrictions() {
    check(
        CHAT,
        QWEN,
        "qwen4-max qwen4-35b-a3b",
        "high",
        &[Auto, Off, Low, High, Xhigh],
        qwen_level,
    );
    check(
        CHAT,
        QWEN,
        "qwen3.8-max qwen3.8-flash qwen3.8-max-0902 qwen3.8-27b qwen3.6-flash",
        "xhigh",
        &[Auto, Off, Low, Medium, Xhigh],
        qwen_level,
    );
    check(
        CHAT,
        QWEN,
        "qwen3.8-2.4t-a95b",
        "xhigh",
        &[Auto, Low, Medium, Xhigh],
        level,
    );
    check(
        CHAT,
        QWEN,
        "qwen3.7-max-preview qwen3.7-max-2026-05-17",
        "on",
        &[Auto, Low, Medium, High],
        |e| json!({"thinking_budget":match e {Low=>1024,Medium=>4096,High=>8192,_=>unreachable!()}}),
    );
    check(
        CHAT,
        QWEN,
        "qwen3.5-27b qwen3.5-122b-a10b",
        "on",
        &[Off],
        qwen_level,
    );
    let streaming = fixture(CHAT, QWEN, "qwen3.5-27b");
    assert_eq!(
        resolve_controls(&streaming, Auto),
        Err(Incompatibility::RequiresStreaming)
    );
    check(
        CHAT,
        QWEN,
        "qwen-plus qwen-flash",
        "off",
        &[Auto, Off, Low, Medium, High],
        switch_or_budget,
    );
    check(
        CHAT,
        QWEN,
        "qwen3.7-max qwen3.7-plus qwen3.7-flash qwen3.6-plus qwen3.5-plus qwen3.5-flash",
        "on",
        &[Auto, Off, Low, Medium, High],
        switch_or_budget,
    );
}

#[test]
fn kimi_glm_and_mimo_switches_do_not_apply_to_other_hosts_or_plans() {
    for base in ["https://api.moonshot.cn/v1", "https://api.moonshot.ai/v1"] {
        check(
            CHAT,
            base,
            "kimi-k2.5 kimi-k2.6",
            "on",
            &[Auto, Off, On],
            toggle,
        );
        check(
            CHAT,
            base,
            "kimi-k2.7-code kimi-k2.7-code-highspeed",
            "on",
            &[Auto],
            level,
        );
        check(
            CHAT,
            base,
            "kimi-k3 kimi-k3.1-pro kimi-k3.1-pro-highspeed",
            "max",
            &[Auto, Low, High, Max],
            level,
        );
    }
    let standard = "https://open.bigmodel.cn/api/paas/v4";
    let plan = "https://open.bigmodel.cn/api/coding/paas/v4";
    check(
        CHAT,
        standard,
        "glm-4.5 glm-4.6 glm-5 glm-5.1",
        "adaptive",
        &[Auto, Off, On],
        toggle,
    );
    check(CHAT, standard, "glm-4.7", "on", &[Auto, Off, On], toggle);
    check(
        CHAT,
        standard,
        "glm-5.2",
        "max",
        &[Auto, Off, High, Max],
        optional_level,
    );
    check(CHAT, plan, "glm-5.2", "max", &[Auto, Off, High, Max], level);
    for base in [standard, plan] {
        check(
            CHAT,
            base,
            "glm-5.3 glm-5.3-flash glm-5.3-flashx glm-5.4",
            "max",
            &[Auto, Low, High, Max],
            level,
        );
    }
    check(
        CHAT,
        "https://api.xiaomimimo.com/v1",
        "mimo-v2.6-flash mimo-v2.6-pro mimo-v2.6-pro-ultraspeed",
        "on",
        &[Auto, Off, On],
        toggle,
    );
}

#[test]
fn ark_requires_exact_deployment_ids() {
    check(
        CHAT,
        ARK,
        "doubao-seed-2-0-pro-260215 doubao-seed-2-0-lite-260428 doubao-seed-2-0-mini-260428",
        "medium",
        &[Auto, Off, Low, Medium, High],
        optional_level,
    );
    check(CHAT, ARK, "doubao-seed-2-1-lite-260915 doubao-seed-2-1-pro-260915 doubao-seed-2-1-pro-260628 doubao-seed-2-1-turbo-260628",
          "high", &[Auto, Off, Low, Medium, High], optional_level);
    check(
        CHAT,
        ARK,
        "glm-5-4-261123 glm-5-3-flash-260828 kimi-k3-1-pro-261024",
        "max",
        &[Auto, Low, High, Max],
        level,
    );
}

#[test]
fn minimax_stepfun_and_ernie_are_distinct_chat_dialects() {
    let minimax = "https://api.minimax.io/v1";
    check(CHAT, minimax, "MiniMax-M3", "on", &[Auto, Off, On], |e| {
        if e == On {
            json!({"thinking":{"type":"adaptive"}})
        } else {
            toggle(Off)
        }
    });
    check(
        CHAT,
        minimax,
        "MiniMax-M4 MiniMax-M4-Highspeed MiniMax-M3.1-Flash",
        "max",
        &[Auto, Low, Medium, High, Xhigh, Max],
        level,
    );
    let step = "https://api.stepfun.com/v1";
    check(
        CHAT,
        step,
        "step-5",
        "provider",
        &[Auto, Low, Medium, High, Xhigh, Max],
        level,
    );
    check(
        CHAT,
        step,
        "step-5-preview step-3.7-flash",
        "provider",
        &[Auto, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        step,
        "step-3.5-flash-2603",
        "provider",
        &[Auto, Low, High],
        level,
    );
    let ernie = "https://qianfan.baidubce.com/v2";
    check(
        CHAT,
        ernie,
        "ernie-5.5-flash-preview",
        "high",
        &[Auto, Off, Low, Medium, High],
        enabled_level,
    );
    check(
        CHAT,
        ernie,
        "ernie-light-dt-1.0",
        "max",
        &[Auto, Off, Low, High, Max],
        enabled_level,
    );
    check(
        CHAT,
        ernie,
        "ernie-5.1",
        "off",
        &[Auto, Off, Low, Medium, High],
        |e| {
            let mut expected = switch_or_budget(e);
            if e != Off {
                expected["max_tokens"] = json!(match e {
                    Low => 5120,
                    Medium => 8192,
                    High => 12288,
                    _ => unreachable!(),
                });
            }
            expected
        },
    );
}

#[test]
fn openai_chat_allows_only_the_exact_models_efforts_and_tools() {
    check(
        CHAT,
        OPENAI,
        "o3-mini o3-mini-2025-01-31",
        "medium",
        &[Auto, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-5 gpt-5-2025-08-07",
        "medium",
        &[Auto, Minimal, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-5.1",
        "off",
        &[Auto, Off, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-5.2 gpt-5.4",
        "off",
        &[Auto, Off, Low, Medium, High, Xhigh],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-5.5",
        "medium",
        &[Auto, Off, Low, Medium, High, Xhigh],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-6-astra gpt-6.3-astra",
        "provider",
        &[Auto, Low, Medium, High, Xhigh, Max],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-6.1-sol",
        "medium",
        &[Auto, Low, Medium, High, Xhigh, Max],
        level,
    );
    check(
        CHAT,
        OPENAI,
        "gpt-6.2-astra gpt-6.2-sol",
        "provider",
        &[Auto],
        level,
    );
    assert!(supports_tools(&fixture(CHAT, OPENAI, "gpt-5.5")));
    for model in [
        "gpt-6-astra",
        "gpt-6.1-sol",
        "gpt-6.2-astra",
        "gpt-6.2-sol",
        "gpt-6.3-astra",
    ] {
        let profile = fixture(CHAT, OPENAI, model);
        assert!(!supports_tools(&profile));
        assert_eq!(
            resolve_controls(&profile, Off),
            Err(Incompatibility::UnsupportedEffort)
        );
    }
}

fn adaptive(e: Effort) -> Value {
    if e == Off {
        toggle(Off)
    } else {
        json!({"thinking":{"type":"adaptive"}, "output_config":{"effort":e.as_str()}})
    }
}

#[test]
fn messages_reserve_an_answer_after_manual_budgets_and_omit_effort_on_off() {
    check(
        MESSAGES,
        CLAUDE,
        "claude-opus-4-5-20251101 claude-haiku-4-5-20251001 claude-sonnet-4-5",
        "off",
        &[Auto, Off, Low, Medium, High],
        |e| match e {
            Off => toggle(Off),
            Low => json!({"thinking":{"type":"enabled","budget_tokens":1024},"max_tokens":5120}),
            Medium => json!({"thinking":{"type":"enabled","budget_tokens":4096},"max_tokens":8192}),
            High => json!({"thinking":{"type":"enabled","budget_tokens":8192},"max_tokens":12288}),
            _ => unreachable!(),
        },
    );
    check(
        MESSAGES,
        CLAUDE,
        "claude-opus-4-6 claude-sonnet-4-6",
        "off",
        &[Auto, Off, Low, Medium, High, Max],
        adaptive,
    );
    let optional = &[Auto, Off, Low, Medium, High, Xhigh, Max];
    check(
        MESSAGES,
        CLAUDE,
        "claude-opus-4-7 claude-opus-4-8",
        "off",
        optional,
        adaptive,
    );
    check(
        MESSAGES,
        CLAUDE,
        "claude-opus-5 claude-sonnet-5",
        "high",
        optional,
        adaptive,
    );
    check(
        MESSAGES,
        CLAUDE,
        "claude-haiku-5-5",
        "medium",
        optional,
        adaptive,
    );
    let mandatory = &[Auto, Low, Medium, High, Xhigh, Max];
    check(
        MESSAGES,
        CLAUDE,
        "claude-opus-5-5",
        "medium",
        mandatory,
        adaptive,
    );
    check(MESSAGES, CLAUDE, "claude-sonnet-5-5 claude-fable-5 claude-fable-5-1 claude-fable-5-2 claude-mythos-5 claude-mythos-5-1 claude-mythos-5-2", "high", mandatory, adaptive);
    check(
        MESSAGES,
        CLAUDE,
        "claude-mythos-preview",
        "high",
        &[Auto, Low, Medium, High, Max],
        adaptive,
    );
}

#[test]
fn gemini_grok_siliconflow_and_ollama_compatibility() {
    let gemini = "https://generativelanguage.googleapis.com/v1beta/openai";
    check(
        CHAT,
        gemini,
        "gemini-2.5-flash gemini-2.5-flash-lite",
        "adaptive",
        &[Auto, Off, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        gemini,
        "gemini-2.5-pro",
        "adaptive",
        &[Auto, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        gemini,
        "gemini-3-flash-preview",
        "high",
        &[Auto, Minimal, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        gemini,
        "gemini-3.1-flash-lite",
        "minimal",
        &[Auto, Minimal, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        gemini,
        "gemini-4-neon gemini-4-hydrogen",
        "high",
        &[Auto, Low, Medium, High, Xhigh],
        level,
    );
    check(
        CHAT,
        gemini,
        "gemini-4-carbon gemini-4-argon",
        "medium",
        &[Auto, Low, Medium, High],
        level,
    );
    let xai = "https://api.x.ai/v1";
    check(
        CHAT,
        xai,
        "grok-4.3",
        "low",
        &[Auto, Off, Low, Medium],
        level,
    );
    check(
        CHAT,
        xai,
        "grok-4.5",
        "high",
        &[Auto, Low, Medium, High],
        level,
    );
    check(
        CHAT,
        xai,
        "grok-4.6 grok-4.7",
        "high",
        &[Auto, Low, Medium, High, Xhigh],
        level,
    );
    let hosted = "https://api.siliconflow.cn/v1";
    check(
        CHAT,
        hosted,
        "Pro/deepseek-ai/DeepSeek-V4 deepseek-ai/DeepSeek-V4-Flash Pro/zai-org/GLM-5.2",
        "high",
        &[Auto, High, Max],
        level,
    );
    check(
        CHAT,
        hosted,
        "Qwen/Qwen3-8B",
        "provider",
        &[Auto, Off, Low, Medium, High],
        switch_or_budget,
    );
    check(
        CHAT,
        "http://127.0.0.1:11434/v1",
        "gpt-oss gpt-oss:20b gpt-oss:120b",
        "medium",
        &[Auto, Low, Medium, High],
        level,
    );
}

#[test]
fn unknown_models_custom_aliases_plans_and_opaque_ids_are_auto_only() {
    let mut custom = fixture(CHAT, DEEPSEEK, "deepseek-flash");
    custom.route = Route::Custom {
        style: CHAT.into(),
        base_url: DEEPSEEK.into(),
    };
    assert_eq!(capabilities(&custom).allowed, [Auto]);
    custom.route = Route::Preset {
        preset_id: "deepseek".into(),
        plan: false,
        style: CHAT.into(),
        base_url: OPENAI.into(),
    };
    assert_eq!(capabilities(&custom).allowed, [Auto]);

    for (style, base, model) in [
        (
            CHAT,
            DEEPSEEK,
            "deepseek-reasoner deepseek-flash-latest Deepseek-Flash",
        ),
        (CHAT, "https://api.deepseek.com/V1", "deepseek-flash"),
        (CHAT, "https://api.deepseek.com:8443", "deepseek-flash"),
        (
            CHAT,
            "https://api.deepseek.com.example/v1",
            "deepseek-flash",
        ),
        (
            CHAT,
            "https://coding.dashscope.aliyuncs.com/v1",
            "qwen3.8-max",
        ),
        (
            CHAT,
            "https://api.kimi.com/coding/v1",
            "kimi-for-coding kimi-k3",
        ),
        (
            CHAT,
            "https://open.bigmodel.cn/api/coding/paas/v4",
            "glm-4.7",
        ),
        (
            CHAT,
            "https://ark.cn-beijing.volces.com/api/coding/v3",
            "doubao-seed-2-0-pro-260215",
        ),
        (
            CHAT,
            ARK,
            "ep-20261101-new ark-code-latest doubao-seed-2-1-pro",
        ),
        (
            CHAT,
            "https://token-plan-cn.xiaomimimo.com/v1",
            "mimo-v2.6-flash",
        ),
        (
            MESSAGES,
            "https://api.xiaomimimo.com/anthropic",
            "mimo-v2.6-flash",
        ),
        (CHAT, "https://api.minimaxi.com/v1", "MiniMax-M4"),
        (CHAT, "https://api.minimax.io/v1", "MiniMax-M2.7"),
        (CHAT, "https://api.stepfun.com/step_plan/v1", "step-5"),
        (CHAT, "https://qianfan.baidubce.com/v2/coding", "ernie-5.1"),
        (CHAT, OPENAI, "gpt-5.5-unknown gpt-5-latest"),
        (MESSAGES, CLAUDE, "claude-opus-4-7-unknown"),
        (CHAT, "https://api.x.ai/v1", "grok-4.20-multi-agent"),
        (CHAT, "https://api.mistral.ai/v1", "mistral-large-latest"),
        (
            CHAT,
            "https://openrouter.ai/api/v1",
            "openai/gpt-5.5 deepseek-flash",
        ),
        (
            CHAT,
            "https://api.siliconflow.cn/v1",
            "deepseek-flash deepseek-ai/DeepSeek-R1",
        ),
        (CHAT, "http://127.0.0.1:1234/v1", "gpt-oss"),
        (CHAT, "http://localhost:11434/v1", "gpt-oss:custom"),
    ] {
        check(style, base, model, "provider", &[Auto], |_| unreachable!());
    }
}

#[test]
fn rejection_must_identify_an_optional_field_sent_on_this_request() {
    let patch = enabled_level(High);
    for error in [
        json!({"error":{"param":"reasoning_effort", "code":"invalid_parameter_value"}}),
        json!({"error":{"param":"reasoning_effort","message":"Invalid argument"}}),
        json!({"error":{"type":"invalid_request_error","param":"thinking.type"}}),
        json!({"error":{"message":"Invalid reasoning_effort: 'high'"}}),
        json!({"error":{"type":"invalid_request_error","message":"Unsupported parameter: 'thinking'."}}),
        json!({"message":"reasoning_effort is not supported with this model"}),
        json!({"error":{"param":"thinking.type","message":"Invalid value for option"}}),
        json!({"detail":[{"loc":["body","thinking","type"],"type":"literal_error","msg":"Input should be disabled"}]}),
    ] {
        for status in [400, 422] {
            assert!(option_rejected(status, &error, &patch));
            assert!(!option_rejected(status, &error, &json!({})));
        }
        for status in [200, 401, 402, 403, 409, 413, 429, 500, 503] {
            assert!(!option_rejected(status, &error, &patch));
        }
    }
    assert!(option_rejected(
        400,
        &json!({"error":{"param":"output_config.effort","code":"unsupported_value"}}),
        &adaptive(Max)
    ));
    assert!(option_rejected(
        422,
        &json!({"error":{"message":"Unknown field: thinking_budget"}}),
        &switch_or_budget(Low)
    ));
}

#[test]
fn ambiguous_provider_errors_never_hide_a_choice() {
    for error in [
        json!({"error":{"message":"Bad Request"}}),
        json!({"error":{"message":"Unsupported parameter 'temperature' in thinking mode"}}),
        json!({"error":{"message":"Tool use is not supported with thinking"}}),
        json!({"error":{"message":"Invalid messages.0.content.1.thinking"}}),
        json!({"error":{"message":"Invalid model name while setting reasoning_effort"}}),
        json!({"error":{"message":"Unsupported endpoint for requests with reasoning_effort"}}),
        json!({"error":{"code":"invalid_parameter","param":"tools","message":"Unsupported with thinking"}}),
        json!({"error":{"message":"Invalid reasoning_content in assistant message"}}),
        json!({"error":{"message":"thinking block signature is invalid"}}),
        json!({"error":{"message":"Invalid thinking budget, maximum context length exceeded"}}),
        json!({"error":{"param":"reasoning_effort","code":"insufficient_quota"}}),
        json!({"error":{"param":"messages[1].thinking","code":"invalid_value"}}),
        json!({"error":{"param":"thinking.budget_tokens","code":"unsupported_value"}}),
        json!({"error":{"param":"model","message":"Invalid model for reasoning_effort"}}),
        json!({"error":{"message":"reasoning_effort failed"}}),
        json!({"error":{"message":"Unsupported parameter: 'some_reasoning_effort'"}}),
        json!({"error":{"message":"Unsupported parameter: 'enable_thinking'"}}),
        json!({"error":{"message":"Unsupported parameter: 'thinking.budget_tokens'"}}),
        json!({"error":{"message":"Missing required field reasoning_content in thinking mode"}}),
        json!({"error":{"message":"Invalid API key for reasoning_effort"}}),
        json!({"error":{"message":"Invalid value for max_tokens in thinking mode"}}),
        json!({"error":{"param":"max_tokens","code":"unsupported_parameter"}}),
    ] {
        assert!(!option_rejected(400, &error, &enabled_level(High)));
        assert!(!option_rejected(422, &error, &enabled_level(High)));
    }
}

#[test]
fn rejection_is_scoped_to_a_revision_generation_and_effort_and_expires() {
    let mut p = fixture(CHAT, DEEPSEEK, "deepseek-flash");
    p.id = uuid::Uuid::new_v4().to_string();
    p.thinking = Low;
    let now = std::time::Instant::now();
    let mut recent = Rejections::default();
    recent.record(&p, Some("first"), now);
    assert!(recent.rejected(&p, Low, Some("first"), now));
    assert!(!recent.rejected(&p, High, Some("first"), now));
    assert!(!recent.rejected(&p, Low, Some("second"), now));
    p.revision += 1;
    assert!(!recent.rejected(&p, Low, Some("first"), now));
    p.revision -= 1;
    assert!(!recent.rejected(
        &p,
        Low,
        Some("first"),
        now + std::time::Duration::from_secs(86400)
    ));
}
