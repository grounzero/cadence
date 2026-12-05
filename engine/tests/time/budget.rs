// SPDX-License-Identifier: GPL-3.0-or-later

//! A clock and go's arguments turned into a budget: the increment, the overhead, moves to go.

use std::time::{Duration, Instant};

use cadence_core::Colour;
use cadence_engine::search::Limits;
use cadence_engine::time::{Budget, MOVE_OVERHEAD_MS, budget};

use super::{INCS, MTG, TIMES, clock, limits};
use crate::support;

/// Nothing means no clock named at all; a clock for the other side alone is the next test's case.
#[test]
fn no_constraint_means_no_budget() {
    for s in ["", "depth 6", "nodes 1000", "infinite", "depth 3 nodes 5"] {
        assert_eq!(budget(&limits(s), Colour::White), None, "{s:?}");
        assert_eq!(budget(&limits(s), Colour::Black), None, "{s:?}");
    }
    // Fixed depth is what `bench` runs under, and it must never consult a
    // clock; this is the contract at the allocation.
    assert_eq!(budget(&Limits::depth(7), Colour::White), None);
}

/// A clock we were not told reads as zero, the rule `Limits::parse` already applies to a negative
/// one: the first iteration and no more. `None` here once let `go wtime 1000 winc 10` with Black to
/// move run until `stop`.
#[test]
fn a_clock_for_the_other_side_only_is_a_budget_of_zero() {
    for (line, us) in [
        ("wtime 1000 winc 10", Colour::Black),
        ("btime 1000 binc 10", Colour::White),
        // Neither clock, but an increment: still a clocked `go`, still
        // nothing said about our own time.
        ("winc 10", Colour::Black),
        ("movestogo 40", Colour::White),
    ] {
        assert_eq!(
            budget(&limits(line), us),
            Some(Budget { soft: 0, hard: 0 }),
            "go {line} for {us:?}"
        );
    }
    // `movetime` and `infinite` are not clocks and are unaffected: the first
    // governs, and the second is refused a budget by the search itself.
    assert_eq!(
        budget(&limits("movetime 300 wtime 1000"), Colour::Black),
        budget(&limits("movetime 300"), Colour::Black)
    );
}

/// A clock value that is no integer reads as zero and never as no clock: `go wtime 1000.0` once
/// searched until `stop`. A keyword where the value belongs is still read as itself.
#[test]
fn a_clock_value_that_is_no_integer_reads_as_zero() {
    let l = limits("wtime 1000.0 btime 1000.0 winc 0.0 binc 0.0");
    assert_eq!((l.time, l.inc), ([Some(0); 2], [Some(0); 2]));
    let l = limits("wtime btime 5000 movestogo x movetime");
    assert_eq!(l.time, [Some(0), Some(5000)]);
    assert_eq!((l.movestogo, l.movetime), (Some(0), Some(0)));
}

/// Token lists drawn from the keywords and from good and bad values: every one holding a clock
/// keyword budgets both sides within that side's clock less the overhead, and none panics.
#[test]
fn any_go_holding_a_clock_keyword_is_budgeted() {
    const CLOCKS: &str = "wtime btime winc binc movestogo movetime";
    const OTHERS: &str = "depth nodes mate infinite searchmoves e2e4";
    const VALUES: &str = "0 1 1000 -5 +7 1000.0 1e3 abc 99999999999999999999";
    let clocks: Vec<&str> = CLOCKS.split(' ').collect();
    let words: Vec<&str> = [CLOCKS, OTHERS, VALUES]
        .into_iter()
        .flat_map(|s| s.split(' '))
        .collect();
    let mut rng = support::Rng::new(3);
    for _ in 0..20_000 {
        let len = 1 + rng.below(8);
        let tokens: Vec<&str> = (0..len).map(|_| words[rng.below(words.len())]).collect();
        if !tokens.iter().any(|t| clocks.contains(t)) {
            continue;
        }
        let line = tokens.join(" ");
        let l = limits(&line);
        for us in [Colour::White, Colour::Black] {
            let Some(b) = budget(&l, us) else {
                panic!("go {line}: no budget for {us:?}");
            };
            let time = l.movetime.or(l.clock(us).map(|(t, _)| t)).unwrap_or(0);
            assert!(
                b.hard <= time.saturating_sub(MOVE_OVERHEAD_MS),
                "go {line}: {b:?} for {us:?}"
            );
        }
    }
}

