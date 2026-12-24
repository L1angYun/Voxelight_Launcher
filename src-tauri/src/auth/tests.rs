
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
            serde_json::from_str(include_str!("../../capabilities/default.json")).unwrap();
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
    let png = include_bytes!("../../../tests/fixtures/skin64.png");
    assert!(validate_skin_png(png, "classic").is_ok());
    assert!(validate_skin_png(b"not-png", "classic").is_err());
    assert!(validate_skin_png(png, "unknown").is_err());
    let mut legacy = png.to_vec();
    legacy[20..24].copy_from_slice(&32u32.to_be_bytes());
    assert!(validate_skin_png(&legacy, "slim").is_err());
}
