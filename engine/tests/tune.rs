// SPDX-License-Identifier: GPL-3.0-or-later

//! A tuning run (SPSA) sets options by name and plays games, so a misspelled name, a value that is
//! not parsed, or an option that reaches nothing fails without a word. So every option is followed
//! from its spelling to the search, and the handcrafted evaluation's search is shown to read none
//! of them.

mod support;

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use cadence_core::MAX_PLY;
use cadence_engine::history::{self, HISTORY_MAX};
use cadence_engine::position::Position;
use cadence_engine::search::{
    Limits, REDUCTION_INDEX, lmp_count, lmr_reduction, null_reduction, probcut_bound, probcut_depth,
};
use cadence_engine::tune::{self, Kind, PARAMS, Param, Tunable, Tunables};
use cadence_engine::uci::Session;
use cadence_nnue::{Network, Provenance};
use support::{Engine, talk};

// At `DEPTH` this position gives every rule that has an option nodes to act on.
use cadence_engine::score::points;
use support::MIDDLEGAME;

/// Deep enough that each rule acts many times, and shallow enough that a process for every setting
/// stays cheap.
const DEPTH: u32 = 8;

/// Shallower, because a net's search costs many times what the handcrafted evaluation's does.
const NET_DEPTH: u32 = 6;

/// The least depth at which a net's search asks the singular question by default is 8, and the root
/// never asks it.
const SINGULAR_NET_DEPTH: u32 = 9;

/// The null move's depth factor needs the deeper search too, because a shallow one makes too few
/// null moves for it to change any.
fn net_depth(p: &Param) -> u32 {
    match p.tunable {
        Tunable::SingularDepth | Tunable::SingularMargin | Tunable::NullDepthFactor => {
            SINGULAR_NET_DEPTH
        }
        _ => NET_DEPTH,
    }
}

/// A tunable with the name of one of these would be answered by the wrong handler.
const FIXED_OPTIONS: [&str; 5] = ["UCI_Chess960", "Hash", "Threads", "MultiPV", "Ponder"];

fn param(which: Tunable) -> &'static Param {
    &PARAMS[which as usize]
}

fn spsa(args: &[&str]) -> (String, Option<i32>) {
    let out = Command::new(support::binary())
        .arg("spsa")
        .args(args)
        .output()
        .expect("run cadence spsa");
    (
        String::from_utf8(out.stdout).expect("stdout is UTF-8"),
        out.status.code(),
    )
}

fn declared() -> Vec<(String, Vec<String>)> {
    let out = talk("uci\nquit\n");
    let uciok = out.lines().position(|l| l == "uciok").expect("uciok");
    out.lines()
        .take(uciok)
        .filter_map(|l| l.strip_prefix("option name "))
        .map(|rest| {
            let toks: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
            let at = toks.iter().position(|t| t == "type").expect("a type");
            (toks[..at].join(" "), toks[at..].to_vec())
        })
        .collect()
}

/// Both numbers are parsed as floating point, so they are compared within a small margin and not
/// bit for bit.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9
}

fn token<'a>(toks: &'a [String], key: &str) -> Option<&'a str> {
    let at = toks.iter().position(|t| t == key)?;
    toks.get(at + 1).map(String::as_str)
}

/// Written once for every test here. The second line is needed only where the build ships no net,
/// because `Use NNUE` is then off by default.
fn net_options() -> [String; 2] {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let path = PATH.get_or_init(|| {
        let path =
            std::env::temp_dir().join(format!("cadence-tune-net-{}.cdnn", std::process::id()));
        let bytes = Network::seeded(7, Provenance::SelfPlay).to_bytes();
        std::fs::write(&path, bytes).expect("write the net file");
        path
    });
    [
        format!("setoption name EvalFile value {}", path.display()),
        "setoption name Use NNUE value true".to_string(),
    ]
}

/// The net is switched off here, because a build that ships one scores with it by default.
fn nodes_after(setup: &[&str]) -> u64 {
    let mut lines = vec!["setoption name Use NNUE value false"];
    lines.extend_from_slice(setup);
    nodes_at(&lines, DEPTH)
}

