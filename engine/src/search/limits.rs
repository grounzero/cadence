// SPDX-License-Identifier: GPL-3.0-or-later

use std::iter::Peekable;
use std::num::IntErrorKind;

use cadence_core::Colour;

/// A `None` field did not appear, and the search never writes one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// After completing iteration N.
    pub depth: Option<u32>,
    pub nodes: Option<u64>,
    /// Exactly N milliseconds.
    pub movetime: Option<u64>,
    /// Do not return before `stop`.
    pub infinite: bool,
    /// Bounded like `infinite`, reading no clock: a ponder that answered on a budget would answer a
    /// question not yet asked.
    pub ponder: bool,
    /// Milliseconds, indexed by `Colour`.
    pub time: [Option<u64>; 2],
    /// Milliseconds, indexed by `Colour`.
    pub inc: [Option<u64>; 2],
    pub movestogo: Option<u32>,
    /// Stop once an iteration proves mate in this many moves or fewer.
    pub mate: Option<u32>,
    /// Kept back from every budget; `None` is `time::MOVE_OVERHEAD_MS`, so a literal leaves it alone.
    pub move_overhead: Option<u64>,
    /// Milliseconds a move loses beyond the engine's own thinking, as the session measured it; set
    /// by the session and never by `go`.
    pub lag: Option<u64>,
    /// The game's move number, from which the moves likely left are reckoned; set by the session.
    pub move_number: Option<u32>,
}

impl Limits {
    /// A known token without a number is skipped, like an unknown one, except a clock's, which
    /// reads as zero.
    #[must_use]
    pub fn parse<'a>(tokens: impl Iterator<Item = &'a str>) -> Limits {
        let mut limits = Limits::default();
        let mut it = tokens.peekable();
        while let Some(token) = it.next() {
            match token {
                "infinite" => limits.infinite = true,
                "ponder" => limits.ponder = true,
                "depth" => limits.depth = small(&mut it),
                "nodes" => limits.nodes = large(&mut it),
                "movetime" => limits.movetime = Some(clock(&mut it)),
                "wtime" => limits.time[Colour::White.index()] = Some(clock(&mut it)),
                "btime" => limits.time[Colour::Black.index()] = Some(clock(&mut it)),
                "winc" => limits.inc[Colour::White.index()] = Some(clock(&mut it)),
                "binc" => limits.inc[Colour::Black.index()] = Some(clock(&mut it)),
                "movestogo" => limits.movestogo = Some(moves_to_go(&mut it)),
                "mate" => limits.mate = small(&mut it),
                _ => {}
            }
        }
        limits
    }

    #[must_use]
    pub fn depth(depth: u32) -> Limits {
        Limits {
            depth: Some(depth),
            ..Limits::default()
        }
    }

    #[must_use]
    pub fn infinite() -> Limits {
        Limits {
            infinite: true,
            ..Limits::default()
        }
    }

    #[must_use]
    pub fn clock(&self, us: Colour) -> Option<(u64, u64)> {
        self.time[us.index()].map(|t| (t, self.inc[us.index()].unwrap_or(0)))
    }

    /// Either side's: with only the other's, our own time reads as zero rather than unlimited.
    #[must_use]
    pub fn is_clocked(&self) -> bool {
        self.time.iter().chain(self.inc.iter()).any(Option::is_some) || self.movestogo.is_some()
    }
}

/// Consumed only if it parses; otherwise left for the main loop, since it may be the next keyword.
/// A number past either end of `i64` is a limit and not an absence, so it reads as that end.
fn large<'a>(it: &mut Peekable<impl Iterator<Item = &'a str>>) -> Option<u64> {
    let n = match it.peek()?.parse::<i64>() {
        Ok(n) => n,
        Err(e) if *e.kind() == IntErrorKind::PosOverflow => i64::MAX,
        Err(e) if *e.kind() == IntErrorKind::NegOverflow => i64::MIN,
        Err(_) => return None,
    };
    it.next();
    Some(u64::try_from(n.max(0)).expect("non-negative"))
}

fn small<'a>(it: &mut Peekable<impl Iterator<Item = &'a str>>) -> Option<u32> {
    large(it).map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// The keywords of `go`: a clock missing its value never takes the next one as its value, and any
/// of them ends a `searchmoves` list.
pub(crate) const KEYWORDS: [&str; 12] = [
    "searchmoves",
    "ponder",
    "wtime",
    "btime",
    "winc",
    "binc",
    "movestogo",
    "depth",
    "nodes",
    "mate",
    "movetime",
    "infinite",
];

/// A clock's value, zero where it does not parse: a clock read as absent leaves the search with no
/// limit on a real clock. A keyword in the value's place is left for the main loop.
fn clock<'a>(it: &mut Peekable<impl Iterator<Item = &'a str>>) -> u64 {
    if let Some(n) = large(it) {
        return n;
    }
    if it.peek().is_some_and(|t| !KEYWORDS.contains(t)) {
        it.next();
    }
    0
}

fn moves_to_go<'a>(it: &mut Peekable<impl Iterator<Item = &'a str>>) -> u32 {
    u32::try_from(clock(it)).unwrap_or(u32::MAX)
}