/// Random `go` lines of every keyword, good and bad values and stray tokens, for a fixed time. A
/// line naming a clock budgets both sides within that side's clock, and a ponder only once its hit.
#[test]
fn random_go_lines_naming_a_clock_are_budgeted_for_a_fixed_time() {
    const BUDGET: Duration = Duration::from_secs(2);
    const CLOCKS: [&str; 6] = ["wtime", "btime", "winc", "binc", "movestogo", "movetime"];
    const OTHERS: [&str; 7] = [
        "depth",
        "nodes",
        "mate",
        "infinite",
        "ponder",
        "searchmoves",
        "e2e4",
    ];
    const VALUES: [&str; 14] = [
        "0",
        "1",
        "7",
        "1000",
        "3600000",
        "-1",
        "+7",
        "1000.0",
        "1e3",
        "abc",
        "9223372036854775807",
        "9223372036854775808",
        "-9223372036854775809",
        "99999999999999999999",
    ];
    let mut rng = support::Rng::new(0x5EED_2026_1106);
    let start = Instant::now();
    let (mut lines, mut clocked) = (0u64, 0u64);
    while clocked == 0 || start.elapsed() < BUDGET {
        let len = 1 + rng.below(12);
        let tokens: Vec<&str> = (0..len)
            .map(|_| match rng.below(10) {
                0..=3 => CLOCKS[rng.below(CLOCKS.len())],
                4..=6 => OTHERS[rng.below(OTHERS.len())],
                _ => VALUES[rng.below(VALUES.len())],
            })
            .collect();
        lines += 1;
        if !tokens.iter().any(|t| CLOCKS.contains(t)) {
            continue;
        }
        clocked += 1;
        let line = tokens.join(" ");
        let l = limits(&line);
        let hit = Limits { ponder: false, ..l };
        for us in [Colour::White, Colour::Black] {
            if l.ponder {
                assert_eq!(budget(&l, us), None, "go {line}: a ponder took a budget");
            }
            let Some(b) = budget(&hit, us) else {
                panic!("go {line}: no budget for {us:?}");
            };
            let time = hit.movetime.or(hit.clock(us).map(|(t, _)| t)).unwrap_or(0);
            assert!(
                b.soft <= b.hard && b.hard <= time.saturating_sub(MOVE_OVERHEAD_MS),
                "go {line}: {b:?} for {us:?}"
            );
        }
    }
    println!("{lines} lines, {clocked} naming a clock");
}

#[test]
fn movetime_is_the_budget_less_the_overhead() {
    let b = budget(&limits("movetime 500"), Colour::White).expect("budget");
    assert_eq!(b.soft, 500 - MOVE_OVERHEAD_MS);
    assert_eq!(b.hard, 500 - MOVE_OVERHEAD_MS);
    // Under the overhead: nothing to spend, but still a budget -- the search
    // returns its first iteration and no more.
    let b = budget(&limits("movetime 5"), Colour::Black).expect("budget");
    assert_eq!(b, Budget { soft: 0, hard: 0 });
    // movetime is the same for either side.
    assert_eq!(
        budget(&limits("movetime 300"), Colour::White),
        budget(&limits("movetime 300"), Colour::Black)
    );
}

#[test]
fn a_clock_gives_a_budget_bounded_by_half_of_what_is_left() {
    for &t in &TIMES {
        for &inc in &INCS {
            for &mtg in &MTG {
                let b = clock(t, inc, mtg);
                let avail = t.saturating_sub(MOVE_OVERHEAD_MS);
                assert!(b.soft <= b.hard, "{t}+{inc} mtg {mtg:?}: {b:?}");
                assert!(
                    b.hard <= avail / 2,
                    "{t}+{inc} mtg {mtg:?}: {b:?} vs avail {avail}"
                );
                if t <= MOVE_OVERHEAD_MS {
                    assert_eq!(b, Budget { soft: 0, hard: 0 }, "{t}+{inc} mtg {mtg:?}");
                }
                if t >= 1000 {
                    assert!(b.soft >= 10, "{t}+{inc} mtg {mtg:?}: {b:?} is stingy");
                }
            }
        }
    }
    // And Black's clock is read for Black.
    let l = limits("wtime 100 btime 8000 winc 0 binc 80");
    let w = budget(&l, Colour::White).expect("w");
    let b = budget(&l, Colour::Black).expect("b");
    assert!(b.hard > w.hard, "white {w:?} black {b:?}");
}

