// SPDX-License-Identifier: GPL-3.0-or-later

//! Plays a release's binary in the installer tests, and gh when its file has that name. It answers
//! at once, and misbehaves as `STAND_IN` says, which no real release can be made to do.

use std::io::{self, Write};
use std::process::{Command, exit};
use std::time::Duration;
use std::{env, fs, thread};

fn main() {
    let path = env::current_exe().expect("the path of this program");
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let name = file.strip_suffix(".exe").unwrap_or(&file);
    let first = env::args().nth(1).unwrap_or_default();
    // Every start is written down, so that a test can tell that a file was never run.
    if let Some(list) = env::var_os("STAND_IN_STARTS") {
        let mut list = fs::OpenOptions::new().append(true).create(true).open(list);
        let written = list
            .as_mut()
            .map(|list| writeln!(list, "{}", path.display()));
        written.expect("the list of starts").expect("a line in it");
    }
    if first == "wait" {
        thread::sleep(Duration::from_secs(1000));
        return;
    }
    if name == "gh" {
        // This takes the rest of a piped script, unless bash has read all of it by now.
        io::copy(&mut io::stdin(), &mut io::sink()).expect("its input");
        eprintln!("{}", env::var("STAND_IN_GH").unwrap_or_default());
        exit(if env::var_os("STAND_IN_GH").is_some() {
            1
        } else {
            4
        });
    }
    // `STAND_IN` holds pairs such as `avx2=stops`, each for the builds whose name ends so.
    let told = env::var("STAND_IN").unwrap_or_default();
    let is_told = |what| {
        let mut pairs = told.split(',').filter_map(|pair| pair.split_once('='));
        pairs.any(|(build, does)| does == what && name.ends_with(build))
    };
    if is_told("stops") {
        exit(9);
    }
    if first == "bench" {
        println!("{} nodes 1 nps", env!("STAND_IN_NODES"));
        return;
    }
    if is_told("hangs") {
        // The child holds the output open too, so an installer that stops only this program would go
        // on waiting for it.
        let child = Command::new(&path).arg("wait").spawn().expect("a child");
        let named = env::var_os("STAND_IN_CHILD").expect("where to name the child");
        fs::write(named, child.id().to_string()).expect("the child's name");
        thread::sleep(Duration::from_secs(1000));
    }
    println!("id name Cadence {}\nuciok", env!("STAND_IN_VERSION"));
}
