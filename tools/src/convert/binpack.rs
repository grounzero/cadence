// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads binpack files, another format for training positions, as a source beside the games. A file
//! holds chains, each a starting position and the moves and scores that follow it.

use std::collections::BTreeSet;
use std::f64::consts::{FRAC_1_SQRT_2, LN_2, SQRT_2};
use std::fs::File;
use std::path::{Path, PathBuf};

use cadence_core::Colour;
use cadence_core::random::splitmix64;
use cadence_dataset::constants::RANDOM_MOVES;
use cadence_dataset::filter::{dropped, ply_band};
use cadence_dataset::sha256::{Sha256, hex, sha256};
use cadence_dataset::trainer::{self, DRAW, LOSS, WIN};

use super::counts::{Counts, Kept, KeySet, PIECE_ROWS};
use super::filter::{Candidate, copy_key, count_dropped, input_key, keep};
use super::{BINPACK_EVERY, Request, Scale};

mod format;

use format::{Block, Position};

pub(super) const READ_AS: &str = "read as an expected-score difference scaled to 32,000 and \
     kept as 400 ln((1 + v) / (1 - v)), 400 being the trainer's own score-to-result scale";
pub(super) const READ_PLAIN: &str = "read as the plain conversion's centipawns, \
     660.6 Q / (1 - 0.9751875 Q^10), undone to the expected-score difference Q and kept as \
     400 ln((1 + Q) / (1 - Q)), 400 being the trainer's own score-to-result scale";

/// On the `Q` scale, a score of this size is an expected score of one, a certain win.
const FULL: i16 = 32_000;
const HOLD_SALT: u64 = 0x6269_6e5f_686f_6c64;
const BLOCKS_PER_THREAD: usize = 2;
/// The index the games' Chess960 starts are counted under, so that a Chess960 file's positions join
/// them.
const UNIFORM: usize = 0;
const STANDARD: usize = 1;
/// The number of counts that show whether a file's scores were read correctly. In order they are
/// scores that agree with a decided game's result, scores that disagree, scores past the full
/// scale, neighbouring scores of opposite sign or zero, neighbouring scores of the same sign, and
/// positions with the skip value.
const CHECKS: usize = 6;

#[derive(Clone, Copy)]
struct Reading {
    kind: usize,
    scale: Scale,
    draw: Draw,
}

/// Chooses one whole block of each `every` in a row, because a game's chains stand together and a
/// choice chain by chain would train on part of a game whose other part is held out.
#[derive(Clone, Copy)]
struct Draw {
    seed: u64,
    every: u32,
}

impl Draw {
    fn new(shuffle_seed: u64, every: u32, first_block: &[u8]) -> Draw {
        let mut file = [0; 8];
        file.copy_from_slice(&sha256(first_block)[..8]);
        Draw {
            seed: splitmix64(shuffle_seed ^ HOLD_SALT).0 ^ u64::from_le_bytes(file),
            every,
        }
    }

    fn holds(self, block: u64) -> bool {
        let every = u64::from(self.every);
        block % every == splitmix64(self.seed ^ (block / every)).0 % every
    }
}

fn check_blocks(blocks: u64, held: u64, every: u32) -> Result<(), String> {
    let each = u64::from(every);
    if (blocks / each..=blocks.div_ceil(each)).contains(&held) {
        return Ok(());
    }
    Err(format!(
        "the holdout took {held} of {blocks} blocks, where one of each {every} was asked for"
    ))
}

pub(super) struct Read {
    path: PathBuf,
    chess960: bool,
    sha256: String,
    /// `bytes` counts whole blocks only. `cut` counts the bytes of a last block that the file ends
    /// inside, which is not read.
    bytes: u64,
    cut: u64,
    chains: u64,
    positions: u64,
    blocks: u64,
    held: u64,
    /// Set when enough positions were kept, even if the file ended at the same time.
    stopped: bool,
    /// In the order `CHECKS` gives. Score differences read with the wrong sign raise the second,
    /// the third and the fifth, and a skip value taken for a score raises the third.
    checks: [u64; CHECKS],
}