#[test]
fn more_time_or_increment_never_shortens_the_budget() {
    for &mtg in &MTG {
        for &inc in &INCS {
            let mut prev = clock(TIMES[0], inc, mtg);
            for &t in &TIMES[1..] {
                let b = clock(t, inc, mtg);
                assert!(
                    b.soft >= prev.soft && b.hard >= prev.hard,
                    "{t}+{inc}: {prev:?} then {b:?}"
                );
                prev = b;
            }
        }
        for &t in &TIMES {
            let mut prev = clock(t, INCS[0], mtg);
            for &inc in &INCS[1..] {
                let b = clock(t, inc, mtg);
                assert!(
                    b.soft >= prev.soft && b.hard >= prev.hard,
                    "{t}+{inc}: {prev:?} then {b:?}"
                );
                prev = b;
            }
        }
    }
}

/// A clock or increment near the limit a `go` can carry saturates rather than overflowing, which
/// panics in a debug build and wraps in a release one.
#[test]
fn a_clock_near_the_limit_still_gives_a_bounded_budget() {
    let max = i64::MAX.to_string();
    for (time, inc) in [
        (&*max, &*max),
        (&*max, "0"),
        ("1000", &*max),
        (&*max, "1000"),
    ] {
        let l = limits(&format!("wtime {time} btime {time} winc {inc} binc {inc}"));
        let b = budget(&l, Colour::White).expect("a clock gives a budget");
        let (t, _) = l.clock(Colour::White).expect("our clock");
        assert!(b.soft <= b.hard, "time {time} inc {inc}: {b:?}");
        assert!(b.hard <= t / 2, "time {time} inc {inc}: {b:?}");
    }
    let l = Limits {
        time: [Some(u64::MAX); 2],
        inc: [Some(u64::MAX); 2],
        ..Limits::default()
    };
    let b = budget(&l, Colour::White).expect("a clock gives a budget");
    assert!(b.soft <= b.hard && b.hard <= u64::MAX / 2, "{b:?}");
}

#[test]
fn the_increment_is_spent() {
    let without = clock(10_000, 0, None);
    let with = clock(10_000, 1000, None);
    assert!(with.soft > without.soft, "{without:?} vs {with:?}");
    assert!(with.hard >= without.hard, "{without:?} vs {with:?}");
}

fn clock_with_overhead(time: u64, inc: u64, overhead: u64) -> Budget {
    let mut l = limits(&format!("wtime {time} btime {time} winc {inc} binc {inc}"));
    l.move_overhead = Some(overhead);
    budget(&l, Colour::White).expect("a clock gives a budget")
}

/// Every move pays the overhead, so an increment no larger than it adds nothing to a move's budget.
#[test]
fn only_the_increment_past_the_overhead_is_spent() {
    for overhead in [0, 20, 500] {
        for time in [10_000, 180_000] {
            let none = clock_with_overhead(time, 0, overhead);
            let paid = clock_with_overhead(time, overhead, overhead);
            assert_eq!(paid, none, "{time}+{overhead}, overhead {overhead}");
            let past = clock_with_overhead(time, overhead + 400, overhead);
            assert_eq!(past.soft, none.soft + 300, "{time}, overhead {overhead}");
        }
    }
}

/// Charged on every move, the default overhead takes no more than 5 ms from a move's budget, so a
/// fast control keeps nearly all of its increment.
#[test]
fn the_default_overhead_takes_little_from_a_fast_increment() {
    for (time, inc) in [(1000, 10), (8000, 80), (60_000, 600)] {
        let free = clock_with_overhead(time, inc, 0);
        let default = clock(time, inc, None);
        assert!(
            free.soft - default.soft <= 5,
            "{time}+{inc}: {free:?} with no overhead, {default:?} with the default"
        );
    }
}

