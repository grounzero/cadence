// SPDX-License-Identifier: GPL-3.0-or-later

//! The tune build's UCI options, the values a search reads and the `cadence spsa` block all come
//! from [`PARAMS`]. A net's search reads [`Tunables::DEFAULT`] or what the UCI session moved it to;
//! the handcrafted evaluation's reads [`Tunables::HCE`], frozen, which `bench` reads by
//! construction.

use std::io::Write;
use std::process::ExitCode;

use crate::search::SINGULAR_OFF;

/// The search reads integers only, so a float is converted once, here.
pub const MILLI: i32 = 1000;

/// The discriminant indexes [`PARAMS`] and [`Tunables`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tunable {
    ReverseFutilityMargin,
    LmpMultiplier,
    FutilityMargin,
    ProbcutMargin,
    AspirationDelta,
    NullBase,
    NullDepthFactor,
    LmrBase,
    LmrFactor,
    LmrHistoryDivisor,
    HistoryBonusScale,
    CorrectionMaxWeight,
    CorrectionMaxDelta,
    AspirationWidening,
    AspirationDepth,
    QuiescenceSeeMargin,
    IirDepth,
    LmpDepth,
    FutilityDepth,
    ProbcutDepth,
    ProbcutReduction,
    SingularDepth,
    SingularMargin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A UCI `spin` and an SPSA `int`, stored as given.
    Int,
    /// A UCI `string` and an SPSA `float`, stored in thousandths of the declared unit.
    Float,
}

/// `default` is the compiled-in value a net's search starts from, and the range is where a tune
/// may move it.
#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub tunable: Tunable,
    pub name: &'static str,
    pub kind: Kind,
    pub default: i32,
    /// What the handcrafted evaluation's search reads, `0.6.0`'s value and never tuned.
    pub hce: i32,
    pub min: i32,
    pub max: i32,
    /// In declared units, printed for the tuner and read by nothing else.
    pub c_end: f64,
    pub r_end: f64,
}