impl Read {
    pub(super) fn line(&self) -> String {
        let end = if self.stopped {
            "stopped once the count was kept"
        } else {
            "read to its end"
        };
        format!(
            "{} {} sha256 of the bytes read {} bytes {} cut-block-bytes-unread {} chains {} \
             positions {}, {end}; scores leaning to a decided result {} and against it {}, \
             past the full scale {}; consecutive scores of opposite sign or zero {} and of the \
             same sign {}; positions holding the skip value {}; blocks held out {} of {}",
            self.tag(),
            self.path.display(),
            self.sha256,
            self.bytes,
            self.cut,
            self.chains,
            self.positions,
            self.checks[0],
            self.checks[1],
            self.checks[2],
            self.checks[3],
            self.checks[4],
            self.checks[5],
            self.held,
            self.blocks
        )
    }

    pub(super) fn manifest_line(&self) -> String {
        let (tag, path, sha) = (self.tag(), self.path.display(), &self.sha256);
        format!("{tag}\t{path}\t{sha}\t{}\t{}", self.bytes, self.stopped)
    }

    fn tag(&self) -> &'static str {
        if self.chess960 {
            "binpack960"
        } else {
            "binpack"
        }
    }
}

/// Returns the score whose expected result, at the trainer's slope of 400, is the one that `raw`
/// stands for.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a value one short of the full scale keeps a score under 4,500"
)]
pub(super) fn label(raw: i16, scale: Scale) -> i16 {
    score_of(raw, scale).round() as i16
}

/// The value is held one step short of a certain win or loss, because certainty has no finite
/// score.
fn score_of(raw: i16, scale: Scale) -> f64 {
    let v = match scale {
        Scale::Q => f64::from(raw.clamp(1 - FULL, FULL - 1)) / f64::from(FULL),
        Scale::Plain => plain_q(raw),
    };
    400.0 * ln((1.0 + v) / (1.0 - v))
}

/// Rises with `q`, which `plain_q` relies on. The tenth power uses multiplication alone, so that
/// every host computes the same bits.
fn plain(q: f64) -> f64 {
    let q2 = q * q;
    let q8 = q2 * q2 * q2 * q2;
    660.6 * q / (1.0 - 0.9751875 * q8 * q2)
}

/// Finds the `q` that `plain` turns into this score, by halving an interval. It never goes past the
/// ends the `Q` scale is held at.
fn plain_q(raw: i16) -> f64 {
    let target = f64::from(raw).abs();
    let top = f64::from(FULL - 1) / f64::from(FULL);
    let (mut low, mut high) = (0.0, top);
    if plain(top) <= target {
        low = top;
    } else {
        for _ in 0..64 {
            let mid = f64::midpoint(low, high);
            if plain(mid) < target {
                low = mid;
            } else {
                high = mid;
            }
        }
    }
    if raw < 0 { -low } else { low }
}

