use crate::{assistant::profiles::*, models::{Persisted, assistant::PRESETS}, staging::StagingDirectory};
use std::{collections::{HashMap, HashSet}, sync::{Mutex, atomic::{AtomicUsize, Ordering}}};

const BASE: &str = "https://Open.BigModel.cn:443/api/paas/v4/";
const ORIGIN: &str = "https://open.bigmodel.cn";
const PLAN: &str = "https://open.bigmodel.cn/api/coding/paas/v4";
const KEY: &str = "fixture-profile-key";

#[derive(Default)]
struct Vault {
    entries: Mutex<HashMap<String, String>>,
    broken: Mutex<HashSet<String>>,
    locked: Mutex<HashSet<String>>,
    reads: AtomicUsize,
    interrupt: Mutex<Option<String>>,
    #[cfg(windows)]
    scan_on_change: Mutex<Option<PathBuf>>,
    #[cfg(windows)]
    scanner: Mutex<Option<fs::File>>,
}

impl Vault {
    fn after_change(&self, key: &str) {
        #[cfg(windows)]
        if let Some(path) = self.scan_on_change.lock().unwrap().take() {
            use std::os::windows::fs::OpenOptionsExt;
            // Allow reads and writes while denying deletion, like a scanner.
            let file = fs::OpenOptions::new().read(true).share_mode(3).open(path).unwrap();
            *self.scanner.lock().unwrap() = Some(file);
        }
        let mut target = self.interrupt.lock().unwrap();
        if target.as_deref() == Some(key) {
            *target = None;
            drop(target);
            panic!("simulated interruption after credential write");
        }
    }
}

impl SecretBackend for Vault {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.broken.lock().unwrap().contains(key) {
            return Err("unreadable".into());
        }
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.entries.lock().unwrap().insert(key.into(), value.into());
        self.after_change(key);
        Ok(())
    }
    fn stored(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.entries.lock().unwrap().get(key).map(|s| s.as_bytes().to_vec()))
    }
    fn restore(&self, key: &str, stored: &[u8]) -> Result<(), String> {
        if self.locked.lock().unwrap().contains(key) {
            return Err("busy".into());
        }
        self.set(key, std::str::from_utf8(stored).unwrap())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        if self.locked.lock().unwrap().contains(key) {
            return Err("busy".into());
        }
        self.entries.lock().unwrap().remove(key);
        self.after_change(key);
        Ok(())
    }
}

struct Fixture {
    state: LauncherState,
    vault: Vault,
    _root: StagingDirectory,
}

impl Fixture {
    fn new(base: &str) -> Self {
        let root = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/assistant-tests")
                .join(Uuid::new_v4().to_string()),
        )
        .unwrap();
        let mut data = Persisted::default();
        data.config.assistant_base_url = base.into();
        data.config.assistant_model = "glm-5.2".into();
        data.config.assistant_permission = "controlled".into();
        data.config.assistant_mcp_port = 12000;
        data.config.assistant_proactive = false;
        let state = LauncherState::test_fixture(root.path().to_owned(), data, crate::storage::test_client());
        Self {
            state,
            vault: Vault::default(),
            _root: root,
        }
    }
    fn store(&self) -> Store<'_> {
        Store {
            state: &self.state,
            vault: &self.vault,
        }
    }
    fn legacy(&self, origin: &str) {
        self.vault
            .set(
                &legacy_slot(),
                &serde_json::json!({"endpoint":origin,"key":KEY}).to_string(),
            )
            .unwrap();
    }
}

