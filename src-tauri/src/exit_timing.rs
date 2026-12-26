//! Exit diagnostics must work even if the step being timed never returns.

use std::time::{Duration, Instant};

pub(crate) const SLOW: Duration = Duration::from_secs(2);
pub(crate) const RENDERER_LIMIT: Duration = Duration::from_secs(10);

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
        if self.current == "decision" { return; }
        let spent = now.duration_since(self.since);
        if spent > self.longest.1 {
            self.longest = (self.current, spent);
        }
    }

    pub(crate) fn step(&mut self, next: &'static str, now: Instant) {
        if next == self.current { return; }
        if self.current == "decision" {
            self.start += now.duration_since(self.since);
        }
        self.sample(now);
        self.current = next;
        self.since = now;
    }

    fn elapsed(&self, now: Instant) -> Duration {
        let end = if self.current == "decision" { self.since } else { now };
        end.duration_since(self.start)
    }

    pub(crate) fn renderer_expired(&self, now: Instant) -> bool {
        self.current == "renderer" && now.duration_since(self.since) >= RENDERER_LIMIT
    }

    pub(crate) fn due(&self, now: Instant) -> bool {
        !self.logged && self.elapsed(now) > SLOW
    }

    pub(crate) fn remaining(&self, now: Instant) -> Option<Duration> {
        if self.logged { return None; }
        let left = SLOW.saturating_sub(self.elapsed(now));
        // Recheck after a prompt without counting time spent answering it.
        Some(if self.current == "decision" { Duration::from_millis(50) } else { left + Duration::from_millis(1) })
    }

    pub(crate) fn slow_line(&mut self, now: Instant) -> Option<String> {
        if !self.due(now) {
            return None;
        }
        self.logged = true;
        let elapsed = self.elapsed(now);
        self.sample(now);
        Some(format!(
            "Slow exit elapsed={}ms slowest={} duration={}ms current={} current_duration={}ms",
            elapsed.as_millis(), self.longest.0, self.longest.1.as_millis(),
            self.current, if self.current == "decision" { 0 } else { now.duration_since(self.since).as_millis() },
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
    fn aurora_review_counts_lookup_and_native_work_but_excludes_player_decisions() {
        let start = Instant::now();
        let mut timing = Timing::new("server-lookup", start);
        timing.step("decision", start + Duration::from_millis(1400));
        assert!(timing.slow_line(start + Duration::from_secs(20)).is_none());
        timing.step("settings", start + Duration::from_millis(21_400));
        timing.step("game-checkpoint", start + Duration::from_millis(21_500));
        let line = timing.slow_line(start + Duration::from_millis(22_400)).unwrap();
        assert!(line.contains("elapsed=2400ms slowest=server-lookup duration=1400ms"), "{line}");
        assert!(line.contains("current=game-checkpoint"), "{line}");
    }

    #[test]
    fn aurora_expires_a_missing_renderer_response_but_never_a_decision_or_native_save() {
        let start = Instant::now();
        for step in ["renderer", "decision", "profile-save", "game-checkpoint", "server-stop"] {
            let timing = Timing::new(step, start);
            assert!(!timing.renderer_expired(start + Duration::from_secs(9)));
            assert_eq!(timing.renderer_expired(start + Duration::from_secs(10)), step == "renderer");
        }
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
