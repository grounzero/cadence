// SPDX-License-Identifier: GPL-3.0-or-later

//! Both searches order by MVV-LVA; a queen promotion ranks above every capture, an underpromotion
//! below every one.

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{MAX_MOVES, Move, MoveList, Piece, PieceType, Square};

use crate::capthist;
use crate::conthist::{self, OFFSETS};
use crate::history::HISTORY_MAX;
use crate::see;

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

/// Capture keys lie in `0..=37`; a promotion that also captures adds its capture's key, keeping the
/// capture order within its class.
const QUEEN_PROMOTION: i32 = 64;
const UNDERPROMOTION: i32 = -64;

/// A higher key is tried first.
#[must_use]
pub const fn capture_key(attacker: PieceType, victim: PieceType) -> i32 {
    rank(victim) * 8 + (5 - rank(attacker))
}

/// A quiet move is zero.
///
/// # Panics
///
/// If a capture's squares do not hold pieces.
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

/// Half the history's cap a victim class, so a capture's score moves it up to two classes either
/// way in the main search's order.
pub const CAPTURE_SCALE: i32 = HISTORY_MAX / 16;

/// The main search's key for a noisy move: [`noisy_key`] on the capture history's scale, plus that
/// history for a capture that promotes nothing. A promotion keeps its place above or below every
/// capture.
///
/// # Panics
///
/// If a capture's squares do not hold pieces.
#[must_use]
pub fn capture_keyed(board: &Board, m: Move, capture: &[i16]) -> i32 {
    let key = noisy_key(board, m) * CAPTURE_SCALE;
    if m.promotion_piece().is_some() {
        return key;
    }
    let score = capthist::index(board, m).and_then(|i| capture.get(i));
    key + score.map_or(0, |&v| i32::from(v))
}

const CAPTURE_MAX: i32 = capture_key(PieceType::Pawn, PieceType::Queen);
const CAPTURE_MIN: i32 = capture_key(PieceType::King, PieceType::Pawn);

// A queen promotion outranks a capture at the history's cap, and an underpromotion stays below one
// at its floor.
const _: () = assert!(QUEEN_PROMOTION * CAPTURE_SCALE > CAPTURE_MAX * CAPTURE_SCALE + HISTORY_MAX);
const _: () = assert!(
    (UNDERPROMOTION + CAPTURE_MAX) * CAPTURE_SCALE < CAPTURE_MIN * CAPTURE_SCALE - HISTORY_MAX
);

/// Bands are placed against these rather than literals, so retuning a capture key moves them.
const NOISY_MAX: i32 = QUEEN_PROMOTION + capture_key(PieceType::Pawn, PieceType::Queen);
const NOISY_MIN: i32 = UNDERPROMOTION;

/// Below every other band.
const QUIET: i32 = -512;

/// Wider than the history score's whole range, which the stage order rests on; the assertion below
/// keeps the two in step.
const BAND: i32 = 1 << 16;

const _: () = assert!(BAND > 2 * HISTORY_MAX);
const _: () = assert!(NOISY_MAX as i64 * BAND as i64 <= i32::MAX as i64);
const _: () = assert!(QUIET as i64 * BAND as i64 - HISTORY_MAX as i64 >= i32::MIN as i64);

/// Two ranks, not one: the sort is stable, so a shared rank would leave the slots in generator
/// order.
const KILLER: [i32; 2] = [-128, -129];

/// A subtraction rather than a rank, so the group moves and nothing inside it does.
const LOSING: i32 = 256;

const _: () = assert!(KILLER[0] > KILLER[1]);
const _: () = assert!(KILLER[0] < NOISY_MIN);
const _: () = assert!(NOISY_MAX - LOSING < KILLER[1]);
const _: () = assert!(NOISY_MIN - LOSING > QUIET);

/// Where a noisy move that loses material is tried.
#[derive(Clone, Copy)]
enum Losing {
    /// No exchange is evaluated.
    Kept,
    BehindKillers,
}

/// Rank times [`BAND`], plus the history score where there is one.
fn move_key(board: &Board, m: Move, killers: [Move; 2], losing: Losing, history: &[i32]) -> i32 {
    if m.is_noisy() {
        let key = noisy_key(board, m);
        if matches!(losing, Losing::Kept) || see::see_ge(board, m, 0) {
            key * BAND
        } else {
            (key - LOSING) * BAND
        }
    } else if m == killers[0] {
        KILLER[0] * BAND
    } else if m == killers[1] {
        KILLER[1] * BAND
    } else {
        QUIET * BAND + history.get(m.from_to()).copied().unwrap_or(0)
    }
}

/// No exchange is evaluated: the caller is about to skip a losing move anyway.
pub fn sort_noisy(board: &Board, list: &mut MoveList) {
    sort_impl(board, list, 0, [Move::NULL; 2], Losing::Kept, &[]);
}

