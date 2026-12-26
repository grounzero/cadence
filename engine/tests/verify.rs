// SPDX-License-Identifier: GPL-3.0-or-later

//! `verify` must pass a chunk the writer made and refuse each fault planted in one. Each fault is
//! caught by the check it belongs to, and an edited label only by searching the game again.

#![cfg(feature = "packed-datagen")]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cadence_core::Colour;
use cadence_core::chess960::dfrc_fen;
use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_dataset::chunk::{
    Chunk, HEADER_LEN, Header, NO_SCORE, TRAILER_LEN, Trailer, chunk_name, decode_move,
};
use cadence_dataset::crc32::crc32;
use cadence_dataset::sha256::{hex, sha256};
use cadence_dataset::values::{UNSEARCHED, Values};
use cadence_engine::datagen::game::Switches;
use cadence_engine::datagen::packed::{self, Build, Settings};
use cadence_engine::datagen::values::{self, What};
use cadence_engine::datagen::{HASH_MB, Played, played_by, verify};
use cadence_engine::eval::phase;
use cadence_engine::syzygy::{MAX_PROBE_LIMIT, Tables};
use cadence_engine::transposition_table::Table;
use cadence_engine::version::VERSION;
use cadence_nnue::{AnyNetwork, Network, Provenance, WIDE};

const SEED: u64 = 0xc0de;

type Edit = fn(&mut Header);

fn scratch(name: &str) -> support::Scratch {
    support::Scratch::new(&format!("verify-{name}"))
}

/// Three games from a real run. The build names a known commit and no modified tree, because
/// `verify` refuses anything else.
fn written(dir: &Path, seed: u64) -> PathBuf {
    written_by(dir, seed, &Played::handcrafted())
}

fn written_by(dir: &Path, seed: u64, played: &Played) -> PathBuf {
    written_with(dir, seed, played, Switches::default())
}

fn written_with(dir: &Path, seed: u64, played: &Played, switches: Switches) -> PathBuf {
    let settings = Settings {
        dir: dir.to_path_buf(),
        run_seed: seed,
        threads: 2,
        chunk_games: 3,
        standard_share: 50,
        switches,
        net: None,
        host: "test".to_string(),
        ahead: 1_024,
        poll: Duration::from_millis(10),
        status_every: Duration::from_secs(60),
    };
    let build = Build {
        commit_full: "0123456789abcdef0123456789abcdef01234567".to_string(),
        modified: false,
        version: VERSION.to_string(),
        target: "test-target-triple".to_string(),
        features: "+test".to_string(),
        cfg_features: "test".to_string(),
        net_sha256: played.sha256,
    };
    let net = played.net.as_ref();
    let stop = |s: u64, index: u32, share: u8, tt: &Table| {
        if index == 2 {
            std::fs::write(dir.join("STOP"), "").expect("writes");
        }
        packed::play(s, index, share, switches, tt, net)
    };
    packed::run(&settings, &build, &stop).expect("a run");
    std::fs::remove_file(dir.join("STOP")).expect("the stop is removed");
    dir.join(chunk_name(seed, 0))
}

/// Writes a matching checksum file too, so that only the change itself can be refused.
fn replace(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("writes");
    let name = path
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    let side = format!("{}  {name}\n", hex(&sha256(bytes)));
    std::fs::write(format!("{}.sha256", path.display()), side).expect("writes");
}

/// Works out the header's CRC again, so that only the edit can be refused.
fn with_header(bytes: &[u8], edit: impl Fn(&mut Header)) -> Vec<u8> {
    let head: [u8; HEADER_LEN] = bytes[..HEADER_LEN].try_into().expect("a header");
    let mut header = Header::decode(&head).expect("decodes");
    edit(&mut header);
    let head = header.encode().expect("encodes");
    let tail: [u8; TRAILER_LEN] = bytes[bytes.len() - TRAILER_LEN..]
        .try_into()
        .expect("a trailer");
    let mut trailer = Trailer::decode(&tail).expect("decodes");
    trailer.header_crc = crc32(&head);
    let mut out = head.to_vec();
    out.extend_from_slice(&bytes[HEADER_LEN..bytes.len() - TRAILER_LEN]);
    out.extend_from_slice(&trailer.encode());
    out
}

