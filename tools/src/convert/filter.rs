// SPDX-License-Identifier: GPL-3.0-or-later

//! A game's positions through every filter, each before its move is played, and the keys a
//! kept record is counted under.

use std::collections::BTreeSet;

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_core::random::splitmix64;
use cadence_dataset::chunk::{GameRecord, NO_SCORE, decode_move};
use cadence_dataset::constants::DECIDED_BOUND;
use cadence_dataset::filter::{Dropped, dropped, is_mate, ply_band};
use cadence_dataset::trainer::{self, DRAW, LOSS, RECORD_LEN, WIN};
use cadence_dataset::values::{DECIDED_LOSS, DECIDED_WIN, UNPROVEN, UNSEARCHED};

use super::counts::{Counts, Game, Kept, KeySet, PIECE_ROWS, bucket};
use super::values::{TOP, apart, kept_at, twice};
use super::{Adjudication, Request};

/// Set apart from the shuffle seed to give the capped visiting order a stream of its own.
pub(super) const VISIT_SALT: u64 = 0x7669_7369_745f_6f72;
/// One salt a seeded choice, so each of the four draws apart from one seed.
const CUT_SALT: u64 = 0x6375_745f_6761_6d65;
const THIN_SALT: u64 = 0x7468_696e_5f70_6373;
const SKIP_SALT: u64 = 0x736b_6970_5f72_6573;
const AGREE_SALT: u64 = 0x6167_7265_655f_6861;

/// A position every filter passed, its record built and its keys read, waiting to be kept in its
/// game's turn.
pub(super) struct Candidate {
    pub(super) bytes: [u8; RECORD_LEN],
    pub(super) key: u64,
    /// Whether its game passed the same position earlier.
    pub(super) again: bool,
    pub(super) input: u64,
    pub(super) copy: u64,
    pub(super) score: i16,
    pub(super) result: u8,
    pub(super) mated: bool,
    pub(super) held: bool,
    pub(super) kind: usize,
    pub(super) band: usize,
    pub(super) pieces: usize,
    /// How far its score's win chance lies from its value's, where its game came with values.
    pub(super) gap: Option<u16>,
    /// Its game's own result for the mover, where the tables' proven result replaced it.
    pub(super) relabelled: Option<u8>,
    /// Whether a re-searched score labels it, and if so whether that score decided its result.
    pub(super) researched: Option<bool>,
}

/// Writes a passed position's record to its split and counts it, unless it repeats one under
/// `--dedup` or is past the cap on copies.
pub(super) fn keep(
    request: &Request,
    p: &Candidate,
    counts: &mut Counts,
    kept: &mut Kept,
    seen: &mut KeySet,
) -> Result<(), String> {
    let (key, again) = (p.key, p.again);
    // Deduplication needs every key; the report alone reads its sample.
    let tracked = request.dedup || in_sample(key, request.report_sample);
    let before = tracked && seen.contains(key);
    counts.within_game += u64::from(again);
    counts.across_games += u64::from(!again && before);
    if request.dedup && (again || before) {
        counts.repeated_dropped += 1;
        return Ok(());
    }
    if tracked {
        seen.insert(key);
    }
    let (bytes, input) = (&p.bytes, p.input);
    for copy in 0..copies_of(request, p) {
        // The cap reads training only, so validation keeps every copy it held before.
        if !p.held
            && let Some(cap) = request.max_copies
            && !kept.copies.take(p.copy, cap)?
        {
            counts.past_copies += 1;
            return Ok(());
        }
        counts.plies[p.band] += 1;
        counts.mates_kept += u64::from(p.mated);
        counts.zeros[p.band] += u64::from(p.score == 0);
        counts.scores[bucket(p.score)] += 1;
        counts.results[p.pieces][usize::from(p.result)] += 1;
        counts.magnitudes[p.pieces] += u64::from(p.score.unsigned_abs());
        counts.second_copies += u64::from(copy > 0);
        if let Some(own) = p.relabelled {
            counts.proven[usize::from(p.result)] += 1;
            counts.proven_changed += u64::from(own != p.result);
            counts.proven_mates += u64::from(p.mated);
        }
        if let Some(decided) = p.researched {
            counts.researched[0] += 1;
            counts.researched[1] += u64::from(decided);
        }
        if let Some(gap) = p.gap {
            counts.gaps[usize::from(gap).min(TOP)] += 1;
        }
        let n = request.report_sample;
        let (keys, inputs) = if p.held {
            kept.holdout.push(bytes)?;
            counts.holdout += 1;
            (&mut kept.holdout_keys, &mut kept.holdout_inputs[p.kind])
        } else {
            kept.train.push(bytes)?;
            counts.train += 1;
            (&mut kept.train_keys, &mut kept.train_inputs[p.kind])
        };
        if in_sample(key, n) {
            keys.push(key);
        }
        if in_sample(input, n) {
            inputs.push(input);
        }
    }
    Ok(())
}

