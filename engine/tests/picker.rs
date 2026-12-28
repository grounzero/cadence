// SPDX-License-Identifier: GPL-3.0-or-later

//! The picker hands the main search its moves one at a time, and must give the same order as a
//! plain sort of the whole list, which is kept in the test support. It must also work out an
//! exchange, with `see`, only for the captures and promotions whose turn has come.

mod support;

use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use cadence_core::fen::FenStyle;
use cadence_core::position::Board;
use cadence_core::{Colour, MAX_MOVES, Move, MoveList, generate_legal};
use cadence_engine::continuation_history::PIECE_TO;
use cadence_engine::history::SPAN;
use cadence_engine::picker::{self, Picker, Slot, Tables, noisy_key, sort_from};
use cadence_engine::search::{Limits, order_first};
use cadence_engine::static_exchange::{self, see};
use cadence_engine::transposition_table::{self, Table};
use support::board;

/// The positions one move on from the corpus are added so that losing captures, promotions and long
/// lists of quiet moves all occur.
fn corpus_and_children() -> Vec<String> {
    let mut out = Vec::new();
    for fen in support::corpus_fens() {
        let mut b = board(&fen);
        out.push(fen.clone());
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            out.push(b.to_fen(FenStyle::Shredder));
            b.unmake_move(m);
        }
    }
    out
}

/// Each continuation row is the one that scores the most of that side's moves, so that it really
/// changes the order.
struct Searched {
    butterfly: [Vec<i32>; 2],
    continuation: [[Vec<i16>; 2]; 2],
}

/// The scores come from a real search, made once and shared, so that the quiet moves are ranked as
/// they would be in play.
fn searched() -> &'static Searched {
    static SEARCHED: OnceLock<Searched> = OnceLock::new();
    SEARCHED.get_or_init(|| {
        let tt = Table::new(transposition_table::DEFAULT_HASH_MB)
            .expect("a default-sized transposition table");
        let stop = AtomicBool::new(false);
        let mut s = support::search(Limits::depth(9), &stop, &tt);
        let mut b = support::position(&support::standard_fen("kiwipete"));
        s.run(&mut b, &mut Vec::new());
        let h = s.history();
        let c = s.continuation();
        let colour = |piece_to: usize| piece_to / 64 / 6;
        let densest = |mover: usize, context_colour: usize| {
            (0..PIECE_TO)
                .filter(|&context| colour(context) == context_colour)
                .map(|context| c.row(context as u16).to_vec())
                .max_by_key(|row| {
                    let scored = (0..PIECE_TO).filter(|&i| colour(i) == mover && row[i] != 0);
                    scored.count()
                })
                .expect("a row")
        };
        Searched {
            butterfly: [
                h.side(Colour::White).to_vec(),
                h.side(Colour::Black).to_vec(),
            ],
            continuation: [0, 1].map(|mover| [densest(mover, 1 - mover), densest(mover, mover)]),
        }
    })
}

fn searched_history() -> [Vec<i32>; 2] {
    searched().butterfly.clone()
}

fn butterfly(history: &[Vec<i32>; 2]) -> [Tables<'_>; 2] {
    [
        Tables::butterfly(&history[0]),
        Tables::butterfly(&history[1]),
    ]
}

fn in_context(side: Colour, history: &[i32]) -> Tables<'_> {
    let rows = &searched().continuation[side.index()];
    Tables {
        butterfly: history,
        continuation: [Some(&rows[0]), Some(&rows[1])],
    }
}

/// Taken from the end of the list, where an unsorted list would try them last.
fn late_killers(b: &Board) -> [Move; 2] {
    let q: Vec<Move> = generate_legal(b).iter().filter(|m| !m.is_noisy()).collect();
    match q.len() {
        0 => [Move::NULL; 2],
        1 => [q[0], Move::NULL],
        n => [q[n - 1], q[n - 2]],
    }
}

