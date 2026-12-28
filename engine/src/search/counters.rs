// SPDX-License-Identifier: GPL-3.0-or-later

//! Counts and readers that any part of the search may use, so nothing here may call back into the
//! search.

use std::sync::atomic::Ordering;

use cadence_core::Move;

use super::{Limits, Search, Verdict};
use crate::continuation_history::ContinuationHistory;
use crate::history::History;
use crate::score::Score;

/// Only tests read these. Without the `counters` feature they compile to nothing, and no decision
/// may depend on one, or a test build would search differently from a release.
#[derive(Clone, Copy, Default)]
pub(super) struct Counter {
    #[cfg(feature = "counters")]
    n: u64,
}

impl Counter {
    #[inline(always)]
    pub(super) fn add_one(&mut self) {
        self.add(1);
    }

    #[inline(always)]
    pub(super) fn add_if(&mut self, hit: bool) {
        self.add(u64::from(hit));
    }

    #[cfg(feature = "counters")]
    #[inline(always)]
    pub(super) fn add(&mut self, by: u64) {
        self.n += by;
    }

    #[cfg(not(feature = "counters"))]
    #[inline(always)]
    #[expect(
        clippy::unused_self,
        reason = "a build without the feature keeps nothing to count"
    )]
    pub(super) fn add(&mut self, _by: u64) {}

    #[cfg(feature = "counters")]
    #[must_use]
    pub(super) fn get(self) -> u64 {
        self.n
    }
}

/// What the tests read to see which rule acted. No decision may depend on these.
#[derive(Default)]
pub(super) struct Stats {
    pub(super) corrhist_updates: Counter,
    pub(super) corrhist_applied: Counter,
    pub(super) null_attempts: Counter,
    pub(super) null_cutoffs: Counter,
    /// Counted apart, so that a test can tell the null move was refused for lack of pieces and not
    /// merely left untried.
    pub(super) null_refused_material: Counter,
    /// The same, where the table said the null move would not cut.
    pub(super) null_refused_table: Counter,
    pub(super) lmr_reductions: Counter,
    pub(super) lmr_researches: Counter,
    pub(super) lmr_pv_lessened: Counter,
    pub(super) lmr_cut_reduced_more: Counter,
    pub(super) lmr_losing_captures: Counter,
    /// Counted apart, so that a test can tell a history that only rewards from one that also marks
    /// down.
    pub(super) history_reduced_less: Counter,
    pub(super) history_reduced_more: Counter,
    pub(super) history_debits: Counter,
    /// The last counts the times there was no earlier move to look back on, so that a test can see
    /// the root and the null move are skipped.
    pub(super) continuation_credits: Counter,
    pub(super) continuation_debits: Counter,
    pub(super) continuation_absent: Counter,
    /// The last lets a test see that moves giving check are kept.
    pub(super) futility_nodes: Counter,
    pub(super) futility_skipped: Counter,
    pub(super) futility_kept_check: Counter,
    /// Only what late move pruning adds, because the futility margin is asked first.
    pub(super) lmp_nodes: Counter,
    pub(super) lmp_skipped: Counter,
    pub(super) lmp_kept_check: Counter,
    /// Only what the exchange adds, because the futility margin and late move pruning are asked
    /// first.
    pub(super) see_quiet_skipped: Counter,
    pub(super) see_quiet_kept_check: Counter,
    /// The last lets a test see that an open window refuses the rule.
    pub(super) reverse_futility_cutoffs: Counter,
    pub(super) reverse_futility_refused_window: Counter,
    pub(super) probcut_attempts: Counter,
    pub(super) probcut_searches: Counter,
    pub(super) probcut_cutoffs: Counter,
    pub(super) probcut_refused_window: Counter,
    pub(super) iir_nodes: Counter,
    pub(super) stored_first: Counter,
    pub(super) stored_first_cutoffs: Counter,
    /// `singular_nested` counts the verifications that ran inside another. `singular_nodes` counts
    /// the nodes of the outermost ones only, because those already include the nested ones' nodes.
    pub(super) singular_tests: Counter,
    pub(super) singular_nested: Counter,
    pub(super) singular_extensions: Counter,
    pub(super) singular_nodes: Counter,
    pub(super) multicut_cutoffs: Counter,
    /// The second proves nothing unless the first shows that positions in check were reached at
    /// all.
    pub(super) evasion_lists: Counter,
    pub(super) evasion_lists_reordered: Counter,
    /// One for each place that works out an exchange. With the picker's own count they must add up
    /// to every exchange worked out.
    pub(super) probcut_exchanges: Counter,
    pub(super) quiescence_exchanges: Counter,
    pub(super) evasion_exchanges: Counter,
    pub(super) see_quiet_exchanges: Counter,
    /// Counted so that the cost of an evaluation for each node can be worked out from a timing.
    pub(super) static_evals: Counter,
    pub(super) table_evals: Counter,
    pub(super) quiescence_table_cutoffs: Counter,
}

