// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks the engine's quantised evaluation of a net against a second one, written here in f32 from
//! the net file alone. The trainer's unquantised weights, `--raw`, decide the exit only with
//! `--unscaled`, and `--correct-bias` writes a copy of the net whose output bias cancels its mean
//! offset from them.

use std::path::Path;
use std::process::ExitCode;

use cadence_core::chess960::dfrc_fen;
use cadence_core::features::{bucketed_feature_index, feature_index, mirrored_feature_index};
use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_nnue::net::{HEADER_LEN, QA, QB, SCALE};
use cadence_nnue::{AnyNetwork, Inputs, Network, Outputs, output_bucket};

pub const MIN_POSITIONS: usize = 1_000;
/// The largest difference allowed at any position, in centipawns.
pub const MAX_DELTA: f64 = 5.0;
/// The largest mean difference allowed, in centipawns.
pub const MEAN_DELTA: f64 = 1.0;
const DEFAULT_SEED: u64 = 0x2026_1115_f0f0_0001;
/// The longest random walk from a start, so that the positions run from the opening into the
/// middlegame.
const LONGEST_WALK: usize = 120;

const USAGE: &str = "forward --net FILE [--raw FILE [--against FILE] [--scale-factor F [--unscaled \
                     FILE]] [--correct-bias OUT]] [--positions N] [--seed HEX] [--fens FILE]";

/// A net's weights in the file's order, divided back into the units the network was trained in. `H`
/// is the hidden size of one perspective.
struct Reference<const H: usize> {
    columns: Vec<[f32; H]>,
    bias: [f32; H],
    /// One layer for each output bucket the net has, the mover's weights first.
    output: Vec<[[f32; H]; 2]>,
    output_bias: Vec<f32>,
    /// The input layout the net's header names, which must be indexed here as the engine indexes
    /// it.
    inputs: Inputs,
}

impl<const H: usize> Reference<H> {
    /// Each word is divided by the scale it was saved at. The first layer's rows are whatever the
    /// words leave after the biases and the output layers.
    fn from_words(
        words: &[f32],
        (feature, output, output_bias): (f32, f32, f32),
        outputs: Outputs,
    ) -> Reference<H> {
        let count = outputs.count();
        let mut at = words.iter().copied();
        let mut take = |scale: f32| at.next().unwrap_or(0.0) / scale;
        let rows = words.len().saturating_sub(H + count * (2 * H + 1)) / H;
        let columns = (0..rows)
            .map(|_| core::array::from_fn(|_| take(feature)))
            .collect();
        let bias = core::array::from_fn(|_| take(feature));
        let layers = (0..count)
            .map(|_| core::array::from_fn(|_| core::array::from_fn(|_| take(output))))
            .collect();
        let biases = (0..count).map(|_| take(output_bias)).collect();
        Reference {
            columns,
            bias,
            output: layers,
            output_bias: biases,
            inputs: Inputs::Plain,
        }
    }

    fn laid_out(mut self, inputs: Inputs) -> Reference<H> {
        self.inputs = inputs;
        self
    }

    /// Feature weights are stored at a scale of `QA`, output weights at `QB`, and the output bias
    /// at the product of both.
    fn quantised(file: &[u8], outputs: Outputs) -> Reference<H> {
        let words: Vec<f32> = file[HEADER_LEN..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&w| f32::from(i16::from_le_bytes(w)))
            .collect();
        let (qa, qb) = (scale(QA), scale(QB));
        Reference::from_words(&words, (qa, qb, qa * qb), outputs)
    }

    /// The trainer's unquantised file holds the same weights in the same order, as `f32` and with
    /// no padding. For a bucketed net it must be the trainer's folded file.
    fn raw(bytes: &[u8], inputs: Inputs, outputs: Outputs) -> Result<Reference<H>, String> {
        let want = inputs.payload_len_with(outputs, H) * 2;
        if bytes.len() != want {
            return Err(format!("{} bytes where a raw file is {want}", bytes.len()));
        }
        let words: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&w| f32::from_le_bytes(w))
            .collect();
        Ok(Reference::from_words(&words, (1.0, 1.0, 1.0), outputs))
    }

    /// Returns centipawns from the mover's view. The clamp and the square are the network's
    /// activation, so they must be the ones the engine uses.
    fn evaluate(&self, board: &Board) -> f64 {
        let mover = board.side_to_move();
        let bucket = if self.output.len() == 1 {
            0
        } else {
            output_bucket(board.occupied().count())
        };
        let (layer, mut out) = (&self.output[bucket], self.output_bias[bucket]);
        for (persp, weights) in [mover, mover.flip()].into_iter().zip(layer) {
            let mut sums = self.bias;
            let king = board.king_square(persp);
            for sq in board.occupied() {
                if let Some(piece) = board.piece_at(sq) {
                    let index = match self.inputs {
                        Inputs::Plain => feature_index(persp, piece, sq),
                        Inputs::Mirrored => mirrored_feature_index(persp, king, piece, sq),
                        Inputs::Bucketed => bucketed_feature_index(persp, king, piece, sq),
                    };
                    let column = &self.columns[index];
                    for (s, w) in sums.iter_mut().zip(column) {
                        *s += w;
                    }
                }
            }
            for (s, w) in sums.iter().zip(weights) {
                let c = s.clamp(0.0, 1.0);
                out += c * c * w;
            }
        }
        f64::from(out) * f64::from(SCALE)
    }
}

