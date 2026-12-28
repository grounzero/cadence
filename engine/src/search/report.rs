// SPDX-License-Identifier: GPL-3.0-or-later

//! What the search prints. Only `keep_line` is read back by the search.

use std::io::Write;

use cadence_core::{Move, MoveList, generate_legal, to_uci};

use super::{CURRMOVE_AFTER_MS, RootLine, Search};
use crate::position::Position;
use crate::score::{self, Score};

impl<S: crate::search::Settings> Search<'_, S> {
    /// Prints nothing and reads no clock under a depth or node limit, so that such a search behaves
    /// the same every time.
    pub(super) fn name_current(
        &self,
        m: Move,
        number: usize,
        legal: &MoveList,
        out: &mut dyn Write,
    ) {
        if self.clock.budget.is_none() && !self.limits.infinite {
            return;
        }
        if self.elapsed_ms() < CURRMOVE_AFTER_MS {
            return;
        }
        // A strength level searches more lines than it shows, and naming the moves of them all can
        // be more than a slow GUI reads in time.
        if self.run.lines.len() >= self.shown {
            return;
        }
        // Without a depth, so that a program collecting lines that start with `info depth` does not
        // pick these up.
        let _ = writeln!(
            out,
            "info currmove {} currmovenumber {number}",
            to_uci(m, legal, self.chess960)
        );
        let _ = out.flush();
    }

    /// Call this before the root is searched again, which overwrites the line in the table.
    pub(super) fn keep_line(&mut self, mv: Move, score: Score) {
        let pv = self.table.line(0).to_vec();
        self.run.lines.push(RootLine { mv, score, pv });
    }

    /// Rating lists expect no `multipv` when there is only one line.
    pub(super) fn report(&self, board: &mut Position, number: usize, out: &mut dyn Write) {
        self.write_line(board, &self.run.lines[number - 1], number, out);
    }

    /// Call after `choose`, which picks the move played. If that is not the first line's move, its
    /// line is printed last, because a GUI takes the last one it reads as the move chosen.
    pub(super) fn report_level(&self, board: &mut Position, out: &mut dyn Write) {
        let legal = generate_legal(board);
        for (i, line) in self.run.accepted.iter().enumerate() {
            let _ = writeln!(
                out,
                "info string candidate {} {} score {}",
                i + 1,
                to_uci(line.mv, &legal, self.chess960),
                score::uci(self.shown_score(line.score))
            );
        }
        let first = self.run.accepted.first().map(|line| line.mv);
        if first != Some(self.run.best)
            && let Some(played) = self
                .run
                .accepted
                .iter()
                .find(|line| line.mv == self.run.best)
        {
            self.write_line(board, played, 1, out);
        }
        let _ = out.flush();
    }

    fn shown_score(&self, score: Score) -> Score {
        self.root_rank.map_or(score, |rank| rank.reported(score))
    }

    fn write_line(
        &self,
        board: &mut Position,
        reported: &RootLine,
        number: usize,
        out: &mut dyn Write,
    ) {
        let ms = self.reported_ms();
        let nps = self.reported_nodes() * 1000 / ms.max(1);
        let numbered = if self.shown > 1 {
            format!(" multipv {number}")
        } else {
            String::new()
        };
        // Printed only when tablebases are loaded, so that without them the output stays as
        // programs expect it.
        let tbhits = self
            .tables
            .map_or(String::new(), |tables| format!(" tbhits {}", tables.hits()));
        let mut line = format!(
            "info depth {} seldepth {}{numbered} score {} nodes {} nps {nps} hashfull {}{tbhits} time {ms} pv",
            self.run.completed_depth,
            self.run.seldepth,
            score::uci(self.shown_score(reported.score)),
            self.reported_nodes(),
            self.tt.hashfull()
        );
        let mut made = 0;
        for &m in &reported.pv {
            let legal = generate_legal(board);
            if !legal.contains(m) {
                break;
            }
            line.push(' ');
            line.push_str(&to_uci(m, &legal, self.chess960));
            board.make_move(m);
            made += 1;
        }
        for &m in reported.pv[..made].iter().rev() {
            board.unmake_move(m);
        }
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use crate::level::LADDER;
    use crate::score::DRAW;
    use crate::search::{CURRMOVE_AFTER_MS, Search};
    use crate::time::Budget;
    use crate::transposition_table::Table;
    use cadence_core::position::Board;
    use cadence_core::{START_FEN, generate_legal};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    #[test]
    fn root_moves_are_named_only_for_the_lines_a_gui_is_shown() {
        let board = Board::from_fen(START_FEN).expect("the start position");
        let legal = generate_legal(&board);
        let moves = legal.as_slice();
        let level = Some(LADDER[0].policy);
        for (shown, level, finished, named) in [
            (1, None, 0, true),
            (3, None, 2, true),
            (1, level, 0, true),
            (1, level, 1, false),
            (1, level, 7, false),
        ] {
            let stop = AtomicBool::new(false);
            let table = Table::new(1).expect("a one mebibyte table");
            let mut search = Search::new(&stop, &table);
            search.set_lines(shown, level);
            search.clock.budget = Some(Budget {
                soft: u64::MAX,
                hard: u64::MAX,
            });
            search.clock.start = Instant::now()
                .checked_sub(Duration::from_millis(CURRMOVE_AFTER_MS))
                .expect("a clock that has run for a second");
            for &m in &moves[..finished] {
                search.keep_line(m, DRAW);
            }
            let mut out = Vec::new();
            search.name_current(moves[finished], finished + 1, &legal, &mut out);
            assert_eq!(
                !out.is_empty(),
                named,
                "{shown} shown, level {level:?}, {finished} finished"
            );
        }
    }
}
