// SPDX-License-Identifier: GPL-3.0-or-later

//! Each subcommand's `--help` text, kept here so the README can stay a summary.

#[must_use]
pub fn text(name: &str) -> Option<&'static str> {
    match name {
        "magics" => Some(MAGICS),
        "convert" => Some(CONVERT),
        "forward" => Some(FORWARD),
        _ => None,
    }
}

const MAGICS: &str = "\
usage: cadence-tools magics [seed]

Searches for the sliding-attack magic numbers and prints them as Rust, from the
seed given or a fixed one.";

const CONVERT: &str = "\
usage: cadence-tools convert [--manifest FILE]... --out DIR
           --shuffle-seed HEX|fresh [--every N] [--standard-share P]
           [--score-cap N] [--swing-cap N] [--dedup] [--max-copies N]
           [--report-sample N] [--adjudicate WIN,PLIES,DRAW,PLIES
           [--adjudicate-share P]] [--piece-keep FILE] [--contradiction-skip K]
           [--mate-score N] [--values DIR [--values-scale PERMILLE]
           [--disagreement-keep FLOOR,FULL] [--disagreement-copy N]]
           [--proven DIR] [--researched DIR] [--proven-score N]
           [--binpack960 FILE [--binpack960 FILE]... --binpack960-take N
           --binpack960-scale q|plain]
           [--binpack FILE [--binpack FILE]... --binpack-take N|matched]
           [--binpack-every N] [--threads N] [--copy-shards N]

Turns datasets of packed chunks into the trainer's position records, split by
game and shuffled, and publishes them under DIR as one directory named by its
contents. Each chunk is read once to choose the games, and a game repeating an
earlier one from another seed is kept once.

  --manifest FILE        a dataset's manifest; give one for each dataset
  --out DIR              where the unit is published
  --shuffle-seed HEX     the seed for the split, the shuffle and the filters'
                         random choices, or `fresh` for a recorded new one
  --every N              send every Nth game to the holdout (by default 10)
  --standard-share P     the percent of games taken from standard-chess openings
  --score-cap N          drop a position whose score is past N centipawns
  --swing-cap N          once a score reaches N centipawns, drop the rest of
                         that game's positions
  --dedup                keep each position once, within a game and across games
  --max-copies N         keep at most N training copies of a position's network
                         input, a position and its colour-flipped mirror
                         counting as one, meeting the games in an order the
                         shuffle seed fixes, and count the copies dropped;
                         the holdout keeps every copy
  --report-sample N      read the report's repeats, overlaps and copies from one
                         key in N and scale them, for a conversion too large to
                         hold every key; the records written are the same
  --threads N            read games on N threads at once (by default every core
                         the host offers); the records and their order are the
                         same at any count
  --copy-shards N        with --max-copies, read the games N more times first,
                         each time deciding the cap for one Nth of the network
                         inputs, so the cap's table needs one Nth of the
                         memory; refused with --dedup, and the records and
                         their order are the same at any count

The report counts the kept positions by the output bucket their piece count
picks and by the result for the side to move, with what the in-check, capture
and mate filters dropped beside them, and again by exact piece count.

Four filters are off unless asked for. Each is named in the unit's manifest and
draws its random choices from the shuffle seed:

  --adjudicate WIN,PLIES,DRAW,PLIES
      cut a game after the ply at which one side's score has stood at WIN
      centipawns or more for PLIES plies running, or every score has stood
      under DRAW for its own run of plies; keep the positions up to there with
      the game's own result, and count how often the rule would have named
      another result
  --adjudicate-share P
      apply --adjudicate in P percent of games (all of them without this)
  --piece-keep FILE
      keep the percent of positions that a table of `PIECES PERCENT` lines
      gives each piece count; the manifest names the table by its SHA-256
  --contradiction-skip K
      skip a position with a chance equal to the gap between its result and
      the win chance its score gives at a slope of K centipawns
  --mate-score N
      keep a mate-scored position with its score held at N, where it would
      otherwise be dropped, 1 to one under the decided scores

A conversion may also read one value a stored move, from the files `cadence
datagen values` writes, and choose positions by their disagreement: the distance
between the win chance of the stored score and of the value, both at a slope of
400 centipawns, counted in thousandths. A file made from another chunk is
refused.

  --values DIR
      read each chunk's values file from DIR and report the kept records'
      disagreement at five percentiles; alone, it changes no record
  --values-scale PERMILLE
      multiply a value by PERMILLE over 1000 before its win chance is read
      (by default 1000)
  --disagreement-keep FLOOR,FULL
      keep FLOOR percent of the positions that do not disagree at all, rising
      in a straight line to every position at FULL thousandths or more
  --disagreement-copy N
      write a second training copy of a position that disagrees by N
      thousandths or more, counted and capped as any other copy