/// The list as the search has it once the table's move is in front, and the index where the rest
/// begins.
fn node_list(b: &Board, tt_move: Move) -> (MoveList, usize) {
    let mut list = generate_legal(b);
    let start = usize::from(order_first(&mut list, tt_move));
    (list, start)
}

/// Returns the moves in the order they were handed out, and how many exchanges had been worked out
/// by each one.
fn picked(
    b: &Board,
    mut list: MoveList,
    start: usize,
    killers: [Move; 2],
    tables: &Tables<'_>,
) -> (Vec<Move>, Vec<u32>) {
    let mut slots = [Slot::default(); MAX_MOVES];
    let mut picker = Picker::new(b, &mut list, start, killers, &mut slots);
    let (mut moves, mut exchanges) = (Vec::new(), Vec::new());
    while let Some((m, i, _)) = picker.next(b, &mut list, &mut slots, || *tables) {
        assert_eq!(i, moves.len(), "the index is the yield count");
        moves.push(m);
        exchanges.push(picker.exchanges());
    }
    (moves, exchanges)
}

fn sorted(
    b: &Board,
    mut list: MoveList,
    start: usize,
    killers: [Move; 2],
    tables: &Tables<'_>,
) -> Vec<Move> {
    support::sort_from(b, &mut list, start, killers, tables);
    list.iter().collect()
}

