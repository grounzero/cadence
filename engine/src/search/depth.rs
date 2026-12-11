// SPDX-License-Identifier: GPL-3.0-or-later

//! A re-search can undo every move's reduction here; the rules that cannot be undone are in
//! `pruning`, and [`iir_reduction`], which shortens the node itself, is the one exception.

use cadence_core::Move;

use crate::history;
use crate::score::Score;
use crate::tune::{MILLI, Tunable, Tunables};

/// The cap bounds the pathological line, not the ordinary tree: at bench depths an extended line
/// ends on depth, not ply.
const EXTEND_WITHIN: usize = 2;

/// `check` is the child's `in_check`, read after the move is made.
#[must_use]
pub fn extension(check: bool, ply: usize, root_depth: u32) -> u32 {
    u32::from(check && ply < EXTEND_WITHIN * root_depth as usize)
}

/// What every search shortens a node without its table's move by, unless a gate sets it otherwise.
pub(crate) const IIR_REDUCTION: u32 = 2;

/// `plies` where the node qualifies; a PV node and a node in check keep their depth. The node
/// stores its result at the shortened depth, so no re-search of its own undoes the reduction.
#[must_use]
pub fn iir_reduction(
    tunables: &Tunables,
    depth: u32,
    pv: bool,
    in_check: bool,
    has_tt_move: bool,
    plies: u32,
) -> u32 {
    if pv || in_check || has_tt_move || depth < tunables.unsigned(Tunable::IirDepth) {
        return 0;
    }
    // A shortened node keeps a ply wherever a tune puts the depth.
    plies.min(depth.saturating_sub(1))
}

/// The reduced search runs at `depth - 1 - null_reduction(depth)`, floored at zero, where the
/// quiescence search takes over.
#[must_use]
pub fn null_reduction(tunables: &Tunables, depth: u32) -> u32 {
    let milli = u64::from(tunables.unsigned(Tunable::NullBase))
        + u64::from(depth) * u64::from(tunables.unsigned(Tunable::NullDepthFactor));
    u32::try_from(milli / u64::from(MILLI.unsigned_abs())).unwrap_or(u32::MAX)
}

/// The evaluation's lead over beta that takes one more ply off the null move's search.
pub const NULL_SURPLUS: Score = 200;

/// The most plies the lead takes off, so a large lead cannot hide a short threat.
pub const NULL_SURPLUS_PLIES: u32 = 3;

/// Added to [`null_reduction`]: a ply for each [`NULL_SURPLUS`] the evaluation stands above beta,
/// up to [`NULL_SURPLUS_PLIES`].
#[must_use]
pub fn null_surplus(eval: Score, beta: Score) -> u32 {
    let plies = eval.saturating_sub(beta) / NULL_SURPLUS;
    u32::try_from(plies).unwrap_or(0).min(NULL_SURPLUS_PLIES)
}

/// Also the floor for giving a move up: the rule that cannot re-search claims no more than the one
/// that can.
pub const REDUCTION_INDEX: usize = 3;

/// The caller holds the exemptions.
#[must_use]
pub fn lmr_reduction(tunables: &Tunables, depth: u32, index: usize) -> u32 {
    if depth < 3 || index < REDUCTION_INDEX {
        return 0;
    }
    let logs = u64::from(depth.ilog2()) * u64::from(index.ilog2());
    let milli = u64::from(tunables.unsigned(Tunable::LmrBase))
        + logs * u64::from(tunables.unsigned(Tunable::LmrFactor));
    u32::try_from(milli / u64::from(MILLI.unsigned_abs())).unwrap_or(u32::MAX)
}

/// `losing` is [`losing_capture`]'s answer, read before the move was made.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "each exemption is its own argument so a gate can name it, and the set is the eighth"
)]
pub fn reduction(
    tunables: &Tunables,
    in_check: bool,
    gives_check: bool,
    m: Move,
    losing: bool,
    killers: [Move; 2],
    depth: u32,
    index: usize,
) -> u32 {
    if in_check || gives_check || m == killers[0] || m == killers[1] {
        return 0;
    }
    if m.is_noisy() {
        // One ply where a quiet move here would be reduced at all, and only for a losing capture.
        return u32::from(losing).min(lmr_reduction(tunables, depth, index));
    }
    lmr_reduction(tunables, depth, index)
}

/// A capture whose exchange the picker read as losing, at an index the reduction reaches. The
/// verdict is the picker's, so no exchange is read again here.
#[must_use]
pub fn losing_capture(m: Move, index: usize, lost: bool) -> bool {
    index >= REDUCTION_INDEX && m.is_capture() && lost
}

