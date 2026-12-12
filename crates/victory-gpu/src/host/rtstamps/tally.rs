//! What the read stamps add up to: by title pipeline, with a small
//! histogram of single dispatches, the empty ones and those behind a
//! waiting barrier; and the host's own scopes (`port:` and the sampled
//! `game:` ones), kept apart from the title's pipelines.

use std::collections::HashMap;

/// What kind of dispatch a pair is of.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) enum Kind {
    /// A stage of the structure builder.
    Builder,
    /// A program that reads title memory by address (walks the structures).
    Walks,
    /// A lifted native ray-query program.
    Lifted,
    /// Any other compute dispatch.
    #[default]
    Other,
}

impl Kind {
    pub(crate) const ALL: [Kind; 4] = [Kind::Builder, Kind::Walks, Kind::Lifted, Kind::Other];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Builder => "the structure builder",
            Kind::Walks => "programs that walk the structures",
            Kind::Lifted => "programs with hardware ray queries",
            Kind::Other => "other dispatches",
        }
    }
}

/// Buckets of one dispatch's microseconds: under 1, 1 to 2, 2 to 4, ...
/// 32 to 64, 64 or more.
pub(crate) const BUCKETS: usize = 8;

/// The bucket of a dispatch of `us` microseconds.
pub(crate) fn bucket(us: f64) -> usize {
    let mut b = 0;
    let mut edge = 1.0;
    while b + 1 < BUCKETS && us >= edge {
        b += 1;
        edge *= 2.0;
    }
    b
}

/// One title dispatch as its stamps read.
pub(crate) struct Stamped {
    pub(crate) pso: usize,
    pub(crate) kind: Kind,
    pub(crate) ticks: u64,
    /// The thread groups it asked for; `None` if the card reads them from a
    /// record.
    pub(crate) groups: Option<u64>,
    /// A waiting barrier of the title's came before it (since the last
    /// dispatch or draw of its list).
    pub(crate) waited: bool,
    /// The title queue that sent its list (its address); `None` if the list
    /// was not seen sent.
    pub(crate) queue: Option<usize>,
}

/// What the stamps of one pipeline's dispatches add up to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Per {
    pub(crate) kind: Kind,
    pub(crate) dispatches: u64,
    pub(crate) ticks: u64,
    /// The shortest single dispatch, in ticks.
    pub(crate) least: u64,
    /// Dispatches that asked for some groups directly, and those groups.
    pub(crate) counted: u64,
    pub(crate) groups: u64,
    /// Direct dispatches that asked for no group.
    pub(crate) empty: u64,
    /// Dispatches behind a waiting barrier, and their ticks.
    pub(crate) waited: u64,
    pub(crate) waited_ticks: u64,
    /// Dispatches by [`bucket`].
    pub(crate) hist: [u64; BUCKETS],
}

impl Per {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            dispatches: 0,
            ticks: 0,
            least: u64::MAX,
            counted: 0,
            groups: 0,
            empty: 0,
            waited: 0,
            waited_ticks: 0,
            hist: [0; BUCKETS],
        }
    }

    fn add(&mut self, d: &Stamped, ticks_per_us: f64) {
        self.dispatches += 1;
        self.ticks += d.ticks;
        self.least = self.least.min(d.ticks);
        match d.groups {
            Some(0) => self.empty += 1,
            Some(groups) => {
                self.counted += 1;
                self.groups += groups;
            }
            None => {}
        }
        if d.waited {
            self.waited += 1;
            self.waited_ticks += d.ticks;
        }
        self.hist[bucket(d.ticks as f64 / ticks_per_us)] += 1;
    }

    fn merge(&mut self, o: &Per) {
        self.dispatches += o.dispatches;
        self.ticks += o.ticks;
        self.least = self.least.min(o.least);
        self.counted += o.counted;
        self.groups += o.groups;
        self.empty += o.empty;
        self.waited += o.waited;
        self.waited_ticks += o.waited_ticks;
        for (h, o) in self.hist.iter_mut().zip(o.hist) {
            *h += o;
        }
    }
}

#[derive(Default, Debug)]
pub(crate) struct Tally {
    /// The title's dispatches by pipeline (its state object's address).
    pub(crate) pipelines: HashMap<usize, Per>,
    /// The same dispatches by the title queue that sent their list.
    pub(crate) queues: HashMap<Option<usize>, Per>,
    /// The host's scopes by label: dispatches or passes (weighted, for the
    /// sampled ones), and ticks (weighted).
    pub(crate) scopes: HashMap<&'static str, (u64, u64)>,
    /// Pairs never written (their list did not run).
    pub(crate) lost: u64,
}

impl Tally {
    pub(crate) fn dispatch(&mut self, d: Stamped, ticks_per_us: f64) {
        self.queues
            .entry(d.queue)
            .or_insert_with(|| Per::new(Kind::Other))
            .add(&d, ticks_per_us);
        self.pipelines
            .entry(d.pso)
            .or_insert_with(|| Per::new(d.kind))
            .add(&d, ticks_per_us);
    }

    /// A host scope of `ticks`, standing for `weight` like it.
    pub(crate) fn scope(&mut self, label: &'static str, weight: u64, ticks: u64) {
        let s = self.scopes.entry(label).or_default();
        s.0 += weight;
        s.1 += ticks.saturating_mul(weight);
    }

    /// Every title dispatch of `kind`, or of every kind, as one.
    pub(crate) fn total(&self, kind: Option<Kind>) -> Per {
        let mut all = Per::new(kind.unwrap_or_default());
        for per in self.pipelines.values() {
            if kind.is_none_or(|k| k == per.kind) {
                all.merge(per);
            }
        }
        all
    }

