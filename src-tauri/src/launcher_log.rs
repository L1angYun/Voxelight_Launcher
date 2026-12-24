//! What a task writes to the launcher log and tells the window.

use crate::{models::{LogEvent, ProgressEvent}, state::LauncherState};
use tauri::{AppHandle, Emitter};

pub fn log(app: &AppHandle, state: &LauncherState, level: &str, message: impl Into<String>) {
    log_optional(Some(app), state, None, level, message);
}

pub(crate) fn log_optional(
    app: Option<&AppHandle>, state: &LauncherState, game_id: Option<&str>, level: &str, message: impl Into<String>,
) {
    let event = LogEvent {
        game_id: game_id.map(str::to_owned),
        level: level.into(),
        message: crate::redaction::redact(&message.into()),
        timestamp: chrono::Utc::now().to_rfc3339(),
    };
    let directory = state.data_dir.join("logs");
    let _ = crate::process_output::append_log(
        &directory,
        &format!("{} [{}] {}\n", event.timestamp, event.level, event.message),
    );
    if let Some(app) = app {
        let _ = app.emit("launcher://log", event);
    }
}

pub fn progress(
    app: &AppHandle,
    state: &LauncherState,
    version: &str,
    stage: &str,
    completed: usize,
    total: usize,
    bytes_completed: u64,
    bytes_total: u64,
    message: impl Into<String>,
) {
    progress_optional(
        Some(app),
        state,
        version,
        stage,
        completed,
        total,
        bytes_completed,
        bytes_total,
        message,
    );
}

pub(crate) fn progress_optional(
    app: Option<&AppHandle>,
    state: &LauncherState,
    version: &str,
    stage: &str,
    completed: usize,
    total: usize,
    bytes_completed: u64,
    bytes_total: u64,
    message: impl Into<String>,
) {
    let event = ProgressEvent {
        task_id: String::new(),
        operation: String::new(),
        stage: stage.into(),
        completed,
        total,
        bytes_completed,
        bytes_total,
        message: message.into(),
        version_id: version.into(),
    };
    if let Some(event) = state.control.record_progress(event) {
        if let Some(app) = app {
            let _ = app.emit("launcher://progress", event);
        }
    }
}

/// The game's own line that its graphics backend is up, so `lwjgl.dll` has loaded.
pub(crate) fn graphics_backend_line(line: &str) -> bool {
    line.contains("Backend library:") || line.contains("LWJGL Version:")
}
