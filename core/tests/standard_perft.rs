// SPDX-License-Identifier: GPL-3.0-or-later

//! These six positions have well-established counts, so if one differs, the engine is wrong. The
//! slow half runs only when asked for and takes about 24 seconds for all six in a release build on
//! Apple silicon, and this command runs the first two:
//!
//! ```text
//! cargo test --release --test standard_perft -- --ignored deep_perft_startpos deep_perft_kiwipete
//! ```

mod support;

macro_rules! standard_perft_tests {
    ($( $fast:ident, $deep:ident => $name:literal; )*) => { $(
        #[test]
        fn $fast() {
            let p = support::standard($name);
            support::assert_perft(
                concat!("Section 1 ", $name, " (fast)"),
                &p.fen,
                &support::upto(&p.nodes, support::FAST_STANDARD_MAX_DEPTH),
            );
        }

        #[test]
        #[ignore = "nightly tier: run in release via --ignored; seconds per position"]
        fn $deep() {
            let p = support::standard($name);
            support::assert_perft(
                concat!("Section 1 ", $name, " (deep)"),
                &p.fen,
                &support::deeper_than(&p.nodes, support::FAST_STANDARD_MAX_DEPTH),
            );
        }
    )* };
}

standard_perft_tests! {
    perft_startpos, deep_perft_startpos => "startpos";
    perft_kiwipete, deep_perft_kiwipete => "kiwipete";
    perft_pos3,     deep_perft_pos3     => "pos3";
    perft_pos4,     deep_perft_pos4     => "pos4";
    perft_pos5,     deep_perft_pos5     => "pos5";
    perft_pos6,     deep_perft_pos6     => "pos6";
}