fn check(path: &Path, replay: Option<u32>) -> Result<verify::Summary, String> {
    let tt = Table::new(HASH_MB).expect("a table");
    verify::chunk(path, replay, &tt, &Played::handcrafted())
}

/// Loaded as `--net` loads one, which takes only a net that says it was trained on self-play.
fn named(file: &Path, seed: u64) -> Played {
    let bytes = Network::seeded(seed, Provenance::SelfPlay).to_bytes();
    std::fs::write(file, bytes).expect("writes");
    played_by(Some(file)).expect("a self-play net may generate data")
}

#[test]
fn a_written_chunk_verifies_and_regenerates_byte_for_byte() {
    let dir = scratch("whole");
    let path = written(&dir, SEED);
    let plain = check(&path, None);
    let replayed = check(&path, Some(1));
    let _ = std::fs::remove_dir_all(&dir);
    let plain = plain.expect("verifies");
    assert_eq!((plain.games, plain.replayed), (3, 0));
    assert_eq!(plain.kinds[0] + plain.kinds[1], 3);
    assert_eq!(replayed.expect("regenerates").replayed, 3);
}

/// The random opening plies are not counted, so the first position of each game is the one after
/// them. The games are played again here by hand, so the check's own replay is compared with
/// another.
#[test]
fn the_summary_counts_each_game_s_positions_after_its_random_plies() {
    let dir = scratch("start");
    let path = written(&dir, SEED);
    let summary = check(&path, None);
    let bytes = std::fs::read(&path);
    let _ = std::fs::remove_dir_all(&dir);
    let summary = summary.expect("verifies");
    let chunk = Chunk::read(&bytes.expect("the chunk")).expect("reads");
    let mut phases = vec![0u64; summary.phase.len()];
    for record in &chunk.records {
        assert!(!record.plies.is_empty(), "a game with no random ply");
        let fen = dfrc_fen(u32::from(record.white), u32::from(record.black));
        let mut board = Board::from_fen(&fen).expect("a start");
        for &bits in &record.plies {
            let m = decode_move(&generate_legal(&board), bits).expect("a legal ply");
            board.play(m);
        }
        for &(bits, _) in &record.moves {
            phases[usize::try_from(phase(&board)).expect("a phase")] += 1;
            let m = decode_move(&generate_legal(&board), bits).expect("a legal move");
            board.play(m);
        }
    }
    assert_eq!(summary.phase, phases);
}

/// The header names the net by the SHA-256 of its file, and only that net can regenerate the games.
/// They must also differ from the handcrafted evaluation's, or the net was never used.
#[test]
fn a_chunk_played_by_a_named_net_names_it_and_regenerates_only_with_it() {
    let (dir, nets) = (scratch("net"), scratch("net-files"));
    let file = nets.join("a.cdnn");
    let played = named(&file, 5);
    let other = named(&nets.join("b.cdnn"), 6);
    let net_bytes = std::fs::read(&file).expect("the net file");
    let path = written_by(&dir, SEED, &played);
    let bytes = std::fs::read(&path).expect("the chunk");
    let read = Chunk::read(&bytes).expect("reads");
    let tt = Table::new(HASH_MB).expect("a table");
    let replayed = verify::chunk(&path, Some(1), &tt, &played);
    let another = verify::chunk(&path, Some(1), &tt, &other);
    let unloaded = verify::chunk(&path, Some(1), &tt, &Played::handcrafted());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&nets);
    assert_eq!(read.header.net_sha256, sha256(&net_bytes));
    assert_eq!(replayed.expect("regenerates with the net").replayed, 3);
    for refused in [another, unloaded] {
        let error = refused.expect_err("regenerated with another net");
        assert!(error.contains("the header names network"), "{error}");
    }
    let first = &read.records[0];
    let seed = packed::chunk_seed(SEED, 0);
    let handcrafted = packed::play(
        seed,
        first.index,
        read.header.standard_share,
        Switches::default(),
        &tt,
        None,
    );
    assert_ne!(
        handcrafted.encode().expect("encodes"),
        first.encode().expect("encodes"),
        "the net's game is the handcrafted evaluation's"
    );
}

