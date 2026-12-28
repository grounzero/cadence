// SPDX-License-Identifier: GPL-3.0-or-later

//! The commands are few, so they are matched by hand. A parsing library would be linked into the
//! program that plays the games for little gain.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use cadence_engine::{bench, datagen, help, perft, tune, uci};

const SUBCOMMANDS: &[(&str, &str)] = &[
    (
        "perft",
        "count the legal move tree: perft [--divide] [--threads N] <fen | startpos> <depth>",
    ),
    (
        "bench",
        "the fixed-depth search over the checked-in position set; the last line is the node count",
    ),
    (
        "spsa",
        "print the tuner's input block: one line per search constant a tune may move",
    ),
    (
        "datagen",
        "self-play games in packed chunks: datagen run, repair, values, verify and lines, with the packed-datagen feature | datagen walk",
    ),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    if args[1..].iter().any(|a| a == "--help" || a == "-h") {
        match help::text(&args[1..]) {
            Some(text) => println!("{text}"),
            None => print!("{}", usage()),
        }
        return ExitCode::SUCCESS;
    }

    match args.get(1).map(String::as_str) {
        None => uci::run(),
        // Each subcommand needs an arm here and a row in `SUBCOMMANDS`, which the usage text is
        // printed from.
        Some("perft") => perft::run(&args[2..]),
        Some("bench") => bench::run(&args[2..]),
        Some("spsa") => tune::run(&args[2..]),
        Some("datagen") => datagen::run(&args[2..]),
        Some(name) => {
            eprintln!("cadence: unknown subcommand `{name}`");
            eprint!("{}", usage());
            ExitCode::from(2)
        }
    }
}

fn usage() -> String {
    use std::fmt::Write;
    let mut text = String::from(
        "\nusage: cadence [<subcommand>]\n\nWith no subcommand, cadence speaks UCI on stdin.\n",
    );
    if !SUBCOMMANDS.is_empty() {
        text.push_str("\nsubcommands:\n");
        for (name, blurb) in SUBCOMMANDS {
            let _ = writeln!(text, "  {name:<10} {blurb}");
        }
    }
    text
}
