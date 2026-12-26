//! Curated launcher tools exposed to Lumen (the built-in assistant) and the local MCP server.
//! Every tool operates strictly through existing validated launcher state and helpers:
//! never arbitrary shell commands, never arbitrary filesystem paths, never stored secrets,
//! and never destructive file/world/account/instance deletions.

use crate::{
    downloads::{AdmissionCheck, DownloadControl, RetrySnapshot},
    instance_loader::{LoaderSwitchBackup, plan_loader_switch, switch_instance_loader},
    instances::InstanceLoaderChange, running_games::GameRegistry, server_manager::ServerRegistry,
    state::LauncherState,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet, future::Future, pin::Pin,
    sync::{Arc, Mutex, PoisonError, atomic::{AtomicBool, AtomicU64, Ordering}},
    task::{Context, Poll, Wake, Waker},
};

/// Returned when an action that refuses to wait finds the operation lock taken.
pub(crate) const OPERATION_BUSY: &str = "已有安装或启动准备任务运行，请等待完成";

/// Declared from the least access to the most, so tiers compare by how much they allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionTier {
    ReadOnly,
    Controlled,
    FullAccess,
}

impl PermissionTier {
    pub fn parse(value: &str) -> Self {
        match value {
            "controlled" => Self::Controlled,
            "fullAccess" => Self::FullAccess,
            _ => Self::ReadOnly,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "readOnly",
            Self::Controlled => "controlled",
            Self::FullAccess => "fullAccess",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolTier {
    ReadOnly,
    Controlled,
}

impl ToolTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "readOnly",
            Self::Controlled => "controlled",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub tier: ToolTier,
    pub input_schema: Value,
}

impl ToolSpec {
    pub(super) fn argument_error(&self, arguments: &Value) -> Option<String> {
        let Some(args) = arguments.as_object() else {
            return Some("Tool arguments must be a JSON object.".into());
        };
        if let Some(reason) = refusal_before_approval(self.name, arguments) {
            return Some(reason);
        }
        if let Some(required) = self.input_schema["required"].as_array() {
            for key in required.iter().filter_map(Value::as_str) {
                if !args.contains_key(key) {
                    return Some(format!("Missing required parameter '{key}'."));
                }
            }
        }
        // Every tool in the catalog accepts a closed object of scalar fields.
        for (key, value) in args {
            let Some(field) = self.input_schema["properties"].get(key) else {
                return Some(format!("Unknown parameter '{key}'."));
            };
            let valid = match field["type"].as_str() {
                Some("string") => value.is_string()
                    && field["enum"].as_array().is_none_or(|choices| choices.contains(value)),
                Some("boolean") => value.is_boolean(),
                Some("integer") => value.as_i64().is_some_and(|n| {
                    field["minimum"].as_i64().is_none_or(|min| n >= min)
                        && field["maximum"].as_i64().is_none_or(|max| n <= max)
                }),
                _ => false,
            };
            if !valid {
                return Some(format!("Invalid value for parameter '{key}'."));
            }
        }
        None
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSummary {
    pub name: String,
    pub description: String,
    pub tier: String,
}

#[derive(Clone)]
pub struct ToolContext {
    pub state: Arc<LauncherState>,
    pub games: Arc<GameRegistry>,
    pub servers: Arc<ServerRegistry>,
    pub app: Option<tauri::AppHandle>,
    pub mcp_port: Option<u16>,
    /// Set for calls that arrive through the MCP server.
    pub mcp_session: Option<McpSession>,
    pub(super) turn: Option<Arc<crate::turn_signal::Signal>>,
}

/// The MCP server run a call was accepted under. Its writes are refused once that run has
/// stopped, been replaced by a restart, or had its token rotated.
#[derive(Clone, Debug)]
pub struct McpSession {
    generation: u64,
    current: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
    /// Download-list tasks this run's calls queued, cancelled by `cancel_queued`.
    queued: Arc<Mutex<Vec<String>>>,
}

impl McpSession {
    pub(crate) fn new(generation: u64, current: Arc<AtomicU64>, shutdown: Arc<AtomicBool>) -> Self {
        Self {
            generation,
            current,
            shutdown,
            queued: Arc::default(),
        }
    }

    /// The server is still running and has not been stopped or restarted since the call arrived.
    pub(crate) fn is_current(&self) -> bool {
        !self.shutdown.load(Ordering::Acquire)
            && self.current.load(Ordering::Acquire) == self.generation
    }

    /// Remembers a task a call queued in the download list, so that `cancel_queued` cancels it
    /// while it still waits for its turn. When this run has already ended, the task is cancelled
    /// here instead.
    pub(crate) fn track_queued(&self, control: &DownloadControl, id: &str) {
        {
            let mut queued = self.queued.lock().unwrap_or_else(PoisonError::into_inner);
            let waiting = queued_tasks(control);
            queued.retain(|known| waiting.contains(known));
            queued.push(id.to_owned());
        }
        // A stop marks the run ended before it takes the list, so a task added after that
        // finds the run ended here.
        if !self.is_current() {
            cancel_if_queued(control, id);
        }
    }

    /// Cancels every task this run's calls queued that has not started yet. The server calls
    /// this once the run has ended.
    pub(crate) fn cancel_queued(&self, control: &DownloadControl) {
        let tracked = std::mem::take(&mut *self.queued.lock().unwrap_or_else(PoisonError::into_inner));
        for id in tracked {
            cancel_if_queued(control, &id);
        }
    }
}

/// Ids of the download-list tasks still waiting for their turn.
fn queued_tasks(control: &DownloadControl) -> HashSet<String> {
    control
        .list()
        .into_iter()
        .filter(|job| job.status == "queued")
        .map(|job| job.id)
        .collect()
}

fn is_queued(control: &DownloadControl, id: &str) -> bool {
    control
        .list()
        .iter()
        .any(|job| job.id == id && job.status == "queued")
}

fn cancel_if_queued(control: &DownloadControl, id: &str) {
    if is_queued(control, id) {
        control.cancel(id);
    }
}

#[derive(Debug)]
pub enum ToolExecError {
    UnknownTool(String),
    PermissionDenied(String),
    Failed(String),
}

impl ToolExecError {
    pub fn message(&self) -> &str {
        match self {
            Self::UnknownTool(msg) | Self::PermissionDenied(msg) | Self::Failed(msg) => msg,
        }
    }
}

pub fn catalog() -> Vec<ToolSpec> {
    vec![
        // ---- Read-only tools (23) ----
        ToolSpec {
            name: "list_instances",
            description: "List all configured Minecraft instances in Voxelight Launcher (name, version, loader, category, play time, notes, runtime overrides).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "list_installed_versions",
            description: "List installed Minecraft version directories detected in the configured game directory.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "list_accounts",
            description: "List configured player accounts (username, account type, and active selection; never tokens or credentials).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "get_launcher_config",
            description: "Read non-secret launcher settings (game directory, memory mode/limits, download source, proxy modes, appearance preferences, update source).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "get_memory_overview",
            description: "Read system physical RAM, available RAM, the effective allocation mode, the manual amount and the recommended memory (MB). Without instanceId the recommendation is for an unmodded game; for a question about an instance, pass its instanceId. When automaticInputsReadable is false, recommendedMb and modCount are null because the mods folder or system memory could not be read; automatic mode then launches with fallbackMb (the same amount as manualMaxMb), not a recommendation.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string", "description": "Optional registered instance ID." }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "detect_java_runtimes",
            description: "Detect installed Java runtimes available on this machine (path, version, major version, 64-bit flag).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "list_remote_versions",
            description: "Query the official Minecraft version manifest with optional category and search query filters.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "category": { "type": "string", "enum": ["release", "snapshot", "old_beta", "old_alpha"] },
                    "query": { "type": "string", "description": "Optional substring filter on version ID." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30 }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_loader_versions",
            description: "List available mod loader versions (fabric, quilt, forge, neoforge) for a Minecraft game version. OptiFine is not listed: the launcher never downloads it, and the user can only import its installer JAR in the launcher window.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "loader": { "type": "string", "enum": ["fabric", "quilt", "forge", "neoforge"] },
                    "gameVersion": { "type": "string", "description": "Base Minecraft version, e.g. 1.21.1." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30 }
                },
                "required": ["loader", "gameVersion"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_download_tasks",
            description: "List active and recent download or installation tasks with status, stage, error, and retryability.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "list_running_games",
            description: "List Minecraft game processes currently running and managed by Voxelight Launcher.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "list_instance_resources",
            description: "List local mods, resource packs, or shader packs installed inside a registered instance.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "resourceType": { "type": "string", "enum": ["mod", "resourcepack", "shader"] }
                },
                "required": ["instanceId", "resourceType"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_instance_worlds",
            description: "List saved Minecraft worlds inside a registered instance (folder name, display name, version, game mode, size, last played).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": { "instanceId": { "type": "string" } },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_world_datapacks",
            description: "List data packs inside a specific world of a registered instance.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "worldFolder": { "type": "string", "description": "World folder name from list_instance_worlds." }
                },
                "required": ["instanceId", "worldFolder"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_instance_backups",
            description: "List existing verified backups for a registered instance.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": { "instanceId": { "type": "string" } },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "read_instance_log",
            description: "Read the redacted latest.log for this instance. Omit maxLines for all available records. For earlier records pass windowId, nextBeforeLine as beforeLine and nextBeforeChar (if present) as beforeChar. Stop at zero. If the window changed, discard prior pages and restart without a cursor.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "maxLines": { "type": "integer", "minimum": 1, "maximum": 5001 },
                    "windowId": { "type": "string" },
                    "beforeLine": { "type": "integer", "minimum": 1 },
                    "beforeChar": { "type": "integer", "minimum": 1 }
                },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "diagnose_instance",
            description: "Read the redacted crash report or latest log, what Java printed, and what local rules found. finding names the cause and its subject when a rule is sure. Inspect Description and the exception chain. When nextStartChar is present (including zero), pass it as startChar with windowId. If the window changed, discard prior pages and restart without a cursor. sourceTruncated means some file content is outside the local window.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "windowId": { "type": "string" },
                    "startChar": { "type": "integer", "minimum": 0 }
                },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "search_modrinth",
            description: "Search Modrinth for mods, resource packs, shaders, or modpacks by query, version, and loader.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "projectType": { "type": "string", "enum": ["mod", "resourcepack", "shader", "modpack"] },
                    "gameVersion": { "type": "string" },
                    "loader": { "type": "string", "enum": ["fabric", "forge", "neoforge", "quilt"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
                },
                "required": ["query", "projectType"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "check_instance_resource_updates",
            description: "Check which mods, resource packs, or shader packs in a registered instance have updates available. Use this tool to answer what can be updated: it identifies local files by Modrinth hashes and CurseForge fingerprints, lists each available update with its file name, display name, current version, new version, source, project id, new version id, and CurseForge file id when present, and says how many files were checked. It reports plainly when Modrinth failed, when CurseForge was skipped (no CurseForge API key), incomplete, or failed, so a failed or partial check must never be reported as no updates. Files marked manualOnly must be downloaded by hand from projectUrl and cannot be applied with update_instance_resource.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "resourceType": { "type": "string", "enum": ["mod", "resourcepack", "shader"] }
                },
                "required": ["instanceId", "resourceType"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_multiplayer_servers",
            description: "List saved multiplayer server bookmarks (servers.dat) for a registered instance.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": { "instanceId": { "type": "string" } },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_managed_servers",
            description: "List managed local Minecraft servers (name, version, software, port, EULA status, running status).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "read_managed_server_logs",
            description: "Read recent redacted console log lines from a managed local server.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "serverId": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                },
                "required": ["serverId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "check_network_environment",
            description: "Run the on-demand STUN multiplayer network check (IPv4/IPv6 reachability, NAT mapping type, CGNAT suspicion, direct-connect advice).",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },

        ToolSpec {
            name: "detect_local_proxies",
            description: "Inspect the Windows system proxy, environment proxy variables, and local loopback HTTP proxy listeners on common proxy ports without reading credentials.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },

        // ---- Controlled write tools (18) ----
        ToolSpec {
            name: "toggle_instance_resource",
            description: "Enable or disable a specific mod, resource pack, or shader pack file in a registered stopped instance.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "resourceType": { "type": "string", "enum": ["mod", "resourcepack", "shader"] },
                    "fileName": { "type": "string" }
                },
                "required": ["instanceId", "resourceType", "fileName"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "update_instance_resource",
            description: "Apply one available update to a mod, resource pack, or shader pack in a registered stopped instance. Pass the source, fileName, newVersionId, and optional newFileId exactly as returned by check_instance_resource_updates; update_instance_resource requires those ids from that check. The instance must be stopped: a running instance is refused, so tell the player to stop the game first. The update is recorded in resource history and can be rolled back. Call this tool once per resource to update several; one reply can call at most 16 tools, so update more than 16 resources in batches across replies. Do not use it for manualOnly rows; those are downloaded by hand from their project page.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "resourceType": { "type": "string", "enum": ["mod", "resourcepack", "shader"] },
                    "fileName": { "type": "string" },
                    "newVersionId": { "type": "string" },
                    "source": { "type": "string", "enum": ["modrinth", "curseforge"] },
                    "newFileId": { "type": "integer", "minimum": 1, "maximum": 4294967295u64 }
                },
                "required": ["instanceId", "resourceType", "fileName", "newVersionId", "source"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "toggle_world_datapack",
            description: "Enable or disable a data pack inside a world of a registered stopped instance.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "worldFolder": { "type": "string" },
                    "fileName": { "type": "string" }
                },
                "required": ["instanceId", "worldFolder", "fileName"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "create_instance",
            description: "Create a new instance using an already-installed Minecraft version ID.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "versionId": { "type": "string" }
                },
                "required": ["name", "versionId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "update_instance_notes",
            description: "Update the notes and/or category metadata of a registered instance.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "notes": { "type": "string" },
                    "category": { "type": "string" }
                },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "update_instance_settings",
            description: "Update safe runtime settings of a registered instance (name, category, notes, memory mode/limits, window size, game proxy mode, or reset overrides).",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "name": { "type": "string" },
                    "category": { "type": "string" },
                    "notes": { "type": "string" },
                    "memoryMode": { "type": "string", "enum": ["inherit", "auto", "manual"] },
                    "maxMemoryMb": { "type": "integer", "minimum": 512, "maximum": 65536 },
                    "minMemoryMb": { "type": "integer", "minimum": 256, "maximum": 65536 },
                    "clearMinMemory": { "type": "boolean" },
                    "screenWidth": { "type": "integer", "minimum": 320, "maximum": 16384 },
                    "screenHeight": { "type": "integer", "minimum": 240, "maximum": 16384 },
                    "gameProxyMode": { "type": "string", "enum": ["default", "system", "off", "launcher"] },
                    "resetRuntime": { "type": "boolean" }
                },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "backup_instance",
            description: "Create a verified backup archive of a registered stopped instance.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": { "instanceId": { "type": "string" } },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "clone_instance",
            description: "Clone a registered stopped instance into a new instance with a new name.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["instanceId", "name"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "change_instance_loader",
            description: "Change the mod loader of an existing stopped instance (vanilla, fabric, quilt, forge, neoforge). When the loader or its version changes, the launcher first makes an automatic backup of the instance; only the two newest automatic loader-switch backups of an instance are kept, and older ones are deleted. Do not create a second manual backup unless the player explicitly requests one. Worlds, configs and mod files stay in the instance folder, but mods built for another loader may stop working, and worlds opened with a different loader can permanently lose blocks, items, entities and inventories added by mods. OptiFine cannot be installed this way: the user imports its installer JAR in the launcher window.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "loader": { "type": "string", "enum": ["vanilla", "fabric", "quilt", "forge", "neoforge"] },
                    "loaderVersion": { "type": "string" }
                },
                "required": ["instanceId", "loader"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "install_minecraft_version",
            description: "Download and install an official Minecraft game version ID into the game directory.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": { "versionId": { "type": "string" } },
                "required": ["versionId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "install_modrinth_resource",
            description: "Install a Modrinth mod, resource pack, or shader pack (plus required dependencies) into a registered stopped instance.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "projectId": { "type": "string" },
                    "resourceType": { "type": "string", "enum": ["mod", "resourcepack", "shader"] },
                    "resourceVersionId": { "type": "string" }
                },
                "required": ["instanceId", "projectId", "resourceType"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "launch_instance",
            description: "Launch a registered Minecraft instance using the currently selected player account, optionally joining a server address.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "serverAddress": { "type": "string" }
                },
                "required": ["instanceId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "stop_running_game",
            description: "Request a graceful stop of a Minecraft process currently managed by Voxelight Launcher.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": { "gameId": { "type": "string" } },
                "required": ["gameId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "retry_failed_downloads",
            description: "Queue retries for all retryable failed download tasks (game, loader, modpack, mod and resource installs).",
            tier: ToolTier::Controlled,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "clear_unfinished_downloads",
            description: "Clear failed and cancelled download history entries and unreferenced partial files when idle.",
            tier: ToolTier::Controlled,
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "save_multiplayer_server",
            description: "Add a multiplayer server bookmark to a registered instance's servers.dat.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "instanceId": { "type": "string" },
                    "name": { "type": "string" },
                    "address": { "type": "string" },
                    "hideAddress": { "type": "boolean" }
                },
                "required": ["instanceId", "name", "address"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "start_managed_server",
            description: "Start a managed local Minecraft server whose EULA has already been accepted.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": { "serverId": { "type": "string" } },
                "required": ["serverId"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "stop_managed_server",
            description: "Gracefully stop a running managed local Minecraft server.",
            tier: ToolTier::Controlled,
            input_schema: json!({
                "type": "object",
                "properties": { "serverId": { "type": "string" } },
                "required": ["serverId"],
                "additionalProperties": false
            }),
        },
    ]
}

pub fn find_tool(name: &str) -> Option<ToolSpec> {
    catalog().into_iter().find(|spec| spec.name == name)
}

pub fn summaries(permission: PermissionTier) -> Vec<ToolSummary> {
    catalog_for_assistant(permission)
        .into_iter()
        .map(|spec| ToolSummary {
            name: spec.name.to_owned(),
            description: spec.description.to_owned(),
            tier: spec.tier.as_str().to_owned(),
        })
        .collect()
}

/// Tools offered to Lumen according to the active permission tier.
pub fn catalog_for_assistant(permission: PermissionTier) -> Vec<ToolSpec> {
    catalog()
        .into_iter()
        .filter(|spec| match permission {
            PermissionTier::ReadOnly => spec.tier == ToolTier::ReadOnly,
            PermissionTier::Controlled | PermissionTier::FullAccess => true,
        })
        .collect()
}

pub(super) const CRASH_SCOPE: &str = "This check covers only the instance that crashed.";

/// What an automatic crash check needs. Fewer tools leave less to read and less to wander into.
pub fn catalog_for_crash() -> Vec<ToolSpec> {
    const NAMES: [&str; 8] = [
        "diagnose_instance", "read_instance_log", "list_instance_resources", "list_instances",
        "detect_java_runtimes", "check_instance_resource_updates", "search_modrinth", "list_loader_versions",
    ];
    catalog().into_iter().filter(|spec| NAMES.contains(&spec.name) && spec.tier == ToolTier::ReadOnly).collect()
}

/// External MCP clients can invoke write tools only when Full access is explicitly enabled.
pub fn catalog_for_mcp(permission: PermissionTier) -> Vec<ToolSpec> {
    catalog()
        .into_iter()
        .filter(|spec| match permission {
            PermissionTier::FullAccess => true,
            PermissionTier::ReadOnly | PermissionTier::Controlled => {
                spec.tier == ToolTier::ReadOnly
            }
        })
        .collect()
}

fn require_string(args: &Value, key: &str) -> Result<String, ToolExecError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| ToolExecError::Failed(format!("Missing required string parameter '{key}'.")))
}

fn optional_string(args: &Value, key: &str) -> Result<Option<String>, ToolExecError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        _ => Err(ToolExecError::Failed(format!("Parameter '{key}' must be a string."))),
    }
}

fn optional_u32(args: &Value, key: &str) -> Result<Option<u32>, ToolExecError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| ToolExecError::Failed(format!("Parameter '{key}' must be a positive integer."))),
        _ => Err(ToolExecError::Failed(format!("Parameter '{key}' must be an integer."))),
    }
}