/// A net 512 wide must pass the loader and regenerate its games, so that a build which ships one
/// can still generate data.
#[test]
fn a_chunk_played_by_a_wide_net_regenerates_with_it() {
    let bytes = Network::<WIDE>::generate(13, Provenance::SelfPlay).to_bytes();
    let net = AnyNetwork::for_datagen(&bytes).expect("a wide self-play net may generate data");
    assert!(matches!(net, AnyNetwork::Wide(_)));
    let played = Played {
        net: Some(net),
        sha256: sha256(&bytes),
    };
    let dir = scratch("wide");
    let path = written_by(&dir, SEED, &played);
    let tt = Table::new(HASH_MB).expect("a table");
    let replayed = verify::chunk(&path, Some(1), &tt, &played);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(replayed.expect("regenerates with the wide net").replayed, 3);
}

#[test]
fn a_missing_or_wrong_sidecar_is_refused() {
    let dir = scratch("sidecar");
    let path = written(&dir, SEED);
    let side = PathBuf::from(format!("{}.sha256", path.display()));
    let text = std::fs::read_to_string(&side).expect("a sidecar");
    std::fs::write(
        &side,
        text.replacen(&text[..1], if &text[..1] == "0" { "1" } else { "0" }, 1),
    )
    .expect("writes");
    let wrong = check(&path, None);
    std::fs::remove_file(&side).expect("removes");
    let missing = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        wrong
            .expect_err("a wrong sidecar passed")
            .contains("its sidecar says")
    );
    assert!(
        missing
            .expect_err("no sidecar passed")
            .contains(".sha256 is missing")
    );
}

/// The CRC is recomputed for each of these edits, so each must be refused by the field's name. The
/// last edit leaves the CRC as it was, and that is what refuses it.
#[test]
fn each_header_field_is_held_to_this_build() {
    let dir = scratch("header");
    let path = written(&dir, SEED);
    let whole = std::fs::read(&path).expect("the chunk");
    let edits: [(&str, Edit); 8] = [
        ("nodes", |h| h.nodes = 4_000),
        ("screen nodes", |h| h.screen_nodes = 4_000),
        ("hash", |h| h.hash_mb = 8),
        ("random plies", |h| h.random_plies = 7),
        ("window", |h| h.window = 150),
        ("network", |h| h.net_sha256 = [1; 32]),
        ("no commit", |h| h.commit = [0; 20]),
        ("modified tree", |h| h.modified = 1),
    ];
    let mut refused = Vec::new();
    for (field, edit) in edits {
        replace(&path, &with_header(&whole, edit));
        refused.push((field, check(&path, None)));
    }
    let mut flipped = whole.clone();
    flipped[156] ^= 1;
    replace(&path, &flipped);
    let crc = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    for (field, result) in refused {
        let error = result.expect_err(field);
        assert!(error.contains(field), "{field}: {error}");
    }
    assert!(crc.expect_err("a flipped header passed").contains("CRC"));
}

/// A game copied from another run is given away by its seed, which depends on its chunk and its
/// index.
#[test]
fn a_game_whose_seed_is_not_its_chunks_is_refused() {
    let (dir, other) = (scratch("seed"), scratch("seed-other"));
    let path = written(&dir, SEED);
    let foreign =
        Chunk::read(&std::fs::read(written(&other, SEED + 1)).expect("reads")).expect("reads");
    let mut chunk = Chunk::read(&std::fs::read(&path).expect("reads")).expect("reads");
    chunk.records[1] = foreign.records[1].clone();
    replace(
        &path,
        &Chunk::bytes(&chunk.header, &chunk.records).expect("a chunk"),
    );
    let result = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
    let error = result.expect_err("a foreign game passed");
    assert!(
        error.contains("game 1: seed") && error.contains("where its chunk and index give"),
        "{error}"
    );
}