fn net_nodes_after(setup: &[&str]) -> u64 {
    net_nodes_at(setup, NET_DEPTH)
}

fn net_nodes_at(setup: &[&str], depth: u32) -> u64 {
    let net = net_options();
    let mut lines: Vec<&str> = net.iter().map(String::as_str).collect();
    lines.extend_from_slice(setup);
    nodes_at(&lines, depth)
}

fn nodes_at(setup: &[&str], depth: u32) -> u64 {
    let position = format!("position fen {MIDDLEGAME}");
    let mut lines: Vec<&str> = setup.to_vec();
    lines.push(&position);
    let out = Engine::go(&lines, &format!("go depth {depth}"));
    let prefix = format!("info depth {depth} ");
    let line = out
        .iter()
        .rfind(|l| l.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no `{prefix}` line after {setup:?}: {out:?}"));
    let toks: Vec<&str> = line.split_whitespace().collect();
    let at = toks.iter().position(|t| *t == "nodes").expect("nodes");
    toks[at + 1].parse().expect("a node count")
}

#[test]
fn every_parameter_is_declared_before_uciok() {
    let out = talk("uci\nquit\n");
    let uciok = out.lines().position(|l| l == "uciok").expect("uciok");
    for p in PARAMS {
        let at = out
            .lines()
            .position(|l| l == p.uci_option())
            .unwrap_or_else(|| panic!("no `{}` in {out:?}", p.uci_option()));
        assert!(at < uciok, "{} is declared after uciok", p.name);
    }
}

/// A tuner splits a line at white space and stores a name of limited length, and UCI ignores case,
/// so a name must survive all three and match no other option.
#[test]
fn every_name_survives_the_trip_through_a_tuner() {
    for (i, p) in PARAMS.iter().enumerate() {
        assert!(!p.name.is_empty() && p.name.len() <= 64, "{}", p.name);
        assert!(
            p.name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "`{}` is not lowercase ASCII, digits and underscores",
            p.name
        );
        for q in &PARAMS[i + 1..] {
            assert!(!p.name.eq_ignore_ascii_case(q.name), "{} twice", p.name);
        }
        for fixed in FIXED_OPTIONS {
            assert!(
                !p.name.eq_ignore_ascii_case(fixed),
                "{} shadows {fixed}",
                p.name
            );
        }
        assert_eq!(
            tune::find(&p.name.to_ascii_uppercase()).map(|f| f.name),
            Some(p.name),
            "UCI names are matched without regard to case"
        );
    }
}

/// The two printed forms are read here as a tuner and a GUI would read them. Both come from one
/// table, so this fails only if one of them stops using it.
#[test]
fn the_spsa_block_and_the_uci_declaration_agree() {
    let (block, code) = spsa(&[]);
    assert_eq!(code, Some(0));
    let options = declared();
    // Split on the newline alone, as the tuner's form does, so that a final newline shows up as the
    // empty piece which that form refuses.
    let lines: Vec<&str> = block.split('\n').collect();
    assert_eq!(
        lines.len(),
        PARAMS.len(),
        "one piece per parameter and no empty piece, a final newline included: {block:?}"
    );
    for line in lines {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        assert_eq!(fields.len(), 7, "seven fields in `{line}`");
        let [name, kind, current, min, max, c_end, r_end] = fields[..] else {
            unreachable!()
        };
        let number = |s: &str| -> f64 {
            s.parse()
                .unwrap_or_else(|_| panic!("`{s}` in `{line}` is not a number"))
        };
        let (current, min, max) = (number(current), number(min), number(max));
        assert!(
            min <= current && current <= max,
            "`{line}` starts outside its range"
        );
        assert!(number(c_end) > 0.0 && number(r_end) > 0.0, "`{line}`");

        let (_, toks) = options
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("`{name}` is in the block and not declared: {options:?}"));
        let declared_default: f64 = token(toks, "default")
            .expect("a default")
            .parse()
            .expect("a numeric default");
        assert!(
            same(declared_default, current),
            "{name}: the two defaults differ"
        );
        match (kind, token(toks, "type")) {
            ("int", Some("spin")) => {
                let bound = |key| -> f64 { token(toks, key).expect(key).parse().expect(key) };
                assert!(same(bound("min"), min), "{name}: the two minimums differ");
                assert!(same(bound("max"), max), "{name}: the two maximums differ");
            }
            ("float", Some("string")) => {}
            (kind, declared) => panic!("{name}: `{kind}` in the block, {declared:?} declared"),
        }
    }
}

