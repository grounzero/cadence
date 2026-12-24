// SPDX-License-Identifier: GPL-3.0-or-later

//! Measures what the neural network costs on this machine at each width: the time to update its
//! accumulator, the running sums that each move changes, the time to evaluate, and the share of a
//! node that both take.

mod support;

use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{DirtyPieces, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::search::Limits;
use cadence_nnue::net::HEADER_LEN;
use cadence_nnue::{Accumulator, AnyNetwork, HIDDEN, Network, Provenance, WIDE, WIDER};

/// Each round runs at least this long, so that the clock's resolution hardly matters.
const ROUND: Duration = Duration::from_millis(120);
const ROUNDS: usize = 9;
/// How many positions each bench position gives, itself included.
const WALK: usize = 12;
const NODES: u64 = 200_000;

#[expect(
    clippy::cast_precision_loss,
    reason = "every count here is far below 2^52"
)]
fn float(n: u64) -> f64 {
    n as f64
}

/// Nanoseconds for each call, as the median of the rounds.
fn per_call(calls: usize, mut pass: impl FnMut()) -> f64 {
    let mut reps = 1;
    loop {
        let t = Instant::now();
        for _ in 0..reps {
            pass();
        }
        if t.elapsed() >= ROUND {
            break;
        }
        reps *= 2;
    }
    let mut rounds: Vec<f64> = (0..ROUNDS)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..reps {
                pass();
            }
            t.elapsed().as_secs_f64() * 1e9 / float((reps * calls) as u64)
        })
        .collect();
    rounds.sort_by(f64::total_cmp);
    rounds[ROUNDS / 2]
}

fn walks() -> Vec<Board> {
    let mut rng = Rng::new(0x2026_1115_0000_0001);
    let mut set = Vec::new();
    for fen in cadence_engine::bench::positions() {
        let root = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        let mut board = root.duplicate();
        set.push(board.duplicate());
        while set.len() % WALK != 0 {
            let legal = generate_legal(&board);
            match legal.as_slice().get(rng.below(legal.len().max(1))) {
                Some(&m) => {
                    let _ = board.make_move(m);
                }
                None => board = root.duplicate(),
            }
            set.push(board.duplicate());
        }
    }
    set
}

/// Returns the nodes, the static evaluations, the null moves and the seconds, summed over the bench
/// positions.
fn searched(net: Option<&AnyNetwork>) -> (u64, u64, u64, f64) {
    let (mut nodes, mut evals, mut nulls, mut seconds) = (0, 0, 0, 0.0);
    for fen in cadence_engine::bench::positions() {
        let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        let mut pos = match net {
            Some(net) => Position::with_net(board, net.clone()),
            None => Position::new(board),
        };
        let stop = AtomicBool::new(false);
        let tt = support::table();
        let limits = Limits {
            nodes: Some(NODES),
            ..Limits::default()
        };
        let mut search = support::search(limits, &stop, &tt);
        let t = Instant::now();
        let _ = search.run(&mut pos, &mut std::io::sink());
        seconds += t.elapsed().as_secs_f64();
        nodes += search.nodes();
        evals += search.static_evals();
        nulls += search.null_attempts();
    }
    (nodes, evals, nulls, seconds)
}