fn engine_eval<const H: usize>(net: &Network<H>, board: &Board) -> i32 {
    let bucket = output_bucket(board.occupied().count());
    net.evaluate(&net.refresh(board), board.side_to_move(), bucket)
}

fn scale(q: i32) -> f32 {
    f32::from(i16::try_from(q).unwrap_or(i16::MAX))
}

/// Each position is the end of a random walk from a start where both sides have their own random
/// Chess960 arrangement.
#[must_use]
pub fn positions(count: usize, seed: u64) -> Vec<Board> {
    let mut rng = Rng::new(seed);
    let mut out = Vec::with_capacity(count);
    while out.len() < count {
        let (white, black) = (rng.below(960), rng.below(960));
        let fen = dfrc_fen(white as u32, black as u32);
        let Ok(mut board) = Board::from_fen(&fen) else {
            continue;
        };
        for _ in 0..rng.below(LONGEST_WALK + 1) {
            let legal = generate_legal(&board);
            let Some(&m) = legal.as_slice().get(rng.below(legal.len().max(1))) else {
                break;
            };
            board.play(m);
        }
        if !generate_legal(&board).is_empty() {
            out.push(board);
        }
    }
    out
}

/// Returns the largest and the mean difference, in centipawns.
#[must_use]
pub fn deltas<const H: usize>(
    net: &Network<H>,
    reference: impl Fn(&Board) -> f64,
    boards: &[Board],
) -> (f64, f64) {
    let mut largest = 0.0_f64;
    let mut total = 0.0;
    for board in boards {
        let engine = engine_eval(net, board);
        let delta = (f64::from(engine) - reference(board)).abs();
        largest = largest.max(delta);
        total += delta;
    }
    let n = u32::try_from(boards.len()).unwrap_or(u32::MAX);
    (largest, total / f64::from(n.max(1)))
}

/// How far a net's evaluations lie from a reference's over a set of positions, in centipawns.
#[derive(Clone, Copy, Debug)]
pub struct Spread {
    /// The largest difference, whatever its sign.
    pub largest: f64,
    /// The mean size of a difference, whatever its sign.
    pub mean: f64,
    /// The mean difference with its sign, which is the part common to every position.
    pub offset: f64,
    /// The mean size of a difference once `offset` is taken out.
    pub about_offset: f64,
}

/// Each difference is the engine's evaluation less the reference's.
#[must_use]
pub fn spread<const H: usize>(
    net: &Network<H>,
    reference: impl Fn(&Board) -> f64,
    boards: &[Board],
) -> Spread {
    let signed: Vec<f64> = boards
        .iter()
        .map(|b| f64::from(engine_eval(net, b)) - reference(b))
        .collect();
    let n = f64::from(u32::try_from(signed.len()).unwrap_or(u32::MAX).max(1));
    let offset = signed.iter().sum::<f64>() / n;
    Spread {
        largest: signed.iter().fold(0.0, |m, d| m.max(d.abs())),
        mean: signed.iter().map(|d| d.abs()).sum::<f64>() / n,
        offset,
        about_offset: signed.iter().map(|d| (d - offset).abs()).sum::<f64>() / n,
    }
}

/// Each line is a FEN, or its first four fields as an opening book gives them.
///
/// # Errors
///
/// Fails on a line the board does not accept, and gives its number.
pub fn listed(text: &str) -> Result<Vec<Board>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }
        let fen = match fields.len() {
            n if n >= 6 && fields[4].parse::<u32>().is_ok() => fields[..6].join(" "),
            n if n >= 4 => format!("{} 0 1", fields[..4].join(" ")),
            _ => return Err(format!("line {}: not a position", i + 1)),
        };
        out.push(Board::from_fen(&fen).map_err(|e| format!("line {}: {e:?}", i + 1))?);
    }
    Ok(out)
}

