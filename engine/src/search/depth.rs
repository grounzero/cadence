// SPDX-License-Identifier: GPL-3.0-or-later

//! How much deeper or shallower a move is searched, and when to ask if the table's move is
//! singular. A second search can undo each late move's reduction, but not [`iir_reduction`], the
//! null move's, a verification's or the ply that the table's move loses when another move comes
//! close to it; rules that skip without any search are in `pruning`.

use cadence_core::position::Board;
use cadence_core::{Colour, Move, PieceType};

use crate::history;
use crate::score::{self, Score};
use crate::transposition_table::{Bound, Hit};
use crate::tune::{MILLI, Tunable, Tunables};

/// Without a limit, a long run of checks could extend a line all the way to `MAX_PLY`. When the
/// singular question is on, the limit in [`headroom`] stops a line before this one does.
const EXTEND_WITHIN: usize = 2;

/// How far ahead a side must be, in pawns (pieces count 3, 3, 5 and 9), before its checks stop
/// being extended. A queen against a lone king nearly always has another check to give, and
/// extending them all makes the search explode.
pub const EXTEND_LEAD: u32 = 5;

/// Checks stop being extended only against a side with at most this much in pieces, which is one
/// knight or bishop.
pub const EXTEND_FEW: u32 = 3;

/// `board` and `check` are the position after the move. The material is counted last, because few
/// moves give check.
#[must_use]
pub fn extension(board: &Board, check: bool, ply: usize, root_depth: u32) -> u32 {
    u32::from(check && within_reach(ply, root_depth) && !checks_from_ahead(board))
}

/// One limit for every kind of extension, which always applies. It has nothing to do with the
/// search's `reach`, and a line inside it may still be refused by [`headroom`].
#[must_use]
pub(super) fn within_reach(ply: usize, root_depth: u32) -> bool {
    ply < EXTEND_WITHIN * root_depth as usize
}

/// Asked after the move is made, so the side in check is the side to move.
#[must_use]
pub fn checks_from_ahead(board: &Board) -> bool {
    let checked = board.side_to_move();
    pieces(board, checked) <= EXTEND_FEW
        && material(board, checked.flip()) >= material(board, checked) + EXTEND_LEAD
}

fn material(board: &Board, c: Colour) -> u32 {
    board.pieces(c, PieceType::Pawn).count() + pieces(board, c)
}

fn pieces(board: &Board, c: Colour) -> u32 {
    [
        (PieceType::Knight, 3),
        (PieceType::Bishop, 3),
        (PieceType::Rook, 5),
        (PieceType::Queen, 9),
    ]
    .iter()
    .map(|&(pt, value)| value * board.pieces(c, pt).count())
    .sum()
}

/// How much a line from here can add to the fifty-move count: its extensions at most double its
/// length, and a quiet reply to check in the quiescence search adds one more. If both sides keep
/// giving check it can add more, in the quiescence search or, with the singular question off,
/// before it.
#[must_use]
pub const fn line_plies(depth: u32) -> u32 {
    depth.saturating_mul(2).saturating_add(1)
}

/// A line may take no more plies of extension in all than the root depth, so no node of the main
/// search lies deeper than twice the root depth.
#[must_use]
pub fn headroom(taken: u32, root_depth: u32) -> u32 {
    root_depth.saturating_sub(taken)
}

/// A negative extension only shortens one move, so no limit applies to it.
#[must_use]
pub fn granted(ext: i32, taken: u32, root_depth: u32) -> i32 {
    ext.min(i32::try_from(headroom(taken, root_depth)).unwrap_or(i32::MAX))
}

/// A negative extension does not give a later one more room.
#[must_use]
pub fn counted(taken: u32, ext: i32) -> u32 {
    taken.saturating_add(ext.max(0).unsigned_abs())
}

/// Never below 0, which is the quiescence search.
#[must_use]
pub fn child_depth(depth: u32, ext: i32) -> u32 {
    depth.saturating_add_signed(ext).saturating_sub(1)
}

/// The value of `SingularDepth` that turns the singular question off. The handcrafted evaluation's
/// search uses it.
pub const SINGULAR_OFF: i32 = 0;

/// The limits on how many plies of extension a line takes, in [`headroom`] and in the search's
/// `reach`, also apply only when this is true. The limit on the ply, `EXTEND_WITHIN`, always does.
#[must_use]
pub fn asks_singular(tunables: &Tunables) -> bool {
    tunables.get(Tunable::SingularDepth) != SINGULAR_OFF
}

/// A stored score searched more than this many plies less deeply than the node is too weak to judge
/// its move by.
const SINGULAR_WITHIN: u32 = 3;

/// The score another move must reach to show that the table's move is not singular. Cannot
/// overflow, whatever the depth and margin.
#[must_use]
pub fn singular_beta(tt_score: Score, depth: u32, margin: i32) -> Score {
    score::lowered_by(
        tt_score,
        margin.saturating_mul(i32::try_from(depth).unwrap_or(i32::MAX)),
    )
}

/// Never less than one ply, because the quiescence search does not know that a move is left out and
/// could answer from the table entry that raised the question.
#[must_use]
pub fn verification_depth(depth: u32) -> u32 {
    (depth.saturating_sub(1) / 2).max(1)
}

