// SPDX-License-Identifier: GPL-3.0-or-later

//! The bounded pool of open table files the tables read through, each file closed oldest-read first
//! when the limit is reached.

use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::sync::lock;

use shakmaty_syzygy::filesystem::{Filesystem, OsFilesystem, RandomAccessFile, ReadHint};

/// The crate keeps every table it opens for as long as the set lives, so a second open of a path
/// follows a failure: refused here, so a failed table costs one system call and not one per probe.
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
        // Test builds only: a first open held this long stands in for a stalled drive.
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
                // Too many files open says nothing about the table, so it is tried again.
                if too_many_open(&e) {
                    lock(&self.opened).remove(path);
                }
                Err(e)
            }
        }
    }
}

/// Every table file a set has opened, at most `limit` of them held open at once; a thread
/// mid-read keeps a closed file open until its read returns.
pub(super) struct Pool {
    limit: usize,
    /// Counts reads, so the file read longest ago is the one closed.
    clock: AtomicU64,
    slots: Mutex<Vec<Arc<Slot>>>,
}

struct Slot {
    path: PathBuf,
    file: Mutex<Option<Arc<File>>>,
    read: AtomicU64,
}

/// A table file as the crate holds it, opened again when read after the pool closed it.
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

    /// Under the lock on `slots`, so two threads never open one file twice or close past the limit.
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

/// Puts the open files read longest ago first, reading each one's last read once. Another thread
/// stamps a read without the lock on `slots`, and a key that moves mid-sort breaks the total order.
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

/// The process's or the system's limit on open files, which closing a file can cure.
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

    /// A file read on another thread mid-sort changes its key, so each key is read once per sort
    /// and the sort never sees two answers for one file.
    #[test]
    fn each_open_file_s_last_read_is_read_once_per_sort() {
        let mut open: Vec<u64> = (0..200).rev().collect();
        let mut reads = 0;
        // Every read of a key moves it, as a read stamped meanwhile does.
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

    /// Eight threads read 96 files through a pool that holds 64, so files close and reopen while
    /// other threads stamp their reads. A sort on keys read as it ran panicked here.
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
                    // An odd stride per thread, so each thread cycles through every file.
                    for n in 0..5_000 {
                        let i = (n * (2 * thread + 1) + thread) % FILES;
                        files[i].read_at(&mut byte, 0, ReadHint::Data).unwrap();
                        assert_eq!(usize::from(byte[0]), i);
                    }
                });
            }
        });
        assert!(pool.held() <= LIMIT, "{} held", pool.held());
        // Closed first, since Windows deletes no file that is still open.
        drop(files);
        drop(pool);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
