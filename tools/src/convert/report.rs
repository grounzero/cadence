// SPDX-License-Identifier: GPL-3.0-or-later

//! Makes the text of a conversion's report, which holds its counts, and of its manifest. The
//! manifest gives the SHA-256 of what was read, of both record files and of the report.

use super::Request;
use super::counts::{
    BUCKET, BUCKET_PIECES, ByInput, Counts, OUTPUT_BUCKETS, PIECE_ROWS, PLY_BAND, SPAN,
};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::Path;

use cadence_dataset::constants::{FIRST_PLY, LAST_PLY, RANDOM_MOVES};
use cadence_dataset::sha256::{hex, sha256};
use cadence_dataset::trainer::{DRAW, LOSS, WIN};

use super::binpack::{READ_AS, READ_PLAIN, Read};
use super::dataset::Dataset;
use super::plan::GamePlan;
use super::values::{SLOPE, TOP, percentile};
use super::{BINPACK_EVERY, Scale, Take};

pub(super) struct Beside<'a> {
    pub(super) values: Option<String>,
    pub(super) proven: Option<String>,
    pub(super) researched: Option<String>,
    pub(super) binpacks: &'a [Read],
}

/// `s` scales up the figures that were read from a sample, and `note` says so in the text.
#[expect(
    clippy::cast_precision_loss,
    reason = "a position count is far below 2^52"
)]
fn kind_lines(
    text: &mut String,
    name: &str,
    c: &Counts,
    request: &Request,
    (s, note): (usize, &str),
) {
    let _ = writeln!(
        text,
        "  {name} games {} visited {} kept {} train {} holdout {}",
        c.games,
        c.visited,
        c.train + c.holdout,
        c.train,
        c.holdout
    );
    let _ = writeln!(
        text,
        "  {name} games held out {} of {}",
        c.held_games, c.games
    );
    let _ = writeln!(
        text,
        "  {name} outside-plies-{FIRST_PLY}-{LAST_PLY} {} in-check {} noisy {} no-score {} mate {} \
         score-cap {} swing-cap {} repeated-dropped {}",
        c.outside, c.in_check, c.noisy, c.no_score, c.mate, c.capped, c.swung, c.repeated_dropped
    );
    // Deduplication reads every key, so the count across games is exact then and is not scaled.
    let (across, across_note) = if request.dedup {
        (c.across_games, "")
    } else {
        (c.across_games * s as u64, note)
    };
    let _ = writeln!(
        text,
        "  {name} repeated positions within-game {} across-games {across}{across_note}",
        c.within_game
    );
    if let Some(cap) = request.max_copies {
        let _ = writeln!(
            text,
            "  {name} training positions past {cap} copies of their network input, dropped: {}",
            c.past_copies
        );
    }
    for (label, bands) in [
        ("kept", &c.plies),
        ("exact-zero", &c.zeros),
        ("no-score", &c.unscored),
    ] {
        let row: Vec<String> = bands.iter().map(u64::to_string).collect();
        let _ = writeln!(
            text,
            "  {name} {label} by ply band of {PLY_BAND}: {}",
            row.join(" ")
        );
    }
    by_pieces(text, name, c);
    chosen_filters(text, name, c, request);
    let total: u64 = c.scores.iter().sum();
    let row: Vec<String> = c
        .scores
        .iter()
        .map(|&n| format!("{n} ({:.1}%)", 100.0 * n as f64 / total.max(1) as f64))
        .collect();
    let _ = writeln!(
        text,
        "  {name} score by {BUCKET} from -{SPAN} to {SPAN}, tails at each end: {}",
        row.join(" ")
    );
}

pub(super) fn report(
    sets: &[Dataset],
    counts: &[[Counts; 2]],
    plan: &GamePlan,
    overlap: usize,
    by_input: &[ByInput; 2],
    request: &Request,
    beside: &Beside,
) -> String {
    let mut text = String::new();
    let n = request.report_sample;
    // Figures read from a sample are scaled to the whole and marked, so that no one takes them for
    // exact counts.
    let (s, note) = if n > 1 {
        (n as usize, format!(" (1 in {n} keys, scaled)"))
    } else {
        (1, String::new())
    };
    for (name, kind) in ["uniform", "standard"].iter().zip(&plan.repeats) {
        let _ = writeln!(
            text,
            "{name} games repeating an earlier game from another seed, dropped: {} of {}",
            kind.dropped, kind.read
        );
    }
    for (set, kinds) in sets.iter().zip(counts) {
        let _ = writeln!(text, "dataset {}", set.manifest.display());
        for (name, c) in ["uniform", "standard"].iter().zip(kinds) {
            kind_lines(&mut text, name, c, request, (s, &note));
        }
    }
    for read in beside.binpacks {
        let _ = writeln!(text, "{}", read.line());
    }
    if let Some([uniform, standard]) = counts.get(sets.len()) {
        if !request.binpacks960.is_empty() {
            kind_lines(&mut text, "binpack960", uniform, request, (s, &note));
        }
        if !request.binpacks.is_empty() {
            kind_lines(&mut text, "binpack", standard, request, (s, &note));
        }
    }
    if request.max_copies.is_some() {
        let _ = writeln!(
            text,
            "copy counter sized for {} training positions, the chosen training games' moves",
            plan.train_moves
        );
    }
    if request.values.is_some() {
        disagreement(&mut text, counts, request);
    }
    sampled_figures(&mut text, overlap, by_input, s, &note);
    text
}

