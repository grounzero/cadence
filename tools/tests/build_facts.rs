// SPDX-License-Identifier: GPL-3.0-or-later

//! The source every build script includes, held to what a checkout and an export each hold.

#![allow(dead_code)]

include!("../../build_facts.rs");

fn scratch(name: &str, held: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cadence-facts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch tree");
    if let Some(held) = held {
        std::fs::write(dir.join(EXPORT_COMMIT), held).expect("write the commit file");
    }
    dir
}

/// Only a whole commit is one: the placeholder, a short hash, upper case and a second line are
/// each a tree that names nothing.
#[test]
fn an_export_names_its_commit_and_anything_else_names_none() {
    let commit = "0123456789abcdef0123456789abcdef01234567";
    for (name, held, want) in [
        ("exported", Some(format!("{commit}\n")), Some(commit)),
        ("bare", Some(commit.to_string()), Some(commit)),
        ("placeholder", Some("$Format:%H$\n".to_string()), None),
        ("short", Some("0123456\n".to_string()), None),
        ("upper", Some(format!("{}\n", commit.to_uppercase())), None),
        ("two", Some(format!("{commit}\n{commit}\n")), None),
        ("empty", Some(String::new()), None),
        ("absent", None, None),
    ] {
        let dir = scratch(name, held.as_deref());
        let got = exported_commit(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.as_deref(), want, "{name}");
    }
}

/// A scratch tree is no repository of its own, wherever the temporary directory sits.
#[test]
fn a_tree_with_no_repository_of_its_own_has_no_root() {
    let dir = scratch("rootless", None);
    let root = repo_root(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(root, None);
}

/// The checkout holds the placeholder and marks the file for `git archive`, or an export would
/// carry the placeholder and name nothing.
#[test]
fn this_tree_holds_the_placeholder_and_marks_it_for_export() {
    let tree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the tools crate sits in the tree");
    let held = std::fs::read_to_string(tree.join(EXPORT_COMMIT)).expect("read the commit file");
    let exported = held.trim().len() == 40;
    assert!(exported || held == "$Format:%H$\n", "{held:?}");
    let attributes = std::fs::read_to_string(tree.join(".gitattributes")).expect("attributes");
    assert!(
        attributes
            .lines()
            .any(|l| l.split_whitespace().eq([EXPORT_COMMIT, "export-subst"])),
        "no `{EXPORT_COMMIT} export-subst` line in .gitattributes"
    );
}
