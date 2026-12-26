//! Secrets never reach a log, a report or the screen.

use std::sync::{OnceLock, RwLock};


pub(crate) const REGISTERED_SECRET_LIMIT: usize = 64;
pub(crate) const MIN_REGISTERED_SECRET_LEN: usize = 16;
/// An Authlib server chooses its own token format, and a game token is certainly
/// a credential, so shorter ones count too. Below this length the value is too
/// common in ordinary log text to mask.
pub(crate) const MIN_ACCESS_TOKEN_LEN: usize = 6;
pub(crate) const REDACTED_MARKER: &str = "<redacted>";

/// Short values and the offline placeholder are not credentials.
pub(crate) fn is_registrable_secret(value: &str) -> bool {
    value.len() >= MIN_REGISTERED_SECRET_LEN && value != "0"
}

/// Credentials that [`redact`] masks by value, least recently registered first.
#[derive(Default)]
pub(crate) struct SecretRegistry {
    pub(crate) values: Vec<String>,
}

impl SecretRegistry {
    /// The registry is bounded so a long-running process cannot grow it without
    /// limit. A value registered again becomes the newest, and the oldest one
    /// is dropped first, so the credentials of the latest launch always stay.
    pub(crate) fn insert(&mut self, value: &str) {
        let value = value.trim();
        if is_registrable_secret(value) {
            self.push(value);
        }
    }

    fn push(&mut self, value: &str) {
        if let Some(index) = self.values.iter().position(|secret| secret == value) {
            let existing = self.values.remove(index);
            self.values.push(existing);
            return;
        }
        if self.values.len() >= REGISTERED_SECRET_LIMIT {
            self.values.remove(0);
        }
        self.values.push(value.to_owned());
    }

    /// The access token a launch passes to the game, and the
    /// `token:<token>:<uuid>` session string that 1.7 and 1.8 clients log. An
    /// offline launch has no credential, so nothing is registered for it.
    pub(crate) fn insert_launch_credentials(&mut self, access_token: &str, player_uuid: &str) {
        let token = access_token.trim();
        if token.len() < MIN_ACCESS_TOKEN_LEN {
            return;
        }
        self.push(token);
        self.push(&format!("token:{token}:{player_uuid}"));
    }

    /// Longest value first, so a session string is not left as a partially
    /// replaced token.
    pub(crate) fn mask(&self, text: &str) -> String {
        let mut secrets: Vec<&str> = self.values.iter().map(String::as_str).collect();
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        let mut text = text.to_owned();
        for secret in secrets {
            if text.contains(secret) {
                text = text.replace(secret, REDACTED_MARKER);
            }
        }
        text
    }
}

pub(crate) fn secret_registry() -> &'static RwLock<SecretRegistry> {
    static SECRETS: OnceLock<RwLock<SecretRegistry>> = OnceLock::new();
    SECRETS.get_or_init(|| RwLock::new(SecretRegistry::default()))
}

/// Remember the credentials of a launch before the game can print them, so
/// [`redact`] masks them even when a log line contains a bare value without a
/// key or a recognizable token shape.
pub fn register_launch_credentials(access_token: &str, player_uuid: &str) {
    secret_registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert_launch_credentials(access_token, player_uuid);
}

/// Remember another credential the launcher holds (for example the Lumen API key
/// while it is in use), so anything that echoes it back is masked by value.
pub fn register_secret(value: &str) {
    secret_registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(value);
}

