//! Exit diagnostics must work even if the step being timed never returns.

use std::time::{Duration, Instant};

pub(crate) const SLOW: Duration = Duration::from_secs(2);

/// Only for disposable cleanup. Dropping the receiver leaves the worker
/// alone. The launcher never joins a thread stuck in an OS service.
pub(crate) fn bounded(limit: Duration, action: impl FnOnce() + Send + 'static) -> bool {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("exit-cleanup".into()).spawn(move || {
        action();
        let _ = done.send(());
    }).is_ok() && wait.recv_timeout(limit).is_ok()
}

pub(crate) struct Timing {
    start: Instant,
    since: Instant,
    current: &'static str,
    longest: (&'static str, Duration),
    logged: bool,
}

impl Timing {
    pub(crate) fn new(step: &'static str, start: Instant) -> Self {
        Self { start, since: start, current: step, longest: (step, Duration::ZERO), logged: false }
    }

    fn sample(&mut self, now: Instant) {
        let spent = now.duration_since(self.since);
        if spent > self.longest.1 {
            self.longest = (self.current, spent);
        }
    }

    pub(crate) fn step(&mut self, next: &'static str, now: Instant) {
        self.sample(now);
        self.current = next;
        self.since = now;
    }

    pub(crate) fn slow_line(&mut self, now: Instant) -> Option<String> {
        let elapsed = now.duration_since(self.start);
        if elapsed <= SLOW || self.logged {
            return None;
        }
        self.logged = true;
        self.sample(now);
        Some(format!(
            "Slow exit elapsed={}ms slowest={} duration={}ms current={} current_duration={}ms",
            elapsed.as_millis(), self.longest.0, self.longest.1.as_millis(),
            self.current, now.duration_since(self.since).as_millis(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aurora_does_not_wait_for_stalled_cleanup() {
        let (release, stalled) = std::sync::mpsc::channel();
        let start = Instant::now();
        let finished = bounded(Duration::from_millis(50), move || {
            let _ = stalled.recv_timeout(Duration::from_secs(5));
        });
        let _ = release.send(());
        eprintln!("cleanup returned after {:?}", start.elapsed());
        assert!(!finished);
        assert!(bounded(Duration::from_secs(2), || {}));
    }

    #[test]
    fn aurora_names_the_longest_step_even_after_it_has_returned() {
        let start = Instant::now();
        let mut timing = Timing::new("settings", start);
        timing.step("server-stop", start + Duration::from_millis(1700));
        assert!(timing.slow_line(start + Duration::from_secs(2)).is_none());
        let line = timing.slow_line(start + Duration::from_millis(2100)).unwrap();
        assert!(line.contains("slowest=settings") && line.contains("1700ms"), "{line}");
        assert!(line.contains("current=server-stop") && line.contains("2100ms"), "{line}");
        assert_eq!(line.lines().count(), 1);
        assert!(timing.slow_line(start + Duration::from_secs(8)).is_none());
    }

    #[test]
    fn aurora_can_name_a_step_that_has_not_returned() {
        let start = Instant::now();
        let mut timing = Timing::new("window-close", start);
        timing.step("webview-teardown", start + Duration::from_millis(32));
        let line = timing.slow_line(start + Duration::from_secs(3)).unwrap();
        assert!(line.contains("slowest=webview-teardown") && line.contains("2968ms"), "{line}");
    }
}