/// The natural logarithm by plain arithmetic, because a library's `ln` may differ in its last bit
/// between hosts. The argument is halved or doubled until it is near one, where a short series is
/// enough.
fn ln(x: f64) -> f64 {
    let (mut m, mut k) = (x, 0_i32);
    while m >= SQRT_2 {
        m /= 2.0;
        k += 1;
    }
    while m < FRAC_1_SQRT_2 {
        m *= 2.0;
        k -= 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let (mut term, mut sum) = (t, 0.0);
    for n in 0..24_i32 {
        sum += term / f64::from(2 * n + 1);
        term *= t2;
    }
    2.0 * sum + f64::from(k) * LN_2
}

/// Keeps positions in each file's order, until `want` are kept or the files end.
///
/// # Errors
///
/// Fails if a file cannot be read, a block does not decode or a record cannot be written.
pub(super) fn visit(
    request: &Request,
    (files, chess960, scale): (&[PathBuf], bool, Scale),
    want: u64,
    counts: &mut Counts,
    kept: &mut Kept,
    seen: &mut KeySet,
) -> Result<Vec<Read>, String> {
    let mut reads = Vec::new();
    let kind = if chess960 { UNIFORM } else { STANDARD };
    for path in files {
        let read = read_file(request, (path, kind, scale), want, counts, kept, seen)?;
        let stopped = read.stopped;
        reads.push(read);
        if stopped {
            break;
        }
    }
    Ok(reads)
}

fn read_file(
    request: &Request,
    (path, kind, scale): (&Path, usize, Scale),
    want: u64,
    counts: &mut Counts,
    kept: &mut Kept,
    seen: &mut KeySet,
) -> Result<Read, String> {
    let shown = path.display();
    let mut file = File::open(path).map_err(|e| format!("{shown}: {e}"))?;
    let mut hash = Sha256::new();
    let mut read = Read {
        path: path.to_path_buf(),
        chess960: kind == UNIFORM,
        sha256: String::new(),
        bytes: 0,
        cut: 0,
        chains: 0,
        positions: 0,
        blocks: 0,
        held: 0,
        stopped: false,
        checks: [0; CHECKS],
    };
    let full = request.threads.max(1) * BLOCKS_PER_THREAD;
    let every = request.binpack_every.unwrap_or(BINPACK_EVERY);
    let mut ended = false;
    let (mut number, mut held, mut draw) = (0, 0, None);
    while !ended && !read.stopped {
        let mut blocks = Vec::with_capacity(full);
        while blocks.len() < full {
            match format::next_block(&mut file).map_err(|e| format!("{shown}: {e}"))? {
                Block::Whole(bytes) => {
                    hash.update(&bytes);
                    read.bytes += bytes.len() as u64;
                    let first = || Draw::new(request.shuffle_seed, every, &bytes);
                    held += u64::from(draw.get_or_insert_with(first).holds(number));
                    blocks.push((number, bytes));
                    number += 1;
                }
                Block::Cut(bytes) => {
                    read.cut = bytes;
                    ended = true;
                    break;
                }
                Block::End => {
                    ended = true;
                    break;
                }
            }
        }
        let Some(draw) = draw else {
            break;
        };
        let reading = Reading { kind, scale, draw };
        for (local, found, checks) in decode_batch(request, reading, &blocks)? {
            counts.add(&local);
            read.chains += local.games;
            read.positions += local.visited;
            for (sum, n) in read.checks.iter_mut().zip(checks) {
                *sum += n;
            }
            for candidate in &found {
                if counts.train + counts.holdout >= want {
                    read.stopped = true;
                    break;
                }
                keep(request, candidate, counts, kept, seen)?;
            }
            if read.stopped {
                break;
            }
        }
        check_blocks(number, held, every).map_err(|e| format!("{shown}: {e}"))?;
        read.stopped |= counts.train + counts.holdout >= want;
    }
    read.sha256 = hex(&hash.finish());
    (read.blocks, read.held) = (number, held);
    Ok(read)
}

type Found = (Counts, Vec<Candidate>, [u64; CHECKS]);
type Decoded = Result<Found, String>;

/// Returns the blocks in the order they were given, so the records are the same at any thread
/// count.
fn decode_batch(
    request: &Request,
    reading: Reading,
    blocks: &[(u64, Vec<u8>)],
) -> Result<Vec<Found>, String> {
    let per = blocks.len().div_ceil(request.threads.max(1)).max(1);
    let decoded: Vec<std::thread::Result<Vec<Decoded>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = blocks
            .chunks(per)
            .map(|part| scope.spawn(move || decode_all(request, reading, part)))
            .collect();
        handles
            .into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect()
    });
    let mut all = Vec::with_capacity(blocks.len());
    for part in decoded {
        let part = part.map_err(|_| "a thread decoding binpack blocks panicked".to_string())?;
        for block in part {
            all.push(block?);
        }
    }
    Ok(all)
}

fn decode_all(request: &Request, reading: Reading, blocks: &[(u64, Vec<u8>)]) -> Vec<Decoded> {
    let each = blocks.iter();
    each.map(|(number, block)| decode(request, reading, *number, block))
        .collect()
}

