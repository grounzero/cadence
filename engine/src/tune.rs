// SPDX-License-Identifier: GPL-3.0-or-later

//! The search's constants that a tune, a long run of test games that adjusts them, may change. The
//! UCI options of a tuning build, the values the search reads and the lines `cadence spsa` prints
//! for the tuner all come from [`PARAMS`].

use std::io::Write;
use std::process::ExitCode;

use crate::search::SINGULAR_OFF;

/// A value with a fraction is stored as a whole number of thousandths, because nothing the search
/// decides may depend on floating point.
pub const MILLI: i32 = 1000;

/// Each variant's number is its index in [`PARAMS`] and in [`Tunables`], so the order here and
/// there must be the same.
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
    /// A whole number, which is a `spin` option in UCI and an `int` to the tuner.
    Int,
    /// A number with a fraction, stored in thousandths. It is a `string` option in UCI, which has
    /// no type for it, and a `float` to the tuner.
    Float,
}

/// `default` is the value a search with a net starts from. `min` and `max` are as far as a tune or
/// a user may move it.
#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub tunable: Tunable,
    pub name: &'static str,
    pub kind: Kind,
    pub default: i32,
    /// The value a search with the handcrafted evaluation uses, which is never tuned.
    pub hce: i32,
    pub min: i32,
    pub max: i32,
    /// `c_end` and `r_end` are the tuner's own step sizes, printed for it and read by nothing else.
    /// `c_end` is in the option's units and not in thousandths.
    pub c_end: f64,
    pub r_end: f64,
}

/// Each row is the only place its parameter is declared, so the UCI option and the tuner's input
/// cannot disagree.
pub const PARAMS: &[Param] = &[
    // Centipawns for each ply of depth. Reverse futility has no depth limit, so only this margin
    // holds it back at deep nodes, and it must be chosen with those in mind.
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
    // Thousandths of a move for each ply of depth squared, added to the three quiet moves that late
    // move pruning always keeps. The smallest value prunes most: at 0 every quiet move after the
    // third is skipped, and at 2,000 it keeps 5 at depth 1 and 35 at depth 4.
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
    // Centipawns for each ply of depth. The margin grows with the depth and not with its square,
    // because what a search can still win grows with the number of moves it has.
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
    // Measured with the other margins as they are, so a change to reverse futility, futility or
    // late move pruning means this one should be measured again.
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
    // How far, in centipawns, the first window reaches on either side of the last finished
    // iteration's score. A window that misses the score is widened and searched again.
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
    // The part of the null move's reduction that does not depend on the depth, in thousandths of a
    // ply.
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
    // How much each ply of depth adds to the null move's reduction, in thousandths of a ply.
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
    // The part of a late move's reduction that depends on neither the depth nor the move's place in
    // the order, in thousandths of a ply.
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
    // How much a late move's reduction grows with the depth and with its place in the order, in
    // thousandths of a ply for each unit of their two logarithms multiplied together.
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
    // How large a history score changes a late move's reduction by one ply.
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
    // A larger value forgets old results sooner, because a larger bonus also takes away more of the
    // old score. Where a score settles hardly depends on this, since the gain and the loss grow
    // together.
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
    // The most weight that one result may have in the correction history's mean, in 256ths.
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
    // A larger gap between the search and the evaluation is cut down to this, because it comes from
    // a tactic and not from an error in the evaluation, and would swamp the mean. A value above the
    // correction history's `DELTA_CEILING` would have no further effect.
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
    // What half the window's width is multiplied by each time it misses the score, in thousandths.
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
    // Below this depth an iteration costs too little and its score is too unsettled for a window to
    // be worth it.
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
    // The quiescence search skips a capture whose exchange wins less than this.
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
    // The shallowest node that is searched less deeply because the table has no move for it.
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
    // The deepest node where late move pruning acts, because above eight plies it has almost
    // nothing to skip: 24,000 moves against 13.3 million below, over the bench. From depth four up,
    // 94% of the moves it skips would only have been searched at a reduced depth.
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
    // The deepest node where futility pruning acts. Above it the rule is off and not only weaker,
    // so the exemptions in `futility_skips` have to be right only for nodes this shallow.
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
    // The shallowest node where ProbCut acts. The `hce` values of this, the reduction and the
    // margin were chosen together by measurement: of the choices tried, they saved the most nodes
    // while being wrong no more often than the null move's cuts are.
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
    // How many plies less deeply ProbCut searches, counting the capture itself. It was chosen
    // together with the depth and the margin.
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
    // The shallowest node that asks whether its table's move is singular. `SINGULAR_OFF` is less
    // than any depth but means never, and the handcrafted evaluation's search keeps it.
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
    // In centipawns for each ply of the node's depth. The table's move is singular if every other
    // move scores further than this below the stored score.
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

/// Every value is inside its parameter's range, because only [`Param::set`] changes one, and it
/// clamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tunables([i32; PARAMS.len()]);

#[cfg(kani)]
impl Tunables {
    /// For the proofs of the search's rules: every tunable at any value a tune could give it.
    pub(crate) fn any() -> Tunables {
        let mut tunables = Tunables::DEFAULT;
        for param in PARAMS {
            param.set(&mut tunables, kani::any());
        }
        tunables
    }
}

impl Tunables {
    /// What a search with a net reads, unless the UCI session has changed a value.
    pub const DEFAULT: Tunables = {
        let mut values = [0; PARAMS.len()];
        let mut i = 0;
        while i < PARAMS.len() {
            values[i] = PARAMS[i].default;
            i += 1;
        }
        Tunables(values)
    };

    /// What every search with the handcrafted evaluation reads, whatever the UCI session has set.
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

    /// For a depth, a count or a factor. If a range ever reached below zero, a negative value would
    /// read as zero.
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
    /// A number outside the parameter's range is clamped to it. `None` when `text` is not a number
    /// of this kind.
    #[must_use]
    pub fn parse(&self, text: &str) -> Option<i32> {
        let text = text.trim();
        let stored = match self.kind {
            Kind::Int => text
                .parse::<i64>()
                .ok()?
                .clamp(i64::from(self.min), i64::from(self.max)),
            // The tuner may write a number with an exponent, such as `1e-05`, which this parser
            // accepts. It accepts infinities and NaN as well, so those are refused here.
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

    /// The fields must be in the order the tuner reads them: name, type, value, minimum, maximum,
    /// `C_end` and `R_end`.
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

/// The parameters this build lists and sets as UCI options: all of them with the `tune` feature,
/// and none in a release.
#[must_use]
pub const fn offered() -> &'static [Param] {
    if cfg!(feature = "tune") { PARAMS } else { &[] }
}

/// Upper and lower case count as the same, as UCI asks.
#[must_use]
pub fn find(name: &str) -> Option<&'static Param> {
    offered().iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// Prints no newline at the end, because the tuner's form would read the empty line after it as a
/// malformed parameter.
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
