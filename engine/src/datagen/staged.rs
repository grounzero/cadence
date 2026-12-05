// SPDX-License-Identifier: GPL-3.0-or-later

//! Files written beside their targets and published together or not at all.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cadence_dataset::durable::{self, Disk, Steps};

/// Refused before anything is created: an output or a stage that is the input, or another output
/// or stage, would be written or published over it.
pub(super) fn distinct(paths: &[&Path]) -> Result<(), String> {
    let resolved = paths
        .iter()
        .map(|&p| resolve(p))
        .collect::<Result<Vec<_>, _>>()?;
    for (i, a) in resolved.iter().enumerate() {
        if let Some(j) = resolved[i + 1..].iter().position(|b| same_file(a, b)) {
            return Err(format!(
                "{} and {} name one file",
                paths[i].display(),
                paths[i + 1 + j].display()
            ));
        }
    }
    Ok(())
}

/// Where `path` is or would be: itself resolved where it exists, else its directory resolved and
/// its name added, so two spellings of one file resolve alike.
fn resolve(path: &Path) -> Result<PathBuf, String> {
    let failed = |e: io::Error| format!("{}: {e}", path.display());
    if path.exists() {
        return std::fs::canonicalize(path).map_err(failed);
    }
    let name = path
        .file_name()
        .ok_or_else(|| format!("{}: not a file name", path.display()))?;
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    Ok(std::fs::canonicalize(dir).map_err(failed)?.join(name))
}

/// Spellings differing only in case are one file where the file system ignores case, as macOS and
/// Windows do by default.
fn same_file(a: &Path, b: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    } else {
        a == b
    }
}

/// Beside `path`, named by this process and a count, so no two stages share a name and an earlier
/// run's leftover is refused by the creation rather than written over.
pub(super) fn stage_name(path: &Path) -> Result<PathBuf, String> {
    beside(path, "partial")
}

fn beside(path: &Path, kind: &str) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| format!("{}: not a file name", path.display()))?;
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut temp = name.to_os_string();
    temp.push(format!(".{}.{n}.{kind}", std::process::id()));
    Ok(path.with_file_name(temp))
}

/// A file written under a temporary name beside its own and renamed to it only once complete, so
/// a stage that fails leaves nothing a later one could read as whole.
pub(super) struct Staged {
    path: PathBuf,
    temp: PathBuf,
    file: Option<BufWriter<File>>,
    /// Until it is, dropping the stage removes its file, written out or not.
    published: bool,
}

impl Staged {
    /// Created new, so a stage can never be a file already there.
    pub(super) fn create(path: &Path, temp: PathBuf) -> Result<Staged, String> {
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| format!("{}: {e}", temp.display()))?;
        Ok(Staged {
            path: path.to_path_buf(),
            temp,
            file: Some(BufWriter::new(file)),
            published: false,
        })
    }

    /// Written out, synced and closed, so its contents are durable before its name is published.
    fn close(&mut self) -> Result<(), String> {
        if let Some(file) = self.file.take() {
            let file = file
                .into_inner()
                .map_err(|e| format!("{}: {}", self.temp.display(), e.error()))?;
            file.sync_all()
                .map_err(|e| format!("{}: {e}", self.temp.display()))?;
        }
        Ok(())
    }

    /// A file already at the destination is moved aside first, and every step is recorded so a
    /// later failure can undo it.
    fn publish(
        &mut self,
        steps: &mut dyn Steps,
        undo: &mut Vec<Undo>,
    ) -> Result<Option<String>, String> {
        let failed = |e: io::Error| format!("{}: {e}", self.path.display());
        if self.path.symlink_metadata().is_err() {
            let published = durable::publish(steps, &self.temp, &self.path).map_err(failed)?;
            self.published = true;
            undo.push(Undo::Remove(self.path.clone()));
            return Ok(published.note(&self.path));
        }
        let aside = beside(&self.path, "previous")?;
        if aside.symlink_metadata().is_ok() {
            return Err(format!("{}: already there", aside.display()));
        }
        steps.rename(&self.path, &aside).map_err(failed)?;
        undo.push(Undo::Restore {
            aside,
            path: self.path.clone(),
        });
        let published = durable::publish(steps, &self.temp, &self.path).map_err(failed)?;
        self.published = true;
        Ok(published.note(&self.path))
    }

    fn open(&mut self) -> io::Result<&mut BufWriter<File>> {
        self.file
            .as_mut()
            .ok_or_else(|| io::Error::other("written after it was finished"))
    }
}

impl Write for Staged {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.open()?.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.open()?.flush()
    }
}

