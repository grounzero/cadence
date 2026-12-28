// SPDX-License-Identifier: GPL-3.0-or-later

//! The order moves are tried in. Captures of the most valuable piece rank first and, among those of
//! equal value, captures by the least valuable piece; a queen promotion ranks above every capture
//! and any other promotion below them, and a move that loses material may be put back further.

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{MAX_MOVES, Move, MoveList, Piece, PieceType, Square};

use crate::continuation_history::{self, OFFSETS};
use crate::static_exchange;

const fn rank(pt: PieceType) -> i32 {
    match pt {
        PieceType::Pawn => 0,
        PieceType::Knight => 1,
        PieceType::Bishop => 2,
        PieceType::Rook => 3,
        PieceType::Queen => 4,
        PieceType::King => 5,
    }
}

/// Capture keys are 0 to 37, so these two keep every queen promotion above all captures and every
/// other promotion below them, even when the promotion also captures.
const QUEEN_PROMOTION: i32 = 64;
const UNDERPROMOTION: i32 = -64;

/// A higher key is tried first.
#[must_use]
pub const fn capture_key(attacker: PieceType, victim: PieceType) -> i32 {
    rank(victim) * 8 + (5 - rank(attacker))
}

/// A quiet move, one that is neither a capture nor a promotion, gets zero. That is above an
/// underpromotion's key, so this alone cannot order a list that holds quiet moves.
///
/// # Panics
///
/// If a capture's two squares do not both hold a piece.
#[must_use]
pub fn noisy_key(board: &Board, m: Move) -> i32 {
    let capture = if m.is_en_passant() {
        capture_key(PieceType::Pawn, PieceType::Pawn)
    } else if m.is_capture() {
        capture_key(
            piece_type_at(board, m.from_sq()),
            piece_type_at(board, m.to_sq()),
        )
    } else {
        0
    };
    match m.promotion_piece() {
        Some(PromoPiece::Queen) => QUEEN_PROMOTION + capture,
        Some(_) => UNDERPROMOTION + capture,
        None => capture,
    }
}

fn piece_type_at(board: &Board, sq: Square) -> PieceType {
    board
        .piece_at(sq)
        .map_or_else(|| panic!("no piece on {sq}"), Piece::piece_type)
}

/// The highest and lowest keys a noisy move can have. The assertions below hold `LOSING` and
/// `QUIET` to them, so that a change to a capture key cannot upset the order unnoticed.
const NOISY_MAX: i32 = QUEEN_PROMOTION + capture_key(PieceType::Pawn, PieceType::Queen);
const NOISY_MIN: i32 = UNDERPROMOTION;

/// Below the key of every noisy move, even one that loses material.
const QUIET: i32 = -512;

/// Taken off the key of a noisy move that loses material. It puts all of those after the rest and
/// leaves their order among themselves as it was.
const LOSING: i32 = 256;

const _: () = assert!(NOISY_MAX - LOSING < NOISY_MIN);
const _: () = assert!(NOISY_MIN - LOSING > QUIET);

/// What to do with a noisy move that loses material.
#[derive(Clone, Copy)]
enum Losing {
    /// It keeps its place, so no exchange has to be worked out.
    Kept,
    BehindKeeping,
}

/// Every quiet move gets the same key, so the quiet moves keep the order they were generated in.
fn move_key(board: &Board, m: Move, losing: Losing) -> i32 {
    if !m.is_noisy() {
        return QUIET;
    }
    let key = noisy_key(board, m);
    if matches!(losing, Losing::Kept) || static_exchange::see_ge(board, m, 0) {
        key
    } else {
        key - LOSING
    }
}

/// The callers skip a move that loses too much, so it would be wasted work to find out which moves
/// lose material only to put them last.
pub fn sort_noisy(board: &Board, list: &mut MoveList) {
    sort_impl(board, list, Losing::Kept);
}

/// A noisy move that loses material still comes before the quiet replies to a check, because no
/// history ranks the quiet ones here.
pub fn sort_evasions(board: &Board, list: &mut MoveList) {
    sort_impl(board, list, Losing::BehindKeeping);
}

