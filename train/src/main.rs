// SPDX-License-Identifier: GPL-3.0-or-later

//! Trains the engine's network, and exports one of its checkpoints as the file the engine loads.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bullet_lib::game::inputs::{Chess768, ChessBucketsMirrored};
use bullet_lib::game::outputs::MaterialCount;
use bullet_lib::nn::optimiser::{AdamW, AdamWParams};
use bullet_lib::nn::{InitSettings, Shape};
use bullet_lib::trainer::save::SavedFormat;
use bullet_lib::trainer::schedule::{TrainingSchedule, TrainingSteps, lr, wdl};
use bullet_lib::trainer::settings::LocalSettings;
use bullet_lib::value::ValueTrainerBuilder;
use bullet_lib::value::loader::DirectSequentialDataLoader;
use cadence_core::features::{KING_BUCKET, KING_BUCKETS, NUM_INPUTS};
use cadence_dataset::sha256::{hex, sha256};
use cadence_nnue::net::{QA, QB, SCALE};
use cadence_nnue::{HIDDEN, Inputs, Layout, OUTPUT_BUCKETS, Outputs, Provenance, WIDE, WIDER};
use cadence_train::data::{BOOK_HEADER, COMMIT_FILE, Check};
use cadence_train::export::BUCKETED_INPUT_CLIP;
use cadence_train::schedule;

const SUPERBATCHES: usize = 40;
const BATCH_SIZE: usize = 16_384;
const BATCHES_PER_SUPERBATCH: usize = 6_104;
/// The part of the training target that comes from the game's result. The search's score gives the
/// rest.
const RESULT_SHARE: f32 = 0.5;
/// Must not be a half: the overfit test checks that the two shares are not swapped, and at a half
/// swapping them changes nothing.
const OVERFIT_SHARE: f32 = 0.75;
const SAVE_RATE: usize = 10;
const THREADS: usize = 2;
/// The most loader threads a run may ask for.
const MAX_THREADS: usize = 64;
const BATCH_QUEUE: usize = 32;
/// The trainer scores validation positions one at a time, so this number bounds what each
/// checkpoint's validation costs.
const VALIDATION_POSITIONS: usize = 20_000;
/// One line of a book in this many is held out, as the converter holds out one game in ten.
const BOOK_EVERY: usize = 10;
/// How often the run's directory is searched for a new checkpoint.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// The overfit test's two schedules. The synthetic one is long enough to memorise a small set, and
/// the real one is only a short look at real data.
const SYNTHETIC_SEED: u64 = 1;
const SYNTHETIC_SUPERBATCHES: usize = 20;
const SYNTHETIC_BATCHES: usize = 256;
const REAL_SUPERBATCHES: usize = 4;
const REAL_BATCHES: usize = 437;

const COMMIT: &str = env!("CADENCE_TRAIN_COMMIT");
const DIRTY: &str = env!("CADENCE_TRAIN_DIRTY");

const USAGE: &str =
    "usage: cadence-train run --data FILE... --manifest FILE... --holdout FILE --out DIR --id NAME
           [--superbatches N] [--batches N] [--result-share F] [--validation-positions N]
           [--hidden 256|512|768] [--lr-schedule cosine|step] [--result-share-end F]
           [--from CHECKPOINT] [--lr-start F] [--inputs plain|mirrored|bucketed]
           [--outputs one|pieces] [--threads N] [--verify stamp|full]
       cadence-train validate --checkpoint DIR... --holdout FILE --manifest FILE...
           [--validation-positions N] [--result-share F] [--score-share F] [--verify stamp|full]
       cadence-train export --checkpoint DIR --manifest FILE --provenance NAME --out FILE
           [--scale-factor F]
       cadence-train book --in FILE --out FILE --seed HEX [--every N]
       cadence-train overfit --out DIR [--data FILE... --manifest FILE... [--verify stamp|full]]
       cadence-train eval --checkpoint DIR --fens FILE";

const RUN_OPTIONS: &[&str] = &[
    "--data",
    "--manifest",
    "--holdout",
    "--out",
    "--id",
    "--superbatches",
    "--batches",
    "--result-share",
    "--validation-positions",
    "--hidden",
    "--lr-schedule",
    "--result-share-end",
    "--from",
    "--lr-start",
    "--inputs",
    "--outputs",
    "--threads",
    "--verify",
];
const VALIDATE_OPTIONS: &[&str] = &[
    "--checkpoint",
    "--holdout",
    "--manifest",
    "--validation-positions",
    "--result-share",
    "--score-share",
    "--verify",
];
const EXPORT_OPTIONS: &[&str] = &[
    "--checkpoint",
    "--manifest",
    "--provenance",
    "--out",
    "--scale-factor",
];
const BOOK_OPTIONS: &[&str] = &["--in", "--out", "--seed", "--every"];
const OVERFIT_OPTIONS: &[&str] = &["--out", "--data", "--manifest", "--verify"];
const EVAL_OPTIONS: &[&str] = &["--checkpoint", "--fens"];
const REPEATED_OPTIONS: &[&str] = &["--data", "--manifest", "--checkpoint"];

/// Every trainer is built from these macros, so that a checkpoint is read back by the same
/// definition that wrote it. The order and the scales of the saved weights must be the ones the
/// engine's loader expects.
macro_rules! recipe {
    ($hidden:expr, $inputs:expr) => {{
        let hidden: usize = $hidden;
        ValueTrainerBuilder::default()
            .dual_perspective()
            .optimiser(AdamW)
            .inputs($inputs)
            .save_format(&[
                SavedFormat::id("l0w").round().quantise::<i16>(QA as i16),
                SavedFormat::id("l0b").round().quantise::<i16>(QA as i16),
                SavedFormat::id("l1w").round().quantise::<i16>(QB as i16),
                SavedFormat::id("l1b")
                    .round()
                    .quantise::<i16>((QA * QB) as i16),
            ])
            .loss_fn(|output, target| output.sigmoid().squared_error(target))
            .build(move |builder, stm_inputs, ntm_inputs| {
                let l0 = builder.new_affine("l0", NUM_INPUTS, hidden);
                let l1 = builder.new_affine("l1", 2 * hidden, 1);
                let stm_hidden = l0.forward(stm_inputs).screlu();
                let ntm_hidden = l0.forward(ntm_inputs).screlu();
                l1.forward(stm_hidden.concat(ntm_hidden))
            })
    }};
}

