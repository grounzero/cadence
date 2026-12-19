// SPDX-License-Identifier: GPL-3.0-or-later

//! Binpack files as a source beside the games: each block's chains walked on threads, every
//! position through the base filters, and its record kept in the file's order.

use std::collections::BTreeSet;
use std::f64::consts::{FRAC_1_SQRT_2, LN_2, SQRT_2};
use std::fs::File;
use std::path::{Path, PathBuf};

use cadence_core::Colour;
use cadence_core::rng::splitmix64;
use cadence_dataset::constants::RANDOM_PLIES;
use cadence_dataset::filter::{dropped, ply_band};
use cadence_dataset::sha256::{Sha256, hex};
use cadence_dataset::trainer::{self, DRAW, LOSS, WIN};

use super::Request;
use super::counts::{Counts, Kept, KeySet, PIECE_ROWS};
use super::filter::{Candidate, copy_key, count_dropped, input_key, keep};

mod format;

use format::{Block, Position};

/// How a binpack's score is read, for the report and the manifest.
pub(super) const READ_AS: &str = "read as an expected-score difference scaled to 32,000 and \
     kept as 400 ln((1 + v) / (1 - v)), 400 being the trainer's own score-to-result scale";

/// The score field's full scale: an expected-score difference of one, a certain win.
const FULL: i16 = 32_000;
/// Set apart from the shuffle seed to draw each chain's side of the holdout.
const HOLD_SALT: u64 = 0x6269_6e5f_686f_6c64;
/// Blocks each thread decodes before the batch is kept in order.
const BLOCKS_PER_THREAD: usize = 2;
/// Chess960 starts are the uniform kind; every binpack position is counted as a standard one.
const STANDARD: usize = 1;
/// What a file's scores show of how they were read: decided games' scores leaning to their result
/// and against it, scores past the full scale, consecutive scores of opposite sign or zero and of
/// the same sign, and positions holding the skip value.
const CHECKS: usize = 6;

/// What a conversion read from one binpack file.
pub(super) struct Read {
    path: PathBuf,
    sha256: String,
    /// Whole blocks read, the bytes of a block cut short at the file's end, and the chains and
    /// positions walked.
    bytes: u64,
    cut: u64,
    chains: u64,
    positions: u64,
    /// Whether reading ended because the count asked for was kept, before the file's end.
    stopped: bool,
    /// The checks, in `CHECKS`'s order: a score difference read with the wrong sign shows in the
    /// second and fifth and past the full scale, and a skip value read wrongly past it too.
    checks: [u64; CHECKS],
}

impl Read {
    /// The report's line for this file.
    pub(super) fn line(&self) -> String {
        let end = if self.stopped {
            "stopped once the count was kept"
        } else {
            "read to its end"
        };
        format!(
            "binpack {} sha256 of the bytes read {} bytes {} cut-block-bytes-unread {} chains {} \
             positions {}, {end}; scores leaning to a decided result {} and against it {}, \
             past the full scale {}; consecutive scores of opposite sign or zero {} and of the \
             same sign {}; positions holding the skip value {}",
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
            self.checks[5]
        )
    }

    /// The manifest's row for this file.
    pub(super) fn manifest_line(&self) -> String {
        let (path, sha) = (self.path.display(), &self.sha256);
        format!("binpack\t{path}\t{sha}\t{}\t{}", self.bytes, self.stopped)
    }
}

/// The score a binpack value of `raw` is kept as: the one whose win chance at the trainer's slope
/// of 400 is the expected score the value names.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a value one short of the full scale keeps a score under 4,500"
)]
pub(super) fn label(raw: i16) -> i16 {
    score_of(raw).round() as i16
}

/// The same before rounding, `raw` held one short of the full scale either side.
fn score_of(raw: i16) -> f64 {
    let v = f64::from(raw.clamp(1 - FULL, FULL - 1)) / f64::from(FULL);
    400.0 * ln((1.0 + v) / (1.0 - v))
}

/// The natural logarithm by arithmetic alone, the argument halved or doubled into a factor of two
/// around one and then a short series. A library's `ln` may differ in its last bit between hosts.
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

/// Every binpack's positions through the base filters and kept after the games', in each file's
/// order, until `want` are kept or the files end.
///
/// # Errors
///
/// A file that cannot be read, a block that does not decode, or a record that cannot be written.
pub(super) fn visit(
    request: &Request,
    want: u64,
    counts: &mut Counts,
    kept: &mut Kept,
    seen: &mut KeySet,
) -> Result<Vec<Read>, String> {
    let mut reads = Vec::new();
    for path in &request.binpacks {
        let read = read_file(request, path, want, counts, kept, seen)?;
        let stopped = read.stopped;
        reads.push(read);
        if stopped {
            break;
        }
    }
    Ok(reads)
}

