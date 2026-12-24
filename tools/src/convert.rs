// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns datasets of packed chunks into the trainer's position records. Every chunk is checked
//! against its manifest before a record is read, and the output directory is published whole or not
//! at all.

mod args;
mod binpack;
mod counts;
mod dataset;
mod filter;
mod plan;
mod report;
mod shuffle;
mod values;

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cadence_core::random::{Rng, splitmix64};
use cadence_dataset::durable::{self, Disk, Steps, UNSYNCED};
use cadence_dataset::sha256::{hex, sha256};
use cadence_dataset::stamp;
use cadence_dataset::values::{HANDCRAFTED, PROVEN, RESEARCHED};

use self::args::{USAGE, request_from};
use self::counts::{
    ByInput, Cap, CopyCounts, Counts, Decisions, Game, Kept, KeySet, PIECE_ROWS, copies, repeats,
    shard_of,
};
use self::dataset::{Dataset, check_listing, read_manifest};
use self::filter::{Candidate, VISIT_SALT, candidates, copies_of, keep};
use self::plan::{GamePlan, for_each_game, plan_games};
use self::report::{Beside, manifest, report, write_synced};
use self::values::{Source, Sources};

/// `unconfirmed` holds a message when the rename worked but the sync after it failed. The unit is
/// then in place, but a power cut could still lose it.
#[derive(Debug)]
pub struct Converted {
    pub unit: PathBuf,
    pub unconfirmed: Option<String>,
}

/// The rule that decides a game by its scores: one side at `win_cp` centipawns or more for
/// `win_plies` plies in a row, or every score under `draw_cp` for `draw_plies` in a row. A run of 0
/// plies turns that half off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adjudication {
    pub win_cp: i16,
    pub win_plies: usize,
    pub draw_cp: i16,
    pub draw_plies: usize,
}

/// How many binpack positions to keep. `Matched` keeps as many as were kept from everything read
/// before them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    Count(u64),
    Matched,
}

/// How a binpack stores a score. `Q` is an expected score from -1 to 1, times 32,000, and `Plain`
/// is the centipawns 660.6 Q / (1 - 0.9751875 Q^10), which reading turns back into Q.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Q,
    Plain,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub manifests: Vec<PathBuf>,
    pub out: PathBuf,
    pub every: u32,
    pub shuffle_seed: u64,
    pub standard_share: Option<u8>,
    pub score_cap: Option<i16>,
    pub swing_cap: Option<i16>,
    pub dedup: bool,
    /// The most training copies kept of one network input; the holdout keeps every copy. A position
    /// and its colour-flipped mirror are the same input, so they share one count.
    pub max_copies: Option<u8>,
    /// The report counts repeats across games, overlaps and copies of a network input from one key
    /// in this many and scales them up, which saves memory in a large conversion. Repeats within
    /// one game are always counted in full.
    pub report_sample: u32,
    /// A game is cut after the ply where its scores first meet the rule, in `adjudicate_share`
    /// percent of games. Its result stays the one it was played to.
    pub adjudicate: Option<Adjudication>,
    pub adjudicate_share: u8,
    /// The percent of positions kept at each piece count, and the SHA-256 of the file that says so.
    pub piece_keep: Option<([u8; PIECE_ROWS], String)>,
    /// The slope, in centipawns, that turns a score into a win chance. A position is then skipped
    /// at random, more often the further that chance is from the result its record would hold.
    pub contradiction_skip: Option<u16>,
    /// The size of the score a mate is kept at, with the mate's own sign. Without it, a position
    /// with a mate score is dropped, unless `proven` or `researched` replaces the score.
    pub mate_score: Option<i16>,
    /// A directory with one values file for each chunk. `values_scale` is in thousandths.
    pub values: Option<PathBuf>,
    pub values_scale: u16,
    /// The percent kept of positions whose score and value agree, and the gap, in thousandths of a
    /// win chance, from which every position is kept. Between the two the share rises in a straight
    /// line.
    pub disagreement_keep: Option<(u8, u16)>,
    /// From this gap up, in thousandths of a win chance, a training position is written twice.
    pub disagreement_copy: Option<u16>,
    /// A directory of the results the endgame tables prove, one file for each chunk. A proven
    /// result replaces the game's result and the score, which becomes `proven_score` for a win and
    /// 0 for a draw.
    pub proven: Option<PathBuf>,
    pub proven_score: Option<i16>,
    /// A directory of re-searched scores, one file for each chunk, each replacing a position's
    /// score. One that decides the game counts as a proven result if `proven_score` is given, and
    /// is dropped if not.
    pub researched: Option<PathBuf>,
    /// Read after the games and after `binpacks960`.
    pub binpacks: Vec<PathBuf>,
    pub binpack_take: Option<Take>,
    /// Binpack files of Chess960 games, read after the games and before `binpacks`. Their positions
    /// are counted with the games' Chess960 starts.
    pub binpacks960: Vec<PathBuf>,
    pub binpack960_take: Option<u64>,
    pub binpack960_scale: Option<Scale>,
    /// The records and their order are the same at any count.
    pub threads: usize,
    /// Counts the copies in this many parts, each in its own pass over the games, so that only one
    /// part is in memory at a time. The records are the same at any count.
    pub copy_shards: usize,
}