pub fn redact(text: &str) -> String {
    use std::sync::LazyLock;
    const UNQUOTED: &str = r#"[^\s,;"']+"#;
    fn secret_field(prefix: &str, unquoted: &str) -> regex::Regex {
        // Inside quotes, only an unescaped matching quote ends the value.
        regex::Regex::new(&format!(
            r#"(?i)({prefix})("(?:\\.|[^"\\\r\n])*"?|'(?:\\.|[^'\\\r\n])*'?|{unquoted})"#,
        )).expect("constant regex")
    }
    fn masked_field(captures: &regex::Captures, marker: &str) -> String {
        let quote = match captures[2].as_bytes()[0] {
            b'"' => "\"",
            b'\'' => "'",
            _ => "",
        };
        format!("{}{quote}{marker}{quote}", &captures[1])
    }
    static AUTHORIZATION: LazyLock<regex::Regex> = LazyLock::new(|| {
        // Schemes such as Digest can contain quoted values, commas and spaces.
        regex::Regex::new(r#"(?i)((?:proxy-)?authorization[ \t"':=]+)[^\r\n]+"#)
            .expect("constant regex")
    });
    static URL_USERINFO: LazyLock<regex::Regex> = LazyLock::new(|| {
        // All of the authority before its last '@' is userinfo; RFC 3986 allows
        // sub-delimiters such as , ; ' there, so they must not end the match.
        regex::Regex::new(r#"(?i)(\b(?:https?|socks4a?|socks5h?)://)[^/?#\s"]*@"#)
            .expect("constant regex")
    });
    static BARE_BEARER: LazyLock<regex::Regex> = LazyLock::new(|| {
        secret_field(r"\bbearer\s+", UNQUOTED)
    });
    static TOKEN_ARGUMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        // Vanilla passes --accessToken as a separate argument; legacy loaders
        // also print --session or comma-separated forms.
        secret_field(r#"--(?:access[_-]?token|session)["']?[\s,=]+"#, r#"[^\s,;"'\]]+"#)
    });
    static SESSION_ID: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\(Session ID is [^)]*\)").expect("constant regex")
    });
    static TOKEN_SESSION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\btoken:[^:\s]+:[0-9a-fA-F-]{32,36}").expect("constant regex")
    });
    static API_KEY: LazyLock<regex::Regex> = LazyLock::new(|| {
        // OpenAI-style keys (OpenAI, DeepSeek, Anthropic `sk-ant-`), including the partly
        // masked form a provider echoes back in an authentication error.
        regex::Regex::new(r"\bsk-[A-Za-z0-9_*-]{8,}").expect("constant regex")
    });
    static JWT: LazyLock<regex::Regex> = LazyLock::new(|| {
        // The payload and signature alone (header cut off) still rebuild a
        // token, because the header of a services token is a known constant.
        regex::Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]{8,}){1,2}")
            .expect("constant regex")
    });
    static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
        // Launchers also print comma-separated argument lists.
        secret_field(concat!(
            r#"(?:access[_-]?token|refresh[_-]?token)["']?[\s:=,]+"#,
            r#"|(?:client[_-]?secret|password|x-api-key)["']?[\s:=]+"#,
            r#"|--client[_-]?id["']?[\s,=]+|client[_-]?id["']?\s*[:=]\s*"#,
        ), UNQUOTED)
    });
    let text = secret_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .mask(text);
    let text = URL_USERINFO.replace_all(&text, "${1}[已隐藏]@");
    let text = AUTHORIZATION.replace_all(&text, "${1}[已隐藏]");
    let text = BARE_BEARER.replace_all(&text, "${1}[已隐藏]");
    let text = TOKEN_ARGUMENT.replace_all(&text, |captures: &regex::Captures| {
        masked_field(captures, REDACTED_MARKER)
    });
    let text = SESSION_ID.replace_all(&text, "(Session ID is <redacted>)");
    let text = TOKEN_SESSION.replace_all(&text, "token:<redacted>");
    let text = API_KEY.replace_all(&text, "sk-<redacted>");
    let text = JWT.replace_all(&text, "<redacted>");
    // An exact marker left by the rules above is already masked; anything else
    // after a key, including a value that contains or starts with '<', is not.
    SECRET.replace_all(&text, |captures: &regex::Captures| {
        if captures[2].trim_matches(['"', '\'']) == REDACTED_MARKER {
            captures[0].to_owned()
        } else {
            masked_field(captures, "[已隐藏]")
        }
    }).into_owned()
}

/// Remove standard player identification lines only from shared log text.
/// Apply before pagination so a name cannot straddle two provider requests.
pub(crate) fn shared_log(text: &str) -> String {
    use std::sync::LazyLock;
    static PLAYER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(setting user:|uuid of player|user uuid:)[ \t]+[^\r\n]+")
            .expect("constant player log pattern")
    });
    static ARGUMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(--(?:username|uuid)(?:[ \t]*[,=][ \t]*|[ \t]+))[^,\]\s]+")
            .expect("constant player argument pattern")
    });
    let lines = PLAYER.replace_all(text, "$1 [redacted]");
    ARGUMENT.replace_all(&lines, "$1[redacted]").into_owned()
}
