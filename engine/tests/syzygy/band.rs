// SPDX-License-Identifier: GPL-3.0-or-later

//! The two options, an unreadable path, and the score band no search rule may read as a mate.

use cadence_core::MAX_PLY;
use cadence_engine::corrhist::MAX_CORRECTION;
use cadence_engine::score::{
    MAX_EVAL, TB_WIN, TB_WIN_IN_MAX_PLY, from_tt, is_decisive, is_mate, mate_in, mated_in,
    tb_loss_in, tb_win_in, to_tt,
};
use cadence_engine::search::{futile_node, probcut_bound};
use cadence_engine::tune::Tunables;

use crate::support::Engine;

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
    assert!(!is_decisive(MAX_EVAL + MAX_CORRECTION));
}

/// Futility and the probe cut would fire at a tablebase bound if it were read as an evaluation.
#[test]
fn a_tablebase_bound_refuses_the_margins() {
    for ply in 1..8 {
        for depth in 1..4 {
            assert!(
                !futile_node(&Tunables::DEFAULT, Some(0), depth, tb_win_in(ply)),
                "depth {depth}"
            );
        }
        for depth in 5..12 {
            for beta in [tb_win_in(ply), tb_loss_in(ply)] {
                assert!(
                    probcut_bound(&Tunables::DEFAULT, Some(0), depth, beta - 1, beta).is_none(),
                    "{beta}"
                );
            }
        }
    }
}

/// The rules that keep a margin or a learner off the decided scale read `is_decisive`; `is_mate`
/// is left to spelling a mate, `go mate` and datagen.
#[test]
fn no_search_rule_reads_the_mate_scale_alone() {
    for (name, source) in [
        ("search.rs", include_str!("../../src/search.rs")),
        ("node.rs", include_str!("../../src/search/node.rs")),
        ("pruning.rs", include_str!("../../src/search/pruning.rs")),
        ("root.rs", include_str!("../../src/search/root.rs")),
        ("counters.rs", include_str!("../../src/search/counters.rs")),
        ("quiesce.rs", include_str!("../../src/search/quiesce.rs")),
        ("depth.rs", include_str!("../../src/search/depth.rs")),
    ] {
        assert!(!source.contains("is_mate("), "{name}");
    }
}