/// Each thread reads this many games before the batch is written out. That is a few hundred
/// thousand positions at most, so a batch stays small beside the converter's tables.
const BATCH_GAMES: usize = 256;

const NO_COMMIT: &str =
    "this binary was built with no commit known; convert runs only from a git checkout";

/// A manifest names the commit of the converter that wrote it, so a build that does not know its
/// own commit may not convert.
#[must_use]
fn build_refusal(commit_full: &str) -> Option<&'static str> {
    if commit_full.len() == 40 && commit_full.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(NO_COMMIT)
}

/// # Errors
///
/// Fails if this build knows no commit, the command line does not parse or the conversion fails.
/// Nothing is published then.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if let Some(why) = build_refusal(env!("CADENCE_TOOLS_COMMIT_FULL")) {
        return Err(why.to_string());
    }
    let request = request_from(args).map_err(|e| format!("{e}\n{USAGE}"))?;
    let converted = convert(&request, &mut Disk);
    let mut stdout = io::stdout().lock();
    let mut unexamined = vec![
        "the trainer's own reading of the records (the train crate's round trip)",
        "each game's ending and its regeneration (datagen verify's)",
        "each manifest row's games, plies and kinds (a chunk is held to its SHA-256 and its header)",
    ];
    unexamined.extend(UNSYNCED);
    let converted = match converted {
        Ok(converted) => converted,
        Err(e) => {
            for spot in &unexamined {
                let _ = writeln!(stdout, "  not examined: {spot}");
            }
            return Err(e);
        }
    };
    let unit = &converted.unit;
    let report = fs::read_to_string(unit.join("report.txt")).unwrap_or_default();
    let _ = write!(stdout, "{report}");
    for spot in unexamined {
        let _ = writeln!(stdout, "  not examined: {spot}");
    }
    let published = converted
        .unconfirmed
        .clone()
        .unwrap_or_else(|| format!("published {}", unit.display()));
    let _ = writeln!(stdout, "{published}");
    Ok(ExitCode::SUCCESS)
}