#[test]
fn preset_catalog_matches_every_settings_address_style_and_plan() {
    let source = include_str!("../../../src/features/settings/assistantPresets.ts");
    let source = source
        .split_once("export const ASSISTANT_PRESETS: AssistantPreset[] = [")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    let pattern =
        regex::Regex::new(r#"\bid: "([^"]+)"|\b(plan): \{|\bprovider: "([^"]+)", baseUrl: "([^"]+)""#).unwrap();
    let mut id = String::new();
    let mut plan = false;
    let mut count = 0;
    for found in pattern.captures_iter(source) {
        if let Some(preset) = found.get(1) {
            id = preset.as_str().into();
            plan = false;
        } else if found.get(2).is_some() {
            plan = true;
        } else {
            let route = Route::from_endpoint(&found[3], &found[4]).unwrap();
            assert_eq!(
                (route.preset_id(), route.plan()),
                (Some(id.as_str()), plan),
                "{}",
                &found[4]
            );
            assert_eq!(route.base_url(), &found[4]);
            count += 1;
        }
    }
    assert_eq!(count, PRESETS.len());
    for url in [
        "https://api.deepseek.com.evil.test",
        "https://open.bigmodel.cn/API/paas/v4",
        "https://api.deepseek.com/proxy",
    ] {
        assert!(Route::from_endpoint("openai", url).unwrap().preset_id().is_none());
    }
    for url in [
        "https://a@b.test",
        "https://@b.test/",
        "https://a.test?q",
        "http://a.test",
        "https://a.test/#frag",
        "https://a.test/\n",
    ] {
        assert!(Route::from_endpoint("openai", url).is_err(), "{url}");
    }
    assert!(Route::Preset {
        preset_id: "zhipu".into(),
        plan: false,
        style: "openai".into(),
        base_url: PLAN.into()
    }
    .validate()
    .is_err());
}

#[test]
fn migration_resumes_at_each_boundary_and_never_persists_secrets() {
    for cut in 0..=5 {
        let f = Fixture::new(BASE);
        f.legacy(ORIGIN);
        let store = f.store();
        let config = f.state.snapshot().unwrap().config;
        let mut journal = Journal::new();
        let v2 = AssistantConfigV2::migrated(&config, &journal.id).unwrap();
        let profile = v2.default_profile().unwrap();
        if cut >= 1 {
            store.write_journal(&journal).unwrap();
        }
        if cut >= 2 {
            store.write_key(profile, KEY).unwrap();
        }
        if cut >= 3 {
            journal.phase = Phase::Verified;
            store.write_journal(&journal).unwrap();
        }
        if cut >= 4 {
            store.persist(&v2).unwrap();
        }
        if cut >= 5 {
            f.vault.remove(&legacy_slot()).unwrap();
        }
        if cut >= 1 {
            assert!(!fs::read_to_string(store.journal_path()).unwrap().contains(KEY));
        }
        let restored = store.load().unwrap();
        let saved = restored.default_profile().unwrap();
        if cut >= 1 {
            assert_eq!(saved.id, journal.id);
        }
        assert_eq!(saved.route.base_url(), BASE);
        assert_eq!(saved.route.preset_id(), Some("zhipu"));
        assert_eq!(saved.thinking, Effort::Auto);
        assert_eq!(saved.name, "Lumen");
        assert!(!saved.route.plan());
        assert_eq!(saved.model, "glm-5.2");
        let cfg = f.state.snapshot().unwrap().config;
        assert_eq!(cfg.assistant_mcp_port, 12000);
        assert_eq!(cfg.assistant_permission, "controlled");
        assert!(!cfg.assistant_proactive);
        assert!(f.vault.get(&legacy_slot()).unwrap().is_none());
        assert!(!store.journal_path().exists());
        assert!(!fs::read_to_string(f.state.data_dir.join("state.json"))
            .unwrap()
            .contains(KEY));
        for _ in 0..2 {
            assert_eq!(store.load().unwrap(), restored);
            assert_eq!(store.read_key(&saved.id).unwrap().unwrap().key, KEY);
            assert!(!serde_json::to_string(&store.describe(restored.clone()).unwrap())
                .unwrap()
                .contains(KEY));
        }
    }
}

#[test]
fn migration_keeps_newer_or_unreadable_records_and_retries_retirement() {
    let f = Fixture::new(BASE);
    let store = f.store();
    f.legacy(ORIGIN);
    let journal = Journal::new();
    store.write_journal(&journal).unwrap();
    let config = AssistantConfigV2::migrated(&f.state.snapshot().unwrap().config, &journal.id).unwrap();
    store.write_key(config.default_profile().unwrap(), "newer").unwrap();
    store.load().unwrap();
    assert_eq!(store.read_key(&journal.id).unwrap().unwrap().key, "newer");
    assert!(f.vault.get(&legacy_slot()).unwrap().is_some());
    let f = Fixture::new(BASE);
    let store = f.store();
    f.legacy(ORIGIN);
    f.vault.locked.lock().unwrap().insert(legacy_slot());
    store.load().unwrap();
    assert!(store.journal_path().exists());
    f.vault.locked.lock().unwrap().clear();
    store.load().unwrap();
    assert!(!store.journal_path().exists());
    assert!(f.vault.get(&legacy_slot()).unwrap().is_none());
}

#[test]
fn quarantine_is_separate_and_origin_checked() {
    for (case, status) in [
        ("bare", "unconfirmed"),
        ("elsewhere", "elsewhere"),
        ("damaged", "unreadable"),
    ] {
        let f = Fixture::new(BASE);
        let store = f.store();
        match case {
            "bare" => f.vault.set(&legacy_slot(), KEY).unwrap(),
            "elsewhere" => f.legacy("https://elsewhere.test"),
            _ => {
                f.legacy(ORIGIN);
                f.vault.broken.lock().unwrap().insert(legacy_slot());
            }
        }
        let config = store.load().unwrap();
        let p = config.default_profile().unwrap();
        let list = store.describe(config.clone()).unwrap();
        assert_eq!(list.statuses[0].key_state, "missing");
        assert_eq!(list.legacy.unwrap().key_state, status);
        let confirm = |origin: &str| Change::ConfirmLegacy {
            id: p.id.clone(),
            revision: p.revision,
            expected_origin: origin.into(),
        };
        assert!(store.edit(confirm("https://wrong.test")).is_err());
        assert!(store.read_key(&p.id).unwrap().is_none());
        assert_eq!(store.edit(confirm(ORIGIN)).is_ok(), case == "bare");
        assert_eq!(f.vault.stored(&legacy_slot()).unwrap().is_none(), case == "bare");
    }
}

#[test]
fn loopback_migration_listing_snapshot_and_replay_make_no_secret_reads() {
    for base in [
        "http://localhost:11434/v1",
        "https://127.0.0.1:1234/v1",
        "http://[::1]:82/v1",
    ] {
        let f = Fixture::new(base);
        let store = f.store();
        let url = llm::resolve_endpoint_url("openai", base).unwrap();
        f.legacy(&url.origin().ascii_serialization());
        let cfg = store.load().unwrap();
        let p = cfg.default_profile().unwrap();
        f.vault.broken.lock().unwrap().insert(slot(&p.id));
        let snap = store.capture(p.clone(), None).unwrap();
        assert!(store.authorize(&snap, Some(&url)).unwrap().is_none());
        assert_eq!(store.describe(cfg.clone()).unwrap().statuses[0].key_state, "local");
        assert!(store
            .edit(Change::SaveKey {
                id: p.id.clone(),
                revision: p.revision,
                expected_origin: url.origin().ascii_serialization(),
                secret: KEY.into(),
                route: None,
                model: None
            })
            .is_err());
        assert_eq!(f.vault.reads.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn profile_keys_are_isolated_rename_preserves_snapshot_and_deletion_is_retried() {
    let f = Fixture::new(BASE);
    let store = f.store();
    f.legacy(ORIGIN);
    let cfg = store.load().unwrap();
    let p = cfg.default_profile().unwrap();
    let snapshot = store.capture(p.clone(), None).unwrap();
    let url = llm::resolve_models_url("openai", BASE).unwrap();
    store
        .edit(Change::Rename {
            id: p.id.clone(),
            revision: p.revision,
            name: "  X  ".into(),
        })
        .unwrap();
    assert_eq!(store.authorize(&snapshot, Some(&url)).unwrap().as_deref(), Some(KEY));
    let copied = store
        .edit(Change::Duplicate {
            id: p.id.clone(),
            revision: p.revision,
            name: "Y".into(),
        })
        .unwrap();
    let other = &copied.config.profiles[1];
    assert_ne!(other.id, p.id);
    assert_eq!(copied.statuses[1].key_state, "missing");
    assert_eq!(copied.config.profiles[0].name, "X");
    assert!(store
        .edit(Change::Delete {
            id: p.id.clone(),
            revision: p.revision,
            replacement: None
        })
        .is_err());
    f.vault.locked.lock().unwrap().insert(slot(&p.id));
    let list = store
        .edit(Change::Delete {
            id: p.id.clone(),
            revision: p.revision,
            replacement: Some(other.id.clone()),
        })
        .unwrap();
    assert_eq!(list.config.default_profile_id, other.id);
    assert!(store.authorize(&snapshot, None).is_err());
    assert!(store.read_key(&p.id).unwrap().is_some());
    f.vault.locked.lock().unwrap().clear();
    store.load().unwrap();
    assert!(store.read_key(&p.id).unwrap().is_none());
}

#[test]
fn exact_path_changes_and_rotation_require_fresh_authority() {
    let f = Fixture::new(BASE);
    let store = f.store();
    f.legacy(ORIGIN);
    let cfg = store.load().unwrap();
    let p = cfg.default_profile().unwrap();
    let old = store.capture(p.clone(), None).unwrap();
    for base in [
        PLAN,
        "https://open.bigmodel.cn:444/api/paas/v4",
        "https://api.deepseek.com",
    ] {
        assert!(store
            .authorize(&old, Some(&llm::resolve_endpoint_url("openai", base).unwrap()))
            .is_err());
    }
    store.write_key(p, "rotated").unwrap();
    assert!(store.authorize(&old, None).is_err());
    let change = |revision, reuse_key| Change::Update {
        id: p.id.clone(),
        revision,
        route: Route::from_endpoint("openai", PLAN).unwrap(),
        model: "glm-5.2".into(),
        thinking: Effort::Auto,
        reuse_key,
    };
    let updated = store.edit(change(p.revision, false)).unwrap();
    assert_eq!(updated.statuses[0].key_state, "unconfirmed");
    assert!(!updated.statuses[0].ready);
    assert!(store.edit(change(p.revision, true)).is_err());
    let confirmed = store.edit(change(p.revision + 1, true)).unwrap();
    assert!(confirmed.statuses[0].ready);
    assert_eq!(store.read_key(&p.id).unwrap().unwrap().key, "rotated");
}

#[test]
fn corrupt_config_does_not_fall_back_to_legacy() {
    let f = Fixture::new(BASE);
    let cfg = f.store().load().unwrap();
    let mut invalid = cfg.clone();
    invalid.profiles.push(cfg.profiles[0].clone());
    assert!(invalid.validate().is_err());
    invalid = cfg.clone();
    invalid.default_profile_id = Uuid::new_v4().to_string();
    assert!(invalid.validate().is_err());
    invalid = cfg.clone();
    invalid.profiles[0].revision = 1 << 53;
    assert!(invalid.validate().is_err());
    for value in [
        serde_json::Value::Null,
        serde_json::json!({}),
        serde_json::json!(invalid),
    ] {
        assert!(serde_json::from_value::<Config>(serde_json::json!({"assistant":value})).is_err());
    }
}

#[test]
fn stale_settings_cannot_switch_accounts_or_restore_old_routes() {
    let f = Fixture::new(BASE);
    let store = f.store();
    f.legacy(ORIGIN);
    let start = store.load().unwrap();
    let old = f.state.snapshot().unwrap().config;
    let added = store.edit(Change::Create { name: "New".into() }).unwrap();
    let second = &added.config.profiles[1];
    assert_eq!(second.model, "");
    assert!(!added.statuses[1].ready);
    let current = store
        .edit(Change::SetDefault {
            id: second.id.clone(),
            revision: second.revision,
        })
        .unwrap();
    let cfg = f.state.snapshot().unwrap().config;
    let mut stale = old.clone();
    stale.assistant_model = "unrelated".into();
    assert_eq!(merge_settings(&f.state.data_dir, &cfg, &mut stale).unwrap_err(), STALE);
    let mut old_save = old.clone();
    old_save.assistant_proactive = true;
    merge_settings(&f.state.data_dir, &cfg, &mut old_save).unwrap();
    assert!(old_save.assistant_proactive);
    assert_eq!(old_save.assistant.as_ref(), Some(&current.config));
    assert_eq!(old_save.assistant_model, second.model);

    let mut edit = old.clone();
    edit.assistant_base_url = PLAN.into();
    merge_settings(&f.state.data_dir, &old, &mut edit).unwrap();
    let edited = edit.assistant.unwrap();
    assert_ne!(
        start.default_profile().unwrap().revision,
        edited.default_profile().unwrap().revision
    );
    assert!(edited.default_profile().unwrap().route.plan());
    assert_eq!(store.describe(edited).unwrap().statuses[0].key_state, "unconfirmed");
}

#[test]
fn draft_save_checks_revision_and_origin_rollback_preserves_the_previous_key() {
    let f = Fixture::new(BASE);
    let store = f.store();
    let cfg = store.load().unwrap();
    let p = cfg.default_profile().unwrap();
    let save = |revision, origin: &str, secret: &str| Change::SaveKey {
        id: p.id.clone(),
        revision,
        expected_origin: origin.into(),
        secret: secret.into(),
        route: Some(Route::from_endpoint("openai", PLAN).unwrap()),
        model: Some("new-model".into()),
    };
    assert!(store.edit(save(p.revision, "https://wrong.test", KEY)).is_err());
    let updated = store.edit(save(p.revision, ORIGIN, KEY)).unwrap();
    let saved = updated.config.default_profile().unwrap();
    assert!(saved.route.plan());
    assert_eq!(saved.model, "new-model");
    assert!(updated.statuses[0].ready);
    let stale = store.capture(saved.clone(), None).unwrap();
    assert!(store.edit(save(p.revision, ORIGIN, "bad")).is_err());
    let cleared = store
        .edit(Change::ClearKey {
            id: p.id.clone(),
            revision: saved.revision,
        })
        .unwrap();
    assert!(!cleared.statuses[0].ready);
    assert_eq!(cleared.statuses[0].key_state, "missing");
    assert!(store.authorize(&stale, None).is_err());
    let restored = store
        .edit(save(cleared.config.profiles[0].revision, ORIGIN, KEY))
        .unwrap();
    let revision = restored.config.profiles[0].revision;
    // Another process's change makes LauncherState refuse the commit.
    let path = f.state.data_dir.join("state.json");
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b' ');
    fs::write(path, bytes).unwrap();
    assert!(store.edit(save(revision, ORIGIN, "new-key")).is_err());
    assert_eq!(store.read_key(&p.id).unwrap().unwrap().key, KEY);
}

#[test]
fn keyless_local_draft_bypasses_even_an_unreadable_remote_record() {
    let f = Fixture::new(BASE);
    let store = f.store();
    let cfg = store.load().unwrap();
    let p = cfg.default_profile().unwrap();
    f.vault.broken.lock().unwrap().insert(slot(&p.id));
    let before = f.vault.reads.load(Ordering::SeqCst);
    let route = Route::from_endpoint("openai", "http://[::1]:82/v1").unwrap();
    let url = llm::resolve_models_url(route.style(), route.base_url()).unwrap();
    let snap = store.capture(p.clone(), Some((route, p.model.clone()))).unwrap();
    assert!(store.authorize(&snap, Some(&url)).unwrap().is_none());
    assert_eq!(f.vault.reads.load(Ordering::SeqCst), before);
    let _install = f.state.operation.try_lock().unwrap();
    let local = draft(&f.state, &p.id, p.revision, snap.profile.route.clone(), p.model.clone()).unwrap();
    assert!(local.key_for(&f.state, &url).unwrap().is_none());
    assert!(local.check(&f.state).is_ok());
}

#[cfg(windows)]
#[test]
fn protected_slots_quarantine_journal_and_cleanup_markers_follow_reset() {
    let f = Fixture::new(BASE);
    let vault = SecretStore::new(f.state.data_dir.clone());
    vault.set(&legacy_slot(), KEY).unwrap();
    let store = Store {
        state: &f.state,
        vault: &vault,
    };
    let cfg = store.load().unwrap();
    let first = cfg.default_profile().unwrap();
    let second = store
        .edit(Change::Duplicate {
            id: first.id.clone(),
            revision: first.revision,
            name: "Copy".into(),
        })
        .unwrap();
    for p in &second.config.profiles {
        store.write_key(p, KEY).unwrap();
        let raw = vault.stored(&slot(&p.id)).unwrap().unwrap();
        assert!(!raw.windows(KEY.len()).any(|part| part == KEY.as_bytes()));
    }
    store.write_journal(&Journal::new()).unwrap();
    store.schedule_delete(&Uuid::new_v4().to_string()).unwrap();
    for committed in [false, true] {
        let aside = crate::secrets::SetAside::take(&f.state.data_dir, &Default::default())
            .unwrap()
            .unwrap();
        let mut discarded = std::collections::BTreeSet::new();
        if committed {
            discarded.insert(aside.name());
        }
        crate::secrets::recover(&f.state.data_dir, &discarded);
        for p in &second.config.profiles {
            assert_eq!(store.read_key(&p.id).unwrap().is_none(), committed);
        }
        assert_eq!(vault.get(&legacy_slot()).unwrap().is_none(), committed);
        assert_eq!(!store.journal_path().exists(), committed);
        assert_eq!(
            fs::read_dir(f.state.data_dir.join("secrets"))
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("assistant-remove-")),
            !committed
        );
    }
}

#[test]
fn a_model_only_settings_edit_preserves_explicit_custom_routing() {
    let f = Fixture::new(BASE);
    let store = f.store();
    let initial = store.load().unwrap();
    let p = initial.default_profile().unwrap();
    let changed = store
        .edit(Change::Update {
            id: p.id.clone(),
            revision: p.revision,
            route: Route::Custom {
                style: "openai".into(),
                base_url: BASE.into(),
            },
            model: p.model.clone(),
            thinking: Effort::Auto,
            reuse_key: false,
        })
        .unwrap();
    let current = f.state.snapshot().unwrap().config;
    let mut incoming = current.clone();
    incoming.assistant_model = "other".into();
    merge_settings(&f.state.data_dir, &current, &mut incoming).unwrap();
    assert_eq!(
        incoming.assistant.unwrap().profiles[0].route,
        changed.config.profiles[0].route
    );
}

#[test]
fn a_legacy_destination_with_a_blank_model_remains_unconfigured() {
    let f = Fixture::new("");
    let mut config = f.state.snapshot().unwrap().config;
    config.assistant_model.clear();
    config.assistant_provider = "anthropic".into();
    let migrated = AssistantConfigV2::migrated(&config, &Uuid::new_v4().to_string()).unwrap();
    let p = migrated.default_profile().unwrap();
    assert_eq!(p.route.base_url(), "https://api.anthropic.com");
    assert_eq!(p.route.preset_id(), Some("anthropic"));
    assert_eq!(p.model, "");
    assert!(!f.store().describe(migrated).unwrap().statuses[0].ready);
}

#[test]
fn interrupted_staging_never_reactivates_a_superseded_credential() {
    for case in [
        "cleared",
        "bare",
        "changed",
        "other-origin",
        "unreadable",
        "local",
        "bad-stage",
    ] {
        let f = Fixture::new(BASE);
        let store = f.store();
        let mut journal = Journal::new();
        let initial = AssistantConfigV2::migrated(&f.state.snapshot().unwrap().config, &journal.id).unwrap();
        store.write_key(initial.default_profile().unwrap(), KEY).unwrap();
        journal.phase = Phase::Verified;
        store.write_journal(&journal).unwrap();
        let staged = f.vault.stored(&slot(&journal.id)).unwrap();
        match case {
            "cleared" => {}
            "bare" => f.vault.set(&legacy_slot(), KEY).unwrap(),
            "changed" => f
                .vault
                .set(
                    &legacy_slot(),
                    &serde_json::json!({"endpoint":ORIGIN,"key":"changed"}).to_string(),
                )
                .unwrap(),
            "other-origin" => f.legacy("https://elsewhere.test"),
            "unreadable" => {
                f.legacy(ORIGIN);
                f.vault.broken.lock().unwrap().insert(legacy_slot());
            }
            "bad-stage" => {
                f.legacy(ORIGIN);
                f.vault.broken.lock().unwrap().insert(slot(&journal.id));
            }
            "local" => {
                f.legacy(ORIGIN);
                f.state
                    .update(|data| {
                        data.config.assistant_base_url = "http://localhost:11434/v1".into();
                        Ok(())
                    })
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let source = f.vault.stored(&legacy_slot()).unwrap();
        let before = f.vault.reads.load(Ordering::SeqCst);
        let cfg = store.load().unwrap();
        assert_eq!(store.load().unwrap(), cfg);
        let p = cfg.default_profile().unwrap();
        assert_ne!(p.id, journal.id, "{case}");
        assert_eq!(f.vault.stored(&slot(&journal.id)).unwrap(), staged);
        assert_eq!(f.vault.stored(&legacy_slot()).unwrap(), source);
        if case == "local" {
            assert_eq!(before, f.vault.reads.load(Ordering::SeqCst));
            let remote = store
                .edit(Change::Update {
                    id: p.id.clone(),
                    revision: p.revision,
                    route: Route::from_endpoint("openai", BASE).unwrap(),
                    model: p.model.clone(),
                    thinking: Effort::Auto,
                    reuse_key: false,
                })
                .unwrap();
            assert_eq!(remote.statuses[0].key_state, "missing");
        }
        let active = store.load().unwrap().default_profile().unwrap().clone();
        let snap = store.capture(active, None).unwrap();
        assert!(store.authorize(&snap, None).is_err(), "{case}");
    }
}

#[test]
fn interrupted_profile_key_edits_restore_the_committed_credential() {
    for clear in [false, true] {
        let f = Fixture::new(BASE);
        f.legacy(ORIGIN);
        let config = f.store().load().unwrap();
        let p = config.default_profile().unwrap();
        let target = slot(&p.id);
        let previous = f.vault.stored(&target).unwrap().unwrap();
        *f.vault.interrupt.lock().unwrap() = Some(target.clone());
        let change = if clear {
            Change::ClearKey {
                id: p.id.clone(),
                revision: p.revision,
            }
        } else {
            Change::SaveKey {
                id: p.id.clone(),
                revision: p.revision,
                expected_origin: "https://new.test".into(),
                secret: "replacement".into(),
                route: Some(Route::from_endpoint("openai", "https://new.test/v1").unwrap()),
                model: None,
            }
        };
        let cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.store().edit(change)));
        assert!(cut.is_err());
        // A scanner may also prevent rollback. The replacement cannot be
        // dispatched or mistaken for a later Settings edit while waiting.
        f.vault.locked.lock().unwrap().insert(target.clone());
        assert!(f.store().load().is_err());
        assert!(f.store().capture(p.clone(), None).is_err());
        let current = f.state.snapshot().unwrap().config;
        let mut draft = current.clone();
        draft.assistant_model = "other".into();
        assert!(merge_settings(&f.state.data_dir, &current, &mut draft).is_err());
        f.vault.locked.lock().unwrap().clear();
        for _ in 0..2 {
            assert_eq!(f.store().load().unwrap(), config);
            assert!(f.vault.stored(&target).unwrap().as_ref() == Some(&previous));
            assert!(f.store().describe(config.clone()).unwrap().statuses[0].ready);
        }
    }
}

#[test]
fn migration_retires_a_locked_legacy_copy_after_clear_or_rotation() {
    for action in ["clear", "rotate", "superseded"] {
        let f = Fixture::new(BASE);
        f.legacy(ORIGIN);
        f.vault.locked.lock().unwrap().insert(legacy_slot());
        let config = f.store().load().unwrap();
        let p = config.default_profile().unwrap();
        let change = if action == "rotate" {
            Change::SaveKey {
                id: p.id.clone(),
                revision: p.revision,
                expected_origin: ORIGIN.into(),
                secret: "replacement".into(),
                route: None,
                model: None,
            }
        } else {
            Change::ClearKey {
                id: p.id.clone(),
                revision: p.revision,
            }
        };
        let edited = f.store().edit(change).unwrap();
        assert!(f.vault.stored(&legacy_slot()).unwrap().is_some());
        assert!(edited.legacy.is_none());
        if action == "superseded" {
            f.legacy("https://new.test");
        }
        f.vault.locked.lock().unwrap().clear();
        for _ in 0..2 {
            assert_eq!(f.store().load().unwrap(), edited.config);
            assert_eq!(
                f.vault.stored(&legacy_slot()).unwrap().is_some(),
                action == "superseded"
            );
            assert!(!f.store().journal_path().exists());
        }
    }
}

#[test]
fn interrupted_edit_cleanup_keeps_the_newly_committed_key_or_clear() {
    for clear in [false, true] {
        let f = Fixture::new(BASE);
        f.legacy(ORIGIN);
        let store = f.store();
        let config = store.load().unwrap();
        let p = config.default_profile().unwrap();
        let old = f.vault.stored(&slot(&p.id)).unwrap().unwrap();
        let change = if clear {
            Change::ClearKey {
                id: p.id.clone(),
                revision: p.revision,
            }
        } else {
            Change::SaveKey {
                id: p.id.clone(),
                revision: p.revision,
                expected_origin: ORIGIN.into(),
                secret: "replacement".into(),
                route: None,
                model: None,
            }
        };
        let saved = store.edit(change).unwrap();
        let path = KeyEdit::path(&f.state.data_dir);
        store
            .write_record(
                &path,
                &KeyEdit {
                    id: p.id.clone(),
                    revision: p.revision + 1,
                    previous: Some(old),
                    retire: None,
                },
            )
            .unwrap();
        for _ in 0..2 {
            assert_eq!(store.load().unwrap(), saved.config);
            assert!(!path.exists());
            let key = store.read_key(&p.id).unwrap().map(|k| k.key);
            assert_eq!(key.as_deref(), (!clear).then_some("replacement"));
        }
    }
}

#[test]
fn older_launcher_mirror_change_blocks_the_previous_destination() {
    let f = Fixture::new(BASE);
    f.legacy(ORIGIN);
    let store = f.store();
    let old = store.load().unwrap();
    let p = old.default_profile().unwrap();
    let snapshot = store.capture(p.clone(), None).unwrap();
    f.state
        .update(|data| {
            data.config.assistant_base_url = "http://localhost:11434/v1".into();
            data.config.assistant_model = "local".into();
            Ok(())
        })
        .unwrap();
    let list = store.describe(store.load().unwrap()).unwrap();
    assert!(list.config.needs_default_confirmation);
    assert_eq!(list.config.default_profile().unwrap().model, "local");
    assert!(list
        .statuses
        .iter()
        .all(|s| !s.ready && s.not_ready_reason == Some("confirmDefault")));
    assert_eq!(store.load().unwrap(), list.config);
    assert!(store.capture(p.clone(), None).is_err());
    assert!(store.authorize(&snapshot, None).is_err());
    assert_eq!(store.read_key(&p.id).unwrap().unwrap().key, KEY);
    let mut saved = f.state.snapshot().unwrap().config;
    let current = saved.clone();
    merge_settings(&f.state.data_dir, &current, &mut saved).unwrap();
    assert_eq!(saved.assistant_model, "local");
    let restored = store
        .edit(Change::SetDefault {
            id: p.id.clone(),
            revision: p.revision,
        })
        .unwrap();
    assert!(restored.statuses[0].ready);
    assert!(restored.config.profiles.iter().any(|p| p.model == "local"));
}

#[test]
fn matching_retained_legacy_key_is_confirmable_after_leaving_loopback() {
    for clear in [false, true] {
        let f = Fixture::new("http://localhost:11434/v1");
        f.legacy(ORIGIN);
        let store = f.store();
        let old = store.load().unwrap();
        let p = old.default_profile().unwrap();
        let list = store
            .edit(Change::Update {
                id: p.id.clone(),
                revision: p.revision,
                route: Route::from_endpoint("openai", BASE).unwrap(),
                model: "glm-5.2".into(),
                thinking: Effort::Auto,
                reuse_key: false,
            })
            .unwrap();
        let info = list.legacy.unwrap();
        assert_eq!(info.key_origin.as_deref(), Some(ORIGIN));
        assert_eq!(info.key_state, "unconfirmed");
        let current = list.config.default_profile().unwrap();
        let next = if clear {
            Change::ClearLegacy
        } else {
            Change::ConfirmLegacy {
                id: p.id.clone(),
                revision: current.revision,
                expected_origin: ORIGIN.into(),
            }
        };
        let final_list = store.edit(next).unwrap();
        assert!(final_list.legacy.is_none());
        assert_eq!(final_list.statuses[0].ready, !clear);
    }
}

#[test]
fn migrated_streaming_effort_explains_the_required_off_choice() {
    let f = Fixture::new("https://dashscope.aliyuncs.com/compatible-mode/v1");
    f.state
        .update(|data| {
            data.config.assistant_model = "qwen3.5-27b".into();
            Ok(())
        })
        .unwrap();
    f.legacy("https://dashscope.aliyuncs.com");
    let store = f.store();
    let list = store.describe(store.load().unwrap()).unwrap();
    assert!(!list.statuses[0].ready);
    let status = serde_json::to_value(&list.statuses[0]).unwrap();
    assert_eq!(status["notReadyReason"], "unsupportedEffort");
    assert_eq!(status["recoveryEffort"], "off");
    let p = list.config.default_profile().unwrap();
    let updated = store
        .edit(Change::Update {
            id: p.id.clone(),
            revision: p.revision,
            route: p.route.clone(),
            model: p.model.clone(),
            thinking: Effort::Off,
            reuse_key: false,
        })
        .unwrap();
    assert!(updated.statuses[0].ready);
}

// A verified migration written before the source fingerprint was introduced.
fn old_verified(f: &Fixture) -> AssistantConfigV2 {
    f.legacy(ORIGIN);
    let store = f.store();
    let config = store.load().unwrap();
    f.legacy(ORIGIN);
    let id = &config.default_profile_id;
    let json = serde_json::json!({"version":2,"id":id,"phase":"verified"});
    fs::write(store.journal_path(), json.to_string()).unwrap();
    config
}

#[test]
fn old_verified_journal_keeps_ambiguous_evidence_until_explicit_clear() {
    for scenario in ["cleared", "rotated", "removed", "superseded"] {
        let f = Fixture::new(BASE);
        let mut config = old_verified(&f);
        let store = f.store();
        let p = config.default_profile().unwrap().clone();
        match scenario {
            "cleared" => f.vault.remove(&slot(&p.id)).unwrap(),
            "rotated" => store.write_key(&p, "different").unwrap(),
            "removed" => {
                let id = Uuid::new_v4().to_string();
                config.profiles[0].id = id.clone();
                config.default_profile_id = id;
                f.vault.remove(&slot(&p.id)).unwrap();
                store.persist(&config).unwrap();
            }
            _ => f.legacy("https://elsewhere.test"),
        }
        let original = f.vault.stored(&legacy_slot()).unwrap();
        for _ in 0..2 {
            assert_eq!(store.load().unwrap(), config);
            assert!(store.journal_path().exists(), "{scenario}");
            assert!(original == f.vault.stored(&legacy_slot()).unwrap());
            let list = store.describe(config.clone()).unwrap();
            assert!(list.legacy.is_none());
            assert!(list.cleanup_pending && list.retirement_needs_review);
            assert_eq!(serde_json::to_value(&list).unwrap()["retirementProfileId"], p.id);
        }
        store.edit(Change::ClearLegacy).unwrap();
        store.load().unwrap();
        assert!(!store.journal_path().exists());
        assert!(f.vault.stored(&legacy_slot()).unwrap().is_none());
    }
}

#[test]
fn old_verified_journal_upgrades_before_a_locked_clear() {
    let f = Fixture::new(BASE);
    let config = old_verified(&f);
    let store = f.store();
    f.vault.locked.lock().unwrap().insert(legacy_slot());
    let p = config.default_profile().unwrap();
    store
        .edit(Change::ClearKey {
            id: p.id.clone(),
            revision: p.revision,
        })
        .unwrap();
    assert!(store.journal().unwrap().unwrap().source.is_some());
    f.vault.locked.lock().unwrap().clear();
    store.load().unwrap();
    assert!(f.vault.stored(&legacy_slot()).unwrap().is_none());
    assert!(!store.journal_path().exists());
}

#[test]
fn old_verified_journal_preserves_proof_on_a_transient_read_error() {
    let f = Fixture::new(BASE);
    let config = old_verified(&f);
    let store = f.store();
    let p = config.default_profile().unwrap();
    f.vault.broken.lock().unwrap().insert(slot(&p.id));
    assert_eq!(store.load().unwrap(), config);
    assert!(store
        .edit(Change::ClearKey {
            id: p.id.clone(),
            revision: p.revision
        })
        .is_err());
    assert!(store.journal_path().exists());
    f.vault.broken.lock().unwrap().clear();
    store.load().unwrap();
    assert!(!store.journal_path().exists());
    assert!(store.read_key(&p.id).unwrap().is_some());
}

#[test]
fn old_verified_journal_uses_the_stored_binding_after_a_route_change() {
    for base in ["http://localhost:11434/v1", "https://different.test/v1", PLAN] {
        let f = Fixture::new(BASE);
        let mut config = old_verified(&f);
        let store = f.store();
        let p = &mut config.profiles[0];
        p.route = Route::from_endpoint("openai", base).unwrap();
        p.revise().unwrap();
        store.persist(&config).unwrap();
        f.vault.locked.lock().unwrap().insert(legacy_slot());
        let loaded = store.load().unwrap();
        assert_eq!(loaded, config);
        assert!(store.journal().unwrap().unwrap().source.is_some());
        f.vault.locked.lock().unwrap().clear();
        assert_eq!(store.load().unwrap(), config);
        assert!(f.vault.stored(&legacy_slot()).unwrap().is_none());
        assert_eq!(
            store.read_key(&config.default_profile_id).unwrap().unwrap().origin,
            ORIGIN
        );
        assert!(!store.journal_path().exists());
    }
}

#[cfg(windows)]
#[test]
fn a_scanner_lock_after_commit_returns_the_new_revision_and_retries_cleanup() {
    for clear in [false, true] {
        let f = Fixture::new(BASE);
        let store = f.store();
        f.legacy(ORIGIN);
        let config = store.load().unwrap();
        let p = config.default_profile().unwrap();
        let path = KeyEdit::path(&f.state.data_dir);
        *f.vault.scan_on_change.lock().unwrap() = Some(path.clone());
        let change = if clear {
            Change::ClearKey {
                id: p.id.clone(),
                revision: p.revision,
            }
        } else {
            Change::SaveKey {
                id: p.id.clone(),
                revision: p.revision,
                expected_origin: ORIGIN.into(),
                secret: "replacement".into(),
                route: None,
                model: None,
            }
        };
        let result = store.edit(change).expect("committed revision must reach Settings");
        let committed = result.config.default_profile().unwrap();
        assert_eq!(committed.revision, p.revision + 1);
        assert_eq!(serde_json::to_value(&result).unwrap()["cleanupPending"], true);
        assert!(path.exists());
        let copy = path.with_extension("scanner.tmp");
        fs::copy(&path, &copy).unwrap();
        for _ in 0..2 {
            assert_eq!(store.load().unwrap(), result.config);
            let snapshot = store.capture(committed.clone(), None).unwrap();
            assert_eq!(store.authorize(&snapshot, None).is_ok(), !clear);
        }
        drop(f.vault.scanner.lock().unwrap().take());
        let list = store.describe(store.load().unwrap()).unwrap();
        assert!(!path.exists());
        assert_eq!(serde_json::to_value(&list).unwrap()["cleanupPending"], false);
        assert_eq!(list.config, result.config);
        assert_eq!(list.statuses[0].ready, !clear);
        assert!(copy.is_file());
    }
}

#[cfg(windows)]
#[test]
fn a_scanner_lock_on_retirement_is_retryable_after_commit() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new(BASE);
    let config = old_verified(&f);
    let store = f.store();
    let mut journal = store.journal().unwrap().unwrap();
    journal.source = store.legacy_fingerprint().unwrap();
    store.write_journal(&journal).unwrap();
    let scanner = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(store.journal_path())
        .unwrap();
    let list = store.describe(store.load().unwrap()).unwrap();
    assert_eq!(list.config, config);
    assert!(list.cleanup_pending && !list.retirement_needs_review);
    assert!(f.vault.stored(&legacy_slot()).unwrap().is_none());
    assert!(store.journal_path().exists());
    drop(scanner);
    let list = store.describe(store.load().unwrap()).unwrap();
    assert!(!list.cleanup_pending);
    assert_eq!(list.config, config);
}

#[test]
fn confirm_default_names_the_exact_saved_and_recovered_profiles_across_restart() {
    let f = Fixture::new(BASE);
    let store = f.store();
    let original = store.load().unwrap();
    let list = store
        .edit(Change::Duplicate {
            id: original.default_profile_id.clone(),
            revision: 1,
            name: "Saved account".into(),
        })
        .unwrap();
    let id = list.config.profiles[1].id.clone();
    store
        .edit(Change::SetDefault {
            id: id.clone(),
            revision: 1,
        })
        .unwrap();
    store
        .edit(Change::SaveKey {
            id: id.clone(),
            revision: 1,
            expected_origin: ORIGIN.into(),
            secret: KEY.into(),
            route: None,
            model: None,
        })
        .unwrap();
    f.state
        .update(|data| {
            data.config.assistant_base_url = "http://localhost:11434/v1".into();
            data.config.assistant_model = "local".into();
            Ok(())
        })
        .unwrap();
    for _ in 0..2 {
        let list = store.describe(store.load().unwrap()).unwrap();
        let json = serde_json::to_value(&list).unwrap();
        let pair = &json["defaultConfirmation"];
        assert_eq!(pair["saved"]["id"], id);
        assert_eq!(pair["saved"]["name"], "Saved account");
        assert_eq!(pair["saved"]["host"], "open.bigmodel.cn");
        assert_eq!(pair["saved"]["model"], "glm-5.2");
        assert_eq!(pair["saved"]["revision"], 2);
        assert_eq!(pair["recovered"]["id"], list.config.default_profile_id);
        assert_eq!(pair["recovered"]["host"], "localhost:11434");
        assert_eq!(pair["recovered"]["model"], "local");
        assert_eq!(pair["recovered"]["name"], "Recovered settings");
        assert!(!json.to_string().contains(KEY));
        assert!(!pair.to_string().contains("key"));
        let bytes = fs::read(f.state.data_dir.join("state.json")).unwrap();
        let disk: Persisted = serde_json::from_slice(crate::storage::json_body(&bytes)).unwrap();
        let reloaded = disk.config.assistant.unwrap();
        assert_eq!(reloaded.saved_default_profile_id.as_deref(), Some(id.as_str()));
        assert_eq!(
            &serde_json::to_value(reloaded.default_confirmation().unwrap()).unwrap(),
            pair
        );
    }
    let restored = store.edit(Change::SetDefault { id, revision: 2 }).unwrap();
    assert!(serde_json::to_value(restored).unwrap()["defaultConfirmation"].is_null());
}

#[test]
fn older_pending_conflicts_do_not_guess_the_previous_default() {
    let f = Fixture::new(BASE);
    let mut config = f.store().load().unwrap();
    let mut old = config.profiles[0].clone();
    old.id = Uuid::new_v4().to_string();
    config.profiles.push(old.clone());
    config.needs_default_confirmation = true;
    let one = config.default_confirmation().unwrap().unwrap();
    assert_eq!(one.saved.unwrap().id, old.id);
    old.id = Uuid::new_v4().to_string();
    config.profiles.push(old);
    let several = config.default_confirmation().unwrap().unwrap();
    assert!(several.saved.is_none());
    assert_eq!(several.candidates.len(), 2);
    assert!(several.candidates.iter().all(|p| p.id != several.recovered.id));
}
