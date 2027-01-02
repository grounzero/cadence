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

- Releases: the AVX2 and AVX-512 binaries for Windows and Linux, and the Linux aarch64 one, take about 3% to 8% less time for the same search, because a record of the bench guides the compiler.
- Install scripts: a copy installed before 0.6.0 is replaced only if you answer yes or use `--update`; `--yes` alone keeps it.
- Install scripts: a second copy of Cadence that you keep is yours to manage. `--uninstall` names it but no longer offers to remove it.
- Tools: `cadence-tools convert` holds out whole blocks of a binpack file instead of single chains, so a game stored as several chains is split only where it runs into another block.

### Fixed

- Training: `cadence-train` stops at an option its command does not read, and a run prints more of its settings.

## [0.7.3-rc.1] - 2026-12-30

### Added

- Search: singular extensions. A move that stands out from the rest is searched deeper (+10.7 Elo).
- Datagen and tools: kept positions can be searched again at a chosen number of nodes, games can be printed as text, and binpack files of Chess960 games can be read.

### Changed

- Evaluation: a new network (+13.1 Elo), trained on twice as many positions from [test80-bt4-relabel](https://huggingface.co/datasets/xushawn/test80-bt4-relabel), Leela Chess Zero's training data scored by its BT4 network, under the [Open Database License (ODbL)](https://opendatacommons.org/licenses/odbl/1-0/).
- Search: the table's move is searched less deeply when another move comes close to it (+7.2 Elo).
- Search: late quiet moves are given up at winning mate and tablebase scores too.
- Speed: quiet moves are made only when needed, and the network is worked out faster.
- Speed, on Linux: huge pages of memory are used where the system gives them.
- Installers: each kind of failure has its own exit code, and `install.sh` needs bash.
- Tools: Mac OpenBench workers now run at full speed.

### Fixed

- Time: with `Ponder` on, the engine could lose a long game without increment on time.
- Search: a stored mate score is not used where the fifty-move rule could end the game first.
- UCI: no `info` line can follow a `bestmove`.
- UCI: with `UCI_LimitStrength` on, `info currmove` names moves only for the line the GUI is shown.
- Tools: `cadence-tools convert --dedup` prints the right count of repeated positions with `--report-sample`.

Elo is from self-play at 40+0.4 and leans high (tests 170, 174 and 180).

## [0.7.2] - 2026-12-20

### Added

- Evaluation: the built-in network is the fifth, 768 units a perspective with king-bucketed inputs, trained in part on Leela Chess Zero's training data, made available under the [Open Database License (ODbL)](https://opendatacommons.org/licenses/odbl/1-0/).
- Datagen and tools: `cadence datagen values --what researched --syzygy DIR` searches each kept position of 6 to 9 pieces again with the tables probed, and `cadence-tools convert --researched DIR` takes that score as its label.
- Datagen and tools: `cadence datagen values --what proven --syzygy DIR` writes the result the Syzygy tables prove for each stored move, and `cadence-tools convert --proven DIR --proven-score N` takes it as the training target.
- Datagen: `--margins table` has reverse futility and futility pruning read the table's score where its bound beats the static evaluation, off by default.
- Tools: `cadence-tools convert --binpack FILE --binpack-take N|matched` reads positions from binpack files through the same filters, each score kept at the same win chance.
- Tools: `cadence-tools convert --values DIR` reports how far each kept position's score is from its value, and `--disagreement-keep` and `--disagreement-copy` weight the positions by it.
- Training: a bucketed run writes each checkpoint's `folded.bin`, which `cadence-tools forward --raw` reads.
- Training: `cadence-train run --hidden 768` trains the third width the engine reads.
- Datagen: `cadence datagen run`, `verify`, `values` and `walk` take `--net FILE`, a network file to play with in place of the built-in one. Either is refused unless its header says self-play, and each chunk's header names the file's SHA-256.
- Evaluation and training: a network may hold eight output layers, one for each band of four pieces on the board, named in its header; the engine reads the layer the board's pieces pick, and `cadence-train run --outputs pieces` trains one over king-bucketed inputs. A network with one output layer reads as before.

### Changed

- Search: thirteen search constants take the values a tune with the fourth network settled on, among them the pruning margins, the null move and late move reductions, and the history and correction limits.
- Search: the null move is not tried where the table holds an upper or exact bound below beta.
- Search: a check given by a side at least five pawns ahead is not extended when the side in check holds a minor piece at most beside its king and pawns.
- UCI: the engine lists only the standard options, and the search constants are listed and read only by a build made with `make TUNE=1`.
- Speed: a king crossing the middle of the board or changing bucket refreshes its side's sums from a saved copy, and whether a move gives check is read from the squares its piece checks from. Play is unchanged.
- Training: `cadence-tools convert` records the hash of each file it writes in `verified.tsv`, and `cadence-train` takes it for a file unchanged since.
- Build: the pinned toolchain is Rust 1.100.0, and a crate version is taken only once it has been published for seven days. A build from source needs Rust 1.100 or later.
- Datagen and tools: the dataset filter drops a position scored as a table's result as it drops a mate, so `cadence-tools convert --mate-score N` and `--proven-score N` take N from 1 to 31,486, below every such score.

### Fixed

- Search: a table's floor raises alpha at a PV node only where the window stays open, and at the last ply the stack holds, checkmate, stalemate and the fifty-move draw are scored before the evaluation.
- Search: a stored result counts a line as up to twice its depth for the fifty-move rule, a table's win or loss is stored to answer at a zero clock alone, and at half-move 99 pruning stands down and the stand pat is the draw unless a pawn can move.
- Search: futility and late-move pruning give no move up while every move searched loses, so a node no longer returns a mate for a position that is not lost.

### Removed

- Tools: `cadence texel`, which fitted the handcrafted evaluation's weights, and the weight file it started from.

The fifth network scored +23.52 against 0.7.1+13 at 8+0.08, +40.88 at 40+0.4 and +19.31 in Chess960 (tests 162, 163 and 164). The tuned search constants scored +12.11 at 40+0.4 (test 145) and +38.79 in Chess960 as a no-cost check (test 146), and refusing the null move under a table bound scored +3.46 (test 151) and +0.76 in Chess960 (test 152). As no-cost checks, the fifty-move guards scored +2.15 (test 155), giving no move up while lost +1.15 over a fixed 20,002 games (test 156), and the check extension's new limit +0.16 (test 159). The table floor and last-ply fix is a correctness fix, merged on its tests. Each is a self-play estimate, the passes from tests stopped at their first crossing, so they lean high, and none is a rating.

## [0.7.1] - 2026-12-03

### Added

- Evaluation: the built-in network is the fourth, trained on games the third network played, with mirrored inputs.
- Search: the table bucket of the position a move reaches is prefetched, and the bench runs about 8% faster.
- Search: sixteen more search constants can be set by a tuner.
- Networks: a net file may name king buckets as its input layout, and a net 768 units wide a perspective loads.
- Training: `cadence-train run --inputs bucketed` and `--inputs mirrored` train those layouts.
- Datagen: `cadence datagen walk` and `cadence datagen values` read a setting's labels and each stored move's handcrafted evaluation.
- Datagen: `--stand-pat fail-soft` answers a quiescence stand-pat cut with the stand pat, off by default.
- Tools: `cadence-tools forward` prints the offset rounding leaves between a net and its unquantised weights.
- Releases: `SOURCE` names the commit of the tag, and a static `linux-aarch64-musl` build brings a release to ten binaries.

### Changed

- Options: `Threads` goes up to 1024 and `Hash` up to 262144 MB, and `Hash` over twice the free memory is refused on Linux with a reason.
- Search: quiet moves are keyed when the picker reaches them.
- Search: a node visited again takes its static evaluation from the table.
- Speed: a move's accumulator update is written once, in its slot of the stack.
- Strength levels: the five `UCI_Elo` levels are refitted on the network.
- Install scripts: gh stays optional, a failed download is tried up to four times, and a source build is checked against the tag's commit and `bench.txt`.

### Fixed

- Time: with no increment, each move keeps back the connection's delay for every move to come before move 150.
- Pondering: `bestmove` names a ponder move where the table holds one after the move played, and `ponderhit` is timed from when it is read.
- Tablebases: at most 128 table files are open at once, and a stalled read no longer holds up `stop`, `quit` or a timed answer.
- Install scripts: an earlier install the user keeps is recorded, so `--uninstall` offers to remove it.

The fourth network scored +47.74 against 0.7.0 at 8+0.08, +46.51 at 40+0.4 and +61.85 in Chess960 (tests 140, 142 and 143), and keying quiet moves when the picker reaches them scored +2.03 as a no-cost check (test 137). Each is a self-play estimate from a test stopped at its first crossing, so it leans high, and none is a rating.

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

[Unreleased]: https://github.com/grounzero/cadence/compare/0.7.3-rc.1...main
[0.7.3-rc.1]: https://github.com/grounzero/cadence/compare/0.7.2...0.7.3-rc.1
[0.7.2]: https://github.com/grounzero/cadence/compare/0.7.1...0.7.2
[0.7.1]: https://github.com/grounzero/cadence/compare/0.7.0...0.7.1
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
