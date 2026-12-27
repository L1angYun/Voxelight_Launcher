use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

mod snapshots;

const DEFAULT_TTL: Duration = Duration::from_secs(10 * 60);

struct Entry {
    cell: Arc<dyn Any + Send + Sync>,
    finished_at: Mutex<Option<Instant>>,
}

type Clock = dyn Fn() -> Instant + Send + Sync;

/// Runs a replayed IPC command at most once per request id.
pub(crate) struct RequestLedger {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    snapshots: Arc<snapshots::Budget>,
    ttl: Duration,
    clock: Arc<Clock>,
}

impl Default for RequestLedger {
    fn default() -> Self {
        Self::with_clock(DEFAULT_TTL, Arc::new(Instant::now))
    }
}

impl RequestLedger {
    fn with_clock(ttl: Duration, clock: Arc<Clock>) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            snapshots: Default::default(),
            ttl,
            clock,
        }
    }

    /// The desktop timer also calls this when the player leaves the launcher idle.
    pub(crate) fn expire(&self) {
        drop(self.pruned_entries());
    }

    fn pruned_entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Entry>>> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let now = (self.clock)();
        entries.retain(|_, entry| {
            let finished = entry.finished_at.lock().unwrap_or_else(|e| e.into_inner());
            finished.is_none_or(|at| now.saturating_duration_since(at) < self.ttl)
        });
        entries
    }

    /// Share the scan and its exact reply, including errors. Only the initializer
    /// gets the original tree. Replays rebuild it without consulting live state.
    pub(crate) async fn snapshot<T>(
        &self, request_id: Option<&str>, directory: &std::path::Path,
        run: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String>
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
    {
        if !request_id.is_some_and(valid_id) {
            return run.await;
        }
        let mut original = None;
        // Keep distinct wire types distinct in the type-erased ledger even
        // though their compressed representations have the same Rust type.
        let (stored, _) = self.once(request_id, async {
            let value = run.await?;
            let budget = self.snapshots.clone();
            let directory = directory.to_owned();
            let (value, stored) = tokio::task::spawn_blocking(move || {
                let stored = budget.store(&directory, &value);
                (value, stored)
            }).await.map_err(|error| error.to_string())?;
            original = Some(value);
            stored.map(|reply| (Arc::new(reply), std::marker::PhantomData::<fn() -> T>))
                .map_err(|error| error.to_string())
        }).await?;
        if let Some(value) = original {
            return Ok(value);
        }
        tokio::task::spawn_blocking(move || stored.read()).await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    /// The task goes on the heap before anything waits on it. Tauri builds each
    /// command's future on the main thread, whose stack is 1 MB on Windows, and
    /// a launch held inline, once for each branch below, overflowed it.
    pub(crate) fn once<'a, T, F>(&'a self, request_id: Option<&'a str>, run: F) -> impl Future<Output = T> + 'a
    where
        T: Clone + Send + Sync + 'static,
        F: Future<Output = T> + 'a,
    {
        self.once_boxed(request_id, Box::pin(run))
    }

    async fn once_boxed<T, F>(&self, request_id: Option<&str>, run: Pin<Box<F>>) -> T
    where
        T: Clone + Send + Sync + 'static,
        F: Future<Output = T>,
    {
        let Some(id) = request_id.filter(|id| valid_id(id)) else {
            return run.await;
        };
        let entry = {
            let mut entries = self.pruned_entries();
            if entries
                .get(id)
                .is_some_and(|entry| !entry.cell.is::<OnceCell<T>>())
            {
                entries.remove(id);
            }
            entries
                .entry(id.to_owned())
                .or_insert_with(|| {
                    let cell: Arc<dyn Any + Send + Sync> =
                        Arc::new(OnceCell::<T>::new());
                    Arc::new(Entry {
                        cell,
                        finished_at: Mutex::new(None),
                    })
                })
                .clone()
        };
        let cell = Arc::downcast::<OnceCell<T>>(Arc::clone(&entry.cell))
            .expect("request ledger entry type was checked under the lock");
        let weak = Arc::downgrade(&entry);
        let clock = Arc::clone(&self.clock);
        let value = cell
            .get_or_init(|| async {
                let value = run.await;
                if let Some(entry) = weak.upgrade() {
                    let mut finished = entry
                        .finished_at
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    if finished.is_none() {
                        *finished = Some(clock());
                    }
                }
                value
            })
            .await;
        value.clone()
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests;
