// SPDX-License-Identifier: GPL-3.0-or-later

//! Opens the table files for `shakmaty-syzygy` and limits how many are open at once. At the limit,
//! the file read longest ago is closed to make room.

use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::sync::lock;

use shakmaty_syzygy::filesystem::{Filesystem, OsFilesystem, RandomAccessFile, ReadHint};

/// The crate keeps every table it has opened, so it asks to open a path again only when the first
/// try failed. The second try is refused here, because otherwise a bad table would cost a system
/// call at every probe.
pub(super) struct OpenOnce {
    os: OsFilesystem,
    opened: Mutex<BTreeSet<PathBuf>>,
    pub(super) pool: Arc<Pool>,
}

impl OpenOnce {
    pub(super) fn new(open_files: usize) -> OpenOnce {
        OpenOnce {
            os: OsFilesystem::default(),
            opened: Mutex::new(BTreeSet::new()),
            pool: Arc::new(Pool {
                limit: open_files.max(1),
                clock: AtomicU64::new(0),
                slots: Mutex::new(Vec::new()),
            }),
        }
    }
}

impl Filesystem for OpenOnce {
    fn regular_file_size(&self, path: &Path) -> io::Result<u64> {
        self.os.regular_file_size(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        self.os.read_dir(path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn RandomAccessFile>> {
        let first = lock(&self.opened).insert(path.to_path_buf());
        if !first {
            return Err(io::Error::other("failed before, so not opened again"));
        }
        // For tests only: waiting here imitates a drive that is slow to answer.
        #[cfg(feature = "counters")]
        if let Some(ms) = std::env::var("CADENCE_TABLE_OPEN_DELAY_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
        {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        match Pool::add(&self.pool, path) {
            Ok(file) => Ok(Box::new(file)),
            Err(e) => {
                // Having too many files open says nothing about this table, so it may be tried
                // again.
                if too_many_open(&e) {
                    lock(&self.opened).remove(path);
                }
                Err(e)
            }
        }
    }
}

/// Every table file opened so far, with at most `limit` of them open at once. A file closed while a
/// thread is reading it stays open until that read returns.
pub(super) struct Pool {
    limit: usize,
    /// Counts reads, so that the file read longest ago can be found and closed first.
    clock: AtomicU64,
    slots: Mutex<Vec<Arc<Slot>>>,
}

struct Slot {
    path: PathBuf,
    file: Mutex<Option<Arc<File>>>,
    read: AtomicU64,
}

/// The file as the crate holds it. If the pool has closed it, the next read opens it again.
struct Pooled {
    slot: Arc<Slot>,
    pool: Arc<Pool>,
}

impl Pool {
    fn add(pool: &Arc<Pool>, path: &Path) -> io::Result<Pooled> {
        let slot = Arc::new(Slot {
            path: path.to_path_buf(),
            file: Mutex::new(None),
            read: AtomicU64::new(pool.tick()),
        });
        let mut slots = lock(&pool.slots);
        pool.open_in(&slots, &slot)?;
        slots.push(Arc::clone(&slot));
        Ok(Pooled {
            slot,
            pool: Arc::clone(pool),
        })
    }

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn file(&self, slot: &Slot) -> io::Result<Arc<File>> {
        slot.read.store(self.tick(), Ordering::Relaxed);
        if let Some(file) = lock(&slot.file).clone() {
            return Ok(file);
        }
        let slots = lock(&self.slots);
        self.open_in(&slots, slot)
    }

    /// The caller must hold the lock on the pool's `slots`, so that two threads never open one file
    /// twice or go past the limit.
    fn open_in(&self, slots: &[Arc<Slot>], slot: &Slot) -> io::Result<Arc<File>> {
        if let Some(file) = lock(&slot.file).clone() {
            return Ok(file);
        }
        let mut open: Vec<&Arc<Slot>> = slots.iter().filter(|s| lock(&s.file).is_some()).collect();
        oldest_first(&mut open, |s| s.read.load(Ordering::Relaxed));
        for closing in open
            .iter()
            .take((open.len() + 1).saturating_sub(self.limit))
        {
            *lock(&closing.file) = None;
        }
        let file = Arc::new(File::open(&slot.path)?);
        *lock(&slot.file) = Some(Arc::clone(&file));
        Ok(file)
    }

    pub(super) fn held(&self) -> usize {
        lock(&self.slots)
            .iter()
            .filter(|s| lock(&s.file).is_some())
            .count()
    }
}

/// Each file's last read must be read only once here. Another thread can change it while the sort
/// runs, and a sort whose keys change can panic.
fn oldest_first<T>(open: &mut [T], last_read: impl FnMut(&T) -> u64) {
    open.sort_by_cached_key(last_read);
}

impl RandomAccessFile for Pooled {
    fn read_at(&self, buf: &mut [u8], offset: u64, _hint: ReadHint) -> io::Result<usize> {
        let file = self.pool.file(&self.slot)?;
        read_at(&file, buf, offset)
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

/// Whether the error is a limit on open files, which closing a file can clear. On Unix, 23 is the
/// whole system's limit and 24 the process's own.
fn too_many_open(e: &io::Error) -> bool {
    let codes: &[i32] = if cfg!(windows) { &[4] } else { &[23, 24] };
    e.raw_os_error().is_some_and(|code| codes.contains(&code))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;
    use std::sync::{Arc, Mutex};

    use shakmaty_syzygy::filesystem::{RandomAccessFile, ReadHint};

    use super::{Pool, Pooled, oldest_first};

    /// Another thread may read a file while the sort runs, which changes the file's key, so the
    /// sort must read each key only once.
    #[test]
    fn each_open_file_s_last_read_is_read_once_per_sort() {
        let mut open: Vec<u64> = (0..200).rev().collect();
        let mut reads = 0;
        // Every call gives a different answer, as it would if another thread had just read the
        // file.
        oldest_first(&mut open, |&tick| {
            reads += 1;
            if reads % 2 == 0 {
                u64::MAX - tick
            } else {
                tick
            }
        });
        assert_eq!(reads, 200);
        let mut still: Vec<u64> = (0..200).rev().collect();
        oldest_first(&mut still, |&tick| tick);
        assert_eq!(still, (0..200).collect::<Vec<_>>());
    }

    /// There are more files than the pool may hold open, so files are closed and opened again while
    /// other threads read. A sort that reads its keys as it runs can panic here.
    #[test]
    fn threads_reading_past_the_pool_s_limit_read_every_file_and_never_panic() {
        const FILES: usize = 96;
        const LIMIT: usize = 64;
        let dir = std::env::temp_dir().join(format!("cadence-pool-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = Arc::new(Pool {
            limit: LIMIT,
            clock: AtomicU64::new(0),
            slots: Mutex::new(Vec::new()),
        });
        let files: Vec<Pooled> = (0..FILES)
            .map(|i| {
                let path = dir.join(format!("{i}.bin"));
                std::fs::write(&path, [u8::try_from(i).unwrap(); 4]).unwrap();
                Pool::add(&pool, &path).unwrap()
            })
            .collect();
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let files = &files;
                scope.spawn(move || {
                    let mut byte = [0; 1];
                    // Each thread steps through the files by a different stride, so that they read
                    // them in different orders.
                    for n in 0..5_000 {
                        let i = (n * (2 * thread + 1) + thread) % FILES;
                        files[i].read_at(&mut byte, 0, ReadHint::Data).unwrap();
                        assert_eq!(usize::from(byte[0]), i);
                    }
                });
            }
        });
        assert!(pool.held() <= LIMIT, "{} held", pool.held());
        // The files are closed first, because Windows does not delete a file that is still open.
        drop(files);
        drop(pool);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