/// Tries every position with and without a table move, and with and without killers.
fn each_node(
    views: &[Tables<'_>; 2],
    mut check: impl FnMut(&str, &Board, MoveList, usize, [Move; 2], &Tables<'_>),
) -> usize {
    let mut nodes = 0;
    for fen in corpus_and_children() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        let Some(last) = legal.iter().last() else {
            continue;
        };
        let side = &views[b.side_to_move().index()];
        for tt_move in [Move::NULL, last] {
            for killers in [[Move::NULL; 2], late_killers(&b)] {
                let (list, start) = node_list(&b, tt_move);
                check(&fen, &b, list, start, killers, side);
                nodes += 1;
            }
        }
    }
    nodes
}

#[test]
fn the_picker_yields_the_sorted_order_in_every_position() {
    let history = searched_history();
    let nodes = each_node(
        &butterfly(&history),
        |fen, b, list, start, killers, side| {
            let want = sorted(b, list.clone(), start, killers, side);
            let (got, _) = picked(b, list, start, killers, side);
            assert_eq!(got, want, "{fen}: start {start}, killers {killers:?}");
        },
    );
    assert!(nodes > 4_000, "only {nodes} nodes checked");
}

/// A search may leave the quiet moves out until the picker asks for them. That must not change what
/// is handed out, or the bench would change with it.
#[test]
fn quiet_moves_added_on_request_come_in_the_same_order() {
    let history = searched_history();
    let nodes = each_node(
        &butterfly(&history),
        |fen, b, mut list, start, killers, side| {
            let mut late = MoveList::new();
            let mut quiets = Vec::new();
            for (i, m) in list.iter().enumerate() {
                if i < start || m.is_noisy() {
                    late.push(m);
                } else {
                    quiets.push(m);
                }
            }
            let (mut slots, mut late_slots) = (fresh(), fresh());
            let mut whole = Picker::new(b, &mut list, start, killers, &mut slots);
            let mut picker =
                Picker::new(b, &mut late, start, killers, &mut late_slots).quiets_due(true);
            let mut asked = 0;
            loop {
                let want = whole.next(b, &mut list, &mut slots, || *side);
                let add = |added: &mut MoveList| {
                    asked += 1;
                    for &m in &quiets {
                        added.push(m);
                    }
                };
                let got = picker.next_with(b, &mut late, &mut late_slots, || *side, add);
                assert_eq!(got, want, "{fen}: start {start}, killers {killers:?}");
                assert_eq!(picker.exchanges(), whole.exchanges(), "{fen}");
                let early =
                    want.is_some_and(|(m, i, _)| i < start || (m.is_noisy() && !whole.lost()));
                assert_eq!(asked, usize::from(!early), "{fen}: asked at {want:?}");
                if want.is_none() {
                    break;
                }
            }
        },
    );
    assert!(nodes > 4_000, "only {nodes} nodes checked");
}

/// The history changes while the earlier moves are searched, so the picker must ask for it only
/// when it reaches the first quiet move that is not a killer, and only once.
#[test]
fn the_quiet_moves_are_keyed_once_when_the_first_is_reached() {
    let history = searched_history();
    let mut asked_late = 0;
    let nodes = each_node(
        &butterfly(&history),
        |fen, b, mut list, start, killers, side| {
            let asked = std::cell::Cell::new(0);
            let mut slots = fresh();
            let mut picker = Picker::new(b, &mut list, start, killers, &mut slots);
            let mut ahead = 0;
            let mut quiet = false;
            while let Some((m, i, _)) = picker.next(b, &mut list, &mut slots, || {
                asked.set(asked.get() + 1);
                *side
            }) {
                let keyed = i >= start && !m.is_noisy() && !killers.contains(&m);
                quiet |= keyed;
                if asked.get() == 0 {
                    assert!(
                        !keyed,
                        "{fen}: {m:?} at {i} yielded before the tables were asked"
                    );
                    ahead += 1;
                }
            }
            assert_eq!(
                asked.get(),
                usize::from(quiet),
                "{fen}: asked {}",
                asked.get()
            );
            asked_late += usize::from(quiet && ahead > start);
        },
    );
    assert!(nodes > 4_000, "only {nodes} nodes checked");
    assert!(
        asked_late > 500,
        "only {asked_late} lists keyed after another move"
    );
}

/// The continuation rows are where the picker and the plain sort are most likely to differ, so both
/// rows used here score many of the side's moves.
#[test]
fn the_picker_yields_the_oracles_order_with_planted_context() {
    let history = searched_history();
    let views = [
        in_context(Colour::White, &history[0]),
        in_context(Colour::Black, &history[1]),
    ];
    let mut reordered = 0;
    let nodes = each_node(&views, |fen, b, list, start, killers, side| {
        let want = sorted(b, list.clone(), start, killers, side);
        let plain = sorted(
            b,
            list.clone(),
            start,
            killers,
            &Tables::butterfly(side.butterfly),
        );
        reordered += usize::from(want != plain);
        let (got, _) = picked(b, list, start, killers, side);
        assert_eq!(got, want, "{fen}: start {start}, killers {killers:?}");
    });
    assert!(nodes > 4_000, "only {nodes} nodes checked");
    assert!(
        reordered > 1_000,
        "the planted rows reorder only {reordered} lists"
    );
}

/// The picker must also agree with the sort where it is given no continuation row. A search from
/// the root never does that: the root has no picker, and a null move, which leaves no row, is never
/// played at the root or straight after another.
#[test]
fn with_no_context_every_key_is_the_butterflys() {
    let history = searched_history();
    let none = [Tables::none(), Tables::none()];
    for views in [none, butterfly(&history)] {
        each_node(&views, |fen, b, list, start, killers, side| {
            assert!(side.continuation.iter().all(Option::is_none));
            let want = sorted(b, list.clone(), start, killers, side);
            let (got, _) = picked(b, list, start, killers, side);
            assert_eq!(got, want, "{fen}: start {start}, killers {killers:?}");
        });
    }
}

/// Every quiet move has the same score here, so all of them tie. The corpus already has noisy moves
/// that tie.
#[test]
fn ties_fall_in_generation_order() {
    let flat = [vec![300; SPAN], vec![300; SPAN]];
    let (mut quiet_ties, mut noisy_ties) = (0, 0);
    each_node(&butterfly(&flat), |fen, b, list, start, killers, side| {
        let rest = &list.as_slice()[start..];
        quiet_ties += usize::from(rest.iter().filter(|m| !m.is_noisy()).count() >= 3);
        let mut keys: Vec<i32> = rest
            .iter()
            .filter(|m| m.is_noisy())
            .map(|&m| noisy_key(b, m))
            .collect();
        keys.sort_unstable();
        noisy_ties += usize::from(keys.windows(2).any(|w| w[0] == w[1]));
        let want = sorted(b, list.clone(), start, killers, side);
        let (got, _) = picked(b, list, start, killers, side);
        assert_eq!(got, want, "{fen}: start {start}, killers {killers:?}");
    });
    assert!(
        quiet_ties > 1_000,
        "only {quiet_ties} lists with three tied quiet moves"
    );
    assert!(
        noisy_ties > 100,
        "only {noisy_ties} lists with two noisy moves of one key"
    );
}

/// An exchange takes time to work out and the node may be cut off before it matters, so it is
/// worked out only for the noisy move next in line, the best-ranked first. None is worked out for
/// the table's move.
#[test]
fn see_is_computed_only_for_noisy_candidates_examined_in_rank_order() {
    let history = searched_history();
    let mut tested = 0;
    each_node(
        &butterfly(&history),
        |fen, b, list, start, killers, side| {
            let mut ranked: Vec<(i32, usize, Move)> = list.as_slice()[start..]
                .iter()
                .enumerate()
                .filter(|(_, m)| m.is_noisy())
                .map(|(generated, &m)| (noisy_key(b, m), generated, m))
                .collect();
            ranked.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
            let total = ranked.len() as u32;
            let (moves, exchanges) = picked(b, list, start, killers, side);
            for (i, (&m, &read)) in moves.iter().zip(&exchanges).enumerate() {
                let want = if i < start {
                    0
                } else if m.is_noisy() && see(b, m) >= 0 {
                    ranked
                        .iter()
                        .position(|r| r.2 == m)
                        .expect("a ranked noisy move") as u32
                        + 1
                } else {
                    total
                };
                assert_eq!(read, want, "{fen}: {read} exchanges read at move {i}");
            }
            tested += usize::from(total > 1);
        },
    );
    assert!(
        tested > 500,
        "only {tested} lists with two noisy moves to choose between"
    );
}

/// The table's move is handed out before its exchange is worked out, so `lost` must be false for it
/// even where it does lose material.
#[test]
fn the_picker_says_which_moves_it_yields_from_a_losing_band() {
    let history = searched_history();
    let mut losing = 0;
    let nodes = each_node(
        &butterfly(&history),
        |fen, b, mut list, start, killers, side| {
            let mut slots = fresh();
            let mut picker = Picker::new(b, &mut list, start, killers, &mut slots);
            while let Some((m, i, _)) = picker.next(b, &mut list, &mut slots, || *side) {
                let want = i >= start && m.is_noisy() && see(b, m) < 0;
                assert_eq!(picker.lost(), want, "{fen}: {m:?} at {i}, start {start}");
                losing += usize::from(want);
            }
        },
    );
    assert!(nodes > 4_000, "only {nodes} nodes checked");
    assert!(losing > 1_000, "only {losing} losing verdicts asked");
}

/// The total counts every exchange worked out anywhere, so if any place worked one out without
/// counting it, the two sides would differ.
#[test]
fn a_search_reads_each_exchange_where_it_is_counted() {
    use support::MIDDLEGAME;
    let tt = Table::new(transposition_table::DEFAULT_HASH_MB)
        .expect("a default-sized transposition table");
    let stop = AtomicBool::new(false);
    let mut s = support::search(Limits::depth(8), &stop, &tt);
    let mut b = support::position(MIDDLEGAME);
    let (all, picked) = (static_exchange::reads(), picker::exchanges_read());
    let _ = s.node(&mut b, 8, 0);
    let (all, picked) = (
        static_exchange::reads() - all,
        picker::exchanges_read() - picked,
    );
    let others = s.probcut_exchanges()
        + s.quiescence_exchanges()
        + s.evasion_exchanges()
        + s.see_quiet_exchanges();
    assert!(
        picked > 0 && s.quiescence_exchanges() > 0,
        "the search read too few to account for"
    );
    assert_eq!(
        all,
        picked + others,
        "{picked} picked and {others} elsewhere"
    );
}

fn fresh() -> [Slot; MAX_MOVES] {
    [Slot::default(); MAX_MOVES]
}

/// Checks the picker without and then with continuation rows, and returns the order it gave without
/// them. `slots` is passed in so that a test can leave another list's entries in it.
fn checked(
    b: &Board,
    list: &MoveList,
    start: usize,
    killers: [Move; 2],
    history: &[i32],
    slots: &mut [Slot],
) -> Vec<Move> {
    let views = [
        Tables::butterfly(history),
        in_context(b.side_to_move(), history),
    ];
    let mut first = None;
    for tables in &views {
        let mut work = list.clone();
        let mut picker = Picker::new(b, &mut work, start, killers, slots);
        let mut got = Vec::new();
        while let Some((m, _, _)) = picker.next(b, &mut work, slots, || *tables) {
            got.push(m);
        }
        let mut given: Vec<u16> = list.iter().map(Move::to_bits).collect();
        let mut yielded: Vec<u16> = got.iter().map(|m| m.to_bits()).collect();
        given.sort_unstable();
        yielded.sort_unstable();
        assert_eq!(yielded, given, "each move of the list exactly once");
        assert_eq!(
            got,
            sorted(b, list.clone(), start, killers, tables),
            "the sort's order"
        );
        first.get_or_insert(got);
    }
    first.expect("a view")
}

fn one(m: Move) -> MoveList {
    let mut list = MoveList::new();
    list.push(m);
    list
}

#[test]
fn a_table_move_equal_to_either_killer_appears_once() {
    let history = searched_history();
    let mut cases = 0;
    for fen in corpus_and_children() {
        let b = board(&fen);
        let killers = late_killers(&b);
        let side = &history[b.side_to_move().index()];
        for k in killers.into_iter().filter(|k| !k.is_null()) {
            let (list, start) = node_list(&b, k);
            let got = checked(&b, &list, start, killers, side, &mut fresh());
            assert_eq!(got[0], k, "{fen}: the table's move first");
            cases += 1;
        }
    }
    assert!(cases > 1_000, "only {cases} cases");
}

#[test]
fn identical_killers_appear_once() {
    let mut cases = 0;
    for fen in corpus_and_children() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        let Some(q) = legal.iter().find(|m| !m.is_noisy()) else {
            continue;
        };
        let last = legal.iter().last().expect("a legal move");
        for tt_move in [Move::NULL, q, last] {
            let (list, start) = node_list(&b, tt_move);
            checked(&b, &list, start, [q, q], &[], &mut fresh());
            cases += 1;
        }
    }
    assert!(cases > 1_000, "only {cases} cases");
}