fn optional_u64(args: &Value, key: &str) -> Result<Option<u64>, ToolExecError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| ToolExecError::Failed(format!("Parameter '{key}' must be a positive integer."))),
        _ => Err(ToolExecError::Failed(format!("Parameter '{key}' must be an integer."))),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<bool, ToolExecError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(ToolExecError::Failed(format!("Parameter '{key}' must be a boolean."))),
    }
}

fn registered_instance(
    state: &LauncherState,
    instance_id: &str,
) -> Result<crate::models::Instance, ToolExecError> {
    let data = state.snapshot().map_err(ToolExecError::Failed)?;
    data.instances
        .into_iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| ToolExecError::Failed(format!("Instance '{instance_id}' not found.")))
}

/// The main tool returns the list. A child only reports aggregate counts.
pub(super) async fn instance_resources(
    state: &Arc<LauncherState>,
    instance_id: &str,
    resource_type: String,
) -> Result<Vec<crate::resource_catalog::LocalResource>, ToolExecError> {
    let instance = registered_instance(state, instance_id)?;
    crate::local_resources::list_local_resources_for_state(
        state,
        instance.version_id,
        Some(instance.id),
        resource_type,
    )
    .await
    .map_err(ToolExecError::Failed)
}

pub(crate) fn require_app(ctx: &ToolContext) -> Result<&tauri::AppHandle, ToolExecError> {
    ctx.app
        .as_ref()
        .ok_or_else(|| ToolExecError::Failed("This action requires the running desktop launcher window.".into()))
}