/// The king buckets come from the engine's own table, and each bucket trains its own columns plus a
/// set that all buckets share. A checkpoint's quantised file holds the two added together, but its
/// `raw.bin` holds only each bucket's own and lacks the shared ones.
macro_rules! bucketed_recipe {
    ($hidden:expr) => {{
        let hidden: usize = $hidden;
        ValueTrainerBuilder::default()
            .dual_perspective()
            .optimiser(AdamW)
            .inputs(ChessBucketsMirrored::new(KING_BUCKET))
            .save_format(&[
                SavedFormat::id("l0w")
                    .transform(|store, own| {
                        let all = store.get("l0f").values.f32().repeat(KING_BUCKETS);
                        own.into_iter().zip(all).map(|(a, b)| a + b).collect()
                    })
                    .round()
                    .quantise::<i16>(QA as i16),
                SavedFormat::id("l0b").round().quantise::<i16>(QA as i16),
                SavedFormat::id("l1w").round().quantise::<i16>(QB as i16),
                SavedFormat::id("l1b")
                    .round()
                    .quantise::<i16>((QA * QB) as i16),
            ])
            .loss_fn(|output, target| output.sigmoid().squared_error(target))
            .build(move |builder, stm_inputs, ntm_inputs| {
                let shape = Shape::new(hidden, NUM_INPUTS);
                let shared = builder.new_weights("l0f", shape, InitSettings::Zeroed);
                let mut l0 = builder.new_affine("l0", KING_BUCKETS * NUM_INPUTS, hidden);
                l0.weights = l0.weights + shared.repeat(KING_BUCKETS);
                let l1 = builder.new_affine("l1", 2 * hidden, 1);
                let stm_hidden = l0.forward(stm_inputs).screlu();
                let ntm_hidden = l0.forward(ntm_inputs).screlu();
                l1.forward(stm_hidden.concat(ntm_hidden))
            })
    }};
}

/// `MaterialCount` picks the output layer from the number of pieces, as the engine's
/// `output_bucket` does. `transpose` keeps each layer's weights together for the engine, where the
/// trainer would keep each input's together.
macro_rules! pieces_recipe {
    ($hidden:expr) => {{
        let hidden: usize = $hidden;
        ValueTrainerBuilder::default()
            .dual_perspective()
            .optimiser(AdamW)
            .inputs(ChessBucketsMirrored::new(KING_BUCKET))
            .output_buckets(MaterialCount::<OUTPUT_BUCKETS>)
            .save_format(&[
                SavedFormat::id("l0w")
                    .transform(|store, own| {
                        let all = store.get("l0f").values.f32().repeat(KING_BUCKETS);
                        own.into_iter().zip(all).map(|(a, b)| a + b).collect()
                    })
                    .round()
                    .quantise::<i16>(QA as i16),
                SavedFormat::id("l0b").round().quantise::<i16>(QA as i16),
                SavedFormat::id("l1w")
                    .transpose()
                    .round()
                    .quantise::<i16>(QB as i16),
                SavedFormat::id("l1b")
                    .round()
                    .quantise::<i16>((QA * QB) as i16),
            ])
            .loss_fn(|output, target| output.sigmoid().squared_error(target))
            .build(move |builder, stm_inputs, ntm_inputs, output_buckets| {
                let shape = Shape::new(hidden, NUM_INPUTS);
                let shared = builder.new_weights("l0f", shape, InitSettings::Zeroed);
                let mut l0 = builder.new_affine("l0", KING_BUCKETS * NUM_INPUTS, hidden);
                l0.weights = l0.weights + shared.repeat(KING_BUCKETS);
                let l1 = builder.new_affine("l1", 2 * hidden, OUTPUT_BUCKETS);
                let stm_hidden = l0.forward(stm_inputs).screlu();
                let ntm_hidden = l0.forward(ntm_inputs).screlu();
                l1.forward(stm_hidden.concat(ntm_hidden))
                    .select(output_buckets)
            })
    }};
}

/// Each layout gives the trainer a different type, so the body is written once here and compiled
/// for each.
macro_rules! with_recipe {
    ($layout:expr, $hidden:expr, |$trainer:ident| $body:expr) => {
        match $layout {
            Layout {
                inputs: Inputs::Plain,
                outputs: Outputs::One,
            } => {
                let mut $trainer = recipe!($hidden, Chess768);
                $body
            }
            Layout {
                inputs: Inputs::Mirrored,
                outputs: Outputs::One,
            } => {
                let mut $trainer = recipe!($hidden, ChessBucketsMirrored::default());
                $body
            }
            Layout {
                inputs: Inputs::Bucketed,
                outputs: Outputs::One,
            } => {
                let mut $trainer = bucketed_recipe!($hidden);
                $body
            }
            Layout {
                inputs: Inputs::Bucketed,
                outputs: Outputs::ByPieces,
            } => {
                let mut $trainer = pieces_recipe!($hidden);
                $body
            }
            Layout {
                outputs: Outputs::ByPieces,
                ..
            } => return Err(PIECES_ONLY_BUCKETED.to_string()),
        }
    };
}

