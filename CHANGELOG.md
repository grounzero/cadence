# Changelog

All notable changes to Cadence, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

How the version numbers work: the middle number starts a new stretch of
work, and the last number goes up by one for each change that passed its
test, and for each fix to how the engine plays. A few versions say
otherwise, and they say why.

Each test played the new version against the one before it, at 8 seconds
plus 0.08 a move unless a longer time control is named. The test result
is how much stronger the new version scored, in Elo, give or take the
figure shown (95% of the time). These are gains against Cadence's own
previous version. They do not add up to a rating. Each test named here is
listed under its number in
[docs/testing/sprt-log.csv](docs/testing/sprt-log.csv), with its games and
result.

## [Unreleased]

### Changed

- Evaluation: the built-in network is retrained on positions from games the
  third network played, and now reads the board mirrored, so that the
  side's own king is always on the same half. It is the same size, 512
  units a perspective.

- Install scripts: gh stays optional, and only its refusal of a build
  attestation stops an install. Any other answer, gh signed out or a gh too
  old to check, is a warning, and the checksum and the bench still hold the
  file. Without `--version` the scripts take the latest stable release and no
  longer look for a pre-release.
- Install scripts: a download that fails for the network is tried up to four
  times, 3, 10 and 30 seconds apart, where it was tried twice. The checksum,
  attestation and bench checks are unchanged.

- Search: a node the search visits again takes its static evaluation from
  the hash table, where the entry holds it, rather than evaluating the
  position again. Every evaluation is the same, so play is unchanged.
- Speed: a move's accumulator update is written into its slot of the search's
  stack, 128 lanes at a time: each block of the parent's sums is read once,
  every piece the move changed is applied to it, and it is written once. Before,
  the update was returned and stored, and each changed piece made its own pass
  over the sums. The search is unchanged, node for node.
- Speed, for a net that has king buckets: when a king crosses the middle of
  the board or changes bucket, its side's sums are refreshed from a copy saved
  for that half and bucket and the pieces that differ, where they were rebuilt
  from every piece on the board. Every evaluation is the same, so play is
  unchanged, and a net without buckets is read as before.

### Added

- Training: `cadence-train run --inputs bucketed` trains a network whose first
  layer is read by the bucket of each side's own king, as the engine's bucketed
  layout reads it. The buckets share a set of columns while training, added into
  each when a checkpoint is saved. No net of this layout ships.