/// Why a Controlled tool may not run at `permission`, if it may not.
fn controlled_refusal(
    name: &str,
    permission: PermissionTier,
    explicitly_approved: bool,
) -> Option<String> {
    match permission {
        PermissionTier::ReadOnly => Some(format!(
            "Tool '{name}' modifies launcher state and is blocked in Read-only mode."
        )),
        PermissionTier::Controlled if !explicitly_approved => Some(format!(
            "Tool '{name}' requires explicit user approval in Controlled mode."
        )),
        PermissionTier::Controlled | PermissionTier::FullAccess => None,
    }
}

/// What a call was admitted under: its caller's permission tier at the time and whether the
/// call counts as approved.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Admission {
    pub(super) permission: PermissionTier,
    pub(super) explicitly_approved: bool,
}

/// Checks again, once a write has been admitted and before it changes anything, that it is
/// still allowed: the permission is read from the saved settings and may not be lower than the
/// tier the call was admitted under (a write let in by Full access is not approved by anyone,
/// so it does not run under Controlled), and a call that came through MCP also needs its server
/// to be running with no stop or restart since the call arrived. A Lumen write also needs its
/// turn to be within its deadline.
pub(crate) fn recheck_write(
    ctx: &ToolContext,
    name: &str,
    admitted: Admission,
) -> Result<(), ToolExecError> {
    check_admission(&ctx.state, ctx.mcp_session.as_ref(), ctx.turn.as_deref(), name, admitted)?;
    // The scheduler enforces the deadline up to activation. Later permission
    // checks at process start still use check_admission for an active task.
    if let Some(turn) = &ctx.turn {
        // Protect the worker from cleanup before the final deadline check.
        turn.write_admitted.store(true, Ordering::Release);
        if turn.expired() {
            return Err(turn_expired());
        }
    }
    Ok(())
}

fn turn_expired() -> ToolExecError {
    ToolExecError::PermissionDenied(crate::turn_signal::TURN_EXPIRED.into())
}

fn check_admission(
    state: &LauncherState,
    session: Option<&McpSession>,
    turn: Option<&crate::turn_signal::Signal>,
    name: &str,
    admitted: Admission,
) -> Result<(), ToolExecError> {
    if turn.is_some_and(|turn| turn.stopped()) {
        return Err(ToolExecError::PermissionDenied("Lumen session closed.".into()));
    }
    if session.is_some_and(|session| !session.is_current())
    {
        return Err(ToolExecError::PermissionDenied(format!(
            "Tool '{name}' was not run because the MCP server it was called through has been stopped or restarted, or its token was rotated."
        )));
    }
    let live = state
        .snapshot()
        .map(|data| PermissionTier::parse(&data.config.assistant_permission))
        .unwrap_or(PermissionTier::ReadOnly);
    // Reading the live tier can wait behind the edit revoking this session.
    if turn.is_some_and(|turn| turn.stopped()) {
        return Err(ToolExecError::PermissionDenied("Lumen session closed.".into()));
    }
    if live < admitted.permission
        || controlled_refusal(name, live, admitted.explicitly_approved).is_some()
    {
        return Err(ToolExecError::PermissionDenied(format!(
            "Tool '{name}' was not run because the assistant permission is now {}.",
            live.as_str()
        )));
    }
    Ok(())
}

pub(super) fn queued_admission(ctx: &ToolContext, name: &str, admitted: Admission) -> AdmissionCheck {
    // The scheduler belongs to the state and may retain a queued task indefinitely.
    let state = Arc::downgrade(&ctx.state);
    let session = ctx.mcp_session.clone();
    let turn = ctx.turn.clone();
    let name = name.to_owned();
    Arc::new(move || state.upgrade().is_some_and(|state| {
        check_admission(&state, session.as_ref(), turn.as_deref(), &name, admitted).is_ok()
    }))
}

/// Remembers that it was woken and passes the wake-up on to the task waiting for it.
#[derive(Default)]
struct WakeSignal {
    state: std::sync::Mutex<(bool, Option<Waker>)>,
}

impl WakeSignal {
    /// True once woken; until then `waker` is woken in its place.
    fn woken_or_register(&self, waker: &Waker) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.0 {
            state.1 = Some(waker.clone());
        }
        state.0
    }
}

impl Wake for WakeSignal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let waiting = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.0 = true;
            state.1.take()
        };
        if let Some(waker) = waiting {
            waker.wake();
        }
    }
}

fn poll_with<F: Future + ?Sized>(future: Pin<&mut F>, waker: &Waker) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(waker))
}

pub(super) async fn run_blocking_scan<T: Send + 'static>(
    ctx: &ToolContext,
    scan: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ToolExecError> {
    // Cancelling the await cannot stop blocking filesystem work. Hold
    // capacity inside that work without retaining the transcript or key.
    let turn = ctx.turn.clone();
    let permit = turn.as_ref().and_then(|turn| turn.permit.upgrade());
    let scan = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        // Stop may have returned while the async waiter still owns AbortQueued.
        // Check at admission without holding a lock through the scan.
        if turn.is_some_and(|turn| turn.stopped()) {
            return Err(ToolExecError::PermissionDenied("Lumen session closed.".into()));
        }
        Ok(scan())
    });
    // A child timeout can drop the waiter while the parent is still active.
    // Abort queued jobs. Started blocking jobs retain their permit to exit.
    struct AbortQueued(tokio::task::AbortHandle);
    impl Drop for AbortQueued {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _abort = AbortQueued(scan.abort_handle());
    before_write(ctx, scan)
        .await?
        .map_err(|error| ToolExecError::Failed(format!("Diagnostic scan failed: {error}")))?
}

/// Only the work before admission can be dropped. Once a write has started,
/// keep awaiting its outcome so the caller can account for its effects.
/// The wait ends at Stop or at the turn's deadline.
async fn before_write<T>(ctx: &ToolContext, wait: impl Future<Output = T>) -> Result<T, ToolExecError> {
    let Some(turn) = &ctx.turn else {
        return Ok(wait.await);
    };
    let bounded = async {
        match turn.deadline() {
            Some(deadline) => tokio::time::timeout_at(deadline.into(), wait).await.ok(),
            None => Some(wait.await),
        }
    };
    match turn.until_cancelled(bounded).await {
        Ok(Some(value)) => Ok(value),
        Ok(None) => Err(turn_expired()),
        Err(_) => Err(ToolExecError::PermissionDenied("Lumen session closed.".into())),
    }
}

