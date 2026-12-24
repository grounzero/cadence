// SPDX-License-Identifier: GPL-3.0-or-later

//! The net's switch: what `EvalFile` loads and refuses, that `Use NNUE` alone decides which
//! evaluation scores, and that a search leaves the accumulators at the root it found. Each holds
//! whether or not the build ships a net, so shipping one changes the file and none of these.

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use cadence_core::features::NUM_INPUTS;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{Move, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::score::{self, MAX_EVAL};
use cadence_engine::search::Limits;
use cadence_nnue::net::{EMBEDDED, Inputs};
use cadence_nnue::{
    AccumulatorStack, AnyNetwork, HIDDEN, Layout, Network, Outputs, Provenance, WIDE, WIDER,
    output_bucket,
};
use support::Engine;

const FEN: &str = "r1bqkbnr/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3";

/// Whether this build ships a net its loader takes, which turns `Use NNUE` on from the start.
fn ships() -> bool {
    matches!(AnyNetwork::shipped(EMBEDDED), Some(Ok(_)))
}

fn net_file(name: &str, bytes: &[u8]) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("cadence-nnue-{name}-{}.cdnn", std::process::id()));
    std::fs::write(&path, bytes).expect("write the net file");
    path
}

/// Everything on an iteration line but the two wall-clock readings.
fn searched(out: &[String]) -> Vec<String> {
    out.iter()
        .filter(|l| l.starts_with("info depth "))
        .map(|l| {
            let t: Vec<&str> = l.split_whitespace().collect();
            let clocked = |i: usize| {
                ["nps", "time"].contains(&t[i]) || (i > 0 && ["nps", "time"].contains(&t[i - 1]))
            };
            (0..t.len())
                .filter(|&i| !clocked(i))
                .map(|i| t[i])
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

#[test]
fn uci_declares_the_net_options() {
    let out = support::talk("uci\nquit\n");
    let use_nnue = format!("option name Use NNUE type check default {}", ships());
    assert!(out.lines().any(|l| l == use_nnue), "{out}");
    assert!(
        out.lines()
            .any(|l| l == "option name EvalFile type string default <empty>"),
        "{out}"
    );
}

/// A loaded net scores nothing while `Use NNUE` is off; on, it changes the search and repeats it
/// exactly.
#[test]
fn the_net_scores_only_while_use_nnue_is_on() {
    let file = net_file(
        "switch",
        &Network::seeded(7, Provenance::SelfPlay).to_bytes(),
    );
    let load = format!("setoption name EvalFile value {}", file.display());
    let position = format!("position fen {FEN}");
    let go = "go depth 6";
    let handcrafted = searched(&Engine::go(&[OFF, &position], go));
    let loaded_off = searched(&Engine::go(&[&load, OFF, &position], go));
    let with_net = searched(&Engine::go(&[&load, ON, &position], go));
    let again = searched(&Engine::go(&[ON, &load, &position], go));
    let _ = std::fs::remove_file(file);
    assert_eq!(handcrafted.len(), 6);
    assert_eq!(loaded_off, handcrafted);
    assert_ne!(with_net, handcrafted);
    assert_eq!(with_net, again);
}

/// Each load is reported, a file the loader refuses is named with the reason and leaves the net
/// the build ships, or none, and a search asked for a net it does not have says so.
#[test]
fn a_net_file_is_reported_loaded_or_refused() {
    let external = Provenance::External("lichess-big3-resolved".to_string());
    let good = net_file("good", &Network::seeded(7, external).to_bytes());
    let mut bytes = Network::seeded(7, Provenance::SelfPlay).to_bytes();
    let whole = bytes.len();
    bytes.pop();
    let short = net_file("short", &bytes);
    let mut e = Engine::spawn();
    e.send(&format!("setoption name EvalFile value {}", good.display()));
    let said = e.sync();
    let loaded = format!(
        "info string EvalFile: {} loaded, provenance lichess-big3-resolved, trainer {}",
        good.display(),
        "0".repeat(40)
    );
    assert!(said.contains(&loaded), "{said:?}");
    e.send(&format!(
        "setoption name EvalFile value {}",
        short.display()
    ));
    let said = e.sync();
    let refused = format!(
        "info string EvalFile: {}: {} bytes where a net is {whole}",
        short.display(),
        whole - 1
    );
    assert!(said.contains(&refused), "{said:?}");
    e.send(ON);
    e.send("go depth 2");
    let lines = e.read_until("bestmove ");
    let none = lines
        .iter()
        .any(|l| l.starts_with("info string Use NNUE is on and no net is loaded"));
    assert_eq!(none, !ships(), "{lines:?}");
    e.quit();
    let _ = std::fs::remove_file(good);
    let _ = std::fs::remove_file(short);
}

/// With no option set a search scores with the net the build ships, and with the handcrafted
/// evaluation where it ships none.
#[test]
fn a_search_with_no_option_set_scores_as_the_build_ships() {
    let position = format!("position fen {FEN}");
    let go = "go depth 6";
    let unset = searched(&Engine::go(&[&position], go));
    let handcrafted = searched(&Engine::go(&[OFF, &position], go));
    assert_eq!(unset.len(), 6);
    assert_eq!(unset == handcrafted, !ships());
}

/// Each helper thread scores from accumulators of its own, so a net search on three threads
/// finishes with a move.
#[test]
fn helper_threads_search_with_the_net() {
    let file = net_file(
        "threads",
        &Network::seeded(9, Provenance::SelfPlay).to_bytes(),
    );
    let load = format!("setoption name EvalFile value {}", file.display());
    let position = format!("position fen {FEN}");
    let (_, lines) = Engine::go_within(
        &[
            &load,
            "setoption name Use NNUE value true",
            "setoption name Threads value 3",
            &position,
        ],
        "go depth 8",
        Duration::from_secs(120),
    );
    let _ = std::fs::remove_file(file);
    let last = lines.last().expect("a bestmove line");
    assert!(
        last.starts_with("bestmove ") && last != "bestmove 0000",
        "{lines:?}"
    );
}

/// A search walks the accumulators down and back, so it leaves them at the root, scoring it as a
/// fresh refresh does; the node limit stops some mid-tree, so the abort path unwinds too.
#[test]
fn a_search_leaves_the_accumulators_at_the_root() {
    let net = Arc::new(Network::seeded(11, Provenance::SelfPlay));
    for fen in support::corpus_fens().iter().take(16) {
        let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        let fresh = Position::with_net(board.duplicate(), Arc::clone(&net)).net_eval();
        let mut pos = Position::with_net(board, Arc::clone(&net));
        let stop = AtomicBool::new(false);
        let tt = support::table();
        let limits = Limits {
            depth: Some(6),
            nodes: Some(200_000),
            ..Limits::default()
        };
        let mut search = support::search(limits, &stop, &tt);
        let _ = search.run(&mut pos, &mut std::io::sink());
        assert_eq!(pos.net_ply(), Some(0), "{fen}");
        assert_eq!(pos.net_eval(), fresh, "{fen}");
    }
}

/// A wide net loads through `EvalFile` by the width its header names, is reported as any net is, and
/// scores a search on three threads that differs from the narrow net's and repeats exactly.
#[test]
fn a_wide_net_loads_and_scores_a_search() {
    let wide = net_file(
        "wide",
        &Network::<WIDE>::generate(7, Provenance::SelfPlay).to_bytes(),
    );
    let narrow = net_file(
        "narrow",
        &Network::seeded(7, Provenance::SelfPlay).to_bytes(),
    );
    let load = |file: &PathBuf| format!("setoption name EvalFile value {}", file.display());
    let (load_wide, load_narrow) = (load(&wide), load(&narrow));
    let position = format!("position fen {FEN}");
    let mut e = Engine::spawn();
    e.send(&load_wide);
    let said = e.sync();
    let loaded = format!(
        "info string EvalFile: {} loaded, provenance self-play, trainer {}",
        wide.display(),
        "0".repeat(40)
    );
    assert!(said.contains(&loaded), "{said:?}");
    e.quit();
    let go = "go depth 6";
    let with_wide = searched(&Engine::go(&[&load_wide, ON, &position], go));
    let again = searched(&Engine::go(&[ON, &load_wide, &position], go));
    let with_narrow = searched(&Engine::go(&[&load_narrow, ON, &position], go));
    let (_, lines) = Engine::go_within(
        &[&load_wide, ON, "setoption name Threads value 3", &position],
        "go depth 8",
        Duration::from_secs(120),
    );
    let _ = std::fs::remove_file(wide);
    let _ = std::fs::remove_file(narrow);
    assert_eq!(with_wide.len(), 6);
    assert_eq!(with_wide, again);
    assert_ne!(with_wide, with_narrow);
    let last = lines.last().expect("a bestmove line");
    assert!(
        last.starts_with("bestmove ") && last != "bestmove 0000",
        "{lines:?}"
    );
}

/// A wide net's search leaves its accumulators at the root as a narrow net's does.
#[test]
fn a_wide_search_leaves_the_accumulators_at_the_root() {
    let net = Arc::new(Network::<WIDE>::generate(11, Provenance::SelfPlay));
    for fen in support::corpus_fens().iter().take(8) {
        let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        let fresh = Position::with_net(board.duplicate(), Arc::clone(&net)).net_eval();
        let mut pos = Position::with_net(board, Arc::clone(&net));
        let stop = AtomicBool::new(false);
        let tt = support::table();
        let limits = Limits {
            depth: Some(6),
            nodes: Some(200_000),
            ..Limits::default()
        };
        let mut search = support::search(limits, &stop, &tt);
        let _ = search.run(&mut pos, &mut std::io::sink());
        assert_eq!(pos.net_ply(), Some(0), "{fen}");
        assert_eq!(pos.net_eval(), fresh, "{fen}");
    }
}

/// Positions a walk starts from, spread over the corpus so castling in both forms is among them.
const WALK_STARTS: usize = 16;
const WALK_STEPS: usize = 300;
/// Well inside the accumulator stack and the board's own.
const WALK_DEPTH: usize = 40;

/// A seeded walk of moves, null moves and unmakes from `fen`, each step's net score held to a
/// fresh refresh of the board it reached, so an update that drifts is named by step and depth.
fn walk(net: &(impl Into<AnyNetwork> + Clone), label: &str, fen: &str, rng: &mut Rng) {
    let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    let mut pos = Position::with_net(board, net.clone());
    let mut path: Vec<Option<Move>> = Vec::new();
    for step in 0..WALK_STEPS {
        let fresh = Position::with_net(pos.board().duplicate(), net.clone()).net_eval();
        let at = format!("{label}, {fen}, step {step}, {} plies down", path.len());
        assert_eq!(pos.net_eval(), fresh, "{at}");
        assert_eq!(pos.net_ply(), Some(path.len()), "{at}");
        let moves = generate_legal(pos.board());
        if moves.is_empty() || path.len() == WALK_DEPTH || rng.below(6) == 0 {
            match path.pop() {
                Some(Some(m)) => pos.unmake_move(m),
                Some(None) => pos.unmake_null_move(),
                None => {}
            }
        } else if rng.below(5) == 0 && !pos.board().in_check() && path.last() != Some(&None) {
            pos.make_null_move();
            path.push(None);
        } else {
            let m = moves.as_slice()[rng.below(moves.len())];
            let _ = pos.make_move(m);
            path.push(Some(m));
        }
    }
    while let Some(step) = path.pop() {
        match step {
            Some(m) => pos.unmake_move(m),
            None => pos.unmake_null_move(),
        }
    }
    let fresh = Position::with_net(pos.board().duplicate(), net.clone()).net_eval();
    assert_eq!(pos.net_ply(), Some(0), "{label}, {fen}");
    assert_eq!(pos.net_eval(), fresh, "{label}, {fen}, back at the root");
}

/// The accumulators inside a netted position, under every input layout and at both widths. A
/// search checks them only at the root it returns to, and this checks them at every ply between.
#[test]
fn the_accumulators_follow_a_walk_of_moves_null_moves_and_unmakes() {
    let fens = support::corpus_fens();
    let stride = (fens.len() / WALK_STARTS).max(1);
    let mut rng = Rng::new(0x77a1_6b0f);
    let narrow = Arc::new(Network::seeded(11, Provenance::SelfPlay));
    let wide = [Inputs::Plain, Inputs::Mirrored, Inputs::Bucketed].map(|inputs| {
        Arc::new(Network::<WIDE>::generate_as(
            11,
            inputs,
            Provenance::SelfPlay,
        ))
    });
    for fen in fens.iter().step_by(stride).take(WALK_STARTS) {
        walk(&narrow, "narrow", fen, &mut rng);
        for net in &wide {
            walk(net, &format!("wide {:?}", net.inputs()), fen, &mut rng);
        }
    }
}

/// Every lane at the activation's ceiling and every output weight `weight`: the load check passes
/// it, and it scores far past the evaluation's range.
fn extreme(weight: i16) -> Network {
    let words: Vec<i16> = std::iter::repeat_n(0, NUM_INPUTS * HIDDEN)
        .chain(std::iter::repeat_n(255, HIDDEN))
        .chain(std::iter::repeat_n(weight, 2 * HIDDEN))
        .chain([0])
        .collect();
    let payload: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    Network::from_payload(&payload, Provenance::SelfPlay, &"0".repeat(40), [0; 32])
        .expect("the load check passes it")
}

/// A net scoring far past the evaluation's range is held strictly inside it, as the handcrafted
/// evaluation is, so no net score reaches a mate or a tablebase score.
#[test]
fn an_extreme_net_is_held_strictly_inside_the_evaluation_range() {
    for weight in [64, -64] {
        let net = Arc::new(extreme(weight));
        let board = Board::from_fen(FEN).expect("a position");
        let stack = AccumulatorStack::new(&net, &board);
        let raw = net.evaluate(stack.current(), board.side_to_move(), 0);
        let held = Position::with_net(board, Arc::clone(&net)).net_eval();
        assert!(raw.abs() > score::value(MAX_EVAL), "the plant scores {raw}");
        let held = held.expect("the net scores");
        assert!(held > -MAX_EVAL && held < MAX_EVAL, "held at {held}");
    }
}

/// Deep enough that the first search's table changes the second search's tree when it survives.
const SWITCH_GO: &str = "go depth 7";
const ONE_THREAD: &str = "setoption name Threads value 1";
const ON: &str = "setoption name Use NNUE value true";
const OFF: &str = "setoption name Use NNUE value false";

/// Every iteration line but its clock, node counts included, and the `bestmove` line.
fn outcome(lines: &[String]) -> (Vec<String>, String) {
    (searched(lines), lines.last().cloned().unwrap_or_default())
}

/// `setup`, a search, `switch`, then the same search again, in one session on one thread.
fn after_switch(setup: &[&str], switch: &[&str]) -> (Vec<String>, String) {
    let position = format!("position fen {FEN}");
    let mut e = Engine::spawn();
    e.send(ONE_THREAD);
    for line in setup {
        e.send(line);
    }
    e.send(&position);
    e.send(SWITCH_GO);
    let _ = e.read_until("bestmove ");
    for line in switch {
        e.send(line);
    }
    e.send(&position);
    e.send(SWITCH_GO);
    let lines = e.read_until("bestmove ");
    e.quit();
    outcome(&lines)
}

/// The same search from an empty table, with `setup` choosing the evaluator.
fn fresh(setup: &[&str]) -> (Vec<String>, String) {
    let position = format!("position fen {FEN}");
    let mut lines = vec![ONE_THREAD];
    lines.extend_from_slice(setup);
    lines.push(&position);
    outcome(&Engine::go(&lines, SWITCH_GO))
}

/// The table holds scores and static evaluations, so turning the net on or off must leave none of
/// the other evaluator's; a debug build also fails on a stored evaluation the board does not give.
#[test]
fn toggling_use_nnue_searches_as_a_fresh_table_does() {
    let file = net_file(
        "toggle",
        &Network::seeded(7, Provenance::SelfPlay).to_bytes(),
    );
    let load = format!("setoption name EvalFile value {}", file.display());
    let to_net = after_switch(&[&load, OFF], &[ON]);
    let to_handcrafted = after_switch(&[&load, ON], &[OFF]);
    let fresh_net = fresh(&[&load, ON]);
    let fresh_handcrafted = fresh(&[OFF]);
    let _ = std::fs::remove_file(file);
    assert_eq!(to_net.0.len(), 7);
    assert_eq!(to_net, fresh_net, "handcrafted, then the net");
    assert_eq!(
        to_handcrafted, fresh_handcrafted,
        "the net, then handcrafted"
    );
}

/// Another net scores the same positions differently, so loading one empties the table too, and so
/// does emptying `EvalFile`, which returns to the net the build ships or to none.
#[test]
fn replacing_the_net_searches_as_a_fresh_table_does() {
    let a = net_file(
        "replace-a",
        &Network::seeded(7, Provenance::SelfPlay).to_bytes(),
    );
    let b = net_file(
        "replace-b",
        &Network::seeded(8, Provenance::SelfPlay).to_bytes(),
    );
    let load_a = format!("setoption name EvalFile value {}", a.display());
    let load_b = format!("setoption name EvalFile value {}", b.display());
    let switched = after_switch(&[&load_a, ON], &[&load_b]);
    let fresh_b = fresh(&[&load_b, ON]);
    let emptied = after_switch(&[&load_a, ON], &["setoption name EvalFile value <empty>"]);
    let fresh_shipped = fresh(&[ON]);
    let _ = std::fs::remove_file(a);
    let _ = std::fs::remove_file(b);
    assert_eq!(switched.0.len(), 7);
    assert_eq!(switched, fresh_b, "net a, then net b");
    assert_eq!(emptied, fresh_shipped, "net a, then the shipped net");
}

/// A path that is not a regular file is refused at once: a named pipe nothing writes to would hold
/// the read forever, and a device has no size to check.
#[cfg(unix)]
#[test]
fn eval_file_refuses_a_path_that_is_not_a_regular_file() {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fifo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder for the pipe");
    let fifo = dir.join("net.fifo");
    let _ = std::fs::remove_file(&fifo);
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo: {made:?}");
    for path in [fifo.to_string_lossy().into_owned(), "/dev/null".to_string()] {
        let asked = path.clone();
        let lines = Engine::within(Duration::from_secs(20), move || {
            let mut e = Engine::spawn();
            e.send(&format!("setoption name EvalFile value {asked}"));
            let lines = e.sync();
            e.quit();
            lines
        });
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("info string EvalFile") && l.contains("not a regular file")),
            "{path}: {lines:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A net of output layers by pieces is scored at the layer the board's piece count picks, as the
/// net's own evaluation gives it there.
#[test]
fn a_position_reads_the_output_layer_its_pieces_pick() {
    let layout = Layout {
        inputs: Inputs::Bucketed,
        outputs: Outputs::ByPieces,
    };
    let net = Network::<WIDER>::generate_shaped(0x0b0c, layout, Provenance::SelfPlay);
    let net = Arc::new(net);
    for fen in [FEN, "8/5pk1/4p3/8/3P4/8/5PK1/8 w - - 0 40"] {
        let board = Board::from_fen(fen).expect("a position");
        let bucket = output_bucket(board.occupied().count());
        let stack = AccumulatorStack::new(&net, &board);
        let raw = net.evaluate(stack.current(), board.side_to_move(), bucket);
        let held = Position::with_net(board, Arc::clone(&net)).net_eval();
        assert_eq!(held, Some(score::evaluation(raw)), "{fen}");
    }
}
