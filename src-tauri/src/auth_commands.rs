use base64::Engine as _;
use crate::{
    auth::{AuthService, AuthenticatedAccount, AuthlibLogin, DeviceLogin, DevicePoll, PlayerProfile, SaveLogin, SaveRefresh, remember_existing},
    client_id::{builtin_client_id, resolve_client_id},
    errors::{AppResult, expected},
    models::{Account, Config, Persisted},
    path_grants::{PathGrants, PathUse},
    state::{LauncherState, Shared},
    storage::{offline_uuid, valid_username},
};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn begin_microsoft_login(
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    request_id: Option<String>,
) -> AppResult<DeviceLogin> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            begin_microsoft_login_inner(state.inner(), auth.inner(), builtin_client_id()).await
        })
        .await
}

pub(crate) async fn begin_microsoft_login_inner(
    state: &LauncherState,
    auth: &AuthService,
    builtin: Option<&str>,
) -> AppResult<DeviceLogin> {
    let config = state.snapshot().map_err(expected)?.config;
    let client_id = effective_client_id(&config, builtin);
    auth.begin_microsoft(&client_id).await.map_err(expected)
}

pub(crate) fn effective_client_id(config: &Config, builtin: Option<&str>) -> String {
    resolve_client_id(&config.microsoft_client_id, builtin)
        .map(|(value, _)| value.to_owned())
        .unwrap_or_default()
}
#[tauri::command]
pub async fn poll_microsoft_login(
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    session_id: String,
    request_id: Option<String>,
) -> AppResult<DevicePoll> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            poll_microsoft_login_inner(&state, &auth, &session_id)
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn poll_microsoft_login_inner(
    state: &LauncherState,
    auth: &AuthService,
    session_id: &str,
) -> Result<DevicePoll, String> {
    auth.poll_microsoft_with_commit(session_id, SaveLogin(state)).await
}
#[tauri::command]
pub fn cancel_auth_login(auth: State<'_, Arc<AuthService>>, session_id: String) -> AppResult<()> {
    auth.cancel_login(&session_id).map_err(expected)
}
#[tauri::command]
pub async fn login_authlib(
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    server: String,
    username: String,
    password: String,
    profile_id: Option<String>,
    attempt_id: Option<String>,
    request_id: Option<String>,
) -> AppResult<AuthlibLogin> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            auth.login_authlib_with_commit(
                &server,
                &username,
                &password,
                profile_id.as_deref(),
                attempt_id.as_deref(),
                SaveLogin(&state),
            )
            .await
            .map_err(expected)
        })
        .await
}
#[tauri::command]
pub async fn select_authlib_profile(
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    session_id: String,
    profile_id: String,
    request_id: Option<String>,
) -> AppResult<AuthenticatedAccount> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            auth.select_authlib_profile_with_commit(&session_id, &profile_id, SaveLogin(&state))
                .await
                .map_err(expected)
        })
        .await
}
#[tauri::command]
pub async fn refresh_account(
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    account_id: String,
    request_id: Option<String>,
) -> AppResult<AuthenticatedAccount> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            refresh_account_inner(&state, &auth, &account_id)
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn refresh_account_inner(
    state: &LauncherState,
    auth: &AuthService,
    account_id: &str,
) -> Result<AuthenticatedAccount, String> {
    let generation = auth.account_generation(account_id)?;
    auth.refresh_account_with_generation(account_id, Some(&generation), SaveRefresh(state, None)).await
}
#[tauri::command]
pub async fn get_player_profile(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    account_id: String,
    request_id: Option<String>,
) -> AppResult<PlayerProfile> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            auth.get_profile(&account_id, SaveRefresh(&state, Some(&app))).await.map_err(expected)
        })
        .await
}
fn encode_skin_preview_file(path: &std::path::Path) -> AppResult<String> {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let metadata = std::fs::metadata(path).map_err(|e| expected(e.to_string()))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 16 * 1024 * 1024 {
        return Err(crate::errors::AppError::new("preview.fileInvalid"));
    }
    let bytes = std::fs::read(path).map_err(|e| expected(e.to_string()))?;
    if !bytes.starts_with(PNG_SIGNATURE) {
        return Err(crate::errors::AppError::new("preview.fileInvalid"));
    }
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[tauri::command]
pub async fn read_skin_preview(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    path: String,
) -> AppResult<String> {
    let resolved = grants.peek(PathUse::Skin, &path, &window)?;
    tokio::task::spawn_blocking(move || encode_skin_preview_file(&resolved))
        .await
        .map_err(|e| expected(e.to_string()))?
}

#[tauri::command]
pub async fn upload_account_skin(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    account_id: String,
    path: String,
    model: String,
    request_id: Option<String>,
) -> AppResult<PlayerProfile> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let path = grants.consume(PathUse::Skin, &path, &window)?;
            let path = path.as_path();
            if !path.is_absolute()
                || path
                    .extension()
                    .is_none_or(|e| !e.eq_ignore_ascii_case("png"))
            {
                return Err(expected("请选择本地绝对路径的 PNG 皮肤文件"));
            }
            let metadata = std::fs::metadata(path).map_err(|e| expected(e.to_string()))?;
            if !metadata.is_file() || metadata.len() > 1024 * 1024 {
                return Err(expected("皮肤文件须为不超过 1 MB 的 PNG"));
            }
            let bytes = std::fs::read(path).map_err(|e| expected(e.to_string()))?;
            let generation = auth.account_generation(&account_id).map_err(expected)?;
            let save = SaveRefresh(&state, Some(&app));
            let result = auth
                .upload_skin(&account_id, &bytes, &model, save)
                .await
                .map_err(expected)?;
            let account = auth.account_info(&account_id, save).await.map_err(expected)?;
            auth.update_current_account(&account_id, &generation, || {
                remember_existing(&state, &account)
            })
            .map_err(expected)?;
            Ok(result)
        })
        .await
}
#[tauri::command]
pub async fn reset_account_skin(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    account_id: String,
    request_id: Option<String>,
) -> AppResult<PlayerProfile> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let generation = auth.account_generation(&account_id).map_err(expected)?;
            let save = SaveRefresh(&state, Some(&app));
            let result = auth.reset_skin(&account_id, save).await.map_err(expected)?;
            let account = auth.account_info(&account_id, save).await.map_err(expected)?;
            auth.update_current_account(&account_id, &generation, || {
                remember_existing(&state, &account)
            })
            .map_err(expected)?;
            Ok(result)
        })
        .await
}
#[tauri::command]
pub async fn select_account_cape(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    auth: State<'_, Arc<AuthService>>,
    account_id: String,
    cape_id: Option<String>,
    request_id: Option<String>,
) -> AppResult<PlayerProfile> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            auth.select_cape(&account_id, cape_id.as_deref(), SaveRefresh(&state, Some(&app)))
                .await
                .map_err(expected)
        })
        .await
}
#[tauri::command]
pub fn set_service_secret(
    state: State<'_, Arc<LauncherState>>,
    service: String,
    secret: String,
) -> Result<bool, String> {
    set_service_secret_for(&state, &service, &secret)
}

