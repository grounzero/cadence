// SPDX-License-Identifier: GPL-3.0-or-later

//! The table's replacement of a deeper entry by a shallower exact one, and the fifty-move boundary
//! at the ninety-ninth and hundredth half-moves, each asked of the code as it stands.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_engine::score::{DRAW, INFINITE, Score, mate_in, mated_in};
use cadence_engine::search::Limits;
use cadence_engine::tt::{Bound, Table};
use support::{board, position, table};

/// A deeper bound, then a shallower exact result for the same key: the table is asked which it
/// keeps. A shallower bound is the control, which the policy already refuses.
#[test]
fn a_shallower_exact_store_does_not_replace_a_deeper_entry() {
    let b = board(support::MIDDLEGAME);
    let m = generate_legal(&b).iter().next().expect("a move");
    let mut kept = Vec::new();
    for (bound, name) in [(Bound::Lower, "lower"), (Bound::Exact, "exact")] {
        let tt = table();
        tt.store(b.key(), m, 50, 12, Bound::Lower, false);
        tt.store(b.key(), m, 40, 3, bound, false);
        let hit = tt.probe(b.key()).expect("an entry");
        println!("REPLACE a depth-12 lower bound, then a depth-3 {name} store: the table holds depth {} {:?}", hit.depth, hit.bound);
        kept.push((name, hit.depth));
    }
    assert_eq!(kept, [("lower", 12), ("exact", 12)]);
}

/// One node at ply one with the window given, on the table given.
fn ask(tt: &Table, fen: &str, depth: u32, alpha: Score, beta: Score) -> Score {
    let stop = AtomicBool::new(false);
    let mut search = support::search(Limits::depth(depth.max(1)), &stop, tt);
    search.node_window(&mut position(fen), depth, 1, alpha, beta)
}

/// Each position's value is the game's: mate on the hundredth half-move is mate, any other
/// position there is drawn, and at the ninety-ninth a move that neither mates nor resets the count
/// draws. Asked at depths 0 to 3, open and null windows either side of the draw, with a cold table
/// and with one that searched the placement at clock 0 first.
#[test]
fn the_fifty_move_boundary_matrix() {
    // (name, FEN, the value at ply one, the shallowest depth that can see it)
    let cases: [(&str, &str, Score, u32); 7] = [
        ("mated at 100", "7k/6Q1/6K1/8/8/8/8/8 b - - 100 60", mated_in(1), 0),
        ("stalemate at 100", "7k/5Q2/6K1/8/8/8/8/8 b - - 100 60", DRAW, 0),
        ("a queen up at 100", "7k/8/8/8/8/3Q4/8/K7 w - - 100 60", DRAW, 0),
        ("mate in one at 99", "7k/8/6K1/8/8/8/Q7/8 w - - 99 60", mate_in(2), 1),
        ("a queen up at 99", "7k/8/8/8/8/3Q4/8/K7 w - - 99 60", DRAW, 0),
        ("a queen down at 99", "7k/8/8/8/8/3Q4/8/K7 b - - 99 60", DRAW, 0),
        ("a queen and a pawn move up at 99", "7k/8/8/8/8/3Q4/P7/K7 w - - 99 60", DRAW + 1, 0),
    ];
    let mut wrong = Vec::new();
    let mut asked = 0;
    for (name, fen, value, shallowest) in cases {
        let at_zero = {
            let mut fields: Vec<&str> = fen.split(' ').collect();
            fields[4] = "0";
            fields.join(" ")
        };
        for warm in [false, true] {
            for depth in shallowest..=3 {
                let tt = table();
                if warm {
                    let _ = ask(&tt, &at_zero, 4, -INFINITE, INFINITE);
                }
                let mut seen = Vec::new();
                // The last case's value is a lower bound only: winning, by an amount the evaluation sets.
                let exact = !name.contains("pawn");
                if exact {
                    let open = ask(&tt, fen, depth, -INFINITE, INFINITE);
                    seen.push(format!("open {open}"));
                    asked += 1;
                    if open != value {
                        wrong.push(format!("{name}, depth {depth}, warm {warm}: open window {open}, the value {value}"));
                    }
                }
                for alpha in [DRAW - 1, DRAW] {
                    let tt2;
                    let tt = if warm {
                        &tt
                    } else {
                        tt2 = table();
                        &tt2
                    };
                    let got = ask(tt, fen, depth, alpha, alpha + 1);
                    seen.push(format!("({alpha}, {}) {got}", alpha + 1));
                    asked += 1;
                    let high = value > alpha;
                    if high != (got > alpha) {
                        wrong.push(format!(
                            "{name}, depth {depth}, warm {warm}: ({alpha}, {}) returned {got}, the value {value}",
                            alpha + 1
                        ));
                    }
                }
                println!("BOUNDARY {name}, depth {depth}, warm {warm}: {}", seen.join(", "));
            }
        }
    }
    println!("BOUNDARY {asked} questions, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{wrong:#?}");
}