const PIECES_ONLY_BUCKETED: &str = "--outputs pieces is built over --inputs bucketed alone";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        match args
            .first()
            .map(String::as_str)
            .and_then(cadence_train::help::text)
        {
            Some(text) => println!("{text}"),
            None => println!("{USAGE}"),
        }
        return ExitCode::SUCCESS;
    }
    let done = match args.split_first() {
        Some((name, words)) => dispatch(name, words),
        None => Err(USAGE.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cadence-train: {e}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(name: &str, words: &[String]) -> Result<(), String> {
    match name {
        "run" => run(&flags(name, RUN_OPTIONS, words)?),
        "export" => export(&flags(name, EXPORT_OPTIONS, words)?),
        "book" => book(&flags(name, BOOK_OPTIONS, words)?),
        "eval" => eval(&flags(name, EVAL_OPTIONS, words)?),
        "validate" => validate(&flags(name, VALIDATE_OPTIONS, words)?),
        "overfit" => overfit(&flags(name, OVERFIT_OPTIONS, words)?),
        _ => Err(USAGE.to_string()),
    }
}

type Flags = BTreeMap<String, Vec<String>>;

fn flags(command: &str, known: &[&str], args: &[String]) -> Result<Flags, String> {
    let mut out = Flags::new();
    let mut words = args.iter();
    while let Some(name) = words.next() {
        let value = words
            .next()
            .filter(|_| name.starts_with("--"))
            .ok_or_else(|| format!("`{name}` is not a flag with a value\n{USAGE}"))?;
        if !known.contains(&name.as_str()) {
            return Err(format!("`{command}` has no option `{name}`\n{USAGE}"));
        }
        let values = out.entry(name.clone()).or_default();
        if !values.is_empty() && !REPEATED_OPTIONS.contains(&name.as_str()) {
            return Err(format!("{name} is given more than once\n{USAGE}"));
        }
        values.push(value.clone());
    }
    Ok(out)
}

fn one<'a>(flags: &'a Flags, name: &str) -> Result<&'a str, String> {
    match flags.get(name).map(Vec::as_slice) {
        Some([value]) => Ok(value),
        _ => Err(format!("exactly one {name} is needed\n{USAGE}")),
    }
}

fn parsed<T: std::str::FromStr>(flags: &Flags, name: &str, default: T) -> Result<T, String> {
    match flags.get(name).map(Vec::as_slice) {
        None => Ok(default),
        Some([value]) => value
            .parse()
            .map_err(|_| format!("{name} {value} does not parse")),
        Some(_) => Err(format!("{name} is given more than once")),
    }
}

fn width_flag(flags: &Flags) -> Result<usize, String> {
    let hidden = parsed(flags, "--hidden", HIDDEN)?;
    if cadence_train::export::WIDTHS.contains(&hidden) {
        Ok(hidden)
    } else {
        Err(format!(
            "--hidden {hidden}, where the engine reads {HIDDEN}, {WIDE} or {WIDER}\n{USAGE}"
        ))
    }
}

fn layout_flag(flags: &Flags) -> Result<Layout, String> {
    let inputs = match flags.get("--inputs").map(Vec::as_slice) {
        None => Inputs::Plain,
        Some([name]) => cadence_train::data::inputs_named(name)
            .map_err(|e| format!("--inputs: {e}\n{USAGE}"))?,
        Some(_) => return Err(format!("--inputs is given more than once\n{USAGE}")),
    };
    let outputs = match flags.get("--outputs").map(Vec::as_slice) {
        None => Outputs::One,
        Some([name]) => cadence_train::data::outputs_named(name)
            .map_err(|e| format!("--outputs: {e}\n{USAGE}"))?,
        Some(_) => return Err(format!("--outputs is given more than once\n{USAGE}")),
    };
    if outputs == Outputs::ByPieces && inputs != Inputs::Bucketed {
        return Err(format!("{PIECES_ONLY_BUCKETED}\n{USAGE}"));
    }
    Ok(Layout { inputs, outputs })
}

fn clipped(clip: f32) -> AdamWParams {
    AdamWParams {
        min_weight: -clip,
        max_weight: clip,
        ..AdamWParams::default()
    }
}

/// Returns whether the rate falls in steps and not along the cosine.
fn stepped_flag(flags: &Flags) -> Result<bool, String> {
    match flags.get("--lr-schedule").map(Vec::as_slice) {
        None => Ok(false),
        Some([s]) if s == "cosine" => Ok(false),
        Some([s]) if s == "step" => Ok(true),
        _ => Err(format!("--lr-schedule is cosine or step\n{USAGE}")),
    }
}

fn training<LR: lr::LrScheduler>(
    id: &str,
    batches: usize,
    superbatches: usize,
    result_share: (f32, f32),
    lr_scheduler: LR,
) -> TrainingSchedule<LR, wdl::LinearWDL> {
    TrainingSchedule {
        net_id: id.to_string(),
        eval_scale: f32::from(i16::try_from(SCALE).unwrap_or(i16::MAX)),
        steps: TrainingSteps {
            batch_size: BATCH_SIZE,
            batches_per_superbatch: batches,
            start_superbatch: 1,
            end_superbatch: superbatches,
        },
        wdl_scheduler: schedule::share(result_share.0, result_share.1),
        lr_scheduler,
        save_rate: SAVE_RATE.min(superbatches),
    }
}