/// Each line of `text` is the trainer's evaluation in centipawns, a tab and a FEN. The result is
/// for a person to read and decides nothing.
///
/// # Errors
///
/// Fails on a line of any other form, on a FEN the board does not accept, or if there is no line.
fn against<const H: usize>(
    net: &Network<H>,
    raw: &Reference<H>,
    text: &str,
) -> Result<String, String> {
    let (mut n, mut raw_sum, mut raw_max, mut net_sum, mut net_max) =
        (0_u32, 0.0, 0.0_f64, 0.0, 0.0_f64);
    let mut worst = (0.0_f64, String::new());
    for (i, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let (cp, fen) = line
            .split_once('\t')
            .ok_or_else(|| format!("line {}: no tab", i + 1))?;
        let trainer: f64 = cp
            .trim()
            .parse()
            .map_err(|_| format!("line {}: `{cp}`", i + 1))?;
        let board = Board::from_fen(fen.trim()).map_err(|e| format!("line {}: {e:?}", i + 1))?;
        let reference = raw.evaluate(&board);
        let engine = f64::from(engine_eval(net, &board));
        let (dr, dn) = ((trainer - reference).abs(), (trainer - engine).abs());
        if dr > worst.0 {
            worst = (
                dr,
                format!(
                    "{} (trainer {trainer:.2} cp, reference {reference:.2} cp)",
                    fen.trim()
                ),
            );
        }
        raw_max = raw_max.max(dr);
        net_max = net_max.max(dn);
        raw_sum += dr;
        net_sum += dn;
        n += 1;
    }
    if n == 0 {
        return Err("no positions".to_string());
    }
    let count = f64::from(n);
    Ok(format!(
        "forward: against the trainer's own evaluation of {n} positions, a reading that decides \
         nothing: the raw weights' reference max |delta| {raw_max:.3} cp, mean {:.3} cp; the net \
         file's integer path max |delta| {net_max:.3} cp, mean {:.3} cp\n  largest reference \
         difference: {}",
        raw_sum / count,
        net_sum / count,
        worst.1
    ))
}