fn decode(request: &Request, reading: Reading, number: u64, block: &[u8]) -> Decoded {
    let mut counts = Counts::new();
    let (mut found, mut checks) = (Vec::new(), [0; CHECKS]);
    let held = reading.draw.holds(number);
    let (mut this_chain, mut previous) = (BTreeSet::new(), None);
    format::walk(block, &mut |p: &Position| {
        if p.first {
            counts.games += 1;
            counts.held_games += u64::from(held);
            this_chain.clear();
            previous = None;
        }
        check(&mut checks, p, previous);
        previous = (p.score != format::NO_SCORE).then_some(p.score);
        if let Some(c) = candidate(request, (p, reading), held, &mut this_chain, &mut counts) {
            found.push(c);
        }
    })?;
    Ok((counts, found, checks))
}

/// `previous` is the score just before this one in the chain, or `None` if that position had none.
fn check(checks: &mut [u64; CHECKS], p: &Position, previous: Option<i16>) {
    let scored = p.score != format::NO_SCORE;
    if scored && p.score != 0 && p.result != 0 {
        checks[usize::from((p.score > 0) != (p.result > 0))] += 1;
    }
    checks[2] += u64::from(scored && p.score.unsigned_abs() > FULL.unsigned_abs());
    if let Some(before) = previous.filter(|_| scored) {
        let same = i32::from(before) * i32::from(p.score) > 0;
        checks[3 + usize::from(same)] += 1;
    }
    checks[5] += u64::from(!scored);
}

fn candidate(
    request: &Request,
    (p, reading): (&Position, Reading),
    held: bool,
    this_chain: &mut BTreeSet<u64>,
    counts: &mut Counts,
) -> Option<Candidate> {
    let board = p.board;
    counts.visited += 1;
    // A binpack counts plies from the start of the game, but the filters count them from after the
    // random opening plies of Cadence's own games.
    let ply = usize::from(p.ply).saturating_sub(RANDOM_MOVES);
    let band = ply_band(ply);
    let pieces = (board.occupied().count() as usize).min(PIECE_ROWS - 1);
    let label = (p.score != format::NO_SCORE).then(|| label(p.score, reading.scale));
    let noisy = p.played.is_noisy();
    if let Some(why) = dropped(ply, board.in_check(), noisy, label.map(i32::from)) {
        count_dropped(counts, why, pieces, band);
        return None;
    }
    let label = label?;
    if request
        .score_cap
        .is_some_and(|cap| label.unsigned_abs() > cap.unsigned_abs())
    {
        counts.capped += 1;
        return None;
    }
    let result = match p.result {
        1 => WIN,
        -1 => LOSS,
        _ => DRAW,
    };
    let key = board.key();
    let bytes = trainer::encode(board, label, result);
    let white = board.side_to_move() == Colour::White;
    Some(Candidate {
        bytes,
        key,
        again: !this_chain.insert(key),
        input: input_key(&bytes, white),
        copy: copy_key(&bytes),
        score: label,
        result,
        mated: false,
        held,
        kind: reading.kind,
        band,
        pieces,
        gap: None,
        relabelled: None,
        researched: None,
    })
}

#[cfg(test)]
mod tests {
    use cadence_core::Move;
    use cadence_core::fen::START_FEN;
    use cadence_core::position::Board;

    use super::super::args::request_from;
    use super::format::{EXAMPLE, NO_SCORE, Position};
    use super::{CHECKS, Draw, FULL, Reading, STANDARD, Scale};
    use super::{check, check_blocks, decode, label, ln, plain, plain_q, score_of};

    #[test]
    fn one_block_of_each_run_is_held_out_with_every_chain_in_it() {
        let mut chain = EXAMPLE[8..].to_vec();
        chain[29] = 20;
        let mut block = EXAMPLE[..8].to_vec();
        block.extend(chain.repeat(5));
        for seed in [0x5332_0000_0000_0002, 1, 2, 3, 4, 5, 6, 7, 8, 9] {
            let flags = format!("--manifest m --out o --shuffle-seed {seed:x}");
            let flags: Vec<String> = flags.split(' ').map(String::from).collect();
            let request = request_from(&flags).expect("a request");
            let draw = Draw::new(seed, 10, &block);
            let reading = Reading {
                kind: STANDARD,
                scale: Scale::Q,
                draw,
            };
            for run in 0..4 {
                let held = (run * 10..run * 10 + 10).filter(|&n| draw.holds(n));
                assert_eq!(held.count(), 1, "{seed:x} {run}");
            }
            let mut blocks = 0;
            for n in 0..35 {
                let (counts, found, _) = decode(&request, reading, n, &block).expect("decodes");
                let held = draw.holds(n);
                blocks += u64::from(held);
                assert_eq!(counts.held_games, u64::from(held) * 5, "{seed:x} {n}");
                assert_eq!(found.len(), 10, "{seed:x} {n}");
                assert!(found.iter().all(|c| c.held == held), "{seed:x} {n}");
            }
            assert_eq!(check_blocks(35, blocks, 10), Ok(()), "{seed:x}");
            assert!(check_blocks(35, blocks + 2, 10).is_err(), "{seed:x}");
        }
    }

