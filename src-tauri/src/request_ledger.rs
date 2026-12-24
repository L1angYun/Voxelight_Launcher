use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

const DEFAULT_TTL: Duration = Duration::from_secs(10 * 60);

struct Entry {
    cell: Arc<dyn Any + Send + Sync>,
    finished_at: Mutex<Option<Instant>>,
}

type Clock = dyn Fn() -> Instant + Send + Sync;

/// Runs a replayed IPC command at most once per request id.
pub(crate) struct RequestLedger {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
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
            ttl,
            clock,
        }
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
        let now = (self.clock)();
        let entry = {
            let mut entries = self.entries.lock().unwrap_or_else(|error| error.into_inner());
            entries.retain(|_, entry| {
                let finished = entry
                    .finished_at
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                match *finished {
                    Some(at) => now.saturating_duration_since(at) < self.ttl,
                    None => true,
                }
            });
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
