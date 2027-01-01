// SPDX-License-Identifier: GPL-3.0-or-later

//! A failure here means that the perft fixture, or the code that reads it, is wrong, and not the
//! move generator.

mod support;

/// No other test notices that a position has lost its deepest count.
#[test]
fn corpus_section_1_is_six_positions_with_contiguous_depths() {
    let positions = support::standard_positions();
    assert_eq!(positions.len(), 6, "Section 1 should hold six positions");
    let mut deep = 0;
    for p in &positions {
        assert!(!p.fen.is_empty(), "{} has no FEN", p.name);
        for (_, nodes) in support::deeper_than(&p.nodes, support::FAST_STANDARD_MAX_DEPTH) {
            deep += nodes;
        }
        let depths: Vec<u32> = p.nodes.iter().map(|(d, _)| *d).collect();
        let expected: Vec<u32> = (1..=u32::try_from(depths.len()).expect("fits")).collect();
        assert_eq!(depths, expected, "{} has a gap in its depths", p.name);
        let least = 6 + usize::from(["startpos", "pos3"].contains(&&*p.name));
        let deepest = depths.len();
        assert!(deepest >= least, "{} stops at d{deepest}", p.name);
    }
    // Only the nightly run counts this deep, so a pull request compares the sum.
    assert_eq!(deep, 22_213_566_312, "the counts past the fast depth");
}