/// Makes a public reader for each count, under the name the tests use.
macro_rules! counters {
    ($($(#[$doc:meta])* $name:ident => $field:ident;)*) => {
        $(
            $(#[$doc])*
            #[cfg(feature = "counters")]
            #[must_use]
            pub fn $name(&self) -> u64 {
                self.stats.$field.get()
            }
        )*
    };
}

impl<S: crate::search::Settings> Search<'_, S> {
    #[must_use]
    pub fn nodes(&self) -> u64 {
        self.run.nodes
    }

    counters! {
        static_evals => static_evals;
        table_evals => table_evals;
        quiescence_table_cutoffs => quiescence_table_cutoffs;
        null_attempts => null_attempts;
        null_cutoffs => null_cutoffs;
        null_refused_by_material => null_refused_material;
        null_refused_by_table => null_refused_table;
        lmr_reductions => lmr_reductions;
        lmr_researches => lmr_researches;
        lmr_pv_lessened => lmr_pv_lessened;
        lmr_cut_reduced_more => lmr_cut_reduced_more;
        lmr_losing_captures => lmr_losing_captures;
        history_reduced_less => history_reduced_less;
        history_reduced_more => history_reduced_more;
        history_debits => history_debits;
        futility_nodes => futility_nodes;
        futility_skipped => futility_skipped;
        futility_kept_check => futility_kept_check;
        lmp_nodes => lmp_nodes;
        stored_first => stored_first;
        stored_first_cutoffs => stored_first_cutoffs;
        /// The first counts what the correction history learned, the second the nodes where it
        /// changed the evaluation.
        corrhist_updates => corrhist_updates;
        corrhist_applied => corrhist_applied;
        lmp_skipped => lmp_skipped;
        lmp_kept_check => lmp_kept_check;
        see_quiet_skipped => see_quiet_skipped;
        see_quiet_kept_check => see_quiet_kept_check;
        reverse_futility_cutoffs => reverse_futility_cutoffs;
        reverse_futility_refused_by_window => reverse_futility_refused_window;
        probcut_attempts => probcut_attempts;
        probcut_searches => probcut_searches;
        probcut_cutoffs => probcut_cutoffs;
        probcut_refused_by_window => probcut_refused_window;
        iir_nodes => iir_nodes;
        singular_tests => singular_tests;
        singular_nested => singular_nested;
        singular_extensions => singular_extensions;
        singular_nodes => singular_nodes;
        multicut_cutoffs => multicut_cutoffs;
        evasion_lists => evasion_lists;
        evasion_lists_reordered => evasion_lists_reordered;
        probcut_exchanges => probcut_exchanges;
        quiescence_exchanges => quiescence_exchanges;
        evasion_exchanges => evasion_exchanges;
        see_quiet_exchanges => see_quiet_exchanges;
    }

    /// Counted from when the `Search` was made, because the cache outlives each search.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn pawn_cache_probes(&self) -> u64 {
        self.pawns.probes()
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn pawn_cache_hits(&self) -> u64 {
        self.pawns.hits()
    }

    #[must_use]
    pub fn history(&self) -> &History {
        &self.heuristics.history
    }

    #[must_use]
    pub fn continuation(&self) -> &ContinuationHistory {
        &self.heuristics.conthist
    }

    counters! {
        continuation_credits => continuation_credits;
        continuation_debits => continuation_debits;
        continuation_absent => continuation_absent;
    }

    #[must_use]
    pub fn iterations_ms(&self) -> &[u64] {
        &self.run.iterations
    }

    #[must_use]
    pub fn iteration_roots(&self) -> &[(Move, Score)] {
        &self.run.roots
    }

    /// The only way for a caller to learn what the search concluded. `None` until an iteration has
    /// completed.
    #[must_use]
    pub fn verdict(&self) -> Option<Verdict> {
        self.run.roots.last().map(|&(mv, score)| Verdict {
            mv,
            score,
            depth: self.run.completed_depth,
        })
    }

    /// For tests only, so that play has to go through [`Search::verdict`].
    #[cfg(any(test, feature = "counters"))]
    #[must_use]
    pub fn completed_depth(&self) -> u32 {
        self.run.completed_depth
    }

    /// For tests only, so that play has to go through [`Search::verdict`]. It is there even when no
    /// iteration completed.
    #[cfg(any(test, feature = "counters"))]
    #[must_use]
    pub fn reported_score(&self) -> Score {
        self.run.score
    }

    #[must_use]
    pub fn pv(&self) -> &[Move] {
        &self.run.pv
    }

    #[must_use]
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn given_tunables(&self) -> &crate::tune::Tunables {
        &self.given
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn root_filter(&self) -> &[Move] {
        &self.root_filter
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn probes(&self) -> bool {
        self.probing.is_some()
    }

    #[must_use]
    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Call before the later terms change `base`: this counts the captures the rule chose, not the
    /// reduction they ended up with.
    #[inline]
    pub(super) fn count_lmr_losing_capture(&mut self, base: u32, m: Move) {
        self.stats
            .lmr_losing_captures
            .add_if(base > 0 && m.is_noisy());
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.clock.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Counts time spent pondering, so that dividing the nodes by it gives a true speed.
    pub(super) fn reported_ms(&self) -> u64 {
        u64::try_from(self.clock.reported_from.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// With several threads, the total over all of them: this thread's own count as it stands, and
    /// what the others last published.
    #[inline]
    pub(super) fn reported_nodes(&self) -> u64 {
        let Some((nodes, worker_index)) = self.shared_nodes else {
            return self.run.nodes;
        };
        nodes.iter().enumerate().fold(0, |total, (index, nodes)| {
            total.saturating_add(if index == worker_index {
                self.run.nodes
            } else {
                nodes.load(Ordering::Relaxed)
            })
        })
    }

    /// `Relaxed` is enough because only this thread writes its count. Sharing the cache lines
    /// measured under 1 percent of speed up to 18 threads and about 3 percent at 64.
    #[inline]
    pub(super) fn publish_nodes(&self) {
        if let Some((nodes, worker_index)) = self.shared_nodes {
            nodes[worker_index].store(self.run.nodes, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use crate::search::Search;
    use crate::transposition_table::Table;

    /// Checked directly, because a real search shows it only when the helper threads happen to be
    /// given time.
    #[test]
    fn reported_nodes_sums_the_group_and_reads_its_own_count_live() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let slots: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
        slots[1].store(100, Ordering::Relaxed);
        slots[2].store(20, Ordering::Relaxed);
        slots[3].store(3, Ordering::Relaxed);

        let mut search = Search::new(&stop, &tt);
        search.run.nodes = 7;
        assert_eq!(
            search.reported_nodes(),
            7,
            "a search outside a group answers for itself"
        );

        search.set_parallel(0, &slots);
        assert_eq!(
            search.reported_nodes(),
            130,
            "own count live plus every sibling's slot"
        );

        // This thread's published count lags behind until it publishes again, which is why its own
        // count is read directly.
        assert_eq!(slots[0].load(Ordering::Relaxed), 0);
        search.publish_nodes();
        assert_eq!(slots[0].load(Ordering::Relaxed), 7);
        assert_eq!(search.reported_nodes(), 130, "publishing changes no total");
    }
}