/// Everything but the current value is written out again here, so a row lost from the table, or
/// declared with another range or step, is seen.
#[test]
fn the_spsa_block_is_the_declared_parameters() {
    let (block, code) = spsa(&[]);
    assert_eq!(code, Some(0));
    let rows: Vec<Vec<&str>> = block
        .split('\n')
        .map(|l| l.split(',').map(str::trim).collect())
        .collect();
    let expected = [
        [
            "reverse_futility_margin",
            "int",
            "50",
            "400",
            "17.5",
            "0.002",
        ],
        ["lmp_multiplier", "float", "0.000", "2.000", "0.1", "0.002"],
        ["futility_margin", "int", "50", "400", "17.5", "0.002"],
        ["probcut_margin", "int", "25", "250", "11.25", "0.002"],
        ["aspiration_delta", "int", "8", "64", "2.8", "0.002"],
        ["null_base", "float", "1.000", "6.000", "0.25", "0.002"],
        [
            "null_depth_factor",
            "float",
            "0.100",
            "1.000",
            "0.045",
            "0.002",
        ],
        ["lmr_base", "float", "0.000", "3.000", "0.15", "0.002"],
        ["lmr_factor", "float", "0.050", "1.000", "0.0475", "0.002"],
        ["lmr_history_divisor", "int", "256", "8192", "256", "0.002"],
        ["history_bonus_scale", "int", "4", "64", "3", "0.002"],
        ["correction_max_weight", "int", "4", "64", "2", "0.002"],
        ["correction_max_delta", "int", "128", "2048", "96", "0.002"],
        [
            "aspiration_widening",
            "float",
            "1.250",
            "4.000",
            "0.1375",
            "0.002",
        ],
        ["aspiration_depth", "int", "2", "8", "0.5", "0.002"],
        ["quiescence_see_margin", "int", "-200", "100", "15", "0.002"],
        ["iir_depth", "int", "3", "8", "0.5", "0.002"],
        ["lmp_depth", "int", "4", "12", "0.5", "0.002"],
        ["futility_depth", "int", "1", "8", "0.5", "0.002"],
        ["probcut_depth", "int", "3", "9", "0.5", "0.002"],
        ["probcut_reduction", "int", "2", "6", "0.5", "0.002"],
        ["singular_depth", "int", "0", "12", "1", "0.002"],
        ["singular_margin", "int", "1", "8", "0.5", "0.002"],
    ];
    assert_eq!(rows.len(), expected.len(), "{block:?}");
    for (row, want) in rows.iter().zip(expected) {
        assert_eq!(row.len(), 7, "{row:?}");
        let got = [row[0], row[1], row[3], row[4], row[5], row[6]];
        assert_eq!(got, want, "{block:?}");
    }
}

/// The defaults here are the values a net's search starts from.
#[test]
fn the_three_margins_are_declared_as_integers_at_their_defaults() {
    let out = talk("uci\nquit\n");
    let uciok = out.lines().position(|l| l == "uciok").expect("uciok");
    for line in [
        "option name futility_margin type spin default 106 min 50 max 400",
        "option name probcut_margin type spin default 29 min 25 max 250",
        "option name aspiration_delta type spin default 30 min 8 max 64",
    ] {
        let at = out
            .lines()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("no `{line}` in {out:?}"));
        assert!(at < uciok, "`{line}` is declared after uciok");
    }
}