/// The edited label is legal and every checksum is right, so only searching the game again can find
/// it.
#[test]
fn an_edited_label_is_found_only_by_the_regeneration() {
    let dir = scratch("label");
    let path = written(&dir, SEED);
    let mut chunk = Chunk::read(&std::fs::read(&path).expect("reads")).expect("reads");
    let score = &mut chunk.records[1].moves[0].1;
    *score = i16::from(*score == 0);
    replace(
        &path,
        &Chunk::bytes(&chunk.header, &chunk.records).expect("a chunk"),
    );
    let plain = check(&path, None);
    let replayed = check(&path, Some(1));
    let _ = std::fs::remove_dir_all(&dir);
    plain.expect("the edit is invisible without the regeneration");
    let error = replayed.expect_err("the regeneration missed it");
    assert!(
        error.contains("game 1: does not regenerate as written"),
        "{error}"
    );
}

/// Every label gives White the smallest lead that counts as won. One game then lacks every eighth
/// score and another is one label short of a run, so only the third counts.
#[test]
fn games_holding_a_won_run_among_their_last_labels_are_counted_by_their_ending() {
    let dir = scratch("won-run");
    let path = written(&dir, SEED);
    let mut chunk = Chunk::read(&std::fs::read(&path).expect("reads")).expect("reads");
    let lead = verify::RUN_WIN_CP;
    for record in &mut chunk.records {
        assert!(
            record.moves.len() >= verify::RUN_LABELS,
            "a game too short for a run"
        );
        let white_first = record.start().expect("a start").side_to_move() == Colour::White;
        for (ply, (_, score)) in record.moves.iter_mut().enumerate() {
            let white = (ply % 2 == 0) == white_first;
            *score = if white { lead } else { -lead };
        }
    }
    for (ply, (_, score)) in chunk.records[0].moves.iter_mut().enumerate() {
        if ply % verify::RUN_LABELS == verify::RUN_LABELS - 1 {
            *score = NO_SCORE;
        }
    }
    let n = chunk.records[1].moves.len();
    for (_, score) in &mut chunk.records[1].moves[..=n - verify::RUN_LABELS] {
        *score = 0;
    }
    replace(
        &path,
        &Chunk::bytes(&chunk.header, &chunk.records).expect("a chunk"),
    );
    let summary = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    let summary = summary.expect("verifies");
    let ending = |i: usize| usize::from(chunk.records[i].ending);
    let mut won = [0_u64; 5];
    won[ending(2)] += 1;
    assert_eq!(summary.won_runs, won);
    let report = verify::report(std::slice::from_ref(&summary));
    let line = format!(
        "won runs of {} labels at {} cp in the last {}",
        verify::RUN_LABELS,
        verify::RUN_WIN_CP,
        verify::RUN_WINDOW
    );
    assert!(report.contains(&line), "{report}");
}

#[test]
fn an_illegal_move_or_a_false_ending_is_refused_by_the_replay() {
    let dir = scratch("replay");
    let path = written(&dir, SEED);
    let whole = Chunk::read(&std::fs::read(&path).expect("reads")).expect("reads");
    let mut illegal = whole.clone();
    illegal.records[0].moves[0].0 = 0;
    replace(
        &path,
        &Chunk::bytes(&illegal.header, &illegal.records).expect("a chunk"),
    );
    let moved = check(&path, None);
    let mut false_end = whole.clone();
    false_end.records[0].ending = (false_end.records[0].ending + 1) % 5;
    replace(
        &path,
        &Chunk::bytes(&false_end.header, &false_end.records).expect("a chunk"),
    );
    let ended = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        moved
            .expect_err("an illegal move passed")
            .contains("is not legal")
    );
    assert!(
        ended
            .expect_err("a false ending passed")
            .contains("and the record says")
    );
}