pub(crate) fn set_service_secret_for(
    state: &LauncherState,
    service: &str,
    secret: &str,
) -> Result<bool, String> {
    // save_service_secret takes the shared per-folder secret lock, which also
    // serializes this with credential resets and account commits.
    let key = match service {
        "curseforge" => crate::curseforge_key::CURSEFORGE_SECRET_KEY,
        _ => return Err("不支持的服务配置".into()),
    };
    let secret = secret.trim();
    // The rule every request applies to a saved key.
    if !crate::curseforge_key::is_usable_key(secret) {
        return Err("密钥内容无效".into());
    }
    crate::secrets::save_service_secret(&state.data_dir, key, secret)?;
    Ok(!secret.is_empty())
}
#[tauri::command]
pub fn get_service_status(
    state: State<'_, Arc<LauncherState>>,
) -> AppResult<serde_json::Value> {
    service_status_for(&state)
}

pub(crate) fn service_status_for(state: &LauncherState) -> AppResult<serde_json::Value> {
    let curseforge = crate::secrets::load_service_secret(&state.data_dir, crate::curseforge_key::CURSEFORGE_SECRET_KEY)
        .map(|saved| saved.is_some_and(|secret| !secret.is_empty()));
    let config = state.snapshot()?.config;
    let mut status = service_status(matches!(curseforge, Ok(true)), crate::curseforge_key::builtin_cf_key(), &config, builtin_client_id());
    if curseforge.is_err() {
        status["curseforgeUnreadable"] = serde_json::json!(true);
    }
    match crate::network::proxy_credentials_configured(&state.data_dir, &config) {
        Ok(configured) => status["proxyCredentialsConfigured"] = serde_json::json!(configured),
        Err(_) => status["proxyCredentialsUnreadable"] = serde_json::json!(true),
    }
    Ok(status)
}