    /// The pipelines, the most time first.
    pub(crate) fn by_time(&self) -> Vec<(usize, &Per)> {
        let mut all: Vec<(usize, &Per)> = self.pipelines.iter().map(|(&k, v)| (k, v)).collect();
        all.sort_unstable_by_key(|(pso, per)| (std::cmp::Reverse(per.ticks), *pso));
        all
    }

    pub(crate) fn merge_into(&self, into: &mut Tally) {
        for (&pso, per) in &self.pipelines {
            into.pipelines
                .entry(pso)
                .or_insert_with(|| Per::new(per.kind))
                .merge(per);
        }
        for (&queue, per) in &self.queues {
            into.queues
                .entry(queue)
                .or_insert_with(|| Per::new(Kind::Other))
                .merge(per);
        }
        for (&label, &(n, t)) in &self.scopes {
            let s = into.scopes.entry(label).or_default();
            s.0 += n;
            s.1 += t;
        }
        into.lost += self.lost;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamped(pso: usize, ticks: u64, groups: Option<u64>, waited: bool) -> Stamped {
        Stamped {
            pso,
            kind: Kind::Other,
            ticks,
            groups,
            waited,
            queue: None,
        }
    }

    /// The stamped time is kept by the title queue that sent the list too,
    /// across pipelines; a list not seen sent counts apart; the session adds
    /// the reports up.
    #[test]
    fn dispatches_add_up_by_the_queue_that_sent_them() {
        let mut session = Tally::default();
        for _ in 0..2 {
            let mut t = Tally::default();
            for (pso, queue, ticks, waited) in [
                (7, Some(1), 4, true),
                (8, Some(1), 6, false),
                (7, Some(2), 3, false),
                (7, None, 5, false),
            ] {
                let d = Stamped {
                    queue,
                    ..stamped(pso, ticks, None, waited)
                };
                t.dispatch(d, 1.0);
            }
            let one = &t.queues[&Some(1)];
            assert_eq!(
                (one.dispatches, one.ticks, one.waited, one.waited_ticks),
                (2, 10, 1, 4)
            );
            assert_eq!(t.queues[&Some(2)].ticks, 3);
            assert_eq!(t.queues[&None].ticks, 5);
            assert_eq!(t.pipelines[&7].dispatches, 3);
            t.merge_into(&mut session);
        }
        assert_eq!(session.queues[&Some(1)].ticks, 20);
        assert_eq!(session.queues[&None].dispatches, 2);
    }

    #[test]
    fn a_dispatch_falls_in_the_bucket_of_its_power_of_two() {
        assert_eq!(bucket(0.0), 0);
        assert_eq!(bucket(0.99), 0);
        assert_eq!(bucket(1.0), 1);
        assert_eq!(bucket(1.9), 1);
        assert_eq!(bucket(2.0), 2);
        assert_eq!(bucket(7.9), 3);
        assert_eq!(bucket(8.0), 4);
        assert_eq!(bucket(63.9), 6);
        assert_eq!(bucket(64.0), 7);
        assert_eq!(bucket(10_000.0), 7);
    }

    /// One pipeline: an empty direct dispatch is counted as empty and not
    /// in the mean of groups; a dispatch sized by a record in neither; the
    /// one behind a wait is told apart; every one is in the histogram. The
    /// host's scopes never become a pipeline.
    #[test]
    fn a_pipeline_keeps_its_histogram_its_empty_and_its_waited_dispatches() {
        let mut t = Tally::default();
        // One tick a microsecond.
        t.dispatch(stamped(7, 2, Some(1), true), 1.0);
        t.dispatch(stamped(7, 6, Some(0), false), 1.0);
        t.dispatch(stamped(7, 40, None, false), 1.0);
        t.dispatch(stamped(7, 3, Some(5), false), 1.0);
        t.scope("port: alias copy", 1, 9);
        t.scope("game: compute", 32, 2);
        let per = &t.pipelines[&7];
        assert_eq!(per.dispatches, 4);
        assert_eq!(per.ticks, 51);
        assert_eq!(per.least, 2);
        assert_eq!((per.counted, per.groups, per.empty), (2, 6, 1));
        assert_eq!((per.waited, per.waited_ticks), (1, 2));
        assert_eq!(per.hist, [0, 0, 2, 1, 0, 0, 1, 0]);
        assert_eq!(t.pipelines.len(), 1);
        assert_eq!(t.scopes["port: alias copy"], (1, 9));
        assert_eq!(t.scopes["game: compute"], (32, 64));
        assert_eq!(t.total(None).dispatches, 4);
        assert_eq!(t.total(Some(Kind::Walks)).dispatches, 0);
    }

    /// The session's totals are the sum of the reports: nothing cut, the
    /// shortest the shortest of all.
    #[test]
    fn reports_add_up_to_the_session() {
        let mut session = Tally::default();
        for (ticks, waited) in [(5u64, false), (1, true)] {
            let mut report = Tally::default();
            report.dispatch(stamped(1, ticks, Some(1), waited), 1.0);
            report.dispatch(stamped(2, 100, None, false), 1.0);
            report.lost = 3;
            report.merge_into(&mut session);
        }
        let one = &session.pipelines[&1];
        assert_eq!((one.dispatches, one.ticks, one.least), (2, 6, 1));
        assert_eq!(one.waited, 1);
        assert_eq!(one.hist, [0, 1, 0, 1, 0, 0, 0, 0]);
        assert_eq!(session.lost, 6);
        let order: Vec<usize> = session.by_time().iter().map(|(pso, _)| *pso).collect();
        assert_eq!(order, [2, 1]);
    }
}