/// Quiescence's noisy moves by [`capture_keyed`], the main search's key, so the capture history
/// ranks them as it ranks the main search's; no exchange is evaluated.
pub fn sort_noisy_by(board: &Board, list: &mut MoveList, capture: &[i16]) {
    let moves = list.as_mut_slice();
    let mut keys = [0i32; MAX_MOVES];
    for (key, &m) in keys.iter_mut().zip(moves.iter()) {
        *key = capture_keyed(board, m, capture);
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

/// Losing noisy moves stay ahead of the quiet evasions, which carry no history to rank them.
pub fn sort_evasions(board: &Board, list: &mut MoveList) {
    sort_impl(board, list, 0, [Move::NULL; 2], Losing::BehindKillers, &[]);
}

/// The main search's order for the whole list, as the picker yields it. A start at or past the
/// list's end leaves the list as it was.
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

/// What the main search's quiet keys read: the mover's butterfly row, empty where there is none,
/// and a continuation row per offset, absent where its frame is.
#[derive(Clone, Copy)]
pub struct Tables<'a> {
    pub butterfly: &'a [i32],
    pub continuation: [Option<&'a [i16]>; OFFSETS.len()],
}

impl<'a> Tables<'a> {
    /// Every key is the one an empty table gives.
    #[must_use]
    pub const fn none() -> Tables<'static> {
        Tables {
            butterfly: &[],
            continuation: [None; OFFSETS.len()],
        }
    }

    #[must_use]
    pub const fn butterfly(row: &'a [i32]) -> Tables<'a> {
        Tables {
            butterfly: row,
            continuation: [None; OFFSETS.len()],
        }
    }

    /// The butterfly score and each continuation row's, all in the history's range, so the weights
    /// are one.
    fn quiet_key(&self, board: &Board, m: Move) -> i32 {
        let butterfly = self.butterfly.get(m.from_to()).copied().unwrap_or(0);
        if self.continuation.iter().all(Option::is_none) {
            return butterfly;
        }
        let column = conthist::piece_to(board, m);
        let rows = self.continuation.iter().flatten();
        butterfly + rows.map(|row| i32::from(row[column])).sum::<i32>()
    }
}

fn sort_impl(
    board: &Board,
    list: &mut MoveList,
    start: usize,
    killers: [Move; 2],
    losing: Losing,
    history: &[i32],
) {
    let all = list.as_mut_slice();
    if start >= all.len() {
        return;
    }
    let moves = &mut all[start..];
    let mut keys = [0i32; MAX_MOVES];
    for (key, &m) in keys.iter_mut().zip(moves.iter()) {
        *key = move_key(board, m, killers, losing, history);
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

/// A move's key, its index in generation order and the band it is taken from, one per move in a
/// buffer per ply that the search allocates once. Packed so the key and the index compare as one
/// word: the key biased to unsigned on top, the index inverted under it, the band in the low byte.
#[derive(Clone, Copy, Default)]
pub struct Slot(u64);

impl Slot {
    fn new(key: i32, generated: u8, band: Band) -> Slot {
        Slot((biased(key) << 16) | (u64::from(u8::MAX - generated) << 8) | band as u64)
    }

    /// The same move's slot under a new key, its generation index and band kept.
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

    /// The greater key, then the earlier generated among equals, as one unsigned word.
    fn rank(self) -> u64 {
        self.0 >> 8
    }
}

/// The key as an unsigned word that orders as the signed one did.
fn biased(key: i32) -> u64 {
    u64::from(key.cast_unsigned() ^ 0x8000_0000)
}

// Eight bytes, so a ply's row of slots is two kilobytes.
const _: () = assert!(std::mem::size_of::<Slot>() == 8);
// The generation index is a byte, so a list holds no more moves than it can number.
const _: () = assert!(MAX_MOVES <= u8::MAX as usize + 1);

/// A killer is found by its move among the quiet ones. Its value is a slot's low byte.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
enum Band {
    /// A noisy move whose exchange has not been read.
    #[default]
    Untested,
    LosingPromotion,
    Quiet,
    LosingCapture,
}

/// In the order the sort's bands fell: the bands' constants above separate them, so taking them
/// in turn is the sorted order.
#[derive(Clone, Copy)]
enum Stage {
    Head,
    Noisy,
    Killer(usize),
    LosingPromotions,
    Quiets,
    LosingCaptures,
}

/// Yields the main search's moves in an order that is fixed: the table's move, the keeping noisy
/// moves, killer one, killer two, the losing promotions, the quiet moves, then the losing captures,
/// each band by key and then generation order, with the moves yielded always the list's prefix.
/// How each band reaches that order is not fixed: `tests/picker.rs` holds any way of reaching it to
/// the sort this replaced.
pub struct Picker {
    next: usize,
    start: usize,
    /// Where the noisy moves still to be tried end; the quiet moves follow them.
    noisy_end: usize,
    /// Noisy moves found to lose, kept in order ahead of the untested ones.
    demoted: usize,
    /// Where the losing captures begin once the quiet moves are sorted ahead of them.
    losing: usize,
    quiets: usize,
    exchanges: u32,
    /// Whether the move last yielded had its exchange read as losing.
    lost: bool,
    killers: [Move; 2],
    stage: Stage,
}

impl Picker {
    /// The first `start` moves are yielded as they stand, and the noisy moves are put ahead of the
    /// quiet ones by key. The quiet moves are keyed later, when their stage is reached.
    #[must_use]
    pub fn new(
        board: &Board,
        list: &mut MoveList,
        start: usize,
        killers: [Move; 2],
        slots: &mut [Slot],
    ) -> Picker {
        Picker::with_captures(board, list, start, killers, slots, &[])
    }

    /// As [`Picker::new`], with each capture's key raised or lowered by its entry in `capture`, the
    /// capture history's entries. An empty slice keys every capture as `new` does.
    #[must_use]
    pub fn with_captures(
        board: &Board,
        list: &mut MoveList,
        start: usize,
        killers: [Move; 2],
        slots: &mut [Slot],
        capture: &[i16],
    ) -> Picker {
        let moves = list.as_mut_slice();
        let mut noisy = 0;
        for (i, &m) in moves.iter().enumerate().skip(start) {
            let generated = (i - start) as u8;
            slots[i] = if m.is_noisy() {
                noisy += 1;
                Slot::new(capture_keyed(board, m, capture), generated, Band::Untested)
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
            exchanges: 0,
            lost: false,
            killers,
            stage: Stage::Head,
        }
    }

    /// Each move once, in order, with its index in the list and its count of the quiet moves ahead
    /// of it, which late move pruning reads; every move yielded counts, searched or given up. The
    /// tables are asked for once, when the quiet moves are reached, so they hold what the searches
    /// of the moves before them learned.
    pub fn next<'t>(
        &mut self,
        board: &Board,
        list: &mut MoveList,
        slots: &mut [Slot],
        tables: impl FnOnce() -> Tables<'t>,
    ) -> Option<(Move, usize, usize)> {
        let moves = list.as_mut_slice();
        if !self.place(board, moves, slots, tables) {
            return None;
        }
        let m = moves[self.next];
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

    /// SEE calls so far, for the test that holds them to the noisy candidates examined in rank order.
    #[must_use]
    pub fn exchanges(&self) -> u32 {
        self.exchanges
    }

    /// Whether the move `next` last yielded came from a losing band, its exchange read below zero.
    #[must_use]
    pub fn lost(&self) -> bool {
        self.lost
    }

    /// Puts the next move at `next`, or says there is none. SEE is computed only for noisy
    /// candidates examined while selecting the next move, in rank order, and never for lower-ranked,
    /// unvisited ones.
    fn place<'t>(
        &mut self,
        board: &Board,
        moves: &mut [Move],
        slots: &mut [Slot],
        tables: impl FnOnce() -> Tables<'t>,
    ) -> bool {
        let mut tables = Some(tables);
        loop {
            match self.stage {
                Stage::Head if self.next < self.start => return true,
                Stage::Head => self.stage = Stage::Noisy,
                Stage::Noisy => {
                    let u = self.next + self.demoted;
                    if u == self.noisy_end {
                        self.stage = Stage::Killer(0);
                        continue;
                    }
                    self.exchanges += 1;
                    #[cfg(feature = "counters")]
                    READS.with(|r| r.set(r.get() + 1));
                    if see::see_ge(board, moves[u], 0) {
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
                    // What is left of the noisy moves loses captures; the quiet moves, keyed and
                    // sorted once, go ahead of them.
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

/// Exchanges every main-search picker on this thread has read, which a gate holds beside the
/// exchange's own count; only the `counters` feature keeps it.
#[cfg(feature = "counters")]
#[must_use]
pub fn exchanges_read() -> u64 {
    READS.with(std::cell::Cell::get)
}

/// The greater key first, and the earlier generated among equals.
fn outranks(s: Slot, t: Slot) -> bool {
    s.rank() > t.rank()
}

/// Moves each entry from `from` on back past every entry it goes `ahead` of, so entries that go
/// ahead of none keep their order; nearly linear on the ties history leaves.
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

/// The entry at `from` to `to`, the ones between moved up one in order.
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

    /// The search reuses a ply's slots from node to node, so the table's move at the head must not
    /// read the band another node left at its index.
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

    /// The packed rank orders as the two fields did: the greater key first, the earlier generated
    /// among equals, across the whole range of both, whatever the band.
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

    /// A band set on a slot reads back, and leaves its rank as it was.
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

    /// Of two captures the victim-attacker key ties, the one the capture history favours is tried
    /// first in quiescence.
    #[test]
    fn the_capture_history_breaks_a_tie_in_quiescence() {
        use super::sort_noisy_by;
        use crate::capthist;
        let fen = "4k3/8/8/2p1p3/8/3N4/8/4K3 w - - 0 1";
        let board = Board::from_fen(fen).expect("two knight captures");
        let mut list = cadence_core::generate_noisy(&board);
        assert_eq!(list.len(), 2);
        let second = list.as_slice()[1];
        let mut capture = vec![0i16; capthist::ENTRIES];
        capture[capthist::index(&board, second).expect("a capture")] = 1_000;
        sort_noisy_by(&board, &mut list, &capture);
        assert_eq!(list.as_slice()[0], second);
    }
}
