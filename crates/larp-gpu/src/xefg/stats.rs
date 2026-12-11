//! Process-wide counters survive replacement and resizing of the Intel presenter.
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(super) enum Outcome {
    Confirmed2x,
    Single,
    Passthrough,
    Unverified,
    NoPresent,
}

#[derive(Default)]
struct Counts {
    samples: u64,
    confirmed: u64,
    single: u64,
    passthrough: u64,
    unverified: u64,
    no_present: u64,
    gaps_after_first: u64,
    missing_capture: super::capture_log::Run,
    gap_reasons: BTreeMap<&'static str, u64>,
    previous_samples: u64,
    previous_confirmed: u64,
    reported_at: Option<Instant>,
}

impl Counts {
    fn write(&mut self, reason: &str, now: Instant) {
        tracing::info!(
            reason,
            interval_samples = self.samples - self.previous_samples,
            interval_2x = self.confirmed - self.previous_confirmed,
            total_samples = self.samples,
            confirmed_2x = self.confirmed,
            single = self.single,
            passthrough = self.passthrough,
            unverified = self.unverified,
            no_present = self.no_present,
            gaps_after_first_2x = self.gaps_after_first,
            gaps_by_reason_after_first_2x = ?self.gap_reasons,
            "XeSS-FG session"
        );
        self.missing_capture.report(reason);
        self.previous_samples = self.samples;
        self.previous_confirmed = self.confirmed;
        self.reported_at = Some(now);
    }
}

static COUNTS: std::sync::LazyLock<Mutex<Counts>> = std::sync::LazyLock::new(Mutex::default);

pub(super) fn record_with_reason(outcome: Outcome, reason: &'static str) {
    let mut c = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    c.samples += 1;
    if c.confirmed != 0 {
        c.missing_capture.observe(matches!(outcome, Outcome::Passthrough), reason);
    }
    let first_gap = !matches!(outcome, Outcome::Confirmed2x) && c.confirmed != 0 && c.gaps_after_first == 0;
    if !matches!(outcome, Outcome::Confirmed2x) && c.confirmed != 0 {
        c.gaps_after_first += 1;
        *c.gap_reasons.entry(reason).or_default() += 1;
    }
    let first_confirmation = matches!(outcome, Outcome::Confirmed2x) && c.confirmed == 0;
    match outcome {
        Outcome::Confirmed2x => c.confirmed += 1,
        Outcome::Single => c.single += 1,
        Outcome::Passthrough => c.passthrough += 1,
        Outcome::Unverified => c.unverified += 1,
        Outcome::NoPresent => c.no_present += 1,
    }
    if first_gap {
        c.write("first_gap", now);
    } else if first_confirmation {
        c.write("first_2x", now);
    } else if c.reported_at.is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5)) {
        c.write("interval", now);
    }
}

pub(super) fn report(reason: &str) {
    let mut c = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    if c.samples != 0 {
        c.write(reason, Instant::now());
    }
}
