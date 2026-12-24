// SPDX-License-Identifier: GPL-3.0-or-later

//! The two options, an unreadable path, and the score band no search rule may read as a mate.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use cadence_core::MAX_PLY;
use cadence_engine::correction_history::MAX_CORRECTION;
use cadence_engine::eval::evaluate;
use cadence_engine::score::{
    self, MAX_EVAL, TB_WIN, TB_WIN_IN_MAX_PLY, from_tt, is_decisive, is_mate, mate_in, mated_in,
    points, tb_loss_in, tb_win_in, to_tt,
};
use cadence_engine::search::{Limits, futile_node, futility_margin, probcut_bound};
use cadence_engine::syzygy::Wdl;
use cadence_engine::tune::Tunables;

use super::{fixture_set, loaded};
use crate::support::{self, Engine, board, table};

#[test]
fn uci_declares_the_two_options() {
    let mut e = Engine::spawn();
    e.send("uci");
    let lines = e.read_until("uciok");
    assert!(lines.contains(&"option name SyzygyPath type string default <empty>".to_string()));
    assert!(
        lines.contains(&"option name SyzygyProbeLimit type spin default 7 min 0 max 7".to_string())
    );
    e.quit();
}

/// A directory that cannot be read is named and probes nothing; the session goes on.
#[test]
fn a_path_that_cannot_be_read_is_named_and_probes_nothing() {
    let mut e = Engine::spawn();
    e.send("setoption name SyzygyPath value /no/such/directory/for/cadence");
    let said = e.sync();
    assert!(
        said.iter()
            .any(|l| l.starts_with("info string SyzygyPath: /no/such/directory/for/cadence:")),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|l| l == "info string SyzygyPath: 0 table files, probing up to 0 pieces"),
        "{said:?}"
    );
    e.send("position fen 8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1");
    e.send("go depth 3");
    let lines = e.read_until("bestmove ");
    assert!(lines.iter().all(|l| !l.contains("tbhits")), "{lines:?}");
    e.quit();
}

/// Every tablebase win sits above every evaluation and below every mate, and the table keeps it
/// relative to the node it was found at.
#[test]
fn the_band_lies_between_the_evaluations_and_the_mates() {
    assert!(tb_win_in(0) < mate_in(MAX_PLY));
    assert_eq!(tb_win_in(MAX_PLY), TB_WIN_IN_MAX_PLY);
    for ply in 0..=MAX_PLY {
        for score in [tb_win_in(ply), tb_loss_in(ply)] {
            assert!(is_decisive(score) && !is_mate(score), "{score}");
            assert_eq!(from_tt(to_tt(score, ply), ply), score);
        }
        assert_eq!(from_tt(to_tt(tb_win_in(ply), ply), 0), TB_WIN);
        assert!(is_decisive(mate_in(ply)) && is_decisive(mated_in(ply)));
    }
    assert!(!is_decisive(score::raised_by(MAX_EVAL, MAX_CORRECTION)));
}

/// Futility and the probe cut would fire at a tablebase bound if it were read as an evaluation.
#[test]
fn a_tablebase_bound_refuses_the_margins() {
    for ply in 1..8 {
        for depth in 1..4 {
            assert!(
                !futile_node(&Tunables::DEFAULT, Some(points(0)), depth, tb_win_in(ply)),
                "depth {depth}"
            );
        }
        for depth in 5..12 {
            for beta in [tb_win_in(ply), tb_loss_in(ply)] {
                assert!(
                    probcut_bound(
                        &Tunables::DEFAULT,
                        Some(points(0)),
                        depth,
                        score::below(beta),
                        beta
                    )
                    .is_none(),
                    "{beta}"
                );
            }
        }
    }
}

/// Kxd5, searched first, leaves a rook ending the table scores lost, and each quiet king move keeps
/// the knight on the board, where no table answers. None is skipped while every move searched loses
/// to a table, so the node returns an evaluation and not the table's loss.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn no_quiet_move_is_skipped_while_every_move_searched_loses_to_a_table() {
    let only = fixture_set("lost");
    let tables = loaded(&only.display().to_string());
    assert_eq!(
        tables.probe_wdl(&board("7r/8/8/3K4/8/8/8/k7 b - - 0 1")),
        Some(Wdl::Win)
    );
    // At clock one the node itself is not probed; the capture's child, at clock zero, is.
    let fen = "7r/8/8/3n4/4K3/8/8/k7 w - - 1 1";
    let alpha = score::raised_by(evaluate(&board(fen)), futility_margin(&Tunables::HCE, 2));
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(2), &stop, &tt);
    search.set_tables(&tables, false);
    let value = search.node_window(
        &mut support::position(fen),
        2,
        1,
        alpha,
        score::above(alpha),
    );
    assert!(search.futility_nodes() > 0, "the margin admitted no node");
    assert!(
        search.futility_skipped() > 0,
        "the rule was not live: nothing was skipped"
    );
    assert!(
        !is_decisive(value),
        "the node returned {value}, the table's loss"
    );
    let _ = std::fs::remove_dir_all(only);
}

/// Every Rust file under `dir`, its subdirectories included, as its path and text.
fn sources(dir: &Path, found: &mut Vec<(PathBuf, String)>) {
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            found.push((path, text));
        }
    }
}

/// The rules that keep a margin or a learner off the decided scale read `is_decisive`; `is_mate`
/// is left to spelling a mate, `go mate` and datagen. Every file of the search is read, so a rule
/// in a new one is held too.
#[test]
fn no_search_rule_reads_the_mate_scale_alone() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let text = std::fs::read_to_string(src.join("search.rs")).expect("the search");
    let mut found = vec![(src.join("search.rs"), text)];
    sources(&src.join("search"), &mut found);
    assert!(found.len() >= 20, "only {} files read", found.len());
    for (path, source) in found {
        assert!(!source.contains("is_mate("), "{}", path.display());
    }
}