/// Puts a whole list in the order a [`Picker`] hands it out, for tests: the search uses the picker
/// itself. A `start` at or past the end leaves the list as it was.
pub fn sort_from(
    board: &Board,
    list: &mut MoveList,
    start: usize,
    killers: [Move; 2],
    tables: &Tables<'_>,
) {
    if start >= list.len() {
        return;
    }
    let mut slots = [Slot::default(); MAX_MOVES];
    let mut picker = Picker::new(board, list, start, killers, &mut slots);
    while picker.next(board, list, &mut slots, || *tables).is_some() {}
}

/// The history scores that rank the quiet moves of one node. An empty `butterfly` scores every move
/// zero, and a `continuation` row is `None` where there is no earlier move to look up.
#[derive(Clone, Copy)]
pub struct Tables<'a> {
    pub butterfly: &'a [i16],
    pub continuation: [Option<&'a [i16]>; OFFSETS.len()],
}

impl<'a> Tables<'a> {
    /// Scores every move zero.
    #[must_use]
    pub const fn none() -> Tables<'static> {
        Tables {
            butterfly: &[],
            continuation: [None; OFFSETS.len()],
        }
    }

    #[must_use]
    pub const fn butterfly(row: &'a [i16]) -> Tables<'a> {
        Tables {
            butterfly: row,
            continuation: [None; OFFSETS.len()],
        }
    }

    /// The scores are added as they are, because every history uses the same range.
    fn quiet_key(&self, board: &Board, m: Move) -> i32 {
        let butterfly = self.butterfly.get(m.from_to()).map_or(0, |&v| i32::from(v));
        if self.continuation.iter().all(Option::is_none) {
            return butterfly;
        }
        let column = continuation_history::piece_to(board, m);
        let rows = self.continuation.iter().flatten();
        butterfly + rows.map(|row| i32::from(row[column])).sum::<i32>()
    }
}

/// Highest key first. Moves with equal keys keep the order they were generated in.
fn sort_impl(board: &Board, list: &mut MoveList, losing: Losing) {
    let moves = list.as_mut_slice();
    let mut keys = [0i32; MAX_MOVES];
    for (key, &m) in keys.iter_mut().zip(moves.iter()) {
        *key = move_key(board, m, losing);
    }
    for i in 1..moves.len() {
        let (m, k) = (moves[i], keys[i]);
        let mut j = i;
        while j > 0 && keys[j - 1] < k {
            moves[j] = moves[j - 1];
            keys[j] = keys[j - 1];
            j -= 1;
        }
        moves[j] = m;
        keys[j] = k;
    }
}

/// What the picker knows about a move: its key, its place in the generated list and its band. All
/// three are packed into one word, so that one comparison orders two moves by key and then by
/// place: the key is on top, the place is stored inverted below it, and the band is in the lowest
/// byte.
#[derive(Clone, Copy, Default)]
pub struct Slot(u64);

impl Slot {
    fn new(key: i32, generated: u8, band: Band) -> Slot {
        Slot((biased(key) << 16) | (u64::from(u8::MAX - generated) << 8) | band as u64)
    }

    fn rekeyed(self, key: i32) -> Slot {
        Slot((biased(key) << 16) | (self.0 & 0xffff))
    }

    fn band(self) -> Band {
        match self.0 as u8 {
            0 => Band::Untested,
            1 => Band::LosingPromotion,
            2 => Band::Quiet,
            _ => Band::LosingCapture,
        }
    }

    fn set_band(&mut self, band: Band) {
        self.0 = (self.0 & !0xff) | band as u64;
    }

    /// The higher rank is tried first: the greater key or, between equal keys, the move generated
    /// earlier.
    fn rank(self) -> u64 {
        self.0 >> 8
    }
}

/// Flips the sign bit, so that keys still compare in the right order once they are unsigned.
fn biased(key: i32) -> u64 {
    u64::from(key.cast_unsigned() ^ 0x8000_0000)
}

// Every ply keeps `MAX_MOVES` slots, which is two kilobytes at this size.
const _: () = assert!(std::mem::size_of::<Slot>() == 8);
// A slot keeps a move's place in one byte, so no list may hold more moves than a byte can count.
const _: () = assert!(MAX_MOVES <= u8::MAX as usize + 1);