/// With no `Move Overhead` set the default is charged, and the budget is the arithmetic by hand.
#[test]
fn the_default_overhead_is_five_milliseconds_with_exact_budgets() {
    assert_eq!(MOVE_OVERHEAD_MS, 5);
    let l = limits("wtime 60000 btime 60000 winc 600 binc 600");
    assert_eq!(l.move_overhead, None);
    // avail 59995, cap 29997; soft 59995 / 25 + (595 * 3) / 4 = 2399 + 446, hard 3 * 2845.
    assert_eq!(
        budget(&l, Colour::White),
        Some(Budget {
            soft: 2845,
            hard: 8535
        })
    );
}

/// An increment of 4, 5 or 6 ms against the default overhead gains at most 1 ms, and three quarters
/// of that rounds to zero, so each row holds for all three. The cap at half of what is left binds
/// the hard budget at 5 moves to go and both budgets at 1, and never at 20 or in sudden death.
#[test]
fn increments_about_the_default_overhead_give_exact_budgets() {
    // (time, movestogo, soft, hard); avail is time - 5 and cap is avail / 2.
    const ROWS: [(u64, Option<u32>, u64, u64); 8] = [
        // 59995 / 25 = 2399, hard 7197 under cap 29997.
        (60_000, None, 2399, 7197),
        // 59995 / 20 = 2999, hard 8997 under cap 29997.
        (60_000, Some(20), 2999, 8997),
        // 59995 / 5 = 11999, hard 35997 cut to cap 29997.
        (60_000, Some(5), 11_999, 29_997),
        // 59995 / 1 cut to cap 29997, and hard with it.
        (60_000, Some(1), 29_997, 29_997),
        // 995 / 25 = 39, hard 117 under cap 497.
        (1000, None, 39, 117),
        // 995 / 20 = 49, hard 147 under cap 497.
        (1000, Some(20), 49, 147),
        // 995 / 5 = 199, hard 597 cut to cap 497.
        (1000, Some(5), 199, 497),
        // 995 / 1 cut to cap 497, and hard with it.
        (1000, Some(1), 497, 497),
    ];
    for inc in [MOVE_OVERHEAD_MS - 1, MOVE_OVERHEAD_MS, MOVE_OVERHEAD_MS + 1] {
        for (time, mtg, soft, hard) in ROWS {
            assert_eq!(
                clock(time, inc, mtg),
                Budget { soft, hard },
                "{time}+{inc} movestogo {mtg:?}"
            );
        }
    }
}

/// Where every move also costs the overhead outside the search, a game spending each soft budget
/// settles well above the floor the cap at half the clock would hold it to.
#[test]
fn a_game_paying_the_overhead_every_move_settles_above_the_cap() {
    let (overhead, inc) = (600, 2000);
    let mut t = 180_000u64;
    for mv in 0..200 {
        let b = clock_with_overhead(t, inc, overhead);
        t = t
            .checked_sub(b.soft + overhead)
            .expect("the cap leaves the overhead")
            + inc;
        assert!(t > overhead, "move {mv}: {t} left");
    }
    assert!(t >= 6000, "{t} left after 200 moves");
}

#[test]
fn few_moves_to_go_means_more_per_move() {
    let sudden_death = clock(10_000, 0, None);
    let one = clock(10_000, 0, Some(1));
    let forty = clock(10_000, 0, Some(40));
    assert!(one.soft > forty.soft, "{one:?} vs {forty:?}");
    assert!(one.soft > sudden_death.soft, "{one:?} vs {sudden_death:?}");
    assert!(one.hard >= forty.hard, "{one:?} vs {forty:?}");
}

/// Including latency up to the overhead per move, covered by an increment.
#[test]
fn a_game_that_spends_every_hard_budget_does_not_run_out() {
    for &start in &[21u64, 100, 1000, 8000, 60_000] {
        let mut t = start;
        for mv in 0..1000 {
            let b = clock(t, 0, None);
            assert!(b.hard < t, "move {mv} from {start}: {b:?} with {t} left");
            t -= b.hard;
            assert!(t > 0, "move {mv} from {start}: clock ran out");
        }
        let mut t = start;
        for mv in 0..1000 {
            let b = clock(t, MOVE_OVERHEAD_MS, None);
            let spend = b.hard + MOVE_OVERHEAD_MS;
            assert!(
                spend < t + MOVE_OVERHEAD_MS,
                "move {mv} from {start}: {b:?} with {t} left"
            );
            t = t + MOVE_OVERHEAD_MS - spend;
            assert!(
                t > 0,
                "move {mv} from {start}: clock ran out with increment"
            );
        }
    }
}