/// Returns the singular beta if the node should ask whether its table's move is singular. The
/// caller must make sure that the entry's move is legal here.
#[must_use]
pub fn singular_admission(
    hit: Option<Hit>,
    depth: u32,
    ply: usize,
    tunables: &Tunables,
) -> Option<Score> {
    let hit = hit.filter(|_| asks_singular(tunables))?;
    let shallowest = tunables.get(Tunable::SingularDepth).unsigned_abs();
    if ply == 0
        || depth < shallowest
        || hit.mv.is_null()
        || hit.bound == Bound::Upper
        || u32::from(hit.depth) + SINGULAR_WITHIN < depth
    {
        return None;
    }
    let tt_score = score::from_tt(hit.score, ply);
    let s_beta = singular_beta(tt_score, depth, tunables.get(Tunable::SingularMargin));
    // Checked as it was written too, because adjusting a mate or tablebase score for a deep ply can
    // make it look like an ordinary one.
    let written = score::from_tt(hit.score, 0);
    if score::is_decisive(written) || score::is_decisive(tt_score) || score::is_decisive(s_beta) {
        return None;
    }
    Some(s_beta)
}

/// How many plies a node without a table move is shortened by. Each search keeps its own copy,
/// which a test can change.
pub(crate) const IIR_REDUCTION: u32 = 2;

/// A PV node and a node in check keep their depth. The result is stored at the shortened depth, and
/// no second search puts the lost depth back.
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
    // Always leave one ply, whatever depth a tune picks for the rule.
    plies.min(depth.saturating_sub(1))
}

/// The null move is searched at `depth - 1 - null_reduction(depth)`. If that is below zero the
/// quiescence search takes over.
#[must_use]
pub fn null_reduction(tunables: &Tunables, depth: u32) -> u32 {
    let milli = u64::from(tunables.unsigned(Tunable::NullBase))
        + u64::from(depth) * u64::from(tunables.unsigned(Tunable::NullDepthFactor));
    u32::try_from(milli / u64::from(MILLI.unsigned_abs())).unwrap_or(u32::MAX)
}

pub const NULL_SURPLUS: i32 = 200;

/// Without a limit, a very large lead would leave no search at all, and a short threat would be
/// missed.
pub const NULL_SURPLUS_PLIES: u32 = 3;

/// The further ahead a side is, the less a pass is likely to cost it, so a shallower search is
/// enough to show that.
#[must_use]
pub fn null_surplus(eval: Score, beta: Score) -> u32 {
    let plies = score::gap(eval, beta) / NULL_SURPLUS;
    u32::try_from(plies).unwrap_or(0).min(NULL_SURPLUS_PLIES)
}

/// Late move pruning also starts no earlier than this: it cannot be undone, so it must not reach
/// further than the reduction, which can.
pub const REDUCTION_INDEX: usize = 3;

/// Which moves are exempt is decided in [`reduction`].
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

/// `losing` must be worked out before the move is made.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "each exemption is an argument of its own, so that a test can name it"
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
        // This reduces a losing capture by one ply at most, and only where a quiet move would be
        // reduced too. `cut_node_reduction` can add to it.
        return u32::from(losing).min(lmr_reduction(tunables, depth, index));
    }
    lmr_reduction(tunables, depth, index)
}

/// The picker has already worked out how the exchange ends, so it is not worked out again here.
#[must_use]
pub fn losing_capture(m: Move, index: usize, lost: bool) -> bool {
    index >= REDUCTION_INDEX && m.is_capture() && lost
}

/// The quiet history says nothing about captures.
#[must_use]
pub fn move_history(m: Move, history: i32) -> i32 {
    if m.is_noisy() { 0 } else { history }
}

/// Must never turn no reduction into one, or a move that [`reduction`] exempts could be reduced
/// after all.
#[must_use]
pub fn history_reduction(tunables: &Tunables, base: u32, history: i32) -> u32 {
    if base == 0 {
        return 0;
    }
    base.saturating_add_signed(-history::shift(tunables, history))
}

/// Must never turn no reduction into one, or a move that [`reduction`] exempts could be reduced
/// after all.
#[must_use]
pub fn pv_reduction(r: u32, pv: bool) -> u32 {
    r.saturating_sub(u32::from(pv))
}

/// One ply more at a node that is expected to be cut, where a late move matters even less. Like the
/// others, it must never create a reduction.
#[must_use]
pub fn cut_node_reduction(r: u32, cut: bool) -> u32 {
    r + u32::from(cut && r > 0)
}

/// At least one ply is left. Reductions start at depth 3, where the child has two, so this never
/// searches a move deeper than it would have been unreduced.
#[must_use]
pub fn reduced_depth(child: u32, r: u32) -> u32 {
    child.saturating_sub(r).max(1)
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(24)]
    fn the_exemptions_hold_through_every_term() {
        let tunables = Tunables::any();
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

    #[kani::proof]
    #[kani::unwind(24)]
    fn a_reduced_depth_stays_between_one_ply_and_the_moves() {
        let tunables = Tunables::any();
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