fn run(flags: &Flags) -> Result<(), String> {
    let started = Instant::now();
    // Must come before anything is built: a run may train only on the files its manifests name.
    let (verified, holdout) = checked_data(flags)?;
    stage("data verified", started);
    let out = one(flags, "--out")?;
    cadence_train::data::fresh_run(Path::new(out))?;
    let superbatches = parsed(flags, "--superbatches", SUPERBATCHES)?;
    let batches = parsed(flags, "--batches", BATCHES_PER_SUPERBATCH)?;
    let result_share = parsed(flags, "--result-share", RESULT_SHARE)?;
    let positions = parsed(flags, "--validation-positions", VALIDATION_POSITIONS)?;
    let share_end = parsed(flags, "--result-share-end", result_share)?;
    let threads = threads_flag(flags)?;
    let hidden = width_flag(flags)?;
    let stepped = stepped_flag(flags)?;
    let shares = [result_share, share_end];
    if superbatches == 0 || batches == 0 || shares.iter().any(|s| !(0.0..=1.0).contains(s)) {
        return Err(format!(
            "--superbatches and --batches must be positive and each result share in [0, 1]\n{USAGE}"
        ));
    }
    let lr_start = first_rate(flags, stepped)?;
    let layout = layout_flag(flags)?;
    let from = continued(flags, hidden, layout)?;
    let data: Vec<&str> = flags
        .get("--data")
        .map(|d| d.iter().map(String::as_str).collect())
        .ok_or_else(|| format!("run needs --data\n{USAGE}"))?;
    let id = one(flags, "--id")?;
    let holdout_name = one(flags, "--holdout")?;
    record_run(Path::new(out), &verified, share_end, layout)?;

    let stop = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (stop, out, id) = (Arc::clone(&stop), PathBuf::from(out), id.to_string());
        std::thread::spawn(move || watch(&out, &id, hidden, layout, &stop))
    };
    println!("settings: data {data:?}, manifests {verified:?}, holdout {holdout_name:?}");
    let (inputs, outputs) = (layout.inputs, layout.outputs);
    println!("settings: hidden {hidden}, inputs {inputs:?}, outputs {outputs:?}, from {from:?}");
    println!("settings: validation positions {positions}");
    println!("loader threads: {threads}");
    let settings = LocalSettings {
        threads,
        test_set: None,
        output_directory: out,
        batch_queue_size: BATCH_QUEUE,
    };
    let loader = DirectSequentialDataLoader::new(&data);
    let (sb, share) = (superbatches, (result_share, share_end));
    // The trainer is freed when this macro ends, before the checkpoints are read back, each into a
    // trainer of its own.
    with_recipe!(layout, hidden, |trainer| {
        // A wide net's output weights have a tighter limit, because at the optimiser's own the sum
        // of the quantised ones could pass what the engine's loader allows.
        if let Some(clip) = cadence_train::export::output_clip(hidden) {
            trainer
                .optimiser
                .set_params_for_weight("l1w", clipped(clip));
        }
        // A saved weight is one of a bucket's own plus one of the shared ones, so both have the
        // same limit.
        if layout.inputs == Inputs::Bucketed {
            for weights in ["l0w", "l0f"] {
                trainer
                    .optimiser
                    .set_params_for_weight(weights, clipped(BUCKETED_INPUT_CLIP));
            }
        }
        if let Some(checkpoint) = &from {
            trainer.load_from_checkpoint(&checkpoint.to_string_lossy());
        }
        if stepped {
            let lr = schedule::stepped(sb);
            trainer.run(&training(id, batches, sb, share, lr), &settings, &loader);
        } else {
            let lr = schedule::cosine_from(lr_start, sb);
            trainer.run(&training(id, batches, sb, share, lr), &settings, &loader);
        }
    });
    stage("trained", started);
    stop.store(true, Ordering::Relaxed);
    let mut seen = watcher
        .join()
        .map_err(|_| "the checkpoint watcher panicked".to_string())?;
    let save_rate = SAVE_RATE.min(superbatches);
    let checkpoints: Vec<PathBuf> = (1..=superbatches)
        .filter(|sb| sb % save_rate == 0 || *sb == superbatches)
        .map(|sb| Path::new(out).join(format!("{id}-{sb}")))
        .collect();
    let dir = Path::new(out);
    let checked =
        cadence_train::checkpoint::check_all(dir, id, hidden, layout, &checkpoints, &mut seen)?;
    println!("checkpoints: {checked} loaded as an export would load them, every one the run saved");
    stage("checkpoints checked", started);
    let validated = validation(&checkpoints, holdout, positions, share_end, share_end);
    stage("validated", started);
    validated
}