/// The copies a passed position is written as: a training position at the disagreement bar or
/// past it twice, each copy counted as a record and held to the cap like any other.
pub(super) fn copies_of(request: &Request, p: &Candidate) -> u8 {
    1 + u8::from(!p.held && twice(p.gap, request.disagreement_copy))
}

/// A position the base filter left out, counted by its reason and by where it fell.
pub(super) fn count_dropped(counts: &mut Counts, why: Dropped, pieces: usize, band: usize) {
    match why {
        Dropped::Outside => counts.outside += 1,
        Dropped::InCheck => {
            counts.in_check += 1;
            counts.dropped[pieces][0] += 1;
        }
        Dropped::Noisy => {
            counts.noisy += 1;
            counts.dropped[pieces][1] += 1;
        }
        Dropped::NoScore => {
            counts.no_score += 1;
            counts.unscored[band] += 1;
        }
        Dropped::Decided => {
            counts.mate += 1;
            counts.dropped[pieces][2] += 1;
        }
    }
}

/// A position's label and result once the files beside its game are read, and which of them set it.
struct Target {
    label: i16,
    mover: u8,
    proved: bool,
    /// Whether a re-searched score set it, and if so whether that score decided its result.
    searched: Option<bool>,
}

/// The label and result a position takes from `own`, the game's: a proven result's where the
/// tables settle a scored position, else a re-searched score's where one was found.
fn target(request: &Request, game: &Game, ply: usize, score: i16, own: (i16, u8)) -> Target {
    let ((label, own), scored) = (own, score != NO_SCORE);
    // A result the tables prove is a scored position's target, its score held to match.
    let proof = game.proven.as_ref().map_or(UNPROVEN, |list| list[ply]);
    let proved = scored && proof != UNPROVEN;
    let won = request.proven_score.unwrap_or(0);
    let (label, mover) = match proof {
        _ if !proved => (label, own),
        1 => (won, WIN),
        -1 => (-won, LOSS),
        _ => (0, DRAW),
    };
    // A decided re-searched score is a proven result where a score is given for it, and is
    // dropped as any decided score is where not.
    let again = game
        .researched
        .as_ref()
        .map_or(UNSEARCHED, |list| list[ply]);
    let searched = scored && !proved && again != UNSEARCHED;
    let decided = matches!(again, DECIDED_WIN | DECIDED_LOSS);
    let (label, mover) = match (again, request.proven_score) {
        _ if !searched => (label, mover),
        (DECIDED_WIN, Some(n)) => (n, WIN),
        (DECIDED_LOSS, Some(n)) => (-n, LOSS),
        _ if decided => (DECIDED_BOUND * again.signum(), mover),
        (value, _) => (value, mover),
    };
    let searched = searched.then_some(decided);
    Target {
        label,
        mover,
        proved,
        searched,
    }
}

