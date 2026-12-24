//! Native authentication; only safe account/profile DTOs cross IPC.
//! Protocol sources: Microsoft Learn device-code and Xbox website sign-in documentation;
//! authlib-injector's Yggdrasil server/launcher specifications. No borrowed application IDs.

use crate::{
    auth_dto::AccountGeneration,
    errors::auth::{APP_NOT_APPROVED, AUTH_RATE_LIMITED, CLIENT_MISSING, CLIENT_REJECTED, GAME_NOT_OWNED, GRANT_EXPIRED, MC_EXCHANGE_FAILED, XBOX_AGE_CHECK, XBOX_FAILED, XBOX_FAMILY_REQUIRED, XBOX_PROFILE_MISSING, XBOX_REGION_UNSUPPORTED},
    models::Account,
    secrets::{SecretBackend, SecretStore},
    state::LauncherState,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    future::Future, path::PathBuf, pin::Pin,
    sync::{Arc, Mutex, Weak, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};
use tauri::Emitter;
pub use crate::auth_dto::*;
const DEVICE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
// Keep these exact destinations in sync with the native opener capability.
const DEVICE_VERIFICATION_URLS: &[&str] = &[
    "https://microsoft.com/devicelogin",
    "https://www.microsoft.com/devicelogin",
    "https://microsoft.com/link",
    "https://www.microsoft.com/link",
    "https://login.microsoftonline.com/common/oauth2/deviceauth",
    "https://login.microsoftonline.com/common/oauth2/v2.0/deviceauth",
    "https://login.live.com/oauth20_deviceauth.srf",
    "https://login.live.com/oauth20_remoteconnect.srf",
];
const XBOX_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_API: &str = "https://api.minecraftservices.com";
const SCOPE: &str = "XboxLive.signin offline_access";

enum RequestBody {
    Empty,
    Json(Value),
    Form(Vec<(String, String)>),
    Bytes(Vec<u8>, String),
}
struct AuthRequest {
    method: &'static str,
    url: String,
    body: RequestBody,
    bearer: Option<String>,
}
impl AuthRequest {
    fn json(method: &'static str, url: impl Into<String>, value: Value) -> Self {
        Self {
            method,
            url: url.into(),
            body: RequestBody::Json(value),
            bearer: None,
        }
    }
    fn form(url: &str, fields: &[(&str, &str)]) -> Self {
        Self {
            method: "POST",
            url: url.into(),
            body: RequestBody::Form(
                fields
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ),
            bearer: None,
        }
    }
    fn api(method: &'static str, path: &str, token: &str) -> Self {
        Self {
            method,
            url: format!("{MC_API}{path}"),
            body: RequestBody::Empty,
            bearer: Some(token.into()),
        }
    }
}
struct AuthResponse {
    status: u16,
    body: Value,
}
trait AuthTransport: Send + Sync {
    fn send(
        &self,
        request: AuthRequest,
    ) -> Pin<Box<dyn Future<Output = Result<AuthResponse, String>> + Send + '_>>;
}
struct HttpTransport {
    client: Result<reqwest::Client, String>,
}
impl AuthTransport for HttpTransport {
    fn send(
        &self,
        request: AuthRequest,
    ) -> Pin<Box<dyn Future<Output = Result<AuthResponse, String>> + Send + '_>> {
        Box::pin(async move {
            validate_https(&request.url)?;
            let method = reqwest::Method::from_bytes(request.method.as_bytes())
                .map_err(|_| "无效的认证请求方法")?;
            let mut builder = self
                .client.as_ref().map_err(Clone::clone)?
                .request(method, &request.url)
                .header("Accept", "application/json");
            if let Some(token) = request.bearer {
                builder = builder.bearer_auth(token);
            }
            builder = match request.body {
                RequestBody::Empty => builder,
                RequestBody::Json(value) => builder.json(&value),
                RequestBody::Form(fields) => builder.form(&fields),
                RequestBody::Bytes(bytes, content_type) => {
                    builder.header("Content-Type", content_type).body(bytes)
                }
            };
            let mut response = builder.send().await.map_err(|error| {
                if let Some(code) = crate::network::proxy_auth_code(&error) {
                    code
                } else if error.is_timeout() {
                    "认证请求超时，请检查网络后重试".to_string()
                } else {
                    "认证网络请求失败，请检查网络、代理和 HTTPS 证书后重试".to_string()
                }
            })?;
            let status = response.status().as_u16();
            // A throttled provider may send HTML instead of JSON.
            if status == 429 {
                return Err(AUTH_RATE_LIMITED.into());
            }
            // Do not follow redirects: a password, refresh token or bearer token must never be forwarded to another origin.
            if (300..400).contains(&status) {
                return Err(
                    "认证服务发生重定向；为保护凭据已拒绝，请填写服务的最终 HTTPS API 地址".into(),
                );
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| "认证响应读取失败")?
            {
                if bytes.len() + chunk.len() > 1024 * 1024 {
                    return Err("认证响应过大".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            let body = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).map_err(|_| "认证服务返回了无效 JSON")?
            };
            Ok(AuthResponse { status, body })
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct CredentialRecord {
    account_id: String,
    account_type: String,
    username: String,
    uuid: String,
    expires_at: Option<i64>,
    access_token: String,
    refresh_token: Option<String>,
    microsoft_client_id: Option<String>,
    xuid: Option<String>,
    authlib_server: Option<String>,
    client_token: Option<String>,
}
#[derive(Clone)]
struct MicrosoftToken {
    access_token: String,
    refresh_token: String,
    expires_at: Instant,
}
#[derive(Clone)]
struct DeviceSession {
    client_id: String,
    device_code: String,
    deadline: Instant,
    next_poll: Instant,
    interval: u64,
    in_flight: bool,
    cancelled: Arc<AtomicBool>,
    token: Option<MicrosoftToken>,
    ticket: LoginTicket,
}
#[derive(Clone)]
struct AuthlibSession {
    server: String,
    access_token: String,
    client_token: String,
    profiles: Vec<AuthlibProfile>,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
    in_flight: bool,
    ticket: LoginTicket,
}

pub struct AuthService {
    transport: Arc<dyn AuthTransport>,
    secrets: Arc<dyn SecretBackend>,
    devices: Mutex<HashMap<String, DeviceSession>>,
    authlib_sessions: Mutex<HashMap<String, AuthlibSession>>,
    refresh_locks: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    secret_mutation_lock: Mutex<CredentialState>,
}

/// Taken when a sign-in starts and checked when it commits, so a factory reset
/// or a cancelled attempt in between leaves no account behind.
#[derive(Clone)]
struct LoginTicket {
    epoch: u64,
    attempt: Option<String>,
}

/// What a finished sign-in writes to the profile. A plain closure is the commit alone.
pub(crate) trait LoginCommit: Send {
    /// Runs before the first token of an account is written, so that a crash
    /// before the commit leaves a record that startup recovery can clean up.
    fn reserve(&self, _account_id: &str) -> Result<(), String> {
        Ok(())
    }
    fn commit(self, account: &AuthenticatedAccount) -> Result<(), String>;
}

impl<F: FnOnce(&AuthenticatedAccount) -> Result<(), String> + Send> LoginCommit for F {
    fn commit(self, account: &AuthenticatedAccount) -> Result<(), String> {
        self(account)
    }
}

/// The attempts a user cancelled while the server had not answered yet.
const CANCELLED_ATTEMPTS: usize = 32;
const LOGIN_CANCELLED: &str = "登录已取消，请重试";

#[derive(Default)]
struct CredentialState {
    generations: HashMap<String, AccountGeneration>,
    pending_removals: HashSet<String>,
    /// Advanced by every factory reset.
    epoch: u64,
    cancelled_attempts: VecDeque<String>,
}

impl CredentialState {
    fn generation(&mut self, account_id: &str) -> AccountGeneration {
        self.generations
            .entry(account_id.to_owned())
            .or_insert_with(|| AccountGeneration(Arc::new(())))
            .clone()
    }

    fn has_generation(&self, account_id: &str, generation: &AccountGeneration) -> bool {
        self.generations
            .get(account_id)
            .is_some_and(|current| Arc::ptr_eq(&current.0, &generation.0))
    }

    fn allows(&self, ticket: &LoginTicket) -> bool {
        ticket.epoch == self.epoch
            && !ticket
                .attempt
                .as_ref()
                .is_some_and(|attempt| self.cancelled_attempts.contains(attempt))
    }
}

impl AuthService {
    pub fn new(data_dir: PathBuf, config: &crate::models::Config) -> Self {
        let builder = reqwest::Client::builder()
            .https_only(true)
            .user_agent(concat!(
                "VoxelightLauncher/",
                env!("CARGO_PKG_VERSION"),
                " (native authentication)"
            ))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(35))
            .redirect(reqwest::redirect::Policy::none());
        // Retain the failure until a network request instead of preventing the settings UI from opening.
        let client = crate::network::for_config_builder(&data_dir, config, builder)
            .and_then(|builder| builder.build().map_err(|_| "proxy.connection".into()));
        Self::with_backends(
            Arc::new(HttpTransport { client }),
            Arc::new(SecretStore::new(data_dir)),
        )
    }
    fn with_backends(transport: Arc<dyn AuthTransport>, secrets: Arc<dyn SecretBackend>) -> Self {
        Self {
            transport,
            secrets,
            devices: Mutex::new(HashMap::new()),
            authlib_sessions: Mutex::new(HashMap::new()),
            refresh_locks: Mutex::new(HashMap::new()),
            secret_mutation_lock: Mutex::new(CredentialState::default()),
        }
    }

    /// `attempt` is the caller's own id for a sign-in that has no session yet;
    /// `cancel_login` accepts it.
    fn login_ticket(&self, attempt: Option<&str>) -> Result<LoginTicket, String> {
        let guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        Ok(LoginTicket {
            epoch: guard.epoch,
            attempt: attempt.map(str::to_owned),
        })
    }

    pub async fn begin_microsoft(&self, client_id: &str) -> Result<DeviceLogin, String> {
        let client_id = client_id.trim();
        if uuid::Uuid::parse_str(client_id).is_err() {
            return Err(CLIENT_MISSING.into());
        }
        let ticket = self.login_ticket(None)?;
        let response = self
            .transport
            .send(AuthRequest::form(
                DEVICE_URL,
                &[("client_id", client_id), ("scope", SCOPE)],
            ))
            .await?;
        if response.status != 200 {
            return Err(oauth_error(&response.body));
        }
        let device_code = string_field(&response.body, "device_code")?;
        let user_code = string_field(&response.body, "user_code")?;
        let verification_uri = string_field(&response.body, "verification_uri")?;
        if !DEVICE_VERIFICATION_URLS.contains(&verification_uri.as_str()) {
            return Err("Microsoft 验证页面地址异常".into());
        }
        let expires_in = response.body["expires_in"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= 86400)
            .ok_or("设备代码有效期无效")?;
        let interval = response.body["interval"]
            .as_u64()
            .unwrap_or(5)
            .clamp(1, 300);
        let session_id = uuid::Uuid::new_v4().to_string();
        let now = Instant::now();
        let mut sessions = self.devices.lock().map_err(|_| "认证会话锁异常")?;
        sessions.retain(|_, session| session.deadline > now);
        if sessions.len() >= 8 {
            return Err("登录会话过多，请取消旧会话后重试".into());
        }
        sessions.insert(
            session_id.clone(),
            DeviceSession {
                client_id: client_id.into(),
                device_code,
                deadline: now + Duration::from_secs(expires_in),
                next_poll: now + Duration::from_secs(interval),
                interval,
                in_flight: false,
                cancelled: Arc::new(AtomicBool::new(false)),
                token: None,
                ticket,
            },
        );
        Ok(DeviceLogin {
            session_id,
            user_code,
            verification_uri,
            expires_in,
            interval,
            message: response.body["message"]
                .as_str()
                .unwrap_or("请在 Microsoft 页面输入设备代码并授权")
                .into(),
        })
    }

    /// Ends the session `session_id`, or the sign-in whose attempt id that is:
    /// an answer that arrives later saves nothing.
    pub fn cancel_login(&self, session_id: &str) -> Result<(), String> {
        let mut found = false;
        if let Some(session) = self
            .devices
            .lock()
            .map_err(|_| "认证会话锁异常")?
            .remove(session_id)
        {
            session.cancelled.store(true, Ordering::SeqCst);
            found = true;
        }
        if let Some(session) = self
            .authlib_sessions
            .lock()
            .map_err(|_| "认证会话锁异常")?
            .remove(session_id)
        {
            session.cancelled.store(true, Ordering::SeqCst);
            found = true;
        }
        if !found && uuid::Uuid::parse_str(session_id).is_ok() {
            let mut guard = self
                .secret_mutation_lock
                .lock()
                .map_err(|_| "凭据更新锁异常")?;
            if guard.cancelled_attempts.len() >= CANCELLED_ATTEMPTS {
                guard.cancelled_attempts.pop_front();
            }
            guard.cancelled_attempts.push_back(session_id.to_owned());
        }
        Ok(())
    }

    /// Ends every sign-in that is waiting for the user or a server.
    fn end_login_sessions(&self) {
        if let Ok(mut sessions) = self.devices.lock() {
            for (_, session) in sessions.drain() {
                session.cancelled.store(true, Ordering::SeqCst);
            }
        }
        if let Ok(mut sessions) = self.authlib_sessions.lock() {
            for (_, session) in sessions.drain() {
                session.cancelled.store(true, Ordering::SeqCst);
            }
        }
    }

    #[cfg(test)]
    pub async fn poll_microsoft(&self, session_id: &str) -> Result<DevicePoll, String> {
        self.poll_microsoft_with_commit(session_id, |_: &AuthenticatedAccount| Ok(()))
            .await
    }

    pub(crate) async fn poll_microsoft_with_commit(
        &self,
        session_id: &str,
        commit: impl LoginCommit,
    ) -> Result<DevicePoll, String> {
        let session = {
            let mut sessions = self.devices.lock().map_err(|_| "认证会话锁异常")?;
            let session = sessions
                .get_mut(session_id)
                .ok_or("登录会话已取消或不存在，请重新开始登录")?;
            let now = Instant::now();
            let deadline = session
                .token
                .as_ref()
                .map(|token| token.expires_at)
                .unwrap_or(session.deadline);
            if now >= deadline {
                sessions.remove(session_id);
                return Err("设备代码或临时授权已过期，请重新开始登录".into());
            }
            if session.in_flight || now < session.next_poll {
                return Ok(waiting(
                    "pending",
                    session
                        .next_poll
                        .saturating_duration_since(now)
                        .as_secs()
                        .saturating_add(1),
                ));
            }
            session.in_flight = true;
            session.next_poll = now + Duration::from_secs(session.interval);
            session.clone()
        };
        let result = self.poll_device_inner(session_id, &session, commit).await;
        if let Ok(mut sessions) = self.devices.lock() {
            if let Some(pending) = sessions.get_mut(session_id) {
                pending.in_flight = false;
            }
        }
        result
    }

    async fn poll_device_inner(
        &self,
        session_id: &str,
        session: &DeviceSession,
        commit: impl LoginCommit,
    ) -> Result<DevicePoll, String> {
        let token = if let Some(token) = &session.token {
            token.clone()
        } else {
            let response = self
                .transport
                .send(AuthRequest::form(
                    TOKEN_URL,
                    &[
                        ("client_id", &session.client_id),
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                        ("device_code", &session.device_code),
                    ],
                ))
                .await?;
            if session.cancelled.load(Ordering::SeqCst) {
                return Err("登录已取消".into());
            }
            if response.status != 200 {
                match response.body["error"].as_str().unwrap_or("") {
                    "authorization_pending" => return Ok(waiting("pending", session.interval)),
                    "slow_down" => {
                        let interval = session.interval.saturating_add(5).min(300);
                        if let Some(current) = self
                            .devices
                            .lock()
                            .map_err(|_| "认证会话锁异常")?
                            .get_mut(session_id)
                        {
                            current.interval = interval;
                            current.next_poll = Instant::now() + Duration::from_secs(interval);
                        }
                        return Ok(waiting("slowDown", interval));
                    }
                    "authorization_declined"
                    | "access_denied"
                    | "expired_token"
                    | "bad_verification_code" => {
                        self.cancel_login(session_id)?;
                        return Err(oauth_error(&response.body));
                    }
                    _ => return Err(oauth_error(&response.body)),
                }
            }
            let token = parse_microsoft_token(&response.body, None)?;
            // A consumed device code cannot be reused if a later Xbox/Minecraft request encounters a transient failure.
            if let Some(current) = self
                .devices
                .lock()
                .map_err(|_| "认证会话锁异常")?
                .get_mut(session_id)
            {
                current.token = Some(token.clone());
            }
            token
        };
        let (record, profile) = self.exchange_microsoft(&session.client_id, token).await?;
        // Serialize cancellation with the final save, so closing a pending login cannot create credentials afterwards.
        let mut sessions = self.devices.lock().map_err(|_| "认证会话锁异常")?;
        if session.cancelled.load(Ordering::SeqCst) || !sessions.contains_key(session_id) {
            return Err(LOGIN_CANCELLED.into());
        }
        let account = self.commit_login(&session.ticket, &record, &profile, commit)?;
        sessions.remove(session_id);
        Ok(DevicePoll {
            status: "complete".into(),
            retry_after_seconds: 0,
            account: Some(account),
        })
    }

    async fn exchange_microsoft(
        &self,
        client_id: &str,
        token: MicrosoftToken,
    ) -> Result<(CredentialRecord, PlayerProfile), String> {
        let xbox = self.transport.send(AuthRequest::json("POST",XBOX_URL,json!({"Properties":{"AuthMethod":"RPS","SiteName":"user.auth.xboxlive.com","RpsTicket":format!("d={}",token.access_token)},"RelyingParty":"http://auth.xboxlive.com","TokenType":"JWT"}))).await?;
        if xbox.status != 200 {
            return Err(XBOX_FAILED.into());
        }
        let xbox_token = string_field(&xbox.body, "Token")?;
        let xsts = self.transport.send(AuthRequest::json("POST",XSTS_URL,json!({"Properties":{"SandboxId":"RETAIL","UserTokens":[xbox_token]},"RelyingParty":"rp://api.minecraftservices.com/","TokenType":"JWT"}))).await?;
        if xsts.status != 200 {
            return Err(xsts_error(&xsts.body));
        }
        // UHS is token-specific. Use the hash in THIS XSTS response, never a cached or Xbox user-token hash.
        let uhs = xsts
            .body
            .pointer("/DisplayClaims/xui/0/uhs")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("XSTS 响应缺少用户身份哈希")?;
        let xuid = xsts
            .body
            .pointer("/DisplayClaims/xui/0/xid")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let xsts_token = string_field(&xsts.body, "Token")?;
        let minecraft = self
            .transport
            .send(AuthRequest::json(
                "POST",
                format!("{MC_API}/authentication/login_with_xbox"),
                json!({"identityToken":format!("XBL3.0 x={uhs};{xsts_token}")}),
            ))
            .await?;
        if minecraft.status != 200 {
            return Err(minecraft_login_error(minecraft.status, &minecraft.body));
        }
        let access_token = string_field(&minecraft.body, "access_token")?;
        let lifetime = minecraft.body["expires_in"]
            .as_i64()
            .filter(|v| *v > 0 && *v <= 604800)
            .ok_or("Minecraft 令牌有效期无效")?;
        let entitlement = self
            .transport
            .send(AuthRequest::api(
                "GET",
                "/entitlements/mcstore",
                &access_token,
            ))
            .await?;
        if entitlement.status != 200 {
            return Err("无法验证 Minecraft Java 所有权，请重新授权后重试".into());
        }
        let owned = entitlement.body["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                matches!(
                    item["name"].as_str(),
                    Some("product_minecraft" | "game_minecraft")
                )
            })
        });
        if !owned {
            return Err(GAME_NOT_OWNED.into());
        }
        let profile = self.minecraft_profile(&access_token).await?;
        let record = CredentialRecord {
            account_id: format!("microsoft-{}", profile.id),
            account_type: "microsoft".into(),
            username: profile.name.clone(),
            uuid: profile.id.clone(),
            expires_at: Some(chrono::Utc::now().timestamp() + lifetime),
            access_token,
            refresh_token: Some(token.refresh_token),
            microsoft_client_id: Some(client_id.into()),
            xuid,
            authlib_server: None,
            client_token: None,
        };
        Ok((record, profile))
    }

    async fn minecraft_profile(&self, token: &str) -> Result<PlayerProfile, String> {
        let response = self
            .transport
            .send(AuthRequest::api("GET", "/minecraft/profile", token))
            .await?;
        if response.status == 404 {
            return Err("该账号尚未建立 Minecraft Java 角色，请先在官方完成角色创建".into());
        }
        if response.status != 200 {
            return Err("无法获取 Minecraft 角色，请刷新登录后重试".into());
        }
        let mut profile: PlayerProfile =
            serde_json::from_value(response.body).map_err(|_| "Minecraft 角色响应无效")?;
        profile.id = normalize_uuid(&profile.id)?;
        if profile.name.is_empty() {
            return Err("Minecraft 角色名称为空".into());
        }
        sanitize_textures(&mut profile);
        Ok(profile)
    }

    #[cfg(test)]
    pub async fn login_authlib(
        &self,
        server: &str,
        username: &str,
        password: &str,
        profile_id: Option<&str>,
    ) -> Result<AuthlibLogin, String> {
        self.login_authlib_with_commit(server, username, password, profile_id, None, |_: &AuthenticatedAccount| Ok(()))
            .await
    }

    pub(crate) async fn login_authlib_with_commit(
        &self,
        server: &str,
        username: &str,
        password: &str,
        profile_id: Option<&str>,
        attempt: Option<&str>,
        commit: impl LoginCommit,
    ) -> Result<AuthlibLogin, String> {
        let ticket = self.login_ticket(attempt)?;
        let server = normalize_authlib_server(server)?;
        if username.trim().is_empty() || password.is_empty() {
            return Err("请输入第三方认证服务的用户名和密码".into());
        }
        if username.len() > 1024 || password.len() > 16384 {
            return Err("认证输入过长".into());
        }
        let client_token = uuid::Uuid::new_v4().to_string();
        let response = self.transport.send(AuthRequest::json("POST",format!("{server}authserver/authenticate"),json!({"agent":{"name":"Minecraft","version":1},"username":username.trim(),"password":password,"clientToken":client_token,"requestUser":true}))).await?;
        if response.status != 200 {
            return Err(authlib_error(response.status));
        }
        check_client_token(&response.body, &client_token)?;
        let access_token = string_field(&response.body, "accessToken")?;
        let selected = response
            .body
            .get("selectedProfile")
            .filter(|v| !v.is_null())
            .map(parse_authlib_profile)
            .transpose()?;
        let profiles = response.body["availableProfiles"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(parse_authlib_profile)
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default();
        if let Some(selected) = selected {
            if profile_id
                .is_some_and(|id| normalize_uuid(id).ok().as_deref() != Some(selected.id.as_str()))
            {
                return Err("服务已绑定另一角色，请重新登录并选择正确的角色".into());
            }
            let (record, profile) = self
                .authlib_record(&server, access_token, client_token, selected)
                .await?;
            let account = self.commit_login(&ticket, &record, &profile, commit)?;
            return Ok(AuthlibLogin {
                status: "complete".into(),
                session_id: None,
                profiles,
                account: Some(account),
            });
        }
        if profiles.is_empty() {
            return Err("该第三方账号没有可用角色，请先到认证服务创建角色".into());
        }
        let chosen = if let Some(id) = profile_id {
            let id = normalize_uuid(id)?;
            Some(
                profiles
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                    .ok_or("所选角色不属于该账号")?,
            )
        } else if profiles.len() == 1 {
            Some(profiles[0].clone())
        } else {
            None
        };
        if let Some(chosen) = chosen {
            let (record, profile) = self
                .authlib_selected_record(&server, &access_token, &client_token, &chosen)
                .await?;
            let account = self.commit_login(&ticket, &record, &profile, commit)?;
            return Ok(AuthlibLogin {
                status: "complete".into(),
                session_id: None,
                profiles,
                account: Some(account),
            });
        }
        if !self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?
            .allows(&ticket)
        {
            return Err(LOGIN_CANCELLED.into());
        }
        let session_id = uuid::Uuid::new_v4().to_string();
        let mut sessions = self.authlib_sessions.lock().map_err(|_| "认证会话锁异常")?;
        sessions.retain(|_, session| session.deadline > Instant::now());
        if sessions.len() >= 8 {
            return Err("角色选择会话过多，请取消旧会话".into());
        }
        sessions.insert(
            session_id.clone(),
            AuthlibSession {
                server,
                access_token,
                client_token,
                profiles: profiles.clone(),
                deadline: Instant::now() + Duration::from_secs(600),
                cancelled: Arc::new(AtomicBool::new(false)),
                in_flight: false,
                ticket,
            },
        );
        Ok(AuthlibLogin {
            status: "selectProfile".into(),
            session_id: Some(session_id),
            profiles,
            account: None,
        })
    }

    #[cfg(test)]
    pub async fn select_authlib_profile(
        &self,
        session_id: &str,
        profile_id: &str,
    ) -> Result<AuthenticatedAccount, String> {
        self.select_authlib_profile_with_commit(session_id, profile_id, |_: &AuthenticatedAccount| Ok(()))
            .await
    }

    pub(crate) async fn select_authlib_profile_with_commit(
        &self,
        session_id: &str,
        profile_id: &str,
        commit: impl LoginCommit,
    ) -> Result<AuthenticatedAccount, String> {
        let profile_id = normalize_uuid(profile_id)?;
        let session = {
            let mut sessions = self.authlib_sessions.lock().map_err(|_| "认证会话锁异常")?;
            let pending = sessions
                .get_mut(session_id)
                .ok_or("角色选择已取消或过期，请重新登录")?;
            if pending.deadline <= Instant::now() {
                sessions.remove(session_id);
                return Err("角色选择已过期，请重新登录".into());
            }
            if pending.in_flight {
                return Err("正在确认角色，请勿重复提交".into());
            }
            if !pending.profiles.iter().any(|p| p.id == profile_id) {
                return Err("所选角色不属于此账号".into());
            }
            pending.in_flight = true;
            pending.clone()
        };
        let profile = session
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or("所选角色不属于此账号")?;
        let result = self
            .authlib_selected_record(
                &session.server,
                &session.access_token,
                &session.client_token,
                profile,
            )
            .await;
        match result {
            Ok((record, profile)) => {
                let mut sessions = self.authlib_sessions.lock().map_err(|_| "认证会话锁异常")?;
                if session.cancelled.load(Ordering::SeqCst) || !sessions.contains_key(session_id) {
                    return Err("角色选择已取消".into());
                }
                let account = match self.commit_login(&session.ticket, &record, &profile, commit) {
                    Ok(account) => account,
                    Err(error) => {
                        if let Some(pending) = sessions.get_mut(session_id) {
                            pending.in_flight = false;
                        }
                        return Err(error);
                    }
                };
                sessions.remove(session_id);
                Ok(account)
            }
            Err(error) => {
                if let Some(pending) = self
                    .authlib_sessions
                    .lock()
                    .map_err(|_| "认证会话锁异常")?
                    .get_mut(session_id)
                {
                    pending.in_flight = false;
                }
                Err(error)
            }
        }
    }

    async fn authlib_selected_record(
        &self,
        server: &str,
        access_token: &str,
        client_token: &str,
        profile: &AuthlibProfile,
    ) -> Result<(CredentialRecord, PlayerProfile), String> {
        let response = self.transport.send(AuthRequest::json("POST",format!("{server}authserver/refresh"),json!({"accessToken":access_token,"clientToken":client_token,"selectedProfile":profile,"requestUser":true}))).await?;
        if response.status != 200 {
            return Err(authlib_error(response.status));
        }
        check_client_token(&response.body, client_token)?;
        let selected = parse_authlib_profile(&response.body["selectedProfile"])?;
        if selected.id != profile.id {
            return Err("认证服务返回了不同角色，已停止登录".into());
        }
        self.authlib_record(
            server,
            string_field(&response.body, "accessToken")?,
            client_token.into(),
            selected,
        )
        .await
    }

    async fn authlib_record(
        &self,
        server: &str,
        access_token: String,
        client_token: String,
        selected: AuthlibProfile,
    ) -> Result<(CredentialRecord, PlayerProfile), String> {
        use sha2::{Digest, Sha256};
        let record = CredentialRecord {
            account_id: format!(
                "authlib-{:x}",
                Sha256::digest(format!("{server}|{}", selected.id).as_bytes())
            ),
            account_type: "authlib".into(),
            username: selected.name,
            uuid: selected.id,
            expires_at: None,
            access_token,
            refresh_token: None,
            microsoft_client_id: None,
            xuid: None,
            authlib_server: Some(server.into()),
            client_token: Some(client_token),
        };
        // Texture availability is optional. An authenticated account must remain usable when its texture server is unavailable.
        let profile = self
            .authlib_profile(&record)
            .await
            .unwrap_or_else(|_| PlayerProfile {
                id: record.uuid.clone(),
                name: record.username.clone(),
                ..Default::default()
            });
        Ok((record, profile))
    }

    // A paused launch keeps its token stable through spawn. Only refreshes of
    // that account must wait. The guard and any waiters keep its lock alive.
    fn refresh_lock(&self, account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.refresh_locks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(lock) = locks.get(account_id).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() != 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(account_id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    #[cfg(test)]
    pub async fn refresh_account(&self, account_id: &str) -> Result<AuthenticatedAccount, String> {
        self.refresh_account_with_generation(account_id, None, |_: &AuthenticatedAccount| Ok(())).await
    }

    pub(crate) async fn refresh_account_with_generation(
        &self,
        account_id: &str,
        generation: Option<&AccountGeneration>,
        commit: impl LoginCommit,
    ) -> Result<AuthenticatedAccount, String> {
        let _guard = self.refresh_lock(account_id).lock_owned().await;
        let (record, generation) = self.record_snapshot(account_id, generation)?;
        let (_, account) = self.refresh_record(record, &generation, commit).await?;
        Ok(account)
    }

    pub(crate) async fn game_credentials(
        &self,
        account_id: &str,
        commit: impl LoginCommit,
    ) -> Result<GameCredentials, String> {
        self.game_credentials_until_cancelled(account_id, commit, Default::default()).await.map(|(game, _)| game)
    }

    /// Only the lock wait and read-only calls may be interrupted. Once a
    /// refresh starts it must run through saving the replacement credentials.
    pub(crate) async fn game_credentials_until_cancelled(
        &self,
        account_id: &str,
        commit: impl LoginCommit,
        cancellation: crate::downloads::TaskCancellation,
    ) -> Result<(GameCredentials, tokio::sync::OwnedMutexGuard<()>), String> {
        // A refresh may invalidate the previous token before the new one is saved.
        // Launch keeps this guard until Java has consumed its command line.
        let guard = cancellation.clone().during(self.refresh_lock(account_id).lock_owned()).await?;
        let (mut record, generation) = self.record_snapshot(account_id, None)?;
        // Reading the record can block long after the refresh lock was acquired.
        cancellation.check()?;
        if record.account_type == "microsoft" {
            if record.expires_at.unwrap_or(0) <= chrono::Utc::now().timestamp() + 120 {
                record = self.refresh_record(record, &generation, commit).await?.0;
            } else {
                // A still-dated token can have been revoked. Confirm with the official profile endpoint before launch.
                let request = AuthRequest::api("GET", "/minecraft/profile", &record.access_token);
                let response = cancellation.clone().during(self.transport.send(request)).await??;
                if response.status == 401 || response.status == 403 {
                    cancellation.check()?;
                    record = self.refresh_record(record, &generation, commit).await?.0;
                } else if response.status != 200 {
                    return Err("无法验证账号会话，请检查网络或重新登录".into());
                } else {
                    let profile: PlayerProfile = serde_json::from_value(response.body)
                        .map_err(|_| "角色会话响应格式无效")?;
                    if normalize_uuid(&profile.id)? != record.uuid {
                        return Err("当前会话的角色与所选账号不一致，请重新登录".into());
                    }
                    if !profile.name.is_empty() && profile.name != record.username {
                        record.username = profile.name;
                    }
                }
            }
        } else if record.account_type == "authlib" {
            let request = AuthRequest::json(
                "POST",
                format!("{}authserver/validate", record.authlib_server.as_deref().ok_or("认证服务缺失")?),
                json!({"accessToken":record.access_token,"clientToken":record.client_token}),
            );
            let response = cancellation.clone().during(self.transport.send(request)).await??;
            if response.status == 401 || response.status == 403 {
                cancellation.check()?;
                record = self.refresh_record(record, &generation, commit).await?.0;
            } else if response.status != 200 && response.status != 204 {
                return Err("无法验证第三方会话，请检查网络后重新登录".into());
            }
        } else {
            return Err("凭据类型无效".into());
        }
        self.update_current_account(account_id, &generation, || {
            Ok((GameCredentials {
                access_token: record.access_token,
                username: record.username,
                uuid: record.uuid,
                account_type: record.account_type,
                xuid: record.xuid,
                client_id: record.microsoft_client_id,
                authlib_server: record.authlib_server,
                generation: generation.clone(),
            }, guard))
        })
    }

    /// Starts the game while the account `credentials` came from is still signed
    /// in. Preparing a launch takes a while, and a removal in the meantime must
    /// not end with that account's token on a new process's command line.
    pub(crate) fn start_signed_in<T>(
        &self,
        account_id: &str,
        credentials: &GameCredentials,
        start: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.update_current_account(account_id, &credentials.generation, start)
    }

    async fn refresh_record(
        &self,
        record: CredentialRecord,
        generation: &AccountGeneration,
        commit: impl LoginCommit,
    ) -> Result<(CredentialRecord, AuthenticatedAccount), String> {
        let (mut next, profile) = if record.account_type == "microsoft" {
            let client_id = record
                .microsoft_client_id
                .as_deref()
                .ok_or(CLIENT_MISSING)?;
            let old_refresh = record
                .refresh_token
                .as_deref()
                .ok_or("没有刷新令牌，请重新登录")?;
            let response = self
                .transport
                .send(AuthRequest::form(
                    TOKEN_URL,
                    &[
                        ("client_id", client_id),
                        ("grant_type", "refresh_token"),
                        ("refresh_token", old_refresh),
                        ("scope", SCOPE),
                    ],
                ))
                .await?;
            if response.status != 200 {
                return Err(oauth_error(&response.body));
            }
            let token = parse_microsoft_token(&response.body, Some(old_refresh))?;
            if token.refresh_token != old_refresh {
                // Microsoft may already have invalidated the old refresh token.
                // Keep the rotated one before the exchange steps can fail.
                let rotated_refresh = token.refresh_token.clone();
                let rotated = CredentialRecord {
                    refresh_token: Some(rotated_refresh),
                    ..record.clone()
                };
                if let Ok(_guard) = self.current_account_guard(&rotated.account_id, generation) {
                    self.save_record_unlocked(&rotated)?;
                }
            }
            self.exchange_microsoft(client_id, token).await?
        } else if record.account_type == "authlib" {
            let server = record.authlib_server.as_deref().ok_or("认证服务缺失")?;
            let client_token = record
                .client_token
                .as_deref()
                .ok_or("第三方会话缺少 clientToken，请重新登录")?;
            let response = self.transport.send(AuthRequest::json("POST",format!("{server}authserver/refresh"),json!({"accessToken":record.access_token,"clientToken":client_token,"requestUser":true}))).await?;
            if response.status != 200 {
                return Err(authlib_error(response.status));
            }
            check_client_token(&response.body, client_token)?;
            let selected = parse_authlib_profile(&response.body["selectedProfile"])?;
            if selected.id != record.uuid {
                return Err("刷新后的第三方角色与原账号不一致，请重新登录".into());
            }
            let mut next = record.clone();
            next.access_token = string_field(&response.body, "accessToken")?;
            next.username = selected.name;
            let profile = self.authlib_profile(&next).await.unwrap_or_else(|_| PlayerProfile {
                id: next.uuid.clone(),
                name: next.username.clone(),
                ..Default::default()
            });
            (next, profile)
        } else {
            return Err("此账号不支持刷新".into());
        };
        if next.uuid != record.uuid {
            return Err("刷新后的账号身份与原账号不一致，已拒绝替换".into());
        }
        next.account_id = record.account_id;
        let mut guard = self.current_account_guard(&next.account_id, generation)?;
        let account = self.save_account(&mut guard, &next, &profile, commit)?;
        Ok((next, account))
    }

    pub(crate) async fn get_profile(
        &self,
        account_id: &str,
        commit: impl LoginCommit,
    ) -> Result<PlayerProfile, String> {
        self.game_credentials(account_id, commit).await?;
        self.profile_for(&self.load_record(account_id)?).await
    }
    /// Safe metadata refresh after an appearance change; avoids an unnecessary forced OAuth refresh.
    pub(crate) async fn account_info(
        &self,
        account_id: &str,
        commit: impl LoginCommit,
    ) -> Result<AuthenticatedAccount, String> {
        let profile = self.get_profile(account_id, commit).await?;
        Ok(account_dto(&self.load_record(account_id)?, &profile))
    }
    async fn profile_for(&self, record: &CredentialRecord) -> Result<PlayerProfile, String> {
        if record.account_type == "microsoft" {
            self.minecraft_profile(&record.access_token).await
        } else {
            self.authlib_profile(record).await
        }
    }
    async fn authlib_profile(&self, record: &CredentialRecord) -> Result<PlayerProfile, String> {
        let server = record
            .authlib_server
            .as_deref()
            .ok_or("第三方服务地址缺失")?;
        let response = self
            .transport
            .send(AuthRequest {
                method: "GET",
                url: format!(
                    "{server}sessionserver/session/minecraft/profile/{}",
                    record.uuid
                ),
                body: RequestBody::Empty,
                bearer: None,
            })
            .await?;
        if response.status != 200 {
            return Err("无法获取第三方角色皮肤".into());
        }
        parse_texture_profile(&response.body, &record.uuid, &record.username)
    }

    pub(crate) async fn upload_skin(
        &self,
        account_id: &str,
        png: &[u8],
        model: &str,
        commit: impl LoginCommit,
    ) -> Result<PlayerProfile, String> {
        validate_skin_png(png, model)?;
        let credentials = self.game_credentials(account_id, commit).await?;
        if credentials.account_type != "microsoft" {
            return Err(
                "此上传入口只适用于 Microsoft 正版账号；第三方皮肤请到对应认证服务管理".into(),
            );
        }
        let boundary = format!("VoxelightLauncher{}", uuid::Uuid::new_v4().simple());
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{model}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n").into_bytes();
        body.extend_from_slice(png);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let response = self
            .transport
            .send(AuthRequest {
                method: "POST",
                url: format!("{MC_API}/minecraft/profile/skins"),
                body: RequestBody::Bytes(body, format!("multipart/form-data; boundary={boundary}")),
                bearer: Some(credentials.access_token),
            })
            .await?;
        if response.status != 200 && response.status != 204 {
            return Err("正版皮肤上传失败，请确认 PNG、模型与账号权限后重试".into());
        }
        self.profile_for(&self.load_record(account_id)?).await
    }
    pub(crate) async fn reset_skin(
        &self,
        account_id: &str,
        commit: impl LoginCommit,
    ) -> Result<PlayerProfile, String> {
        self.change_profile(
            account_id,
            "DELETE",
            "/minecraft/profile/skins/active",
            None,
            commit,
        )
        .await
    }
    pub(crate) async fn select_cape(
        &self,
        account_id: &str,
        cape_id: Option<&str>,
        commit: impl LoginCommit,
    ) -> Result<PlayerProfile, String> {
        let path = "/minecraft/profile/capes/active";
        let value = if let Some(id) = cape_id {
            normalize_uuid(id)?;
            Some(json!({"capeId":id}))
        } else {
            None
        };
        self.change_profile(
            account_id,
            if value.is_some() { "PUT" } else { "DELETE" },
            path,
            value,
            commit,
        )
        .await
    }
    async fn change_profile(
        &self,
        account_id: &str,
        method: &'static str,
        path: &str,
        body: Option<Value>,
        commit: impl LoginCommit,
    ) -> Result<PlayerProfile, String> {
        let credentials = self.game_credentials(account_id, commit).await?;
        if credentials.account_type != "microsoft" {
            return Err("此操作只适用于 Microsoft 正版账号".into());
        }
        let mut request = AuthRequest::api(method, path, &credentials.access_token);
        if let Some(body) = body {
            request.body = RequestBody::Json(body);
        }
        let response = self.transport.send(request).await?;
        if response.status != 200 && response.status != 204 {
            return Err("皮肤或披风操作失败，请确认该账号拥有对应内容并重新授权".into());
        }
        self.profile_for(&self.load_record(account_id)?).await
    }

    #[cfg(test)]
    pub fn remove_credentials(&self, account_id: &str) -> Result<(), String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        self.secrets.remove(&format!("account:{account_id}"))?;
        guard.generations.remove(account_id);
        Ok(())
    }

    /// Factory reset of every account credential. `commit_reset` runs under
    /// the credential lock, so no login can commit between the accounts it
    /// reads and the durable revision it writes. It returns the ids it queued
    /// in `pending_credential_removals`. Every session is then invalidated and
    /// the ids are blocked before any token is deleted, so work that started
    /// before the reset cannot write a token back. A token that cannot be
    /// deleted stays queued for `recover_credential_removals`.
    pub(crate) fn reset_all_credentials<T>(
        &self,
        commit_reset: impl FnOnce() -> Result<(T, BTreeSet<String>), String>,
    ) -> Result<T, String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        let folder_lock = self.secrets.mutation_lock();
        let folder_guard = match &folder_lock {
            Some(lock) => Some(lock.lock().map_err(|_| "凭据更新锁异常".to_owned())?),
            None => None,
        };
        let committed = commit_reset();
        drop(folder_guard);
        let (value, queued) = committed?;
        guard.generations.clear();
        guard.epoch += 1;
        guard.pending_removals.extend(queued.iter().cloned());
        let mut failed = false;
        for id in &queued {
            failed |= self.secrets.remove(&format!("account:{id}")).is_err();
        }
        // The epoch already refuses their commits. A commit takes the session
        // lock first, so these locks are taken only without the credential lock.
        drop(guard);
        self.end_login_sessions();
        if failed {
            return Err(crate::errors::CREDENTIAL_CLEANUP_PENDING.into());
        }
        Ok(value)
    }

    /// Signs a fixture account in through the real login commit and returns
    /// its session generation.
    #[cfg(test)]
    pub(crate) fn sign_in_fixture(
        &self,
        state: &crate::state::LauncherState,
        account_id: &str,
    ) -> Result<AccountGeneration, String> {
        let record = CredentialRecord {
            account_id: account_id.into(),
            account_type: "microsoft".into(),
            username: "FixturePlayer".into(),
            uuid: uuid::Uuid::new_v4().simple().to_string(),
            expires_at: None,
            access_token: format!("fixture-token-{account_id}"),
            refresh_token: Some("fixture-refresh".into()),
            microsoft_client_id: None,
            xuid: None,
            authlib_server: None,
            client_token: None,
        };
        self.commit_login(
            &self.login_ticket(None)?,
            &record,
            &PlayerProfile::default(),
            SaveLogin(state),
        )?;
        self.account_generation(account_id)
    }

    /// Metadata is removed and the cleanup ID is committed before the credential
    /// is touched. The queued ID survives a crash or a temporarily locked file.
    pub(crate) fn remove_account_transaction<T>(
        &self,
        account_id: &str,
        commit_removal: impl FnOnce() -> Result<T, String>,
        clear_pending: impl FnOnce() -> Result<(), String>,
    ) -> Result<T, String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        let value = commit_removal()?;
        guard.generations.remove(account_id);
        guard.pending_removals.insert(account_id.to_owned());
        self.secrets
            .remove(&format!("account:{account_id}"))
            .map_err(|_| crate::errors::CREDENTIAL_CLEANUP_PENDING)?;
        clear_pending().map_err(|_| crate::errors::CREDENTIAL_CLEANUP_PENDING)?;
        guard.pending_removals.remove(account_id);
        Ok(value)
    }

    /// Before exposing the AuthService, block every unresolved cleanup ID
    /// until deletion commits, so a failed retry does not reactivate it.
    pub(crate) fn recover_credential_removals(
        &self,
        state: &crate::state::LauncherState,
    ) -> Result<(), String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        let snapshot = state.snapshot()?;
        let mut clear = Vec::new();
        for id in &snapshot.pending_credential_removals {
            if snapshot.accounts.iter().any(|account| account.id == *id) {
                // A profile present in the same durable revision wins over an
                // inconsistent stale cleanup marker. Keep its credential.
                guard.pending_removals.remove(id);
                clear.push(id);
                continue;
            }
            guard.pending_removals.insert(id.clone());
            guard.generations.remove(id);
            if self.secrets.remove(&format!("account:{id}")).is_ok() {
                clear.push(id);
            }
        }
        if !clear.is_empty() {
            state.update(|data| {
                for id in &clear {
                    data.pending_credential_removals.remove(*id);
                }
                Ok(())
            })?;
            for id in clear {
                guard.pending_removals.remove(id);
            }
        }
        if guard.pending_removals.is_empty() {
            Ok(())
        } else {
            Err(crate::errors::CREDENTIAL_CLEANUP_PENDING.into())
        }
    }

    pub(crate) fn account_generation(&self, id: &str) -> Result<AccountGeneration, String> {
        self.record_snapshot(id, None)
            .map(|(_, generation)| generation)
    }

    fn record_snapshot(
        &self,
        id: &str,
        expected: Option<&AccountGeneration>,
    ) -> Result<(CredentialRecord, AccountGeneration), String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        if guard.pending_removals.contains(id)
            || expected.is_some_and(|ticket| !guard.has_generation(id, ticket))
        {
            return Err(crate::errors::ACCOUNT_SESSION_CHANGED.into());
        }
        Ok((self.read_record_unlocked(id)?, guard.generation(id)))
    }

    pub(crate) fn update_current_account<T>(
        &self,
        id: &str,
        generation: &AccountGeneration,
        update: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let _guard = self.current_account_guard(id, generation)?;
        update()
    }

    fn current_account_guard(
        &self,
        id: &str,
        generation: &AccountGeneration,
    ) -> Result<std::sync::MutexGuard<'_, CredentialState>, String> {
        let guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        if guard.pending_removals.contains(id) || !guard.has_generation(id, generation) {
            return Err(crate::errors::ACCOUNT_SESSION_CHANGED.into());
        }
        Ok(guard)
    }

    fn commit_login(
        &self,
        ticket: &LoginTicket,
        record: &CredentialRecord,
        profile: &PlayerProfile,
        commit: impl LoginCommit,
    ) -> Result<AuthenticatedAccount, String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        if !guard.allows(ticket) {
            return Err(LOGIN_CANCELLED.into());
        }
        let account = self.save_account(&mut guard, record, profile, commit)?;
        guard.pending_removals.remove(&record.account_id);
        guard
            .generations
            .insert(record.account_id.clone(), AccountGeneration(Arc::new(())));
        Ok(account)
    }

    fn save_account(
        &self,
        guard: &mut CredentialState,
        record: &CredentialRecord,
        profile: &PlayerProfile,
        commit: impl LoginCommit,
    ) -> Result<AuthenticatedAccount, String> {
        let account = account_dto(record, profile);
        let key = format!("account:{}", record.account_id);
        // The stored form, never decrypted here: a record that this Windows
        // user cannot read is exactly what signing in again has to replace.
        let previous = self.secrets.stored(&key)?;
        if previous.is_none() {
            commit.reserve(&record.account_id)?;
        }
        self.save_record_unlocked(record)?;
        // A failed state write restores the prior credentials under the same lock.
        if let Err(error) = commit.commit(&account) {
            let restored = if let Some(previous) = previous {
                self.secrets.restore(&key, &previous)
            } else {
                self.secrets.remove(&key)
            };
            if restored.is_err() {
                guard.generations.remove(&record.account_id);
                guard.pending_removals.insert(record.account_id.clone());
                return Err(crate::errors::CREDENTIAL_RECOVERY_FAILED.into());
            }
            return Err(error);
        }
        Ok(account)
    }

    #[cfg(test)]
    fn save_record(&self, record: &CredentialRecord) -> Result<(), String> {
        let mut guard = self
            .secret_mutation_lock
            .lock()
            .map_err(|_| "凭据更新锁异常")?;
        self.save_record_unlocked(record)?;
        guard
            .generations
            .insert(record.account_id.clone(), AccountGeneration(Arc::new(())));
        Ok(())
    }
    fn save_record_unlocked(&self, record: &CredentialRecord) -> Result<(), String> {
        self.secrets.set(
            &format!("account:{}", record.account_id),
            &serde_json::to_string(record).map_err(|_| "无法编码账号凭据")?,
        )
    }
    fn load_record(&self, account_id: &str) -> Result<CredentialRecord, String> {
        self.record_snapshot(account_id, None)
            .map(|(record, _)| record)
    }

    /// Lets log redaction recognize the tokens of earlier sessions: a game log
    /// outlives the launcher run that started the game.
    pub(crate) fn register_saved_tokens(&self, accounts: &[crate::models::Account]) {
        for account in accounts.iter().filter(|account| account.account_type != "offline") {
            if let Ok(record) = self.load_record(&account.id) {
                crate::redaction::register_launch_credentials(&record.access_token, &account.uuid);
            }
        }
    }

    fn read_record_unlocked(&self, account_id: &str) -> Result<CredentialRecord, String> {
        let encoded = self
            .secrets
            .get(&format!("account:{account_id}"))?
            .ok_or("没有此账号的系统加密凭据，请重新登录")?;
        let record: CredentialRecord =
            serde_json::from_str(&encoded).map_err(|_| "加密凭据损坏，请重新登录")?;
        if record.account_id != account_id {
            return Err("账号凭据标识不匹配".into());
        }
        Ok(record)
    }
}