/// As `bench` does, because what it prints is fixed in the source.
#[test]
fn the_spsa_subcommand_refuses_arguments() {
    let (out, code) = spsa(&["--iterations", "2000"]);
    assert_eq!(code, Some(2));
    assert!(out.is_empty(), "printed a block anyway: {out:?}");
}

/// A float is declared as a string, which carries no bounds, so
/// `the_spsa_block_and_the_uci_declaration_agree` cannot compare them and only the tuner's block
/// holds them. If that block is edited by hand the engine clamps the values without a word, which
/// no test here can see.
#[test]
fn a_floats_bounds_are_in_the_block_because_its_declaration_has_none() {
    for p in PARAMS.iter().filter(|p| p.kind == Kind::Float) {
        let declared = p.uci_option();
        let toks: Vec<&str> = declared.split_whitespace().collect();
        assert!(
            !toks.contains(&"min") && !toks.contains(&"max"),
            "a string option cannot declare bounds: {declared}"
        );
        let line = p.spsa_line();
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        assert_eq!(
            fields[3],
            p.spell(p.min),
            "the block's minimum is the table's: {line}"
        );
        assert_eq!(
            fields[4],
            p.spell(p.max),
            "the block's maximum is the table's: {line}"
        );
    }
}

/// A value outside the range is moved to its nearest end and not refused.
#[test]
fn a_float_takes_every_spelling_a_tuner_sends() {
    let p = param(Tunable::LmpMultiplier);
    assert_eq!(p.kind, Kind::Float);
    for (text, stored) in [
        ("0.5", 500),
        ("0.5000000000000004", 500),
        ("0.4999999999999996", 500),
        ("1e0", 1000),
        ("1.5E+00", 1500),
        ("+0.25", 250),
        (" 0.5 ", 500),
        ("1", 1000),
        ("0.5006", 501),
        ("0", 0),
        ("-3", 0),
        ("1e-05", 0),
        ("3", 2000),
        ("1e300", 2000),
    ] {
        assert_eq!(p.parse(text), Some(stored), "`{text}`");
    }
    for stored in p.min..=p.max {
        assert_eq!(
            p.parse(&p.spell(stored)),
            Some(stored),
            "{stored} round trip"
        );
    }
}

#[test]
fn an_integer_takes_an_integer() {
    let p = param(Tunable::ReverseFutilityMargin);
    assert_eq!(p.kind, Kind::Int);
    assert_eq!(p.parse("150"), Some(150));
    assert_eq!(p.parse(" 151 "), Some(151));
    assert_eq!(p.parse("+120"), Some(120));
    assert_eq!(p.parse("-5"), Some(p.min));
    assert_eq!(p.parse("100000"), Some(p.max));
    for bad in ["150.0", "1e2", "0x96", "15O", "", "one fifty"] {
        assert_eq!(p.parse(bad), None, "`{bad}`");
    }
    for p in PARAMS.iter().filter(|p| p.kind == Kind::Int) {
        assert_eq!(p.parse(&(p.min - 1).to_string()), Some(p.min), "{}", p.name);
        assert_eq!(p.parse(&(p.max + 1).to_string()), Some(p.max), "{}", p.name);
        for stored in p.min..=p.max {
            assert_eq!(p.parse(&p.spell(stored)), Some(stored), "{}", p.name);
        }
    }
}