/// The positions of one game's moves that pass every filter, each before its move is played, in
/// order; nothing here reads another game, so games are read on several threads at once.
pub(super) fn candidates(
    request: &Request,
    game: &Game,
    counts: &mut Counts,
) -> Result<Vec<Candidate>, String> {
    let record = &game.record;
    let mut board = record.start()?;
    counts.games += 1;
    let held = request.every > 0 && game.number.is_multiple_of(u64::from(request.every));
    let white_first = board.side_to_move() == cadence_core::Colour::White;
    let cut_at = cut_ply(request, record, white_first, counts);
    let mut decided = false;
    let mut this_game = BTreeSet::new();
    let mut found = Vec::new();
    for (ply, &(bits, score)) in record.moves.iter().enumerate() {
        let m = decode_move(&generate_legal(&board), bits).ok_or("a move that is not legal")?;
        counts.visited += 1;
        let band = ply_band(ply);
        let pieces = (board.occupied().count() as usize).min(PIECE_ROWS - 1);
        let mated = score != NO_SCORE && is_mate(i32::from(score));
        // A mate kept at a ceiling is labelled by it; the swing cap below still reads the score.
        let label = match request.mate_score {
            Some(n) if mated => n * score.signum(),
            _ => score,
        };
        let own = result_for_mover(
            record.outcome,
            board.side_to_move() == cadence_core::Colour::White,
        );
        let to = target(request, game, ply, score, (label, own));
        let (label, mover) = (to.label, to.mover);
        let gap = game
            .values
            .as_ref()
            .filter(|_| score != NO_SCORE)
            .map(|list| apart(label, list[ply], request.values_scale));
        // A mate kept at a ceiling is read from its label, so it is not dropped as a mate.
        let base = dropped(
            ply,
            board.in_check(),
            m.is_noisy(),
            (score != NO_SCORE).then(|| i32::from(label)),
        );
        if cut_at.is_some_and(|cut| ply > cut) {
            counts.after_cut += 1;
        } else if let Some(why) = base {
            count_dropped(counts, why, pieces, band);
        } else if request
            .score_cap
            .is_some_and(|cap| label.unsigned_abs() > cap.unsigned_abs())
        {
            counts.capped += 1;
        } else if decided {
            counts.swung += 1;
        } else if request.piece_keep.as_ref().is_some_and(|(table, _)| {
            chance(request, THIN_SALT, &board, record) % 100 >= u64::from(table[pieces])
        }) {
            counts.thinned += 1;
        } else if request.contradiction_skip.is_some_and(|slope| {
            contradicts(
                slope,
                label,
                mover,
                chance(request, SKIP_SALT, &board, record),
            )
        }) {
            counts.contradicted += 1;
        } else if gap.is_some_and(|gap| agreed_away(request, gap, &board, record)) {
            counts.agreed += 1;
        } else {
            let key = board.key();
            let bytes = trainer::encode(&board, label, mover);
            let white = board.side_to_move() == cadence_core::Colour::White;
            found.push(Candidate {
                bytes,
                key,
                again: !this_game.insert(key),
                input: input_key(&bytes, white),
                copy: copy_key(&bytes),
                score: label,
                result: mover,
                mated,
                held,
                kind: usize::from(record.kind),
                band,
                pieces,
                gap,
                relabelled: to.proved.then_some(own),
                researched: to.searched,
            });
        }
        // A score past the swing cap decides the game, and the positions after it are dropped.
        decided |= request
            .swing_cap
            .is_some_and(|cap| score != NO_SCORE && score.unsigned_abs() >= cap.unsigned_abs());
        board.play(m);
    }
    Ok(found)
}

/// The ply a game is cut after, where its scores hold the rule and the seed chose it; every game
/// the rule holds in is counted, cut or not, with whether the rule named its result.
fn cut_ply(
    request: &Request,
    record: &GameRecord,
    white_first: bool,
    counts: &mut Counts,
) -> Option<usize> {
    let (ply, verdict) = rule_holds(request.adjudicate?, &record.moves, white_first)?;
    counts.rule_held[usize::from(verdict == 2)] += 1;
    counts.rule_wrong += u64::from(verdict != record.outcome);
    let draw = splitmix64(request.shuffle_seed ^ CUT_SALT ^ record.seed).0;
    let chosen = draw % 100 < u64::from(request.adjudicate_share);
    counts.cut_games += u64::from(chosen);
    chosen.then_some(ply)
}

