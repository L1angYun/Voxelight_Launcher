//! The saved assistant settings: services, addresses, model profiles and their checks.

use crate::{errors::assistant::ASSISTANT_INVALID_BASE_URL, models::Config};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

pub(crate) fn is_loopback_url(url: &reqwest::Url) -> bool {
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    )
}

pub(crate) fn validate_base_url(raw: &str) -> Result<reqwest::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || raw.chars().any(char::is_control) {
        return Err(ASSISTANT_INVALID_BASE_URL.into());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| ASSISTANT_INVALID_BASE_URL.to_owned())?;
    if trimmed.contains('\\') || trimmed.split_once("://").is_none_or(|(_, rest)| {
        let authority = rest.split('/').next().unwrap_or_default();
        authority.is_empty() || authority.contains('@')
    }) || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return Err(ASSISTANT_INVALID_BASE_URL.into());
    }
    let valid_scheme = match parsed.scheme() {
        "https" => true,
        "http" => is_loopback_url(&parsed),
        _ => false,
    };
    if !valid_scheme {
        return Err(ASSISTANT_INVALID_BASE_URL.into());
    }
    Ok(parsed)
}

pub(crate) fn validate_provider(provider: &str) -> Result<(), String> {
    if !matches!(provider, "openai" | "anthropic") {
        return Err("助手服务提供商无效".into());
    }
    Ok(())
}

pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";

pub fn effective_base_url(provider: &str, configured: &str) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    if provider == "anthropic" {
        DEFAULT_ANTHROPIC_BASE_URL.to_owned()
    } else {
        DEFAULT_OPENAI_BASE_URL.to_owned()
    }
}

pub(crate) const INVALID: &str = "assistant.invalidProfile";
pub(crate) const STALE: &str = "assistant.staleProfile";
pub(crate) const RECOVERY: &str = "assistant.profileRecovery";

pub(crate) const MAX_REVISION: u64 = (1 << 53) - 1;

