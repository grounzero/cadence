// SPDX-License-Identifier: GPL-3.0-or-later

//! One chunk, from its `.tmp` through its records to its synced rename and sidecar.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use cadence_dataset::chunk::{GameRecord, Header, Trailer, chunk_name};
use cadence_dataset::crc32::crc32;
use cadence_dataset::durable::{self, Disk, Steps};
use cadence_dataset::sha256::{Sha256, hex, sha256};

use super::chunk_seed;
use super::run::{Control, Player, Status, control, log, unix_now};
use super::settings::{Build, Settings};
use crate::datagen::opening;
use crate::datagen::pool::{self, Plan};
use crate::datagen::{HASH_MB, MAX_THREADS, NODES};
use crate::transposition_table::Table;

/// One chunk, from its `.tmp` to its rename; the games written by kind.
pub(super) fn write_chunk(
    settings: &Settings,
    build: &Build,
    chunk_index: u32,
    player: &Player<'_>,
    status: &mut Status,
) -> Result<[u64; 2], String> {
    let seed = chunk_seed(settings.run_seed, chunk_index);
    let name = chunk_name(settings.run_seed, chunk_index);
    status.chunk = chunk_index;
    let final_path = settings.dir.join(&name);
    let tmp_path = settings.dir.join(format!("{name}.tmp"));
    let header = header(settings, build, chunk_index)?;
    let head = header.encode()?;
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| format!("{}: {e}", tmp_path.display()))?;
    let mut sink = Sink {
        file,
        hasher: Sha256::new(),
        path: tmp_path.clone(),
    };
    sink.put(&head)?;
    let plan = Plan {
        workers: settings.threads.clamp(1, MAX_THREADS),
        ahead: u64::from(settings.ahead),
        games: u64::from(settings.chunk_games),
        poll: settings.poll,
    };
    let share = settings.standard_share;
    let play = |number: u64, tt: &Table| {
        let index = u32::try_from(number).expect("a game number under the chunk's u32 count");
        player(seed, index, share, tt)
    };
    let mut writer = Chunked {
        settings,
        sink: &mut sink,
        kinds: [0; 2],
        plies: 0,
        status,
    };
    let outcome = pool::run(&plan, &play, &mut writer, |e| e)
        .map(|n| u32::try_from(n).expect("no more games than the chunk's u32 count"));
    let (kinds, plies) = (writer.kinds, writer.plies);
    let games = outcome.map_err(|e| format!("{e}; {} is kept for repair", tmp_path.display()))?;
    let trailer = Trailer {
        games,
        plies,
        header_crc: crc32(&head),
    };
    sink.put(&trailer.encode())?;
    let notes = close(
        &mut Disk,
        &settings.dir,
        sink.file,
        &tmp_path,
        &final_path,
        sink.hasher.finish(),
    )?;
    log(&settings.dir, &format!("closed {name} games {games}"))?;
    unconfirmed(&settings.dir, notes)?;
    Ok(kinds)
}

/// Each closed file whose durability is unconfirmed, logged and said on stderr.
fn unconfirmed(dir: &Path, notes: Vec<String>) -> Result<(), String> {
    for note in notes {
        log(dir, &note)?;
        eprintln!("cadence datagen: {note}");
    }
    Ok(())
}

/// The open `.tmp`, hashed as it is written.
struct Sink {
    file: File,
    hasher: Sha256,
    path: PathBuf,
}

impl Sink {
    fn put(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.hasher.update(bytes);
        self.file
            .write_all(bytes)
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

/// A chunk's records in index order; on a control file the handing out stops and every game
/// already handed out is written, so the chunk closes short and whole.
struct Chunked<'a> {
    settings: &'a Settings,
    sink: &'a mut Sink,
    kinds: [u64; 2],
    plies: u64,
    status: &'a mut Status,
}

impl pool::Writer<GameRecord, String> for Chunked<'_> {
    fn write(&mut self, _: u64, record: GameRecord) -> Result<(), String> {
        self.sink.put(&record.encode()?)?;
        self.plies += record.moves.len() as u64;
        self.kinds[usize::from(record.kind)] += 1;
        self.status.games[usize::from(record.kind)] += 1;
        Ok(())
    }

    fn poll(&mut self) -> Result<bool, String> {
        let stop = control(&self.settings.dir)? != Control::Run;
        self.status.maybe_write(&self.settings.dir)?;
        Ok(stop)
    }
}

/// Synced, its sidecar published, then renamed into place, each rename followed by a sync of the
/// directory.
pub(super) fn close(
    steps: &mut dyn Steps,
    dir: &Path,
    file: File,
    tmp: &Path,
    path: &Path,
    digest: [u8; 32],
) -> Result<Vec<String>, String> {
    let failed = |e: io::Error| format!("{}: {e}", tmp.display());
    file.sync_all().map_err(failed)?;
    drop(file);
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let sidecar = dir.join(format!("{name}.sha256"));
    let partial = dir.join(format!("{name}.sha256.partial"));
    let side_failed = |e: io::Error| format!("{}: {e}", sidecar.display());
    let mut side = File::create(&partial).map_err(side_failed)?;
    side.write_all(format!("{}  {name}\n", hex(&digest)).as_bytes())
        .map_err(side_failed)?;
    side.sync_all().map_err(side_failed)?;
    drop(side);
    let sidecar_published = durable::publish(steps, &partial, &sidecar).map_err(side_failed)?;
    let chunk_published = durable::publish(steps, tmp, path).map_err(failed)?;
    Ok(sidecar_published
        .note(&sidecar)
        .into_iter()
        .chain(chunk_published.note(path))
        .collect())
}