#[test]
fn a_malformed_value_is_refused_and_the_search_is_untouched() {
    let untouched = net_nodes_after(&[]);
    for p in PARAMS {
        let bad: &[&str] = match p.kind {
            Kind::Float => &[
                "", "abc", "nan", "NaN", "inf", "-inf", "infinity", "1e999", "2.0.0", "2,5", "0x2",
                "--2", "2 .5",
            ],
            Kind::Int => &["", "abc", "150.0", "1e2", "0x96", "15O", "1 50"],
        };
        let setup: Vec<String> = bad
            .iter()
            .map(|v| format!("setoption name {} value {v}", p.name))
            .collect();
        let script = format!("{}\nisready\nquit\n", setup.join("\n"));
        let out = talk(&script);
        assert!(out.lines().any(|l| l == "readyok"), "{}: {out:?}", p.name);
        let refusals = out
            .lines()
            .filter(|l| l.starts_with(&format!("info string setoption {}: ", p.name)))
            .count();
        assert_eq!(
            refusals,
            bad.len(),
            "{}: one refusal per value in {out:?}",
            p.name
        );
        let kept = format!("keeping {}", p.spell(p.default));
        assert!(
            out.lines()
                .filter(|l| l.contains(" is not a number, "))
                .all(|l| l.ends_with(&kept)),
            "{}: a refusal that did not keep the default: {out:?}",
            p.name
        );

        let setup: Vec<&str> = setup.iter().map(String::as_str).collect();
        assert_eq!(
            net_nodes_after(&setup),
            untouched,
            "{}: a refused value reached the search",
            p.name
        );
    }
}

/// An option that is declared, accepted and then read by nothing is the one fault a tune cannot
/// report. Those in `BOTH_ENDS` must change the tree at both ends of their range, and any other at
/// one end at least.
#[test]
fn a_nets_search_reads_every_option_in_its_range() {
    // The singular margin is not listed, because at this depth its lowest value, 1, searches the
    // same tree as its default, 2.
    const BOTH_ENDS: [Tunable; 5] = [
        Tunable::ReverseFutilityMargin,
        Tunable::LmpMultiplier,
        Tunable::FutilityMargin,
        Tunable::AspirationDelta,
        Tunable::SingularDepth,
    ];
    // A search this shallow barely reaches ProbCut, so its three options are read at the rule
    // itself, below.
    const AT_THE_RULE: [Tunable; 3] = [
        Tunable::ProbcutMargin,
        Tunable::ProbcutDepth,
        Tunable::ProbcutReduction,
    ];
    let untouched = |depth| net_nodes_at(&[], depth);
    let (shallow, deep) = (untouched(NET_DEPTH), untouched(SINGULAR_NET_DEPTH));
    let mut unread = Vec::new();
    for p in PARAMS {
        if AT_THE_RULE.contains(&p.tunable) {
            continue;
        }
        let untouched = if net_depth(p) == NET_DEPTH {
            shallow
        } else {
            deep
        };
        let moved: Vec<bool> = [p.min, p.max]
            .iter()
            .map(|&end| {
                let set = format!("setoption name {} value {}", p.name, p.spell(end));
                net_nodes_at(&[&set], net_depth(p)) != untouched
            })
            .collect();
        let read = if BOTH_ENDS.contains(&p.tunable) {
            moved[0] && moved[1]
        } else {
            moved[0] || moved[1]
        };
        if !read {
            unread.push(format!("{} {moved:?}", p.name));
        }
    }
    assert!(unread.is_empty(), "searched the default tree: {unread:?}");
}

#[test]
fn the_probes_depth_and_reduction_are_read_at_both_ends() {
    let p = param(Tunable::ProbcutDepth);
    for end in [p.min, p.max] {
        let mut tunables = Tunables::DEFAULT;
        p.set(&mut tunables, end);
        let at = u32::try_from(end).expect("a depth");
        assert!(
            probcut_bound(&tunables, Some(points(0)), at, points(0), points(1)).is_some(),
            "depth {end}"
        );
        assert_eq!(
            probcut_bound(&tunables, Some(points(0)), at - 1, points(0), points(1)),
            None,
            "depth {end}"
        );
    }
    let p = param(Tunable::ProbcutReduction);
    for end in [p.min, p.max] {
        let mut tunables = Tunables::DEFAULT;
        p.set(&mut tunables, end);
        let by = u32::try_from(end).expect("a reduction");
        assert_eq!(probcut_depth(&tunables, 10), 10 - by, "reduction {end}");
        assert_eq!(probcut_depth(&tunables, 1), 0, "reduction {end}");
    }
}