fn service_status(
    curseforge: bool,
    curseforge_builtin: Option<&str>,
    config: &Config,
    builtin: Option<&str>,
) -> serde_json::Value {
    let custom = !config.microsoft_client_id.trim().is_empty();
    serde_json::json!({
        "curseforgeConfigured": curseforge,
        "curseforgeBuiltin": curseforge_builtin.is_some(),
        "microsoftBuiltin": builtin.is_some(),
        "microsoftOverride": custom,
        "microsoftConfigured": builtin.is_some() || custom,
    })
}

#[tauri::command]
pub fn add_offline_account(state: Shared<'_>, username: String) -> AppResult<Vec<Account>> {
    add_offline_account_inner(&state, &username).map_err(expected)
}

pub(crate) fn add_offline_account_inner(state: &LauncherState, username: &str) -> Result<Vec<Account>, String> {
    let username = username.trim().to_owned();
    if !valid_username(&username) {
        return Err("玩家名需为 3–16 位英文字母、数字或下划线".into());
    }
    state.update(|data| {
        // An online account may have the same player name; its UUID is another one.
        if data.accounts.iter().any(|a| a.account_type == "offline" && a.username == username) {
            return Err("此离线账号已存在".into());
        }
        data.accounts.push(Account {
            id: uuid::Uuid::new_v4().to_string(),
            uuid: offline_uuid(&username),
            username,
            account_type: "offline".into(),
            is_selected: data.accounts.is_empty(),
            ..Default::default()
        });
        Ok(data.accounts.clone())
    })
}

#[tauri::command]
pub fn select_account(state: Shared<'_>, account_id: String) -> Result<Vec<Account>, String> {
    state.update(|data| {
        if !data.accounts.iter().any(|a| a.id == account_id) {
            return Err("账号不存在".into());
        }
        for account in &mut data.accounts {
            account.is_selected = account.id == account_id;
        }
        Ok(data.accounts.clone())
    })
}

#[tauri::command]
pub fn remove_account(
    state: Shared<'_>,
    auth: State<'_, Arc<crate::auth::AuthService>>,
    account_id: String,
) -> AppResult<Vec<Account>> {
    remove_account_inner(&state, &auth, account_id).map_err(expected)
}

pub(crate) fn remove_account_inner(
    state: &LauncherState,
    auth: &crate::auth::AuthService,
    account_id: String,
) -> Result<Vec<Account>, String> {
    let snapshot = state.snapshot()?;
    let account = snapshot
        .accounts
        .iter()
        .find(|account| account.id == account_id);
    if account.is_none() && !snapshot.pending_credential_removals.contains(&account_id) {
        return Err("账号不存在".into());
    }
    if account.is_some_and(|account| account.account_type == "offline") {
        return state.update(|data| detach_account(data, &account_id));
    }
    auth.remove_account_transaction(
        &account_id,
        || {
            state.update(|data| {
                let remaining = if data.accounts.iter().any(|account| account.id == account_id) {
                    detach_account(data, &account_id)?
                } else if data.pending_credential_removals.contains(&account_id) {
                    // Explicit retry of a previously committed removal.
                    data.accounts.clone()
                } else {
                    return Err("账号不存在".into());
                };
                data.pending_credential_removals.insert(account_id.clone());
                Ok(remaining)
            })
        },
        || {
            state.update(|data| {
                data.pending_credential_removals.remove(&account_id);
                Ok(())
            })
        },
    )
}