#[test]
fn a_table_capture_or_promotion_appears_once() {
    let (mut captures, mut promotions) = (0, 0);
    for fen in corpus_and_children() {
        let b = board(&fen);
        for m in generate_legal(&b).iter().filter(|m| m.is_noisy()) {
            let (list, start) = node_list(&b, m);
            let got = checked(&b, &list, start, late_killers(&b), &[], &mut fresh());
            assert_eq!(got[0], m, "{fen}: the table's move first");
            captures += usize::from(m.is_capture());
            promotions += usize::from(m.promotion_piece().is_some());
        }
    }
    assert!(captures > 1_000, "only {captures} table captures");
    assert!(promotions > 10, "only {promotions} table promotions");
}

#[test]
fn an_empty_list_yields_nothing() {
    let b = board(&support::standard_fen("startpos"));
    let mut list = MoveList::new();
    let mut slots = fresh();
    let mut picker = Picker::new(&b, &mut list, 0, [Move::NULL; 2], &mut slots);
    assert!(
        picker
            .next(&b, &mut list, &mut slots, Tables::none)
            .is_none()
    );
    assert_eq!(picker.exchanges(), 0);
}

#[test]
fn a_single_move_list_yields_it_once() {
    let b = board(&support::standard_fen("kiwipete"));
    let legal = generate_legal(&b);
    let quiet = legal.iter().find(|m| !m.is_noisy()).expect("a quiet move");
    let capture = legal.iter().find(|m| m.is_capture()).expect("a capture");
    for m in [quiet, capture] {
        for start in [0, 1] {
            assert_eq!(
                checked(&b, &one(m), start, [Move::NULL; 2], &[], &mut fresh()),
                vec![m]
            );
        }
    }
}

