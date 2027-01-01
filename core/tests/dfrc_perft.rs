// SPDX-License-Identifier: GPL-3.0-or-later

//! In double Fischer random chess (DFRC) each side has its own Chess960 start array. Fewer
//! independent programs have checked these counts than the standard ones, so if one differs, look
//! at the castling rule in `docs/testing/perft.md` before suspecting the move generator.

mod support;

macro_rules! dfrc_perft_tests {
    ($( $name:ident => $wid:literal, $bid:literal; )*) => { $(
        #[test]
        fn $name() {
            let a = support::dfrc($wid, $bid);
            support::assert_perft(
                concat!("Section 2 ", stringify!($wid), "/", stringify!($bid)),
                &a.fen,
                &support::upto(&a.nodes, support::FAST_DFRC_MAX_DEPTH),
            );
        }
    )* };
}

dfrc_perft_tests! {
    // The standard start position, which no other test counts as a Chess960 array.
    perft_dfrc_518_518 => 518, 518;
    perft_dfrc_0_0     => 0, 0;
    perft_dfrc_959_959 => 959, 959;
    perft_dfrc_0_959   => 0, 959;
    perft_dfrc_959_0   => 959, 0;
    perft_dfrc_1_2     => 1, 2;
    perft_dfrc_17_342  => 17, 342;
    perft_dfrc_42_900  => 42, 900;
    perft_dfrc_100_101 => 100, 101;
    perft_dfrc_255_256 => 255, 256;
    perft_dfrc_333_777 => 333, 777;
    perft_dfrc_400_55  => 400, 55;
    perft_dfrc_512_513 => 512, 513;
    perft_dfrc_600_199 => 600, 199;
    perft_dfrc_700_701 => 700, 701;
    perft_dfrc_800_3   => 800, 3;
    perft_dfrc_850_850 => 850, 850;
    perft_dfrc_911_88  => 911, 88;
    perft_dfrc_120_640 => 120, 640;
    perft_dfrc_365_365 => 365, 365;
}

/// These four arrays can castle on the first move, so they test castling from the start position
/// itself, where most arrays reach it only at depth 5 or deeper. The Black rows start after White
/// plays a3, so that a game can reach them.
macro_rules! immediate_castle_tests {
    ($( $name:ident => $wid:literal, $bid:literal, $stm:ident; )*) => { $(
        #[test]
        fn $name() {
            let c = support::immediate_castle($wid, $bid, support::Stm::$stm);
            let label = format!("immediate castle {}/{} {:?}", c.wid, c.bid, c.stm);
            support::assert_perft(&label, &c.fen, &c.nodes);

            let castles: Vec<String> = support::legal_moves(&label, &c.fen)
                .into_iter()
                .filter(|(_, m)| m.is_castle())
                .map(|(uci, _)| uci)
                .collect();
            assert_eq!(
                castles,
                vec![c.castling.clone()],
                "{label}: the corpus says `{}` is available at this side's first move\n  {}",
                c.castling,
                c.fen
            );
        }
    )* };
}

immediate_castle_tests! {
    immediate_castle_600_199_white => 600, 199, White;
    immediate_castle_800_3_white   => 800, 3, White;
    immediate_castle_800_3_black   => 800, 3, Black;
    immediate_castle_400_55_black  => 400, 55, Black;
    immediate_castle_911_88_black  => 911, 88, Black;
}