/// The numbers to give `--disagreement-keep` and `--disagreement-copy` are read from this line of a
/// conversion made without them.
fn disagreement(text: &mut String, counts: &[[Counts; 2]], request: &Request) {
    let mut all = vec![0_u64; TOP + 1];
    for c in counts.iter().flatten() {
        for (sum, n) in all.iter_mut().zip(&c.gaps) {
            *sum += n;
        }
    }
    let at: Vec<String> = [50, 75, 90, 95, 99]
        .iter()
        .map(|&p| format!("{p}% {}", percentile(&all, p)))
        .collect();
    let _ = writeln!(
        text,
        "disagreement of the kept records, in thousandths between the win chance of the score and \
         of the value scaled by {} per mille, at a slope of {SLOPE}: {} of {} records",
        request.values_scale,
        at.join(" "),
        all.iter().sum::<u64>()
    );
}

/// Each line is written only if its flag was given, so a flag that is not used leaves the report as
/// it was.
fn chosen_filters(text: &mut String, name: &str, c: &Counts, request: &Request) {
    if request.adjudicate.is_some() {
        let _ = writeln!(
            text,
            "  {name} adjudication rule held in games as a win {} as a draw {}, against the game's \
             result {}; games cut {}, positions after the cut dropped {}",
            c.rule_held[0], c.rule_held[1], c.rule_wrong, c.cut_games, c.after_cut
        );
    }
    if request.piece_keep.is_some() {
        let _ = writeln!(text, "  {name} thinned by piece count {}", c.thinned);
    }
    if request.contradiction_skip.is_some() {
        let _ = writeln!(text, "  {name} contradiction-skipped {}", c.contradicted);
    }
    if request.mate_score.is_some() {
        let _ = writeln!(text, "  {name} mates kept {}", c.mates_kept);
    }
    if request.disagreement_keep.is_some() {
        let _ = writeln!(text, "  {name} dropped as agreeing {}", c.agreed);
    }
    if request.disagreement_copy.is_some() {
        let _ = writeln!(text, "  {name} second copies {}", c.second_copies);
    }
    if request.researched.is_some() {
        let [labelled, decided] = c.researched;
        let _ = writeln!(
            text,
            "  {name} labelled by a re-searched score {labelled}, kept as a proven result from one \
             {decided}"
        );
    }
    if request.proven.is_some() {
        let [loss, draw, win] = c.proven;
        let (changed, mates) = (c.proven_changed, c.proven_mates);
        let _ = writeln!(
            text,
            "  {name} labelled by the tables: wins {win} draws {draw} losses {loss}, against the \
             game's result {changed}, mates among them {mates}"
        );
    }
}

/// The first two lines group piece counts as the network's output layers do, and the third gives
/// each piece count alone.
fn by_pieces(text: &mut String, name: &str, c: &Counts) {
    let (win, draw, loss) = (usize::from(WIN), usize::from(DRAW), usize::from(LOSS));
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    for b in 0..OUTPUT_BUCKETS {
        let rows =
            (2..PIECE_ROWS).filter(|&p| ((p - 2) / BUCKET_PIECES).min(OUTPUT_BUCKETS - 1) == b);
        let (mut r, mut d, mut magnitude) = ([0_u64; 3], [0_u64; 3], 0);
        for p in rows {
            for i in 0..3 {
                r[i] += c.results[p][i];
                d[i] += c.dropped[p][i];
            }
            magnitude += c.magnitudes[p];
        }
        let n: u64 = r.iter().sum();
        kept.push(format!(
            "{} {} {} {}",
            r[win],
            r[draw],
            r[loss],
            magnitude.checked_div(n).unwrap_or(0)
        ));
        dropped.push(format!("{} {} {}", d[0], d[1], d[2]));
    }
    let _ = writeln!(
        text,
        "  {name} kept by output bucket of {BUCKET_PIECES} pieces from 2, as win draw loss for the \
         mover and mean score magnitude: {}",
        kept.join("; ")
    );
    let _ = writeln!(
        text,
        "  {name} dropped by output bucket, as in-check noisy mate: {}",
        dropped.join("; ")
    );
    let exact: Vec<String> = (2..PIECE_ROWS)
        .map(|p| {
            format!(
                "{} {} {}",
                c.results[p][win], c.results[p][draw], c.results[p][loss]
            )
        })
        .collect();
    let _ = writeln!(
        text,
        "  {name} kept by pieces from 2 to {}, as win draw loss for the mover: {}",
        PIECE_ROWS - 1,
        exact.join("; ")
    );
}