/// None for a capture, which the quiet history does not score.
#[must_use]
pub fn move_history(m: Move, history: i32) -> i32 {
    if m.is_noisy() { 0 } else { history }
}

/// Adjusts a reduction and never creates one, so every exemption in [`reduction`] holds.
#[must_use]
pub fn history_reduction(tunables: &Tunables, base: u32, history: i32) -> u32 {
    if base == 0 {
        return 0;
    }
    base.saturating_add_signed(-history::shift(tunables, history))
}

/// The final reduction at a PV node, taken after the history term. It never creates a reduction,
/// so every exemption in [`reduction`] holds.
#[must_use]
pub fn pv_reduction(r: u32, pv: bool) -> u32 {
    r.saturating_sub(u32::from(pv))
}

/// One ply more at an expected cut node, after every other term. It never creates a reduction, so
/// every exemption in [`reduction`] holds.
#[must_use]
pub fn cut_node_reduction(r: u32, cut: bool) -> u32 {
    r + u32::from(cut && r > 0)
}

/// At least one ply. A reduction is made only from depth 3, where the child has two, so the floor
/// never lifts a reduced search above the move's unreduced depth.
#[must_use]
pub fn reduced_depth(child: u32, r: u32) -> u32 {
    child.saturating_sub(r).max(1)
}

#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::tune::PARAMS;

    fn tunables() -> Tunables {
        let mut tunables = Tunables::DEFAULT;
        for param in PARAMS {
            param.set(&mut tunables, kani::any());
        }
        tunables
    }

    /// No exempt move is reduced, a noisy one by at most a ply, and no later term creates one.
    #[kani::proof]
    #[kani::unwind(22)]
    fn the_exemptions_hold_through_every_term() {
        let tunables = tunables();
        let (in_check, gives_check, losing) = (kani::any(), kani::any(), kani::any());
        let m = Move::from_bits(kani::any());
        let killers = [Move::from_bits(kani::any()), Move::from_bits(kani::any())];
        let (depth, index): (u32, usize) = (kani::any(), kani::any());
        let base = reduction(
            &tunables,
            in_check,
            gives_check,
            m,
            losing,
            killers,
            depth,
            index,
        );
        if in_check || gives_check || m == killers[0] || m == killers[1] {
            assert!(base == 0);
        }
        if m.is_noisy() {
            assert!(base <= u32::from(losing));
        }
        let (history, pv, cut): (i32, bool, bool) = (kani::any(), kani::any(), kani::any());
        let shifted = history_reduction(&tunables, base, history);
        let r = cut_node_reduction(pv_reduction(shifted, pv), cut);
        assert!(base > 0 || r == 0);
    }

    /// The chain never overflows, and a reduced search keeps between one ply and the move's depth.
    #[kani::proof]
    #[kani::unwind(22)]
    fn a_reduced_depth_stays_between_one_ply_and_the_moves() {
        let tunables = tunables();
        let (depth, index): (u32, usize) = (kani::any(), kani::any());
        let (history, pv, cut): (i32, bool, bool) = (kani::any(), kani::any(), kani::any());
        let base = lmr_reduction(&tunables, depth, index);
        let shifted = history_reduction(&tunables, base, history);
        let r = cut_node_reduction(pv_reduction(shifted, pv), cut);
        let child: u32 = kani::any();
        kani::assume(child >= 1);
        let reduced = reduced_depth(child, r);
        assert!(reduced >= 1 && reduced <= child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No ply below a full lead, one for each lead after it, and never more than the cap.
    #[test]
    fn the_surplus_takes_a_ply_for_each_lead_up_to_the_cap() {
        let beta = 50;
        assert_eq!(null_surplus(beta, beta), 0);
        assert_eq!(null_surplus(beta + NULL_SURPLUS - 1, beta), 0);
        assert_eq!(null_surplus(beta + NULL_SURPLUS, beta), 1);
        assert_eq!(null_surplus(beta + 2 * NULL_SURPLUS, beta), 2);
        let far = beta + 10 * NULL_SURPLUS;
        assert_eq!(null_surplus(far, beta), NULL_SURPLUS_PLIES);
        assert_eq!(null_surplus(Score::MAX, -Score::MAX), NULL_SURPLUS_PLIES);
        assert_eq!(null_surplus(beta - 1, beta), 0);
    }
}