/// The group a move belongs to, kept in the lowest byte of its slot. The killers have none, because
/// they are found among the quiet moves by comparing moves.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
enum Band {
    /// A noisy move whose exchange has not been worked out yet.
    #[default]
    Untested,
    LosingPromotion,
    Quiet,
    LosingCapture,
}

/// The main search tries its groups of moves in this order. `LOSING` and `QUIET` play no part in
/// it, because only `move_key` uses them.
#[derive(Clone, Copy)]
enum Stage {
    Head,
    Noisy,
    Killer(usize),
    LosingPromotions,
    Quiets,
    LosingCaptures,
}

/// Hands the main search its moves one at a time: the table's move, the noisy moves that lose no
/// material, the two killers (quiet moves that caused a cutoff elsewhere at this ply), the losing
/// promotions, the other quiet moves and last the losing captures. The moves handed out so far
/// always fill the front of the list, because the history update reads them from there.
pub struct Picker {
    next: usize,
    start: usize,
    /// Where the noisy moves still to be tried end and the quiet moves begin.
    noisy_end: usize,
    /// How many noisy moves have been found to lose material. They wait in order just before the
    /// untested ones.
    demoted: usize,
    /// Where the losing captures begin, once the quiet moves have been put in front of them.
    losing: usize,
    quiets: usize,
    /// Whether the list holds no quiet moves yet, and they are to be asked for when they are
    /// reached.
    due: bool,
    exchanges: u32,
    lost: bool,
    killers: [Move; 2],
    stage: Stage,
}

impl Picker {
    /// The first `start` moves are handed out as they stand, and the noisy moves are put in order
    /// here. The quiet moves get their keys later, when they are reached.
    #[must_use]
    pub fn new(
        board: &Board,
        list: &mut MoveList,
        start: usize,
        killers: [Move; 2],
        slots: &mut [Slot],
    ) -> Picker {
        let moves = list.as_mut_slice();
        let mut noisy = 0;
        for (i, &m) in moves.iter().enumerate().skip(start) {
            let generated = (i - start) as u8;
            slots[i] = if m.is_noisy() {
                noisy += 1;
                Slot::new(noisy_key(board, m), generated, Band::Untested)
            } else {
                Slot::new(0, generated, Band::Quiet)
            };
        }
        insertion_sort(moves, slots, start, |s, t| {
            s.band() == Band::Untested && (t.band() == Band::Quiet || outranks(s, t))
        });
        Picker {
            next: 0,
            start,
            noisy_end: start + noisy,
            demoted: 0,
            losing: moves.len(),
            quiets: 0,
            due: false,
            exchanges: 0,
            lost: false,
            killers,
            stage: Stage::Head,
        }
    }

    /// For a list that holds only the noisy moves and the ones at its head. [`Picker::next_with`]
    /// then adds the quiet moves when they are reached.
    #[must_use]
    pub fn quiets_due(mut self, due: bool) -> Picker {
        self.due = due;
        self
    }