/// Runs a write whose launcher action asks for the operation lock (`lock().await`) before it
/// awaits anything else, and checks the write again at the moment the lock is handed to it.
///
/// The action is first polled while this call holds the lock, so it checks its arguments and
/// then queues for the lock with a waker of its own. Nothing else wakes an action waiting there:
/// the waker fires when the lock is handed to the action. From then on the lock belongs to the
/// action, which has not written anything until it is polled again, so the check runs under the
/// action's own lock and no other holder can run between the check and the write. A failed
/// check drops the action, which passes the lock on to the next waiter.
async fn run_waiting_write<T>(
    ctx: &ToolContext,
    name: &str,
    admitted: Admission,
    action: impl Future<Output = Result<T, ToolExecError>>,
) -> Result<T, ToolExecError> {
    // Unconstrained, so no cooperative budget can stop the first poll short of the lock.
    let mut action = std::pin::pin!(tokio::task::unconstrained(action));
    let handed = Arc::new(WakeSignal::default());
    {
        let _held = before_write(ctx, ctx.state.operation.lock()).await?;
        if let Poll::Ready(result) = poll_with(action.as_mut(), &Waker::from(handed.clone())) {
            // Refused before it asked for the lock, so nothing was written.
            return result;
        }
    }
    before_write(ctx, std::future::poll_fn(|cx| {
        if handed.woken_or_register(cx.waker()) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }))
    .await?;
    recheck_write(ctx, name, admitted)?;
    action.await
}

pub(super) async fn run_try_lock_write<T, F, Fut>(
    ctx: &ToolContext,
    name: &str,
    admitted: Admission,
    action: F,
) -> Result<T, ToolExecError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, ToolExecError>>,
{
    let _operation = ctx
        .state
        .operation
        .try_lock()
        .map_err(|_| ToolExecError::Failed(OPERATION_BUSY.into()))?;
    recheck_write(ctx, name, admitted)?;
    action().await
}

pub(crate) async fn run_queued_write<T>(
    ctx: &ToolContext,
    name: &str,
    admitted: Admission,
    action: impl Future<Output = Result<T, ToolExecError>>,
) -> Result<T, ToolExecError> {
    recheck_write(ctx, name, admitted)?;
    let task = Arc::new(std::sync::OnceLock::new());
    let reserved = task.clone();
    let session = ctx.mcp_session.clone();
    let turn = ctx.turn.clone();
    let deadline = turn.as_ref().and_then(|turn| turn.deadline());
    let notify = move |control: &DownloadControl, id: &str| {
        let _ = reserved.set(id.to_owned());
        if let Some(session) = &session {
            session.track_queued(control, id);
        }
        if let Some(turn) = &turn {
            turn.reservations.track(control, id, deadline);
        }
    };
    let owner = (queued_admission(ctx, name, admitted), deadline, Box::new(notify) as _);
    let result = crate::downloads::RESERVATION_OWNER.scope(owner, action).await;
    if let Err(error) = &result {
        let started_before_cancel = match task.get() {
            Some(id) => ctx.state.control.list().iter()
                .find(|job| &job.id == id && job.status == "cancelled")
                .map(|job| job.started),
            // An expired immediate start is refused before it has a task ID.
            None => (error.message() == crate::downloads::CANCELLED).then_some(false),
        };
        match started_before_cancel {
            // Expiry only limits admission. Preserve the error from a task that ran.
            Some(true) => check_admission(&ctx.state, ctx.mcp_session.as_ref(), ctx.turn.as_deref(), name, admitted)?,
            Some(false) => recheck_write(ctx, name, admitted)?,
            None => {}
        }
    }
    result
}

/// Why a call is refused from its arguments alone, before anyone is asked to approve it.
pub(crate) fn refusal_before_approval(name: &str, arguments: &Value) -> Option<String> {
    match name {
        "change_instance_loader" | "list_loader_versions" => arguments
            .get("loader")
            .and_then(Value::as_str)
            .and_then(|loader| crate::optifine::refuse_online_optifine(loader).err()),
        _ => None,
    }
}

fn runtime_summary(runtimes: &[crate::models::JavaRuntime], automatic: bool) -> Value {
    if automatic {
        let versions: Vec<_> = runtimes.iter().map(|java| json!({
            "version": java.version, "major": java.major, "is64bit": java.is_64bit,
        })).collect();
        return json!({ "count": versions.len(), "runtimes": versions });
    }
    json!({ "count": runtimes.len(), "runtimes": runtimes })
}

#[test]
fn aurora_automatic_runtime_summary_omits_paths() {
    let runtime = crate::models::JavaRuntime {
        path: r"D:\Aurora\java.exe".into(), version: "21.0.1".into(), major: 21, is_64bit: true,
    };
    let data = runtime_summary(&[runtime], true);
    assert_eq!(data["runtimes"][0], json!({"version":"21.0.1", "major":21, "is64bit":true}));
}

fn network_summary(report: &crate::network_check::NetworkCheckReport) -> Value {
    let v4 = &report.ipv4;
    let v6 = &report.ipv6;
    json!({
        "natType": report.nat_type,
        "cgnatSuspected": report.cgnat_suspected,
        "advice": report.advice,
        "ipv4": {
            "available": v4.available, "publicIpConsistent": v4.public_ip_consistent,
            "probesSucceeded": v4.probes_succeeded, "probesAttempted": v4.probes_attempted,
            "resolutionFailures": v4.resolution_failures, "rttMs": v4.rtt_ms,
        },
        "ipv6": {
            "status": v6.status, "probesSucceeded": v6.probes_succeeded,
            "probesAttempted": v6.probes_attempted, "resolutionFailures": v6.resolution_failures,
            "rttMs": v6.rtt_ms,
        },
    })
}

#[test]
fn aurora_network_summary_keeps_addresses_and_ports_local() {
    use crate::network_check::*;
    let report = NetworkCheckReport {
        checked_at: String::new(), nat_type: NatType::BehindNat, cgnat_suspected: false,
        ipv4: Ipv4Report {
            available: true, local_ip: Some("192.168.1.2".into()), public_ip: Some("192.0.2.1".into()),
            local_port: Some(50001), mapped_port: Some(50002), probes_succeeded: 2,
            probes_attempted: Some(2), resolution_failures: None, rtt_ms: Some(5), public_ip_consistent: Some(true),
        },
        ipv6: Ipv6Report {
            status: Ipv6Status::GlobalPublic, local_ip: Some("2001:db8::1".into()), public_ip: Some("2001:db8::2".into()),
            mapped_port: Some(50003), probes_succeeded: 1, probes_attempted: None, resolution_failures: None, rtt_ms: None,
        },
        direct_connect_ipv4: Some("192.0.2.1:50002".into()), direct_connect_ipv6: Some("[2001:db8::2]:50003".into()),
        stun_hosts_queried: vec!["aurora.example".into()], advice: vec![],
    };
    let data = network_summary(&report);
    assert_eq!(data["natType"], "behindNat");
    assert_eq!(data["ipv4"]["publicIpConsistent"], true);
    for private in ["192.", "2001:", "5000", "aurora.example"] {
        assert!(!data.to_string().contains(private));
    }
}

/// What a tool result says about an instance. The Java path and the JVM arguments (which can
/// hold proxy credentials), the icon and the folder stay out; only whether a custom Java path
/// or JVM arguments are set is told.
fn diagnostic_settings(item: &crate::models::Instance) -> Value {
    let set = |value: &Option<String>| value.as_deref().is_some_and(|text| !text.trim().is_empty());
    json!({
        "id": item.id,
        "versionId": item.version_id,
        "loader": item.loader,
        "loaderVersion": item.loader_version,
        "memoryMode": item.memory_mode,
        "maxMemoryMb": item.max_memory_mb,
        "minMemoryMb": item.min_memory_mb,
        "screenWidth": item.screen_width,
        "screenHeight": item.screen_height,
        "gameProxyMode": item.game_proxy_mode,
        "customJavaPath": set(&item.java_path),
        "customJvmArguments": set(&item.jvm_arguments),
    })
}

fn instance_summary(item: &crate::models::Instance) -> Value {
    let mut summary = diagnostic_settings(item);
    summary["name"] = json!(item.name);
    summary["category"] = json!(item.category);
    summary["createdAt"] = json!(item.created_at);
    summary["lastPlayed"] = json!(item.last_played);
    summary["totalPlayTimeSeconds"] = json!(item.total_play_time);
    summary["notes"] = json!(item.notes);
    summary
}

fn multiplayer_servers(servers: &[crate::servers::ServerEntry]) -> Value {
    let rows: Vec<_> = servers.iter().map(|server| {
        if server.hide_address {
            json!({ "name": server.name, "addressHidden": true })
        } else {
            json!(server)
        }
    }).collect();
    json!({ "count": rows.len(), "servers": rows })
}