/// The handcrafted evaluation's search is frozen, so its values must give what these formulas give
/// at every depth a search reaches.
#[test]
fn the_frozen_reductions_are_the_formulas_they_replaced() {
    let deepest = u32::try_from(MAX_PLY).expect("a depth");
    for depth in 0..=deepest {
        assert_eq!(
            null_reduction(&Tunables::HCE, depth),
            3 + depth / 3,
            "depth {depth}"
        );
        assert_eq!(
            history::bonus(&Tunables::HCE, depth),
            i32::try_from(depth * depth * 16)
                .expect("a bonus")
                .min(HISTORY_MAX),
            "depth {depth}"
        );
        for index in 0..=MAX_PLY {
            let want = if depth < 3 || index < REDUCTION_INDEX {
                0
            } else {
                1 + depth.ilog2() * index.ilog2() / 4
            };
            assert_eq!(
                lmr_reduction(&Tunables::HCE, depth, index),
                want,
                "depth {depth}, index {index}"
            );
        }
    }
    for h in -HISTORY_MAX..=HISTORY_MAX {
        assert_eq!(
            history::shift(&Tunables::HCE, h),
            (h / 1024).clamp(-2, 2),
            "history {h}"
        );
    }
}

/// `ProbCut` acts only with five plies or more left, so its margin is checked where it raises beta
/// and not by a search.
#[test]
fn the_probcut_margin_raises_the_bound_it_tries_at_both_ends() {
    let p = param(Tunable::ProbcutMargin);
    for end in [p.min, p.max] {
        let mut tunables = Tunables::DEFAULT;
        p.set(&mut tunables, end);
        assert_eq!(
            probcut_bound(&tunables, Some(points(0)), 10, points(0), points(1)),
            Some(points(1 + end)),
            "margin {end}"
        );
    }
}

#[test]
fn the_handcrafted_search_reads_no_option_at_either_end_of_its_range() {
    let untouched = nodes_after(&[]);
    for p in PARAMS {
        for end in [p.min, p.max] {
            let set = format!("setoption name {} value {}", p.name, p.spell(end));
            let nodes = nodes_after(&[&set]);
            assert_eq!(nodes, untouched, "`{set}` moved the handcrafted search");
        }
    }
}