/// `steps` does the last syncs and the rename, so a test can make one fail or read their order.
///
/// # Errors
///
/// Fails if an input is refused, a chunk or a game appears twice, repeats pass `REPEAT_BAR`, a
/// record does not replay or a file cannot be written. Nothing is published then.
pub fn convert(request: &Request, steps: &mut dyn Steps) -> Result<Converted, String> {
    let sets = request
        .manifests
        .iter()
        .map(|m| read_manifest(m))
        .collect::<Result<Vec<_>, _>>()?;
    for set in &sets {
        check_listing(set)?;
    }
    let plan = plan_games(&sets, request.standard_share, request.every)?;
    fs::create_dir_all(&request.out).map_err(|e| format!("{}: {e}", request.out.display()))?;
    let staging = request.out.join(format!(".staging-{}", std::process::id()));
    fs::create_dir(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let converted = convert_into(request, &sets, &plan, &staging, steps);
    if converted.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    converted
}

fn visit(
    request: &Request,
    sets: &[Dataset],
    plan: &GamePlan,
    counts: &mut [[Counts; 2]],
    kept: &mut Kept,
) -> Result<(Sources, Vec<binpack::Read>), String> {
    let mut seen = KeySet::new();
    let sources = in_batches(request, sets, plan, |games| {
        let (read, found) = read_batch(request, games, counts.len())?;
        for (sums, ns) in counts.iter_mut().zip(&read) {
            for (sum, n) in sums.iter_mut().zip(ns) {
                sum.add(n);
            }
        }
        for (game, found) in games.iter().zip(found) {
            let at = |e: String| format!("{} game {}: {e}", game.chunk, game.record.index);
            let count = &mut counts[game.dataset][usize::from(game.record.kind)];
            for candidate in &found.map_err(at)? {
                keep(request, candidate, count, kept, &mut seen).map_err(at)?;
            }
        }
        Ok(())
    })?;
    let (games, rest) = counts.split_at_mut(sets.len());
    let Some([chess960, standard]) = rest.first_mut() else {
        return Ok((sources, Vec::new()));
    };
    let mut read = Vec::new();
    if let (Some(want), Some(scale)) = (request.binpack960_take, request.binpack960_scale) {
        let files = (request.binpacks960.as_slice(), true, scale);
        read.extend(binpack::visit(
            request, files, want, chess960, kept, &mut seen,
        )?);
    }
    if let Some(take) = request.binpack_take {
        // `Matched` counts everything kept so far, from the games and the Chess960 files, so these
        // files must be read last.
        let want = match take {
            Take::Count(n) => n,
            Take::Matched => games
                .iter()
                .flatten()
                .chain([&*chess960])
                .map(|c| c.train + c.holdout)
                .sum(),
        };
        let files = (request.binpacks.as_slice(), false, Scale::Q);
        read.extend(binpack::visit(
            request, files, want, standard, kept, &mut seen,
        )?);
    }
    Ok((sources, read))
}

/// Works out in advance which copies the cap keeps, in one pass over every game for each shard of
/// network inputs. Only one shard's table is in memory at a time, and the answers are the ones a
/// single table would give.
fn decide(
    request: &Request,
    sets: &[Dataset],
    plan: &GamePlan,
    cap: u8,
) -> Result<Vec<Decisions>, String> {
    let shards = request.copy_shards;
    let per_shard = plan.train_moves / u64::try_from(shards).unwrap_or(1);
    let mut all = Vec::with_capacity(shards);
    for shard in 0..shards {
        let mut table = CopyCounts::with_capacity(per_shard);
        let mut answers = Decisions::default();
        in_batches(request, sets, plan, |games| {
            let (_, found) = read_batch(request, games, sets.len())?;
            for (game, found) in games.iter().zip(found) {
                let found =
                    found.map_err(|e| format!("{} game {}: {e}", game.chunk, game.record.index))?;
                for p in found
                    .iter()
                    .filter(|p| !p.held && shard_of(p.copy, shards) == shard)
                {
                    for _ in 0..copies_of(request, p) {
                        let taken = table.take(p.copy, cap);
                        answers.push(taken);
                        if !taken {
                            break;
                        }
                    }
                }
            }
            Ok(())
        })?;
        all.push(answers);
    }
    Ok(all)
}

/// The sources returned have recorded every file they read, which the manifest's digests need.
fn in_batches(
    request: &Request,
    sets: &[Dataset],
    plan: &GamePlan,
    mut flush: impl FnMut(&[Game]) -> Result<(), String>,
) -> Result<Sources, String> {
    // A cap keeps the copies it meets first, so with one the games are visited in a seeded order.
    // In the datasets' own order it would favour whichever dataset was listed first.
    let order = request
        .max_copies
        .map(|_| splitmix64(request.shuffle_seed ^ VISIT_SALT).0);
    let mut sources = Sources {
        values: Source::new(request.values.as_deref(), HANDCRAFTED),
        proven: Source::new(request.proven.as_deref(), PROVEN),
        researched: Source::new(request.researched.as_deref(), RESEARCHED),
    };
    let full = request.threads.max(1) * BATCH_GAMES;
    let mut batch = Vec::with_capacity(full);
    for_each_game(sets, plan, order, &mut sources, |game| {
        batch.push(game);
        if batch.len() < full {
            return Ok(());
        }
        let flushed = flush(&batch);
        batch.clear();
        flushed
    })?;
    flush(&batch)?;
    Ok(sources)
}

type Found = Vec<Result<Vec<Candidate>, String>>;

/// Returns the games' candidates in the games' own order, so the records are the same at any thread
/// count.
fn read_batch(
    request: &Request,
    games: &[Game],
    sets: usize,
) -> Result<(Vec<[Counts; 2]>, Found), String> {
    let per = games.len().div_ceil(request.threads.max(1)).max(1);
    let read: Vec<std::thread::Result<(Vec<[Counts; 2]>, Found)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = games
            .chunks(per)
            .map(|part| {
                scope.spawn(move || {
                    let mut local = vec![[Counts::new(), Counts::new()]; sets];
                    let found = part
                        .iter()
                        .map(|game| {
                            let kind = usize::from(game.record.kind);
                            candidates(request, game, &mut local[game.dataset][kind])
                        })
                        .collect();
                    (local, found)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect()
    });
    let mut total = vec![[Counts::new(), Counts::new()]; sets];
    let mut all = Vec::with_capacity(games.len());
    for part in read {
        let (local, found) = part.map_err(|_| "a thread reading games panicked".to_string())?;
        for (sums, ns) in total.iter_mut().zip(&local) {
            for (sum, n) in sums.iter_mut().zip(ns) {
                sum.add(n);
            }
        }
        all.extend(found);
    }
    Ok((total, all))
}

fn beside<'a>(sources: &mut Sources, binpacks: &'a [binpack::Read]) -> Beside<'a> {
    Beside {
        values: sources.values.as_mut().map(Source::digest),
        proven: sources.proven.as_mut().map(Source::digest),
        researched: sources.researched.as_mut().map(Source::digest),
        binpacks,
    }
}

/// Every file is synced before the directory is renamed into place, and its parent is synced after.
/// A failure before the rename therefore publishes nothing.
fn convert_into(
    request: &Request,
    sets: &[Dataset],
    plan: &GamePlan,
    staging: &Path,
    steps: &mut dyn Steps,
) -> Result<Converted, String> {
    let buckets = staging.join("buckets");
    let binpacked = !request.binpacks.is_empty() || !request.binpacks960.is_empty();
    let rows = sets.len() + usize::from(binpacked);
    let mut counts = vec![[Counts::new(), Counts::new()]; rows];
    let counter = match request.max_copies {
        Some(cap) if request.copy_shards > 1 => Cap::Decided(decide(request, sets, plan, cap)?),
        Some(_) => Cap::Counted(CopyCounts::with_capacity(plan.train_moves)),
        None => Cap::Counted(CopyCounts::new()),
    };
    let mut kept = Kept::new(&buckets, request.shuffle_seed, counter)?;
    let (mut sources, binpacks) = visit(request, sets, plan, &mut counts, &mut kept)?;
    if let Cap::Decided(shards) = &kept.copies
        && !shards.iter().all(Decisions::spent)
    {
        return Err("a shard's copy decisions were not all read; nothing was published".into());
    }
    let (train_len, holdout_len) = (kept.train.len(), kept.holdout.len());
    if train_len == 0 {
        return Err("no training position is left after the filters; nothing was published".into());
    }
    if holdout_len == 0 {
        return Err(
            "no validation position is left after the filters; nothing was published".into(),
        );
    }
    kept.train_keys.sort_unstable();
    let overlap = kept
        .holdout_keys
        .iter()
        .filter(|k| kept.train_keys.binary_search(k).is_ok())
        .count();
    for inputs in kept.train_inputs.iter_mut().chain(&mut kept.holdout_inputs) {
        inputs.sort_unstable();
    }
    let in_training = |k: &u64| kept.train_inputs.iter().any(|t| t.binary_search(k).is_ok());
    let by_input: [ByInput; 2] = std::array::from_fn(|kind| {
        let (train, holdout) = (&kept.train_inputs[kind], &kept.holdout_inputs[kind]);
        ByInput {
            train: train.len(),
            holdout: holdout.len(),
            overlap: holdout.iter().filter(|k| in_training(k)).count(),
            train_repeats: repeats(train),
            holdout_repeats: repeats(holdout),
            copies: copies(train),
        }
    });
    let beside = beside(&mut sources, &binpacks);
    let report = report(sets, &counts, plan, overlap, &by_input, request, &beside);
    let Kept {
        train,
        holdout,
        train_keys,
        holdout_keys,
        train_inputs,
        holdout_inputs,
        copies,
    } = kept;
    drop((
        train_keys,
        holdout_keys,
        train_inputs,
        holdout_inputs,
        copies,
    ));
    let mut rng = Rng::new(request.shuffle_seed);
    let train_sha = train.drain(&staging.join("train.bin"), &mut rng)?;
    let holdout_sha = holdout.drain(&staging.join("holdout.bin"), &mut rng)?;
    fs::remove_dir(&buckets).map_err(|e| format!("{}: {e}", buckets.display()))?;
    write_synced(&staging.join("report.txt"), report.as_bytes())?;
    let manifest = manifest(
        request,
        sets,
        &counts,
        (train_len, holdout_len),
        (&train_sha, &holdout_sha),
        &report,
        &beside,
    );
    write_synced(&staging.join("MANIFEST.tsv"), manifest.as_bytes())?;
    let hashed = [
        ("train.bin", hex(&train_sha)),
        ("holdout.bin", hex(&holdout_sha)),
    ];
    let files = hashed.each_ref().map(|(name, sha)| (*name, sha.as_str()));
    let stamp = stamp::text(staging, &files)?;
    write_synced(&staging.join(stamp::FILE), stamp.as_bytes())?;
    let id = hex(&sha256(&[train_sha, holdout_sha].concat()))[..16].to_string();
    let unit = request.out.join(&id);
    if unit.exists() {
        return Err(format!("{} already holds this unit", unit.display()));
    }
    steps
        .sync_dir(staging)
        .map_err(|e| format!("{}: {e}", staging.display()))?;
    let published =
        durable::publish(steps, staging, &unit).map_err(|e| format!("{}: {e}", unit.display()))?;
    Ok(Converted {
        unconfirmed: published.note(&unit),
        unit,
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use cadence_core::chess960::dfrc_fen;
    use cadence_core::generate_legal;
    use cadence_core::position::Board;
    use cadence_core::random::Rng;
    use cadence_dataset::chunk::{Chunk, GameRecord, Header, chunk_name, encode_move};
    use cadence_dataset::durable::{Logged, Step};
    use cadence_dataset::sha256::{hex, sha256};

    use super::dataset::{check_provenance, read_manifest};
    use super::{Request, build_refusal, convert};

    #[test]
    fn a_conversion_runs_only_from_a_known_commit() {
        let full = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(build_refusal(full), None);
        let other = full.replace('0', "g");
        for unknown in ["unknown", "", "0123", other.as_str()] {
            let why = build_refusal(unknown).expect("refused");
            assert!(why.contains("no commit known"), "{unknown:?}");
        }
    }

    pub(super) fn test_header() -> Header {
        Header {
            commit: [1; 20],
            version: "0.0.0-test".to_string(),
            target: "test".to_string(),
            features: String::new(),
            nodes: 5_000,
            screen_nodes: 5_000,
            hash_mb: 16,
            random_plies: 8,
            window: 200,
            standard_share: 50,
            run_seed: 1,
            chunk_index: 0,
            games_planned: 2,
            host: "test".to_string(),
            start_time: 0,
            net_sha256: [0; 32],
            modified: 0,
            cfg_sha256: [0; 32],
            stand_pat_fail_soft: 0,
            table_margins: 0,
        }
    }

    /// Writes a dataset of two short games into `dir` and returns the request that converts it.
    fn fixture(dir: &Path) -> Request {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).expect("a scratch directory");
        let header = test_header();
        let games = [short_game(0, 3), short_game(1, 4)];
        let bytes = Chunk::bytes(&header, &games).expect("a chunk");
        let (name, digest) = (chunk_name(1, 0), hex(&sha256(&bytes)));
        std::fs::write(dir.join(&name), &bytes).expect("writes");
        std::fs::write(
            dir.join(format!("{name}.sha256")),
            format!("{digest}  {name}\n"),
        )
        .expect("writes");
        let manifest = dir.join("MANIFEST.tsv");
        let provenance = format!(
            "commit\t{}\nversion\t0.0.0-test\nnodes\t5000\nscreen-nodes\t5000\nhash\t16\n\
             random-plies\t8\nwindow\t200\nstandard-share\t50\nchunk-games\t2\n\
             run-seeds\t{:016x}\n",
            hex(&[1; 20]),
            1
        );
        let rows = format!("chunk\tsha256\n{name}\t{digest}\n");
        std::fs::write(&manifest, provenance + &rows).expect("writes");
        let out = dir.join("out");
        Request {
            manifests: vec![manifest],
            out,
            every: 10,
            shuffle_seed: 1,
            standard_share: None,
            score_cap: None,
            swing_cap: None,
            dedup: false,
            max_copies: None,
            report_sample: 1,
            adjudicate: None,
            adjudicate_share: 100,
            piece_keep: None,
            contradiction_skip: None,
            mate_score: None,
            values: None,
            values_scale: 1_000,
            disagreement_keep: None,
            disagreement_copy: None,
            proven: None,
            proven_score: None,
            researched: None,
            binpacks: Vec::new(),
            binpack_take: None,
            binpacks960: Vec::new(),
            binpack960_take: None,
            binpack960_scale: None,
            threads: 2,
            copy_shards: 1,
        }
    }

    /// A manifest names the stand pat only when it fails soft, so a missing line means it fails
    /// hard.
    #[test]
    fn a_header_and_its_manifest_agree_on_the_stand_pat() {
        let dir =
            std::env::temp_dir().join(format!("cadence-convert-stand-pat-{}", std::process::id()));
        let request = fixture(&dir);
        let manifest = &request.manifests[0];
        let hard = read_manifest(manifest).expect("reads");
        let text = std::fs::read_to_string(manifest).expect("reads");
        let named = text.replace("chunk-games\t", "stand-pat\tfail-soft\nchunk-games\t");
        std::fs::write(manifest, named).expect("writes");
        let soft = read_manifest(manifest).expect("reads");
        let _ = std::fs::remove_dir_all(&dir);
        let soft_header = Header {
            stand_pat_fail_soft: 1,
            ..test_header()
        };
        check_provenance(&hard, "c", &test_header()).expect("both fail hard");
        check_provenance(&soft, "c", &soft_header).expect("both fail soft");
        for (set, header) in [(&hard, &soft_header), (&soft, &test_header())] {
            let refused = check_provenance(set, "c", header);
            assert!(
                refused.is_err_and(|e| e.contains("stand-pat")),
                "a header and its manifest disagreeing on the stand pat were taken"
            );
        }
    }

    /// A manifest names the margins only when they read the table, so a missing line means they are
    /// static.
    #[test]
    fn a_header_and_its_manifest_agree_on_the_margins() {
        let dir =
            std::env::temp_dir().join(format!("cadence-convert-margins-{}", std::process::id()));
        let request = fixture(&dir);
        let manifest = &request.manifests[0];
        let fixed = read_manifest(manifest).expect("reads");
        let text = std::fs::read_to_string(manifest).expect("reads");
        let named = text.replace("chunk-games\t", "margins\ttable\nchunk-games\t");
        std::fs::write(manifest, named).expect("writes");
        let table = read_manifest(manifest).expect("reads");
        let _ = std::fs::remove_dir_all(&dir);
        let table_header = Header {
            table_margins: 1,
            ..test_header()
        };
        check_provenance(&fixed, "c", &test_header()).expect("both static");
        check_provenance(&table, "c", &table_header).expect("both read the table");
        for (set, header) in [(&fixed, &table_header), (&table, &test_header())] {
            let refused = check_provenance(set, "c", header);
            assert!(
                refused.is_err_and(|e| e.contains("margins")),
                "a header and its manifest disagreeing on the margins were taken"
            );
        }
    }

    #[test]
    fn a_failed_rename_publishes_nothing() {
        let dir = std::env::temp_dir().join(format!("cadence-convert-unit-{}", std::process::id()));
        let request = fixture(&dir);
        let out = request.out.clone();
        let failed = convert(&request, &mut Logged::failing_at(0));
        let left: Vec<PathBuf> = std::fs::read_dir(&out)
            .expect("lists")
            .map(|e| e.expect("an entry").path())
            .collect();
        let mut logged = Logged::default();
        let published = convert(&request, &mut logged);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failed.is_err(), "a failed rename was taken as published");
        assert_eq!(left, [] as [PathBuf; 0]);
        let unit = published
            .expect("the same request publishes once the rename works")
            .unit;
        let staging = out.join(format!(".staging-{}", std::process::id()));
        assert_eq!(
            logged.steps,
            [Step::Sync(staging), Step::Rename(unit), Step::Sync(out)],
            "the unit's entries synced before its rename, and its name after"
        );
    }

    #[test]
    fn a_failed_sync_publishes_nothing_before_the_rename_and_is_reported_after_it() {
        let dir = std::env::temp_dir().join(format!("cadence-convert-sync-{}", std::process::id()));
        let request = fixture(&dir);
        let before = convert(&request, &mut Logged::failing_sync(0));
        let left: Vec<PathBuf> = std::fs::read_dir(&request.out).map_or_else(
            |_| Vec::new(),
            |d| d.map(|e| e.expect("an entry").path()).collect(),
        );
        let after = convert(&request, &mut Logged::failing_sync(1));
        let landed = after
            .as_ref()
            .is_ok_and(|c| c.unit.join("train.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            before.is_err(),
            "a sync before the rename failed and a unit was published"
        );
        assert_eq!(left, [] as [PathBuf; 0]);
        let after = after.expect("published once the rename is made");
        assert!(landed, "the unit is not in place");
        let note = after.unconfirmed.expect("the failed sync is reported");
        assert!(note.contains("published, durability unconfirmed"), "{note}");
    }

    fn short_game(index: u32, seed: u64) -> GameRecord {
        let mut rng = Rng::new(seed);
        let mut board = Board::from_fen(&dfrc_fen(518, 518)).expect("the start");
        let (mut plies, mut moves) = (Vec::new(), Vec::new());
        for ply in 0..40 {
            let legal = generate_legal(&board);
            let Some(&m) = legal.as_slice().get(rng.below(legal.len().max(1))) else {
                break;
            };
            if ply < 8 {
                plies.push(encode_move(m));
            } else {
                moves.push((encode_move(m), 5));
            }
            board.play(m);
        }
        GameRecord {
            index,
            seed,
            kind: 1,
            white: 518,
            black: 518,
            plies,
            moves,
            outcome: 2,
            ending: 3,
            refused: 0,
        }
    }
}
