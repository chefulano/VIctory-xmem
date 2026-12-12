//! Opt-in, bounded timing aggregates; no input values are recorded.
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Window {
    pub polls: u64,
    pub max_poll_gap_us: u64,
    pub max_source_us: u64,
    pub max_publish_us: u64,
    pub max_callback_us: u64,
    pub current_calls: u64,
    pub max_current_gap_us: u64,
    pub max_current_wait_us: u64,
    pub max_poll_age_us: u64,
    pub next_calls: u64,
    pub max_next_backlog: u64,
}

#[derive(Default)]
pub(super) struct Probe {
    window: Window,
    last_poll: Option<u64>,
    last_publish: Option<u64>,
    last_current: Option<u64>,
    last_report: u64,
}

impl Probe {
    pub(super) fn publish(&mut self, start: u64, sampled: u64, published: u64) {
        let w = &mut self.window;
        w.polls += 1;
        if let Some(last) = self.last_poll.replace(start) {
            w.max_poll_gap_us = w.max_poll_gap_us.max(start.saturating_sub(last));
        }
        self.last_publish = Some(published);
        w.max_source_us = w.max_source_us.max(sampled.saturating_sub(start));
        w.max_publish_us = w.max_publish_us.max(published.saturating_sub(sampled));
    }

    pub(super) fn callback(&mut self, elapsed: u64) {
        self.window.max_callback_us = self.window.max_callback_us.max(elapsed);
    }

    pub(super) fn current(&mut self, start: u64, acquired: u64) {
        let w = &mut self.window;
        w.current_calls += 1;
        if let Some(last) = self.last_current {
            w.max_current_gap_us = w.max_current_gap_us.max(start.saturating_sub(last));
        }
        self.last_current = Some(self.last_current.map_or(start, |last| last.max(start)));
        w.max_current_wait_us = w.max_current_wait_us.max(acquired.saturating_sub(start));
        if let Some(last) = self.last_publish {
            w.max_poll_age_us = w.max_poll_age_us.max(acquired.saturating_sub(last));
        }
    }

    pub(super) fn next(&mut self, backlog: u64) {
        self.window.next_calls += 1;
        self.window.max_next_backlog = self.window.max_next_backlog.max(backlog);
    }

    pub(super) fn report(&mut self, now: u64) -> Option<Window> {
        if now.saturating_sub(self.last_report) < 1_000_000 {
            return None;
        }
        self.last_report = now;
        Some(std::mem::take(&mut self.window))
    }
}

pub(super) fn enabled() -> bool {
    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VICTORY_INPUT_TIMING").as_deref() == Ok("1"));
    *ENABLED
}

pub(super) fn record(now: u64, update: impl FnOnce(&mut Probe)) -> Option<Window> {
    static PROBE: LazyLock<Mutex<Probe>> = LazyLock::new(|| Mutex::new(Probe::default()));
    let mut probe = PROBE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    update(&mut probe);
    probe.report(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_source_lock_callback_and_history_delays() {
        let mut probe = Probe::default();
        probe.publish(10, 30, 70);
        probe.callback(80);
        probe.publish(210, 230, 270);
        probe.callback(80);
        probe.current(280, 300);
        probe.current(510, 560);
        probe.next(7);
        probe.next(2);
        assert!(probe.report(999_999).is_none());
        let w = probe.report(1_000_000).unwrap();
        assert_eq!(w, Window {
            polls: 2, max_poll_gap_us: 200, max_source_us: 20,
            max_publish_us: 40, max_callback_us: 80,
            current_calls: 2, max_current_gap_us: 230, max_current_wait_us: 50,
            max_poll_age_us: 290, next_calls: 2, max_next_backlog: 7,
        });
        assert!(probe.report(1_999_999).is_none());
        assert_eq!(probe.report(2_000_000), Some(Window::default()));
    }

    #[test]
    fn concurrent_read_completions_do_not_underflow_or_rewind_clock() {
        let mut probe = Probe::default();
        probe.publish(100, 120, 140);
        probe.current(200, 220);
        probe.current(130, 180);
        probe.current(250, 260);
        let w = probe.report(1_000_000).unwrap();
        assert_eq!(w.max_current_gap_us, 50);
        assert_eq!(w.max_current_wait_us, 50);
        assert_eq!(w.max_poll_age_us, 120);
    }

    #[test]
    fn unchanged_state_does_not_make_poll_age_grow() {
        let mut probe = Probe::default();
        for n in 0..125 {
            let at = n * 8_000;
            probe.publish(at, at + 100, at + 200);
            probe.current(at + 400, at + 500);
        }
        let w = probe.report(1_000_000).unwrap();
        assert_eq!(w.max_poll_gap_us, 8_000);
        assert_eq!(w.max_poll_age_us, 300);
    }
}