// Match by exact style, canonical origin and case-sensitive path. The catalog
// test checks every address in assistantPresets.ts, including regional aliases.
#[rustfmt::skip]
pub(crate) const PRESETS: &[(&str, bool, &str, &str)] = &[
    ("deepseek", false, "openai", "https://api.deepseek.com"),
    ("deepseek", false, "openai", "https://api.deepseek.com/v1"),
    ("deepseek", false, "anthropic", "https://api.deepseek.com/anthropic"),
    ("dashscope", false, "openai", "https://dashscope.aliyuncs.com/compatible-mode/v1"),
    ("dashscope", true, "openai", "https://coding.dashscope.aliyuncs.com/v1"),
    ("dashscope", true, "anthropic", "https://coding.dashscope.aliyuncs.com/apps/anthropic"),
    ("moonshot", false, "openai", "https://api.moonshot.cn/v1"),
    ("moonshot", false, "openai", "https://api.moonshot.ai/v1"),
    ("moonshot", true, "openai", "https://api.kimi.com/coding/v1"),
    ("moonshot", true, "anthropic", "https://api.kimi.com/coding"),
    ("zhipu", false, "openai", "https://open.bigmodel.cn/api/paas/v4"),
    ("zhipu", true, "openai", "https://open.bigmodel.cn/api/coding/paas/v4"),
    ("volcengine", false, "openai", "https://ark.cn-beijing.volces.com/api/v3"),
    ("volcengine", true, "openai", "https://ark.cn-beijing.volces.com/api/coding/v3"),
    ("volcengine", true, "anthropic", "https://ark.cn-beijing.volces.com/api/coding"),
    ("mimo", false, "openai", "https://api.xiaomimimo.com/v1"),
    ("mimo", false, "anthropic", "https://api.xiaomimimo.com/anthropic"),
    ("mimo", true, "openai", "https://token-plan-cn.xiaomimimo.com/v1"),
    ("mimo", true, "openai", "https://token-plan-sgp.xiaomimimo.com/v1"),
    ("mimo", true, "openai", "https://token-plan-ams.xiaomimimo.com/v1"),
    ("mimo", true, "anthropic", "https://token-plan-cn.xiaomimimo.com/anthropic"),
    ("minimax", false, "openai", "https://api.minimaxi.com/v1"),
    ("minimax", false, "openai", "https://api.minimax.io/v1"),
    ("minimax", false, "anthropic", "https://api.minimaxi.com/anthropic"),
    ("stepfun", false, "openai", "https://api.stepfun.com/v1"),
    ("stepfun", true, "openai", "https://api.stepfun.com/step_plan/v1"),
    ("stepfun", true, "anthropic", "https://api.stepfun.com/step_plan"),
    ("qianfan", false, "openai", "https://qianfan.baidubce.com/v2"),
    ("qianfan", true, "openai", "https://qianfan.baidubce.com/v2/coding"),
    ("qianfan", true, "anthropic", "https://qianfan.baidubce.com/anthropic/coding"),
    ("openai", false, "openai", "https://api.openai.com/v1"),
    ("anthropic", false, "anthropic", "https://api.anthropic.com"),
    ("gemini", false, "openai", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("xai", false, "openai", "https://api.x.ai/v1"),
    ("mistral", false, "openai", "https://api.mistral.ai/v1"),
    ("siliconflow", false, "openai", "https://api.siliconflow.cn/v1"),
    ("openrouter", false, "openai", "https://openrouter.ai/api/v1"),
    ("ollama", false, "openai", "http://127.0.0.1:11434/v1"),
    ("ollama", false, "openai", "http://localhost:11434/v1"),
    ("lmstudio", false, "openai", "http://127.0.0.1:1234/v1"),
    ("lmstudio", false, "openai", "http://localhost:1234/v1"),
];

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Auto,
    Off,
    On,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
            Self::On => "on",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Route {
    Preset {
        preset_id: String,
        plan: bool,
        style: String,
        base_url: String,
    },
    Custom {
        style: String,
        base_url: String,
    },
}

impl Route {
    pub fn style(&self) -> &str {
        match self {
            Self::Preset { style, .. } | Self::Custom { style, .. } => style,
        }
    }
    pub fn base_url(&self) -> &str {
        match self {
            Self::Preset { base_url, .. } | Self::Custom { base_url, .. } => base_url,
        }
    }
    pub fn preset_id(&self) -> Option<&str> {
        match self {
            Self::Preset { preset_id, .. } => Some(preset_id),
            _ => None,
        }
    }
    pub fn plan(&self) -> bool {
        matches!(self, Self::Preset { plan: true, .. })
    }

    pub(crate) fn parsed(&self) -> Result<Url, String> {
        validate_provider(self.style())?;
        let base = self.base_url();
        // The URL parser removes empty userinfo and some control characters.
        if base != base.trim()
            || base.chars().any(char::is_control)
            || base.contains('\\')
            || base.split_once("://").is_none_or(|(_, rest)| {
                rest.starts_with('/') || rest.split('/').next().is_some_and(|part| part.contains('@'))
            })
        {
            return Err(ASSISTANT_INVALID_BASE_URL.into());
        }
        validate_base_url(base)
    }

    fn matched(&self) -> Result<Option<(&'static str, bool)>, String> {
        let url = self.parsed()?;
        let normalized = url.as_str().trim_end_matches('/');
        Ok(PRESETS
            .iter()
            .find_map(|&(id, plan, style, base)| (style == self.style() && normalized == base).then_some((id, plan))))
    }

    pub fn from_endpoint(style: &str, base_url: &str) -> Result<Self, String> {
        if base_url.chars().any(char::is_control) {
            return Err(ASSISTANT_INVALID_BASE_URL.into());
        }
        let route = Self::Custom {
            style: style.into(),
            base_url: crate::models::assistant::effective_base_url(style, base_url),
        };
        Ok(match route.matched()? {
            Some((id, plan)) => Self::Preset {
                preset_id: id.into(),
                plan,
                style: style.into(),
                base_url: route.base_url().into(),
            },
            None => route,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        let found = self.matched()?;
        if let Self::Preset { preset_id, plan, .. } = self {
            if found != Some((preset_id.as_str(), *plan)) {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    pub(crate) fn origin(&self) -> Result<String, String> {
        Ok(self.parsed()?.origin().ascii_serialization())
    }

    // Credential reuse can cross spellings of the same path, never a wire
    // protocol or plan boundary without explicit consent.
    pub(crate) fn same_destination(&self, other: &Self) -> Result<bool, String> {
        Ok(self.style() == other.style()
            && self.plan() == other.plan()
            && self.parsed()?.as_str().trim_end_matches('/') == other.parsed()?.as_str().trim_end_matches('/'))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelProfile {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub route: Route,
    pub model: String,
    pub thinking: Effort,
}

pub(crate) fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|uuid| uuid.get_version_num() == 4 && uuid.to_string() == id)
}

impl ModelProfile {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.id)
            || !(1..=MAX_REVISION).contains(&self.revision)
            || self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
            || self.model.chars().count() > 200
            || self.model.chars().any(char::is_control)
        {
            return Err(INVALID.into());
        }
        self.route.validate()
    }

    pub(crate) fn revise(&mut self) -> Result<(), String> {
        if self.revision >= MAX_REVISION {
            return Err(INVALID.into());
        }
        self.revision += 1;
        Ok(())
    }

    pub(crate) fn mirror(&self, config: &mut Config) {
        config.assistant_provider = self.route.style().into();
        config.assistant_base_url = self.route.base_url().into();
        config.assistant_model = self.model.clone();
    }

    pub(crate) fn apply_draft(&mut self, route: Route, model: String) -> Result<(), String> {
        if self.route != route || self.model != model {
            self.route = route;
            self.model = model;
            self.thinking = Effort::Auto;
        }
        self.validate()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantConfigV2 {
    pub schema_version: u8,
    pub profiles: Vec<ModelProfile>,
    pub default_profile_id: String,
    // An older launcher may have changed the legacy mirror while preserving
    // this whole object. Only an explicit default selection resolves that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_default_confirmation: bool,
    // The older flat settings become a new, keyless profile. Keep the
    // identity of the last confirmed default through restarts and edits
    // from the older launcher while the choice is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) saved_default_profile_id: Option<String>,
}

impl AssistantConfigV2 {
    pub(crate) fn migrated(config: &Config, id: &str) -> Result<Self, String> {
        let result = Self {
            schema_version: 2,
            default_profile_id: id.to_owned(),
            needs_default_confirmation: false,
            saved_default_profile_id: None,
            profiles: vec![ModelProfile {
                id: id.to_owned(),
                revision: 1,
                name: "Lumen".into(),
                route: Route::from_endpoint(&config.assistant_provider, &config.assistant_base_url)?,
                model: config.assistant_model.clone(),
                thinking: Effort::Auto,
            }],
        };
        result.validate()?;
        Ok(result)
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        if self.schema_version != 2 || self.profiles.is_empty() {
            return Err(INVALID.into());
        }
        for profile in &self.profiles {
            profile.validate()?;
            if !ids.insert(&profile.id) {
                return Err(INVALID.into());
            }
        }
        if self
            .saved_default_profile_id
            .as_ref()
            .is_some_and(|id| !self.needs_default_confirmation || id == &self.default_profile_id || !ids.contains(id))
        {
            return Err(INVALID.into());
        }
        if !ids.contains(&self.default_profile_id) {
            return Err(INVALID.into());
        }
        Ok(())
    }

    pub(crate) fn default_confirmation(&self) -> Result<Option<DefaultConfirmation>, String> {
        if !self.needs_default_confirmation {
            return Ok(None);
        }
        let recovered = DefaultChoice::from_profile(self.default_profile()?)?;
        // Builds before savedDefaultProfileId only retained the recovered ID.
        // With several possible saved profiles, never guess the previous one.
        let mut candidates = Vec::new();
        let saved = if let Some(id) = &self.saved_default_profile_id {
            Some(DefaultChoice::from_profile(self.get(id)?)?)
        } else {
            for p in self.profiles.iter().filter(|p| p.id != recovered.id) {
                candidates.push(DefaultChoice::from_profile(p)?);
            }
            if candidates.len() == 1 {
                candidates.pop()
            } else {
                None
            }
        };
        Ok(Some(DefaultConfirmation {
            saved,
            recovered,
            candidates,
        }))
    }

    pub(crate) fn matches_mirror(&self, config: &Config) -> Result<bool, String> {
        let p = self.default_profile()?;
        Ok(p.route.style() == config.assistant_provider
            && p.route.base_url() == config.assistant_base_url
            && p.model == config.assistant_model)
    }

    pub(crate) fn check_dispatch(&self, config: &Config) -> Result<(), String> {
        if self.needs_default_confirmation || !self.matches_mirror(config)? {
            return Err(RECOVERY.into());
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<&ModelProfile, String> {
        self.profiles.iter().find(|p| p.id == id).ok_or_else(|| STALE.into())
    }

    pub fn default_profile(&self) -> Result<&ModelProfile, String> {
        self.get(&self.default_profile_id)
    }

    pub(crate) fn checked(&mut self, id: &str, revision: u64) -> Result<&mut ModelProfile, String> {
        self.profiles
            .iter_mut()
            .find(|p| p.id == id && p.revision == revision)
            .ok_or_else(|| STALE.into())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultChoice {
    pub(crate) id: String,
    revision: u64,
    name: String,
    host: String,
    model: String,
}

impl DefaultChoice {
    fn from_profile(p: &ModelProfile) -> Result<Self, String> {
        let url = p.route.parsed()?;
        let host = url.host_str().ok_or(INVALID)?;
        let host = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        Ok(Self {
            id: p.id.clone(),
            revision: p.revision,
            name: p.name.clone(),
            host,
            model: p.model.clone(),
        })
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultConfirmation {
    pub(crate) saved: Option<DefaultChoice>,
    pub(crate) recovered: DefaultChoice,
    pub(crate) candidates: Vec<DefaultChoice>,
}