fn header(settings: &Settings, build: &Build, chunk_index: u32) -> Result<Header, String> {
    let mut commit = [0_u8; 20];
    for (byte, pair) in commit
        .iter_mut()
        .zip(build.commit_full.as_bytes().chunks(2))
    {
        let text = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        *byte = u8::from_str_radix(text, 16).map_err(|e| e.to_string())?;
    }
    Ok(Header {
        commit,
        version: build.version.clone(),
        target: build.target.clone(),
        features: build.features.clone(),
        nodes: u32::try_from(NODES).map_err(|e| e.to_string())?,
        screen_nodes: u32::try_from(opening::SCREEN_NODES).map_err(|e| e.to_string())?,
        hash_mb: u16::try_from(HASH_MB).map_err(|e| e.to_string())?,
        random_plies: u8::try_from(opening::RANDOM_PLIES).map_err(|e| e.to_string())?,
        window: i16::try_from(opening::WINDOW).map_err(|e| e.to_string())?,
        standard_share: settings.standard_share,
        run_seed: settings.run_seed,
        chunk_index,
        games_planned: settings.chunk_games,
        host: settings.host.clone(),
        start_time: unix_now(),
        net_sha256: build.net_sha256,
        modified: u8::from(build.modified),
        cfg_sha256: sha256(build.cfg_features.as_bytes()),
        stand_pat_fail_soft: u8::from(settings.switches.stand_pat_fail_soft),
        table_margins: u8::from(settings.switches.table_margins),
    })
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use cadence_dataset::durable::{Logged, Step};
    use cadence_dataset::sha256::{hex, sha256};

    use super::close;

    /// A sync that fails after the sidecar's rename or the chunk's leaves both in place, and reports
    /// the one whose durability is unconfirmed.
    #[test]
    fn a_failed_sync_after_either_rename_is_reported_and_leaves_the_chunk_closed() {
        for (n, unsynced) in [(0, "x.cdg.sha256"), (1, "x.cdg")] {
            let dir =
                std::env::temp_dir().join(format!("cadence-close-{n}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch directory");
            let (tmp, path) = (dir.join("x.cdg.tmp"), dir.join("x.cdg"));
            std::fs::write(&tmp, b"chunk").expect("writes");
            let file = File::options().write(true).open(&tmp).expect("opens");
            let closed = close(
                &mut Logged::failing_sync(n),
                &dir,
                file,
                &tmp,
                &path,
                sha256(b"chunk"),
            );
            let mut left: Vec<String> = std::fs::read_dir(&dir)
                .expect("lists")
                .map(|e| {
                    e.expect("an entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            left.sort_unstable();
            let _ = std::fs::remove_dir_all(&dir);
            let notes = closed.expect("closed, with one sync failed");
            assert_eq!(left, ["x.cdg", "x.cdg.sha256"], "sync {n} failing");
            assert_eq!(notes.len(), 1, "{notes:?}");
            assert!(
                notes[0].contains(&format!("{unsynced}: published, durability unconfirmed")),
                "{notes:?}"
            );
        }
    }

    /// The sidecar and then the chunk are each published by a rename, and the directory is synced
    /// after each, so a crash cannot keep a name without its entry or lose one already reported.
    #[test]
    fn a_closed_chunk_and_its_sidecar_each_have_their_directory_synced() {
        let dir = std::env::temp_dir().join(format!("cadence-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let (tmp, path) = (dir.join("x.cdg.tmp"), dir.join("x.cdg"));
        std::fs::write(&tmp, b"chunk").expect("writes");
        let file = File::options().write(true).open(&tmp).expect("opens");
        let digest = sha256(b"chunk");
        let mut logged = Logged::default();
        let closed = close(&mut logged, &dir, file, &tmp, &path, digest);
        let sidecar = std::fs::read_to_string(dir.join("x.cdg.sha256"));
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .expect("lists")
            .map(|e| {
                e.expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        left.sort_unstable();
        let _ = std::fs::remove_dir_all(&dir);
        closed.expect("closes");
        assert_eq!(
            sidecar.expect("a sidecar"),
            format!("{}  x.cdg\n", hex(&digest))
        );
        assert_eq!(left, ["x.cdg", "x.cdg.sha256"]);
        assert_eq!(
            logged.steps,
            [
                Step::Rename(dir.join("x.cdg.sha256")),
                Step::Sync(dir.clone()),
                Step::Rename(path),
                Step::Sync(dir)
            ]
        );
    }
}