/// # Errors
///
/// Fails if a file cannot be read, the engine refuses the net, there are fewer than
/// [`MIN_POSITIONS`] positions or a flag is unknown.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let (mut net_path, mut raw_path, mut count, mut seed) =
        (None, None, MIN_POSITIONS, DEFAULT_SEED);
    let (mut against_path, mut factor, mut unscaled_path) = (None, None, None);
    let (mut fens_path, mut corrected_path) = (None, None);
    let mut words = args.iter();
    while let Some(flag) = words.next() {
        let value = words
            .next()
            .ok_or_else(|| format!("{flag} needs a value; usage: {USAGE}"))?;
        match flag.as_str() {
            "--net" => net_path = Some(value.clone()),
            "--raw" => raw_path = Some(value.clone()),
            "--against" => against_path = Some(value.clone()),
            "--unscaled" => unscaled_path = Some(value.clone()),
            "--fens" => fens_path = Some(value.clone()),
            "--correct-bias" => corrected_path = Some(value.clone()),
            "--scale-factor" => match value.parse::<f64>() {
                Ok(f) if f.is_finite() && f > 0.0 => factor = Some(f),
                _ => return Err(format!("--scale-factor {value}, where a factor is above 0")),
            },
            "--positions" => count = value.parse().map_err(|_| format!("--positions {value}"))?,
            "--seed" => {
                seed = u64::from_str_radix(value, 16).map_err(|_| format!("--seed {value}"))?;
            }
            other => return Err(format!("unknown flag {other}; usage: {USAGE}")),
        }
    }
    let net_path = net_path.ok_or_else(|| format!("--net is needed; usage: {USAGE}"))?;
    if count < MIN_POSITIONS {
        return Err(format!(
            "{count} positions, where a reading needs {MIN_POSITIONS}"
        ));
    }
    if corrected_path.is_some() && raw_path.is_none() {
        return Err("--correct-bias reads --raw, the weights the offset is measured from".into());
    }
    let boards = match &fens_path {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let boards = listed(&text).map_err(|e| format!("{path}: {e}"))?;
            if boards.len() < MIN_POSITIONS {
                return Err(format!(
                    "{path}: {} positions, where a reading needs {MIN_POSITIONS}",
                    boards.len()
                ));
            }
            boards
        }
        None => positions(count, seed),
    };
    let read = |p: &str| std::fs::read(Path::new(p)).map_err(|e| format!("{p}: {e}"));
    let file = read(&net_path)?;
    let net = AnyNetwork::from_bytes(&file).map_err(|e| format!("{net_path}: {e}"))?;
    let raw = match raw_path {
        Some(p) => Some((read(&p)?, p)),
        None => None,
    };
    let against = match against_path {
        Some(path) => {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            Some((text, path))
        }
        None => None,
    };
    let unscaled = match unscaled_path {
        Some(p) => Some((read(&p)?, p)),
        None => None,
    };
    let reading = Reading {
        factor,
        unscaled: unscaled
            .as_ref()
            .map(|(bytes, p)| (bytes.as_slice(), p.as_str())),
        file: &file,
        boards: &boards,
        listed: fens_path.as_deref(),
        corrected: corrected_path.as_deref(),
        raw: raw
            .as_ref()
            .map(|(bytes, p)| (bytes.as_slice(), p.as_str())),
        against: against
            .as_ref()
            .map(|(text, p)| (text.as_str(), p.as_str())),
        seed,
    };
    let passed = match net {
        AnyNetwork::Narrow(net) => reading.report(&net)?,
        AnyNetwork::Wide(net) => reading.report(&net)?,
        AnyNetwork::Wider(net) => reading.report(&net)?,
    };
    println!(
        "  not examined: positions in check or late endgames beyond a {LONGEST_WALK}-ply walk"
    );
    println!("  not examined: the feature index, which the train crate's index test compares");
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Everything a run reads except the net, which is passed apart because its width is a type
/// parameter.
struct Reading<'a> {
    file: &'a [u8],
    boards: &'a [Board],
    raw: Option<(&'a [u8], &'a str)>,
    against: Option<(&'a str, &'a str)>,
    seed: u64,
    /// What the export multiplied the net's output layer by. The net is then compared with the raw
    /// weights' evaluation times this.
    factor: Option<f64>,
    /// The same checkpoint exported without the factor. The scaled net's error may be this one's,
    /// multiplied by a factor above 1, plus at most `MAX_DELTA` or, for the mean, `MEAN_DELTA`.
    unscaled: Option<(&'a [u8], &'a str)>,
    /// The file the positions came from, if they were not drawn from `seed`.
    listed: Option<&'a str>,
    /// Where to write a copy of the net whose output bias cancels the common offset.
    corrected: Option<&'a str>,
}

