//! Native authentication; only safe account/profile DTOs cross IPC.
//! Protocol sources: Microsoft Learn device-code and Xbox website sign-in documentation;
//! authlib-injector's Yggdrasil server/launcher specifications. No borrowed application IDs.
pub use crate::auth_dto::*;
use crate::secrets::{SecretBackend, SecretStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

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
pub const CLIENT_MISSING: &str = "请先在设置中填写你自己合法注册的 Microsoft 应用 Client ID，并为个人 Microsoft 账号开启公共客户端/设备代码流；Minecraft/Xbox 服务可能还要求应用准入。不能使用其它启动器的 Client ID。";
pub const CLIENT_REJECTED: &str =
    "Microsoft 应用配置被拒绝，请开启公共客户端流并支持个人 Microsoft 账号，再重试登录。";
pub const APP_NOT_APPROVED: &str = "Microsoft 账号已登录成功，但此应用尚未通过 Mojang 的 Minecraft API 审核。请完成应用审核或使用已获准的 Client ID。";
pub const AUTH_RATE_LIMITED: &str = "认证请求过于频繁，请稍后重试。";
pub const GAME_NOT_OWNED: &str = "此账号没有可验证的 Minecraft Java 所有权，请检查购买记录或有效的 Game Pass 权限";
pub const GRANT_EXPIRED: &str = "登录授权已失效或需要重新确认，请重新登录";
pub const XBOX_PROFILE_MISSING: &str = "此 Microsoft 账号尚未建立 Xbox 档案，请先访问 Xbox 官网完成创建";
pub const XBOX_REGION_UNSUPPORTED: &str = "该地区的 Xbox Live 服务不可用";
pub const XBOX_AGE_CHECK: &str = "Xbox 要求完成年龄或成人身份验证，请到 Xbox 官网处理";
pub const XBOX_FAMILY_REQUIRED: &str = "此儿童账号需要加入 Microsoft 家庭并获得监护人许可";
pub const MC_EXCHANGE_FAILED: &str =
    "Minecraft 令牌交换失败，请检查应用的 Minecraft 服务准入与账号权限";
pub const XBOX_FAILED: &str =
    "Xbox Live 认证失败，请检查账号档案、账号限制和应用的 Xbox/Minecraft 访问权限。";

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

/// Internal ticket preventing work started by a previous login from updating a
/// replacement session that happens to have the same public account ID.
#[derive(Clone)]
pub(crate) struct AccountGeneration(Arc<()>);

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
        state: &crate::storage::LauncherState,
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
            crate::auth_commands::SaveLogin(state),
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
        state: &crate::storage::LauncherState,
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
                crate::processes::register_launch_credentials(&record.access_token, &account.uuid);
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

#[cfg(test)]
mod tests {
    use super::*;
    type Step = Box<dyn FnOnce(AuthRequest) -> Result<AuthResponse, String> + Send>;
    #[derive(Default)]
    struct MemorySecrets {
        entries: Mutex<HashMap<String, String>>,
        on_get: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        fail_remove: AtomicBool,
    }
    impl SecretBackend for MemorySecrets {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if let Some(hook) = self.on_get.lock().unwrap().take() {
                hook();
            }
            Ok(self.entries.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.entries
                .lock()
                .unwrap()
                .insert(key.into(), value.into());
            Ok(())
        }
        fn stored(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.entries.lock().unwrap().get(key).cloned().map(String::into_bytes))
        }
        fn restore(&self, key: &str, stored: &[u8]) -> Result<(), String> {
            self.set(key, std::str::from_utf8(stored).unwrap())
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            if self.fail_remove.load(Ordering::Relaxed) {
                return Err("synthetic secret-store deletion failure".into());
            }
            self.entries.lock().unwrap().remove(key);
            Ok(())
        }
    }
    struct MockTransport {
        steps: Mutex<VecDeque<Step>>,
        calls: Mutex<Vec<String>>,
    }
    impl MockTransport {
        fn new(steps: Vec<Step>) -> Arc<Self> {
            Arc::new(Self {
                steps: Mutex::new(steps.into()),
                calls: Mutex::new(Vec::new()),
            })
        }
        fn done(&self) {
            assert!(
                self.steps.lock().unwrap().is_empty(),
                "protocol did not consume all expected responses"
            );
        }
    }
    impl AuthTransport for MockTransport {
        fn send(
            &self,
            request: AuthRequest,
        ) -> Pin<Box<dyn Future<Output = Result<AuthResponse, String>> + Send + '_>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push(request.url.clone());
                let step = self
                    .steps
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected authentication request");
                step(request)
            })
        }
    }
    fn reply(url: &str, status: u16, body: Value) -> Step {
        let url = url.to_owned();
        Box::new(move |request| {
            assert_eq!(request.url, url);
            Ok(AuthResponse { status, body })
        })
    }
    fn json_request(request: &AuthRequest) -> &Value {
        let RequestBody::Json(body) = &request.body else {
            panic!("expected JSON body")
        };
        body
    }
    fn run<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Runtime::new().unwrap().block_on(future)
    }
    fn service(steps: Vec<Step>) -> (AuthService, Arc<MockTransport>, Arc<MemorySecrets>) {
        let transport = MockTransport::new(steps);
        let secrets = Arc::new(MemorySecrets::default());
        (
            AuthService::with_backends(transport.clone(), secrets.clone()),
            transport,
            secrets,
        )
    }

    fn account_transaction_state() -> crate::storage::LauncherState {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/account-probes")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&directory).unwrap();
        crate::storage::LauncherState::test_fixture(
            directory,
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        )
    }

    fn cleanup_account_transaction_state(state: crate::storage::LauncherState) {
        let directory = state.data_dir.clone();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn m06_failed_account_removal_keeps_both_profile_and_credentials() {
        let state = account_transaction_state();
        let (auth, _, _) = service(vec![]);
        let record = ms_record();
        let id = record.account_id.clone();
        auth.save_record(&record).unwrap();
        crate::auth_commands::remember(&state, &account_dto(&record, &PlayerProfile::default()))
            .unwrap();
        let state_path = state.data_dir.join("state.json");
        let preserved = state.data_dir.join("fixture-preserved-state.json");
        std::fs::rename(&state_path, &preserved).unwrap();
        std::fs::create_dir(&state_path).unwrap(); // A non-file fails the current-state check before writing or renaming.
        crate::commands::remove_account_inner(&state, &auth, id.clone()).unwrap_err();
        let still_registered = state
            .snapshot()
            .unwrap()
            .accounts
            .iter()
            .any(|account| account.id == id);
        let still_persisted = std::fs::read_to_string(&preserved).unwrap().contains(&id);
        let still_has_credentials = auth.load_record(&id).is_ok();
        eprintln!("M06_REMOVE: denied=true, in_memory_profile={still_registered}, preserved_disk_profile={still_persisted}, has_credentials={still_has_credentials}");
        cleanup_account_transaction_state(state);
        assert!(still_registered && still_persisted);
        assert!(
            still_has_credentials,
            "a failed removal must not revoke credentials"
        );
    }

    #[test]
    fn reset_all_credentials_ends_every_session_and_deletes_the_queued_tokens() {
        let (auth, _, secrets) = service(vec![]);
        let queued = ms_record();
        let unlisted = auth_record();
        auth.save_record(&queued).unwrap();
        auth.save_record(&unlisted).unwrap();
        let queued_generation = auth.account_generation(&queued.account_id).unwrap();
        let unlisted_generation = auth.account_generation(&unlisted.account_id).unwrap();
        let ids = BTreeSet::from([queued.account_id.clone()]);
        auth.reset_all_credentials(|| Ok(((), ids))).unwrap();
        assert_eq!(secrets.get(&format!("account:{}", queued.account_id)).unwrap(), None);
        for (id, generation) in [
            (&queued.account_id, &queued_generation),
            (&unlisted.account_id, &unlisted_generation),
        ] {
            assert_eq!(
                auth.update_current_account(id, generation, || Ok(())).unwrap_err(),
                crate::errors::ACCOUNT_SESSION_CHANGED,
                "{id}: no session started before the reset survives it"
            );
        }
    }

    #[test]
    fn reset_all_credentials_blocks_a_token_it_could_not_delete() {
        let (auth, _, secrets) = service(vec![]);
        let record = ms_record();
        let id = record.account_id.clone();
        auth.save_record(&record).unwrap();
        secrets.fail_remove.store(true, Ordering::Relaxed);
        let error = auth
            .reset_all_credentials(|| Ok(((), BTreeSet::from([id.clone()]))))
            .unwrap_err();
        assert_eq!(error, crate::errors::CREDENTIAL_CLEANUP_PENDING);
        assert!(secrets.get(&format!("account:{id}")).unwrap().is_some());
        assert_eq!(
            auth.load_record(&id).err().as_deref(),
            Some(crate::errors::ACCOUNT_SESSION_CHANGED),
            "a reset account's leftover token is never handed out again"
        );
    }

    #[test]
    fn reset_all_credentials_changes_nothing_when_its_commit_fails() {
        let (auth, _, secrets) = service(vec![]);
        let record = ms_record();
        let id = record.account_id.clone();
        auth.save_record(&record).unwrap();
        let generation = auth.account_generation(&id).unwrap();
        let error = auth
            .reset_all_credentials::<()>(|| Err("synthetic commit failure".into()))
            .unwrap_err();
        assert_eq!(error, "synthetic commit failure");
        assert!(secrets.get(&format!("account:{id}")).unwrap().is_some());
        auth.update_current_account(&id, &generation, || Ok(()))
            .expect("the session outlives a reset that did not commit");
        assert!(auth
            .load_record(&id)
            .is_ok_and(|kept| kept.access_token == record.access_token));
    }

    #[test]
    fn m06_pending_removal_survives_restart_and_retries_without_restoring_account() {
        let state = account_transaction_state();
        let (auth, _, secrets) = service(vec![]);
        let record = ms_record();
        let id = record.account_id.clone();
        let key = format!("account:{id}");
        auth.save_record(&record).unwrap();
        crate::auth_commands::remember(&state, &account_dto(&record, &PlayerProfile::default()))
            .unwrap();
        secrets.fail_remove.store(true, Ordering::Relaxed);

        let error = crate::commands::remove_account_inner(&state, &auth, id.clone()).unwrap_err();
        assert_eq!(error, crate::errors::CREDENTIAL_CLEANUP_PENDING);
        let disk_revision = std::fs::read_to_string(state.data_dir.join("state.json")).unwrap();
        let persisted = serde_json::from_str::<crate::models::Persisted>(&disk_revision).unwrap();
        assert!(persisted.accounts.is_empty());
        assert!(persisted.pending_credential_removals.contains(&id));
        assert!(!disk_revision.contains(&record.access_token));
        assert!(secrets.get(&key).unwrap().is_some());
        assert!(auth.load_record(&id).is_err());
        drop(auth);

        let restarted = AuthService::with_backends(MockTransport::new(vec![]), secrets.clone());
        assert_eq!(
            restarted.recover_credential_removals(&state).unwrap_err(),
            crate::errors::CREDENTIAL_CLEANUP_PENDING,
        );
        assert!(restarted.load_record(&id).is_err());
        secrets.fail_remove.store(false, Ordering::Relaxed);
        restarted.recover_credential_removals(&state).unwrap();
        restarted.recover_credential_removals(&state).unwrap();
        assert_eq!(secrets.get(&key).unwrap(), None);
        let updated = state.snapshot().unwrap();
        assert!(updated.accounts.is_empty() && updated.pending_credential_removals.is_empty());
        cleanup_account_transaction_state(state);
    }

    #[test]
    fn m06_completed_refresh_cannot_reinsert_logged_out_profile_during_final_profile_response() {
        run(async {
            let state = Arc::new(account_transaction_state());
            let owner = Arc::new(Mutex::new(None::<std::sync::Weak<AuthService>>));
            let final_owner = owner.clone();
            let final_state = state.clone();
            let record = ms_record();
            let id = record.account_id.clone();
            let final_id = id.clone();
            let token: Step = Box::new(|request| {
                assert_eq!(request.url, TOKEN_URL);
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"access_token":"test-msa-token","refresh_token":"rotated-synthetic-refresh","expires_in":3600}),
                })
            });
            let delayed_profile: Step = Box::new(move |request| {
                assert_eq!(request.url, format!("{MC_API}/minecraft/profile"));
                let auth = final_owner
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap();
                // Log out during the final profile fetch, before the guarded save.
                assert!(auth.load_record(&final_id).is_ok());
                crate::commands::remove_account_inner(&final_state, &auth, final_id.clone())
                    .unwrap();
                assert!(final_state.snapshot().unwrap().accounts.is_empty());
                assert!(auth.load_record(&final_id).is_err());
                Ok(AuthResponse {
                    status: 200,
                    body: profile_body(),
                })
            });
            let mut steps = vec![token];
            steps.extend(exchange_steps().into_iter().take(4));
            steps.push(delayed_profile);
            let transport = MockTransport::new(steps);
            let auth = Arc::new(AuthService::with_backends(
                transport.clone(),
                Arc::new(MemorySecrets::default()),
            ));
            *owner.lock().unwrap() = Some(Arc::downgrade(&auth));
            auth.save_record(&record).unwrap();
            crate::auth_commands::remember(
                &state,
                &account_dto(&record, &PlayerProfile::default()),
            )
            .unwrap();
            let refreshed = crate::auth_commands::refresh_account_inner(&state, &auth, &id).await;
            transport.done();
            let account_returned = refreshed.is_ok();
            let registered = state
                .snapshot()
                .unwrap()
                .accounts
                .iter()
                .any(|account| account.id == id);
            let persisted = std::fs::read_to_string(state.data_dir.join("state.json"))
                .unwrap()
                .contains(&id);
            let secret_restored = auth.load_record(&id).is_ok();
            eprintln!("M06_REFRESH: returned_account={account_returned}, in_memory_profile={registered}, disk_profile={persisted}, has_credentials={secret_restored}");
            cleanup_account_transaction_state(Arc::try_unwrap(state).ok().unwrap());
            assert!(
                !registered && !persisted,
                "stale refresh restored only the removed profile"
            );
            assert!(!secret_restored, "logout must remove credentials");
        });
    }

    #[test]
    fn m06_completed_refresh_cannot_replace_a_new_login_with_the_same_id() {
        run(async {
            let state = Arc::new(account_transaction_state());
            let owner = Arc::new(Mutex::new(None::<std::sync::Weak<AuthService>>));
            let final_owner = owner.clone();
            let final_state = state.clone();
            let record = ms_record();
            let id = record.account_id.clone();
            let mut renewed = record.clone();
            renewed.username = "NewSession".into();
            renewed.access_token = "synthetic-fresh-session".into();
            let expected_token = renewed.access_token.clone();
            let token = reply(
                TOKEN_URL,
                200,
                json!({
                    "access_token": "test-msa-token",
                    "refresh_token": "rotated-synthetic-refresh",
                    "expires_in": 3600
                }),
            );
            let delayed_profile: Step = Box::new(move |request| {
                assert_eq!(request.url, format!("{MC_API}/minecraft/profile"));
                let auth = final_owner
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap();
                crate::commands::remove_account_inner(
                    &final_state,
                    &auth,
                    renewed.account_id.clone(),
                )
                .unwrap();
                auth.commit_login(&auth.login_ticket(None).unwrap(), &renewed, &PlayerProfile::default(), |account: &AuthenticatedAccount| {
                    crate::auth_commands::remember(&final_state, account)
                })
                .unwrap();
                Ok(AuthResponse {
                    status: 200,
                    body: profile_body(),
                })
            });
            let mut steps = vec![token];
            steps.extend(exchange_steps().into_iter().take(4));
            steps.push(delayed_profile);
            let transport = MockTransport::new(steps);
            let auth = Arc::new(AuthService::with_backends(
                transport.clone(),
                Arc::new(MemorySecrets::default()),
            ));
            *owner.lock().unwrap() = Some(Arc::downgrade(&auth));
            auth.save_record(&record).unwrap();
            crate::auth_commands::remember(
                &state,
                &account_dto(&record, &PlayerProfile::default()),
            )
            .unwrap();

            let error = crate::auth_commands::refresh_account_inner(&state, &auth, &id)
                .await
                .err()
                .unwrap();
            transport.done();
            assert_eq!(error, crate::errors::ACCOUNT_SESSION_CHANGED);
            assert_eq!(state.snapshot().unwrap().accounts[0].username, "NewSession");
            assert_eq!(auth.load_record(&id).unwrap().access_token, expected_token);
            cleanup_account_transaction_state(Arc::try_unwrap(state).ok().unwrap());
        });
    }

    #[test]
    fn m06_failed_new_login_leaves_no_unregistered_credential() {
        run(async {
            let state = account_transaction_state();
            state.save().unwrap();
            let state_path = state.data_dir.join("state.json");
            let preserved = state.data_dir.join("fixture-preserved-state.json");
            std::fs::rename(&state_path, &preserved).unwrap();
            std::fs::create_dir(&state_path).unwrap();
            let mut steps = vec![device_step(), token_step()];
            steps.extend(exchange_steps());
            let (auth, transport, secrets) = service(steps);
            let started = auth
                .begin_microsoft("11111111-1111-1111-1111-111111111111")
                .await
                .unwrap();
            due(&auth, &started.session_id);
            assert!(crate::auth_commands::poll_microsoft_login_inner(
                &state,
                &auth,
                &started.session_id
            )
            .await
            .is_err());
            let registered = !state.snapshot().unwrap().accounts.is_empty();
            let serialized_old = std::fs::read_to_string(&preserved).unwrap();
            let persisted_registered =
                !serde_json::from_str::<crate::models::Persisted>(&serialized_old)
                    .unwrap()
                    .accounts
                    .is_empty();
            let credentials_present = !secrets.entries.lock().unwrap().is_empty();
            transport.done();
            eprintln!("M06_LOGIN: denied=true, in_memory_profile={registered}, preserved_disk_profile={persisted_registered}, has_credentials={credentials_present}");
            cleanup_account_transaction_state(state);
            assert!(!registered && !persisted_registered);
            assert!(
                !credentials_present,
                "failed account creation leaves an unusable orphan credential"
            );
        });
    }
    fn device_step() -> Step {
        reply(
            DEVICE_URL,
            200,
            json!({"device_code":"test-device-secret","user_code":"TEST-CODE","verification_uri":"https://microsoft.com/devicelogin","expires_in":900,"interval":5}),
        )
    }

    async fn device_login_with_verification_uri(uri: &str) -> Result<DeviceLogin, String> {
        let (auth, transport, _) = service(vec![reply(
            DEVICE_URL,
            200,
            json!({"device_code":"test-device-secret","user_code":"TEST-CODE","verification_uri":uri,"expires_in":900,"interval":5}),
        )]);
        let result = auth
            .begin_microsoft("11111111-1111-1111-1111-111111111111")
            .await;
        transport.done();
        result
    }

    #[test]
    fn microsoft_device_verification_pages_match_native_opener_scope() {
        run(async {
            use std::collections::BTreeSet;

            let known = BTreeSet::from([
                "https://microsoft.com/devicelogin",
                "https://www.microsoft.com/devicelogin",
                "https://microsoft.com/link",
                "https://www.microsoft.com/link",
                "https://login.microsoftonline.com/common/oauth2/deviceauth",
                "https://login.microsoftonline.com/common/oauth2/v2.0/deviceauth",
                "https://login.live.com/oauth20_deviceauth.srf",
                "https://login.live.com/oauth20_remoteconnect.srf",
            ]);
            let capabilities: Value =
                serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
            let opener = capabilities["permissions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["identifier"] == "opener:allow-open-url")
                .unwrap();
            let microsoft_grants = opener["allow"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|entry| entry["url"].as_str())
                .filter(|url| {
                    let host = reqwest::Url::parse(url).unwrap();
                    matches!(
                        host.host_str(),
                        Some(
                            "microsoft.com"
                                | "www.microsoft.com"
                                | "login.microsoftonline.com"
                                | "login.live.com"
                        )
                    )
                })
                .collect::<BTreeSet<_>>();
            assert_eq!(
                microsoft_grants, known,
                "native opener and reviewed device destinations differ"
            );
            for uri in known {
                let login = device_login_with_verification_uri(uri).await.unwrap();
                assert_eq!(login.verification_uri, uri);
                assert_eq!(login.user_code, "TEST-CODE");
            }
        });
    }

    #[test]
    fn microsoft_device_login_rejects_non_verification_urls_even_on_an_approved_host() {
        run(async {
            for uri in [
                "https://www.microsoft.com/windows",
                "https://www.microsoft.com/link/extra",
                "https://www.microsoft.com/link?other=1",
                "https://www.microsoft.com:8443/link",
                "http://www.microsoft.com/link",
                "https://www.microsoft.com.example.invalid/link",
            ] {
                assert!(
                    device_login_with_verification_uri(uri).await.is_err(),
                    "unexpected verification URL: {uri}"
                );
            }
        });
    }

    #[test]
    fn builtin_device_login_keeps_persisted_and_exported_config_free_of_builtin_id() {
        run(async {
            const BUILTIN: &str = "11111111-1111-1111-1111-111111111111";
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/auth-command-tests")
                .join(uuid::Uuid::new_v4().to_string());
            let data_dir = root.join("data");
            let game_dir = root.join("game");
            std::fs::create_dir_all(&data_dir).unwrap();
            std::fs::create_dir_all(&game_dir).unwrap();
            let state = crate::storage::LauncherState::test_fixture(
                data_dir.clone(),
                crate::models::Persisted {
                    config: crate::models::Config {
                        game_directory: game_dir.to_string_lossy().into_owned(),
                        max_memory_mb: 8192,
                        language: "en-US".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                crate::storage::test_client(),
            );
            state.save().unwrap();
            let (auth, transport, _) = service(vec![Box::new(|request| {
                assert_eq!(request.url, DEVICE_URL);
                let RequestBody::Form(fields) = request.body else {
                    panic!("device login must submit an OAuth form")
                };
                assert!(fields
                    .iter()
                    .any(|(key, value)| key == "client_id" && value == BUILTIN));
                assert!(fields
                    .iter()
                    .any(|(key, value)| key == "scope" && value == SCOPE));
                Ok(AuthResponse {
                    status: 200,
                    body: json!({
                        "device_code": "test-device-secret",
                        "user_code": "TEST-CODE",
                        "verification_uri": "https://microsoft.com/devicelogin",
                        "expires_in": 900,
                        "interval": 5,
                    }),
                })
            })]);

            let login =
                crate::auth_commands::begin_microsoft_login_inner(&state, &auth, Some(BUILTIN))
                    .await
                    .unwrap();
            assert_eq!(login.user_code, "TEST-CODE");
            transport.done();

            // Exercise the same save and export paths used by the commands.
            // LauncherState's persisted file is state.json, not settings.json.
            crate::commands::save_config_inner(&state, state.snapshot().unwrap().config).unwrap();
            let preset_path = root.join("exported-config.json");
            crate::appearance::export_launcher_config_inner(
                &state,
                preset_path.to_string_lossy().into_owned(),
            )
            .unwrap();
            for file in [data_dir.join("state.json"), preset_path.clone()] {
                let bytes = std::fs::read(&file).unwrap();
                let contents = String::from_utf8(bytes).unwrap();
                assert!(
                    !contents.contains(BUILTIN),
                    "built-in ID reached a config file"
                );
                let saved: Value = serde_json::from_str(&contents).unwrap();
                assert_eq!(saved["config"]["maxMemoryMb"], 8192);
                assert_eq!(saved["config"]["language"], "en-US");
                if file == preset_path {
                    assert!(saved["config"].get("microsoftClientId").is_none());
                    assert!(saved["config"].get("gameDirectory").is_none());
                } else {
                    assert_eq!(saved["config"]["microsoftClientId"], "");
                    assert_eq!(saved["config"]["gameDirectory"], game_dir.to_string_lossy().as_ref());
                }
            }
            drop(state);
            std::fs::remove_dir_all(root).unwrap();
        });
    }

    fn token_step() -> Step {
        reply(
            TOKEN_URL,
            200,
            json!({"access_token":"test-msa-token","refresh_token":"test-refresh-token","expires_in":3600}),
        )
    }
    const PROFILE_ID: &str = "069a79f444e94726a5befca90e38aaf5";
    const SECOND_ID: &str = "853c80ef3c3749fdaa49938b674adae6";
    fn profile_body() -> Value {
        json!({"id":PROFILE_ID,"name":"TestPlayer","skins":[{"id":"skin","state":"ACTIVE","url":"https://textures.minecraft.net/texture/test","variant":"SLIM"}],"capes":[]})
    }
    fn exchange_steps() -> Vec<Step> {
        vec![
            Box::new(|request| {
                assert_eq!(request.url, XBOX_URL);
                assert_eq!(
                    json_request(&request)["Properties"]["RpsTicket"],
                    "d=test-msa-token"
                );
                assert!(request.bearer.is_none());
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"Token":"test-xbox-user-token","DisplayClaims":{"xui":[{"uhs":"WRONG-OLD-HASH"}]}}),
                })
            }),
            reply(
                XSTS_URL,
                200,
                json!({"Token":"test-xsts-token","DisplayClaims":{"xui":[{"uhs":"XSTS-HASH","xid":"123456789"}]}}),
            ),
            Box::new(|request| {
                assert_eq!(
                    request.url,
                    format!("{MC_API}/authentication/login_with_xbox")
                );
                assert_eq!(
                    json_request(&request)["identityToken"],
                    "XBL3.0 x=XSTS-HASH;test-xsts-token"
                );
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"access_token":"test-minecraft-token","expires_in":86400}),
                })
            }),
            Box::new(|request| {
                assert_eq!(request.url, format!("{MC_API}/entitlements/mcstore"));
                assert_eq!(request.bearer.as_deref(), Some("test-minecraft-token"));
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"items":[{"name":"game_minecraft"}]}),
                })
            }),
            reply(&format!("{MC_API}/minecraft/profile"), 200, profile_body()),
        ]
    }
    fn due(service: &AuthService, id: &str) {
        service
            .devices
            .lock()
            .unwrap()
            .get_mut(id)
            .unwrap()
            .next_poll = Instant::now() - Duration::from_secs(1);
    }
    fn ms_record() -> CredentialRecord {
        CredentialRecord {
            account_id: format!("microsoft-{PROFILE_ID}"),
            account_type: "microsoft".into(),
            username: "TestPlayer".into(),
            uuid: PROFILE_ID.into(),
            expires_at: Some(chrono::Utc::now().timestamp() - 1),
            access_token: "old-minecraft-token".into(),
            refresh_token: Some("old-refresh-token".into()),
            microsoft_client_id: Some(uuid::Uuid::new_v4().to_string()),
            xuid: None,
            authlib_server: None,
            client_token: None,
        }
    }
    fn auth_record() -> CredentialRecord {
        CredentialRecord {
            account_id: "authlib-test-account".into(),
            account_type: "authlib".into(),
            username: "TestPlayer".into(),
            uuid: PROFILE_ID.into(),
            expires_at: None,
            access_token: "old-authlib-token".into(),
            refresh_token: None,
            microsoft_client_id: None,
            xuid: None,
            authlib_server: Some("https://auth.example.invalid/api/".into()),
            client_token: Some("test-client-token".into()),
        }
    }

    #[test]
    fn builtin_client_id_is_sent_in_the_device_oauth_form() {
        run(async {
            let (service, transport, _) = service(vec![Box::new(|request| {
                assert_eq!(request.url, DEVICE_URL);
                let RequestBody::Form(form) = request.body else {
                    panic!("expected form")
                };
                assert!(form.contains(&(
                    "client_id".into(),
                    "11111111-1111-1111-1111-111111111111".into()
                )));
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"device_code":"test-device-secret","user_code":"TEST-CODE","verification_uri":"https://microsoft.com/devicelogin","expires_in":900,"interval":5}),
                })
            })]);
            let config = crate::models::Config::default();
            let client = crate::auth_commands::effective_client_id(
                &config,
                Some("11111111-1111-1111-1111-111111111111"),
            );
            service.begin_microsoft(&client).await.unwrap();
            assert_eq!(transport.calls.lock().unwrap().len(), 1);
            transport.done();
            let absent = crate::auth_commands::effective_client_id(&config, None);
            assert!(service.begin_microsoft(&absent).await.is_err());
            assert_eq!(transport.calls.lock().unwrap().len(), 1);
        });
    }

    #[test]
    fn oauth_client_rejections_have_a_stable_error_code() {
        for error in ["invalid_client", "unauthorized_client", "invalid_scope"] {
            assert_eq!(
                crate::errors::expected(oauth_error(&json!({"error":error}))).code,
                "auth.clientRejected"
            );
        }
    }

    #[test]
    fn minecraft_app_not_approved_does_not_save_credentials() {
        run(async {
            let mut steps = vec![device_step(), token_step()];
            steps.extend(exchange_steps().into_iter().take(2));
            steps.push(reply(
                &format!("{MC_API}/authentication/login_with_xbox"),
                403,
                json!({"errorMessage":"Invalid app registration, see https://aka.ms/AppRegInfo for more information"}),
            ));
            let (service, transport, secrets) = service(steps);
            let login = service
                .begin_microsoft("11111111-1111-1111-1111-111111111111")
                .await
                .unwrap();
            due(&service, &login.session_id);
            let error = service
                .poll_microsoft(&login.session_id)
                .await
                .err()
                .unwrap();
            assert_eq!(error, APP_NOT_APPROVED);
            assert_eq!(crate::errors::expected(error).code, "auth.appNotApproved");
            assert!(secrets.entries.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn microsoft_exchange_failures_have_stable_error_codes() {
        run(async {
            for (status, body, code) in [
                (429, json!({}), "auth.rateLimited"),
                (
                    403,
                    json!({"errorMessage":"another failure"}),
                    "auth.minecraftExchangeFailed",
                ),
                (
                    500,
                    json!({"errorMessage":"Invalid app registration"}),
                    "auth.minecraftExchangeFailed",
                ),
            ] {
                let mut steps = vec![device_step(), token_step()];
                steps.extend(exchange_steps().into_iter().take(2));
                steps.push(reply(
                    &format!("{MC_API}/authentication/login_with_xbox"),
                    status,
                    body,
                ));
                let (service, transport, secrets) = service(steps);
                let login = service
                    .begin_microsoft("11111111-1111-1111-1111-111111111111")
                    .await
                    .unwrap();
                due(&service, &login.session_id);
                let error = service
                    .poll_microsoft(&login.session_id)
                    .await
                    .err()
                    .unwrap();
                assert_eq!(crate::errors::expected(error).code, code);
                assert!(secrets.entries.lock().unwrap().is_empty());
                transport.done();
            }
        });
    }

    #[test]
    fn xbox_failures_have_a_stable_error_code() {
        run(async {
            for xsts_failure in [false, true] {
                let mut steps = vec![device_step(), token_step()];
                if xsts_failure {
                    steps.extend(exchange_steps().into_iter().take(1));
                    steps.push(reply(XSTS_URL, 403, json!({})));
                } else {
                    steps.push(reply(XBOX_URL, 403, json!({})));
                }
                let (service, transport, secrets) = service(steps);
                let login = service
                    .begin_microsoft("11111111-1111-1111-1111-111111111111")
                    .await
                    .unwrap();
                due(&service, &login.session_id);
                let error = service
                    .poll_microsoft(&login.session_id)
                    .await
                    .err()
                    .unwrap();
                assert_eq!(crate::errors::expected(error).code, "auth.xboxFailed");
                assert!(secrets.entries.lock().unwrap().is_empty());
                transport.done();
            }
        });
    }

    #[test]
    fn no_application_id_never_contacts_oauth() {
        run(async {
            let (service, transport, _) = service(vec![]);
            let error = service.begin_microsoft("").await.err().unwrap();
            assert!(error.contains("Client ID"));
            assert!(transport.calls.lock().unwrap().is_empty());
        });
    }

    #[test]
    fn device_poll_respects_pending_interval_and_slow_down() {
        run(async {
            let (service, transport, _) = service(vec![
                device_step(),
                reply(TOKEN_URL, 400, json!({"error":"authorization_pending"})),
                reply(TOKEN_URL, 400, json!({"error":"slow_down"})),
            ]);
            let login = service
                .begin_microsoft(&uuid::Uuid::new_v4().to_string())
                .await
                .unwrap();
            assert_eq!(
                service
                    .poll_microsoft(&login.session_id)
                    .await
                    .unwrap()
                    .status,
                "pending"
            );
            assert_eq!(transport.calls.lock().unwrap().len(), 1);
            due(&service, &login.session_id);
            assert_eq!(
                service
                    .poll_microsoft(&login.session_id)
                    .await
                    .unwrap()
                    .retry_after_seconds,
                5
            );
            assert_eq!(
                service
                    .poll_microsoft(&login.session_id)
                    .await
                    .unwrap()
                    .status,
                "pending"
            );
            assert_eq!(transport.calls.lock().unwrap().len(), 2);
            due(&service, &login.session_id);
            let slow = service.poll_microsoft(&login.session_id).await.unwrap();
            assert_eq!(slow.status, "slowDown");
            assert_eq!(slow.retry_after_seconds, 10);
            transport.done();
        });
    }

    #[test]
    fn successful_chain_uses_xsts_hash_and_returns_no_tokens() {
        run(async {
            let mut steps = vec![device_step(), token_step()];
            steps.extend(exchange_steps());
            let (service, transport, secrets) = service(steps);
            let login = service
                .begin_microsoft(&uuid::Uuid::new_v4().to_string())
                .await
                .unwrap();
            due(&service, &login.session_id);
            let result = service.poll_microsoft(&login.session_id).await.unwrap();
            assert_eq!(result.status, "complete");
            let account = result.account.unwrap();
            assert_eq!(account.uuid, PROFILE_ID);
            assert_eq!(account.skin_model.as_deref(), Some("slim"));
            let safe = serde_json::to_string(&account).unwrap();
            for secret in [
                "test-refresh-token",
                "test-minecraft-token",
                "test-xsts-token",
                "test-device-secret",
            ] {
                assert!(!safe.contains(secret));
            }
            assert_eq!(secrets.entries.lock().unwrap().len(), 1);
            assert!(service.devices.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn expired_declined_and_cancelled_codes_do_not_create_credentials() {
        run(async {
            let (service, transport, secrets) = service(vec![
                device_step(),
                device_step(),
                reply(TOKEN_URL, 400, json!({"error":"authorization_declined"})),
                device_step(),
            ]);
            let client = uuid::Uuid::new_v4().to_string();
            let expired = service.begin_microsoft(&client).await.unwrap();
            service
                .devices
                .lock()
                .unwrap()
                .get_mut(&expired.session_id)
                .unwrap()
                .deadline = Instant::now() - Duration::from_secs(1);
            assert!(service
                .poll_microsoft(&expired.session_id)
                .await
                .err()
                .unwrap()
                .contains("过期"));
            let declined = service.begin_microsoft(&client).await.unwrap();
            due(&service, &declined.session_id);
            assert!(service
                .poll_microsoft(&declined.session_id)
                .await
                .err()
                .unwrap()
                .contains("拒绝"));
            let cancelled = service.begin_microsoft(&client).await.unwrap();
            service.cancel_login(&cancelled.session_id).unwrap();
            assert!(service.poll_microsoft(&cancelled.session_id).await.is_err());
            assert!(secrets.entries.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn downstream_network_retry_reuses_already_consumed_device_token() {
        run(async {
            let mut steps = vec![
                device_step(),
                token_step(),
                Box::new(|request: AuthRequest| {
                    assert_eq!(request.url, XBOX_URL);
                    Err("mock temporary network failure".into())
                }) as Step,
            ];
            steps.extend(exchange_steps());
            let (service, transport, _) = service(steps);
            let login = service
                .begin_microsoft(&uuid::Uuid::new_v4().to_string())
                .await
                .unwrap();
            due(&service, &login.session_id);
            assert!(service.poll_microsoft(&login.session_id).await.is_err());
            due(&service, &login.session_id);
            // The device-code deadline no longer invalidates an OAuth token already obtained in time.
            service
                .devices
                .lock()
                .unwrap()
                .get_mut(&login.session_id)
                .unwrap()
                .deadline = Instant::now() - Duration::from_secs(1);
            assert_eq!(
                service
                    .poll_microsoft(&login.session_id)
                    .await
                    .unwrap()
                    .status,
                "complete"
            );
            assert_eq!(
                transport
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|url| url.as_str() == TOKEN_URL)
                    .count(),
                1
            );
            transport.done();
        });
    }

    #[test]
    fn automatic_renewal_updates_the_saved_account_only_on_success() {
        run(async {
            let mut steps = vec![reply(TOKEN_URL, 400, json!({"error":"invalid_grant"})), token_step()];
            let mut profile = profile_body();
            profile["name"] = json!("Aurora");
            steps.extend(exchange_steps().into_iter().take(4));
            steps.push(reply(&format!("{MC_API}/minecraft/profile"), 200, profile.clone()));
            steps.push(reply(&format!("{MC_API}/minecraft/profile"), 200, profile));
            let (auth, transport, _) = service(steps);
            let state = account_transaction_state();
            let record = ms_record();
            let id = &record.account_id;
            auth.save_record(&record).unwrap();
            crate::auth_commands::remember(&state, &account_dto(&record, &PlayerProfile::default())).unwrap();
            let path = state.data_dir.join("state.json");
            let before = std::fs::read(&path).unwrap();
            let save = crate::auth_commands::SaveRefresh(&state, None);
            assert!(auth.game_credentials(id, save).await.is_err());
            assert!(std::fs::read(&path).unwrap() == before);
            auth.get_profile(id, save).await.unwrap();
            transport.done();
            let saved: crate::models::Persisted = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let current = state.snapshot().unwrap();
            cleanup_account_transaction_state(state);
            for account in [&saved.accounts[0], &current.accounts[0]] {
                assert_eq!(account.expires_at, auth.load_record(id).unwrap().expires_at);
                assert_eq!(account.username, "Aurora");
                assert_eq!(account.skin_model.as_deref(), Some("slim"));
                assert_eq!(account.skin_url.as_deref(), Some("https://textures.minecraft.net/texture/test"));
                assert!(account.is_selected);
            }
        });
    }

    #[test]
    fn renewal_for_launch_and_skin_changes_commits_before_the_next_action() {
        run(async {
            for skin in [false, true] {
                let mut steps = vec![token_step()];
                steps.extend(exchange_steps());
                if skin {
                    steps.push(reply(&format!("{MC_API}/minecraft/profile/skins/active"), 403, Value::Null));
                }
                let (auth, transport, _) = service(steps);
                let state = account_transaction_state();
                let mut record = ms_record();
                record.username = "Aurora".into();
                auth.save_record(&record).unwrap();
                crate::auth_commands::remember(&state, &account_dto(&record, &PlayerProfile::default())).unwrap();
                let save = crate::auth_commands::SaveRefresh(&state, None);
                if skin {
                    // The skin request can fail after the session was renewed.
                    assert!(auth.reset_skin(&record.account_id, save).await.is_err());
                } else {
                    let game = auth.game_credentials(&record.account_id, save).await.unwrap();
                    auth.start_signed_in(&record.account_id, &game, || Ok(())).unwrap();
                }
                transport.done();
                let renewed = auth.load_record(&record.account_id).unwrap();
                let saved = state.snapshot().unwrap();
                cleanup_account_transaction_state(state);
                assert_ne!(renewed.expires_at, record.expires_at);
                assert_eq!(saved.accounts[0].expires_at, renewed.expires_at);
                assert_eq!(saved.accounts[0].username, renewed.username);
                assert_eq!(saved.accounts[0].skin_model.as_deref(), Some("slim"));
            }
        });
    }

    #[test]
    fn a_failed_renewal_commit_restores_the_previous_credentials() {
        run(async {
            let mut steps = vec![token_step()];
            steps.extend(exchange_steps());
            let (auth, transport, _) = service(steps);
            let state = account_transaction_state();
            let record = ms_record();
            auth.save_record(&record).unwrap();
            let save = crate::auth_commands::SaveRefresh(&state, None);
            let error = auth.game_credentials(&record.account_id, save).await.err().unwrap();
            transport.done();
            assert_eq!(error, crate::errors::ACCOUNT_SESSION_CHANGED);
            assert!(state.snapshot().unwrap().accounts.is_empty());
            let restored = auth.load_record(&record.account_id).unwrap();
            assert_eq!(restored.expires_at, record.expires_at);
            assert_eq!(
                restored.refresh_token.as_deref(),
                Some("test-refresh-token"),
                "a failed commit must keep the refresh token Microsoft already rotated"
            );
            cleanup_account_transaction_state(state);
        });
    }

    #[test]
    fn provider_failures_have_distinct_auth_codes() {
        for (detail, code) in [
            (authlib_error(429), "auth.rateLimited"),
            (oauth_error(&json!({"error":"invalid_grant"})), "auth.grantExpired"),
            (oauth_error(&json!({"error":"interaction_required"})), "auth.grantExpired"),
            (xsts_error(&json!({"XErr":2148916233u64})), "auth.xboxProfileMissing"),
            (xsts_error(&json!({"XErr":2148916235u64})), "auth.xboxRegionUnsupported"),
            (xsts_error(&json!({"XErr":2148916236u64})), "auth.xboxAgeCheck"),
            (xsts_error(&json!({"XErr":2148916237u64})), "auth.xboxAgeCheck"),
            (xsts_error(&json!({"XErr":2148916238u64})), "auth.xboxFamilyRequired"),
        ] {
            assert_eq!(crate::errors::expected(detail).code, code);
        }
    }

    #[test]
    fn no_ownership_never_saves_an_authenticated_account() {
        run(async {
            let mut steps = vec![device_step(), token_step()];
            let mut exchange = exchange_steps();
            exchange.truncate(3);
            steps.extend(exchange);
            steps.push(reply(
                &format!("{MC_API}/entitlements/mcstore"),
                200,
                json!({"items":[]}),
            ));
            let (service, transport, secrets) = service(steps);
            let login = service
                .begin_microsoft(&uuid::Uuid::new_v4().to_string())
                .await
                .unwrap();
            due(&service, &login.session_id);
            let error = service
                .poll_microsoft(&login.session_id)
                .await
                .err()
                .unwrap();
            assert!(error.contains("所有权"));
            assert_eq!(crate::errors::expected(error).code, "auth.gameNotOwned");
            assert!(secrets.entries.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn refresh_rotates_refresh_token_and_keeps_account_identity() {
        run(async {
            let first: Step = Box::new(|request| {
                assert_eq!(request.url, TOKEN_URL);
                let RequestBody::Form(form) = request.body else {
                    panic!("expected form")
                };
                assert!(form.contains(&("grant_type".into(), "refresh_token".into())));
                assert!(form.contains(&("refresh_token".into(), "old-refresh-token".into())));
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"access_token":"test-msa-token","refresh_token":"rotated-refresh-token","expires_in":3600}),
                })
            });
            let mut steps = vec![first];
            steps.extend(exchange_steps());
            let (service, transport, _) = service(steps);
            let original = ms_record();
            service.save_record(&original).unwrap();
            let game = service
                .game_credentials(&original.account_id, |_: &AuthenticatedAccount| Ok(()))
                .await
                .unwrap();
            assert_eq!(game.access_token, "test-minecraft-token");
            assert_eq!(game.xuid.as_deref(), Some("123456789"));
            let saved = service.load_record(&original.account_id).unwrap();
            assert_eq!(
                saved.refresh_token.as_deref(),
                Some("rotated-refresh-token")
            );
            assert_eq!(saved.uuid, original.uuid);
            transport.done();
        });
    }

    #[test]
    fn failed_exchange_keeps_the_rotated_refresh_token_for_retry() {
        run(async {
            let first_token: Step = Box::new(|request| {
                assert_eq!(request.url, TOKEN_URL);
                let RequestBody::Form(form) = request.body else {
                    panic!("expected form")
                };
                assert!(form.contains(&("refresh_token".into(), "old-refresh-token".into())));
                Ok(AuthResponse {
                    status: 200,
                    body: json!({
                        "access_token": "test-msa-token",
                        "refresh_token": "rotated-refresh-token",
                        "expires_in": 3600
                    }),
                })
            });
            let xbox_failure: Step = Box::new(|request| {
                assert_eq!(request.url, XBOX_URL);
                Err("mock temporary network failure".into())
            });
            let second_token: Step = Box::new(|request| {
                assert_eq!(request.url, TOKEN_URL);
                let RequestBody::Form(form) = request.body else {
                    panic!("expected form")
                };
                assert!(
                    form.contains(&("refresh_token".into(), "rotated-refresh-token".into())),
                    "the retry must send the rotated refresh token"
                );
                Ok(AuthResponse {
                    status: 200,
                    body: json!({
                        "access_token": "test-msa-token",
                        "refresh_token": "rotated-again-token",
                        "expires_in": 3600
                    }),
                })
            });
            let mut steps = vec![first_token, xbox_failure, second_token];
            steps.extend(exchange_steps());
            let (auth, transport, _) = service(steps);
            let original = ms_record();
            auth.save_record(&original).unwrap();
            let error = auth
                .game_credentials(&original.account_id, |_: &AuthenticatedAccount| Ok(()))
                .await
                .err()
                .expect("the failed exchange must be reported");
            for token in [
                "old-refresh-token",
                "rotated-refresh-token",
                "rotated-again-token",
                "test-msa-token",
            ] {
                assert!(!error.contains(token), "the error returned a token");
            }
            let kept = auth.load_record(&original.account_id).unwrap();
            assert_eq!(kept.refresh_token.as_deref(), Some("rotated-refresh-token"));
            assert_eq!(
                kept.access_token, original.access_token,
                "only the rotated refresh token is committed before the exchange succeeds"
            );
            let game = auth
                .game_credentials(&original.account_id, |_: &AuthenticatedAccount| Ok(()))
                .await
                .unwrap();
            assert_eq!(game.access_token, "test-minecraft-token");
            let saved = auth.load_record(&original.account_id).unwrap();
            assert_eq!(saved.refresh_token.as_deref(), Some("rotated-again-token"));
            transport.done();
        });
    }

    #[test]
    fn cancelling_during_the_credential_read_prevents_an_expired_token_refresh() {
        run(async {
            let (auth, transport, secrets) = service(vec![reply(TOKEN_URL, 500, json!({}))]);
            let expired = ms_record();
            auth.save_record(&expired).unwrap();
            let control = Arc::new(crate::downloads::DownloadControl::default());
            let task = control.begin("launch", "fixture", "Fixture").unwrap();
            let cancel = control.clone();
            *secrets.on_get.lock().unwrap() = Some(Box::new(move || cancel.cancel(&task)));
            let result = auth.game_credentials_until_cancelled(
                &expired.account_id, |_: &AuthenticatedAccount| Ok(()), control.task_cancellation(),
            ).await;
            assert!(transport.calls.lock().unwrap().is_empty(), "started a refresh after cancellation");
            assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
            assert!(auth.refresh_lock(&expired.account_id).try_lock().is_ok());
        });
    }

    #[test]
    fn cancellation_with_a_rejected_profile_response_prevents_refresh() {
        run(async {
            for mut record in [ms_record(), auth_record()] {
                record.expires_at = Some(chrono::Utc::now().timestamp() + 3600);
                let control = Arc::new(crate::downloads::DownloadControl::default());
                let task = control.begin("launch", "fixture", "Fixture").unwrap();
                let cancel = control.clone();
                let reject: Step = Box::new(move |_| {
                    cancel.cancel(&task);
                    Ok(AuthResponse { status: 401, body: json!({}) })
                });
                let (auth, transport, _) = service(vec![reject, Box::new(|_| Err("unexpected refresh".into()))]);
                auth.save_record(&record).unwrap();
                let result = auth.game_credentials_until_cancelled(
                    &record.account_id, |_: &AuthenticatedAccount| Ok(()), control.task_cancellation(),
                ).await;
                assert_eq!(transport.calls.lock().unwrap().len(), 1, "started a refresh after cancellation");
                assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
            }
        });
    }

    #[test]
    fn cancelling_launch_validation_releases_the_refresh_lock() {
        struct Stalled(tokio::sync::Notify);
        impl AuthTransport for Stalled {
            fn send(
                &self,
                _: AuthRequest,
            ) -> Pin<Box<dyn Future<Output = Result<AuthResponse, String>> + Send + '_>> {
                self.0.notify_one();
                Box::pin(std::future::pending())
            }
        }

        run(async {
            let transport = Arc::new(Stalled(tokio::sync::Notify::new()));
            let service = Arc::new(AuthService::with_backends(transport.clone(), Arc::new(MemorySecrets::default())));
            let control = crate::downloads::DownloadControl::default();
            for mut record in [ms_record(), auth_record()] {
                record.expires_at = Some(chrono::Utc::now().timestamp() + 3600);
                service.save_record(&record).unwrap();
                let lock = service.refresh_lock(&record.account_id);
                let task = control.begin("launch", "fixture", "Fixture").unwrap();
                let auth = service.clone();
                let launch = crate::minecraft::cancellable_account_check(&control, |cancel| async move {
                    auth.game_credentials_until_cancelled(&record.account_id, |_: &AuthenticatedAccount| Ok(()), cancel).await
                });
                let cancel = async {
                    transport.0.notified().await;
                    control.cancel(&task);
                };
                let (result, _) = tokio::time::timeout(Duration::from_secs(2),
                    futures_util::future::join(launch, cancel)).await.unwrap();
                assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
                control.finish(&task, Some(crate::downloads::CANCELLED));
                let _next = tokio::time::timeout(Duration::from_secs(2), lock.lock())
                    .await.expect("cancelled validation still holds the refresh lock");
            }
        });
    }

    #[test]
    fn launch_rejects_profile_identity_mismatch() {
        run(async {
            let (service, transport, _) = service(vec![reply(
                &format!("{MC_API}/minecraft/profile"),
                200,
                json!({"id":SECOND_ID,"name":"DifferentPlayer"}),
            )]);
            let mut record = ms_record();
            record.expires_at = Some(chrono::Utc::now().timestamp() + 3600);
            service.save_record(&record).unwrap();
            assert!(service
                .game_credentials(&record.account_id, |_: &AuthenticatedAccount| Ok(()))
                .await
                .err()
                .unwrap()
                .contains("不一致"));
            transport.done();
        });
    }

    #[test]
    fn cancelling_during_final_profile_response_prevents_credential_save() {
        run(async {
            let owner = Arc::new(Mutex::new(None::<std::sync::Weak<AuthService>>));
            let session_id = Arc::new(Mutex::new(String::new()));
            let final_owner = owner.clone();
            let final_session = session_id.clone();
            let last: Step = Box::new(move |request| {
                assert_eq!(request.url, format!("{MC_API}/minecraft/profile"));
                let service = final_owner
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap();
                service
                    .cancel_login(&final_session.lock().unwrap())
                    .unwrap();
                Ok(AuthResponse {
                    status: 200,
                    body: profile_body(),
                })
            });
            let mut steps = vec![device_step(), token_step()];
            let mut exchange = exchange_steps();
            exchange.pop();
            steps.extend(exchange);
            steps.push(last);
            let transport = MockTransport::new(steps);
            let secrets = Arc::new(MemorySecrets::default());
            let service = Arc::new(AuthService::with_backends(
                transport.clone(),
                secrets.clone(),
            ));
            *owner.lock().unwrap() = Some(Arc::downgrade(&service));
            let login = service
                .begin_microsoft(&uuid::Uuid::new_v4().to_string())
                .await
                .unwrap();
            *session_id.lock().unwrap() = login.session_id.clone();
            due(&service, &login.session_id);
            assert!(service
                .poll_microsoft(&login.session_id)
                .await
                .err()
                .unwrap()
                .contains("取消"));
            assert!(secrets.entries.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn logout_during_refresh_cannot_resurrect_deleted_credentials() {
        run(async {
            let owner = Arc::new(Mutex::new(None::<std::sync::Weak<AuthService>>));
            let final_owner = owner.clone();
            let original = ms_record();
            let id = original.account_id.clone();
            let token: Step = Box::new(move |request| {
                assert_eq!(request.url, TOKEN_URL);
                final_owner
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .remove_credentials(&id)
                    .unwrap();
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"access_token":"test-msa-token","refresh_token":"rotated-refresh-token","expires_in":3600}),
                })
            });
            let mut steps = vec![token];
            steps.extend(exchange_steps());
            let transport = MockTransport::new(steps);
            let secrets = Arc::new(MemorySecrets::default());
            let service = Arc::new(AuthService::with_backends(
                transport.clone(),
                secrets.clone(),
            ));
            *owner.lock().unwrap() = Some(Arc::downgrade(&service));
            service.save_record(&original).unwrap();
            assert!(service
                .game_credentials(&original.account_id, |_: &AuthenticatedAccount| Ok(()))
                .await
                .is_err());
            assert!(secrets.entries.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn authlib_multiple_profiles_require_binding_selected_profile() {
        run(async {
            let authenticate: Step = Box::new(|request| {
                assert_eq!(
                    request.url,
                    "https://auth.example.invalid/api/authserver/authenticate"
                );
                let body = json_request(&request);
                assert_eq!(body["password"], "test-password");
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"accessToken":"unbound-token","clientToken":body["clientToken"],"availableProfiles":[{"id":PROFILE_ID,"name":"First"},{"id":SECOND_ID,"name":"Second"}]}),
                })
            });
            let bind: Step = Box::new(|request| {
                assert_eq!(
                    request.url,
                    "https://auth.example.invalid/api/authserver/refresh"
                );
                let body = json_request(&request);
                assert_eq!(body["selectedProfile"]["id"], SECOND_ID);
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"accessToken":"bound-token","clientToken":body["clientToken"],"selectedProfile":{"id":SECOND_ID,"name":"Second"}}),
                })
            });
            let profile=reply(&format!("https://auth.example.invalid/api/sessionserver/session/minecraft/profile/{SECOND_ID}"),200,json!({"id":SECOND_ID,"name":"Second","properties":[]}));
            let (service, transport, secrets) = service(vec![authenticate, bind, profile]);
            let pending = service
                .login_authlib(
                    "https://auth.example.invalid/api",
                    "test@example.invalid",
                    "test-password",
                    None,
                )
                .await
                .unwrap();
            assert_eq!(pending.status, "selectProfile");
            assert_eq!(pending.profiles.len(), 2);
            assert!(secrets.entries.lock().unwrap().is_empty());
            let account = service
                .select_authlib_profile(pending.session_id.as_deref().unwrap(), SECOND_ID)
                .await
                .unwrap();
            assert_eq!(account.uuid, SECOND_ID);
            assert_eq!(
                account.authlib_server.as_deref(),
                Some("https://auth.example.invalid/api/")
            );
            assert_eq!(
                service.load_record(&account.id).unwrap().access_token,
                "bound-token"
            );
            transport.done();
        });
    }

    const AUTHLIB: &str = "https://auth.example.invalid/api/";

    /// An answer that signs a single-profile account in, after running `meanwhile`.
    fn authlib_answer(meanwhile: impl FnOnce() + Send + 'static) -> Step {
        Box::new(move |request| {
            assert_eq!(request.url, format!("{AUTHLIB}authserver/authenticate"));
            let client_token = json_request(&request)["clientToken"].clone();
            meanwhile();
            let profile = json!({"id": "22222222222222222222222222222222", "name": "Aurora"});
            Ok(AuthResponse {
                status: 200,
                body: json!({
                    "accessToken": "synthetic-token", "clientToken": client_token,
                    "selectedProfile": profile, "availableProfiles": [profile],
                }),
            })
        })
    }

    /// Signs in while `meanwhile` runs between the request and its answer.
    fn authlib_login_during(
        attempt: &str,
        meanwhile: impl FnOnce(&AuthService) + Send + 'static,
    ) -> (Result<AuthlibLogin, String>, bool, Arc<MemorySecrets>) {
        let owner = Arc::new(Mutex::new(None::<std::sync::Weak<AuthService>>));
        let seen = owner.clone();
        let transport = MockTransport::new(vec![
            authlib_answer(move || {
                meanwhile(&seen.lock().unwrap().as_ref().unwrap().upgrade().unwrap());
            }),
            Box::new(|_| Err("the texture server is down".into())),
        ]);
        let secrets = Arc::new(MemorySecrets::default());
        let auth = Arc::new(AuthService::with_backends(transport, secrets.clone()));
        *owner.lock().unwrap() = Some(Arc::downgrade(&auth));
        let committed = Arc::new(AtomicBool::new(false));
        let saw = committed.clone();
        let result = run(auth.login_authlib_with_commit(
            AUTHLIB,
            "user@example.invalid",
            "synthetic-password",
            None,
            Some(attempt),
            move |_: &AuthenticatedAccount| {
                saw.store(true, Ordering::SeqCst);
                Ok(())
            },
        ));
        (result, committed.load(Ordering::SeqCst), secrets)
    }

    #[test]
    fn a_single_profile_sign_in_cancelled_before_the_answer_saves_nothing() {
        let attempt = uuid::Uuid::new_v4().to_string();
        let cancelled = attempt.clone();
        let (result, committed, secrets) =
            authlib_login_during(&attempt, move |auth| auth.cancel_login(&cancelled).unwrap());
        assert_eq!(result.err().as_deref(), Some(LOGIN_CANCELLED));
        assert!(!committed && secrets.entries.lock().unwrap().is_empty());
        // Cancelling another attempt changes nothing for this one.
        let (result, committed, secrets) = authlib_login_during(&attempt, |auth| {
            auth.cancel_login(&uuid::Uuid::new_v4().to_string()).unwrap()
        });
        assert_eq!(result.unwrap().status, "complete");
        assert!(committed && secrets.entries.lock().unwrap().len() == 1);
    }

    #[test]
    fn a_sign_in_started_before_a_factory_reset_cannot_commit_after_it() {
        let attempt = uuid::Uuid::new_v4().to_string();
        let (result, committed, secrets) = authlib_login_during(&attempt, |auth| {
            auth.reset_all_credentials(|| Ok(((), BTreeSet::new()))).unwrap();
        });
        assert_eq!(result.err().as_deref(), Some(LOGIN_CANCELLED));
        assert!(!committed && secrets.entries.lock().unwrap().is_empty());

        // A device code waiting for the user ends with the reset too.
        let (auth, transport, _) = service(vec![device_step()]);
        let device = run(auth.begin_microsoft("33333333-3333-3333-3333-333333333333")).unwrap();
        auth.reset_all_credentials(|| Ok(((), BTreeSet::new()))).unwrap();
        assert!(run(auth.poll_microsoft(&device.session_id)).is_err());
        transport.done();
        // A reset that could not commit leaves pending sign-ins alone.
        let (result, committed, _) = authlib_login_during(&attempt, |auth| {
            assert!(auth.reset_all_credentials::<()>(|| Err("state write failed".into())).is_err());
        });
        assert!(result.is_ok() && committed);
    }

    #[test]
    fn the_saved_token_of_an_earlier_session_is_masked_in_its_game_log() {
        let mut record = auth_record();
        record.access_token = "fx-opaque-71".into();
        let (auth, _, _) = service(vec![]);
        auth.save_record(&record).unwrap();
        let line = "server rejected fx-opaque-71";
        assert_eq!(crate::processes::redact(line), line);
        let account = crate::models::Account {
            id: record.account_id.clone(),
            uuid: PROFILE_ID.into(),
            account_type: "authlib".into(),
            ..Default::default()
        };
        auth.register_saved_tokens(&[account]);
        assert_eq!(crate::processes::redact(line), "server rejected <redacted>");
    }

    #[test]
    fn follow_paused_launch_allows_another_account_to_refresh() {
        run(async {
            let first = CredentialRecord {
                account_id: "authlib-launch-account".into(),
                uuid: SECOND_ID.into(),
                access_token: "launch-token".into(),
                ..auth_record()
            };
            let other = auth_record();
            let (service, transport, _) = service(vec![
                reply("https://auth.example.invalid/api/authserver/validate", 204, Value::Null),
                reply("https://auth.example.invalid/api/authserver/refresh", 200, json!({
                    "accessToken":"rotated-other-token", "clientToken":"test-client-token",
                    "selectedProfile":{"id":PROFILE_ID, "name":"TestPlayer"}
                })),
                reply(
                    &format!("https://auth.example.invalid/api/sessionserver/session/minecraft/profile/{PROFILE_ID}"),
                    503, Value::Null,
                ),
            ]);
            let service = Arc::new(service);
            service.save_record(&first).unwrap();
            service.save_record(&other).unwrap();
            let control = crate::downloads::DownloadControl::default();
            let task = control.begin("launch", "fixture", "Fixture").unwrap();
            control.set_paused(&task, true);
            let (ready, validated) = tokio::sync::oneshot::channel();
            let auth = service.clone();
            let launch = crate::minecraft::cancellable_account_check(&control, |cancel| async move {
                let credentials = auth.game_credentials_until_cancelled(
                    &first.account_id, |_: &AuthenticatedAccount| Ok(()), cancel,
                ).await?;
                ready.send(()).unwrap();
                Ok(credentials)
            });
            let refresh = async {
                validated.await.unwrap();
                let result = tokio::time::timeout(
                    Duration::from_secs(2), service.refresh_account(&other.account_id),
                ).await;
                control.set_paused(&task, false);
                result
            };
            let (launch, refreshed) = futures_util::future::join(launch, refresh).await;
            assert!(launch.is_ok());
            refreshed.expect("paused launch blocked another account").unwrap();
            assert_eq!(service.load_record(&other.account_id).unwrap().access_token, "rotated-other-token");
            transport.done();
        });
    }

    #[test]
    fn h1_authlib_refresh_cannot_rotate_the_token_before_spawn() {
        let record = auth_record();
        let id = record.account_id.clone();
        let (auth, _, _) = service(vec![Box::new(|_| Ok(AuthResponse { status: 204, body: Value::Null }))]);
        auth.save_record(&record).unwrap();
        let (credentials, guard) = run(auth.game_credentials_until_cancelled(
            &id, |_: &AuthenticatedAccount| Ok(()), Default::default(),
        )).unwrap();
        auth.start_signed_in(&id, &credentials, || {
            assert!(auth.refresh_lock(&id).try_lock().is_err(), "another refresh could invalidate Java's token");
            Ok(())
        }).unwrap();
        drop(guard);
        assert!(auth.refresh_lock(&id).try_lock().is_ok());
    }

    #[test]
    fn a_removed_accounts_credentials_cannot_start_a_game() {
        let record = auth_record();
        let id = record.account_id.clone();
        let (auth, _, _) = service(vec![Box::new(|_| Ok(AuthResponse { status: 204, body: Value::Null }))]);
        auth.save_record(&record).unwrap();
        let credentials = run(auth.game_credentials(&id, |_: &AuthenticatedAccount| Ok(()))).unwrap();
        assert_eq!(auth.start_signed_in(&id, &credentials, || Ok("started")).unwrap(), "started");
        auth.remove_account_transaction(&id, || Ok(()), || Ok(())).unwrap();
        let started = auth.start_signed_in(&id, &credentials, || -> Result<(), String> {
            panic!("Java must not start with a removed account's token")
        });
        assert_eq!(started.unwrap_err(), crate::errors::ACCOUNT_SESSION_CHANGED);
    }

    #[cfg(windows)]
    #[test]
    fn signing_in_again_replaces_a_credential_this_windows_user_cannot_read() {
        let state = account_transaction_state();
        let store = SecretStore::new(state.data_dir.clone());
        let record = auth_record();
        let key = format!("account:{}", record.account_id);
        // Bytes another Windows account encrypted look like noise to this one.
        store.restore(&key, b"encrypted by another user").unwrap();
        assert!(store.get(&key).is_err());
        let auth = AuthService::with_backends(MockTransport::new(vec![]), Arc::new(store));
        let sign_in = |commit: Result<(), String>| {
            auth.commit_login(
                &auth.login_ticket(None).unwrap(),
                &record,
                &PlayerProfile::default(),
                move |_: &AuthenticatedAccount| commit,
            )
        };
        assert!(sign_in(Err("state write failed".into())).is_err());
        assert_eq!(
            auth.secrets.stored(&key).unwrap().as_deref(),
            Some(b"encrypted by another user".as_slice()),
            "a failed sign-in puts the old record back as it was"
        );
        sign_in(Ok(())).unwrap();
        assert!(auth.load_record(&record.account_id).is_ok());
        auth.remove_credentials(&record.account_id).unwrap();
        cleanup_account_transaction_state(state);
    }

    #[test]
    fn a_crash_between_the_token_and_the_profile_leaves_a_cleanup_record() {
        struct Crash<'a>(&'a crate::storage::LauncherState);
        impl LoginCommit for Crash<'_> {
            fn reserve(&self, account_id: &str) -> Result<(), String> {
                crate::auth_commands::SaveLogin(self.0).reserve(account_id)
            }
            fn commit(self, _: &AuthenticatedAccount) -> Result<(), String> {
                panic!("the launcher stops here")
            }
        }
        let state = account_transaction_state();
        let secrets = Arc::new(MemorySecrets::default());
        let auth = AuthService::with_backends(MockTransport::new(vec![]), secrets.clone());
        let record = auth_record();
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let ticket = auth.login_ticket(None).unwrap();
            auth.commit_login(&ticket, &record, &PlayerProfile::default(), Crash(&state))
        }));
        assert!(crashed.is_err() && secrets.entries.lock().unwrap().len() == 1);

        let restarted = AuthService::with_backends(MockTransport::new(vec![]), secrets.clone());
        restarted.recover_credential_removals(&state).unwrap();
        assert!(secrets.entries.lock().unwrap().is_empty(), "the orphaned token is deleted");
        assert!(state.snapshot().unwrap().pending_credential_removals.is_empty());

        // A sign-in that finishes clears its own entry.
        let ticket = restarted.login_ticket(None).unwrap();
        restarted
            .commit_login(&ticket, &record, &PlayerProfile::default(), crate::auth_commands::SaveLogin(&state))
            .unwrap();
        let saved = state.snapshot().unwrap();
        assert!(saved.pending_credential_removals.is_empty() && saved.accounts.len() == 1);
        cleanup_account_transaction_state(state);
    }

    #[test]
    fn authlib_rejects_client_token_mismatch_without_persisting_password() {
        run(async {
            let (service, transport, secrets) = service(vec![reply(
                "https://auth.example.invalid/authserver/authenticate",
                200,
                json!({"accessToken":"untrusted-token","clientToken":"wrong-client-token","selectedProfile":{"id":PROFILE_ID,"name":"TestPlayer"}}),
            )]);
            assert!(service
                .login_authlib(
                    "https://auth.example.invalid/",
                    "test-user",
                    "test-password",
                    None
                )
                .await
                .err()
                .unwrap()
                .contains("clientToken"));
            assert!(secrets.entries.lock().unwrap().is_empty());
            transport.done();
        });
    }

    #[test]
    fn authlib_validates_before_launch_and_refreshes_only_invalid_tokens() {
        run(async {
            let validate: Step = Box::new(|request| {
                assert_eq!(
                    request.url,
                    "https://auth.example.invalid/api/authserver/validate"
                );
                assert!(request.bearer.is_none());
                Ok(AuthResponse {
                    status: 403,
                    body: json!({"error":"ForbiddenOperationException"}),
                })
            });
            let refresh: Step = Box::new(|request| {
                assert_eq!(
                    request.url,
                    "https://auth.example.invalid/api/authserver/refresh"
                );
                assert!(json_request(&request).get("selectedProfile").is_none());
                Ok(AuthResponse {
                    status: 200,
                    body: json!({"accessToken":"new-authlib-token","clientToken":"test-client-token","selectedProfile":{"id":PROFILE_ID,"name":"TestPlayer"}}),
                })
            });
            let textures = reply(
                &format!("https://auth.example.invalid/api/sessionserver/session/minecraft/profile/{PROFILE_ID}"),
                503, Value::Null,
            );
            let (service, transport, _) = service(vec![validate, refresh, textures]);
            let record = auth_record();
            service.save_record(&record).unwrap();
            let game = service.game_credentials(&record.account_id, |_: &AuthenticatedAccount| Ok(())).await.unwrap();
            assert_eq!(game.access_token, "new-authlib-token");
            assert_eq!(
                game.authlib_server.as_deref(),
                Some("https://auth.example.invalid/api/")
            );
            transport.done();
        });
    }

    #[test]
    fn authlib_refresh_cannot_change_the_selected_character() {
        run(async {
            let (service, transport, _) = service(vec![reply(
                "https://auth.example.invalid/api/authserver/refresh",
                200,
                json!({"accessToken":"unexpected-token","clientToken":"test-client-token","selectedProfile":{"id":SECOND_ID,"name":"Other"}}),
            )]);
            let record = auth_record();
            service.save_record(&record).unwrap();
            assert!(service
                .refresh_account(&record.account_id)
                .await
                .err()
                .unwrap()
                .contains("不一致"));
            assert_eq!(
                service
                    .load_record(&record.account_id)
                    .unwrap()
                    .access_token,
                "old-authlib-token"
            );
            transport.done();
        });
    }

    #[test]
    fn custom_https_api_roots_keep_paths_and_reject_credential_urls() {
        assert_eq!(
            normalize_authlib_server("https://auth.example.invalid:8443/custom/api").unwrap(),
            "https://auth.example.invalid:8443/custom/api/"
        );
        for url in [
            "http://example.invalid/",
            "https://user:password@example.invalid/",
            "https://example.invalid/?token=test",
            "https://example.invalid/#part",
        ] {
            assert!(normalize_authlib_server(url).is_err());
        }
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert!(decode_base64("%%%=").is_err());
    }

    #[test]
    fn authlib_texture_property_uses_uppercase_skin_and_cape_keys() {
        let encoded="eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvdGVzdCIsIm1ldGFkYXRhIjp7Im1vZGVsIjoic2xpbSJ9fSwiQ0FQRSI6eyJ1cmwiOiJodHRwczovL3RleHR1cmVzLm1pbmVjcmFmdC5uZXQvdGV4dHVyZS9jYXBlIn19fQ==";
        let profile=parse_texture_profile(&json!({"id":PROFILE_ID,"name":"TestPlayer","properties":[{"name":"textures","value":encoded}]}),PROFILE_ID,"TestPlayer").unwrap();
        assert_eq!(
            profile.skins[0].url,
            "https://textures.minecraft.net/texture/test"
        );
        assert_eq!(profile.skins[0].variant.as_deref(), Some("slim"));
        assert_eq!(profile.capes.len(), 1);
    }

    #[test]
    fn upload_requires_official_dimensions_and_model() {
        let png = include_bytes!("../../tests/fixtures/skin64.png");
        assert!(validate_skin_png(png, "classic").is_ok());
        assert!(validate_skin_png(b"not-png", "classic").is_err());
        assert!(validate_skin_png(png, "unknown").is_err());
        let mut legacy = png.to_vec();
        legacy[20..24].copy_from_slice(&32u32.to_be_bytes());
        assert!(validate_skin_png(&legacy, "slim").is_err());
    }
}