/// `s` and `note` are as in `kind_lines`.
fn sampled_figures(
    text: &mut String,
    overlap: usize,
    by_input: &[ByInput; 2],
    s: usize,
    note: &str,
) {
    let _ = writeln!(
        *text,
        "holdout positions whose key is also in training: {}{note}",
        overlap * s
    );
    let input_overlap: usize = by_input.iter().map(|b| b.overlap).sum();
    let _ = writeln!(
        *text,
        "holdout positions whose network input (768 features and the side to move) is also in \
         training: {}{note}",
        input_overlap * s
    );
    for (name, b) in ["uniform", "standard"].iter().zip(by_input) {
        let _ = writeln!(
            *text,
            "{name} holdout positions whose network input is also in training: {} of {}{note}",
            b.overlap * s,
            b.holdout * s
        );
        let _ = writeln!(
            *text,
            "{name} repeats by network input within training {} of {}, within holdout {} of \
             {}{note}",
            b.train_repeats * s,
            b.train * s,
            b.holdout_repeats * s,
            b.holdout * s
        );
        let [one, few, some, many, most] = b.copies.map(|c| c * s as u64);
        let _ = writeln!(
            *text,
            "{name} training positions by copies of their network input: 1 {one} 2-8 {few} 9-64 \
             {some} 65-512 {many} over-512 {most}{note}"
        );
    }
}

pub(super) fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let failed = |e: io::Error| format!("{}: {e}", path.display());
    let mut file = File::create(path).map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)
}

/// Listed in a fixed order, which is not the order they are applied in.
fn filters(request: &Request, beside: &Beside) -> String {
    let (values, proven) = (beside.values.as_deref(), beside.proven.as_deref());
    let mut filters =
        format!("plies {FIRST_PLY}-{LAST_PLY}, not in check, not noisy, not no-score, not mate");
    if let Some(cap) = request.score_cap {
        let _ = write!(filters, ", score cap {cap}");
    }
    if let Some(cap) = request.swing_cap {
        let _ = write!(filters, ", swing cap {cap}");
    }
    if request.dedup {
        filters.push_str(", repeated positions dropped");
    }
    if let Some(cap) = request.max_copies {
        let _ = write!(
            filters,
            ", at most {cap} training copies of a network input"
        );
    }
    if let Some(rule) = request.adjudicate {
        let _ = write!(
            filters,
            ", {}% of games cut after {} cp over {} plies or under {} cp over {} plies, each result \
             its game's own",
            request.adjudicate_share, rule.win_cp, rule.win_plies, rule.draw_cp, rule.draw_plies
        );
    }
    if let Some((_, table)) = &request.piece_keep {
        let _ = write!(filters, ", kept by piece count from the table {table}");
    }
    if let Some(slope) = request.contradiction_skip {
        let _ = write!(
            filters,
            ", skipped by the gap between result and score at a slope of {slope}"
        );
    }
    if let Some(n) = request.mate_score {
        let _ = write!(filters, ", mate scores kept at {n}");
    }
    if let Some((floor, full)) = request.disagreement_keep {
        let _ = write!(
            filters,
            ", kept by disagreement from {floor}% to all at {full} thousandths"
        );
    }
    if let Some(bar) = request.disagreement_copy {
        let _ = write!(
            filters,
            ", a second training copy at {bar} thousandths of disagreement or more"
        );
    }
    if let Some(digest) = values {
        let _ = write!(
            filters,
            ", disagreement read at a slope of {SLOPE} against the values {digest} scaled by {} \
             per mille",
            request.values_scale
        );
    }
    if let Some(digest) = proven {
        let won = request.proven_score.unwrap_or(0);
        let _ = write!(
            filters,
            ", the tables' proven results {digest} as the targets they settle, mates among them, \
             a win's score {won}"
        );
    }
    if let Some(digest) = beside.researched.as_deref() {
        let decided = match request.proven_score {
            Some(n) => format!("a decided one a proven result at {n}"),
            None => "a decided one dropped as decided".to_string(),
        };
        let whose = if request.binpacks.is_empty() {
            ""
        } else {
            " in the games and in no binpack"
        };
        let _ = write!(
            filters,
            ", the re-searched scores {digest} as the labels of the scored positions they \
             hold{whose}, {decided}"
        );
    }
    filters.push_str(&binpack_filters(request));
    if request.report_sample > 1 {
        let _ = write!(
            filters,
            "; report figures by key and input from 1 key in {}",
            request.report_sample
        );
    }
    filters
}