impl Reading<'_> {
    /// Returns whether every comparison that decides the exit passed.
    fn report<const H: usize>(&self, net: &Network<H>) -> Result<bool, String> {
        let raw = match self.raw {
            Some((bytes, p)) => Some(
                Reference::<H>::raw(bytes, net.inputs(), net.outputs())
                    .map_err(|e| format!("{p}: {e}"))?
                    .laid_out(net.inputs()),
            ),
            None => None,
        };
        if self.factor.is_some() && (raw.is_none() || self.against.is_some()) {
            return Err("--scale-factor reads --raw, and not --against".to_string());
        }
        if self.unscaled.is_some() && self.factor.is_none() {
            return Err("--unscaled is read with --scale-factor".to_string());
        }
        if let Some((text, path)) = self.against {
            let raw = raw
                .as_ref()
                .ok_or("--against needs --raw, the unquantised weights the trainer evaluated")?;
            println!(
                "{}",
                against(net, raw, text).map_err(|e| format!("{path}: {e}"))?
            );
        }
        let within = |largest: f64, mean: f64| largest <= MAX_DELTA && mean <= MEAN_DELTA;
        let quantised = Reference::<H>::quantised(self.file, net.outputs());
        let quantised = quantised.laid_out(net.inputs());
        let (largest, mean) = deltas(net, |b| quantised.evaluate(b), self.boards);
        let passed = within(largest, mean);
        let source = match self.listed {
            Some(path) => format!("from {path}"),
            None => format!("from seed {:016x}", self.seed),
        };
        println!(
            "forward: against the net file, {} positions {source}, hidden width {H}: max \
             |delta| {largest:.3} cp, mean {mean:.3} cp, {} (bounds {MAX_DELTA} and {MEAN_DELTA})",
            self.boards.len(),
            if passed { "PASS" } else { "FAIL" }
        );
        let Some(raw) = raw else {
            return Ok(passed);
        };
        let factor = self.factor.unwrap_or(1.0);
        let now = spread(net, |b| factor * raw.evaluate(b), self.boards);
        if let Some(path) = self.corrected {
            self.correct(net, &raw, factor, now.offset, path)?;
        }
        let Some((bytes, path)) = self.unscaled else {
            println!(
                "forward: against the raw weights{}, a training-time reading that decides \
                 nothing: max |delta| {:.3} cp, mean {:.3} cp, {} the bounds; a common offset of \
                 {:+.3} cp, and about it mean {:.3} cp",
                self.factor
                    .map_or_else(String::new, |f| format!(" times {f}")),
                now.largest,
                now.mean,
                if within(now.largest, now.mean) {
                    "within"
                } else {
                    "outside"
                },
                now.offset,
                now.about_offset
            );
            return Ok(passed);
        };
        let before = Network::<H>::load(bytes).map_err(|e| format!("{path}: {e}"))?;
        let was = spread(&before, |b| raw.evaluate(b), self.boards);
        // Scaling up multiplies the error the net already had, but scaling down may leave it as it
        // was. The mean is taken about each net's own offset, because rounding gives each net a
        // different one.
        let grown = factor.max(1.0);
        let kept = now.largest <= grown * was.largest + MAX_DELTA
            && now.about_offset <= grown * was.about_offset + MEAN_DELTA;
        println!(
            "forward: after scaling by {factor}, against the raw weights times it: max |delta| \
             {:.3} cp; a common offset of {:+.3} cp, and about it mean {:.3} cp, {} (the unscaled \
             net's {:.3}, and about its offset of {:+.3} its mean {:.3}{}, and at most {MAX_DELTA} \
             and {MEAN_DELTA} more); the plain mean is {:.3} cp, and an exact scaling would leave \
             {:.3} and {:.3}",
            now.largest,
            now.offset,
            now.about_offset,
            if kept { "PASS" } else { "FAIL" },
            was.largest,
            was.offset,
            was.about_offset,
            if factor > 1.0 {
                " times the factor"
            } else {
                ""
            },
            now.mean,
            factor * was.largest,
            factor * was.about_offset
        );
        Ok(passed && kept)
    }

    /// `offset` is the net's mean evaluation less the raw weights' times `factor`, so the bias
    /// moves the other way.
    fn correct<const H: usize>(
        &self,
        net: &Network<H>,
        raw: &Reference<H>,
        factor: f64,
        offset: f64,
        path: &str,
    ) -> Result<(), String> {
        let mut bytes = net.to_bytes();
        // The file ends with one bias for each output layer, and all of them move by the same
        // amount.
        let count = net.outputs().count();
        let first = bytes.len() - 2 * count;
        // One unit of the bias is `SCALE / (QA * QB)` centipawns.
        let units = (-offset * f64::from(QA * QB) / f64::from(SCALE)).round();
        let mut moves = Vec::with_capacity(count);
        for at in (first..bytes.len()).step_by(2) {
            let bias = i16::from_le_bytes([bytes[at], bytes[at + 1]]);
            let moved = f64::from(bias) + units;
            if !(f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&moved) {
                return Err(format!(
                    "an offset of {offset:+.3} cp would take an output bias to {moved}, outside 16 \
                     bits"
                ));
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "held inside i16 just above"
            )]
            let moved = moved as i16;
            bytes[at..at + 2].copy_from_slice(&moved.to_le_bytes());
            moves.push((bias, moved));
        }
        let (bias, moved) = moves[0];
        let layers = if count > 1 {
            format!(" in the first of {count} output layers, each moved as much")
        } else {
            String::new()
        };
        let corrected = Network::<H>::load(&bytes).map_err(|e| format!("{path}: {e}"))?;
        let after = spread(&corrected, |b| factor * raw.evaluate(b), self.boards);
        std::fs::write(Path::new(path), &bytes).map_err(|e| format!("{path}: {e}"))?;
        println!(
            "forward: output bias moved from {bias} to {moved}{layers}, {:+.3} cp, against a common \
             offset of {offset:+.3} cp; the net written to {path} has an offset of {:+.3} cp, max \
             |delta| {:.3} cp and mean {:.3} cp against the raw weights{}",
            f64::from(moved - bias) * f64::from(SCALE) / f64::from(QA * QB),
            after.offset,
            after.largest,
            after.mean,
            self.factor
                .map_or_else(String::new, |f| format!(" times {f}"))
        );
        Ok(())
    }
}