    /// Returns a move, its index in the list, and how many quiet moves came before it, whether or
    /// not those were searched. `tables` is called only when the quiet moves are reached, so that
    /// they are ranked by what the searches of the earlier moves learned.
    // This, `next_with` and `place` are forced inline because the compiler may otherwise choose to
    // call them, which measured about one percent slower on the bench.
    #[inline(always)]
    pub fn next<'t>(
        &mut self,
        board: &Board,
        list: &mut MoveList,
        slots: &mut [Slot],
        tables: impl FnOnce() -> Tables<'t>,
    ) -> Option<(Move, usize, usize)> {
        self.next_with(board, list, slots, tables, |_| {})
    }

    /// As [`Picker::next`]. `quiets` adds the quiet moves to the end of the list, and is called at
    /// most once, when every noisy move that keeps material has been handed out.
    // Forced inline for the reason given at `next`.
    #[inline(always)]
    pub fn next_with<'t>(
        &mut self,
        board: &Board,
        list: &mut MoveList,
        slots: &mut [Slot],
        tables: impl FnOnce() -> Tables<'t>,
        quiets: impl FnOnce(&mut MoveList),
    ) -> Option<(Move, usize, usize)> {
        if !self.place(board, list, slots, tables, quiets) {
            return None;
        }
        let m = list.as_slice()[self.next];
        self.lost = self.next >= self.start
            && matches!(
                slots[self.next].band(),
                Band::LosingPromotion | Band::LosingCapture
            );
        let place = (m, self.next, self.quiets);
        self.next += 1;
        self.quiets += usize::from(!m.is_noisy());
        Some(place)
    }

    /// How many exchanges have been worked out so far, so that a test can check that none is worked
    /// out early.
    #[must_use]
    pub fn exchanges(&self) -> u32 {
        self.exchanges
    }

    /// Whether the move last handed out loses material in the exchange on its square.
    #[must_use]
    pub fn lost(&self) -> bool {
        self.lost
    }

    /// Puts the next move to try at index `next`, or returns false when none is left. An exchange
    /// is worked out only for a noisy move whose turn has come, because the node may be cut off
    /// before the later ones matter.
    // Forced inline for the reason given at `next`.
    #[inline(always)]
    fn place<'t>(
        &mut self,
        board: &Board,
        list: &mut MoveList,
        slots: &mut [Slot],
        tables: impl FnOnce() -> Tables<'t>,
        quiets: impl FnOnce(&mut MoveList),
    ) -> bool {
        let mut tables = Some(tables);
        let mut quiets = Some(quiets);
        loop {
            let moves = list.as_mut_slice();
            match self.stage {
                Stage::Head if self.next < self.start => return true,
                Stage::Head => self.stage = Stage::Noisy,
                Stage::Noisy => {
                    let u = self.next + self.demoted;
                    if u == self.noisy_end {
                        if self.due
                            && let Some(quiets) = quiets.take()
                        {
                            quiets(list);
                            let added = self.noisy_end..list.len();
                            for (generated, slot) in slots[added].iter_mut().enumerate() {
                                *slot = Slot::new(0, generated as u8, Band::Quiet);
                            }
                            self.due = false;
                        }
                        self.stage = Stage::Killer(0);
                        continue;
                    }
                    self.exchanges += 1;
                    #[cfg(feature = "counters")]
                    READS.with(|r| r.set(r.get() + 1));
                    if static_exchange::see_ge(board, moves[u], 0) {
                        bring(moves, slots, self.next, u);
                        return true;
                    }
                    slots[u].set_band(if moves[u].promotion_piece().is_some() {
                        Band::LosingPromotion
                    } else {
                        Band::LosingCapture
                    });
                    self.demoted += 1;
                }
                Stage::Killer(k) => {
                    self.stage = if k == 0 {
                        Stage::Killer(1)
                    } else {
                        Stage::LosingPromotions
                    };
                    let killer = self.killers[k];
                    if let Some(q) = (self.noisy_end..moves.len()).find(|&q| moves[q] == killer) {
                        bring(moves, slots, self.next, q);
                        self.noisy_end += 1;
                        return true;
                    }
                }
                Stage::LosingPromotions => {
                    let promotion = (self.next..self.noisy_end)
                        .find(|&p| slots[p].band() == Band::LosingPromotion);
                    if let Some(p) = promotion {
                        bring(moves, slots, self.next, p);
                        return true;
                    }
                    // Of the noisy moves only the losing captures are left, and the quiet moves go
                    // in front of them.
                    let captures = self.noisy_end - self.next;
                    if self.noisy_end < moves.len()
                        && let Some(tables) = tables.take()
                    {
                        let tables = tables();
                        let quiets = self.noisy_end..moves.len();
                        for (slot, &m) in slots[quiets.clone()].iter_mut().zip(&moves[quiets]) {
                            *slot = slot.rekeyed(tables.quiet_key(board, m));
                        }
                    }
                    insertion_sort(moves, slots, self.noisy_end, outranks);
                    moves[self.next..].rotate_left(captures);
                    slots[self.next..moves.len()].rotate_left(captures);
                    self.losing = moves.len() - captures;
                    self.stage = Stage::Quiets;
                }
                Stage::Quiets if self.next < self.losing => return true,
                Stage::Quiets => self.stage = Stage::LosingCaptures,
                Stage::LosingCaptures => return self.next < moves.len(),
            }
        }
    }
}

