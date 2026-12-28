// SPDX-License-Identifier: GPL-3.0-or-later

//! Publishes a finished file by renaming it into place and then syncing its directory. Syncing the
//! file alone would make its contents safe from a crash, but not its new name.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// What a tool must list as not examined on a system where the directory sync is skipped.
pub const UNSYNCED: Option<&str> = if cfg!(unix) {
    None
} else {
    Some(
        "each published name's durability after a crash (Windows cannot open a directory to sync it)",
    )
};

/// The two steps of publishing a file, so that a test can record their order or make one fail.
pub trait Steps {
    /// # Errors
    ///
    /// If the rename fails.
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()>;

    /// # Errors
    ///
    /// If the directory cannot be opened or synced.
    fn sync_dir(&mut self, dir: &Path) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Disk;

impl Steps for Disk {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn sync_dir(&mut self, dir: &Path) -> io::Result<()> {
        sync_dir(dir)
    }
}

/// # Errors
///
/// On Unix, if the directory cannot be opened or synced.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(dir)?.sync_all()
    } else {
        // Windows cannot open a directory to sync it, so the sync is skipped and `UNSYNCED` tells
        // the tools to say so.
        Ok(())
    }
}

/// The file is in place in both cases. `Durable` means that no sync failed, which does not make the
/// name safe from a crash on a system where [`UNSYNCED`] is set.
#[derive(Debug)]
pub enum Published {
    Durable,
    /// The directory sync failed after the rename was made. The rename is left as it is.
    Unconfirmed {
        dir: PathBuf,
        error: io::Error,
    },
}

impl Published {
    /// What a tool should report for `path` when the directory sync failed.
    #[must_use]
    pub fn note(&self, path: &Path) -> Option<String> {
        match self {
            Published::Durable => None,
            Published::Unconfirmed { dir, error } => Some(format!(
                "{}: published, durability unconfirmed ({}: {error})",
                path.display(),
                dir.display()
            )),
        }
    }
}

/// The sync must come after the rename, because the new name is what it makes safe. If the sync
/// fails the file stays published, and the result says so.
///
/// # Errors
///
/// If the rename fails, and then nothing is published.
pub fn publish(steps: &mut dyn Steps, from: &Path, to: &Path) -> io::Result<Published> {
    steps.rename(from, to)?;
    let dir = parent(to);
    Ok(match steps.sync_dir(dir) {
        Ok(()) => Published::Durable,
        Err(error) => Published::Unconfirmed {
            dir: dir.to_path_buf(),
            error,
        },
    })
}

/// Gives `.` for a bare file name, where [`Path::parent`] gives an empty path.
#[must_use]
pub fn parent(path: &Path) -> &Path {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}

/// A step that was taken, with the name a rename gave the file or the directory that was synced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Rename(PathBuf),
    Sync(PathBuf),
}

/// For tests: takes each step for real, records it, and can make a chosen one fail.
#[derive(Debug, Default)]
pub struct Logged {
    pub steps: Vec<Step>,
    fail_rename: Option<usize>,
    renames: usize,
    fail_sync: Option<usize>,
    syncs: usize,
}

impl Logged {
    /// Rename number `n`, counted from 0, fails and is not made.
    #[must_use]
    pub fn failing_at(n: usize) -> Logged {
        Logged {
            fail_rename: Some(n),
            ..Logged::default()
        }
    }

    /// Directory sync number `n`, counted from 0, fails and is not recorded.
    #[must_use]
    pub fn failing_sync(n: usize) -> Logged {
        Logged {
            fail_sync: Some(n),
            ..Logged::default()
        }
    }
}

impl Steps for Logged {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let n = self.renames;
        self.renames += 1;
        if self.fail_rename == Some(n) {
            return Err(io::Error::other("injected"));
        }
        std::fs::rename(from, to)?;
        self.steps.push(Step::Rename(to.to_path_buf()));
        Ok(())
    }

    fn sync_dir(&mut self, dir: &Path) -> io::Result<()> {
        let n = self.syncs;
        self.syncs += 1;
        if self.fail_sync == Some(n) {
            return Err(io::Error::other("injected sync failure"));
        }
        sync_dir(dir)?;
        self.steps.push(Step::Sync(dir.to_path_buf()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Logged, Step, UNSYNCED, parent, publish, sync_dir};
    use std::path::Path;

    #[test]
    fn a_publish_syncs_the_directory_after_its_rename() {
        let dir = std::env::temp_dir().join(format!("cadence-durable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let (from, to) = (dir.join("a.partial"), dir.join("a"));
        std::fs::write(&from, "a").expect("writes");
        let mut logged = Logged::default();
        let published = publish(&mut logged, &from, &to);
        let landed = std::fs::read_to_string(&to);
        let _ = std::fs::remove_dir_all(&dir);
        published.expect("publishes");
        assert_eq!(landed.expect("lands"), "a");
        assert_eq!(logged.steps, [Step::Rename(to), Step::Sync(dir)]);
    }

    #[test]
    fn a_sync_that_fails_after_the_rename_leaves_the_file_published_and_says_so() {
        let dir = std::env::temp_dir().join(format!("cadence-unsynced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let (from, to) = (dir.join("a.partial"), dir.join("a"));
        std::fs::write(&from, "a").expect("writes");
        let mut logged = Logged::failing_sync(0);
        let published = publish(&mut logged, &from, &to);
        let landed = std::fs::read_to_string(&to);
        let _ = std::fs::remove_dir_all(&dir);
        let note = published
            .expect("the rename was made")
            .note(&to)
            .expect("the failed sync is reported");
        assert!(note.contains("published, durability unconfirmed"), "{note}");
        assert_eq!(landed.expect("lands"), "a");
        assert_eq!(logged.steps, [Step::Rename(to)]);
    }

    /// Unix opens the directory to sync it, so a missing one is an error there. Elsewhere nothing
    /// is opened, so there is no error and `UNSYNCED` must say so.
    #[test]
    fn the_directory_is_opened_on_unix_and_the_skip_said_elsewhere() {
        let missing = std::env::temp_dir().join(format!("cadence-no-dir-{}", std::process::id()));
        assert_eq!(sync_dir(&missing).is_err(), cfg!(unix));
        assert_eq!(UNSYNCED.is_some(), cfg!(not(unix)));
        assert_eq!(parent(Path::new("a")), Path::new("."));
    }
}