- Training: a bucketed run writes each checkpoint's `folded.bin`, its
  unquantised weights with the columns the buckets share added in, and checks
  that each such weight quantises to the checkpoint's own. `cadence-tools
  forward --raw` reads it at a bucketed net's length, so the scaled check and
  the output bias correction work on such a net.
- Datagen: `cadence datagen walk` reads lines of moves on standard input and
  searches every position of each with datagen's own search, as a packed
  game does, printing each move and score. It is how a datagen-only setting's
  labels are read.
- Datagen: `cadence datagen values` writes, beside chunks already made, the
  handcrafted evaluation of the position each stored move was played from, one
  file a chunk and tied to it by the chunk's SHA-256. It lets a conversion
  choose positions by how far that evaluation is from the stored score.

- Networks: a net file may name a third input layout, king buckets. Its first
  layer holds four blocks of rows, and each side reads the block its own king's
  square names (a corner pair of its back rank, the four squares between them,
  its second rank, or anywhere else) on a board flipped left to right as a
  mirrored net's is. No net of this layout ships, so play is unchanged, and an
  earlier build refuses such a file by its length.
- Networks: the engine reads a net 768 units wide a perspective beside 256
  and 512. Its output layer is summed in blocks of 512 lanes that add in 64
  bits, so its output weights keep the range a 512-wide net's have.
- Training: `cadence-train run --inputs mirrored` trains a network with mirrored inputs, and `export` writes the layout into the file's header.
- Tools: `cadence-tools forward` prints the offset rounding leaves between a net and its unquantised weights; `--correct-bias OUT` writes the net with its output bias moved against it, and `--fens FILE` reads the positions from a file.
- Data generation: `cadence datagen run --stand-pat fail-soft` answers a quiescence stand-pat cut with the stand pat rather than beta, and records it in each chunk's header and the dataset's manifest. It is off by default, and play and the bench are unchanged.
- Releases: each release publishes `SOURCE`, the commit its tag names, listed in `SHA256SUMS` and attested as the binaries are.
- Releases: a static build for 64-bit ARM Linux, `linux-aarch64-musl`, which needs no glibc and so runs on Android and on musl Linux, beside the glibc build, so a release has ten binaries. The install scripts still take the glibc build.

### Changed

- Install scripts: a build from source checks the source against the commit the release's annotated tag names, against the release's `bench.txt` and, where the release publishes one, against its attested `SOURCE`. Nothing reads the release notes any more.
- Install scripts: the latest stable release is found through GitHub's redirect to it rather than its API, which is asked only for pre-releases.

### Fixed

- Time: with no increment, each move keeps back the connection's measured
  delay for every move still to come before move 150, and never for fewer
  than 60 moves, rather than for the 30 to 50 moves a game was reckoned to
  have left. A long game no longer runs out of time once that shorter
  reserve is spent.
- Pondering: `bestmove` names a ponder move where the search's line ends at
  the move played, which a hash-table cutoff just below it can cause. The
  reply is then the move the table holds for the position after it, when it
  is legal there.
- Strength levels: `UCI_Elo`'s five levels are refitted on the network's
  scale, by the rule that first chose them, with the reading taken again
  on the network. Every level now samples among eight lines within 650
  centipawns of the best, and the levels are spaced by expected loss a
  move, from 110 centipawns at 1000 to 2 at 1800. They were fitted on the
  handcrafted evaluation, whose centipawns the network does not share.
- Install scripts: an earlier install the user keeps when installing into
  another folder stays in the install record, with the PATH entry the
  installer added for it, so a later `--uninstall` offers to remove both.
  Until now only the new install was recorded and the kept copy had to be
  removed by hand.
- Tablebases: the engine holds at most 128 table files open at once,
  closing the one read longest ago and opening it again when it is next
  read. A 6-piece set, about 1,300 files, no longer runs past the
  operating system's open-file limit and stops being used part way
  through a session, and the 3-4-5 piece set no longer needs the limit
  raised on macOS.
- Tablebases: a table read held up by a stalled drive no longer holds up
  the answer. `stop` and `quit` wait at most a second for the search, and
  a timed search is answered at most a tenth of a second past its own
  deadline, with the move of its last completed depth, or the first legal
  move if it had none.
- Time: a `ponderhit` is timed from when the engine reads it, stops the
  search where a fresh search with the same times would have stopped at any
  iteration pondered, and ends root tablebase probing at the deadline it
  brings.

## [0.7.0] - 2026-11-24

### Added

- A neural network evaluation (NNUE), trained only on Cadence's own games and built into the engine.
- `Use NNUE` switches back to the handcrafted evaluation; `EvalFile` loads another network.
- AVX-512 builds for Windows and Linux x86-64, so a release has nine binaries.
- Networks with mirrored inputs load as well as plain ones; the built-in network is plain.
- Tools to generate games, convert them and train a network: `datagen`, `cadence-tools`, `cadence-train`.

### Changed

- Five search margins are tuned for the network; the handcrafted evaluation keeps its own.
- The search keeps its histories through a game and thinks longer when its score falls.
- A move's budget counts only the increment past `Move Overhead`, which now defaults to 5 ms.
- Install scripts stop on any checksum, attestation or bench mismatch and build from source only when asked or when no binary fits.

### Fixed

- After `ponderhit`, the search keeps its iteration timing and decides whether to continue on the new clock.
- Chess960 position keys name each castling right's rook, and en passant counts only when legal.
- The transposition table no longer cuts off near the fifty-move draw.
- Futility pruning no longer applies at an open window, and every window is bounded by the reachable mate scores.
- UCI input: a leading BOM, `searchmoves` with no legal move, `UCI_LimitStrength` in any order and an oversized `position` line are handled.
- `EvalFile` checks a file's header and size before reading the rest.

## [0.6.0] - 2026-11-14

Everything since 0.5.23, published first as four release candidates, each
a pre-release: 0.6.0-rc.1 (2026-11-06), 0.6.0-rc.2 (2026-11-08),
0.6.0-rc.3 (2026-11-10) and 0.6.0-rc.4 (2026-11-13). It adds release
binaries and install scripts, scores a position where neither side has the
material to mate as a draw, and fixes how the engine answers the GUI, uses
the tablebases and ponders.

### Added

- Tests: proofs, checked by the Kani model checker on every change, that
  the score encoding, the transposition table's entries and buckets, the
  history and correction updates, the pruning margins and reductions, and
  the time budget stay within their bounds. A failed proof fails the build.
- The README installs from the latest release's own scripts.
- The installers verify each binary (checksum, bench and, with gh, its build
  attestation) and say which checks ran.
- They upgrade older installs, report when you're up to date, and ask before
  a downgrade or replacing a different build.
- Clearer errors when a system blocks the binary, and uninstall removes only
  what the installer added.
- Releases: each release builds seven binaries, Windows and Linux x86-64
  each in an AVX2 build and a generic one, Linux aarch64, macOS arm64 and
  macOS x86-64, and publishes them with `SHA256SUMS`, `bench.txt`, the two
  install scripts and a provenance attestation for each binary, made by the
  release workflow run at the release's tag; a manual run drafts and attests
  a release only when run at its tag, and never once it is published.
- The test log: `docs/testing/sprt-log.csv` gives every SPRT, passed or
  failed, with its games and result.

### Changed

- Search: a position where neither side has the material to mate is scored
  as a draw. The bench rises from 24,819,899 to 34,686,410 nodes.
- Tools: `setup-worker.py` refuses a configuration inside the repository,
  and git ignores `worker.json` and `credentials.cadence`. The Makefile
  clears an inherited `RUSTFLAGS`, and with it `CARGO_ENCODED_RUSTFLAGS`
  and every `CARGO_TARGET_<triple>_RUSTFLAGS`.
- The README gives a table of strength estimates from the project's own
  gauntlets against rated engines, and `docs/calibration/strength.md`
  publishes each gauntlet's games and fit, and how to check them.
- Tools: the pre-commit hook rebuilds its boundary checker when any file
  the checker is built from is newer than it, not only its main source.
- The README is shorter. Getting started offers a release's binaries first,
  then the install scripts, and the README ends with acknowledgements and
  the license. Setting up an OpenBench worker and creating a test are
  explained by `python3 openbench/setup-worker.py --help` instead.
- UCI: under `UCI_LimitStrength`, the engine prints only the lines the GUI
  asked for, and reports the move it plays.
- UCI: `SyzygyPath` is taken exactly as sent, spaces included.
- The README documents every UCI option, the tools and the generic build.
- Search: its state is grouped into its counters, its move-ordering
  tables, the run's result and its clock, with no change to play: every
  bench position searches the same nodes as before.

### Fixed

- UCI: `position` sent during a search stops and joins that search first.
  The search could answer `bestmove` for the old position after the new
  one had been set.
- UCI: `setoption name Hash` sent during a search stops and joins that
  search before the table is resized. The search could end without its
  `bestmove`.
- Tools: `perft --divide` writes castling as the position does, the king
  taking its rook only where a castling king or rook stands off its
  standard square. A standard position listed `e1h1` and `e1a1`.
- Tools: `datagen extract` publishes its training and holdout files as a
  pair, so a failure between the two no longer leaves one of them
  published.
- Tools: `bench` runs its searches on the 16 MB stack the engine's search
  threads have, as the tests now do, rather than the system's default.
- Pondering: after a ponderhit, the iteration the search was running stops
  at the move's planned time until an iteration completes. It could run on
  to the limit of half the remaining clock and then play the ponder's last
  result.
- UCI: after a ponderhit, the reported `time` and `nps` count from the
  `go`, as `nodes` does. `nps` was overstated.
- Tablebases: at a won root, only the winning moves that reach a capture
  or a pawn move soonest are searched. The losing side is unchanged.
- Search: when the tablebases cut a node, the transposition table keeps
  that node's move.
- Tablebases: a root the tables rank reports the tables' verdict as its
  score, a root move is ranked under the fifty-move counter as the
  tablebase library ranks it, each table file is opened once and one that
  fails is named, and stop and the clock are checked between root probes.
- UCI: the clock starts when `go` is read, and every `go` is answered,
  with `bestmove 0000` after a `position` command that failed. A clock
  value that is not a whole number reads as zero, a `go` limit too large
  to hold reads as the largest the engine holds, the count in `go mate` is
  clamped, a root with no legal move reports a score line, and an input
  line is limited to a mebibyte.
- Positions: a FEN with impossible material is refused, castling letters
  with no rook to castle with are dropped, and the move counters are
  clamped.
- Search: a reduction stays below the depth it reduces, a finished line is
  kept, and under a node limit with helper threads the main thread
  finishes its first iteration. `perft` refuses a depth deeper than the
  search allows.
- Version: a build calls itself by the release's version only at that
  version's annotated tag, on an unmodified tree.
- Tools: `bench`, `perft`, `spsa` and `magics` exit with a failure when
  they cannot write their output, `texel` checks its arguments and its
  weights, and `datagen` caps its workers, keeps its games in order and
  refuses a record whose moves do not end as it says.
- Build: the generic Windows build keeps SSE3.

Test 76, for the transposition table fix: -0.27 (between -2.75 and
+2.20), a self-play estimate against the build before it at the short
control, both sides given the tables up to five pieces. This was a
non-regression test, which asks only whether the fix costs strength. It
was stopped at 24,106 games before it decided, and the fix was taken on a
result that shows no cost. It is not a rating.

Test 77, for keeping the fastest wins at a won tablebase root: +0.36, give
or take 1.63, a self-play estimate against the build before it at the
short control, both sides given the tables up to five pieces. This was a
non-regression test, which asks only whether the change costs strength,
and it passed at 54,626 games. It is not a rating.

Test 80, for scoring a position with no mating material as a draw: +2.73
(between -0.46 and +5.93), a self-play estimate against the build before it
at the short control. This was a non-regression test, which asks only
whether the change costs strength, and it passed at 15,760 games. It is not
a rating.

## [0.5.23] - 2026-11-03

### Added

- Search: Syzygy endgame tablebases, through the `SyzygyPath` and
  `SyzygyProbeLimit` options. The search probes the win-draw-loss tables
  after a capture or a pawn move, and the root ranks its moves by the
  distance-to-zeroing tables, within the fifty-move rule. The path is
  empty by default, which leaves probing off.

### Changed

- Speed: the search runs about 11% faster on the machine the tests are
  played on, and finds the same moves at the same node counts at every
  bench position. The pawn structure's score is cached per search, an
  exchange question stops once its answer is decided, a losing capture's
  exchange is read once, and release builds leave out the search's
  diagnostic counters. Not tested in games.
- Build: the Rust toolchain is pinned to 1.99.1.

Test 75, for the tablebases: +13.53 (between +7.00 and +20.07), a
self-play estimate against 0.5.22 with the speed changes above, both
sides given the tables up to five pieces, which only 0.5.23 reads, at the
short control, from a sequential test stopped at its first crossing, so
it leans high. It is not a rating.

## [0.5.22] - 2026-10-30

### Changed

- Search: at a node the search expects to fail high, a late move that
  would already be searched shallower is now searched one ply shallower
  still. A move that would be searched at full depth keeps it.

Test 68: +5.95 (between +1.64 and +10.26), a self-play estimate against
0.5.21 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.21] - 2026-10-29

### Changed

- Search: a capture that loses material once the exchange on its square
  is counted, tried late at a node searched with a null window, is now
  searched one ply shallower wherever a quiet move in its place would be.
  A capture made in check or giving check keeps its depth.

Test 66: +7.50 (between +2.46 and +12.55), a self-play estimate against
0.5.20 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.20] - 2026-10-28

### Changed

- Search: a node searched with a null window, off the line the search
  reports, is now searched two plies shallower when the transposition
  table holds no move for it and at least four plies are left. A node in
  check keeps its depth.

Test 65: +37.16 (between +24.67 and +49.75), a self-play estimate against
0.5.19 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.19] - 2026-10-26

### Changed

- Search: quiet moves are now ordered by how well each has done in reply
  to the opponent's last move and after the side's own move before it, as
  well as by its own history. Captures, the killer moves and the order of
  the groups of moves are unchanged.

Test 62: +10.68 (between +4.35 and +17.01), a self-play estimate against
0.5.18 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.18] - 2026-10-25

### Changed

- Time management: the time the engine aims to spend on a move now
  depends on how many depths its best move has stood. It aims for about
  twice the usual time while the move has just changed, and about three
  quarters of it once the move has stood for nine depths or more. The
  limit it never passes, and a fixed time per move, are unchanged.

Test 61: +9.30 (between +3.46 and +15.15), a self-play estimate against
0.5.17 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.17] - 2026-10-24

### Changed

- Search: late moves at a node searched with an open window, the line the
  search reports, are reduced one ply less, and a move whose reduction
  would be one ply is searched without one.

Test 60: +10.60 (between +4.25 and +16.95), a self-play estimate against
0.5.16 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.16] - 2026-10-23

### Fixed

- Search: when a quiet move causes a cutoff, the history now marks down
  only the quiet moves the node searched before it. Quiet moves that
  pruning skipped without searching are no longer marked down.

Test 58: +0.29 (between -1.62 and +2.20), a self-play estimate against
0.5.15 at the short control. This was a non-regression test, which asks
only whether the fix costs strength, and it passed: the result is
neutral, not a gain. It is not a rating.

## [0.5.15] - 2026-10-14

### Changed

- Search: a capture that loses material is now tried after every quiet
  move; a promotion that loses material keeps its earlier place.

Test 57: +2.92 (between +0.62 and +5.23), a self-play estimate against
0.5.14 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.14] - 2026-10-12

### Changed

- Search: late move pruning counts only quiet moves toward its limit, so
  captures and promotions searched ahead of them no longer use it up.

Test 56: +6.77 (between +1.98 and +11.57), a self-play estimate against
0.5.13 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.13] - 2026-10-11

### Added

- UCI: the `Move Overhead`, `Clear Hash` and `UCI_EngineAbout` options.
- UCI: `go searchmoves` searches only the moves it names, and `go mate N`
  stops once a mate in N or fewer is proved.

### Changed

- Search: late move pruning no longer gives quiet moves up at a node searched
  with an open window, the line the search reports.

Test 55: +11.00 (between +4.43 and +17.58), a self-play estimate against
0.5.12 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.12] - 2026-10-10

### Fixed

- Search: reverse futility and the null move could cut at a stalemate before
  generating moves, so a move stalemating a materially stronger opponent read
  as a fail-low. Each now asks for a legal move before it returns more than a
  draw, which costs 0.34% of speed against 0.5.11 with the same node count at
  every bench position. Not tested in games.

## [0.5.11] - 2026-10-09

### Changed

- Search: when the narrow window around the last score fails low, its upper
  edge moves to the middle of the window that failed before the lower edge
  widens.

Test 54: +9.53 (between +3.59 and +15.47), a self-play estimate against
0.5.10 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

## [0.5.10] - 2026-10-09

### Changed

- Quiescence search: the check for a position with no legal move now stops
  at the first legal move it finds, and is made only where the search would
  otherwise stop on its static evaluation.

Test 53: +11.42 (between +4.84 and +18.00), a self-play estimate against
0.5.9 at the short control, from a sequential test stopped at its first
crossing, so it leans high. It is not a rating.

### Fixed

- Thinking on the opponent's time, a search that had already finished when
  the opponent played the expected move never answered it, so the engine
  could lose on time with time on its clock.

## [0.5.9] - 2026-10-09

### Changed

- Search: each iteration from depth four searches a narrow window around the
  last completed score first, widening it on each failure.

Test 52: +33.39 (between +21.11 and +45.75), a self-play estimate against
0.5.8 with the fix below at the short control, from a sequential test stopped
at its first crossing, so it leans high. It is not a rating.

### Fixed

- Quiescence scored a position with no legal move as its static evaluation
  instead of a draw, so a stalemate at the horizon could be played into or
  avoided for the wrong reason.

## [0.5.8] - 2026-10-07

### Changed

- Evaluation: every weight refitted together against the same positions,
  then scaled so the pieces keep their usual values.

Test 51: +39.02 (between +25.34 and +52.83), a self-play estimate against
0.5.7 at the short control, not a rating.

### Fixed

- Setting up a position from FEN now refuses an en passant square that no
  double pawn push could have left, and a pawn on the first or eighth rank.
  Either was accepted before, and the first could leave the board
  inconsistent after an en passant capture, with no error in a release
  build.

## [0.5.7] - 2026-10-04

### Changed

- Quiescence search: when the side to move can stop searching because its
  position already looks good enough, it now reports the bound it was asked
  about rather than its own estimate of the position.

Test 47: +10.67 (between +4.19 and +17.15).

## [0.5.6] - 2026-10-04

### Changed

- Reverse futility: when the search skips a position that looks too good
  for the side to move to need searching, it now reports the bound it was
  asked about rather than its own estimate of the position.

Test 46: +17.55 (between +8.78 and +26.34).

## [0.5.5] - 2026-10-03

### Added

- King safety: the evaluation now scores attacks near each king and the
  pawns sheltering it. The king's square table was retuned alongside it.

Test 45: +28.46 (between +16.92 and +40.06).

### Changed

- The walk over piece attacks is separated from the mobility count. No
  change to how the engine plays.

## [0.5.4] - 2026-10-03

### Added

- Mobility: the evaluation now rewards pieces that have more squares to
  move to. The four piece tables were retuned alongside it.

Test 44: +50.67 (between +35.22 and +66.33).

## [0.5.3] - 2026-10-02

### Changed

- The piece values and the queen's square table were retuned on
  Cadence's own games.

Test 43: +19.68 (between +10.28 and +29.10).

## [0.5.2] - 2026-10-02

### Added

- Pawn structure: the evaluation now scores pawn weaknesses and strengths.
  The pawn square table was retuned alongside it.

Test 41: +34.53 (between +21.25 and +47.92). At 40 seconds plus 0.4,
test 42: +52.04 (between +39.66 and +64.56).

## [0.5.1] - 2026-09-30

### Changed

- The knight, bishop, rook and king square tables were retuned on
  Cadence's own games, replacing hand-written values.

Test 39: +110.11 (between +86.63 and +134.60). At 40 seconds plus 0.4,
test 40: +115.46 (between +97.29 and +134.26).

## [0.5.0] - 2026-09-22

Starts the evaluation work. It also carries two changes made after 0.4.10.

### Added

- ProbCut: the search cuts a position short when a quick, shallow search
  of a capture already shows the position is good enough.
- `UCI_LimitStrength` and `UCI_Elo`, for playing at a weaker level. Off by
  default.

ProbCut, test 38: +27.40 (give or take 11.26), 2,224 games.

## [0.4.10] - 2026-09-07

### Added

- More than one search thread, through the `Threads` option.

Not tested this way. The tests run one thread on each side, so they
cannot see this change.

## [0.4.9] - 2026-09-07

### Added

- Pondering: thinking on the opponent's time, through the `Ponder` option.

Not tested this way. The tests run with pondering off, so they cannot see
this change.

## [0.4.8] - 2026-09-04

### Added

- Correction history: the engine remembers how wrong its evaluation has
  been in similar pawn structures, and corrects for it.

Test 35: +10.42 (give or take 6.45), 6,340 games.

## [0.4.7] - 2026-09-01

### Added

- Late move pruning: when little search depth is left, quiet moves near
  the end of the list are skipped.

Test 32: +22.67 (give or take 10.15), 2,624 games.

## [0.4.6] - 2026-08-30

### Added

- Reverse futility pruning: a position that is already far ahead is cut
  short without searching its moves.

Test 29: +31.39 (give or take 12.03), 1,820 games.

## [0.4.5] - 2026-08-30

### Added

- Futility pruning: near the end of a search line, quiet moves that cannot
  catch up are skipped.

Test 28: +40.68 (give or take 14.06), 1,450 games.

## [0.4.4] - 2026-08-30

### Added

- The history heuristic: quiet moves that worked well elsewhere in the
  search are tried earlier.

Test 27: +80.66 (give or take 20.79), 798 games.

## [0.4.3] - 2026-08-30

### Added

- Late move reductions: moves late in the list are searched less deeply
  first, and fully only if they look promising.

Test 26: +61.65 (give or take 17.78), 1,008 games.

## [0.4.2] - 2026-08-29

### Added

- Null-move pruning: the engine passes a turn in its head, and if it is
  still doing well enough, it stops searching that line.

Test 24: +103.41 (give or take 22.83), 626 games.

## [0.4.1] - 2026-08-28

### Changed

- Time management: the engine no longer starts a new search depth that
  the clock would not let it finish.

Test 21: +14.24 (give or take 7.35), 3,930 games.

## [0.4.0] - 2026-08-28

Starts the search work. No change to how the engine plays: its benchmark
count is the same as 0.3.0's.

## [0.3.0] - 2026-08-27

The first tagged version. An alpha-beta search with a transposition table,
move ordering, quiescence search, check extensions and principal variation
search. Each was tested on its own before versions counted tests.

## Tested and not kept, 0.4.0 to 0.4.8

These changes were tested and thrown away.

- A different way of sharing time across a game. Test 22: -29.90 (give or
  take 11.90).
- Sharing time by where the search spends its effort. Test 23: -4.10 (give
  or take 5.00).
- Delta pruning. Test 30: -0.99 (give or take 3.71).
- Late move reductions sized by the move's history. Test 31: -37.26 (give
  or take 13.98).
- Singular extensions. Test 33: -19.35 (give or take 10.33).
- Static exchange evaluation (SEE) on captures in the main search. Test 34:
  +2.81 (give or take 3.64). The result never became clear, so it was not
  kept.

[Unreleased]: https://github.com/grounzero/cadence/compare/0.7.0...main
[0.7.0]: https://github.com/grounzero/cadence/compare/0.6.0...0.7.0
[0.6.0]: https://github.com/grounzero/cadence/compare/0.5.23...0.6.0
[0.5.23]: https://github.com/grounzero/cadence/compare/0.5.22...0.5.23
[0.5.22]: https://github.com/grounzero/cadence/compare/0.5.21...0.5.22
[0.5.21]: https://github.com/grounzero/cadence/compare/0.5.20...0.5.21
[0.5.20]: https://github.com/grounzero/cadence/compare/0.5.19...0.5.20
[0.5.19]: https://github.com/grounzero/cadence/compare/0.5.18...0.5.19
[0.5.18]: https://github.com/grounzero/cadence/compare/0.5.17...0.5.18
[0.5.17]: https://github.com/grounzero/cadence/compare/0.5.16...0.5.17
[0.5.16]: https://github.com/grounzero/cadence/compare/0.5.15...0.5.16
[0.5.15]: https://github.com/grounzero/cadence/compare/0.5.14...0.5.15
[0.5.14]: https://github.com/grounzero/cadence/compare/0.5.13...0.5.14
[0.5.13]: https://github.com/grounzero/cadence/compare/0.5.12...0.5.13
[0.5.12]: https://github.com/grounzero/cadence/compare/0.5.11...0.5.12
[0.5.11]: https://github.com/grounzero/cadence/compare/0.5.10...0.5.11
[0.5.10]: https://github.com/grounzero/cadence/compare/0.5.9...0.5.10
[0.5.9]: https://github.com/grounzero/cadence/compare/0.5.8...0.5.9
[0.5.8]: https://github.com/grounzero/cadence/compare/0.5.7...0.5.8
[0.5.7]: https://github.com/grounzero/cadence/compare/0.5.6...0.5.7
[0.5.6]: https://github.com/grounzero/cadence/compare/0.5.5...0.5.6
[0.5.5]: https://github.com/grounzero/cadence/compare/0.5.4...0.5.5
[0.5.4]: https://github.com/grounzero/cadence/compare/0.5.3...0.5.4
[0.5.3]: https://github.com/grounzero/cadence/compare/0.5.2...0.5.3
[0.5.2]: https://github.com/grounzero/cadence/compare/0.5.1...0.5.2
[0.5.1]: https://github.com/grounzero/cadence/compare/0.5.0...0.5.1
[0.5.0]: https://github.com/grounzero/cadence/compare/0.4.10...0.5.0
[0.4.10]: https://github.com/grounzero/cadence/compare/0.4.9...0.4.10
[0.4.9]: https://github.com/grounzero/cadence/compare/0.4.8...0.4.9
[0.4.8]: https://github.com/grounzero/cadence/compare/0.4.7...0.4.8
[0.4.7]: https://github.com/grounzero/cadence/compare/0.4.6...0.4.7
[0.4.6]: https://github.com/grounzero/cadence/compare/0.4.5...0.4.6
[0.4.5]: https://github.com/grounzero/cadence/compare/0.4.4...0.4.5
[0.4.4]: https://github.com/grounzero/cadence/compare/0.4.3...0.4.4
[0.4.3]: https://github.com/grounzero/cadence/compare/0.4.2...0.4.3
[0.4.2]: https://github.com/grounzero/cadence/compare/0.4.1...0.4.2
[0.4.1]: https://github.com/grounzero/cadence/compare/0.4.0...0.4.1
[0.4.0]: https://github.com/grounzero/cadence/compare/0.3.0...0.4.0
[0.3.0]: https://github.com/grounzero/cadence/tree/0.3.0
