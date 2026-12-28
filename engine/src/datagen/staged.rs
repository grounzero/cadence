// SPDX-License-Identifier: GPL-3.0-or-later

//! Files written beside their destinations and put in place as a set, so that an error undoes the
//! ones already placed. A crash between two renames can still leave only some of them in place.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cadence_dataset::durable::{self, Disk, Steps};

/// The process id and a count make each name new, so that no two stages share one. A file an
/// earlier run left under the same name is refused when the stage is created, and not written over.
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

/// Written under a temporary name and renamed only once it is complete, so that a stage that fails
/// leaves nothing that could be read as whole.
pub(super) struct Staged {
    path: PathBuf,
    temp: PathBuf,
    file: Option<BufWriter<File>>,
    /// While this is false, dropping the stage removes its file.
    published: bool,
}

impl Staged {
    /// Fails where the name is taken, so that a stage can never write over a file already there.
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

    /// The contents must be synced before the rename, or a crash could leave the final name on a
    /// file that is not whole.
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

    /// A file already at the destination is moved aside and not overwritten, and every step is
    /// added to `undo`, so that a later failure can put it back.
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
    /// The file must be closed before it is removed, which some platforms require.
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.published {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

enum Undo {
    /// The file that was there before was moved aside, and goes back over whatever replaced it.
    Restore { aside: PathBuf, path: PathBuf },
    /// There was no file before, so the one published is removed.
    Remove(PathBuf),
}

/// Returns a note for each file whose directory could not be synced after its rename. Such a file
/// stays published.
pub(super) fn publish(stages: Vec<Staged>) -> Result<Vec<String>, String> {
    publish_with(stages, &mut Disk)
}

/// Every file is completed and every destination checked before the first rename, and a rename that
/// fails undoes those before it. Only a crash, or an undo that fails, can leave a part of the set
/// in place.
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

/// The last step is undone first, and a step that fails is named in the error without stopping the
/// rest. Only if none fails may the error say that nothing was published.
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
    use std::io::Write;
    use std::path::Path;

    use super::{Staged, publish, publish_with, stage_name};
    use cadence_dataset::durable::{Logged, Step};

    /// Every rename is made to fail in turn, those that move an earlier file aside included.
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

    /// A directory at a destination must be found before anything is renamed. `Staged::publish`
    /// would otherwise move it aside like an old file and put the new file in its place.
    #[test]
    fn neither_file_is_published_when_one_destination_is_a_directory() {
        let dir = std::env::temp_dir().join(format!("cadence-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let (train, holdout) = (dir.join("train.txt"), dir.join("holdout"));
        std::fs::write(&train, "train 1").expect("writes");
        std::fs::create_dir(&holdout).expect("a directory");
        let stages = vec![staged(&train, "train 2"), staged(&holdout, "holdout 2")];
        let refused = publish(stages);
        let (names, kept) = (listed(&dir), read(&train));
        let _ = std::fs::remove_dir_all(&dir);
        let error = refused.expect_err("published over a directory");
        assert!(error.contains("a directory, not a file"), "{error}");
        assert_eq!(names, ["holdout", "train.txt"]);
        assert_eq!(kept, "train 1", "the first file was published");
    }
}
