// SPDX-License-Identifier: GPL-3.0-or-later

//! The README must name every option and every subcommand that the program has.

mod support;

use std::process::Command;

use cadence_engine::tune::PARAMS;

const README: &str = include_str!("../../README.md");

/// The search's constants are options only in a build for tuning, and the README describes them in
/// a section of its own without naming any. So they are not asked for in the table, and none may be
/// there.
#[test]
fn the_readme_documents_every_uci_option() {
    let named: Vec<&str> = README
        .lines()
        .filter_map(|l| l.strip_prefix("| "))
        .filter_map(|row| row.split_once(" | "))
        .flat_map(|(cell, _)| cell.split(", "))
        .collect();
    let in_table = |name: &str| named.contains(&format!("`{name}`").as_str());
    let constant = |name: &str| PARAMS.iter().any(|p| p.name.eq_ignore_ascii_case(name));
    let out = support::talk("uci\nquit\n");
    let missing: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix("option name "))
        .map(|rest| rest.split(" type ").next().unwrap_or(rest))
        .filter(|&name| !constant(name) && !in_table(name))
        .collect();
    assert_eq!(
        missing,
        Vec::<&str>::new(),
        "options the README's table leaves out"
    );
    let tabled: Vec<&str> = PARAMS
        .iter()
        .map(|p| p.name)
        .filter(|&name| in_table(name))
        .collect();
    assert_eq!(
        tabled,
        Vec::<&str>::new(),
        "search constants in the README's table"
    );
}

#[test]
fn the_readme_documents_every_subcommand() {
    let out = Command::new(support::binary())
        .arg("no-such-subcommand")
        .output()
        .expect("runs cadence");
    let usage = String::from_utf8(out.stderr).expect("stderr is UTF-8");
    let listed: Vec<&str> = usage
        .lines()
        .skip_while(|l| *l != "subcommands:")
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert!(listed.len() >= 4, "no subcommand list in {usage}");
    let missing: Vec<&str> = listed
        .iter()
        .filter(|name| !README.contains(&format!("cadence {name}")))
        .copied()
        .collect();
    assert_eq!(
        missing,
        Vec::<&str>::new(),
        "subcommands the README leaves out"
    );
}