/// A row is a parameter's whole declaration, so the UCI option and the tune input cannot disagree.
pub const PARAMS: &[Param] = &[
    // Centipawns per ply. The rule has no depth limit, so this is its only bound and is chosen to
    // bound as well as to size.
    Param {
        tunable: Tunable::ReverseFutilityMargin,
        name: "reverse_futility_margin",
        kind: Kind::Int,
        default: 101,
        hce: 150,
        min: 50,
        max: 400,
        c_end: 17.5,
        r_end: 0.002,
    },
    // Thousandths of a move per ply squared. The weak end is the large one: at zero every quiet
    // move behind the third is given up, at two the rule reaches almost nothing.
    Param {
        tunable: Tunable::LmpMultiplier,
        name: "lmp_multiplier",
        kind: Kind::Float,
        default: 1189,
        hce: MILLI / 2,
        min: 0,
        max: 2 * MILLI,
        c_end: 0.1,
        r_end: 0.002,
    },
    // Centipawns per ply. Linear because the material a search can win grows with its moves, not
    // their square.
    Param {
        tunable: Tunable::FutilityMargin,
        name: "futility_margin",
        kind: Kind::Int,
        default: 106,
        hce: 150,
        min: 50,
        max: 400,
        c_end: 17.5,
        r_end: 0.002,
    },
    // Read against the tree the other margins leave, so a change to reverse futility, futility or
    // late move pruning reopens it.
    Param {
        tunable: Tunable::ProbcutMargin,
        name: "probcut_margin",
        kind: Kind::Int,
        default: 29,
        hce: 100,
        min: 25,
        max: 250,
        c_end: 11.25,
        r_end: 0.002,
    },
    // Centipawns either side of the last completed iteration's score, widened on each failure.
    Param {
        tunable: Tunable::AspirationDelta,
        name: "aspiration_delta",
        kind: Kind::Int,
        default: 30,
        hce: 24,
        min: 8,
        max: 64,
        c_end: 2.8,
        r_end: 0.002,
    },
    // Thousandths of a ply: the null move's reduction at depth zero.
    Param {
        tunable: Tunable::NullBase,
        name: "null_base",
        kind: Kind::Float,
        default: 3432,
        hce: 3000,
        min: MILLI,
        max: 6 * MILLI,
        c_end: 0.25,
        r_end: 0.002,
    },
    // Thousandths of a ply per ply of depth.
    Param {
        tunable: Tunable::NullDepthFactor,
        name: "null_depth_factor",
        kind: Kind::Float,
        default: 428,
        hce: 334,
        min: 100,
        max: MILLI,
        c_end: 0.045,
        r_end: 0.002,
    },
    // Thousandths of a ply: the reduction where either logarithm is zero.
    Param {
        tunable: Tunable::LmrBase,
        name: "lmr_base",
        kind: Kind::Float,
        default: 1230,
        hce: 1000,
        min: 0,
        max: 3 * MILLI,
        c_end: 0.15,
        r_end: 0.002,
    },
    // Thousandths of a ply per unit of the two logarithms' product.
    Param {
        tunable: Tunable::LmrFactor,
        name: "lmr_factor",
        kind: Kind::Float,
        default: 309,
        hce: 250,
        min: 50,
        max: MILLI,
        c_end: 0.0475,
        r_end: 0.002,
    },
    // The history a ply of reduction is worth.
    Param {
        tunable: Tunable::LmrHistoryDivisor,
        name: "lmr_history_divisor",
        kind: Kind::Int,
        default: 1921,
        hce: 1024,
        min: 256,
        max: 8192,
        c_end: 256.0,
        r_end: 0.002,
    },
    // What makes the history's ageing term carry most of a bonus away near the cap. It leaves the
    // sort's order unchanged, multiplying every entry alike.
    Param {
        tunable: Tunable::HistoryBonusScale,
        name: "history_bonus_scale",
        kind: Kind::Int,
        default: 32,
        hce: 16,
        min: 4,
        max: 64,
        c_end: 3.0,
        r_end: 0.002,
    },
    // The ceiling on one observation's weight in the correction's mean, in 256ths.
    Param {
        tunable: Tunable::CorrectionMaxWeight,
        name: "correction_max_weight",
        kind: Kind::Int,
        default: 16,
        hce: 16,
        min: 4,
        max: 64,
        c_end: 2.0,
        r_end: 0.002,
    },
    // A larger disagreement is a tactic, not an evaluation error, and would dominate the mean. A
    // tune moves it no further than the correction table's `DELTA_CEILING`.
    Param {
        tunable: Tunable::CorrectionMaxDelta,
        name: "correction_max_delta",
        kind: Kind::Int,
        default: 797,
        hce: 1024,
        min: 128,
        max: 2048,
        c_end: 96.0,
        r_end: 0.002,
    },
    // Thousandths: what each failure multiplies the window's half-width by.
    Param {
        tunable: Tunable::AspirationWidening,
        name: "aspiration_widening",
        kind: Kind::Float,
        default: 1940,
        hce: 2000,
        min: 1250,
        max: 4 * MILLI,
        c_end: 0.1375,
        r_end: 0.002,
    },
    // Below it the iterations are too cheap and their scores too unsettled for a window to pay.
    Param {
        tunable: Tunable::AspirationDepth,
        name: "aspiration_depth",
        kind: Kind::Int,
        default: 4,
        hce: 4,
        min: 2,
        max: 8,
        c_end: 0.5,
        r_end: 0.002,
    },
    // The least an exchange may win for the quiescence search to try its capture.
    Param {
        tunable: Tunable::QuiescenceSeeMargin,
        name: "quiescence_see_margin",
        kind: Kind::Int,
        default: -22,
        hce: 0,
        min: -200,
        max: 100,
        c_end: 15.0,
        r_end: 0.002,
    },
    // The shallowest node searched shallower for the move its table did not name.
    Param {
        tunable: Tunable::IirDepth,
        name: "iir_depth",
        kind: Kind::Int,
        default: 4,
        hce: 4,
        min: 3,
        max: 8,
        c_end: 0.5,
        r_end: 0.002,
    },
    // Above eight the reduction has almost nothing left to delete: 24,000 such moves against 13.3
    // million inside, over the bench. From depth four up the reduction already searches 94% of the
    // moves this rule gives up.
    Param {
        tunable: Tunable::LmpDepth,
        name: "lmp_depth",
        kind: Kind::Int,
        default: 8,
        hce: 8,
        min: 4,
        max: 12,
        c_end: 0.5,
        r_end: 0.002,
    },
    // Past it the rule is off rather than weaker, so only the skip's exemptions have to be right.
    Param {
        tunable: Tunable::FutilityDepth,
        name: "futility_depth",
        kind: Kind::Int,
        default: 3,
        hce: 3,
        min: 1,
        max: 8,
        c_end: 0.5,
        r_end: 0.002,
    },
    // Chosen by a shadow measurement, not tuned, with the reduction and margin: the candidate whose
    // cuts save most while disagreeing with the node's own search no more often than the null
    // move's.
    Param {
        tunable: Tunable::ProbcutDepth,
        name: "probcut_depth",
        kind: Kind::Int,
        default: 5,
        hce: 5,
        min: 3,
        max: 9,
        c_end: 0.5,
        r_end: 0.002,
    },
    // The capture's own ply included. Chosen with the depth and margin as one reading.
    Param {
        tunable: Tunable::ProbcutReduction,
        name: "probcut_reduction",
        kind: Kind::Int,
        default: 4,
        hce: 4,
        min: 2,
        max: 6,
        c_end: 0.5,
        r_end: 0.002,
    },
    // The shallowest node that asks whether its table's move is singular, where a net's search
    // starts. `SINGULAR_OFF` asks nowhere, as the handcrafted evaluation's search does.
    Param {
        tunable: Tunable::SingularDepth,
        name: "singular_depth",
        kind: Kind::Int,
        default: 8,
        hce: SINGULAR_OFF,
        min: SINGULAR_OFF,
        max: 12,
        c_end: 1.0,
        r_end: 0.002,
    },
    // Centipawns a ply below the stored score at which another move counts as holding it.
    Param {
        tunable: Tunable::SingularMargin,
        name: "singular_margin",
        kind: Kind::Int,
        default: 2,
        hce: 2,
        min: 1,
        max: 8,
        c_end: 0.5,
        r_end: 0.002,
    },
];

