//! The saved destination and the protected key are separate authorities.
//! Only a current snapshot may join them, immediately before a request.

use crate::{
    assistant::{ASSISTANT_SECRET_KEY, KEY_WRITE, SavedKey, is_loopback_url, llm, validate_base_url, validate_provider},
    errors::assistant::{ASSISTANT_API_KEY_REQUIRED, ASSISTANT_API_KEY_UNCONFIRMED, ASSISTANT_INVALID_BASE_URL},
};
use crate::{
    models::Config,
    secrets::{SecretBackend, SecretStore},
    storage::LauncherState,
};
use reqwest::Url;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const INVALID: &str = "assistant.invalidProfile";
const STALE: &str = "assistant.staleProfile";
const RECOVERY: &str = "assistant.profileRecovery";
const REPLACEMENT: &str = "assistant.defaultReplacement";
const MAX_REVISION: u64 = (1 << 53) - 1;

// Match by exact style, canonical origin and case-sensitive path. The catalog
// test checks every address in assistantPresets.ts, including regional aliases.
#[rustfmt::skip]
const PRESETS: &[(&str, bool, &str, &str)] = &[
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

    fn parsed(&self) -> Result<Url, String> {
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
            base_url: llm::effective_base_url(style, base_url),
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

    fn origin(&self) -> Result<String, String> {
        Ok(self.parsed()?.origin().ascii_serialization())
    }

    // Credential reuse can cross spellings of the same path, never a wire
    // protocol or plan boundary without explicit consent.
    fn same_destination(&self, other: &Self) -> Result<bool, String> {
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

fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|uuid| uuid.get_version_num() == 4 && uuid.to_string() == id)
}

impl ModelProfile {
    fn validate(&self) -> Result<(), String> {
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

    fn revise(&mut self) -> Result<(), String> {
        if self.revision >= MAX_REVISION {
            return Err(INVALID.into());
        }
        self.revision += 1;
        Ok(())
    }

    fn mirror(&self, config: &mut Config) {
        config.assistant_provider = self.route.style().into();
        config.assistant_base_url = self.route.base_url().into();
        config.assistant_model = self.model.clone();
    }

    fn apply_draft(&mut self, route: Route, model: String) -> Result<(), String> {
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
    saved_default_profile_id: Option<String>,
}

pub fn deserialize_config<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<AssistantConfigV2>, D::Error> {
    let value = AssistantConfigV2::deserialize(deserializer)?;
    value.validate().map_err(serde::de::Error::custom)?;
    Ok(Some(value))
}

impl AssistantConfigV2 {
    fn migrated(config: &Config, id: &str) -> Result<Self, String> {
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

    fn default_confirmation(&self) -> Result<Option<DefaultConfirmation>, String> {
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

    fn matches_mirror(&self, config: &Config) -> Result<bool, String> {
        let p = self.default_profile()?;
        Ok(p.route.style() == config.assistant_provider
            && p.route.base_url() == config.assistant_base_url
            && p.model == config.assistant_model)
    }

    fn check_dispatch(&self, config: &Config) -> Result<(), String> {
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

    fn checked(&mut self, id: &str, revision: u64) -> Result<&mut ModelProfile, String> {
        self.profiles
            .iter_mut()
            .find(|p| p.id == id && p.revision == revision)
            .ok_or_else(|| STALE.into())
    }
}

pub(crate) fn merge_settings(data_dir: &Path, current: &Config, incoming: &mut Config) -> Result<(), String> {
    let Some(mut saved) = current.assistant.clone() else {
        if incoming.assistant.is_some() {
            return Err(STALE.into());
        }
        return Ok(());
    };
    if saved.needs_default_confirmation || !saved.matches_mirror(current)? {
        // Unrelated Settings saves cannot implicitly confirm either service.
        if current.assistant_provider != incoming.assistant_provider
            || current.assistant_base_url != incoming.assistant_base_url
            || current.assistant_model != incoming.assistant_model
        {
            return Err(RECOVERY.into());
        }
        incoming.assistant = Some(saved);
        return Ok(());
    }
    if let Some(draft) = incoming.assistant.as_ref() {
        let p = draft.default_profile()?;
        let edited = p.route.style() != incoming.assistant_provider
            || p.route.base_url() != incoming.assistant_base_url
            || p.model != incoming.assistant_model;
        if edited {
            // Do not consume the revision needed to distinguish an interrupted
            // credential change from a committed replacement.
            KeyEdit::ensure_complete(data_dir)?;
            if p.id != saved.default_profile_id {
                return Err(STALE.into());
            }
            let live = saved.checked(&p.id, p.revision)?;
            if live.route != p.route || live.model != p.model {
                return Err(STALE.into());
            }
            let route = if live.route.style() == incoming.assistant_provider
                && live.route.base_url() == incoming.assistant_base_url
            {
                live.route.clone()
            } else {
                Route::from_endpoint(&incoming.assistant_provider, &incoming.assistant_base_url)?
            };
            live.apply_draft(route, incoming.assistant_model.clone())?;
            live.revise()?;
        }
    }
    saved.default_profile()?.mirror(incoming);
    incoming.assistant = Some(saved);
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileStatus {
    pub id: String,
    pub ready: bool,
    pub not_ready_reason: Option<&'static str>,
    pub recovery_effort: Option<Effort>,
    pub origin: String,
    pub allowed: Vec<Effort>,
    pub default_label: Option<String>,
    pub key_state: String,
    pub key_origin: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub key_state: String,
    pub key_origin: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultChoice {
    id: String,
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
    saved: Option<DefaultChoice>,
    recovered: DefaultChoice,
    candidates: Vec<DefaultChoice>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileList {
    pub default_confirmation: Option<DefaultConfirmation>,
    pub config: AssistantConfigV2,
    pub statuses: Vec<ProfileStatus>,
    pub legacy: Option<KeyInfo>,
    pub cleanup_pending: bool,
    pub retirement_needs_review: bool,
    pub retirement_profile_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Change {
    Create {
        name: String,
    },
    Rename {
        id: String,
        revision: u64,
        name: String,
    },
    Duplicate {
        id: String,
        revision: u64,
        name: String,
    },
    Delete {
        id: String,
        revision: u64,
        replacement: Option<String>,
    },
    SetDefault {
        id: String,
        revision: u64,
    },
    Update {
        id: String,
        revision: u64,
        route: Route,
        model: String,
        thinking: Effort,
        #[serde(default)]
        reuse_key: bool,
    },
    SaveKey {
        id: String,
        revision: u64,
        expected_origin: String,
        secret: String,
        route: Option<Route>,
        model: Option<String>,
    },
    ClearKey {
        id: String,
        revision: u64,
    },
    ConfirmLegacy {
        id: String,
        revision: u64,
        expected_origin: String,
    },
    ClearLegacy,
}

#[derive(Deserialize)]
struct Credential {
    id: String,
    route: Route,
    origin: String,
    generation: String,
    key: String,
}

fn legacy_slot() -> String {
    format!("service:{ASSISTANT_SECRET_KEY}")
}
fn slot(id: &str) -> String {
    format!("service:assistant_profile_{id}")
}
fn valid_key(key: &str) -> bool {
    !key.trim().is_empty() && key.len() <= 4096 && !key.chars().any(char::is_control)
}

enum Legacy {
    Missing,
    Bare(String),
    Bound(SavedKey),
    Unreadable,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Staging,
    Verified,
    Unbound,
}

// The rollback copy is the original DPAPI ciphertext, including when the
// account cannot decrypt it. Only one key edit runs under KEY_WRITE at a time.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyEdit {
    id: String,
    revision: u64,
    previous: Option<Vec<u8>>,
    retire: Option<[u8; 32]>,
}

impl KeyEdit {
    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("secrets/assistant-key-edit.json")
    }

    fn read(data_dir: &Path) -> Result<Option<Self>, String> {
        let bytes = match crate::storage::retry_transient_io(|| fs::read(Self::path(data_dir))) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(RECOVERY.into()),
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|_| RECOVERY.into())
    }

    // A scanner may still hold the old ciphertext journal after commit.
    // Reads are safe only when the matching revision is already durable.
    fn check_reader(data_dir: &Path, config: &AssistantConfigV2) -> Result<(), String> {
        if let Some(edit) = Self::read(data_dir)? {
            if config.get(&edit.id).map_err(|_| RECOVERY)?.revision != edit.revision {
                return Err(RECOVERY.into());
            }
        }
        Ok(())
    }

    fn ensure_complete(data_dir: &Path) -> Result<(), String> {
        if Self::path(data_dir).try_exists().map_err(|_| RECOVERY)? {
            return Err(RECOVERY.into());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    id: String,
    phase: Phase,
    // Hash the randomized DPAPI record, never the plaintext. Only an exact
    // match may be removed, even if the destination was rotated or deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<[u8; 32]>,
}

impl Journal {
    fn new() -> Self {
        Self {
            version: 2,
            id: Uuid::new_v4().to_string(),
            phase: Phase::Staging,
            source: None,
        }
    }
}

struct Store<'a> {
    state: &'a LauncherState,
    vault: &'a dyn SecretBackend,
}

impl Store<'_> {
    fn legacy(&self) -> Legacy {
        match self.vault.get(&legacy_slot()) {
            Ok(None) => Legacy::Missing,
            Ok(Some(value)) if value.trim().is_empty() => Legacy::Missing,
            Ok(Some(value)) => match serde_json::from_str::<SavedKey>(&value) {
                Ok(record)
                    if valid_key(&record.key)
                        && validate_base_url(&record.endpoint)
                            .is_ok_and(|url| url.origin().ascii_serialization() == record.endpoint) =>
                {
                    Legacy::Bound(record)
                }
                Err(_) if valid_key(&value) && !value.trim_start().starts_with(['{', '[']) => Legacy::Bare(value),
                _ => Legacy::Unreadable,
            },
            Err(_) => Legacy::Unreadable,
        }
    }

    fn read_key(&self, id: &str) -> Result<Option<Credential>, String> {
        if !valid_id(id) {
            return Err(INVALID.into());
        }
        let Some(value) = self.vault.get(&slot(id)).map_err(|_| RECOVERY)? else {
            return Ok(None);
        };
        let record: Credential = serde_json::from_str(&value).map_err(|_| RECOVERY)?;
        if record.id != id
            || !valid_id(&record.generation)
            || !valid_key(&record.key)
            || record.route.validate().is_err()
            || record.route.origin()? != record.origin
        {
            return Err(RECOVERY.into());
        }
        Ok(Some(record))
    }

    fn write_key(&self, p: &ModelProfile, key: &str) -> Result<(), String> {
        p.validate()?;
        if is_loopback_url(&p.route.parsed()?) || !valid_key(key) {
            return Err(INVALID.into());
        }
        let generation = Uuid::new_v4().to_string();
        let origin = p.route.origin()?;
        let value = serde_json::json!({
            "id":p.id, "origin":origin, "generation":generation, "route":p.route, "key":key.trim(),
        });
        self.vault.set(&slot(&p.id), &value.to_string()).map_err(|_| RECOVERY)?;
        let check = self.read_key(&p.id)?.ok_or(RECOVERY)?;
        if check.generation != generation || check.key != key.trim() || check.origin != origin || check.route != p.route
        {
            return Err(RECOVERY.into());
        }
        Ok(())
    }

    fn journal_path(&self) -> PathBuf {
        self.state.data_dir.join("secrets/assistant-migration.json")
    }

    fn journal(&self) -> Result<Option<Journal>, String> {
        let bytes = match crate::storage::retry_transient_io(|| fs::read(self.journal_path())) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(RECOVERY.into()),
        };
        let journal: Journal = serde_json::from_slice(&bytes).map_err(|_| RECOVERY)?;
        if journal.version != 2 || !valid_id(&journal.id) {
            return Err(RECOVERY.into());
        }
        Ok(Some(journal))
    }

    fn write_journal(&self, journal: &Journal) -> Result<(), String> {
        self.write_record(&self.journal_path(), journal)
    }

    fn write_record(&self, dest: &Path, record: &impl Serialize) -> Result<(), String> {
        let temp = dest.with_extension(format!("{}.tmp", Uuid::new_v4()));
        let bytes = serde_json::to_vec(record).map_err(|_| RECOVERY)?;
        fs::create_dir_all(self.state.data_dir.join("secrets")).map_err(|_| RECOVERY)?;
        let write = || -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, dest)
        };
        write().map_err(|_| {
            let _ = fs::remove_file(temp);
            RECOVERY.to_owned()
        })
    }

    fn persist(&self, config: &AssistantConfigV2) -> Result<(), String> {
        config.validate()?;
        self.state.update(|data| {
            config.default_profile()?.mirror(&mut data.config);
            data.config.assistant = Some(config.clone());
            Ok(())
        })
    }

    fn verify_disk(&self, expected: &AssistantConfigV2) -> Result<(), String> {
        let bytes = fs::read(self.state.data_dir.join("state.json")).map_err(|_| RECOVERY)?;
        let doc: serde_json::Value = serde_json::from_slice(crate::storage::json_body(&bytes)).map_err(|_| RECOVERY)?;
        if doc["config"]["assistant"] != serde_json::to_value(expected).map_err(|_| RECOVERY)? {
            return Err(RECOVERY.into());
        }
        Ok(())
    }

    fn legacy_fingerprint(&self) -> Result<Option<[u8; 32]>, String> {
        Ok(self
            .vault
            .stored(&legacy_slot())
            .map_err(|_| RECOVERY)?
            .map(|bytes| Sha256::digest(bytes).into()))
    }

    // The state file is the commit point. With the old revision, restore
    // exactly the previous protected record (or its absence). With the new
    // revision, keep the new slot and finish any explicit legacy transfer.
    fn recover_edit(&self, config: &AssistantConfigV2) -> Result<(), String> {
        let path = KeyEdit::path(&self.state.data_dir);
        let Some(edit) = KeyEdit::read(&self.state.data_dir)? else {
            return Ok(());
        };
        let p = config.get(&edit.id).map_err(|_| RECOVERY)?;
        self.verify_disk(config)?;
        if p.revision + 1 == edit.revision {
            let target = slot(&p.id);
            if self.vault.stored(&target).map_err(|_| RECOVERY)? != edit.previous {
                match edit.previous {
                    Some(stored) => self.vault.restore(&target, &stored),
                    None => self.vault.remove(&target),
                }
                .map_err(|_| RECOVERY)?;
            }
        } else if p.revision == edit.revision {
            self.complete_committed_edit(&edit);
            return Ok(());
        } else {
            return Err(RECOVERY.into());
        }
        fs::remove_file(path).map_err(|_| RECOVERY.to_owned())
    }

    // Once state.json commits, cleanup is retryable. Keep the canonical
    // journal in place until retirement evidence has been handed off. Never
    // promote a scanner's temporary copy into a live transaction.
    fn complete_committed_edit(&self, edit: &KeyEdit) {
        if let Some(source) = edit.retire {
            let retirement = Journal {
                version: 2,
                id: edit.id.clone(),
                phase: Phase::Verified,
                source: Some(source),
            };
            if self.write_journal(&retirement).is_err() {
                return;
            }
        }
        Self::retire_file(&KeyEdit::path(&self.state.data_dir));
    }

    fn retire_file(path: &Path) {
        // Only called on committed work. The next list/load retries if a
        // scanner still denies deletion after the short transient retry.
        let _ = crate::storage::retry_transient_io(|| fs::remove_file(path));
    }

    fn finish(&self, mut journal: Journal) -> Result<(), String> {
        if journal.phase == Phase::Verified {
            // Upgrade a pending migration created before the journal recorded
            // its source. Save the evidence before allowing another key edit.
            if journal.source.is_none() {
                // Old journals have no fingerprint. A missing destination
                // or a different key cannot establish whether an older
                // launcher replaced the source. Keep both until an explicit
                // clear. Only an actually absent source needs no retirement.
                let source = match self.legacy_fingerprint() {
                    Ok(Some(source)) => source,
                    Ok(None) => {
                        Self::retire_file(&self.journal_path());
                        return Ok(());
                    }
                    Err(_) => return Ok(()),
                };
                // This is offline retirement of a prior remote binding. The
                // profile may now point anywhere, including a local server.
                // read_key validates the slot ID and its original route/origin.
                match self.legacy() {
                    Legacy::Bound(old)
                        if self
                            .read_key(&journal.id)
                            .ok()
                            .flatten()
                            .is_some_and(|key| key.origin == old.endpoint && key.key == old.key.trim()) =>
                    {
                        journal.source = Some(source);
                        self.write_journal(&journal)?;
                    }
                    _ => return Ok(()),
                }
            }
            if let Some(source) = journal.source {
                match self.legacy_fingerprint() {
                    // A transient read or delete failure leaves retirement
                    // pending. A missing or superseded source needs no work.
                    Err(_) => return Ok(()),
                    Ok(Some(actual)) if source == actual => {
                        if self.vault.remove(&legacy_slot()).is_err() {
                            return Ok(());
                        }
                    }
                    _ => {}
                }
            }
        }
        Self::retire_file(&self.journal_path());
        Ok(())
    }

    fn migrate(&self, config: &Config) -> Result<AssistantConfigV2, String> {
        let previous = self.journal()?;
        let fresh = previous.is_none();
        let mut journal = previous.unwrap_or_else(Journal::new);
        let mut result = AssistantConfigV2::migrated(config, &journal.id)?;
        let p = result.default_profile()?;
        let url = p.route.parsed()?;
        let local = is_loopback_url(&url);
        if fresh {
            if local {
                journal.phase = Phase::Unbound;
            }
            self.write_journal(&journal)?;
        }
        if journal.phase != Phase::Unbound {
            // Before config commit the legacy source is still authoritative.
            // A previous verification may predate a clear or edit in an older
            // launcher. Local recovery cannot even inspect a staged secret.
            let mut quarantine = local;
            if !local {
                let source = match self.legacy() {
                    Legacy::Bound(old) if old.endpoint == url.origin().ascii_serialization() => Some(old),
                    _ => None,
                };
                match (self.read_key(&p.id), source) {
                    (Ok(None), None) => journal.phase = Phase::Staging,
                    (Ok(None), Some(old)) => {
                        self.write_key(p, &old.key)?;
                        journal.phase = Phase::Verified;
                    }
                    (Ok(Some(key)), Some(old)) if key.route == p.route && key.key == old.key.trim() => {
                        journal.phase = Phase::Verified;
                    }
                    _ => quarantine = true,
                }
            }
            if quarantine {
                // Leave the original ciphertext untouched. Keep its ID for
                // recovery under secrets/ and never attach it to a profile.
                let marker = self
                    .state
                    .data_dir
                    .join("secrets")
                    .join(format!("assistant-quarantine-{}", p.id));
                fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .open(marker)
                    .and_then(|file| file.sync_all())
                    .map_err(|_| RECOVERY)?;
                journal = Journal::new();
                journal.phase = Phase::Unbound;
                result = AssistantConfigV2::migrated(config, &journal.id)?;
            }
            if journal.phase == Phase::Verified {
                journal.source = Some(self.legacy_fingerprint()?.ok_or(RECOVERY)?);
            }
            self.write_journal(&journal)?;
        }
        self.persist(&result)?;
        self.verify_disk(&result)?;
        // A locked old slot is still recoverable. Retry cleanup when listing.
        self.finish(journal)?;
        Ok(result)
    }

    // Reset sets the whole secrets directory aside, including these markers.
    // A marker is harmless until the profile is absent from committed state.
    fn schedule_delete(&self, id: &str) -> Result<(), String> {
        let dir = self.state.data_dir.join("secrets");
        fs::create_dir_all(&dir).map_err(|_| RECOVERY)?;
        let path = dir.join(format!("assistant-remove-{id}"));
        fs::File::create_new(path)
            .and_then(|file| file.sync_all())
            .map_err(|_| RECOVERY.to_owned())
    }

    fn unresolved_source(&self) -> Result<Option<String>, String> {
        Ok(self
            .journal()?
            .filter(|j| j.phase == Phase::Verified && j.source.is_none())
            .map(|j| j.id))
    }

    fn cleanup(&self, config: &AssistantConfigV2) {
        let Ok(protected) = self.unresolved_source() else {
            return;
        };
        let Ok(files) = fs::read_dir(self.state.data_dir.join("secrets")) else {
            return;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_prefix("assistant-remove-")) else {
                continue;
            };
            if Some(id) == protected.as_deref() {
                continue;
            }
            if valid_id(id) && (config.get(id).is_ok() || self.vault.remove(&slot(id)).is_ok()) {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    fn load(&self) -> Result<AssistantConfigV2, String> {
        let config = self.state.snapshot()?.config;
        if let Some(mut v2) = config.assistant.clone() {
            v2.validate()?;
            self.recover_edit(&v2)?;
            if !v2.matches_mirror(&config)? {
                // Import only the flat settings. The old V2 profile and both
                // protected slots must survive until the user chooses.
                let recovered = AssistantConfigV2::migrated(&config, &Uuid::new_v4().to_string())?;
                let mut p = recovered.default_profile()?.clone();
                p.name = "Recovered settings".into();
                if !v2.needs_default_confirmation {
                    v2.saved_default_profile_id = Some(v2.default_profile_id.clone());
                }
                v2.default_profile_id = p.id.clone();
                v2.profiles.push(p);
                v2.needs_default_confirmation = true;
                self.persist(&v2)?;
                self.verify_disk(&v2)?;
            }
            if v2.needs_default_confirmation {
                return Ok(v2);
            }
            if let Some(journal) = self.journal()? {
                self.verify_disk(&v2)?;
                self.finish(journal)?;
            }
            self.cleanup(&v2);
            Ok(v2)
        } else {
            KeyEdit::ensure_complete(&self.state.data_dir)?;
            self.migrate(&config)
        }
    }

    fn describe(&self, config: AssistantConfigV2) -> Result<ProfileList, String> {
        let mut statuses = Vec::with_capacity(config.profiles.len());
        let mut any_remote = false;
        for p in &config.profiles {
            let url = p.route.parsed()?;
            let origin = url.origin().ascii_serialization();
            let mut generation = None;
            let (state, key_origin) = if is_loopback_url(&url) {
                ("local", None)
            } else {
                any_remote = true;
                match self.read_key(&p.id) {
                    Ok(None) => ("missing", None),
                    Ok(Some(record)) => {
                        generation = Some(record.generation);
                        let status = if record.origin != origin {
                            "elsewhere"
                        } else if !record.route.same_destination(&p.route)? {
                            "unconfirmed"
                        } else {
                            "bound"
                        };
                        (status, Some(record.origin))
                    }
                    Err(_) => ("unreadable", None),
                }
            };
            let caps = super::controls::available(p, generation.as_deref());
            let incompatible = !caps.allowed.contains(&p.thinking);
            let not_ready_reason = if config.needs_default_confirmation {
                Some("confirmDefault")
            } else if p.model.trim().is_empty() {
                Some("modelMissing")
            } else if incompatible {
                Some("unsupportedEffort")
            } else {
                match state {
                    "bound" | "local" => None,
                    "elsewhere" => Some("keyElsewhere"),
                    "unconfirmed" => Some("keyUnconfirmed"),
                    "unreadable" => Some("keyUnreadable"),
                    _ => Some("keyMissing"),
                }
            };
            statuses.push(ProfileStatus {
                id: p.id.clone(),
                origin,
                ready: not_ready_reason.is_none(),
                not_ready_reason,
                recovery_effort: caps.allowed.first().copied().filter(|_| incompatible),
                key_state: state.into(),
                key_origin,
                allowed: caps.allowed,
                default_label: Some(caps.default_label.into()),
            });
        }
        let cleanup_pending = KeyEdit::path(&self.state.data_dir).try_exists().unwrap_or(true)
            || self.journal_path().try_exists().unwrap_or(true);
        let legacy = if !any_remote || cleanup_pending {
            None
        } else {
            match self.legacy() {
                Legacy::Missing => None,
                Legacy::Bound(key) => Some(KeyInfo {
                    key_state: if key.endpoint == config.default_profile()?.route.origin()? {
                        "unconfirmed"
                    } else {
                        "elsewhere"
                    }
                    .into(),
                    key_origin: Some(key.endpoint),
                }),
                Legacy::Bare(_) => Some(KeyInfo {
                    key_state: "unconfirmed".into(),
                    key_origin: None,
                }),
                Legacy::Unreadable => Some(KeyInfo {
                    key_state: "unreadable".into(),
                    key_origin: None,
                }),
            }
        };
        let retirement_profile_id = self.unresolved_source().ok().flatten();
        Ok(ProfileList {
            default_confirmation: config.default_confirmation()?,
            config,
            statuses,
            legacy,
            cleanup_pending,
            retirement_needs_review: retirement_profile_id.is_some(),
            retirement_profile_id,
        })
    }

    fn edit(&self, change: Change) -> Result<ProfileList, String> {
        let mut config = self.load()?;
        // Never replace an outstanding rollback journal or advance its
        // revision while cleanup is blocked. Listing and chat remain usable.
        KeyEdit::ensure_complete(&self.state.data_dir)?;
        if config.needs_default_confirmation && !matches!(change, Change::SetDefault { .. }) {
            return Err(RECOVERY.into());
        }
        // Validate the whole update before changing a protected record.
        let mut key_change = None;
        let mut retire = None;
        let mut deleted = None;
        match change {
            Change::Create { name } => {
                config.profiles.push(ModelProfile {
                    id: Uuid::new_v4().to_string(),
                    revision: 1,
                    name: name.trim().into(),
                    route: Route::from_endpoint("openai", "")?,
                    model: String::new(),
                    thinking: Effort::Auto,
                });
            }
            Change::Rename { id, revision, name } => {
                // Revision tracks execution state. A rename leaves a live turn intact.
                config.checked(&id, revision)?.name = name.trim().into();
            }
            Change::Duplicate { id, revision, name } => {
                let mut copy = config.checked(&id, revision)?.clone();
                copy.id = Uuid::new_v4().to_string();
                copy.name = name.trim().into();
                copy.revision = 1;
                config.profiles.push(copy);
            }
            Change::Delete {
                id,
                revision,
                replacement,
            } => {
                config.checked(&id, revision)?;
                if config.default_profile_id == id {
                    let next = replacement
                        .filter(|next| next != &id && config.get(next).is_ok())
                        .ok_or(REPLACEMENT)?;
                    config.default_profile_id = next;
                }
                config.profiles.retain(|p| p.id != id);
                deleted = Some(id);
            }
            Change::SetDefault { id, revision } => {
                config.checked(&id, revision)?;
                config.default_profile_id = id;
                config.needs_default_confirmation = false;
                config.saved_default_profile_id = None;
            }
            Change::Update {
                id,
                revision,
                route,
                model,
                thinking,
                reuse_key,
            } => {
                let p = config.checked(&id, revision)?;
                route.validate()?;
                let mut candidate = p.clone();
                candidate.route = route.clone();
                candidate.model = model.trim().to_owned();
                candidate.thinking = thinking;
                super::controls::resolve_controls(&candidate, thinking).map_err(|_| "assistant.unsupportedEffort")?;
                if reuse_key {
                    if is_loopback_url(&route.parsed()?) {
                        return Err(INVALID.into());
                    }
                    let key = self.read_key(&id)?.ok_or(ASSISTANT_API_KEY_REQUIRED)?;
                    if key.origin != route.origin()? {
                        return Err(ASSISTANT_API_KEY_UNCONFIRMED.into());
                    }
                    key_change = Some((id, Some(key.key)));
                }
                let model = model.trim().to_owned();
                if reuse_key || p.route != route || p.model != model || p.thinking != thinking {
                    p.route = route;
                    p.model = model;
                    p.thinking = thinking;
                    p.revise()?;
                }
            }
            Change::SaveKey {
                id,
                revision,
                expected_origin,
                secret,
                route,
                model,
            } => {
                let p = config.checked(&id, revision)?;
                let route = route.unwrap_or_else(|| p.route.clone());
                let model = model.unwrap_or_else(|| p.model.clone());
                p.apply_draft(route, model.trim().into())?;
                if is_loopback_url(&p.route.parsed()?) || !valid_key(&secret) {
                    return Err(INVALID.into());
                }
                if expected_origin != p.route.origin()? {
                    return Err(ASSISTANT_API_KEY_UNCONFIRMED.into());
                }
                p.revise()?;
                key_change = Some((id, Some(secret)));
            }
            Change::ClearKey { id, revision } => {
                let p = config.checked(&id, revision)?;
                if is_loopback_url(&p.route.parsed()?) {
                    return Err(INVALID.into());
                }
                p.revise()?;
                key_change = Some((id, None));
            }
            Change::ConfirmLegacy {
                id,
                revision,
                expected_origin,
            } => {
                let p = config.checked(&id, revision)?;
                if is_loopback_url(&p.route.parsed()?)
                    || expected_origin != p.route.origin()?
                    || self.journal()?.is_some()
                    || self.read_key(&id)?.is_some()
                {
                    return Err(ASSISTANT_API_KEY_UNCONFIRMED.into());
                }
                let secret = match self.legacy() {
                    Legacy::Bare(value) => value,
                    Legacy::Bound(record) if record.endpoint == expected_origin => record.key,
                    _ => return Err(ASSISTANT_API_KEY_UNCONFIRMED.into()),
                };
                p.revise()?;
                key_change = Some((id, Some(secret)));
                retire = Some(self.legacy_fingerprint()?.ok_or(RECOVERY)?);
            }
            Change::ClearLegacy => {
                self.vault.remove(&legacy_slot()).map_err(|_| RECOVERY)?;
                if let Some(journal) = self.journal()? {
                    self.finish(journal)?;
                }
            }
        }
        config.validate()?;
        // A transient failure to read either credential must not turn a
        // pending upgrade into an irreversible loss of its last witness.
        if let Some(id) = self.unresolved_source()? {
            if key_change.as_ref().is_some_and(|(target, _)| *target == id) || deleted.as_ref() == Some(&id) {
                return Err(RECOVERY.into());
            }
        }
        if let Some((id, secret)) = key_change {
            let target = slot(&id);
            let profile = config.get(&id)?;
            let edit = KeyEdit {
                id,
                revision: profile.revision,
                previous: self.vault.stored(&target).map_err(|_| RECOVERY)?,
                retire,
            };
            self.write_record(&KeyEdit::path(&self.state.data_dir), &edit)?;
            let changed = match secret {
                Some(value) => self.write_key(profile, &value),
                None => self.vault.remove(&target).map_err(|_| RECOVERY.to_owned()),
            };
            if let Err(error) = changed.and_then(|_| self.persist(&config)) {
                let current = self.state.snapshot()?.config.assistant.ok_or(RECOVERY)?;
                self.recover_edit(&current)?;
                return Err(error);
            }
            // Use the record we just committed. A post-commit lock on the
            // journal cannot turn this successful edit into a stale response.
            if self.verify_disk(&config).is_ok() {
                self.complete_committed_edit(&edit);
                if let Ok(Some(journal)) = self.journal() {
                    let _ = self.finish(journal);
                }
            }
        } else {
            if let Some(id) = &deleted {
                self.schedule_delete(id)?;
            }
            self.persist(&config)?;
            if deleted.is_some() {
                self.cleanup(&config);
            }
        }
        self.describe(config)
    }

    fn capture(&self, saved: ModelProfile, draft: Option<(Route, String)>) -> Result<Snapshot, String> {
        let config = self.state.snapshot()?.config;
        config.assistant.as_ref().ok_or(STALE)?.check_dispatch(&config)?;
        let mut profile = saved.clone();
        if let Some((route, model)) = draft {
            profile.apply_draft(route, model.trim().into())?;
        }
        let generation = if is_loopback_url(&profile.route.parsed()?) {
            None
        } else if !saved.route.same_destination(&profile.route)? {
            return Err(ASSISTANT_API_KEY_REQUIRED.into());
        } else {
            KeyEdit::check_reader(&self.state.data_dir, config.assistant.as_ref().ok_or(STALE)?)?;
            self.read_key(&profile.id)?.map(|record| record.generation)
        };
        Ok(Snapshot {
            profile,
            generation,
            saved,
        })
    }

    fn authorize(&self, snapshot: &Snapshot, url: Option<&Url>) -> Result<Option<String>, String> {
        let p = &snapshot.profile;
        let route = &p.route;
        let config = self.state.snapshot()?.config;
        let profiles = config.assistant.as_ref().ok_or(STALE)?;
        profiles.check_dispatch(&config)?;
        let current = profiles.get(&p.id)?;
        if current.revision != p.revision
            || current.route != snapshot.saved.route
            || current.model != snapshot.saved.model
            || current.thinking != snapshot.saved.thinking
        {
            return Err(STALE.into());
        }
        if let Some(url) = url {
            if url != &llm::resolve_endpoint_url(route.style(), route.base_url())?
                && url != &llm::resolve_models_url(route.style(), route.base_url())?
            {
                return Err(STALE.into());
            }
        }
        if is_loopback_url(&route.parsed()?) {
            return Ok(None);
        }
        KeyEdit::check_reader(&self.state.data_dir, profiles)?;
        if !route.same_destination(&current.route)? {
            return Err(STALE.into());
        }
        let record = self.read_key(&p.id)?;
        if record.as_ref().map(|r| &r.generation) != snapshot.generation.as_ref() {
            return Err(STALE.into());
        }
        let Some(record) = record else {
            return Err(ASSISTANT_API_KEY_REQUIRED.into());
        };
        if record.origin != route.origin()? {
            return Err(ASSISTANT_API_KEY_REQUIRED.into());
        }
        if !record.route.same_destination(route)? {
            return Err(ASSISTANT_API_KEY_UNCONFIRMED.into());
        }
        Ok(Some(record.key))
    }
}

#[derive(Clone)]
pub struct Snapshot {
    pub profile: ModelProfile,
    pub generation: Option<String>,
    saved: ModelProfile,
}

impl Snapshot {
    pub fn key_for(&self, state: &LauncherState, url: &Url) -> Result<Option<String>, String> {
        with_store(state, false, |store| store.authorize(self, Some(url)))
    }

    pub fn check(&self, state: &LauncherState) -> Result<(), String> {
        with_store(state, false, |store| store.authorize(self, None).map(|_| ()))
    }
}

// Migration and edits take operation before KEY_WRITE. Once migrated, a
// dispatch never needs operation, even while the launcher is installing.
fn with_store<T>(
    state: &LauncherState,
    write: bool,
    action: impl FnOnce(&Store<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let operation = state.operation.try_lock().ok();
    let _write = KEY_WRITE.lock().map_err(|_| RECOVERY)?;
    if operation.is_none() && (write || state.snapshot()?.config.assistant.is_none()) {
        return Err(super::ASSISTANT_CONFIG_BUSY.into());
    }
    let vault = SecretStore::new(state.data_dir.clone());
    action(&Store { state, vault: &vault })
}

pub fn list(state: &LauncherState) -> Result<ProfileList, String> {
    with_store(state, false, |store| store.describe(store.load()?))
}

pub fn edit(state: &LauncherState, change: Change) -> Result<ProfileList, String> {
    with_store(state, true, |store| store.edit(change))
}

fn capture(
    state: &LauncherState,
    selected: Option<(&str, u64)>,
    draft: Option<(Route, String)>,
) -> Result<Snapshot, String> {
    with_store(state, false, |store| {
        // No migration cleanup on a dispatch. In particular a loopback request
        // must not read a quarantined key belonging to a remote profile.
        let mut config = match state.snapshot()?.config.assistant {
            Some(config) => config,
            None => store.load()?,
        };
        let p = match selected {
            Some((id, revision)) => config.checked(id, revision)?.clone(),
            None => config.default_profile()?.clone(),
        };
        store.capture(p, draft)
    })
}

pub fn snapshot(state: &LauncherState, id: &str, revision: u64) -> Result<Snapshot, String> {
    capture(state, Some((id, revision)), None)
}

#[cfg(test)]
pub fn default_snapshot(state: &LauncherState) -> Result<Snapshot, String> {
    capture(state, None, None)
}

pub fn draft(state: &LauncherState, id: &str, revision: u64, route: Route, model: String) -> Result<Snapshot, String> {
    capture(state, Some((id, revision)), Some((route, model)))
}

#[cfg(test)]
#[path = "profiles_tests.rs"]
mod tests;