fn binpack_filters(request: &Request) -> String {
    let mut text = String::new();
    if let (Some(n), Some(scale)) = (request.binpack960_take, request.binpack960_scale) {
        let read = match scale {
            Scale::Q => READ_AS,
            Scale::Plain => READ_PLAIN,
        };
        let _ = write!(
            text,
            ", Chess960 binpack positions kept up to {n} before any other binpack, each score \
             {read}, the ply window shifted by {RANDOM_MOVES} plies"
        );
    }
    if let Some(take) = request.binpack_take {
        let gave = if request.binpacks960.is_empty() {
            "the games"
        } else {
            "the games and the Chess960 binpacks"
        };
        let kept = match take {
            Take::Count(n) => n.to_string(),
            Take::Matched => format!("as many as {gave} gave"),
        };
        let _ = write!(
            text,
            ", binpack positions kept up to {kept}, each score {READ_AS}, the ply window \
             shifted by {RANDOM_MOVES} plies"
        );
    }
    text
}

pub(super) fn manifest(
    request: &Request,
    sets: &[Dataset],
    counts: &[[Counts; 2]],
    (train_len, holdout_len): (u64, u64),
    (train_sha, holdout_sha): (&[u8; 32], &[u8; 32]),
    report: &str,
    beside: &Beside,
) -> String {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "# cadence conversion manifest, written by cadence-tools convert"
    );
    let _ = writeln!(
        text,
        "converter-commit\t{}",
        env!("CADENCE_TOOLS_COMMIT_FULL")
    );
    let _ = writeln!(text, "converter-modified\t{}", env!("CADENCE_TOOLS_DIRTY"));
    let _ = writeln!(text, "shuffle-seed\t{:016x}", request.shuffle_seed);
    let _ = writeln!(
        text,
        "holdout\tgame number in its run modulo {}",
        request.every
    );
    if !beside.binpacks.is_empty() {
        let every = request.binpack_every.unwrap_or(BINPACK_EVERY);
        let _ = writeln!(
            text,
            "holdout-binpack\tone block of each {every} in a row, drawn from the seed and the file"
        );
    }
    let share = request
        .standard_share
        .map_or_else(|| "as generated".to_string(), |s| s.to_string());
    let _ = writeln!(text, "standard-share\t{share}");
    let filters = filters(request, beside);
    let _ = writeln!(text, "filters\t{filters}");
    for (set, kinds) in sets.iter().zip(counts) {
        let _ = writeln!(text, "source\t{}\t{}", set.manifest.display(), set.sha256);
        for (name, c) in ["uniform", "standard"].iter().zip(kinds) {
            let _ = writeln!(
                text,
                "kept\t{}\t{name}\t{}\t{}",
                set.manifest.display(),
                c.train,
                c.holdout
            );
        }
    }
    for read in beside.binpacks {
        let _ = writeln!(text, "{}", read.manifest_line());
    }
    if let Some(kinds) = counts.get(sets.len()) {
        let read = [
            !request.binpacks960.is_empty(),
            !request.binpacks.is_empty(),
        ];
        for ((name, c), _) in ["uniform", "standard"]
            .iter()
            .zip(kinds)
            .zip(read)
            .filter(|r| r.1)
        {
            let (train, holdout) = (c.train, c.holdout);
            let _ = writeln!(text, "kept\tbinpack\t{name}\t{train}\t{holdout}");
        }
    }
    let _ = writeln!(text, "file\ttrain.bin\t{}\t{}", hex(train_sha), train_len);
    let _ = writeln!(
        text,
        "file\tholdout.bin\t{}\t{}",
        hex(holdout_sha),
        holdout_len
    );
    let _ = writeln!(
        text,
        "file\treport.txt\t{}",
        hex(&sha256(report.as_bytes()))
    );
    text
}