fn waiting(status: &str, seconds: u64) -> DevicePoll {
    DevicePoll {
        status: status.into(),
        retry_after_seconds: seconds.max(1),
        account: None,
    }
}
fn string_field(value: &Value, field: &str) -> Result<String, String> {
    value[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("认证响应缺少必要字段 {field}"))
}
fn validate_https(value: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "认证服务网址无效")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("认证服务必须使用不含用户名、密码或片段的 HTTPS 网址".into());
    }
    Ok(url)
}
pub fn normalize_authlib_server(value: &str) -> Result<String, String> {
    let mut url = validate_https(value.trim())?;
    if url.query().is_some() {
        return Err("请填写第三方认证 API 根地址，不要包含查询参数".into());
    }
    let path = format!("{}/", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url.to_string())
}
fn normalize_uuid(id: &str) -> Result<String, String> {
    uuid::Uuid::parse_str(id)
        .map(|id| id.simple().to_string())
        .map_err(|_| "角色 UUID 格式无效".into())
}
fn parse_microsoft_token(
    value: &Value,
    previous_refresh: Option<&str>,
) -> Result<MicrosoftToken, String> {
    let lifetime = value["expires_in"]
        .as_u64()
        .filter(|v| *v > 0 && *v <= 86400)
        .ok_or("Microsoft 授权有效期无效")?;
    Ok(MicrosoftToken {
        access_token: string_field(value, "access_token")?,
        refresh_token: value["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(previous_refresh)
            .ok_or("Microsoft 没有颁发刷新令牌，请重新授权 offline_access 权限")?
            .into(),
        expires_at: Instant::now() + Duration::from_secs(lifetime),
    })
}
fn oauth_error(value: &Value) -> String {
    match value["error"].as_str().unwrap_or("") {
        "authorization_declined" | "access_denied" => "用户拒绝了授权，登录已结束".into(),
        "expired_token" | "bad_verification_code" => "设备代码已过期或无效，请重新开始登录".into(),
        "invalid_grant" | "interaction_required" => GRANT_EXPIRED.into(),
        "invalid_client" | "unauthorized_client" | "invalid_scope" => CLIENT_REJECTED.into(),
        _ => "Microsoft 授权失败，请检查应用配置与网络后重试".into(),
    }
}
fn minecraft_login_error(status: u16, body: &Value) -> String {
    if status == 403
        && body["errorMessage"]
            .as_str()
            .is_some_and(|message| message.contains("Invalid app registration"))
    {
        APP_NOT_APPROVED.into()
    } else if status == 429 {
        AUTH_RATE_LIMITED.into()
    } else {
        MC_EXCHANGE_FAILED.into()
    }
}
fn xsts_error(value: &Value) -> String {
    match value["XErr"].as_u64() {
        Some(2148916233) => XBOX_PROFILE_MISSING.into(),
        Some(2148916235) => XBOX_REGION_UNSUPPORTED.into(),
        Some(2148916236 | 2148916237) => XBOX_AGE_CHECK.into(),
        Some(2148916238) => XBOX_FAMILY_REQUIRED.into(),
        _ => XBOX_FAILED.into(),
    }
}
fn authlib_error(status: u16) -> String {
    match status {
        401 | 403 => "第三方认证失败，用户名、密码或会话可能无效，请重新登录".into(),
        429 => AUTH_RATE_LIMITED.into(),
        _ => format!("第三方认证服务请求失败（HTTP {status}），请检查 API 根地址或稍后重试"),
    }
}
fn parse_authlib_profile(value: &Value) -> Result<AuthlibProfile, String> {
    let name = string_field(value, "name")?;
    if name.len() > 128 || name.chars().any(char::is_control) {
        return Err("第三方角色名称无效".into());
    }
    Ok(AuthlibProfile {
        id: normalize_uuid(&string_field(value, "id")?)?,
        name,
    })
}
fn check_client_token(value: &Value, expected: &str) -> Result<(), String> {
    if value["clientToken"].as_str() != Some(expected) {
        return Err("第三方服务返回的 clientToken 与请求不匹配，已拒绝登录".into());
    }
    Ok(())
}
fn account_dto(record: &CredentialRecord, profile: &PlayerProfile) -> AuthenticatedAccount {
    let active = profile
        .skins
        .iter()
        .find(|skin| skin.state.eq_ignore_ascii_case("ACTIVE"))
        .or(profile.skins.first());
    AuthenticatedAccount {
        id: record.account_id.clone(),
        username: if profile.name.is_empty() {
            record.username.clone()
        } else {
            profile.name.clone()
        },
        uuid: record.uuid.clone(),
        account_type: record.account_type.clone(),
        expires_at: record.expires_at,
        skin_url: active.map(|skin| skin.url.clone()),
        skin_model: active.map(|skin| {
            if skin
                .variant
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case("slim"))
            {
                "slim".into()
            } else {
                "classic".into()
            }
        }),
        authlib_server: record.authlib_server.clone(),
    }
}
fn sanitize_textures(profile: &mut PlayerProfile) {
    profile.skins.retain_mut(|skin| {
        skin.url = upgrade_texture_url(&skin.url);
        validate_https(&skin.url).is_ok()
    });
    profile.capes.retain_mut(|cape| {
        cape.url = upgrade_texture_url(&cape.url);
        validate_https(&cape.url).is_ok()
    });
}
fn upgrade_texture_url(url: &str) -> String {
    if url.starts_with("http://textures.minecraft.net/") {
        format!("https://{}", &url[7..])
    } else {
        url.into()
    }
}
fn parse_texture_profile(value: &Value, uuid: &str, name: &str) -> Result<PlayerProfile, String> {
    let id = normalize_uuid(&string_field(value, "id")?)?;
    if id != uuid {
        return Err("第三方皮肤响应中的角色身份不匹配".into());
    }
    let mut profile = PlayerProfile {
        id,
        name: value["name"].as_str().unwrap_or(name).into(),
        ..Default::default()
    };
    if let Some(property) = value["properties"].as_array().and_then(|items| {
        items
            .iter()
            .find(|p| p["name"].as_str() == Some("textures"))
    }) {
        let decoded = decode_base64(&string_field(property, "value")?)?;
        let textures: Value =
            serde_json::from_slice(&decoded).map_err(|_| "第三方皮肤属性 JSON 无效")?;
        if let Some(url) = textures
            .pointer("/textures/SKIN/url")
            .and_then(Value::as_str)
        {
            profile.skins.push(ProfileSkin {
                id: String::new(),
                state: "ACTIVE".into(),
                url: url.into(),
                variant: textures
                    .pointer("/textures/SKIN/metadata/model")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
        if let Some(url) = textures
            .pointer("/textures/CAPE/url")
            .and_then(Value::as_str)
        {
            profile.capes.push(ProfileCape {
                id: String::new(),
                state: "ACTIVE".into(),
                url: url.into(),
                alias: None,
            });
        }
    }
    sanitize_textures(&mut profile);
    Ok(profile)
}
fn decode_base64(value: &str) -> Result<Vec<u8>, String> {
    if value.len() > 512 * 1024 || value.len() % 4 == 1 {
        return Err("皮肤属性编码无效".into());
    }
    let mut output = Vec::with_capacity(value.len() * 3 / 4);
    let mut bits = 0u32;
    let mut count = 0;
    let mut padding = false;
    for byte in value.bytes() {
        if byte == b'=' {
            padding = true;
            continue;
        }
        if padding {
            return Err("皮肤属性 Base64 填充无效".into());
        }
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("皮肤属性 Base64 无效".into()),
        };
        bits = (bits << 6) | digit as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            output.push((bits >> count) as u8);
        }
    }
    Ok(output)
}
fn validate_skin_png(png: &[u8], model: &str) -> Result<(), String> {
    if !matches!(model, "classic" | "slim") {
        return Err("皮肤模型必须是 classic 或 slim".into());
    }
    if png.len() < 33
        || png.len() > 1024 * 1024
        || &png[..8] != b"\x89PNG\r\n\x1a\n"
        || &png[12..16] != b"IHDR"
    {
        return Err("请选择有效且不超过 1 MB 的 PNG 皮肤".into());
    }
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    if width != 64 || !matches!(height, 32 | 64) {
        return Err("正版皮肤上传要求 64×64 或 64×32 PNG（高清贴图仅供本地预览）".into());
    }
    if height == 32 && model == "slim" {
        return Err("64×32 旧版皮肤仅支持 classic 模型".into());
    }
    Ok(())
}

pub(crate) fn remember(state: &LauncherState, value: &AuthenticatedAccount) -> Result<(), String> {
    state.update(|data| {
        data.pending_credential_removals.remove(&value.id);
        let previous = data.accounts.iter().position(|account| {
            account.id == value.id
                || account.uuid == value.uuid
                    && account.account_type == value.account_type
                    && account.authlib_server == value.authlib_server
        });
        let selected = previous
            .and_then(|i| data.accounts.get(i))
            .is_some_and(|a| a.is_selected)
            || data.accounts.is_empty();
        let account = Account {
            id: value.id.clone(),
            username: value.username.clone(),
            uuid: value.uuid.clone(),
            account_type: value.account_type.clone(),
            is_selected: selected,
            expires_at: value.expires_at,
            skin_url: value.skin_url.clone(),
            skin_model: value.skin_model.clone(),
            authlib_server: value.authlib_server.clone(),
        };
        if let Some(i) = previous {
            data.accounts[i] = account;
        } else {
            for account in &mut data.accounts {
                account.is_selected = false;
            }
            let mut account = account;
            account.is_selected = true;
            data.accounts.push(account);
        }
        Ok(())
    })
}

/// Saves a finished sign-in to the profile. Until the account itself is saved,
/// its id waits in `pending_credential_removals`: a crash in between leaves a
/// token that startup recovery deletes, and `remember` clears the entry in the
/// same revision that adds the account.
pub(crate) struct SaveLogin<'a>(pub(crate) &'a LauncherState);

