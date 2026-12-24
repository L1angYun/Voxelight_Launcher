//! How many connections all downloads share, and who gets the next one.

use futures_util::pin_mut;
use std::sync::Mutex;


#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

/// The download concurrency bounds: at least one transfer, never more than 16.
pub(crate) const CONNECTIONS_MIN: usize = 1;
pub(crate) const CONNECTIONS_MAX: usize = 16;

pub(crate) fn clamp_connections(limit: usize) -> usize {
    limit.clamp(CONNECTIONS_MIN, CONNECTIONS_MAX)
}

pub(crate) struct ConnectionsState {
    limit: usize,
    in_use: usize,
    waiting: usize,
}

/// How many file transfers may be in flight at once: the download
/// concurrency setting. A transfer holds a permit from its first request to
/// the end of its body.
pub(crate) struct Connections {
    state: Mutex<ConnectionsState>,
    notify: tokio::sync::Notify,
    /// The task whose transfers take these permits now (one runs at a time);
    /// parts record it, so a clear knows which task may resume each part.
    owner: Mutex<Option<String>>,
    #[cfg(test)]
    peak: AtomicUsize,
}

/// One transfer in flight; dropping it frees the connection.
pub(crate) struct ConnectionPermit<'a> {
    connections: &'a Connections,
}

/// Counts one waiter while it waits; cancelling the wait drops this guard too.
pub(crate) struct Waiting<'a> {
    connections: &'a Connections,
}

impl<'a> Waiting<'a> {
    fn new(connections: &'a Connections) -> Self {
        connections.lock().waiting += 1;
        Self { connections }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = self.connections.lock();
        state.waiting = state.waiting.saturating_sub(1);
    }
}

impl Connections {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(ConnectionsState {
                limit: clamp_connections(limit),
                in_use: 0,
                waiting: 0,
            }),
            notify: tokio::sync::Notify::new(),
            owner: Mutex::new(None),
            #[cfg(test)]
            peak: AtomicUsize::new(0),
        }
    }

    /// The running task the transfers belong to, if any.
    pub(crate) fn owner(&self) -> Option<String> {
        self.owner.lock().unwrap_or_else(|error| error.into_inner()).clone()
    }

    pub(crate) fn set_owner(&self, owner: Option<&str>) {
        let mut current = self.owner.lock().unwrap_or_else(|error| error.into_inner());
        if current.as_deref() != owner {
            *current = owner.map(str::to_owned);
        }
    }

    pub(crate) fn set_limit(&self, limit: usize) {
        self.lock().limit = clamp_connections(limit);
        self.notify.notify_waiters();
    }

    #[cfg(test)]
    pub(crate) fn limit(&self) -> usize {
        self.lock().limit
    }

    #[cfg(test)]
    pub(crate) fn in_use(&self) -> usize {
        self.lock().in_use
    }

    /// Takes a permit if one is free; a spare must also leave waiting
    /// transfers their turn.
    fn take(&self, spare: bool) -> Option<ConnectionPermit<'_>> {
        {
            let mut state = self.lock();
            if state.in_use >= state.limit || (spare && state.waiting > 0) {
                return None;
            }
            state.in_use += 1;
            #[cfg(test)]
            self.peak.fetch_max(state.in_use, Ordering::Relaxed);
        }
        Some(ConnectionPermit { connections: self })
    }

    /// Waits for a free connection.
    pub(crate) async fn acquire(&self) -> ConnectionPermit<'_> {
        // Counted as waiting for the whole wait, so no spare slips in between.
        let waiting = Waiting::new(self);
        loop {
            // Register before checking so a permit freed in between wakes us.
            let notified = self.notify.notified();
            pin_mut!(notified);
            notified.as_mut().enable();
            if let Some(permit) = self.take(false) {
                drop(waiting);
                return permit;
            }
            notified.await;
        }
    }

    /// A spare connection for an extra segment: None when all are in use or
    /// any transfer is waiting for one (a waiting file goes first).
    pub(crate) fn try_acquire_spare(&self) -> Option<ConnectionPermit<'_>> {
        self.take(true)
    }

    /// The most permits held at once since the last reset (tests only).
    #[cfg(test)]
    pub(crate) fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn reset_peak(&self) {
        self.peak.store(0, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ConnectionsState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for ConnectionPermit<'_> {
    fn drop(&mut self) {
        {
            let mut state = self.connections.lock();
            state.in_use = state.in_use.saturating_sub(1);
        }
        self.connections.notify.notify_waiters();
    }
}