#[cfg(feature = "counters")]
thread_local! {
    static READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many exchanges every picker on this thread has worked out, which a test compares with the
/// total in `static_exchange`.
#[cfg(feature = "counters")]
#[must_use]
pub fn exchanges_read() -> u64 {
    READS.with(std::cell::Cell::get)
}

fn outranks(s: Slot, t: Slot) -> bool {
    s.rank() > t.rank()
}

/// Entries that `ahead` does not tell apart keep their order. An insertion sort is fast here,
/// because the history gives many quiet moves the same key.
fn insertion_sort(
    moves: &mut [Move],
    slots: &mut [Slot],
    from: usize,
    ahead: impl Fn(Slot, Slot) -> bool,
) {
    for i in from + 1..moves.len() {
        let (m, s) = (moves[i], slots[i]);
        let mut j = i;
        while j > from && ahead(s, slots[j - 1]) {
            moves[j] = moves[j - 1];
            slots[j] = slots[j - 1];
            j -= 1;
        }
        moves[j] = m;
        slots[j] = s;
    }
}

/// Moves the entry at `from` forward to `to`. The entries in between move back by one and keep
/// their order.
fn bring(moves: &mut [Move], slots: &mut [Slot], to: usize, from: usize) {
    moves[to..=from].rotate_right(1);
    slots[to..=from].rotate_right(1);
}

#[cfg(test)]
mod tests {
    use cadence_core::position::Board;
    use cadence_core::{MAX_MOVES, Move, START_FEN, generate_legal, parse_uci};

    use super::{Band, Picker, Slot, Tables, outranks};
    use crate::search::order_first;

    /// The search uses a ply's slots again at the next node, so the band another node left there
    /// must not be read for the table's move.
    #[test]
    fn the_head_move_is_not_lost_whatever_band_its_slot_was_left_holding() {
        let board = Board::from_fen(START_FEN).unwrap();
        let mut list = generate_legal(&board);
        let head = parse_uci(&list, "e2e4").unwrap();
        let start = usize::from(order_first(&mut list, head));
        let left = Slot::new(0, 0, Band::LosingCapture);
        let mut slots = [left; MAX_MOVES];
        let mut picker = Picker::new(&board, &mut list, start, [Move::NULL; 2], &mut slots);
        let (m, index, _) = picker
            .next(&board, &mut list, &mut slots, Tables::none)
            .unwrap();
        assert_eq!((m, index, start), (head, 0, 1));
        assert!(!picker.lost());
    }

    #[test]
    fn the_packed_rank_orders_by_key_then_generation() {
        let keys = [i32::MIN, -70_000, -1, 0, 1, 70_000, i32::MAX];
        let indices = [0_u8, 1, 128, 254, 255];
        let bands = [
            Band::Untested,
            Band::LosingPromotion,
            Band::Quiet,
            Band::LosingCapture,
        ];
        for (i, &ka) in keys.iter().enumerate() {
            for &ga in &indices {
                for (j, &kb) in keys.iter().enumerate() {
                    for &gb in &indices {
                        let want = ka > kb || (ka == kb && ga < gb);
                        let (a, b) = (bands[i % 4], bands[(j + 1) % 4]);
                        let got = outranks(Slot::new(ka, ga, a), Slot::new(kb, gb, b));
                        assert_eq!(got, want, "({ka}, {ga}) against ({kb}, {gb})");
                    }
                }
            }
        }
    }

    #[test]
    fn a_band_reads_back_and_leaves_the_rank_alone() {
        for band in [
            Band::Untested,
            Band::LosingPromotion,
            Band::Quiet,
            Band::LosingCapture,
        ] {
            let mut slot = Slot::new(-1234, 17, Band::Untested);
            let rank = slot.rank();
            slot.set_band(band);
            assert!(slot.band() == band);
            assert_eq!(slot.rank(), rank);
        }
        assert!(Slot::default().band() == Band::Untested);
    }
}