    #[test]
    fn the_block_held_out_differs_by_file_and_by_seed() {
        let held = |seed: u64, file: &[u8]| -> Vec<bool> {
            let draw = Draw::new(seed, 10, file);
            (0..1_000).map(|n| draw.holds(n)).collect()
        };
        assert_ne!(held(5, b"one"), held(5, b"two"));
        assert_ne!(held(5, b"one"), held(6, b"one"));
    }

    #[test]
    fn a_file_s_checks_count_each_sign_scale_and_skip_value() {
        let board = Board::from_fen(START_FEN).expect("the start");
        let at = |score: i16, result: i8| Position {
            board: &board,
            played: Move::from_bits(0),
            score,
            ply: 20,
            result,
            first: false,
        };
        let mut checks = [0; CHECKS];
        check(&mut checks, &at(300, 1), None);
        check(&mut checks, &at(-250, -1), Some(300));
        check(&mut checks, &at(-200, 1), Some(-250));
        check(&mut checks, &at(NO_SCORE, 1), Some(-200));
        check(&mut checks, &at(32_500, 0), None);
        assert_eq!(checks, [2, 1, 1, 1, 1, 1]);
    }

    #[test]
    fn the_arithmetic_logarithm_agrees_with_the_library_s() {
        for x in [1e-4, 0.25, 0.7, 1.0, 1.5, 2.0, 10.0, 63_999.0] {
            assert!((ln(x) - x.ln()).abs() < 1e-12, "{x}");
        }
        for raw in (-FULL..=FULL).step_by(97) {
            let v = f64::from(raw.clamp(1 - FULL, FULL - 1)) / f64::from(FULL);
            let library = 400.0 * ((1.0 + v) / (1.0 - v)).ln();
            assert!((score_of(raw, Scale::Q) - library).abs() < 1e-9, "{raw}");
        }
    }

    /// Half the full scale is an expected result of 3 to 1, and 400 ln 3 is 439. The ends are held
    /// one step short of certainty.
    #[test]
    fn a_value_is_kept_as_the_score_of_the_same_expected_result() {
        assert_eq!(label(0, Scale::Q), 0);
        assert_eq!(label(16_000, Scale::Q), 439);
        assert_eq!(label(-16_000, Scale::Q), -439);
        assert_eq!(label(24_000, Scale::Q), 778);
        assert_eq!(label(FULL - 1, Scale::Q), 4_427);
        assert_eq!(label(FULL, Scale::Q), 4_427);
        assert_eq!(label(-FULL, Scale::Q), -4_427);
    }

    /// Near zero, one centipawn on the plain scale is worth about 1.2 on the trainer's. A score
    /// past the plain scale's top is held where the `Q` scale ends.
    #[test]
    fn a_plain_score_is_undone_to_its_value_before_it_is_kept() {
        for raw in (-26_000_i16..=26_000).step_by(37) {
            let q = plain_q(raw);
            assert!((plain(q) - f64::from(raw)).abs() < 1e-6, "{raw}");
        }
        assert_eq!(label(0, Scale::Plain), 0);
        assert_eq!(label(100, Scale::Plain), 122);
        assert_eq!(label(-100, Scale::Plain), -122);
        assert_eq!(label(i16::MAX, Scale::Plain), label(FULL, Scale::Q));
        assert_eq!(label(i16::MIN, Scale::Plain), label(-FULL, Scale::Q));
    }
}