/// The read-only update-check result, with plain notices for every part of
/// the check that could not run, so an empty list is never mistaken for
/// "no updates".
fn update_check_result(
    instance_id: &str,
    resource_type: &str,
    check: crate::resource_updates::ResourceUpdateCheck,
    checked_files: usize,
) -> Value {
    let updates: Vec<Value> = check
        .updates
        .iter()
        .map(|update| {
            let mut row = json!({
                "fileName": update.file_name,
                "name": update.name,
                "currentVersion": update.current_version,
                "newVersion": update.new_version,
                "source": update.source,
                "projectId": update.project_id,
                "newVersionId": update.new_version_id,
                "enabled": update.enabled,
                "manualOnly": update.manual_only,
                "canUpdate": !update.manual_only,
            });
            if let Some(file_id) = update.new_file_id {
                row["newFileId"] = json!(file_id);
            }
            if let Some(url) = &update.project_url {
                row["projectUrl"] = json!(url);
            }
            row
        })
        .collect();
    let mut notices = Vec::new();
    if check.curseforge_skipped {
        notices.push(
            "CurseForge was skipped: this build has no CurseForge API key, so CurseForge files were not checked."
                .to_owned(),
        );
    }
    if check.curseforge_incomplete {
        notices.push(
            "CurseForge check is incomplete: some projects exceeded the file page limit, so some updates may be missing."
                .to_owned(),
        );
    }
    if let Some(error) = &check.curseforge_error {
        notices.push(format!(
            "CurseForge check failed: {error}. CurseForge files were not fully checked."
        ));
    }
    if let Some(error) = &check.modrinth_error {
        notices.push(format!(
            "Modrinth check failed: {error}. Modrinth files were not fully checked."
        ));
    }
    let check_complete = !check.curseforge_skipped
        && !check.curseforge_incomplete
        && check.curseforge_error.is_none()
        && check.modrinth_error.is_none();
    json!({
        "instanceId": instance_id,
        "resourceType": resource_type,
        "checkedFiles": checked_files,
        "count": updates.len(),
        "updates": updates,
        "curseforgeSkipped": check.curseforge_skipped,
        "curseforgeIncomplete": check.curseforge_incomplete,
        "curseforgeError": check.curseforge_error,
        "modrinthError": check.modrinth_error,
        "checkComplete": check_complete,
        "notices": notices,
    })
}

/// A loader switch result: the instance as `instance_summary` tells it, and the backup taken.
pub(super) fn loader_change_summary(change: &crate::instances::InstanceLoaderChange) -> Value {
    let mut value = instance_summary(&change.instance);
    value["backupId"] = json!(change.backup_id);
    value
}