const _: () = {
    let mut i = 0;
    while i < PARAMS.len() {
        let p = &PARAMS[i];
        assert!(p.tunable as usize == i, "PARAMS is in Tunable order");
        assert!(
            p.min <= p.default && p.default <= p.max,
            "a default outside its range"
        );
        assert!(
            p.min <= p.hce && p.hce <= p.max,
            "a frozen value outside its range"
        );
        assert!(
            p.c_end > 0.0 && p.r_end > 0.0,
            "a step size that never moves"
        );
        i += 1;
    }
};

/// Only [`Param::set`] writes one, and it clamps, so every value is in range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tunables([i32; PARAMS.len()]);

#[cfg(kani)]
impl Tunables {
    /// Every tunable at any value a tune could set, as the proofs of the search's rules take them.
    pub(crate) fn any() -> Tunables {
        let mut tunables = Tunables::DEFAULT;
        for param in PARAMS {
            param.set(&mut tunables, kani::any());
        }
        tunables
    }
}

impl Tunables {
    /// What a net's search reads where a GUI sets nothing.
    pub const DEFAULT: Tunables = {
        let mut values = [0; PARAMS.len()];
        let mut i = 0;
        while i < PARAMS.len() {
            values[i] = PARAMS[i].default;
            i += 1;
        }
        Tunables(values)
    };

