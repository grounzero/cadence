// SPDX-License-Identifier: GPL-3.0-or-later

//! `cargo xtask nps`: measures the speed that a test's clock is scaled by, in the way the test
//! worker measures it.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use crate::{repo_root, usage};

// OpenBench, which runs the tests, scales each clock by `scale_nps / measured`. A stale `scale_nps`
// plays every game at the wrong clock with nothing to show it, so it is measured here when a test
// is created.
//
// This is a tool and not a check, because the figure depends on the machine as much as on the code.
//
// It copies OpenBench's shape (`Client/bench.py` `run_benchmark`, `Client/worker.py`
// `determine_scale_factor`):
//
// - a round is `concurrency` copies at once, and its figure is their mean;
// - the minimum, the maximum and the spread show whether the copies slowed each other, which the
//   mean hides;
// - each binary has one round, as `sets=1` gives it;
// - the new version runs before the base, so the base's figure, which divides the clock under
//   `BASE`, comes from a warm machine. The figure to enter is the one that later pairs settle on.

/// The test worker's own `-T`. The speed depends on how many copies run at once, so it must be
/// measured at the same number.
const DEFAULT_CONCURRENCY: usize = 6;

/// The worker benches the new version and then the base. A pair copies that with two rounds of one
/// binary, and the second is the one that counts.
const DEFAULT_PAIRS: usize = 5;

struct Round {
    mean_nps: u64,
    min_nps: u64,
    max_nps: u64,
    nodes: u64,
}

struct NpsArgs {
    binary: PathBuf,
    concurrency: usize,
    pairs: usize,
    reference: Option<u64>,
}