/// Writes into the run's directory what a later export or validation must know about the run.
fn record_run(
    out: &Path,
    verified: &[&Path],
    share_end: f32,
    layout: Layout,
) -> Result<(), String> {
    if COMMIT.len() != 40 || DIRTY != "0" {
        return Err(format!(
            "a net names the commit that trained it, and this build's is {COMMIT} (modified {DIRTY})"
        ));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let commit_file = out.join(COMMIT_FILE);
    std::fs::write(&commit_file, format!("{COMMIT}\n"))
        .map_err(|e| format!("{}: {e}", commit_file.display()))?;
    cadence_train::data::record_manifests(out, verified)?;
    // If the share moves during the run, the one it ends on is recorded, and validation scores with
    // that one.
    cadence_train::data::record_result_share(out, share_end)?;
    cadence_train::data::record_inputs(out, layout.inputs)?;
    cadence_train::data::record_outputs(out, layout.outputs)
}

fn checked_data(flags: &Flags) -> Result<(Vec<&Path>, &Path), String> {
    let manifests: Vec<&Path> = flags
        .get("--manifest")
        .map(|m| m.iter().map(Path::new).collect())
        .ok_or_else(|| {
            format!("run needs --manifest, the manifest of the data it trains on\n{USAGE}")
        })?;
    let data_paths: Vec<&Path> = flags
        .get("--data")
        .map(|d| d.iter().map(Path::new).collect())
        .ok_or_else(|| format!("run needs --data\n{USAGE}"))?;
    let check = check_flag(flags)?;
    let (verified, read) = cadence_train::data::matched_by(&data_paths, &manifests, check)?;
    let holdout = Path::new(one(flags, "--holdout")?);
    let holdout_read = cadence_train::data::verify_holdout_by(holdout, &verified, check)
        .map_err(|e| format!("{e}, and only a manifest naming a --data file counts"))?;
    println!(
        "data check: {check:?}, {} of {} files read to hash",
        read + usize::from(holdout_read),
        data_paths.len() + 1
    );
    Ok((verified, holdout))
}

/// Prints the seconds since the run started, so that the time spent outside training can be read
/// from the log alone.
fn stage(name: &str, started: Instant) {
    println!("stage {name}: {:.1} s", started.elapsed().as_secs_f64());
}

fn check_flag(flags: &Flags) -> Result<Check, String> {
    match flags.get("--verify").map(Vec::as_slice) {
        None => Ok(Check::Stamp),
        Some([v]) if v == "stamp" => Ok(Check::Stamp),
        Some([v]) if v == "full" => Ok(Check::Full),
        Some(_) => Err(format!("--verify takes stamp or full, once\n{USAGE}")),
    }
}

fn threads_flag(flags: &Flags) -> Result<usize, String> {
    let threads = parsed(flags, "--threads", THREADS)?;
    if (1..=MAX_THREADS).contains(&threads) {
        Ok(threads)
    } else {
        Err(format!(
            "--threads {threads}, where a run takes 1 to {MAX_THREADS}\n{USAGE}"
        ))
    }
}

fn first_rate(flags: &Flags, stepped: bool) -> Result<f32, String> {
    let rate = parsed(flags, "--lr-start", schedule::INITIAL_LR)?;
    if flags.contains_key("--lr-start") && stepped {
        return Err(format!(
            "--lr-start sets the cosine's first rate, not the steps'\n{USAGE}"
        ));
    }
    if rate > schedule::FINAL_LR && rate <= schedule::INITIAL_LR {
        Ok(rate)
    } else {
        Err(format!(
            "--lr-start {rate}, where a first rate is above {} and at most {}\n{USAGE}",
            schedule::FINAL_LR,
            schedule::INITIAL_LR
        ))
    }
}

/// The run starts from this checkpoint's weights and optimiser state, so it must have the width and
/// the layout the run trains.
fn continued(flags: &Flags, hidden: usize, layout: Layout) -> Result<Option<PathBuf>, String> {
    let Some(checkpoint) = flags.get("--from").and_then(|v| v.first()) else {
        return Ok(None);
    };
    let checkpoint = PathBuf::from(checkpoint);
    saved(std::slice::from_ref(&checkpoint))?;
    let trained = cadence_train::data::run_layout(checkpoint.parent().unwrap_or(Path::new(".")))?;
    let width = width(&checkpoint, trained)?;
    if width != hidden {
        Err(format!(
            "{} was trained at {width} units and this run is at {hidden}",
            checkpoint.display()
        ))
    } else if trained != layout {
        Err(format!(
            "{} was trained with {trained:?} and this run is with {layout:?}",
            checkpoint.display()
        ))
    } else {
        Ok(Some(checkpoint))
    }
}

/// Ends the whole process at the first checkpoint the engine's loader refuses, because every step
/// after it would train a net that cannot be used.
fn watch(
    out: &Path,
    id: &str,
    hidden: usize,
    layout: Layout,
    stop: &AtomicBool,
) -> BTreeSet<PathBuf> {
    let mut seen = BTreeSet::new();
    while !stop.load(Ordering::Relaxed) {
        let checked = cadence_train::checkpoint::check_saved(out, id, hidden, layout, &mut seen);
        if let Err(e) = checked {
            eprintln!("cadence-train: {e}");
            std::process::exit(1);
        }
        std::thread::sleep(WATCH_EVERY);
    }
    seen
}

fn validate(flags: &Flags) -> Result<(), String> {
    let checkpoints: Vec<PathBuf> = flags
        .get("--checkpoint")
        .map(|c| c.iter().map(PathBuf::from).collect())
        .ok_or_else(|| format!("validate needs --checkpoint\n{USAGE}"))?;
    let manifests: Vec<&Path> = flags
        .get("--manifest")
        .map(|m| m.iter().map(Path::new).collect())
        .ok_or_else(|| format!("validate needs --manifest, the holdout's manifest\n{USAGE}"))?;
    let holdout = Path::new(one(flags, "--holdout")?);
    cadence_train::data::verify_holdout_by(holdout, &manifests, check_flag(flags)?)?;
    let positions = parsed(flags, "--validation-positions", VALIDATION_POSITIONS)?;
    let given = match flags.get("--result-share").map(Vec::as_slice) {
        None => None,
        Some([value]) => Some(
            value
                .parse()
                .map_err(|_| format!("--result-share {value} does not parse"))?,
        ),
        Some(_) => return Err("--result-share is given more than once".to_string()),
    };
    saved(&checkpoints)?;
    let mut shares = checkpoints.iter().map(|c| {
        let run = c.parent().unwrap_or(Path::new("."));
        cadence_train::data::run_result_share(run, given)
    });
    let result_share = shares.next().ok_or("no checkpoint")??;
    for share in shares {
        if share?.to_bits() != result_share.to_bits() {
            return Err("the checkpoints' runs recorded different result shares".to_string());
        }
    }
    let score = match flags.get("--score-share").map(Vec::as_slice) {
        None => None,
        Some([value]) => Some(
            value
                .parse()
                .map_err(|_| format!("--score-share {value} does not parse"))?,
        ),
        Some(_) => return Err("--score-share is given more than once".to_string()),
    };
    let scored = cadence_train::validate::score_share(result_share, score)?;
    validation(&checkpoints, holdout, positions, scored, result_share)
}

/// The trainer writes an `optimiser_state` directory into every checkpoint it saves.
fn saved(checkpoints: &[PathBuf]) -> Result<(), String> {
    match checkpoints
        .iter()
        .find(|c| !c.join("optimiser_state").is_dir())
    {
        Some(missing) => Err(format!(
            "{} is not a checkpoint the trainer saved",
            missing.display()
        )),
        None => Ok(()),
    }
}

/// Each checkpoint needs a trainer of its own, because the trainer keeps the first weights it
/// evaluates with.
fn validation(
    checkpoints: &[PathBuf],
    holdout: &Path,
    positions: usize,
    result_share: f32,
    run_share: f32,
) -> Result<(), String> {
    let bytes = std::fs::read(holdout).map_err(|e| format!("{}: {e}", holdout.display()))?;
    let examples = bytes
        .as_chunks::<{ cadence_dataset::trainer::RECORD_LEN }>()
        .0
        .iter()
        .take(positions)
        .map(cadence_train::validate::example)
        .collect::<Result<Vec<_>, String>>()
        .map_err(|e| format!("{}: {e}", holdout.display()))?;
    if examples.is_empty() {
        return Err(format!("{} holds no record", holdout.display()));
    }
    saved(checkpoints)?;
    let scale = f32::from(i16::try_from(SCALE).unwrap_or(i16::MAX));
    let n = u32::try_from(examples.len()).unwrap_or(u32::MAX);
    let mut misread = Vec::new();
    for checkpoint in checkpoints {
        let run = checkpoint.parent().unwrap_or(Path::new("."));
        let layout = cadence_train::data::run_layout(run)?;
        let (loss, shared) = with_recipe!(layout, width(checkpoint, layout)?, |trainer| {
            trainer.load_from_checkpoint(&checkpoint.to_string_lossy());
            let loss = examples
                .iter()
                .map(|e| {
                    cadence_train::validate::loss(trainer.eval(&e.fen), e, result_share, scale)
                })
                .sum::<f64>()
                / f64::from(n);
            // The raw file holds only the buckets' own columns, so the shared ones are read from
            // the trainer.
            let shared = (layout.inputs == Inputs::Bucketed).then(|| {
                trainer
                    .optimiser
                    .cpu_weights()
                    .ok()
                    .map(|w| w.get("l0f").values.f32().to_vec())
            });
            (loss, shared)
        });
        let superbatch = checkpoint
            .file_name()
            .and_then(|name| name.to_string_lossy().rsplit('-').next()?.parse().ok());
        let log = std::fs::read_to_string(checkpoint.join("log.txt")).unwrap_or_default();
        let training = superbatch
            .and_then(|sb| cadence_train::validate::training_loss(&log, sb))
            .map_or_else(|| "not logged".to_string(), |t| format!("{t:.6}"));
        let file = checkpoint.join("quantised.bin");
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let held = cadence_train::validate::quantised_check(
            &bytes,
            layout,
            &examples,
            result_share,
            scale,
            loss,
        );
        let quantised = held
            .as_ref()
            .map_or_else(|_| "outside the bar".to_string(), |q| format!("{q:.6}"));
        println!(
            "validation: {}: training loss {training}, validation loss {loss:.6}, quantised \
             {quantised} over {n} holdout positions, {}",
            checkpoint.display(),
            cadence_train::validate::score_note(result_share, run_share)
        );
        if let Err(e) = held {
            misread.push(format!("{}: {e}", checkpoint.display()));
        }
        if let Some(shared) = shared
            && let Err(e) = write_folded(checkpoint, &bytes, shared.as_deref(), layout.outputs)
        {
            misread.push(format!("{}: {e}", checkpoint.display()));
        }
    }
    if !misread.is_empty() {
        return Err(misread.join("\n"));
    }
    Ok(())
}

/// Writes the unquantised file that `cadence-tools forward` reads for a bucketed net. The trainer's
/// own raw file will not do, because it leaves out the shared columns.
fn write_folded(
    checkpoint: &Path,
    quantised: &[u8],
    shared: Option<&[f32]>,
    outputs: Outputs,
) -> Result<(), String> {
    let shared = shared.ok_or("the shared columns could not be read back from the device")?;
    let path = checkpoint.join("raw.bin");
    let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let folded = cadence_train::export::fold_shared_with(quantised, &raw, shared, outputs)
        .map_err(|e| e.to_string())?;
    let out = checkpoint.join(cadence_train::export::FOLDED);
    std::fs::write(&out, folded).map_err(|e| format!("{}: {e}", out.display()))?;
    println!(
        "  {}: the raw weights with the shared columns added, each first-layer weight quantising \
         to the checkpoint's own",
        out.display()
    );
    Ok(())
}

fn export(flags: &Flags) -> Result<(), String> {
    let checkpoint = PathBuf::from(one(flags, "--checkpoint")?);
    let manifest_path = one(flags, "--manifest")?;
    let provenance = match one(flags, "--provenance")? {
        "self-play" => Provenance::SelfPlay,
        "canary" => Provenance::Canary,
        name => Provenance::External(name.to_string()),
    };
    let out = PathBuf::from(one(flags, "--out")?);
    if out.exists() {
        return Err(format!(
            "{} exists, and an export never replaces a net",
            out.display()
        ));
    }
    let read = |path: &Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    let mut quantised = read(&checkpoint.join("quantised.bin"))?;
    let factor = match flags.get("--scale-factor").and_then(|v| v.first()) {
        Some(value) => match value.parse::<f32>() {
            Ok(f) if f.is_finite() && f > 0.0 => Some(f),
            _ => {
                return Err(format!(
                    "--scale-factor {value}, where a factor is above 0\n{USAGE}"
                ));
            }
        },
        None => None,
    };
    let run = checkpoint.parent().unwrap_or(Path::new("."));
    let layout = cadence_train::data::run_layout(run)?;
    if let Some(factor) = factor {
        let raw = read(&checkpoint.join("raw.bin"))?;
        let folded = cadence_train::export::fold(&quantised, &raw, layout, factor);
        quantised = folded.map_err(|e| e.to_string())?;
    }
    let commit_file = run.join(COMMIT_FILE);
    let trainer = String::from_utf8_lossy(&read(&commit_file)?)
        .trim()
        .to_string();
    let manifest = read(Path::new(manifest_path))?;
    cadence_train::data::verify_export(run, &manifest)?;
    let net = cadence_train::export::export(&quantised, layout, provenance, &trainer, &manifest)
        .map_err(|e| e.to_string())?;
    std::fs::write(&out, net.to_bytes()).map_err(|e| format!("{}: {e}", out.display()))?;
    let Layout { inputs, outputs } = layout;
    println!(
        "{}: {inputs:?} inputs, {outputs:?} output, provenance {}, trainer {}, manifest {}",
        out.display(),
        net.provenance(),
        net.trainer(),
        hex(&net.manifest())
    );
    if let Some(factor) = factor {
        println!(
            "  output weights and bias scaled by {factor} from the unquantised weights, quantised \
             once; the file does not record the factor"
        );
    }
    Ok(())
}

fn short_schedule(
    id: &str,
    superbatches: usize,
    batches: usize,
) -> TrainingSchedule<lr::CosineDecayLR, wdl::LinearWDL> {
    let lr = schedule::cosine(superbatches);
    TrainingSchedule {
        save_rate: superbatches,
        ..training(
            id,
            batches,
            superbatches,
            (OVERFIT_SHARE, OVERFIT_SHARE),
            lr,
        )
    }
}

/// Meant to run before a full training run. A synthetic set that is not memorised fails the
/// command, but the reading of real data does not.
fn overfit(flags: &Flags) -> Result<(), String> {
    use cadence_train::overfit::{
        REAL_SAMPLE, constant_loss, first_records, real_reading, synthetic, synthetic_bar,
    };
    let out = PathBuf::from(one(flags, "--out")?);
    let real: Option<Vec<String>> = match (flags.get("--data"), flags.get("--manifest")) {
        (None, None) if flags.contains_key("--verify") => {
            return Err(format!("overfit reads --verify only with --data\n{USAGE}"));
        }
        (None, None) => None,
        (Some(data), Some(manifests)) => {
            let paths: Vec<&Path> = data.iter().map(Path::new).collect();
            let manifests: Vec<&Path> = manifests.iter().map(Path::new).collect();
            cadence_train::data::matched_by(&paths, &manifests, check_flag(flags)?)?;
            Some(data.clone())
        }
        _ => {
            return Err(format!(
                "overfit takes --data and --manifest together, or neither\n{USAGE}"
            ));
        }
    };
    if out.exists() {
        return Err(format!(
            "{} exists, and the overfit test starts in a fresh directory",
            out.display()
        ));
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let dir = out.to_string_lossy().into_owned();
    let settings = LocalSettings {
        threads: THREADS,
        test_set: None,
        output_directory: &dir,
        batch_queue_size: BATCH_QUEUE,
    };
    let scale = f32::from(i16::try_from(SCALE).unwrap_or(i16::MAX));
    let records = synthetic(SYNTHETIC_SEED);
    let file = out.join("synthetic.bin");
    std::fs::write(&file, records.concat()).map_err(|e| format!("{}: {e}", file.display()))?;
    let examples = records
        .iter()
        .map(cadence_train::validate::example)
        .collect::<Result<Vec<_>, String>>()?;
    let mut failed = Vec::new();
    let mut trainer = recipe!(HIDDEN, Chess768);
    let schedule = short_schedule("synthetic", SYNTHETIC_SUPERBATCHES, SYNTHETIC_BATCHES);
    let path = file.to_string_lossy().into_owned();
    trainer.run(
        &schedule,
        &settings,
        &DirectSequentialDataLoader::new(&[path.as_str()]),
    );
    // Must come after training, because the trainer keeps the first weights it evaluates with.
    let outputs: Vec<f32> = examples.iter().map(|e| trainer.eval(&e.fen)).collect();
    drop(trainer);
    match synthetic_bar(&outputs, &examples, OVERFIT_SHARE, scale) {
        Ok(r) => println!(
            "overfit: the synthetic set is memorised, {:.4} at worst from its target and {:.4} on \
             average from the swapped reading",
            r.worst, r.swapped
        ),
        Err(e) => failed.push(e),
    }
    if let Some(data) = real {
        let data: Vec<&str> = data.iter().map(String::as_str).collect();
        let mut trainer = recipe!(HIDDEN, Chess768);
        let schedule = short_schedule("real", REAL_SUPERBATCHES, REAL_BATCHES);
        trainer.run(
            &schedule,
            &settings,
            &DirectSequentialDataLoader::new(&data),
        );
        drop(trainer);
        let log = out
            .join(format!("real-{REAL_SUPERBATCHES}"))
            .join("log.txt");
        let text = std::fs::read_to_string(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let logged = cadence_train::validate::training_loss(&text, REAL_SUPERBATCHES)
            .ok_or_else(|| format!("{} logs no loss for its last superbatch", log.display()))?;
        let paths: Vec<&Path> = data.iter().map(Path::new).collect();
        let sample = first_records(&paths, REAL_SAMPLE)?;
        let constant = constant_loss(&sample, OVERFIT_SHARE, scale);
        println!(
            "overfit: {} over {} records",
            real_reading(logged, constant),
            sample.len()
        );
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}

/// The hash of the manifest written here goes into the header of a net trained on these records.
fn book(flags: &Flags) -> Result<(), String> {
    let input = one(flags, "--in")?;
    let out = PathBuf::from(one(flags, "--out")?);
    let seed_text = one(flags, "--seed")?;
    let seed =
        u64::from_str_radix(seed_text, 16).map_err(|_| format!("--seed {seed_text} is not hex"))?;
    let every = parsed(flags, "--every", BOOK_EVERY)?;
    let manifest_path = PathBuf::from(format!("{}.manifest", out.display()));
    let holdout_path = PathBuf::from(format!("{}.holdout", out.display()));
    for path in [&out, &holdout_path, &manifest_path] {
        if path.exists() {
            return Err(format!(
                "{} exists, and a conversion never replaces one",
                path.display()
            ));
        }
    }
    let bytes = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let text = String::from_utf8(bytes.clone()).map_err(|e| format!("{input}: not UTF-8: {e}"))?;
    let (split, read) = cadence_train::book::convert(&text, seed, every)?;
    let flat: Vec<u8> = split.train.iter().flatten().copied().collect();
    let held: Vec<u8> = split.holdout.iter().flatten().copied().collect();
    std::fs::write(&out, &flat).map_err(|e| format!("{}: {e}", out.display()))?;
    std::fs::write(&holdout_path, &held).map_err(|e| format!("{}: {e}", holdout_path.display()))?;
    let name = Path::new(input)
        .file_name()
        .map_or_else(|| input.into(), |n| n.to_string_lossy());
    let manifest = format!(
        "{BOOK_HEADER}\nsource\t{name}\nsource-sha256\t{}\nsource-bytes\t{}\npositions\t{}\n\
         white-to-move\t{}\nresults-loss-draw-win\t{} {} {}\nscore\tnone, written as 0\n\
         shuffle-seed\t{seed:016x}\nholdout-every\t{every}\nrecords\t{}\nrecords-sha256\t{}\n\
         holdout-records\t{}\nholdout-sha256\t{}\nconverter-commit\t{COMMIT}\n\
         converter-modified\t{DIRTY}\n",
        hex(&sha256(&bytes)),
        bytes.len(),
        read.positions,
        read.white_to_move,
        read.results[0],
        read.results[1],
        read.results[2],
        split.train.len(),
        hex(&sha256(&flat)),
        split.holdout.len(),
        hex(&sha256(&held)),
    );
    std::fs::write(&manifest_path, manifest)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    println!(
        "{}: {} positions, {} held out in {}, {} with White to move, mover's results {:?}; \
         manifest {}",
        out.display(),
        read.positions,
        split.holdout.len(),
        holdout_path.display(),
        read.white_to_move,
        read.results,
        manifest_path.display()
    );
    Ok(())
}

/// A checkpoint does not record its width, so it is worked out from the quantised file's length.
fn width(checkpoint: &Path, layout: Layout) -> Result<usize, String> {
    let file = checkpoint.join("quantised.bin");
    let len = std::fs::metadata(&file)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .len();
    usize::try_from(len)
        .ok()
        .and_then(|len| cadence_train::export::width_of(len, layout))
        .ok_or_else(|| {
            format!(
                "{}: {len} bytes, a checkpoint of no width under {layout:?}",
                file.display()
            )
        })
}

/// Prints the trainer's own evaluation of each position in centipawns, which any other forward pass
/// over the same weights is checked against.
fn eval(flags: &Flags) -> Result<(), String> {
    let checkpoint = one(flags, "--checkpoint")?;
    let fens = one(flags, "--fens")?;
    let text = std::fs::read_to_string(fens).map_err(|e| format!("{fens}: {e}"))?;
    let state = Path::new(checkpoint).join("optimiser_state");
    if !state.is_dir() {
        return Err(format!(
            "{} is not a checkpoint the trainer saved",
            state.display()
        ));
    }
    let positions: Vec<&str> = text
        .lines()
        .map(|line| line.split('[').next().unwrap_or(line).trim())
        .filter(|fen| !fen.is_empty())
        .collect();
    let run = Path::new(checkpoint).parent().unwrap_or(Path::new("."));
    let layout = cadence_train::data::run_layout(run)?;
    let scale = f32::from(i16::try_from(SCALE).unwrap_or(i16::MAX));
    with_recipe!(layout, width(Path::new(checkpoint), layout)?, |trainer| {
        trainer.load_from_checkpoint(checkpoint);
        for fen in positions {
            println!("{:.4}\t{fen}", trainer.eval(fen) * scale);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Building fails if the shared columns do not repeat to the shape of the buckets. Training
    /// itself needs a GPU and is not run here.
    #[test]
    fn the_bucketed_recipe_builds_at_every_width() {
        for hidden in [HIDDEN, WIDE, WIDER] {
            drop(bucketed_recipe!(hidden));
        }
    }

    #[test]
    fn the_recipe_of_output_layers_by_pieces_builds_at_every_width() {
        for hidden in [HIDDEN, WIDE, WIDER] {
            drop(pieces_recipe!(hidden));
        }
    }

    #[test]
    fn output_layers_by_pieces_need_bucketed_inputs() {
        let flags = |inputs: &str| {
            let mut flags = Flags::new();
            flags.insert("--inputs".to_string(), vec![inputs.to_string()]);
            flags.insert("--outputs".to_string(), vec!["pieces".to_string()]);
            flags
        };
        let bucketed = layout_flag(&flags("bucketed"));
        assert_eq!(
            bucketed,
            Ok(Layout {
                inputs: Inputs::Bucketed,
                outputs: Outputs::ByPieces,
            })
        );
        for inputs in ["plain", "mirrored"] {
            let refused = layout_flag(&flags(inputs)).expect_err(inputs);
            assert!(refused.contains(PIECES_ONLY_BUCKETED), "{refused}");
        }
    }
}