/// Masks secret-looking text (tokens, passwords, credentials in URLs, registered secrets) in
/// every string of a tool result before it leaves the launcher.
fn redact_strings(value: &mut Value) {
    match value {
        Value::String(text) => *text = crate::redaction::redact(text),
        Value::Array(items) => items.iter_mut().for_each(redact_strings),
        Value::Object(map) => {
            // PAC subscription paths are private to the settings page.
            if let Some(pac) = map.get_mut("autoConfigUrl") {
                *pac = pac.as_str()
                    .and_then(|url| reqwest::Url::parse(url).ok())
                    .map_or(Value::Null, |url| Value::String(url.origin().ascii_serialization()));
            }
            map.values_mut().for_each(redact_strings);
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[test]
fn proxy_tool_returns_only_the_pac_origin_and_settings_keep_the_path() {
    let report = crate::proxy_detection::LocalProxyReport {
        system_proxy: None,
        auto_config_url: crate::proxy_detection::sanitize_pac_url("https://proxy.invalid:8181/pac/subscription/profile.pac?x=1#here"),
        candidates: vec![],
    };
    let mut result = json!(report);
    assert_eq!(result["autoConfigUrl"], "https://proxy.invalid:8181/pac/subscription/profile.pac");
    redact_strings(&mut result);
    assert_eq!(result["autoConfigUrl"], "https://proxy.invalid:8181");
}

#[test]
fn update_check_result_marks_manual_only_rows_and_reports_every_unfinished_part() {
    let row = crate::resource_transactions::ResourceUpdate {
        file_name: "manual.jar".into(),
        name: "Manual Mod".into(),
        current_version: "1".into(),
        new_version: "2".into(),
        project_id: "456".into(),
        new_version_id: "1001".into(),
        enabled: true,
        source: "curseforge".into(),
        new_file_id: Some(1001),
        manual_only: true,
        project_url: Some("https://www.curseforge.com/minecraft/mc-mods/manual".into()),
    };
    let check = crate::resource_updates::ResourceUpdateCheck {
        updates: vec![row],
        curseforge_skipped: false,
        curseforge_incomplete: true,
        curseforge_error: Some("CurseForge down".into()),
        modrinth_error: Some("Modrinth down".into()),
    };
    let value = update_check_result("inst-1", "mod", check, 3);
    assert_eq!(value["checkedFiles"], 3);
    assert_eq!(value["count"], 1);
    assert_eq!(value["checkComplete"], false);
    assert_eq!(value["updates"][0]["manualOnly"], true);
    assert_eq!(value["updates"][0]["canUpdate"], false);
    assert_eq!(value["updates"][0]["newFileId"], 1001);
    assert_eq!(
        value["updates"][0]["projectUrl"],
        "https://www.curseforge.com/minecraft/mc-mods/manual"
    );
    let notices = value["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    assert!(notices.contains("CurseForge check is incomplete"), "{notices}");
    assert!(notices.contains("CurseForge check failed: CurseForge down"), "{notices}");
    assert!(notices.contains("Modrinth check failed: Modrinth down"), "{notices}");
}

/// Runs a tool for Lumen or an MCP client. Its result and its error text go to the chat
/// provider or the client, so secret-looking text in them is masked.
///
/// The returned future is boxed: the dispatcher's state is large, and every
/// caller that awaits it (the chat loop, MCP, tests) would otherwise keep a
/// copy in its own stack frame. A few such calls in one async block can
/// exhaust a thread's stack before the first tool is even entered.
pub fn execute_tool<'a>(
    ctx: &'a ToolContext,
    name: &'a str,
    arguments: &'a Value,
    permission: PermissionTier,
    explicitly_approved: bool,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Value, ToolExecError>> + Send + 'a>,
> {
    Box::pin(async move {
        let value = execute_tool_with_retries(ctx, name, arguments, permission, explicitly_approved, None).await?;
        // The standalone tool bridge has no provider turn to bound the result.
        if matches!(name, "diagnose_instance" | "read_instance_log") {
            let text = super::llm::bounded_output(value, super::llm::output_budget(1));
            return serde_json::from_str(&text).map_err(|e| ToolExecError::Failed(e.to_string()));
        }
        Ok(value)
    })
}

pub(super) fn execute_tool_with_retries<'a>(
    ctx: &'a ToolContext,
    name: &'a str,
    arguments: &'a Value,
    permission: PermissionTier,
    explicitly_approved: bool,
    retries: Option<RetrySnapshot>,
) -> Pin<Box<dyn Future<Output = Result<Value, ToolExecError>> + Send + 'a>> {
    Box::pin(execute_tool_inner(
        ctx,
        name,
        arguments,
        permission,
        explicitly_approved,
        retries,
    ))
}

async fn execute_tool_inner(
    ctx: &ToolContext,
    name: &str,
    arguments: &Value,
    permission: PermissionTier,
    explicitly_approved: bool,
    retries: Option<RetrySnapshot>,
) -> Result<Value, ToolExecError> {
    match run_tool(ctx, name, arguments, permission, explicitly_approved, retries).await {
        Ok(mut value) => {
            redact_strings(&mut value);
            Ok(value)
        }
        Err(ToolExecError::UnknownTool(message)) => {
            Err(ToolExecError::UnknownTool(crate::redaction::redact(&message)))
        }
        Err(ToolExecError::PermissionDenied(message)) => {
            Err(ToolExecError::PermissionDenied(crate::redaction::redact(&message)))
        }
        Err(ToolExecError::Failed(message)) => {
            Err(ToolExecError::Failed(crate::redaction::redact(&message)))
        }
    }
}

async fn run_tool(
    ctx: &ToolContext,
    name: &str,
    arguments: &Value,
    permission: PermissionTier,
    explicitly_approved: bool,
    retries: Option<RetrySnapshot>,
) -> Result<Value, ToolExecError> {
    let spec = find_tool(name)
        .ok_or_else(|| ToolExecError::UnknownTool(format!("Unknown tool '{name}'.")))?;
    if let Some(reason) = spec.argument_error(arguments) {
        return Err(ToolExecError::Failed(reason));
    }
    let args = arguments;

    if spec.tier == ToolTier::Controlled {
        if let Some(reason) = controlled_refusal(name, permission, explicitly_approved) {
            return Err(ToolExecError::PermissionDenied(reason));
        }
    }
    let admitted = Admission {
        permission,
        explicitly_approved,
    };

    // Leaving a tool out of the list does not stop a call with another instance's ID.
    let crashed = ctx.turn.as_ref().and_then(|turn| turn.crash_instance());
    if let (Some(crashed), Some(asked)) = (&crashed, args.get("instanceId")) {
        if asked.as_str() != Some(crashed) { return Err(ToolExecError::Failed(CRASH_SCOPE.into())); }
    }

    match name {
        "list_instances" => {
            let data = ctx.state.snapshot().map_err(ToolExecError::Failed)?;
            let visible = crate::instance_profiles::active_folder_instances(&data);
            let instances: Vec<Value> = visible.iter()
                .filter(|row| crashed.as_ref().is_none_or(|id| &row.id == id))
                .map(|row| if crashed.is_some() { diagnostic_settings(row) } else { instance_summary(row) })
                .collect();
            Ok(json!({ "count": instances.len(), "instances": instances }))
        }
        "list_installed_versions" => {
            let config = ctx.state.snapshot().map_err(ToolExecError::Failed)?.config;
            let versions = run_blocking_scan(ctx, move || crate::installed_versions::scan_versions(&config)).await?;
            Ok(json!({ "count": versions.len(), "versions": versions }))
        }
        "list_accounts" => {
            let data = ctx.state.snapshot().map_err(ToolExecError::Failed)?;
            let accounts: Vec<Value> = data
                .accounts
                .iter()
                .map(|account| {
                    json!({
                        "id": account.id,
                        "username": account.username,
                        "type": account.account_type,
                        "isSelected": account.is_selected,
                    })
                })
                .collect();
            Ok(json!({ "count": accounts.len(), "accounts": accounts }))
        }
        "get_launcher_config" => {
            let config = ctx.state.snapshot().map_err(ToolExecError::Failed)?.config;
            Ok(json!({
                "gameDirectory": config.game_directory,
                "memoryMode": config.memory_mode,
                "maxMemoryMb": config.max_memory_mb,
                "minMemoryMb": config.min_memory_mb,
                "versionIsolation": config.version_isolation,
                "downloadSource": config.download_source,
                "downloadConcurrency": config.download_concurrency,
                "downloadLimitKib": config.download_limit_kib,
                "proxyMode": config.proxy_mode,
                "gameProxyMode": config.game_proxy_mode,
                "screenWidth": config.screen_width,
                "screenHeight": config.screen_height,
                "theme": config.theme,
                "language": config.language,
                "effects": config.effects,
                "worldScene": config.world_scene,
                "worldMaterial": config.world_material,
                "accentSource": config.accent_source,
                "javaAutoDownload": config.java_auto_download,
                "checkForUpdates": config.check_for_updates,
                "updateSource": config.update_source,
                "updateChannel": config.update_channel,
                "effectiveUpdateChannel": crate::updates::Channel::effective(&config.update_channel),
                "assistantPermission": config.assistant_permission,
            }))
        }
        "get_memory_overview" => {
            let instance_id = optional_string(args, "instanceId")?
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
            let data = ctx.state.snapshot().map_err(ToolExecError::Failed)?;
            run_blocking_scan(ctx, move || {
                crate::memory::assistant_memory_overview(&data, instance_id.as_deref())
            }).await?.map_err(ToolExecError::Failed)
        }
        "detect_java_runtimes" => {
            let config = ctx.state.snapshot().map_err(ToolExecError::Failed)?.config;
            let runtimes = crate::java_runtimes::detect_java(&config, &ctx.state.data_dir).await;
            Ok(runtime_summary(&runtimes, crashed.is_some()))
        }
        "list_remote_versions" => {
            let category = optional_string(args, "category")?;
            let query = optional_string(args, "query")?
                .map(|q| q.trim().to_ascii_lowercase())
                .filter(|q| !q.is_empty());
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 30) as usize;
            let manifest = crate::minecraft::list_versions(&ctx.state)
                .await
                .map_err(ToolExecError::Failed)?;
            let mut filtered: Vec<Value> = manifest["versions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|item| {
                    let type_ok = category
                        .as_deref()
                        .is_none_or(|cat| item["type"].as_str() == Some(cat));
                    let query_ok = query.as_deref().is_none_or(|q| {
                        item["id"]
                            .as_str()
                            .is_some_and(|id| id.to_ascii_lowercase().contains(q))
                    });
                    type_ok && query_ok
                })
                .take(limit)
                .map(|item| {
                    json!({
                        "id": item["id"],
                        "type": item["type"],
                        "releaseTime": item["releaseTime"],
                    })
                })
                .collect();
            filtered.truncate(limit);
            Ok(json!({
                "latestRelease": manifest["latestRelease"],
                "latestSnapshot": manifest["latestSnapshot"],
                "count": filtered.len(),
                "versions": filtered,
            }))
        }
        "list_loader_versions" => {
            let loader = require_string(args, "loader")?;
            let game_version = require_string(args, "gameVersion")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(15)
                .clamp(1, 30) as usize;
            crate::optifine::refuse_online_optifine(&loader).map_err(ToolExecError::Failed)?;
            let mut versions = crate::loader_versions::loader_versions(&ctx.state, &loader, &game_version, None)
                .await
                .map_err(ToolExecError::Failed)?;
            versions.truncate(limit);
            Ok(json!({ "loader": loader, "gameVersion": game_version, "count": versions.len(), "versions": versions }))
        }
        "list_download_tasks" => {
            let snapshot = ctx.state.control.snapshot();
            serde_json::to_value(snapshot)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "list_running_games" => {
            let games = ctx.games.snapshot().map_err(ToolExecError::Failed)?;
            Ok(json!({ "count": games.len(), "games": games }))
        }
        "list_instance_resources" => {
            let instance_id = require_string(args, "instanceId")?;
            let resource_type = require_string(args, "resourceType")?;
            let resources = instance_resources(&ctx.state, &instance_id, resource_type).await?;
            if crashed.is_none() {
                return Ok(json!({ "count": resources.len(), "resources": resources }));
            }
            // A crash check compares versions. Descriptions and paths would only push mods off the page.
            let mut rows = json!(resources);
            for row in rows.as_array_mut().into_iter().flatten() {
                for key in ["path", "size", "modifiedMs"] { row.as_object_mut().map(|row| row.remove(key)); }
                for key in ["description", "authors", "hasIcon"] { row["metadata"].as_object_mut().map(|meta| meta.remove(key)); }
            }
            Ok(json!({ "count": resources.len(), "resources": rows }))
        }
        "list_instance_worlds" => {
            let instance_id = require_string(args, "instanceId")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let worlds = crate::content::list_worlds_for_state(
                &ctx.state,
                instance.version_id,
                Some(instance.id),
            )
            .await
            .map_err(ToolExecError::Failed)?;
            let rows: Vec<Value> = worlds
                .iter()
                .map(|w| {
                    json!({
                        "folder": w.folder_name,
                        "name": w.name,
                        "version": w.version_name,
                        "gameMode": w.game_mode,
                        "hardcore": w.hardcore,
                        "lastPlayed": w.last_played,
                        "sizeBytes": w.size_bytes,
                    })
                })
                .collect();
            Ok(json!({ "count": rows.len(), "worlds": rows }))
        }
        "list_world_datapacks" => {
            let instance_id = require_string(args, "instanceId")?;
            let world_folder = require_string(args, "worldFolder")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let packs = crate::datapacks::list_world_datapacks_for_state(
                &ctx.state,
                instance.version_id,
                Some(instance.id),
                world_folder,
            )
            .await
            .map_err(ToolExecError::Failed)?;
            Ok(json!({ "count": packs.len(), "datapacks": packs }))
        }
        "list_instance_backups" => {
            let instance_id = require_string(args, "instanceId")?;
            let state = ctx.state.clone();
            let id = instance_id.clone();
            let history = tokio::task::spawn_blocking(move || {
                crate::instance_backups::list_instance_backups_for_state(&state, &id)
            })
            .await
            .map_err(|error| ToolExecError::Failed(error.to_string()))?
            .map_err(ToolExecError::Failed)?;
            serde_json::to_value(history)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "read_instance_log" => {
            let instance_id = require_string(args, "instanceId")?;
            let max_lines = optional_u32(args, "maxLines")?.unwrap_or(u32::MAX).max(1) as usize;
            let before = optional_u32(args, "beforeLine")?;
            let before_char = optional_u32(args, "beforeChar")?;
            let expected_window = optional_string(args, "windowId")?;
            if (before.is_some() || before_char.is_some()) && expected_window.is_none() {
                return Err(ToolExecError::Failed("日志续页缺少 windowId，请从最新记录重新读取。".into()));
            }
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let state = ctx.state.clone();
            let version_id = instance.version_id.clone();
            let id = instance.id.clone();
            let arguments = instance.jvm_arguments.clone();
            let (log, window) = tokio::task::spawn_blocking(move || {
                let mut log = crate::processes::read_game_log_inner(&state, &version_id, Some(&id))?;
                let arguments = arguments.map_or_else(|| state.snapshot().map(|data| data.config.jvm_arguments), Ok)?;
                let values = crate::crash_findings::ArgumentValues::of(&arguments);
                for line in &mut log.lines {
                    line.message = crate::redaction::shared_log(&values.leave_out(&line.message));
                    line.thread = line.thread.as_deref().map(|thread| values.leave_out(thread));
                }
                // Both offsets refer to this exact redacted window. Never hash
                // the local path or the original, unredacted file.
                let bytes = serde_json::to_vec(&(&id, log.truncated, &log.lines)).map_err(|e| e.to_string())?;
                Ok((log, crate::storage::sha256_bytes(&bytes)))
            })
            .await
            .map_err(|error| ToolExecError::Failed(format!("Log read failed: {error}")))?
            .map_err(ToolExecError::Failed)?;
            if expected_window.as_ref().is_some_and(|expected| expected != &window) {
                return Err(ToolExecError::Failed("日志窗口已变化，请丢弃旧分页并从最新记录重新读取。".into()));
            }
            let total = log.lines.len();
            let end = before.map_or(total, |line| (line as usize).min(total));
            let start = end.saturating_sub(max_lines);
            let mut lines = log.lines;
            lines.truncate(end);
            if let (Some(limit), Some(record)) = (before_char, lines.last_mut()) {
                if let Some((pos, _)) = record.message.char_indices().nth(limit as usize) {
                    record.message.truncate(pos);
                }
            }
            let selected = lines.split_off(start);
            let mut result = json!({
                "instanceId": instance_id,
                "hasLog": log.path.is_some(),
                "windowId": window,
                "totalLines": total,
                "returnedLines": selected.len(),
                "sourceTruncated": log.truncated,
                "truncated": log.truncated || start > 0 || end < total || before_char.is_some(),
                "nextBeforeLine": start,
                "lines": selected,
            });
            if let Some(build) = log.patched_lwjgl {
                result["patchedLwjgl"] = json!(build);
            }
            Ok(result)
        }
        "diagnose_instance" => {
            let instance_id = require_string(args, "instanceId")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let state = ctx.state.clone();
            let version_id = instance.version_id.clone();
            let id = instance.id.clone();
            let diagnosis = run_blocking_scan(ctx, move || {
                crate::processes::diagnose_instance_inner(&state, version_id, Some(id))
            })
            .await?
            .map_err(ToolExecError::Failed)?
            .shared();
            let start = optional_u32(args, "startChar")?;
            let expected = optional_string(args, "windowId")?;
            if start.is_some() && expected.is_none() {
                return Err(ToolExecError::Failed("诊断续页缺少 windowId，请重新读取。".into()));
            }
            let mut value = serde_json::to_value(&diagnosis)
                .map_err(|error| ToolExecError::Failed(error.to_string()))?;
            // Only the local diagnostic UI needs the absolute file path.
            value.as_object_mut().unwrap().remove("logPath");
            value["source"] = json!(match diagnosis.log_path.as_deref() {
                Some(path) if path.ends_with(".txt") => "crash-report",
                Some(path) if path.ends_with("latest.log") => "latest.log",
                Some(path) if path.contains("hs_err") => "hs_err",
                Some(_) => "java-output",
                None => "none",
            });
            value["sourceTruncated"] = json!(diagnosis.excerpt_truncated);
            super::diagnostics::report_page(&mut value, &instance_id, start, expected.as_deref())
                .map_err(ToolExecError::Failed)?;
            if let Some(signal) = &ctx.turn {
                signal.record_diagnosis(instance.id, diagnosis.has_repair_target());
            }
            Ok(value)
        }
        "detect_local_proxies" => {
            let exclude: Vec<u16> = ctx.mcp_port.into_iter().collect();
            let report = crate::proxy_detection::detect_local_proxies_inner(&exclude).await;
            serde_json::to_value(&report).map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "search_modrinth" => {
            let query = require_string(args, "query")?;
            let project_type = require_string(args, "projectType")?;
            let game_version = optional_string(args, "gameVersion")?;
            let loader = optional_string(args, "loader")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 20) as usize;
            crate::resource_search::search_modrinth_for_state(
                &ctx.state,
                &query,
                &project_type,
                game_version.as_deref(),
                loader.as_deref(),
                limit,
            )
            .await
            .map_err(ToolExecError::Failed)
        }
        "check_instance_resource_updates" => {
            let instance_id = require_string(args, "instanceId")?;
            let resource_type = require_string(args, "resourceType")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let (check, checked_files) = crate::resource_updates::check_resource_updates_for_state(
                &ctx.state,
                instance.version_id,
                Some(instance.id),
                resource_type.clone(),
                crate::resource_updates::CheckOwner::Assistant(ctx.turn.as_ref().map(|turn| &turn.reservations)),
            )
            .await
            .map_err(|error| ToolExecError::Failed(error.detail.unwrap_or(error.code)))?;
            Ok(update_check_result(&instance_id, &resource_type, check, checked_files))
        }
        "list_multiplayer_servers" => {
            let instance_id = require_string(args, "instanceId")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let state = ctx.state.clone();
            let version_id = instance.version_id.clone();
            let id = instance.id.clone();
            let list = tokio::task::spawn_blocking(move || {
                crate::servers::list_servers_for_state(&state, &version_id, Some(&id))
            })
            .await
            .map_err(|error| ToolExecError::Failed(error.to_string()))?
            .map_err(ToolExecError::Failed)?;
            Ok(multiplayer_servers(&list))
        }
        "list_managed_servers" => {
            let state = ctx.state.clone();
            let servers = ctx.servers.clone();
            let list = tokio::task::spawn_blocking(move || {
                crate::server_manager::list_managed_servers_inner(&state, &servers)
            })
            .await
            .map_err(|error| ToolExecError::Failed(format!("Server scan failed: {error}")))?
            .map_err(ToolExecError::Failed)?;
            let rows: Vec<Value> = list
                .iter()
                .map(|server| {
                    json!({
                        "id": server.id,
                        "name": server.name,
                        "versionId": server.version_id,
                        "source": server.source,
                        "software": server.software,
                        "status": server.status,
                        // The port players connect to; an imported arguments
                        // file's --port overrides server-port.
                        "port": server.launch_port,
                        "portOverridden": server.port_overridden,
                        "eulaAccepted": server.eula_accepted,
                        "installed": server.installed,
                        "pid": server.pid,
                        "error": server.error,
                    })
                })
                .collect();
            Ok(json!({ "count": rows.len(), "servers": rows }))
        }
        "read_managed_server_logs" => {
            let server_id = require_string(args, "serverId")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, 200) as usize);
            let state = ctx.state.clone();
            let servers = ctx.servers.clone();
            let mut rows = tokio::task::spawn_blocking(move || {
                crate::server_manager::read_managed_server_logs_for_state(
                    &state,
                    &servers,
                    &server_id,
                    limit,
                )
            })
            .await
            .map_err(|error| ToolExecError::Failed(error.to_string()))?
            .map_err(ToolExecError::Failed)?;
            for row in &mut rows {
                row.message = crate::redaction::shared_log(&row.message);
            }
            Ok(json!({ "count": rows.len(), "logs": rows }))
        }
        "check_network_environment" => {
            let custom_proxy = ctx
                .state
                .snapshot()
                .map(|data| data.config.proxy_mode == "custom")
                .unwrap_or(false);
            let report = tokio::task::spawn_blocking(move || {
                crate::network_check::run_network_check_blocking(custom_proxy)
            })
            .await
            .map_err(|error| ToolExecError::Failed(error.to_string()))?;
            Ok(network_summary(&report))
        }

        // ---- Controlled write tools ----
        // Each write calls recheck_write after it is admitted to run and before it changes
        // anything: under the operation lock its launcher action holds (for a queued task, when
        // its turn comes), or right before the action for those that use no lock.
        "toggle_instance_resource" => {
            let instance_id = require_string(args, "instanceId")?;
            let resource_type = require_string(args, "resourceType")?;
            let file_name = require_string(args, "fileName")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let updated = run_waiting_write(ctx, name, admitted, async {
                crate::local_resources::toggle_resource_for_state(
                    &ctx.state,
                    instance.version_id,
                    Some(instance.id),
                    resource_type,
                    file_name,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(updated)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "update_instance_resource" => {
            let instance_id = require_string(args, "instanceId")?;
            let resource_type = require_string(args, "resourceType")?;
            let file_name = require_string(args, "fileName")?;
            let new_version_id = require_string(args, "newVersionId")?;
            let source = require_string(args, "source")?;
            let new_file_id = optional_u64(args, "newFileId")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let instance_name = instance.name.clone();
            let file_label = file_name.clone();
            let updated = run_waiting_write(ctx, name, admitted, async {
                crate::resource_updates::update_resource_for_state(
                    &ctx.state,
                    instance.version_id,
                    Some(instance.id),
                    resource_type,
                    file_name,
                    new_version_id,
                    Some(source),
                    new_file_id,
                )
                .await
                .map_err(|error| {
                    if error.code == "instance.running" {
                        ToolExecError::Failed(format!(
                            "Cannot update '{file_label}' while instance '{instance_name}' is running; stop the game first, then try again."
                        ))
                    } else {
                        ToolExecError::Failed(error.detail.unwrap_or(error.code))
                    }
                })
            })
            .await?;
            serde_json::to_value(updated)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "toggle_world_datapack" => {
            let instance_id = require_string(args, "instanceId")?;
            let world_folder = require_string(args, "worldFolder")?;
            let file_name = require_string(args, "fileName")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let updated = run_waiting_write(ctx, name, admitted, async {
                crate::datapacks::toggle_world_datapack_for_state(
                    &ctx.state,
                    instance.version_id,
                    Some(instance.id),
                    world_folder,
                    file_name,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(updated)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "create_instance" => {
            let instance_name = require_string(args, "name")?;
            let version_id = require_string(args, "versionId")?;
            let config = ctx.state.snapshot().map_err(ToolExecError::Failed)?.config;
            let version_check = version_id.clone();
            let installed = run_blocking_scan(ctx, move || {
                crate::installed_versions::scan_versions(&config)
                    .into_iter()
                    .any(|item| item.id == version_check && item.installed)
            }).await?;
            if !installed {
                return Err(ToolExecError::Failed(format!(
                    "Version '{version_id}' is not installed locally. Install it first before creating an instance."
                )));
            }
            let _operation = before_write(ctx, ctx.state.operation.lock()).await?;
            recheck_write(ctx, name, admitted)?;
            let created =
                crate::instance_creation::create_instance_locked(&ctx.state, instance_name, version_id)
                    .map_err(ToolExecError::Failed)?;
            Ok(instance_summary(&created))
        }
        "update_instance_notes" => {
            let instance_id = require_string(args, "instanceId")?;
            let notes = optional_string(args, "notes")?;
            let category = optional_string(args, "category")?;
            let updated = run_waiting_write(ctx, name, admitted, async {
                crate::instances::update_instance_notes_inner(
                    &ctx.state,
                    &instance_id,
                    notes,
                    category,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            Ok(instance_summary(&updated))
        }
        "update_instance_settings" => {
            let instance_id = require_string(args, "instanceId")?;
            let new_name = optional_string(args, "name")?;
            let category = optional_string(args, "category")?;
            let notes = optional_string(args, "notes")?;
            let memory_mode = optional_string(args, "memoryMode")?;
            let max_memory_mb = optional_u32(args, "maxMemoryMb")?;
            let min_memory_mb = optional_u32(args, "minMemoryMb")?;
            let clear_min_memory = optional_bool(args, "clearMinMemory")?;
            let screen_width = optional_u32(args, "screenWidth")?;
            let screen_height = optional_u32(args, "screenHeight")?;
            let game_proxy_mode = optional_string(args, "gameProxyMode")?;
            let reset_runtime = optional_bool(args, "resetRuntime")?;
            let updated = run_waiting_write(ctx, name, admitted, async {
                crate::instances::update_instance_safe_settings(
                    &ctx.state,
                    &instance_id,
                    new_name,
                    category,
                    notes,
                    memory_mode,
                    max_memory_mb,
                    min_memory_mb,
                    clear_min_memory,
                    screen_width,
                    screen_height,
                    game_proxy_mode,
                    reset_runtime,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            Ok(instance_summary(&updated))
        }
        "backup_instance" => {
            let instance_id = require_string(args, "instanceId")?;
            let backup = run_waiting_write(ctx, name, admitted, async {
                crate::instance_backups::backup_instance_for_state(&ctx.state, instance_id)
                    .await
                    .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(backup)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "clone_instance" => {
            let instance_id = require_string(args, "instanceId")?;
            let clone_name = require_string(args, "name")?;
            let cloned = run_waiting_write(ctx, name, admitted, async {
                // A version-folder instance is copied as a version folder; the
                // managed clone below would keep kind "version" in an
                // instances/<uuid> record and be purged by the next scan.
                crate::instance_creation::copy_instance_inner(
                    &ctx.state,
                    &instance_id,
                    Some(&clone_name),
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            Ok(instance_summary(&cloned))
        }
        "change_instance_loader" => {
            let instance_id = require_string(args, "instanceId")?;
            let loader = require_string(args, "loader")?;
            let loader_version = optional_string(args, "loaderVersion")?;
            let updated = change_instance_loader_for_state(
                ctx, admitted, &instance_id, &loader, loader_version,
            ).await?;
            Ok(loader_change_summary(&updated))
        }
        "install_minecraft_version" => {
            let version_id = require_string(args, "versionId")?;
            let installed = run_try_lock_write(ctx, name, admitted, || async {
                let app = require_app(ctx)?;
                crate::launch_commands::install_version_for_state_locked(app, &ctx.state, version_id)
                    .await
                    .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(installed)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        // This, launch_instance and retry_failed_downloads queue a task. It waits for its turn
        // in the download list, where it can be seen and cancelled, and factory reset is refused
        // while it waits; a stop or restart of the MCP server cancels it.
        "install_modrinth_resource" => {
            let instance_id = require_string(args, "instanceId")?;
            let project_id = require_string(args, "projectId")?;
            let resource_type = require_string(args, "resourceType")?;
            let resource_version_id = optional_string(args, "resourceVersionId")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let installed = run_queued_write(ctx, name, admitted, async {
                let app = require_app(ctx)?;
                crate::resources::install_modrinth_for_state(
                    app,
                    &ctx.state,
                    project_id,
                    instance.version_id,
                    instance.id,
                    resource_type,
                    resource_version_id,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(installed)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "launch_instance" => {
            let instance_id = require_string(args, "instanceId")?;
            let server_address = optional_string(args, "serverAddress")?;
            let launched = run_queued_write(ctx, name, admitted, async {
                let app = require_app(ctx)?;
                crate::launch_commands::launch_instance_for_state(
                    app,
                    &ctx.state,
                    &instance_id,
                    server_address,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(launched)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "stop_running_game" => {
            let game_id = require_string(args, "gameId")?;
            recheck_write(ctx, name, admitted)?;
            let result = crate::processes::stop_game_graceful(&ctx.games, &game_id)
                .await
                .map_err(ToolExecError::Failed)?;
            serde_json::to_value(result)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "retry_failed_downloads" => {
            recheck_write(ctx, name, admitted)?;
            let app = require_app(ctx)?.clone();
            let control = &ctx.state.control;
            let snapshot = match retries {
                Some(snapshot) => snapshot,
                None if ctx.mcp_session.is_some() => control.failed_retry_snapshot().1,
                None => Vec::new(),
            };
            let (queued, skipped) = control.queue_approved_retries(snapshot, queued_admission(ctx, name, admitted));
            let mut ids = Vec::new();
            for (id, request) in queued {
                if let Some(session) = &ctx.mcp_session {
                    session.track_queued(control, &id);
                }
                if let Some(turn) = &ctx.turn {
                    turn.reservations.track(control, &id, turn.deadline());
                }
                ids.push(id.clone());
                crate::download_commands::spawn_retry(app.clone(), ctx.state.clone(), id, request);
            }
            Ok(json!({ "ids": ids, "skipped": skipped.len(), "skippedIds": skipped }))
        }
        "clear_unfinished_downloads" => {
            recheck_write(ctx, name, admitted)?;
            let state = ctx.state.clone();
            let turn = ctx.turn.clone();
            let mcp = ctx.mcp_session.clone();
            let deadline = turn.as_ref().and_then(|turn| turn.deadline());
            // The waiter and the worker compete for one decision. Once the worker
            // commits under the scheduler lock, wait through journal and part cleanup.
            let decided = Arc::new(AtomicBool::new(false));
            let worker_decided = decided.clone();
            let mut worker = tokio::task::spawn_blocking(move || {
                crate::download_commands::clear_unfinished_downloads_for_state(&state, || {
                    !worker_decided.swap(true, Ordering::AcqRel)
                        && mcp.as_ref().is_none_or(McpSession::is_current)
                        && !turn.as_ref().is_some_and(|turn| turn.stopped())
                        && !deadline.is_some_and(|end| std::time::Instant::now() >= end)
                })
            });
            let outcome = match before_write(ctx, &mut worker).await {
                Ok(result) => result,
                Err(error) if !decided.swap(true, Ordering::AcqRel) => {
                    worker.abort();
                    return Err(error);
                }
                Err(_) => worker.await,
            }.map_err(|error| ToolExecError::Failed(error.to_string()))?;
            if matches!(&outcome, Err(reason) if reason == crate::downloads::CANCELLED) {
                recheck_write(ctx, name, admitted)?;
            }
            let result = outcome.map_err(ToolExecError::Failed)?;
            serde_json::to_value(result)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "save_multiplayer_server" => {
            let instance_id = require_string(args, "instanceId")?;
            let server_name = require_string(args, "name")?;
            let address = require_string(args, "address")?;
            let hide_address = optional_bool(args, "hideAddress")?;
            let instance = registered_instance(&ctx.state, &instance_id)?;
            let servers = run_waiting_write(ctx, name, admitted, async {
                crate::servers::save_server_for_state(
                    &ctx.state,
                    &instance.version_id,
                    Some(&instance.id),
                    server_name,
                    address,
                    hide_address,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            Ok(multiplayer_servers(&servers))
        }
        "start_managed_server" => {
            let server_id = require_string(args, "serverId")?;
            let started = run_queued_write(ctx, name, admitted, async {
                crate::server_manager::start_managed_server_for_state(
                    require_app(ctx)?.clone(),
                    &ctx.state,
                    &ctx.servers,
                    server_id,
                )
                .await
                .map_err(ToolExecError::Failed)
            })
            .await?;
            serde_json::to_value(started)
                .map_err(|error| ToolExecError::Failed(error.to_string()))
        }
        "stop_managed_server" => {
            let server_id = require_string(args, "serverId")?;
            recheck_write(ctx, name, admitted)?;
            crate::server_manager::stop_managed_server_for_state(
                ctx.app.clone(),
                &ctx.state,
                &ctx.servers,
                &server_id,
                false,
                ctx.turn.as_deref(),
            )
            .await
            .map_err(|error| {
                if error == crate::turn_signal::TURN_EXPIRED {
                    turn_expired()
                } else if error == crate::turn_signal::INVALID {
                    ToolExecError::PermissionDenied(error)
                } else {
                    ToolExecError::Failed(error)
                }
            })?;
            Ok(json!({ "serverId": server_id, "status": "stopping" }))
        }
        _ => Err(ToolExecError::UnknownTool(format!("Unknown tool '{name}'."))),
    }
}

/// The assistant and MCP entry point. It has no way to skip the backup.
pub(crate) async fn change_instance_loader_for_state(
    ctx: &crate::assistant::tools::ToolContext,
    admitted: crate::assistant::tools::Admission,
    instance_id: &str,
    loader: &str,
    loader_version: Option<String>,
) -> Result<InstanceLoaderChange, crate::assistant::tools::ToolExecError> {
    use crate::assistant::tools::{self, ToolExecError};
    let state = &ctx.state;
    let _operation = state
        .operation
        .try_lock()
        .map_err(|_| ToolExecError::Failed(tools::OPERATION_BUSY.into()))?;
    tools::recheck_write(ctx, "change_instance_loader", admitted)?;

    async fn change_instance_loader_for_state_locked(
        ctx: &tools::ToolContext,
        admitted: tools::Admission,
        app: &tauri::AppHandle,
        instance_id: &str,
        loader: &str,
        loader_version: Option<String>,
    ) -> Result<InstanceLoaderChange, ToolExecError> {
        let state = &ctx.state;
        let plan = plan_loader_switch(state, instance_id, loader, loader_version)
            .map_err(|error| ToolExecError::Failed(error.detail.unwrap_or(error.code)))?;
        tools::run_queued_write(ctx, "change_instance_loader", admitted, async {
            switch_instance_loader(app, state, plan, LoaderSwitchBackup::Required)
                .await
                .map_err(ToolExecError::Failed)
        }).await
    }

    change_instance_loader_for_state_locked(ctx, admitted, tools::require_app(ctx)?, instance_id, loader, loader_version)
        .await
}