impl crate::auth::LoginCommit for SaveLogin<'_> {
    fn reserve(&self, account_id: &str) -> Result<(), String> {
        self.0.update(|data| {
            if !data.accounts.iter().any(|account| account.id == account_id) {
                data.pending_credential_removals.insert(account_id.to_owned());
            }
            Ok(())
        })
    }

    fn commit(self, account: &AuthenticatedAccount) -> Result<(), String> {
        remember(self.0, account)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SaveRefresh<'a>(pub(crate) &'a LauncherState, pub(crate) Option<&'a tauri::AppHandle>);

impl crate::auth::LoginCommit for SaveRefresh<'_> {
    fn commit(self, account: &AuthenticatedAccount) -> Result<(), String> {
        remember_existing(self.0, account)?;
        // A manual refresh already reloads the account list.
        if let Some(app) = self.1 {
            let _ = app.emit("launcher://accounts-changed", &account.id);
        }
        Ok(())
    }
}

pub(crate) fn remember_existing(state: &LauncherState, value: &AuthenticatedAccount) -> Result<(), String> {
    state.update(|data| {
        let account = data
            .accounts
            .iter_mut()
            .find(|account| {
                account.id == value.id
                    && account.uuid == value.uuid
                    && account.account_type == value.account_type
                    && account.authlib_server == value.authlib_server
            })
            .ok_or(crate::errors::ACCOUNT_SESSION_CHANGED)?;
        account.username = value.username.clone();
        account.expires_at = value.expires_at;
        account.skin_model.clone_from(&value.skin_model);
        account.skin_url.clone_from(&value.skin_url);
        Ok(())
    })
}

#[cfg(test)]
mod tests;
