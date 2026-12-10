// SPDX-License-Identifier: GPL-3.0-or-later

//! Nothing here calls into another part of the search, which is what lets every other part call it.

use std::sync::atomic::Ordering;

use cadence_core::Move;

use super::{Limits, Search};
use crate::conthist::ContinuationHistory;
use crate::history::History;
use crate::score::Score;

/// A count only tests read, kept by the `counters` feature and compiled to nothing without it.
/// Nothing on a decision path reads one, so a search is the same with the feature as without.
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

/// Every count the search keeps for its gates, each read on no decision path, so a
/// depth-limited search stays a function of the code.
#[derive(Default)]
pub(super) struct Stats {
    pub(super) corrhist_updates: Counter,
    pub(super) corrhist_applied: Counter,
    pub(super) null_attempts: Counter,
    pub(super) null_cutoffs: Counter,
    /// Lets the zugzwang gate see the refusal decide, not merely no null move.
    pub(super) null_refused_material: Counter,
    /// The same for an entry's bound below beta.
    pub(super) null_refused_table: Counter,
    pub(super) lmr_reductions: Counter,
    pub(super) lmr_researches: Counter,
    pub(super) lmr_pv_lessened: Counter,
    pub(super) lmr_cut_reduced_more: Counter,
    pub(super) lmr_losing_captures: Counter,
    /// Two, so a gate can tell a table that only credits from one that also debits.
    pub(super) history_reduced_less: Counter,
    pub(super) history_reduced_more: Counter,
    pub(super) history_debits: Counter,
    /// As the butterfly's, and the reads that found no frame, so a gate sees the root and the null
    /// move skipped.
    pub(super) continuation_credits: Counter,
    pub(super) continuation_debits: Counter,
    pub(super) continuation_absent: Counter,
    /// The check-exemption count lets a gate see the exemption decide.
    pub(super) futility_nodes: Counter,
    pub(super) futility_skipped: Counter,
    pub(super) futility_kept_check: Counter,
    /// What this rule adds over the margin, which is asked first.
    pub(super) lmp_nodes: Counter,
    pub(super) lmp_skipped: Counter,
    pub(super) lmp_kept_check: Counter,
    /// The refusal count lets a gate see the full-window refusal decide.
    pub(super) reverse_futility_cutoffs: Counter,
    pub(super) reverse_futility_refused_window: Counter,
    pub(super) probcut_attempts: Counter,
    pub(super) probcut_searches: Counter,
    pub(super) probcut_cutoffs: Counter,
    pub(super) probcut_refused_window: Counter,
    pub(super) iir_nodes: Counter,
    /// Nodes that searched a legal stored move before generating, and those it cut.
    pub(super) stored_first: Counter,
    pub(super) stored_first_cutoffs: Counter,
    /// The first shows the in-check horizon is reached, without which the second proves nothing.
    pub(super) evasion_lists: Counter,
    pub(super) evasion_lists_reordered: Counter,
    /// With the picker's own count, one for each place an exchange is read, so a gate can account
    /// for every read.
    pub(super) probcut_exchanges: Counter,
    pub(super) quiescence_exchanges: Counter,
    pub(super) evasion_exchanges: Counter,
    /// Every static reading, the net's or the handcrafted one's, so a timing can price it per node.
    pub(super) static_evals: Counter,
    /// Static evaluations taken from the table in place of a reading.
    pub(super) table_evals: Counter,
    /// Quiescence nodes the table answered before their stand pat.
    pub(super) quiescence_table_cutoffs: Counter,
    pub(super) d531_store_tabled: Counter,
    pub(super) d531_store_line: Counter,
    pub(super) d531_table_cut_store: Counter,
    pub(super) d531_probe_discarded: std::sync::atomic::AtomicU64,
    pub(super) d531_probe_discarded_cut: std::sync::atomic::AtomicU64,
    pub(super) d531_rfp_refused: Counter,
    pub(super) d531_clock99_futility: Counter,
    pub(super) d531_clock99_lmp: Counter,
    pub(super) d531_stand_pat: Counter,
}

