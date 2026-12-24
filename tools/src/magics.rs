// SPDX-License-Identifier: GPL-3.0-or-later

//! Searches for the magic numbers `core` uses to look up sliding attacks. It shares no attack code
//! with `core` or with the reference generator in `core`'s tests, so one mistake cannot make all
//! three wrong in the same way.

use std::fmt::Write as _;
use std::io::Write as _;
use std::process::ExitCode;

use cadence_core::random::Rng;

const ROOK_DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const BISHOP_DIRS: [(i32, i32); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];

const DEFAULT_SEED: u64 = 0x00CA_DE7C_E5EE_D001;

/// The AND of three random numbers has about one bit in eight set, and numbers that sparse are more
/// often good magics.
fn sparse(rng: &mut Rng) -> u64 {
    rng.next_u64() & rng.next_u64() & rng.next_u64()
}

fn bit(f: i32, r: i32) -> Option<u64> {
    ((0..8).contains(&f) && (0..8).contains(&r))
        .then(|| 1u64 << (u8::try_from(r * 8 + f).expect("in range")))
}

/// Includes the first occupied square in each direction, because the slider attacks that square
/// too.
fn attacks(sq: u32, occ: u64, dirs: &[(i32, i32)]) -> u64 {
    let (f0, r0) = (
        i32::try_from(sq % 8).expect("fits"),
        i32::try_from(sq / 8).expect("fits"),
    );
    let mut out = 0;
    for &(df, dr) in dirs {
        let (mut f, mut r) = (f0 + df, r0 + dr);
        while let Some(b) = bit(f, r) {
            out |= b;
            if occ & b != 0 {
                break;
            }
            f += df;
            r += dr;
        }
    }
    out
}

/// Leaves out the edge squares: a blocker there changes nothing, and each square left out halves
/// the table.
fn mask(sq: u32, dirs: &[(i32, i32)]) -> u64 {
    let (f0, r0) = (
        i32::try_from(sq % 8).expect("fits"),
        i32::try_from(sq / 8).expect("fits"),
    );
    let mut out = 0;
    for &(df, dr) in dirs {
        let (mut f, mut r) = (f0 + df, r0 + dr);
        while bit(f + df, r + dr).is_some() {
            out |= bit(f, r).expect("on board");
            f += df;
            r += dr;
        }
    }
    out
}

struct Found {
    magic: u64,
    tries: u64,
}

fn search(sq: u32, dirs: &[(i32, i32)], rng: &mut Rng) -> Found {
    let mask = mask(sq, dirs);
    let bits = mask.count_ones();
    let shift = 64 - bits;
    let size = 1usize << bits;

    let mut occs = Vec::with_capacity(size);
    let mut refs = Vec::with_capacity(size);
    let mut occ = 0u64;
    loop {
        occs.push(occ);
        refs.push(attacks(sq, occ, dirs));
        occ = occ.wrapping_sub(mask) & mask;
        if occ == 0 {
            break;
        }
    }

    // Marks which slots the current candidate has written, so the table need not be cleared between
    // candidates.
    let mut table = vec![0u64; size];
    let mut epoch = vec![0u64; size];
    let mut tries = 0u64;
    loop {
        tries += 1;
        let magic = sparse(rng);
        // A cheap first test: when the product of the mask and the candidate has few high bits set,
        // the index cannot be spread well.
        if (mask.wrapping_mul(magic) >> 56).count_ones() < 6 {
            continue;
        }
        let ok = occs.iter().zip(&refs).all(|(&occ, &want)| {
            let idx = ((occ & mask).wrapping_mul(magic) >> shift) as usize;
            if epoch[idx] == tries {
                table[idx] == want
            } else {
                epoch[idx] = tries;
                table[idx] = want;
                true
            }
        });
        if ok {
            return Found { magic, tries };
        }
    }
}

fn table_size(dirs: &[(i32, i32)]) -> usize {
    (0..64)
        .map(|sq| 1usize << mask(sq, dirs).count_ones())
        .sum()
}

fn emit(out: &mut String, name: &str, found: &[Found]) {
    let _ = writeln!(out, "#[rustfmt::skip]\nconst {name}: [u64; 64] = [");
    for row in found.chunks(4) {
        let cells: Vec<String> = row.iter().map(|f| format!("0x{:016X}", f.magic)).collect();
        let _ = writeln!(out, "    {},", cells.join(", "));
    }
    let _ = writeln!(out, "];");
}

