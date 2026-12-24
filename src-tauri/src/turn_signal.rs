//! Stopping a turn of the assistant, also while its action waits.

use std::{collections::HashMap, sync::{Mutex, atomic::{AtomicBool, Ordering}}, time::Instant};

pub(crate) const INVALID: &str = "assistant.invalidSession";

#[derive(Default)]
pub(crate) struct Signal {
    pub(crate) stopped: AtomicBool,
    // After write admission the worker must be able to report the outcome,
    // even when the deadline prevents any further action.
    pub(crate) write_admitted: AtomicBool,
    pub(crate) publication: Mutex<()>,
    // Successful local classifications only. Model text never supplies a repair target.
    pub(crate) diagnoses: Mutex<Option<HashMap<String, bool>>>,
    /// The instance an automatic crash check is about. It limits the tools and the instance list.
    pub(crate) crash_instance: Mutex<Option<String>>,
    pub(crate) reservations: crate::downloads::TurnReservations,
    // Only a running worker or blocking scan should extend the slot lifetime.
    pub(crate) permit: std::sync::Weak<tokio::sync::OwnedSemaphorePermit>,
    pub(crate) notify: tokio::sync::Notify,
    // The running turn's deadline. A write that has not started by then never starts.
    pub(crate) deadline: Mutex<Option<Instant>>,
}

impl Signal {
    pub(crate) fn record_diagnosis(&self, id: String, actionable: bool) {
        if let Some(active) = self.diagnoses.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            active.insert(id, actionable);
        }
    }

    pub(crate) fn repair_target(&self) -> Option<String> {
        let diagnoses = self.diagnoses.lock().unwrap_or_else(|p| p.into_inner());
        let diagnoses = diagnoses.as_ref()?;
        if diagnoses.len() != 1 { return None; }
        diagnoses.iter().find_map(|(id, actionable)| actionable.then(|| id.clone()))
    }

    pub(crate) fn crash_instance(&self) -> Option<String> {
        self.crash_instance.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    pub(crate) fn set_deadline(&self, deadline: Instant) {
        *self.deadline.lock().unwrap_or_else(|p| p.into_inner()) = Some(deadline);
    }
    pub(crate) fn deadline(&self) -> Option<Instant> {
        *self.deadline.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub(crate) fn expired(&self) -> bool {
        self.deadline().is_some_and(|deadline| Instant::now() >= deadline)
    }
    pub(crate) fn while_active(&self, publish: impl FnOnce()) {
        let _guard = self.publication.lock().unwrap_or_else(|p| p.into_inner());
        if !self.stopped() {
            publish();
        }
    }
    pub(crate) fn stop(&self) {
        {
            let _guard = self.publication.lock().unwrap_or_else(|p| p.into_inner());
            self.stopped.store(true, Ordering::Release);
        }
        self.notify.notify_one();
        self.reservations.cancel();
    }
    pub async fn until_cancelled<T>(
        &self,
        future: impl std::future::Future<Output = T>,
    ) -> Result<T, String> {
        if self.stopped() {
            return Err(INVALID.into());
        }
        match futures_util::future::select(Box::pin(self.notify.notified()), Box::pin(future)).await
        {
            futures_util::future::Either::Left(_) => Err(INVALID.into()),
            futures_util::future::Either::Right((v, _)) => Ok(v),
        }
    }
}

pub(crate) const TURN_EXPIRED: &str = "This request ran out of time.";