    /// What every search the handcrafted evaluation scores reads, whatever it is given.
    pub const HCE: Tunables = {
        let mut values = [0; PARAMS.len()];
        let mut i = 0;
        while i < PARAMS.len() {
            values[i] = PARAMS[i].hce;
            i += 1;
        }
        Tunables(values)
    };

    #[inline]
    #[must_use]
    pub fn get(&self, which: Tunable) -> i32 {
        self.0[which as usize]
    }

    /// For a depth, a count or a factor; zero where a range ever admits a negative value.
    #[inline]
    #[must_use]
    pub fn unsigned(&self, which: Tunable) -> u32 {
        u32::try_from(self.get(which)).unwrap_or(0)
    }
}

impl Default for Tunables {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Param {
    /// Clamped; `None` where `text` is not a number of this kind, and nothing here panics.
    #[must_use]
    pub fn parse(&self, text: &str) -> Option<i32> {
        let text = text.trim();
        let stored = match self.kind {
            Kind::Int => text
                .parse::<i64>()
                .ok()?
                .clamp(i64::from(self.min), i64::from(self.max)),
            // Every spelling a tuner's float formatting produces parses, exponents included;
            // infinities and NaN are refused.
            Kind::Float => {
                let declared = text.parse::<f64>().ok().filter(|v| v.is_finite())?;
                (declared * f64::from(MILLI))
                    .round()
                    .clamp(f64::from(self.min), f64::from(self.max)) as i64
            }
        };
        i32::try_from(stored).ok()
    }

    pub fn set(&self, tunables: &mut Tunables, value: i32) {
        tunables.0[self.tunable as usize] = value.clamp(self.min, self.max);
    }

    #[must_use]
    pub fn spell(&self, value: i32) -> String {
        match self.kind {
            Kind::Int => value.to_string(),
            Kind::Float => {
                let sign = if value < 0 { "-" } else { "" };
                let (v, unit) = (value.unsigned_abs(), MILLI.unsigned_abs());
                format!("{sign}{}.{:03}", v / unit, v % unit)
            }
        }
    }

    #[must_use]
    pub fn uci_option(&self) -> String {
        match self.kind {
            Kind::Int => format!(
                "option name {} type spin default {} min {} max {}",
                self.name, self.default, self.min, self.max
            ),
            Kind::Float => format!(
                "option name {} type string default {}",
                self.name,
                self.spell(self.default)
            ),
        }
    }

    /// Name, type, current, minimum, maximum, `C_end`, `R_end`.
    #[must_use]
    pub fn spsa_line(&self) -> String {
        let kind = match self.kind {
            Kind::Int => "int",
            Kind::Float => "float",
        };
        format!(
            "{}, {kind}, {}, {}, {}, {}, {}",
            self.name,
            self.spell(self.default),
            self.spell(self.min),
            self.spell(self.max),
            self.c_end,
            self.r_end
        )
    }
}

/// The parameters `uci` lists and `setoption` sets: all of them in a build with the `tune` feature,
/// which a tune's own commit turns on, and none in a release.
#[must_use]
pub const fn offered() -> &'static [Param] {
    if cfg!(feature = "tune") { PARAMS } else { &[] }
}

/// Case-insensitive, as UCI asks, among the parameters this build offers.
#[must_use]
pub fn find(name: &str) -> Option<&'static Param> {
    offered().iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// No final newline: the tuner's form reads the empty piece after one as a malformed parameter.
pub fn run(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("cadence spsa takes no arguments: the parameters are declared in the source");
        return ExitCode::from(2);
    }
    let block: Vec<String> = PARAMS.iter().map(Param::spsa_line).collect();
    let mut out = std::io::stdout().lock();
    match write!(out, "{}", block.join("\n")).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cadence spsa: writing the output: {e}");
            ExitCode::FAILURE
        }
    }
}
