// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{generate_legal, to_uci};

use crate::bench::positions;
use crate::position::Position;
use crate::search::{Limits, Search};
use crate::tt::Table;

/// Node limits that stop the bench positions' searches inside an iteration, after one completed.
const NODES: [u64; 4] = [2_000, 5_000, 12_000, 30_000];

/// The last `info depth` line's first `pv` move, and whether the line marks its score a lower
/// bound.
fn last_line(out: &[u8]) -> Option<(String, bool)> {
    let text = String::from_utf8_lossy(out);
    let line = text.lines().rev().find(|l| l.starts_with("info depth "))?;
    let first = line.split(" pv ").nth(1)?.split_whitespace().next()?;
    Some((first.to_string(), line.contains(" lowerbound ")))
}

/// A stop plays a later root move that beat the completed iteration's move in the iteration it cut
/// short, with that move's line, reported last as a lower bound; otherwise the completed
/// iteration's move. The score stays the completed iteration's either way.
#[test]
fn a_stop_plays_a_later_root_move_that_beat_the_first() {
    let tt = Table::new(16).expect("a table");
    let (mut later_played, mut wrong) = (0, Vec::new());
    for fen in positions() {
        for nodes in NODES {
            tt.clear();
            let stop = AtomicBool::new(false);
            let mut search = Search::new(&stop, &tt);
            search.set_limits(Limits {
                nodes: Some(nodes),
                ..Limits::default()
            });
            let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
            let mut out = Vec::new();
            let best = search.run(&mut board, &mut out);
            let Some(&(completed, score)) = search.run.roots.last() else {
                continue;
            };
            if !search.run.aborted {
                continue;
            }
            // The root's row holds the last move to raise alpha in the iteration the stop cut
            // short, which searched the completed iteration's move first.
            let row = search.table.line(0).to_vec();
            let later = row.first().is_some_and(|&m| m != completed);
            let want = if later { row[0] } else { completed };
            let reported = last_line(&out);
            let spelled = reported.as_ref().map(|(first, _)| first.clone());
            let marked = reported.is_some_and(|(_, bound)| bound);
            let named = spelled == Some(to_uci(best, &generate_legal(&board), false));
            let pv_held = !later || search.pv() == row.as_slice();
            if best != want
                || search.score() != score
                || !pv_held
                || !named
                || marked != later
                || search.pv().first() != Some(&best)
            {
                wrong.push(format!(
                    "{fen}, {nodes} nodes: played {best:?} with pv {:?} and score {}, wanted \
                     {want:?} with score {score}; last line {spelled:?}, lower bound {marked}",
                    search.pv(),
                    search.score()
                ));
            }
            later_played += usize::from(later);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        later_played > 0,
        "no stop came after a later root move beat the first"
    );
}