/// Each a reading of one count, compiled only with the `counters` feature and named as the
/// tests read it.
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
        /// Late moves first searched at reduced depth.
        lmr_reductions => lmr_reductions;
        /// Reduced searches that beat alpha and were re-run at full depth.
        lmr_researches => lmr_researches;
        /// Late moves at PV nodes whose reduction the PV term lowered.
        lmr_pv_lessened => lmr_pv_lessened;
        /// Late moves at expected cut nodes whose reduction the cut-node term raised.
        lmr_cut_reduced_more => lmr_cut_reduced_more;
        /// Losing captures given a reduction before the PV term.
        lmr_losing_captures => lmr_losing_captures;
        history_reduced_less => history_reduced_less;
        history_reduced_more => history_reduced_more;
        /// Quiet moves the cutoffs debited.
        history_debits => history_debits;
        /// Nodes the margin admitted; its siblings count the quiet moves skipped there and the skips
        /// refused for giving check.
        futility_nodes => futility_nodes;
        futility_skipped => futility_skipped;
        futility_kept_check => futility_kept_check;
        lmp_nodes => lmp_nodes;
        stored_first => stored_first;
        stored_first_cutoffs => stored_first_cutoffs;
        /// Observations folded into the correction table, and nodes that read a non-zero correction
        /// back.
        corrhist_updates => corrhist_updates;
        corrhist_applied => corrhist_applied;
        lmp_skipped => lmp_skipped;
        lmp_kept_check => lmp_kept_check;
        reverse_futility_cutoffs => reverse_futility_cutoffs;
        /// Nodes the margin would have returned but for the full window.
        reverse_futility_refused_by_window => reverse_futility_refused_window;
        /// Nodes that ran the capture probe, captures it searched at reduced depth, and those that cut
        /// the node.
        probcut_attempts => probcut_attempts;
        probcut_searches => probcut_searches;
        probcut_cutoffs => probcut_cutoffs;
        /// Probes refused for the full window.
        probcut_refused_by_window => probcut_refused_window;
        /// Nodes searched shallower because their table probe named no move.
        iir_nodes => iir_nodes;
        /// Evasion lists the quiescence search prepared, and those whose head the sort changed.
        evasion_lists => evasion_lists;
        evasion_lists_reordered => evasion_lists_reordered;
        probcut_exchanges => probcut_exchanges;
        quiescence_exchanges => quiescence_exchanges;
        evasion_exchanges => evasion_exchanges;
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn diag_counts(&self) -> Vec<(&'static str, u64)> {
        let s = &self.stats;
        vec![
            ("table floor or ceiling result stored at 49", s.d531_store_tabled.get()),
            ("searched result stored at depth 0 by the line guard", s.d531_store_line.get()),
            ("table cut stored at 49", s.d531_table_cut_store.get()),
            ("stored score refused by the line guard", s.d531_probe_discarded.load(Ordering::Relaxed)),
            ("  of which 0.7.1+8 would cut on it", s.d531_probe_discarded_cut.load(Ordering::Relaxed)),
            ("reverse futility refused by the line guard", s.d531_rfp_refused.get()),
            ("futility refused at clock 99 (nodes)", s.d531_clock99_futility.get()),
            ("move-count pruning refused at clock 99 (nodes)", s.d531_clock99_lmp.get()),
            ("quiescence stand pat changed at clock 99", s.d531_stand_pat.get()),
        ]
    }

    /// Since the `Search` was built, not since the run: the cache is kept across runs.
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
        /// Continuation entries the cutoffs credited.
        continuation_credits => continuation_credits;
        /// Continuation entries the cutoffs debited.
        continuation_debits => continuation_debits;
        /// Offsets a node found no frame for, above the root or below a null move.
        continuation_absent => continuation_absent;
    }

    /// Elapsed milliseconds at the end of each completed iteration.
    #[must_use]
    pub fn iterations_ms(&self) -> &[u64] {
        &self.run.iterations
    }

    #[must_use]
    pub fn iteration_roots(&self) -> &[(Move, Score)] {
        &self.run.roots
    }

    /// Completed iterations in a row ending on the last one's move, counting it. Derived from
    /// [`Search::iteration_roots`], so the two cannot disagree.
    #[must_use]
    pub fn stable_iterations(&self) -> usize {
        run_of(&self.run.roots)
    }

    /// Thousandths of the soft budget the iteration scores earn, read in place from the tail of
    /// [`Search::iteration_roots`] the rule compares. A root with one move to search has no other
    /// move to find, so it is not stretched.
    #[must_use]
    pub fn drop_scale(&self) -> u64 {
        self.drop_scale_of(&self.run.roots)
    }

    /// Zero before any iteration completes.
    #[must_use]
    pub fn completed_depth(&self) -> u32 {
        self.run.completed_depth
    }

    /// From the side to move's point of view.
    #[must_use]
    pub fn score(&self) -> Score {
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

    /// Whether a node below the root probes the tables.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn probes(&self) -> bool {
        self.probing.is_some()
    }

    #[must_use]
    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Before the PV term changes `base`, so it counts the term deciding and not the ply delivered.
    #[inline]
    pub(super) fn count_lmr_losing_capture(&mut self, base: u32, m: Move) {
        self.stats
            .lmr_losing_captures
            .add_if(base > 0 && m.is_noisy());
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.clock.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// From the run's start, where a `ponderhit` moves only the budget's origin, so a rate over it
    /// divides the nodes by the time they took.
    pub(super) fn reported_ms(&self) -> u64 {
        u64::try_from(self.clock.reported_from.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The group's where one is watching: the siblings' counts from their slots, this worker's
    /// live.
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

    /// Only the owner writes the slot, so `Relaxed` suffices. Shared cache lines measured under 1
    /// percent of throughput up to 18 threads, about 3 percent at 64.
    #[inline]
    pub(super) fn publish_nodes(&self) {
        if let Some((nodes, worker_index)) = self.shared_nodes {
            nodes[worker_index].store(self.run.nodes, Ordering::Relaxed);
        }
    }
}

/// Completed iterations in a row ending on the last one's move, counting it.
pub(super) fn run_of(roots: &[(Move, Score)]) -> usize {
    let Some(&(last, _)) = roots.last() else {
        return 0;
    };
    roots.iter().rev().take_while(|&&(m, _)| m == last).count()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use crate::search::Search;
    use crate::tt::Table;

    /// The one externally visible thing `Threads` above one changes; asserted directly because a
    /// search shows it only when helpers get scheduled.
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

        // Stale until it publishes, which is why the live count comes from the field.
        assert_eq!(slots[0].load(Ordering::Relaxed), 0);
        search.publish_nodes();
        assert_eq!(slots[0].load(Ordering::Relaxed), 7);
        assert_eq!(search.reported_nodes(), 130, "publishing changes no total");
    }
}