#[test]
fn an_all_quiet_list_is_the_sorted_order() {
    let history = searched_history();
    let b = board(&support::standard_fen("startpos"));
    assert!(generate_legal(&b).iter().all(|m| !m.is_noisy()));
    let side = &history[b.side_to_move().index()];
    let last = generate_legal(&b).iter().last().expect("a legal move");
    for tt_move in [Move::NULL, last] {
        let (list, start) = node_list(&b, tt_move);
        checked(&b, &list, start, late_killers(&b), side, &mut fresh());
    }
}

/// Positions with fewer than two losing captures are left out, because they have no order to check.
#[test]
fn an_all_losing_capture_list_is_the_sorted_order() {
    let mut cases = 0;
    for fen in corpus_and_children() {
        let b = board(&fen);
        let losing: Vec<Move> = generate_legal(&b)
            .iter()
            .filter(|&m| m.is_capture() && m.promotion_piece().is_none() && see(&b, m) < 0)
            .collect();
        if losing.len() < 2 {
            continue;
        }
        let mut list = MoveList::new();
        for &m in &losing {
            list.push(m);
        }
        checked(&b, &list, 0, [Move::NULL; 2], &[], &mut fresh());
        cases += 1;
    }
    assert!(cases > 20, "only {cases} lists of losing captures");
}

