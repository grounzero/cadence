// SPDX-License-Identifier: GPL-3.0-or-later

//! Each subcommand's `--help` text, kept here so the README can stay a summary.

/// The help for `args`, the words after `cadence`, or `None` when they name no subcommand.
#[must_use]
pub fn text(args: &[String]) -> Option<&'static str> {
    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("bench"), _) => Some(BENCH),
        (Some("perft"), _) => Some(PERFT),
        (Some("spsa"), _) => Some(SPSA),
        (Some("datagen"), Some("play")) => Some(DATAGEN_PLAY),
        (Some("datagen"), Some("extract")) => Some(DATAGEN_EXTRACT),
        (Some("datagen"), Some("run")) => Some(DATAGEN_RUN),
        (Some("datagen"), Some("repair")) => Some(DATAGEN_REPAIR),
        (Some("datagen"), Some("values")) => Some(DATAGEN_VALUES),
        (Some("datagen"), Some("verify")) => Some(DATAGEN_VERIFY),
        (Some("datagen"), Some("walk")) => Some(DATAGEN_WALK),
        (Some("datagen"), _) => Some(DATAGEN),
        _ => None,
    }
}

/// What a `datagen` command line that does not parse is answered with: each subcommand's usage,
/// which is the first paragraph of its help, so the two cannot differ.
#[must_use]
pub fn datagen_usage() -> String {
    let commands = [
        DATAGEN_PLAY,
        DATAGEN_EXTRACT,
        DATAGEN_RUN,
        DATAGEN_REPAIR,
        DATAGEN_VALUES,
        DATAGEN_VERIFY,
        DATAGEN_WALK,
    ];
    let usages = commands.map(|help| help.split("\n\n").next().unwrap_or(help));
    usages.join("\n")
}

const BENCH: &str = "\
usage: cadence bench

Searches a fixed set of positions to a fixed depth, on one thread with a 16 MB
table, and prints the total node count on its last line. The count depends only
on the code, so it must match bench.txt; a commit that changes it ends with a
`Bench: <n>` line.";

const PERFT: &str = "\
usage: cadence perft [--divide] [--threads N] <fen | startpos> <depth>

Counts the legal move tree from a position to a depth.

  --divide      print the count under each first move
  --threads N   split the first moves across N threads";

const SPSA: &str = "\
usage: cadence spsa

Prints an SPSA tuner's input block: one line for each search constant a tune
may move, with its default, range and step.";

const DATAGEN: &str = "\
usage: cadence datagen <play | extract | run | repair | values | verify | walk> ...

Self-play games and their positions. Run `cadence datagen <command> --help` for
each command. run, repair, values and verify are built only with the
packed-datagen feature.";

const DATAGEN_PLAY: &str = "\
usage: cadence datagen play --games N --seed S [--threads N] [--out PATH]

Plays games against itself and writes them to PATH. The same seed and game
count give the same file at any thread count. --threads is cut to the number of
games and to 256.";

const DATAGEN_EXTRACT: &str = "\
usage: cadence datagen extract <games> --train PATH --holdout PATH [--every N]

Cuts a games file into positions, sending every Nth game to the holdout set. It
refuses an input with repeated seeds or games, or an edited header.";

const DATAGEN_RUN: &str = "\
usage: cadence datagen run --out DIR --run-seed HEX|fresh [--threads N]
                           [--chunk-games N] [--standard-share P]
                           [--stand-pat fail-hard|fail-soft]
                           [--margins static|table] [--host NAME]

Writes packed chunks of games into DIR until a STOP file appears there; a PAUSE
file pauses it. The games are played with the network built into the engine,
and every chunk's header names that network's SHA-256. Built only with the
packed-datagen feature.

  --run-seed HEX|fresh   the run's seed, or a fresh one that is recorded
  --threads N            games played at once
  --chunk-games N        games in each chunk
  --standard-share P     the percent of games from standard-chess openings,
                         0 to 100
  --stand-pat fail-soft  a quiescence stand-pat cut answers with the stand pat
                         rather than beta; recorded in each chunk's header, and
                         off (fail-hard) by default
  --margins table        the pruning margins read the table's score where its
                         bound beats the static evaluation; recorded in each
                         chunk's header, and off (static) by default
  --host NAME            the machine name recorded with the run, by default
                         the hostname";

const DATAGEN_REPAIR: &str = "\
usage: cadence datagen repair CHUNK.tmp

Closes a chunk a killed run left behind, keeping its whole records. Built only
with the packed-datagen feature.";

const DATAGEN_VALUES: &str = "\
usage: cadence datagen values PATH... --what handcrafted --out DIR [--threads N]

Writes one value for every stored move of each chunk into DIR, in a file named
for the chunk and tied to it by the chunk's SHA-256, which the converter reads
beside the chunk. The chunks are read and never changed. Built only with the
packed-datagen feature.

  --what handcrafted   the handcrafted evaluation of the position each move was
                       played from, from the mover's side
  --out DIR            where the files go, made if it is not there
  --threads N          threads to use";

const DATAGEN_VERIFY: &str = "\
usage: cadence datagen verify PATH... [--replay 1/N] [--threads N] [--manifest]

Checks chunks against their sidecars, this build's settings and network, and
the rules, and refuses a chunk that names another network. Built only with the
packed-datagen feature.

  --replay 1/N   regenerate every Nth game and compare it move for move
  --threads N    threads to use
  --manifest     write a directory's MANIFEST.tsv once every chunk in it passes";

const DATAGEN_WALK: &str = "\
usage: cadence datagen walk [--nodes N] [--stand-pat fail-hard|fail-soft]
                            [--margins static|table] [--handcrafted]

Reads lines from standard input, each a FEN optionally followed by `moves` and
a line of moves, and searches every position of the line with datagen's own
search, as a game of the packed writer does: the table cleared at the line's
start, the histories carried from move to move, and the given moves played.
Prints `<line> <ply> <move> <score>` for each search, castling as the king
taking its rook, and the score `none` where no depth finished.

  --nodes N            nodes a search, datagen's count by default
  --stand-pat fail-soft
                       datagen's fail-soft stand pat, off (fail-hard) by
                       default
  --margins table      datagen's margins reading the table's score, off
                       (static) by default
  --handcrafted        the handcrafted evaluation, not the shipped network";

#[cfg(test)]
mod tests {
    use super::{datagen_usage, text};

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn every_subcommand_has_help_that_names_it() {
        for line in [
            "bench",
            "perft",
            "spsa",
            "datagen",
            "datagen play",
            "datagen extract",
            "datagen run",
            "datagen repair",
            "datagen values",
            "datagen verify",
            "datagen walk",
        ] {
            let help = text(&words(line)).unwrap_or_else(|| panic!("no help for {line}"));
            assert!(
                help.starts_with(&format!("usage: cadence {line}")),
                "{line}"
            );
        }
        assert_eq!(text(&words("unknown")), None);
        assert_eq!(text(&[]), None);
    }

    #[test]
    fn the_datagen_usage_is_each_subcommand_s_own() {
        let usage = datagen_usage();
        let commands = [
            "play", "extract", "run", "repair", "values", "verify", "walk",
        ];
        for command in commands {
            let help = text(&words(&format!("datagen {command}"))).expect("its help");
            let own = help.split("\n\n").next().expect("a first paragraph");
            assert!(own.starts_with("usage: cadence datagen "), "{command}");
            assert!(usage.contains(own), "{command}");
        }
        assert_eq!(usage.matches("usage: ").count(), commands.len());
    }
}