/// A tune starts from the defaults, so they must give the search as it already is.
#[test]
fn every_option_at_its_default_is_the_untouched_search() {
    let net = net_options();
    let position = format!("position fen {MIDDLEGAME}");
    let go = format!("go depth {NET_DEPTH}");
    let mut plain: Vec<&str> = net.iter().map(String::as_str).collect();
    plain.push(&position);
    let untouched = Engine::go(&plain, &go);
    let sets: Vec<String> = PARAMS
        .iter()
        .map(|p| format!("setoption name {} value {}", p.name, p.spell(p.default)))
        .collect();
    let mut setup: Vec<&str> = net.iter().map(String::as_str).collect();
    setup.extend(sets.iter().map(String::as_str));
    setup.push(&position);
    let asked = Engine::go(&setup, &go);
    // `nps` and `time` depend on the machine, so they are left out.
    let strip = |out: &[String]| -> Vec<String> {
        out.iter()
            .filter(|l| l.starts_with("info depth "))
            .map(|l| {
                let t: Vec<&str> = l.split_whitespace().collect();
                let clocked = |i: usize| {
                    ["nps", "time"].contains(&t[i])
                        || (i > 0 && ["nps", "time"].contains(&t[i - 1]))
                };
                (0..t.len())
                    .filter(|&i| !clocked(i))
                    .map(|i| t[i])
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    };
    let (last, lines) = (format!("info depth {NET_DEPTH} "), strip(&untouched));
    assert!(
        lines.last().is_some_and(|l| l.starts_with(&last)),
        "{untouched:?}"
    );
    assert_eq!(strip(&untouched), strip(&asked));
}

/// `3 + d * d * 500 / 1000` is `3 + d * d / 2` at every depth, so reading the multiplier from the
/// table leaves the handcrafted evaluation's search as it is.
#[test]
fn the_handcrafted_multiplier_is_the_divisor_it_replaced() {
    for depth in 0..=u32::from(u8::MAX) {
        assert_eq!(
            lmp_count(&Tunables::HCE, depth),
            REDUCTION_INDEX + (depth * depth / 2) as usize,
            "depth {depth}"
        );
    }
}

/// This fails if an option's value is ever kept for the whole process: each search starts from the
/// values compiled in, and only a session gives it others.
#[test]
fn a_setting_in_a_session_cannot_reach_bench() {
    let mut session = Session::new();
    for p in PARAMS {
        session.handle_line(&format!(
            "setoption name {} value {}",
            p.name,
            p.spell(p.max)
        ));
        assert_eq!(session.tunables().get(p.tunable), p.max, "{}", p.name);
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../bench.txt");
    let declared: u64 = std::fs::read_to_string(path)
        .expect("bench.txt")
        .trim()
        .parse()
        .expect("a count");
    assert_eq!(cadence_engine::bench::bench().nodes, declared);
    // A net's search must read the session's values, which is the other half.
    let net = Arc::new(Network::seeded(7, Provenance::SelfPlay));
    let netted = || Position::with_net(support::position(MIDDLEGAME).into_board(), net.clone());
    let stop = AtomicBool::new(false);
    let tt = support::table();
    let mut moved = support::search(Limits::depth(NET_DEPTH), &stop, &tt);
    moved.set_tunables(*session.tunables());
    let _ = moved.run(&mut netted(), &mut std::io::sink());
    tt.clear();
    let mut plain = support::search(Limits::depth(NET_DEPTH), &stop, &tt);
    let _ = plain.run(&mut netted(), &mut std::io::sink());
    assert_ne!(moved.nodes(), plain.nodes());
}

/// A change to a net's defaults must leave the handcrafted evaluation's set where it is.
#[test]
fn the_handcrafted_set_holds_its_frozen_values() {
    assert_eq!(Tunables::HCE.get(Tunable::ReverseFutilityMargin), 150);
    assert_eq!(Tunables::HCE.get(Tunable::LmpMultiplier), 500);
    // By name, so that these lines read the table the UCI session reads.
    for (name, frozen) in [
        ("futility_margin", 150),
        ("probcut_margin", 100),
        ("aspiration_delta", 24),
        ("null_base", 3000),
        ("null_depth_factor", 334),
        ("lmr_base", 1000),
        ("lmr_factor", 250),
        ("lmr_history_divisor", 1024),
        ("history_bonus_scale", 16),
        ("correction_max_weight", 16),
        ("correction_max_delta", 1024),
        ("aspiration_widening", 2000),
        ("aspiration_depth", 4),
        ("quiescence_see_margin", 0),
        ("iir_depth", 4),
        ("lmp_depth", 8),
        ("futility_depth", 3),
        ("probcut_depth", 5),
        ("probcut_reduction", 4),
        ("singular_depth", 0),
        ("singular_margin", 2),
    ] {
        let p = tune::find(name).unwrap_or_else(|| panic!("no `{name}`"));
        assert_eq!(Tunables::HCE.get(p.tunable), frozen, "{name}");
    }
}

/// The bench, datagen and every `go` build their searches separately, so the set is chosen where a
/// search starts, and no caller has to remember it.
#[test]
fn a_handcrafted_search_reads_its_frozen_set_whatever_it_is_given() {
    let mut extreme = Tunables::DEFAULT;
    for p in PARAMS {
        p.set(&mut extreme, p.max);
    }
    let stop = AtomicBool::new(false);
    let tt = support::table();
    let mut given = support::search(Limits::depth(DEPTH), &stop, &tt);
    given.set_tunables(extreme);
    let _ = given.run(&mut support::position(MIDDLEGAME), &mut std::io::sink());
    tt.clear();
    let mut plain = support::search(Limits::depth(DEPTH), &stop, &tt);
    let _ = plain.run(&mut support::position(MIDDLEGAME), &mut std::io::sink());
    assert_eq!(given.nodes(), plain.nodes());
}
