//! Shared save barrier for closing the window and handing off a launcher update.

use crate::state::LauncherState;
use std::{sync::Arc, time::Duration};

/// A cancelled or refused handoff restores admission, including on early returns.
pub(crate) struct PreparedExit<'a>(&'a LauncherState);

impl PreparedExit<'_> {
    pub(crate) fn commit(self) {
        std::mem::forget(self);
    }
}

impl Drop for PreparedExit<'_> {
    fn drop(&mut self) {
        self.0.set_closing(false);
    }
}

pub(crate) async fn prepare(
    state: &Arc<LauncherState>,
    step: impl Fn(&'static str) + Send + 'static,
) -> Option<PreparedExit<'_>> {
    if !state.begin_close() {
        return None;
    }
    let saves = PreparedExit(state);
    let writer = state.clone();
    let prepare = tauri::async_runtime::spawn_blocking(move || finish_saves(&writer, step));
    matches!(tokio::time::timeout(Duration::from_secs(5), prepare).await, Ok(Ok(true))).then_some(saves)
}

fn finish_saves(state: &LauncherState, step: impl Fn(&'static str)) -> bool {
    step("profile-save");
    if !state.wait_for_save() {
        return false;
    }
    #[cfg(windows)]
    {
        step("game-checkpoint");
        if !crate::processes::checkpoint_games(state) {
            return false;
        }
    }
    step("game-output");
    loop {
        if !state.games.output.flush() {
            return false;
        }
        // Unregister can queue a newer record during the drain, when normal
        // credit is closed. After any disk retry, check all outputs again.
        #[cfg(windows)]
        if !state.games.final_checkpoints.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            if !crate::processes::retry_final_checkpoints(state) {
                return false;
            }
            continue;
        }
        return true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aurora_close_waits_for_an_admitted_bookmark_behind_an_operation() {
        use std::{future::Future, task::{Context, Waker}};
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            directory.path().to_owned(), Default::default(), crate::storage::test_client(),
        ));
        let _busy = state.operation.try_lock().unwrap();
        let bookmark = || Box::pin(crate::servers::save_server_for_state(
            &state, "Aurora", None, "Aurora".into(), "localhost".into(), false,
        ));
        let mut context = Context::from_waker(Waker::noop());
        let mut queued = bookmark();
        assert!(queued.as_mut().poll(&mut context).is_pending());
        state.set_closing(true);
        let closing = state.clone();
        let (done, wait) = std::sync::mpsc::channel();
        let drain = std::thread::spawn(move || done.send(closing.wait_for_save()).unwrap());
        assert!(wait.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(matches!(bookmark().as_mut().poll(&mut context), std::task::Poll::Ready(Err(_))));
        drop(queued);
        assert!(wait.recv_timeout(Duration::from_secs(5)).unwrap());
        drain.join().unwrap();
    }

    #[test]
    fn aurora_refused_update_restores_admission_after_draining_a_world_write() {
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            directory.path().to_owned(), Default::default(), crate::storage::test_client(),
        ));
        tauri::async_runtime::block_on(async {
            let writing = state.admit_file_write().unwrap();
            let mut preparation = Box::pin(prepare(&state, |_| {}));
            assert!(tokio::time::timeout(Duration::from_millis(50), preparation.as_mut()).await.is_err());
            assert!(state.admit_file_write().is_err());
            drop(writing);
            let gate = preparation.await.unwrap();
            assert!(state.update(|_| Ok(())).is_err());
            assert!(prepare(&state, |_| {}).await.is_none());
            drop(gate);
            assert!(state.admit_file_write().is_ok());
            state.update(|_| Ok(())).unwrap();
        });
    }

    #[test]
    fn aurora_review_drains_the_writer_and_excludes_late_writes() {
        use std::sync::mpsc::channel;
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            directory.path().to_owned(), Default::default(), crate::storage::test_client(),
        ));
        let writer = state.clone();
        let (entered, saving) = channel();
        let (release, held) = channel();
        let save = std::thread::spawn(move || {
            writer.update(|data| {
                entered.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(10)).unwrap();
                data.config.check_for_updates = !data.config.check_for_updates;
                Ok(())
            }).unwrap();
        });
        saving.recv_timeout(Duration::from_secs(10)).unwrap();
        let (done, wait) = channel();
        state.set_closing(true);
        let closing = state.clone();
        let drain = std::thread::spawn(move || {
            assert!(finish_saves(&closing, |_| {}));
            done.send(()).unwrap();
        });
        assert!(wait.recv_timeout(Duration::from_millis(50)).is_err());
        release.send(()).unwrap();
        save.join().unwrap();
        drain.join().unwrap();
        wait.try_recv().unwrap();
        assert!(directory.path().join("state.json").is_file());
        assert!(state.update(|_| Ok(())).is_err());
        assert!(state.save().is_err());
        state.set_closing(false);
        state.update(|_| Ok(())).unwrap();
        state.save().unwrap();
    }
}
