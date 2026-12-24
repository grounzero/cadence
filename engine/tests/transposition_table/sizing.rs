// SPDX-License-Identifier: GPL-3.0-or-later

//! Sizing, and the option that sets it.

use cadence_engine::transposition_table::{self, Table};
use cadence_engine::uci::{DEFAULT_THREADS, MAX_THREADS, Session};

use super::{no_table, table};
use crate::support;

#[test]
fn the_table_is_the_size_it_was_asked_for() {
    let mut sizes = Vec::new();
    for mb in [1usize, 2, 16, 48, 64] {
        let t = table(mb);
        assert_eq!(t.bytes(), mb << 20, "{mb} MB");
        assert_eq!(t.buckets(), (mb << 20) / 64, "{mb} MB");
        sizes.push(t.bytes());
    }
    // Not rounded down to a power of two: 48 is 48, not 32.
    assert_eq!(sizes[3], 48 << 20);
    sizes.dedup();
    assert_eq!(sizes.len(), 5, "two sizes allocated the same table");
    assert_eq!(no_table().bytes(), 0);
}

/// An ignored advertised option is worse than an absent one: the preset naming a size then means
/// nothing.
#[test]
fn the_hash_option_changes_the_allocation() {
    let mut s = Session::new();
    assert_eq!(
        s.tt().bytes(),
        transposition_table::DEFAULT_HASH_MB << 20,
        "a fresh session is not at the declared default"
    );
    let mut seen = Vec::new();
    for mb in [1usize, 64, 16, 48] {
        s.handle_line(&format!("setoption name Hash value {mb}"));
        assert_eq!(s.tt().bytes(), mb << 20, "Hash {mb} did not take effect");
        seen.push(s.tt().bytes());
    }
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), 4, "the four sizes were not four allocations");

    // Out of range is clamped, not obeyed and not refused.
    s.handle_line("setoption name Hash value 0");
    assert_eq!(s.tt().bytes(), transposition_table::MIN_HASH_MB << 20);
    // Read at the clamp: the largest table is more than a test machine holds.
    assert_eq!(
        Table::clamped_mb(transposition_table::MAX_HASH_MB + 1),
        transposition_table::MAX_HASH_MB
    );
    assert_eq!(
        Table::clamped_mb(usize::MAX),
        transposition_table::MAX_HASH_MB
    );

    // Nonsense leaves the table alone.
    s.handle_line("setoption name Hash value 8");
    s.handle_line("setoption name Hash value banana");
    assert_eq!(s.tt().bytes(), 8 << 20);
    // The name is matched without regard to case, as UCI names are.
    s.handle_line("setoption name hash value 2");
    assert_eq!(s.tt().bytes(), 2 << 20);
}

/// `fastchess` warns once a game for an undeclared option it was told to set, and the `OpenBench`
/// presets set both.
#[test]
fn uci_declares_hash_and_threads() {
    let out = support::talk("uci\nquit\n");
    let expected = [
        format!(
            "option name Hash type spin default {} min {} max {}",
            transposition_table::DEFAULT_HASH_MB,
            transposition_table::MIN_HASH_MB,
            transposition_table::MAX_HASH_MB
        ),
        format!("option name Threads type spin default {DEFAULT_THREADS} min 1 max {MAX_THREADS}"),
    ];
    let uciok = out.lines().position(|l| l == "uciok").expect("uciok");
    for line in &expected {
        let at = out
            .lines()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("no `{line}` in {out:?}"));
        assert!(at < uciok, "`{line}` came after uciok");
    }
    // The preset's values are the ones that must work.
    for mb in [16, 64] {
        let out = support::talk(&format!(
            "uci\nsetoption name Hash value {mb}\nsetoption name Threads value 1\nisready\nquit\n"
        ));
        assert!(out.contains("readyok"), "{out:?}");
    }
}

/// The largest table is far more than a test machine has free, so on Linux it is refused before
/// any of it is allocated, with the free memory named and the table kept.
#[cfg(target_os = "linux")]
#[test]
fn a_hash_far_beyond_free_memory_is_refused_with_the_reason() {
    let out = support::talk(&format!(
        "setoption name Hash value {}\nisready\nquit\n",
        transposition_table::MAX_HASH_MB
    ));
    let refusal = out
        .lines()
        .find(|l| l.starts_with("info string setoption Hash: "))
        .unwrap_or_else(|| panic!("no refusal in {out:?}"));
    let kept = format!("keeping {} MB", transposition_table::DEFAULT_HASH_MB);
    assert!(
        refusal.contains(" MB free") && refusal.ends_with(&kept),
        "{refusal}"
    );
    assert!(out.contains("readyok"), "{out:?}");
}

#[test]
fn threads_is_stored_clamped_and_case_insensitive() {
    let mut s = Session::new();
    assert_eq!(s.threads(), DEFAULT_THREADS);

    s.handle_line("setoption name Threads value 4");
    assert_eq!(s.threads(), 4);
    s.handle_line("setoption name Threads value 0");
    assert_eq!(s.threads(), 1);
    s.handle_line(&format!("setoption name Threads value {}", MAX_THREADS + 1));
    assert_eq!(s.threads(), MAX_THREADS);

    s.handle_line("setoption name Threads value 7");
    s.handle_line("setoption name Threads value banana");
    assert_eq!(s.threads(), 7);
    s.handle_line("setoption name threads value 2");
    assert_eq!(s.threads(), 2);
}