fn verify_cli(args: &[&str]) -> (bool, String) {
    let out = Command::new(support::binary())
        .args(["datagen", "verify"])
        .args(args)
        .output()
        .expect("runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// The manifest is written last, and only when every chunk has passed and no unfinished `.tmp` file
/// is beside them. A net is named so that the checks run whatever net the build ships.
#[test]
fn the_manifest_is_written_last_and_only_whole() {
    let (dir, nets) = (scratch("manifest"), scratch("manifest-net"));
    let path = written(&dir, SEED);
    let file = nets.join("net.cdnn");
    let _ = named(&file, 5);
    let (d, n) = (
        dir.to_str().expect("a path"),
        file.to_str().expect("a path"),
    );
    let (ok, stdout) = verify_cli(&[d, "--manifest", "--net", n]);
    let manifest = std::fs::read_to_string(dir.join("MANIFEST.tsv"));
    let _ = std::fs::remove_file(dir.join("MANIFEST.tsv"));
    std::fs::write(dir.join("x.cdg.tmp"), "").expect("writes");
    let (beside_tmp, _) = verify_cli(&[d, "--manifest", "--net", n]);
    let tmp_left = dir.join("MANIFEST.tsv").exists();
    std::fs::remove_file(dir.join("x.cdg.tmp")).expect("removes");
    let mut bytes = std::fs::read(&path).expect("reads");
    bytes[HEADER_LEN + 4] ^= 1;
    std::fs::write(&path, &bytes).expect("writes");
    let (failed, _) = verify_cli(&[d, "--manifest", "--net", n]);
    let failed_left = dir.join("MANIFEST.tsv").exists();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&nets);
    assert!(ok, "{stdout}");
    assert_eq!(
        stdout.contains("  not examined: each published name's durability"),
        cfg!(not(unix)),
        "{stdout}"
    );
    assert!(
        stdout.contains("  not examined: the regeneration of every game"),
        "{stdout}"
    );
    let manifest = manifest.expect("a manifest");
    let rows: Vec<&str> = manifest
        .lines()
        .skip_while(|l| !l.starts_with("chunk\t"))
        .skip(1)
        .map(|l| l.split('\t').next().unwrap_or(""))
        .collect();
    assert_eq!(rows, [chunk_name(SEED, 0)]);
    assert!(
        manifest.contains("commit\t0123456789abcdef0123456789abcdef01234567"),
        "{manifest}"
    );
    assert!(
        !beside_tmp && !tmp_left,
        "a manifest was written beside a .tmp"
    );
    assert!(
        !failed && !failed_left,
        "a manifest was written over a failing chunk"
    );
}

/// A build may ship a net of its own, so with no net named the chunk must be refused too.
#[test]
fn verify_regenerates_with_the_named_net_and_refuses_another() {
    let (dir, nets) = (scratch("cli-net"), scratch("cli-net-files"));
    let (a, b) = (nets.join("a.cdnn"), nets.join("b.cdnn"));
    let played = named(&a, 5);
    let _ = named(&b, 6);
    written_by(&dir, SEED, &played);
    let d = dir.to_str().expect("a path");
    let (a, b) = (a.to_str().expect("a path"), b.to_str().expect("a path"));
    let (taken, stdout) = verify_cli(&[d, "--replay", "1/1", "--net", a]);
    let (other, _) = verify_cli(&[d, "--net", b]);
    let (none, _) = verify_cli(&[d]);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&nets);
    assert!(taken, "{stdout}");
    assert!(!other, "verified with another file's net");
    assert!(!none, "verified with no net named");
}

#[test]
fn a_re_search_takes_only_the_chunk_s_own_net() {
    let (dir, nets) = (scratch("research"), scratch("research-net"));
    let played = named(&nets.join("a.cdnn"), 5);
    let other = named(&nets.join("b.cdnn"), 6);
    let path = written_by(&dir, SEED, &played);
    let bytes = std::fs::read(&path).expect("the chunk");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&nets);
    let (tables, _) = Tables::load("", MAX_PROBE_LIMIT);
    let tt = Table::new(HASH_MB).expect("a table");
    let research = |p: &Played| {
        let what = What::Researched(&tables, p, None);
        values::encoded(&bytes, what, Some(&tt))
    };
    research(&played).expect("re-searched with the chunk's own net");
    for refused in [research(&other), research(&Played::handcrafted())] {
        let error = refused.expect_err("re-searched with another net");
        assert!(error.contains("the header names network"), "{error}");
    }
}