fn parse_nps_args(args: &[String]) -> Result<NpsArgs, String> {
    let mut out = NpsArgs {
        binary: repo_root()
            .join("target/release")
            .join(format!("cadence{}", std::env::consts::EXE_SUFFIX)),
        concurrency: DEFAULT_CONCURRENCY,
        pairs: DEFAULT_PAIRS,
        reference: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value"))
                .map(String::as_str)
        };
        match a.as_str() {
            "--binary" => out.binary = PathBuf::from(value()?),
            "--concurrency" => {
                out.concurrency = value()?
                    .parse()
                    .map_err(|_| "--concurrency needs a number".to_string())?;
            }
            "--pairs" => {
                out.pairs = value()?
                    .parse()
                    .map_err(|_| "--pairs needs a number".to_string())?;
            }
            "--reference" => {
                let raw = value()?.replace([',', '_'], "");
                out.reference = Some(
                    raw.parse()
                        .map_err(|_| "--reference needs a number".to_string())?,
                );
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    if out.concurrency == 0 || out.pairs == 0 {
        return Err("--concurrency and --pairs must be at least 1".to_string());
    }
    Ok(out)
}

fn run_round(binary: &Path, copies: usize) -> Result<Round, String> {
    let children: Vec<_> = (0..copies)
        .map(|_| {
            Command::new(binary)
                .arg("bench")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("could not run {}: {e}", binary.display()))
        })
        .collect::<Result<_, _>>()?;

    let mut nps = Vec::with_capacity(copies);
    let mut nodes = Vec::with_capacity(copies);
    for child in children {
        let out = child
            .wait_with_output()
            .map_err(|e| format!("bench did not finish: {e}"))?;
        // A run that failed after printing its last line is still a failed run.
        if !out.status.success() {
            return Err(format!(
                "bench exited with {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text
            .lines()
            .last()
            .ok_or_else(|| "bench printed nothing".to_string())?;
        // The last line is `<nodes> nodes <nps> nps`, which CI and OpenBench both parse too.
        let f: Vec<&str> = last.split_whitespace().collect();
        if f.len() != 4 || f[1] != "nodes" || f[3] != "nps" {
            return Err(format!(
                "last line is not `<nodes> nodes <nps> nps`: {last:?}"
            ));
        }
        nodes.push(
            f[0].parse::<u64>()
                .map_err(|_| format!("bad node count in {last:?}"))?,
        );
        nps.push(
            f[2].parse::<u64>()
                .map_err(|_| format!("bad nps in {last:?}"))?,
        );
    }
    if nodes.windows(2).any(|w| w[0] != w[1]) {
        return Err(format!(
            "the copies of one round disagreed on the node count ({nodes:?}); \
             the harness refuses a workload for this with `Non-Deterministic Benches`"
        ));
    }
    let mean_nps = nps.iter().sum::<u64>() / copies as u64;
    let min_nps = *nps.iter().min().expect("copies is at least one");
    let max_nps = *nps.iter().max().expect("copies is at least one");
    Ok(Round {
        mean_nps,
        min_nps,
        max_nps,
        nodes: nodes[0],
    })
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps spread is displayed, and decides nothing here"
)]
fn round_spread_percent(round: &Round) -> f64 {
    if round.mean_nps == 0 {
        return 0.0;
    }
    100.0 * (round.max_nps - round.min_nps) as f64 / round.mean_nps as f64
}

fn print_preamble(args: &NpsArgs) {
    println!(
        "{} copies at once, {} pairs, the shape the OpenBench worker measures in:",
        args.concurrency, args.pairs
    );
    println!("OpenBench uses the mean within one concurrent round.");
    println!(
        "Across pairs, the flat warm tail supplies scale_nps; the aggregate mean is descriptive."
    );
    println!("Min, max and spread within a round expose contention for the concurrency choice.");
    println!("One round per binary, dev first and base second; under `scale_method = BASE`");
    println!("each candidate is the second round's mean.\n");
    println!(
        "{:>5}  {:<13}  {:>10}  {:>10}  {:>10}  {:>7}   nodes",
        "pair", "round", "mean", "min", "max", "spread"
    );
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps is displayed, and decides nothing here"
)]
fn print_round_row(pair: usize, label: &str, round: &Round, spread: f64) {
    println!(
        "{pair:>5}  {label:<13}  {:>9.3} M  {:>9.3} M  {:>9.3} M  {spread:>6.1}%   {}",
        round.mean_nps as f64 / 1e6,
        round.min_nps as f64 / 1e6,
        round.max_nps as f64 / 1e6,
        round.nodes
    );
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps and time controls are displayed, and decide nothing here"
)]
pub(crate) fn nps(args: &[String]) -> ExitCode {
    let args = match parse_nps_args(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("xtask nps: {e}");
            usage();
            return ExitCode::FAILURE;
        }
    };
    if !args.binary.is_file() {
        eprintln!("xtask nps: {} does not exist.", args.binary.display());
        eprintln!();
        eprintln!("The figure is a property of the release profile, so build it first:");
        eprintln!("    cargo build --release -p cadence-engine");
        eprintln!("or point this at the binary the scaling will divide by, which for a");
        eprintln!("test against an earlier version is that version's own build:");
        eprintln!("    cargo xtask nps --binary <path to that build>/cadence");
        return ExitCode::FAILURE;
    }

    print_preamble(&args);

    let mut divisors = Vec::with_capacity(args.pairs);
    let mut copy_spreads = Vec::with_capacity(args.pairs * 2);
    // Compared across rounds as well as within one, because the closing line claims both.
    let mut nodes: Option<u64> = None;
    for pair in 1..=args.pairs {
        let round = || match run_round(&args.binary, args.concurrency) {
            Ok(r) => Some(r),
            Err(e) => {
                eprintln!("\nxtask nps: {e}");
                None
            }
        };
        let (Some(first), Some(second)) = (round(), round()) else {
            return ExitCode::FAILURE;
        };
        for seen in [first.nodes, second.nodes] {
            match nodes {
                None => nodes = Some(seen),
                Some(n) if n == seen => {}
                Some(n) => {
                    eprintln!(
                        "\nxtask nps: rounds disagreed on the node count ({n} then {seen}). \
                         The same binary must count the same nodes every time; this is a \
                         determinism fault, not a slow machine."
                    );
                    return ExitCode::FAILURE;
                }
            }
        }
        divisors.push(second.mean_nps);
        let first_spread = round_spread_percent(&first);
        let second_spread = round_spread_percent(&second);
        copy_spreads.extend([first_spread, second_spread]);
        print_round_row(pair, "first", &first, first_spread);
        print_round_row(pair, "second (BASE)", &second, second_spread);
    }

    let mut sorted = divisors.clone();
    sorted.sort_unstable();
    let mean = divisors.iter().sum::<u64>() / divisors.len() as u64;
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 0 {
        u64::midpoint(sorted[mid - 1], sorted[mid])
    } else {
        sorted[mid]
    };
    let (lo, hi) = (sorted[0], sorted[sorted.len() - 1]);

    let nodes = nodes.unwrap_or_default();
    println!(
        "\n{} nodes, in every copy of every round, from {}",
        nodes,
        args.binary.display()
    );
    println!(
        "BASE-round summary over {} pairs: mean {:.2} M, median {:.2} M, range {:.2}-{:.2} M",
        args.pairs,
        mean as f64 / 1e6,
        median as f64 / 1e6,
        lo as f64 / 1e6,
        hi as f64 / 1e6
    );
    let worst_copy_spread = copy_spreads.into_iter().fold(0.0_f64, f64::max);
    println!(
        "Concurrency: worst min-to-max spread within the {} rounds: {:.1}%",
        args.pairs * 2,
        worst_copy_spread
    );
    println!("\n  scale_nps selection:");
    println!(
        "  Enter the flat tail of the BASE rows: the last few pair means agreeing to about\n  \
         one per cent. Do not enter the aggregate mean above if the sequence is still\n  \
         falling; cold rows read high and would deliver a longer clock than nominal. If\n  \
         the tail has not flattened, run more pairs. Record the selected tail figure,\n  \
         binary and machine in the SPRT record."
    );

    if let Some(reference) = args.reference {
        report_against_reference(reference, mean, lo, hi);
    }
    ExitCode::SUCCESS
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps and time controls are displayed, and decide nothing here"
)]
fn report_against_reference(reference: u64, mean: u64, lo: u64, hi: u64) {
    println!("\nAgainst a reference of {reference}:");
    let factor = |m: u64| reference as f64 / m as f64;
    println!(
        "  factor {:.3} to {:.3} across the pairs measured",
        factor(hi),
        factor(lo)
    );
    let f = factor(mean);
    for (base, inc) in [(8.0_f64, 0.08_f64), (40.0, 0.4)] {
        println!(
            "  a nominal {base:>4.1}+{inc:<4.2} is delivered as {:>6.2}+{:.3}",
            base * f,
            inc * f
        );
    }
    if !(0.95..=1.05).contains(&f) {
        println!(
            "\n  That reference is {:.0}% away from what this binary measures on this\n  \
             machine, so a test carrying it plays at the clock above rather than the\n  \
             nominal one. Whether that matters depends on where the figure came from:\n  \
             a stored Test.scale_nps is what the worker really divided by, while the\n  \
             engine config's nps is only the pre-fill a browser offers.",
            (f - 1.0).abs() * 100.0
        );
    }
}