pub(crate) fn detach_account(data: &mut Persisted, account_id: &str) -> Result<Vec<Account>, String> {
    if !data.accounts.iter().any(|a| a.id == account_id) {
        return Err("账号不存在".into());
    }
    data.accounts.retain(|a| a.id != account_id);
    if !data.accounts.iter().any(|a| a.is_selected) {
        if let Some(account) = data.accounts.first_mut() {
            account.is_selected = true;
        }
    }
    Ok(data.accounts.clone())
}

#[tauri::command]
pub async fn start_microsoft_login(
    state: Shared<'_>,
    auth: State<'_, Arc<crate::auth::AuthService>>,
    request_id: Option<String>,
) -> Result<crate::auth::DeviceLogin, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let client_id =
                crate::auth_commands::effective_client_id(&state.snapshot()?.config, builtin_client_id());
            auth.begin_microsoft(&client_id).await
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Config;
    const BUILTIN: &str = "11111111-1111-1111-1111-111111111111";
    const USER: &str = "22222222-2222-2222-2222-222222222222";

    #[test]
    fn unreadable_curseforge_key_keeps_other_service_status_available() {
        let root = crate::staging::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let state = LauncherState::test_fixture(root.path().join("data"), Default::default(), crate::storage::test_client());
        let key = crate::curseforge_key::CURSEFORGE_SECRET_KEY;
        let secrets = state.data_dir.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::write(secrets.join(crate::secrets::file_name(&format!("service:{key}"))), b"unreadable").unwrap();
        let status = service_status_for(&state).unwrap();
        assert_eq!(status["curseforgeUnreadable"], true);
        assert_eq!(status["curseforgeConfigured"], false);
        assert!(status["curseforgeBuiltin"].is_boolean());
        assert!(status["microsoftConfigured"].is_boolean());
        assert_eq!(status["proxyCredentialsConfigured"], false);
        assert!(crate::curseforge_key::effective_cf_key(&state.data_dir, None).is_err());
        crate::secrets::save_service_secret(&state.data_dir, key, "").unwrap();
        assert_ne!(service_status_for(&state).unwrap()["curseforgeUnreadable"], true);
    }

    #[test]
    fn service_status_exposes_boolean_builtin_and_override_state_only() {
        let config = Config::default();
        // Built at runtime so no key-shaped literal reaches the public source.
        let cf_builtin = ["$", "2a", "$", "10", "$", &"a".repeat(53)].concat();
        let builtin = service_status(false, Some(&cf_builtin), &config, Some(BUILTIN));
        assert_eq!(builtin["microsoftBuiltin"], true);
        assert_eq!(builtin["microsoftOverride"], false);
        assert_eq!(builtin["microsoftConfigured"], true);
        assert_eq!(builtin["curseforgeConfigured"], false);
        assert_eq!(builtin["curseforgeBuiltin"], true);
        assert!(!serde_json::to_string(&builtin).unwrap().contains(&cf_builtin));
        assert!(builtin
            .as_object()
            .unwrap()
            .values()
            .all(serde_json::Value::is_boolean));
        assert!(!serde_json::to_string(&builtin).unwrap().contains(BUILTIN));
        let absent = service_status(true, None, &config, None);
        assert_eq!(absent["microsoftBuiltin"], false);
        assert_eq!(absent["curseforgeBuiltin"], false);
        assert_eq!(absent["microsoftConfigured"], false);
        let custom = Config {
            microsoft_client_id: format!(" {USER} "),
            ..Config::default()
        };
        assert_eq!(effective_client_id(&custom, Some(BUILTIN)), USER);
        let status = service_status(false, None, &custom, Some(BUILTIN));
        assert_eq!(status["microsoftOverride"], true);
        assert!(!serde_json::to_string(&status).unwrap().contains(USER));
    }

    #[test]
    fn u3_skin_preview_validates_png_signature_and_encodes_data_url() {
        let root = crate::staging::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let valid = root.path().join("valid.png");
        let invalid = root.path().join("fake.png");
        let empty = root.path().join("empty.png");
        std::fs::write(&valid, b"\x89PNG\r\n\x1a\npayload").unwrap();
        std::fs::write(&invalid, b"not a png").unwrap();
        std::fs::write(&empty, b"").unwrap();
        let url = encode_skin_preview_file(&valid).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert_eq!(encode_skin_preview_file(&invalid).unwrap_err().code, "preview.fileInvalid");
        assert_eq!(encode_skin_preview_file(&empty).unwrap_err().code, "preview.fileInvalid");
    }

    #[cfg(windows)]
    #[test]
    fn curseforge_key_saves_replaces_and_clears_while_operation_is_held() {
        let root = crate::staging::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let state = LauncherState::test_fixture(root.path().join("data"), Default::default(), crate::storage::test_client());
        let _operation = state.operation.try_lock().unwrap();
        let key = crate::curseforge_key::CURSEFORGE_SECRET_KEY;
        assert!(set_service_secret_for(&state, "curseforge", " fixture-key-one ").unwrap());
        assert_eq!(
            crate::secrets::load_service_secret(&state.data_dir, key).unwrap().as_deref(),
            Some("fixture-key-one")
        );
        assert!(set_service_secret_for(&state, "curseforge", "fixture-key-two").unwrap());
        assert_eq!(
            crate::secrets::load_service_secret(&state.data_dir, key).unwrap().as_deref(),
            Some("fixture-key-two")
        );
        assert!(!set_service_secret_for(&state, "curseforge", "").unwrap());
        assert_eq!(crate::secrets::load_service_secret(&state.data_dir, key).unwrap(), None);
    }

    #[cfg(windows)]
    #[test]
    fn curseforge_key_save_does_not_wait_for_assistant_key_lock() {
        let root = crate::staging::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.path().join("data"),
            Default::default(),
            crate::storage::test_client(),
        ));
        let keys = crate::assistant::KEY_WRITE.lock().unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let writer_state = state.clone();
        let writer = std::thread::spawn(move || {
            done_tx
                .send(set_service_secret_for(&writer_state, "curseforge", "fixture-key-one"))
                .unwrap();
        });
        let outcome = done_rx.recv_timeout(std::time::Duration::from_secs(2));
        drop(keys);
        writer.join().unwrap();
        assert!(
            outcome.expect("saving the key waited for the assistant key lock").unwrap(),
            "the CurseForge key was not saved"
        );
    }

    #[cfg(windows)]
    #[test]
    fn curseforge_key_save_waits_for_the_reset_secret_folder_lock() {
        let root = crate::staging::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.path().join("data"),
            Default::default(),
            crate::storage::test_client(),
        ));
        let store = crate::secrets::SecretStore::new(state.data_dir.clone());
        let lock = crate::secrets::SecretBackend::mutation_lock(&store)
            .expect("the secret store provides its data folder lock");
        let held = lock.lock().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let writer_state = state.clone();
        let writer = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            done_tx
                .send(set_service_secret_for(&writer_state, "curseforge", "fixture-key-one"))
                .unwrap();
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(
            done_rx.recv_timeout(std::time::Duration::from_millis(400)).is_err(),
            "the key save bypassed the folder lock that credential reset holds"
        );
        drop(held);
        done_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the key save did not resume").unwrap();
        writer.join().unwrap();
        assert_eq!(
            crate::secrets::load_service_secret(
                &state.data_dir,
                crate::curseforge_key::CURSEFORGE_SECRET_KEY,
            ).unwrap().as_deref(),
            Some("fixture-key-one")
        );
    }
}