A conversion may also read the tables' proven results, from the files `cadence
datagen values --what proven` writes, and take each as the target of the scored
position it settles: its result becomes the record's, and its score is held at
N for a win, -N for a loss and 0 for a draw. A mate-scored position it settles
is kept. A file of the other kind, or one holding a value that names no
outcome, is refused.

  --proven DIR
      read each chunk's proven results from DIR
  --proven-score N
      the score a proven win is held at, 1 to one under the decided scores

A conversion may also read the re-searched scores from the files `cadence
datagen values --what researched` writes, each the label of the scored position
it holds with the game's own result. A re-searched score that found a mate or a
table's result is kept as a proven result with --proven-score, and is dropped as
any decided score is without it.

  --researched DIR
      read each chunk's re-searched scores from DIR

A conversion may also read positions from binpack files after its games, each
position through the same base filters and kept beside them in one shuffled
unit. A binpack counts plies from its game's start, so the ply window is
shifted by the random plies. Each score is read as an expected-score difference
scaled to 32,000 and kept as 400 ln((1 + v) / (1 - v)), 400 being the trainer's
own score-to-result scale, and each result as the file stores it. Binpack
files refuse the filters that read a whole game or values beside it, except
that --researched may be given: its scores label the games and leave the
binpack positions as they are.

  --binpack FILE
      read FILE's positions, block by block; a block cut short at the file's end
      is left unread and counted
  --binpack-take N|matched
      keep at most N binpack positions, or as many as the games and any Chess960
      binpacks gave
  --binpack-every N
      send one whole block of each N in a row to the holdout, in every binpack
      file (by default 200), its place drawn from the seed and the file; a file
      or a read that ends before that block gives the holdout nothing

Chess960 binpack files are read the same way, after the games and before the
other binpacks, and their positions are counted with the games' Chess960 starts.
They may stand in for the manifests, as the Chess960 half of a unit, so they
refuse --researched, which would have no game to label. A castling right is
kept on a position only where the format's own castle plays it: the king on e1
or e8 with the rook in its corner, or the castle a chain starts with. A chain
that goes on after a castle the format plays on the wrong side is refused.

  --binpack960 FILE
      read FILE's positions as Chess960 games
  --binpack960-take N
      keep at most N of them
  --binpack960-scale q|plain
      read each score as Q scaled to 32,000, as --binpack does, or as the plain
      conversion's centipawns, 660.6 Q / (1 - 0.9751875 Q^10), undone to Q";

const FORWARD: &str = "\
usage: cadence-tools forward --net FILE [--raw FILE [--against FILE]
           [--scale-factor F [--unscaled FILE]] [--correct-bias OUT]]
           [--positions N] [--seed HEX] [--fens FILE]

Scores random legal positions, at least 1,000, with a net file's quantised
evaluation and with an f32 one written from the same file. It passes when no
position differs by more than 5 centipawns and the mean by no more than 1.

  --net FILE           the net file under test
  --raw FILE           also compare the trainer's unquantised weights; a reading
                       for training time that decides nothing. For a net with
                       king buckets it is the checkpoint's folded.bin, which
                       adds the columns the buckets share; raw.bin lacks them
  --against FILE       compare those weights with the trainer's own scores, as
                       `cadence-train eval` prints them; another such reading
  --scale-factor F     the net was exported with --scale-factor F: hold it to
                       the unquantised weights times F
  --unscaled FILE      the unscaled export of the same checkpoint; the scaled
                       net may differ from the weights by the unscaled net's own
                       error plus at most 5 centipawns, and 1 on average
  --correct-bias OUT   write the net to OUT with its output bias moved against
                       the offset common to every position, which rounding
                       the output weights leaves; needs --raw
  --positions N        how many positions to score
  --seed HEX           the seed for the positions
  --fens FILE          read the positions from FILE, one FEN a line, in place
                       of random ones";

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn every_subcommand_has_help_that_names_it() {
        for name in ["magics", "convert", "forward"] {
            let help = text(name).unwrap_or_else(|| panic!("no help for {name}"));
            assert!(
                help.starts_with(&format!("usage: cadence-tools {name}")),
                "{name}"
            );
        }
        assert_eq!(text("unknown"), None);
    }
}