/// The rook on a8 takes back on e8, so all four promotions lose material.
#[test]
fn losing_underpromotions_keep_the_sorted_order() {
    let b = board("r6k/4P3/8/8/8/8/8/4K3 w - - 0 1");
    let promotions: Vec<Move> = generate_legal(&b)
        .iter()
        .filter(|m| m.promotion_piece().is_some())
        .collect();
    assert_eq!(promotions.len(), 4);
    assert!(
        promotions.iter().all(|&m| see(&b, m) < 0),
        "every promotion loses"
    );
    for tt_move in [Move::NULL, promotions[3]] {
        let (list, start) = node_list(&b, tt_move);
        checked(&b, &list, start, [Move::NULL; 2], &[], &mut fresh());
    }
}

#[test]
fn quiet_evasions_alone_are_the_sorted_order() {
    let b = board("4k3/8/8/8/8/8/8/r3K3 w - - 0 1");
    assert!(b.in_check());
    let legal = generate_legal(&b);
    assert!(legal.len() > 1 && legal.iter().all(|m| !m.is_noisy()));
    let last = legal.iter().last().expect("a legal move");
    for tt_move in [Move::NULL, last] {
        let (list, start) = node_list(&b, tt_move);
        checked(&b, &list, start, late_killers(&b), &[], &mut fresh());
    }
}

#[test]
fn a_single_legal_evasion_is_yielded_once() {
    let b = board("6k1/8/8/8/8/3N4/5PPP/3r2K1 w - - 0 1");
    assert!(b.in_check());
    let legal = generate_legal(&b);
    assert_eq!(legal.len(), 1);
    let only = legal.iter().next().expect("one evasion");
    for tt_move in [Move::NULL, only] {
        let (list, start) = node_list(&b, tt_move);
        assert_eq!(
            checked(&b, &list, start, [Move::NULL; 2], &[], &mut fresh()),
            vec![only]
        );
    }
}