impl Drop for Staged {
    /// The file is closed before it is removed, which some platforms require.
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.published {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// What puts one step of a publish back.
enum Undo {
    /// The destination's earlier file, moved aside, returns over whatever replaced it.
    Restore { aside: PathBuf, path: PathBuf },
    /// The destination had no file, so the one published there is removed.
    Remove(PathBuf),
}

/// Each file whose directory sync failed after its rename, reported and left published.
pub(super) fn publish(stages: Vec<Staged>) -> Result<Vec<String>, String> {
    publish_with(stages, &mut Disk)
}

/// Every stage is written out and every destination checked before any is renamed, and a rename
/// that fails undoes those before it, so the set is published whole or not at all.
fn publish_with(mut stages: Vec<Staged>, steps: &mut dyn Steps) -> Result<Vec<String>, String> {
    for stage in &mut stages {
        stage
            .close()
            .map_err(|e| format!("{e}; nothing was published"))?;
    }
    if let Some(stage) = stages.iter().find(|stage| stage.path.is_dir()) {
        return Err(format!(
            "{}: a directory, not a file; nothing was published",
            stage.path.display()
        ));
    }
    let (mut undo, mut notes) = (Vec::new(), Vec::new());
    for stage in &mut stages {
        match stage.publish(steps, &mut undo) {
            Ok(note) => notes.extend(note),
            Err(e) => return Err(roll_back(undo, steps, e)),
        }
    }
    for step in undo {
        if let Undo::Restore { aside, .. } = step {
            let _ = std::fs::remove_file(aside);
        }
    }
    Ok(notes)
}

/// Last step first, each tried whatever became of the one before, and any that fails named after
/// `error`; only a roll back with none failing says nothing was published.
fn roll_back(undo: Vec<Undo>, steps: &mut dyn Steps, mut error: String) -> String {
    let mut whole = true;
    for step in undo.into_iter().rev() {
        match step {
            Undo::Restore { aside, path } => {
                if let Err(e) = steps.rename(&aside, &path) {
                    let kept = format!("; {} kept as {}: {e}", path.display(), aside.display());
                    error.push_str(&kept);
                    whole = false;
                }
            }
            Undo::Remove(path) => {
                if let Err(e) = std::fs::remove_file(&path) {
                    let _ = write!(error, "; {} not removed: {e}", path.display());
                    whole = false;
                }
            }
        }
    }
    if whole {
        error.push_str("; nothing was published");
    }
    error
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::path::Path;

    use super::{Staged, publish_with, stage_name};
    use crate::datagen::command::extract_to;
    use crate::datagen::generate;
    use cadence_dataset::durable::{Logged, Step};

    /// The pair is published whole or not at all: a rename that fails, whichever it is, leaves both
    /// destinations as they were and nothing beside them.
    #[test]
    fn a_failed_rename_leaves_the_original_pair_untouched() {
        let dir = std::env::temp_dir();
        let dir = dir.join(format!("cadence-pair-{}", std::process::id()));
        let train = dir.join("train.txt");
        let holdout = dir.join("holdout.txt");
        let mut failed = 0;
        for fail_at in 0.. {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch directory");
            std::fs::write(&train, "train 1").expect("writes");
            std::fs::write(&holdout, "holdout 1").expect("writes");
            let stages = vec![staged(&train, "train 2"), staged(&holdout, "holdout 2")];
            let published = publish_with(stages, &mut Logged::failing_at(fail_at)).is_ok();
            assert_eq!(
                listed(&dir),
                ["holdout.txt", "train.txt"],
                "call {fail_at} failing"
            );
            let pair = [read(&train), read(&holdout)];
            if published {
                assert_eq!(pair, ["train 2", "holdout 2"]);
                break;
            }
            failed += 1;
            assert_eq!(pair, ["train 1", "holdout 1"], "call {fail_at} failing");
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failed >= 2, "the second rename was never made to fail");
    }

    /// A directory sync that fails after a rename leaves that file published and says so, and the
    /// rest of the set is still published: nothing is rolled back.
    #[test]
    fn a_failed_sync_after_a_rename_is_reported_and_rolls_nothing_back() {
        let dir =
            std::env::temp_dir().join(format!("cadence-unsynced-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let (train, holdout) = (dir.join("train.txt"), dir.join("holdout.txt"));
        let stages = vec![staged(&train, "train"), staged(&holdout, "holdout")];
        let published = publish_with(stages, &mut Logged::failing_sync(0));
        let pair = [read(&train), read(&holdout)];
        let _ = std::fs::remove_dir_all(&dir);
        let notes = published.expect("published, with one sync failed");
        assert_eq!(pair, ["train", "holdout"]);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("train.txt: published, durability unconfirmed"),
            "{notes:?}"
        );
    }

    /// Each file's name is synced in its directory right after the rename that publishes it.
    #[test]
    fn each_published_file_has_its_directory_synced_after_its_rename() {
        let dir = std::env::temp_dir().join(format!("cadence-synced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let (train, holdout) = (dir.join("train.txt"), dir.join("holdout.txt"));
        let stages = vec![staged(&train, "train"), staged(&holdout, "holdout")];
        let mut logged = Logged::default();
        let published = publish_with(stages, &mut logged);
        let _ = std::fs::remove_dir_all(&dir);
        published.expect("publishes");
        assert_eq!(
            logged.steps,
            [
                Step::Rename(train),
                Step::Sync(dir.clone()),
                Step::Rename(holdout),
                Step::Sync(dir)
            ]
        );
    }

    fn staged(path: &Path, text: &str) -> Staged {
        let name = stage_name(path).expect("a stage name");
        let mut stage = Staged::create(path, name).expect("a stage");
        stage.write_all(text.as_bytes()).expect("writes");
        stage
    }

    fn listed(dir: &Path) -> Vec<String> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(dir).expect("lists") {
            let name = entry.expect("an entry").file_name();
            names.push(name.to_string_lossy().into_owned());
        }
        names.sort();
        names
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).expect("reads")
    }

    /// The report is written before anything is published, so a report that fails leaves neither
    /// output nor a stage.
    #[test]
    fn a_report_that_cannot_be_written_publishes_nothing() {
        let dir = std::env::temp_dir().join(format!("cadence-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let games = dir.join("games.txt");
        let mut text = Vec::new();
        generate(9, 2, 1, &mut text, &mut |_| {}).expect("a run into memory");
        std::fs::write(&games, text).expect("writes");
        let (train, held) = (dir.join("train.txt"), dir.join("held.txt"));
        let refused = extract_to(&games, &train, &held, 10, &mut Closed);
        let left = listed(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            refused.is_err(),
            "a report nobody could read was taken as written"
        );
        assert_eq!(left, ["games.txt"]);
    }

    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
    }
}