/// One file's positions, read a batch of blocks at a time and kept in order until `want` are kept.
fn read_file(
    request: &Request,
    path: &Path,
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
        sha256: String::new(),
        bytes: 0,
        cut: 0,
        chains: 0,
        positions: 0,
        stopped: false,
        checks: [0; CHECKS],
    };
    let full = request.threads.max(1) * BLOCKS_PER_THREAD;
    let mut ended = false;
    while !ended && !read.stopped {
        let mut blocks = Vec::with_capacity(full);
        while blocks.len() < full {
            match format::next_block(&mut file).map_err(|e| format!("{shown}: {e}"))? {
                Block::Whole(bytes) => {
                    hash.update(&bytes);
                    read.bytes += bytes.len() as u64;
                    blocks.push(bytes);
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
        for (local, found, checks) in decode_batch(request, &blocks)? {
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
        read.stopped |= counts.train + counts.holdout >= want;
    }
    read.sha256 = hex(&hash.finish());
    Ok(read)
}

/// A block's counts, its candidates in order, and its checks.
type Found = (Counts, Vec<Candidate>, [u64; CHECKS]);
type Decoded = Result<Found, String>;

/// Each block's candidates and counts, decoded on up to `--threads` threads and returned in the
/// blocks' order.
fn decode_batch(request: &Request, blocks: &[Vec<u8>]) -> Result<Vec<Found>, String> {
    let per = blocks.len().div_ceil(request.threads.max(1)).max(1);
    let decoded: Vec<std::thread::Result<Vec<Decoded>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = blocks
            .chunks(per)
            .map(|part| scope.spawn(move || decode_all(request, part)))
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

/// The blocks of one thread's share, each decoded in turn.
fn decode_all(request: &Request, blocks: &[Vec<u8>]) -> Vec<Decoded> {
    blocks.iter().map(|b| decode(request, b)).collect()
}

/// One block's positions through the base filters, with the counts their reading made.
fn decode(request: &Request, block: &[u8]) -> Decoded {
    let mut counts = Counts::new();
    let (mut found, mut checks) = (Vec::new(), [0; CHECKS]);
    let (mut held, mut this_chain, mut previous) = (false, BTreeSet::new(), None);
    format::walk(block, &mut |p: &Position| {
        if p.first {
            counts.games += 1;
            this_chain.clear();
            previous = None;
            let draw = splitmix64(request.shuffle_seed ^ HOLD_SALT ^ p.board.key()).0;
            held = request.every > 0 && draw.is_multiple_of(u64::from(request.every));
        }
        check(&mut checks, p, previous);
        previous = (p.score != format::NO_SCORE).then_some(p.score);
        if let Some(c) = candidate(request, p, held, &mut this_chain, &mut counts) {
            found.push(c);
        }
    })?;
    Ok((counts, found, checks))
}

/// One position's part in its file's checks, `previous` the scored position before it in its chain.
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

/// A position that passes every filter, as the record it is kept as, or `None` with the filter
/// that dropped it counted.
fn candidate(
    request: &Request,
    p: &Position,
    held: bool,
    this_chain: &mut BTreeSet<u64>,
    counts: &mut Counts,
) -> Option<Candidate> {
    let board = p.board;
    counts.visited += 1;
    // A binpack counts plies from the game's start, which Cadence's window counts after its
    // random plies.
    let ply = usize::from(p.ply).saturating_sub(RANDOM_PLIES);
    let band = ply_band(ply);
    let pieces = (board.occupied().count() as usize).min(PIECE_ROWS - 1);
    let label = (p.score != format::NO_SCORE).then(|| label(p.score));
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
        kind: STANDARD,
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

    use super::format::{NO_SCORE, Position};
    use super::{CHECKS, FULL, check, label, ln, score_of};

    /// Leaning to the result and against it, past the full scale, consecutive scores of opposite
    /// sign and of the same sign, and a skip value, each counted once where it should be.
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

    /// The arithmetic logarithm agrees with the library's to well under a rounding of the score.
    #[test]
    fn the_arithmetic_logarithm_agrees_with_the_library_s() {
        for x in [1e-4, 0.25, 0.7, 1.0, 1.5, 2.0, 10.0, 63_999.0] {
            assert!((ln(x) - x.ln()).abs() < 1e-12, "{x}");
        }
        for raw in (-FULL..=FULL).step_by(97) {
            let v = f64::from(raw.clamp(1 - FULL, FULL - 1)) / f64::from(FULL);
            let library = 400.0 * ((1.0 + v) / (1.0 - v)).ln();
            assert!((score_of(raw) - library).abs() < 1e-9, "{raw}");
        }
    }

    /// No value is level, half the full scale is three to one, the sign is the value's, and the
    /// ends are held one short of certainty.
    #[test]
    fn a_value_is_kept_as_the_score_of_the_same_expected_result() {
        assert_eq!(label(0), 0);
        assert_eq!(label(16_000), 439);
        assert_eq!(label(-16_000), -439);
        assert_eq!(label(24_000), 778);
        assert_eq!(label(FULL - 1), 4_427);
        assert_eq!(label(FULL), 4_427);
        assert_eq!(label(-FULL), -4_427);
    }
}