/// A label from another node count is new wherever the filter keeps a position, so the piece
/// limits of a re-search with the tables do not hold for it.
#[test]
fn a_re_search_at_a_named_count_scores_every_kept_position() {
    let (dir, nets) = (scratch("research-count"), scratch("research-count-net"));
    let played = named(&nets.join("a.cdnn"), 5);
    let path = written_by(&dir, SEED, &played);
    let bytes = std::fs::read(&path).expect("the chunk");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&nets);
    let (tables, _) = Tables::load("", MAX_PROBE_LIMIT);
    let tt = Table::new(HASH_MB).expect("a table");
    let scored = |count: Option<u64>| {
        let what = What::Researched(&tables, &played, count);
        let out = values::encoded(&bytes, what, Some(&tt)).expect("re-searched");
        let read = Values::read(&out).expect("a values file");
        let all = read.games.iter().flatten();
        all.filter(|&&v| v != UNSEARCHED).count()
    };
    let (few, every) = (scored(None), scored(Some(200)));
    assert!(every > few, "{every} positions against {few}");
}

/// Chunks from builds for another target, or with other features or settings, are not one dataset.
#[test]
fn the_manifest_refuses_chunks_of_different_builds() {
    let dir = scratch("builds");
    let path = written(&dir, SEED);
    let first = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    let first = first.expect("verifies");
    let edits: [(&str, Edit); 3] = [
        ("target", |h| h.target = "other".to_string()),
        ("features", |h| h.features = "+other".to_string()),
        ("configuration", |h| h.cfg_sha256 = [1; 32]),
    ];
    for (field, edit) in edits {
        let mut other = first.clone();
        other.name = "other".to_string();
        edit(&mut other.header);
        let mixed = verify::manifest(&[first.clone(), other]);
        assert!(
            mixed.is_err_and(|e| e.contains("different builds")),
            "chunks of another {field} were listed together"
        );
    }
    let mut same = first.clone();
    same.name = "same".to_string();
    let one_build = verify::manifest(&[first, same]);
    one_build.expect("one build's chunks are listed");
}

/// A stand pat is quiescence stopping at the static evaluation, and one that fails soft returns
/// that evaluation and not beta. A run with this switch plays other games, so its header and
/// manifest must name it.
#[test]
fn a_fail_soft_run_names_its_stand_pat_and_regenerates_only_with_it() {
    let (soft_dir, hard_dir) = (scratch("stand-pat-soft"), scratch("stand-pat-hard"));
    let fail_soft = Switches {
        stand_pat_fail_soft: true,
        ..Switches::default()
    };
    let soft = written_with(&soft_dir, SEED, &Played::handcrafted(), fail_soft);
    let hard = written(&hard_dir, SEED);
    let (soft_sum, hard_sum) = (check(&soft, Some(1)), check(&hard, None));
    let soft_bytes = std::fs::read(&soft).expect("the chunk");
    let hard_bytes = std::fs::read(&hard).expect("the chunk");
    replace(
        &soft,
        &with_header(&soft_bytes, |h| h.stand_pat_fail_soft = 0),
    );
    let claimed_hard = check(&soft, Some(1));
    let _ = std::fs::remove_dir_all(&soft_dir);
    let _ = std::fs::remove_dir_all(&hard_dir);
    let (soft_sum, hard_sum) = (soft_sum.expect("regenerates"), hard_sum.expect("verifies"));
    assert_eq!(soft_sum.header.stand_pat_fail_soft, 1);
    assert_eq!(soft_sum.replayed, 3);
    assert_eq!(hard_sum.header.stand_pat_fail_soft, 0);
    let records = |bytes: &[u8]| Chunk::read(bytes).expect("reads").records;
    assert_ne!(
        records(&soft_bytes),
        records(&hard_bytes),
        "the switch changed no game"
    );
    assert!(
        claimed_hard.is_err_and(|e| e.contains("does not regenerate")),
        "a fail-soft chunk whose header says fail-hard was taken"
    );
    let named = verify::manifest(std::slice::from_ref(&soft_sum)).expect("listed");
    assert!(named.contains("\nstand-pat\tfail-soft\n"), "{named}");
    let unnamed = verify::manifest(std::slice::from_ref(&hard_sum)).expect("listed");
    assert!(!unnamed.contains("stand-pat"), "{unnamed}");
    let mut other = hard_sum;
    other.name = "other".to_string();
    assert!(
        verify::manifest(&[soft_sum, other]).is_err_and(|e| e.contains("different builds")),
        "fail-soft and fail-hard chunks were listed together"
    );
}