const NEAR_MAX_MOVES: &str = "R6R/3Q4/1Q4Q1/4Q3/2Q4Q/Q4Q2/pp1Q4/kBNN1KB1 w - - 0 1";

#[test]
fn a_list_near_max_moves_is_the_sorted_order() {
    let history = searched_history();
    let b = board(NEAR_MAX_MOVES);
    let legal = generate_legal(&b);
    assert!(legal.len() >= 200, "{} moves", legal.len());
    let side = &history[b.side_to_move().index()];
    let last = legal.iter().last().expect("a legal move");
    for tt_move in [Move::NULL, last] {
        let (list, start) = node_list(&b, tt_move);
        checked(&b, &list, start, late_killers(&b), side, &mut fresh());
    }
}

/// The search uses the same slots again at its next node, so what a longer list left there must not
/// affect a shorter one.
#[test]
fn a_reused_row_poisoned_by_a_longer_list_keeps_the_sorted_order() {
    let history = searched_history();
    let long = board(NEAR_MAX_MOVES);
    let short = board(&support::standard_fen("kiwipete"));
    let mut slots = fresh();
    let long_last = generate_legal(&long).iter().last().expect("a legal move");
    let short_last = generate_legal(&short).iter().last().expect("a legal move");
    for (long_tt, short_tt) in [
        (Move::NULL, Move::NULL),
        (long_last, short_last),
        (Move::NULL, short_last),
        (long_last, Move::NULL),
    ] {
        let (list, start) = node_list(&long, long_tt);
        let side = &history[long.side_to_move().index()];
        checked(&long, &list, start, late_killers(&long), side, &mut slots);
        let (list, start) = node_list(&short, short_tt);
        let side = &history[short.side_to_move().index()];
        checked(&short, &list, start, late_killers(&short), side, &mut slots);
    }
}

/// The capture ranked first loses material and the second does not, so both exchanges are needed
/// before a capture can be handed out, and none after that.
#[test]
fn a_high_ranked_losing_capture_before_a_winning_one_costs_two_see_calls() {
    let b = board("4k3/8/2p5/3r4/4n3/6N1/8/K2Q4 w - - 0 1");
    let noisy: Vec<Move> = generate_legal(&b).iter().filter(|m| m.is_noisy()).collect();
    assert_eq!(noisy.len(), 2, "{noisy:?}");
    let (high, low) = if noisy_key(&b, noisy[0]) > noisy_key(&b, noisy[1]) {
        (noisy[0], noisy[1])
    } else {
        (noisy[1], noisy[0])
    };
    assert!(
        see(&b, high) < 0 && see(&b, low) >= 0,
        "{high:?} loses and {low:?} wins"
    );
    let mut list = generate_legal(&b);
    let mut slots = fresh();
    let mut picker = Picker::new(&b, &mut list, 0, [Move::NULL; 2], &mut slots);
    let (first, _, _) = picker
        .next(&b, &mut list, &mut slots, Tables::none)
        .expect("a move");
    assert_eq!((first, picker.exchanges()), (low, 2));
    while picker
        .next(&b, &mut list, &mut slots, Tables::none)
        .is_some()
    {}
    assert_eq!(picker.exchanges(), 2, "each noisy move once");
}

#[test]
fn sort_from_leaves_a_list_alone_from_a_start_at_or_past_its_end() {
    let b = board(&support::standard_fen("kiwipete"));
    let legal = generate_legal(&b);
    for start in [legal.len(), legal.len() + 1, legal.len() + 40] {
        let mut list = legal.clone();
        sort_from(&b, &mut list, start, late_killers(&b), &Tables::none());
        assert_eq!(list.as_slice(), legal.as_slice(), "start {start}");
    }
    let mut empty = MoveList::new();
    sort_from(&b, &mut empty, 1, [Move::NULL; 2], &Tables::none());
    assert!(empty.is_empty());
}