/// The first ply at which the scores, each the mover's, hold a rule, and the result it names as a
/// record does: 0 for White, 1 for Black, 2 for a draw. A move with no score ends every run.
fn rule_holds(rule: Adjudication, moves: &[(u16, i16)], white_first: bool) -> Option<(usize, u8)> {
    let (mut white, mut black, mut level) = (0, 0, 0);
    for (ply, &(_, score)) in moves.iter().enumerate() {
        if score == NO_SCORE {
            (white, black, level) = (0, 0, 0);
            continue;
        }
        let for_white = if (ply % 2 == 0) == white_first {
            i32::from(score)
        } else {
            -i32::from(score)
        };
        white = if for_white >= i32::from(rule.win_cp) {
            white + 1
        } else {
            0
        };
        black = if for_white <= -i32::from(rule.win_cp) {
            black + 1
        } else {
            0
        };
        level = if score.unsigned_abs() < rule.draw_cp.unsigned_abs() {
            level + 1
        } else {
            0
        };
        if rule.win_plies > 0 && white >= rule.win_plies {
            return Some((ply, 0));
        }
        if rule.win_plies > 0 && black >= rule.win_plies {
            return Some((ply, 1));
        }
        if rule.draw_plies > 0 && level >= rule.draw_plies {
            return Some((ply, 2));
        }
    }
    None
}

/// One seeded draw for a position in its game, apart for each salt.
fn chance(request: &Request, salt: u64, board: &Board, record: &GameRecord) -> u64 {
    splitmix64(request.shuffle_seed ^ salt ^ board.key() ^ record.seed.rotate_left(32)).0
}

/// Whether the selection by disagreement drops a position this far apart, by its own seeded draw.
fn agreed_away(request: &Request, gap: u16, board: &Board, record: &GameRecord) -> bool {
    request
        .disagreement_keep
        .is_some_and(|rule| !kept_at(gap, rule, chance(request, AGREE_SALT, board, record)))
}

/// Whether `draw` falls inside the gap between the mover's result and the chance the score gives
/// it at `slope`, so a position is skipped the more surely the more its two labels disagree.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "53 bits of the draw against a probability scaled to 53 bits"
)]
fn contradicts(slope: u16, score: i16, result: u8, draw: u64) -> bool {
    let target = match result {
        WIN => 1.0,
        DRAW => 0.5,
        _ => 0.0,
    };
    let gap = (target - logistic(f64::from(score) / f64::from(slope))).abs();
    (draw >> 11) < (gap * (1_u64 << 53) as f64) as u64
}

/// The logistic by arithmetic alone, a short series for the exponential raised by ten squarings.
/// A library's `exp` may differ in its last bit between hosts, and a bit here moves a record.
pub(super) fn logistic(x: f64) -> f64 {
    let y = -x.clamp(-40.0, 40.0) / 1024.0;
    let (mut term, mut sum) = (1.0, 1.0);
    for n in 1..=12 {
        term *= y / f64::from(n);
        sum += term;
    }
    for _ in 0..10 {
        sum *= sum;
    }
    1.0 / (1.0 + sum)
}

/// The network's input, its 768 piece-square features and the side to move, hashed: the record's
/// first 24 bytes are the pieces as the mover sees them, so the mover completes it.
pub(super) fn input_key(record: &[u8; RECORD_LEN], white_to_move: bool) -> u64 {
    let word = |i: usize| {
        let mut w = [0; 8];
        w.copy_from_slice(&record[i..i + 8]);
        u64::from_le_bytes(w)
    };
    let mix = |x: u64| splitmix64(x).0;
    mix(word(0) ^ mix(word(8) ^ mix(word(16) ^ u64::from(white_to_move))))
}

/// The cap's key: the network's input without the side to move, which the input's perspective
/// already holds, so a position and its colour-flipped mirror share one count.
pub(super) fn copy_key(record: &[u8; RECORD_LEN]) -> u64 {
    let word = |i: usize| {
        let mut w = [0; 8];
        w.copy_from_slice(&record[i..i + 8]);
        u64::from_le_bytes(w)
    };
    let mix = |x: u64| splitmix64(x).0;
    mix(word(0) ^ mix(word(8) ^ mix(word(16))))
}

/// Whether the report reads this key, 1 key in `n` by a hash apart from the key set's own, so a
/// sampled key's every copy is read and a sampled key set probes no denser than a whole one.
fn in_sample(key: u64, n: u32) -> bool {
    n == 1
        || splitmix64(key ^ 0x5851_f42d_4c95_7f2d)
            .0
            .is_multiple_of(u64::from(n))
}

/// The record stores White's result; the trainer reads the side to move's.
fn result_for_mover(outcome: u8, white_to_move: bool) -> u8 {
    match (outcome, white_to_move) {
        (2, _) => DRAW,
        (0, true) | (1, false) => WIN,
        _ => LOSS,
    }
}