/// Returns only a usage error as `Err`, because `main` prints the usage text after one. A failed
/// write is reported here instead and exits 1.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let seed = match args.first() {
        None => DEFAULT_SEED,
        Some(s) => parse_seed(s)?,
    };
    let text = generate(seed);
    let mut out = std::io::stdout().lock();
    if let Err(e) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        eprintln!("cadence-tools magics: writing the output: {e}");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

fn generate(seed: u64) -> String {
    let mut rng = Rng::new(seed);

    let rooks: Vec<Found> = (0..64).map(|sq| search(sq, &ROOK_DIRS, &mut rng)).collect();
    let bishops: Vec<Found> = (0..64)
        .map(|sq| search(sq, &BISHOP_DIRS, &mut rng))
        .collect();

    let mut out = String::new();
    let _ = writeln!(out, "// Generated by `cadence-tools magics 0x{seed:016X}`.");
    let _ = writeln!(
        out,
        "// Plain magics, shift = 64 - popcount(mask); rook table {} entries, bishop table {}.",
        table_size(&ROOK_DIRS),
        table_size(&BISHOP_DIRS)
    );
    let _ = writeln!(
        out,
        "// Candidates tried: {} rook, {} bishop.",
        rooks.iter().map(|f| f.tries).sum::<u64>(),
        bishops.iter().map(|f| f.tries).sum::<u64>()
    );
    emit(&mut out, "ROOK_MAGIC_NUMBERS", &rooks);
    emit(&mut out, "BISHOP_MAGIC_NUMBERS", &bishops);
    out
}

fn parse_seed(s: &str) -> Result<u64, String> {
    let (digits, radix) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => (hex, 16),
        None => (s, 10),
    };
    u64::from_str_radix(&digits.replace('_', ""), radix)
        .map_err(|e| format!("`{s}` is not a seed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::{BISHOP_DIRS, DEFAULT_SEED, ROOK_DIRS, attacks, generate, mask, parse_seed};

    fn numbers(source: &str, name: &str) -> Vec<u64> {
        let head = format!("const {name}: [u64; 64] = [");
        let start = source.find(&head).unwrap_or_else(|| panic!("no {name}")) + head.len();
        let end = start + source[start..].find("];").expect("the array closes");
        source[start..end]
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| u64::from_str_radix(t.trim_start_matches("0x"), 16).expect(t))
            .collect()
    }

    #[test]
    fn the_default_seed_regenerates_the_numbers_core_compiles() {
        let core = include_str!("../../core/src/magic.rs");
        assert!(
            core.contains(&format!("magics 0x{DEFAULT_SEED:016X}")),
            "core names another seed"
        );
        let generated = generate(DEFAULT_SEED);
        for name in ["ROOK_MAGIC_NUMBERS", "BISHOP_MAGIC_NUMBERS"] {
            let want = numbers(core, name);
            assert_eq!(want.len(), 64, "{name} in core");
            assert_eq!(numbers(&generated, name), want, "{name}");
        }
    }

    /// With the edge squares left out, a rook in a corner has twelve mask squares and a bishop in
    /// the centre has nine.
    #[test]
    fn masks_and_slides_follow_the_rules() {
        assert_eq!(mask(0, &ROOK_DIRS).count_ones(), 12);
        assert_eq!(mask(27, &BISHOP_DIRS).count_ones(), 9);
        let blocker = 1u64 << 24;
        assert_eq!(attacks(0, blocker, &ROOK_DIRS) & (1u64 << 32), 0);
        assert_ne!(attacks(0, blocker, &ROOK_DIRS) & blocker, 0);
    }

    #[test]
    fn seeds_parse_in_hex_or_decimal_with_underscores() {
        assert_eq!(parse_seed("0x00CA_DE7C_E5EE_D001"), Ok(DEFAULT_SEED));
        assert_eq!(parse_seed("0X10"), Ok(16));
        assert_eq!(parse_seed("1_000"), Ok(1000));
        assert!(parse_seed("0xZZ").is_err());
        assert!(parse_seed("").is_err());
    }
}