/// `any` is the same net as `net`, in the form a search takes. Returns the nanoseconds for each
/// node of the search.
fn report<const H: usize>(net: &Network<H>, any: &AnyNetwork, set: &[Board]) -> f64 {
    let parents: Vec<Accumulator<H>> = set.iter().map(|b| net.refresh(b)).collect();
    let mut moves: Vec<(usize, DirtyPieces, Board)> = Vec::new();
    for (i, board) in set.iter().enumerate() {
        for &m in generate_legal(board).as_slice() {
            let mut child = board.duplicate();
            let dirty = child.make_move(m);
            moves.push((i, dirty, child));
        }
    }
    let update = per_call(moves.len(), || {
        for (i, dirty, child) in &moves {
            black_box(net.update(&parents[*i], dirty, child));
        }
    });
    let evaluation = per_call(set.len(), || {
        for (acc, board) in parents.iter().zip(set) {
            black_box(net.evaluate(acc, board.side_to_move(), 0));
        }
    });
    let (nodes, evals, nulls, seconds) = searched(Some(any));
    let evals_per_node = float(evals) / float(nodes);
    // A move costs one update and a null move none. This counts slightly too many updates, because
    // the root needs none and a move that is searched again is made only once.
    let updates_per_node = float(nodes - nulls) / float(nodes);
    let node = seconds * 1e9 / float(nodes);
    let share = (update * updates_per_node + evaluation * evals_per_node) / node;
    println!(
        "width {H}: update {update:.2} ns over {} moves; evaluation {evaluation:.2} ns over {} \
         positions",
        moves.len(),
        set.len()
    );
    println!(
        "width {H}: net search: {nodes} nodes, {node:.2} ns a node, {evals_per_node:.4} \
         evaluations and {updates_per_node:.4} updates a node; inference {:.1}% of a node",
        share * 100.0
    );
    assert!(update > 0.0 && evaluation > 0.0 && node > 0.0);
    node
}

/// A 512-wide net widened to the third width with lanes of zeros. It scores every position as the
/// first net does, so both search the same tree.
fn padded(net: &Network<WIDE>) -> Network<WIDER> {
    const INPUTS: usize = cadence_core::features::NUM_INPUTS;
    let bytes = net.to_bytes();
    let words = bytes[HEADER_LEN..].as_chunks::<2>().0;
    let mut payload = Vec::with_capacity(bytes.len() * 3 / 2);
    for lanes in words[..INPUTS * WIDE + 3 * WIDE].chunks(WIDE) {
        payload.extend(lanes.iter().flatten());
        payload.extend(std::iter::repeat_n(0, 2 * (WIDER - WIDE)));
    }
    payload.extend(words[INPUTS * WIDE + 3 * WIDE]);
    Network::<WIDER>::load_payload(&payload, Provenance::SelfPlay, &"0".repeat(40), [0; 32])
        .expect("a padded net loads")
}

/// Means something only on an idle machine in a release build. Of the times it prints, it checks
/// only that they are above zero.
#[test]
#[ignore = "a timing: cargo test --release -p cadence-engine --test nnue_timing -- --ignored --nocapture"]
fn the_inference_cost_per_call_and_per_node() {
    let set = walks();
    let narrow = Arc::new(Network::seeded(0xc0de, Provenance::SelfPlay));
    let narrow_node = report(&narrow, &AnyNetwork::from(Arc::clone(&narrow)), &set);
    let wide = Arc::new(Network::<WIDE>::generate(0xc0de, Provenance::SelfPlay));
    let wide_node = report(&wide, &AnyNetwork::from(Arc::clone(&wide)), &set);
    let (hce_nodes, _, _, hce_seconds) = searched(None);
    println!(
        "handcrafted search: {hce_nodes} nodes, {:.2} ns a node",
        hce_seconds * 1e9 / float(hce_nodes)
    );
    println!(
        "width {WIDE} against {HIDDEN}: {:+.1}% a node of search",
        (wide_node / narrow_node - 1.0) * 100.0
    );
    // The two nets search the same tree, so the difference in time is the cost of the width alone.
    let wider = Arc::new(padded(&wide));
    let wider_node = report(&wider, &AnyNetwork::from(Arc::clone(&wider)), &set);
    let same = searched(Some(&AnyNetwork::from(Arc::clone(&wide)))).0;
    assert_eq!(searched(Some(&AnyNetwork::from(wider))).0, same);
    println!(
        "width {WIDER} against {WIDE}, one net padded with zero lanes and so one search of {same} \
         nodes: {:+.1}% a node, {:.3} of the speed",
        (wider_node / wide_node - 1.0) * 100.0,
        wide_node / wider_node
    );
}