/// With this switch the pruning margins read the table's score in place of the static evaluation.
/// The run plays other games, so its header and manifest must name it.
#[test]
fn a_run_whose_margins_read_the_table_names_it_and_regenerates_only_with_it() {
    let (table_dir, fixed_dir) = (scratch("margins-table"), scratch("margins-static"));
    let switches = Switches {
        table_margins: true,
        ..Switches::default()
    };
    let table = written_with(&table_dir, SEED, &Played::handcrafted(), switches);
    let fixed = written(&fixed_dir, SEED);
    let (table_sum, fixed_sum) = (check(&table, Some(1)), check(&fixed, None));
    let table_bytes = std::fs::read(&table).expect("the chunk");
    let fixed_bytes = std::fs::read(&fixed).expect("the chunk");
    replace(&table, &with_header(&table_bytes, |h| h.table_margins = 0));
    let claimed_static = check(&table, Some(1));
    let _ = std::fs::remove_dir_all(&table_dir);
    let _ = std::fs::remove_dir_all(&fixed_dir);
    let (table_sum, fixed_sum) = (
        table_sum.expect("regenerates"),
        fixed_sum.expect("verifies"),
    );
    assert_eq!(table_sum.header.table_margins, 1);
    assert_eq!(table_sum.replayed, 3);
    assert_eq!(fixed_sum.header.table_margins, 0);
    let records = |bytes: &[u8]| Chunk::read(bytes).expect("reads").records;
    assert_ne!(
        records(&table_bytes),
        records(&fixed_bytes),
        "the switch changed no game"
    );
    assert!(
        claimed_static.is_err_and(|e| e.contains("does not regenerate")),
        "a chunk whose margins read the table and whose header says static was taken"
    );
    let named = verify::manifest(std::slice::from_ref(&table_sum)).expect("listed");
    assert!(named.contains("\nmargins\ttable\n"), "{named}");
    let unnamed = verify::manifest(std::slice::from_ref(&fixed_sum)).expect("listed");
    assert!(!unnamed.contains("margins"), "{unnamed}");
    let mut other = fixed_sum;
    other.name = "other".to_string();
    assert!(
        verify::manifest(&[table_sum, other]).is_err_and(|e| e.contains("different builds")),
        "chunks with and without the table's margins were listed together"
    );
}

/// A game's number in its run depends on how many games each chunk holds, so the manifest must name
/// that size and refuse chunks of two sizes.
#[test]
fn the_manifest_names_the_chunk_size_and_refuses_a_mix() {
    let dir = scratch("chunk-games");
    let path = written(&dir, SEED);
    let first = check(&path, None);
    let _ = std::fs::remove_dir_all(&dir);
    let first = first.expect("verifies");
    let listed = verify::manifest(std::slice::from_ref(&first));
    let listed = listed.expect("one chunk is listed");
    assert!(listed.contains("\nchunk-games\t3\n"), "{listed}");
    let mut other = first.clone();
    other.name = "other".to_string();
    other.header.games_planned = 4;
    let mixed = verify::manifest(&[first, other]);
    assert!(
        mixed.is_err_and(|e| e.contains("different builds")),
        "chunks planned at two sizes were listed together"
    );
}