#[cfg(test)]
mod tests {
    use cadence_core::position::Board;
    use cadence_dataset::trainer::{self, DRAW, LOSS, RECORD_LEN, WIN};

    use super::super::counts::CopyCounts;
    use super::{copy_key, in_sample, input_key, logistic, result_for_mover};

    /// The logistic is the library's to twelve places and, bit for bit, the value every host must
    /// reach, since one bit apart skips another record.
    #[test]
    fn the_logistic_is_the_same_bits_on_every_host() {
        for x in [-40.0, -3.5, -0.25, 0.0, 1.0, 7.75, 40.0] {
            let library = 1.0 / (1.0 + f64::exp(-x));
            assert!((logistic(x) - library).abs() < 1e-12, "{x}");
        }
        assert_eq!(logistic(0.0).to_bits(), 0.5_f64.to_bits());
        assert_eq!(
            [logistic(1.0).to_bits(), logistic(-3.5).to_bits()],
            [4_604_760_009_829_884_550, 4_584_105_896_703_732_481]
        );
    }

    /// White's result, turned to the side to move's.
    /// Two records whose second and third words differ so that a fold adding a constant between
    /// XORs would give them one key, as the first form of this key did, still get two.
    #[test]
    fn inputs_that_cancel_in_an_additive_fold_get_distinct_keys() {
        let golden = 0x9E37_79B9_7F4A_7C15_u64;
        let (first, second, third): (u64, u64, u64) = (
            0x0123_4567_89ab_cdef,
            0x0f0f_f0f0_0f0f_f0f0,
            0x1111_2222_3333_4444,
        );
        let moved = third ^ 0x80;
        let cancelled = second ^ third.wrapping_add(golden) ^ moved.wrapping_add(golden);
        let record = |words: [u64; 3]| {
            let mut r = [0_u8; RECORD_LEN];
            for (i, w) in words.iter().enumerate() {
                r[8 * i..8 * i + 8].copy_from_slice(&w.to_le_bytes());
            }
            r
        };
        let a = record([first, second, third]);
        let b = record([first, cancelled, moved]);
        assert_ne!(a, b);
        assert_ne!(input_key(&a, false), input_key(&b, false));
        assert_ne!(input_key(&a, false), input_key(&a, true));
    }

    #[test]
    fn the_result_is_the_movers() {
        assert_eq!(result_for_mover(0, true), WIN);
        assert_eq!(result_for_mover(0, false), LOSS);
        assert_eq!(result_for_mover(1, false), WIN);
        assert_eq!(result_for_mover(1, true), LOSS);
        assert_eq!(result_for_mover(2, true), DRAW);
    }

    /// A position and its colour-flipped mirror give the network one input, so they share one copy
    /// count; the report's key still tells them apart by the side to move.
    #[test]
    fn a_position_and_its_colour_flipped_mirror_share_one_count() {
        let record = |fen: &str| {
            let board = Board::from_fen(fen).expect("a legal position");
            trainer::encode(&board, 0, DRAW)
        };
        let white = record("4k3/8/8/8/8/2n5/4P3/4K3 w - - 0 1");
        let black = record("4k3/4p3/2N5/8/8/8/8/4K3 b - - 0 1");
        assert_eq!(
            white[..24],
            black[..24],
            "the mirror's input is not the same"
        );
        assert_eq!(copy_key(&white), copy_key(&black));
        assert_ne!(input_key(&white, true), input_key(&black, false));
        let mut counts = CopyCounts::new();
        assert!(counts.take(copy_key(&white), 1));
        assert!(
            !counts.take(copy_key(&black), 1),
            "the mirror took a second copy"
        );
    }

    /// The report's sample reads about one key in `n`, and every key at one.
    #[test]
    fn the_report_sample_reads_about_one_key_in_n() {
        let read = |n: u32| (0..1_000_000u64).filter(|&k| in_sample(k, n)).count();
        assert_eq!(read(1), 1_000_000);
        let sixteenth = read(16);
        assert!(
            (61_250..=63_750).contains(&sixteenth),
            "{sixteenth} of a million keys at 1 in 16"
        );
    }
}
