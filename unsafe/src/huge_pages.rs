// SPDX-License-Identifier: GPL-3.0-or-later

//! Asking Linux to hold a large block of memory in huge pages. The processor remembers where only
//! so many pages are, and with pages 512 times the size it has to look one up far less often.

use core::mem::MaybeUninit;

/// The size of a huge page on x86-64, and on 64-bit ARM where the ordinary page is 4 KiB. Where the
/// size is another one the request does no good and no harm.
#[cfg(any(kani, test, target_os = "linux"))]
const HUGE_PAGE: usize = 2 << 20;

/// Asks Linux to use huge pages for the part of `memory` that whole ones fit in. Ask before the
/// memory is first written, because that is when the kernel chooses a page's size.
///
/// The contract: no byte of `memory` changes, and if the kernel refuses, or the target is not
/// Linux, nothing happens at all, as in the twin. Whether it was granted is not reported, because
/// the memory is used in the same way in either case.
pub fn ask_for_huge_pages<T>(memory: &mut [MaybeUninit<T>]) {
    #[cfg(all(target_os = "linux", not(any(kani, miri))))]
    {
        let bytes = size_of_val(memory);
        let start: *mut u8 = memory.as_mut_ptr().cast();
        let (skipped, len) = whole_pages(start.addr(), bytes);
        if len > 0 {
            advise(start.wrapping_add(skipped), len);
        }
    }
    #[cfg(any(kani, miri, not(target_os = "linux")))]
    ask_for_huge_pages_twin(memory);
}

/// The safe twin of [`ask_for_huge_pages`]. It does nothing, because a program must find the same
/// memory whether or not it asked.
pub fn ask_for_huge_pages_twin<T>(memory: &mut [MaybeUninit<T>]) {
    let _ = memory;
}

/// Gives how many bytes to skip from `start` to the first huge page boundary, and the length of the
/// whole pages after it. Everything it gives lies inside the block, which is what makes the call in
/// `advise` safe.
#[cfg(any(kani, test, target_os = "linux"))]
fn whole_pages(start: usize, bytes: usize) -> (usize, usize) {
    let skipped = start.wrapping_neg() % HUGE_PAGE;
    let rest = bytes.saturating_sub(skipped);
    (skipped, rest - rest % HUGE_PAGE)
}

/// Declared here and not taken from a crate, because the standard library already links the C
/// library that holds it.
#[cfg(all(target_os = "linux", not(any(kani, miri))))]
fn advise(start: *mut u8, len: usize) {
    use core::ffi::{c_int, c_void};
    const MADV_HUGEPAGE: c_int = 14;
    unsafe extern "C" {
        fn madvise(start: *mut c_void, len: usize, advice: c_int) -> c_int;
    }
    // SAFETY: this advice changes only the size of the pages behind the range and never what they
    // hold. The range is whole pages inside a block that the caller holds alone, which is what
    // `whole_pages` is proved to give, and the kernel answers any other range with an error.
    let _ = unsafe { madvise(start.cast(), len, MADV_HUGEPAGE) };
}

#[cfg(test)]
mod tests {
    use core::mem::MaybeUninit;

    use super::{HUGE_PAGE, ask_for_huge_pages, ask_for_huge_pages_twin, whole_pages};

    #[test]
    fn only_whole_huge_pages_inside_the_block_are_asked_for() {
        assert_eq!(whole_pages(0, HUGE_PAGE), (0, HUGE_PAGE));
        assert_eq!(
            whole_pages(HUGE_PAGE, 3 * HUGE_PAGE - 1),
            (0, 2 * HUGE_PAGE)
        );
        assert_eq!(whole_pages(64, 2 * HUGE_PAGE), (HUGE_PAGE - 64, HUGE_PAGE));
        assert_eq!(whole_pages(64, HUGE_PAGE).1, 0);
        assert_eq!(whole_pages(HUGE_PAGE - 1, 0).1, 0);
        assert_eq!(whole_pages(usize::MAX, usize::MAX).0, 1);
    }

    /// Writes some bytes, asks, and reads them back, for a block with room for huge pages and for
    /// two that have none.
    #[test]
    fn asking_changes_nothing_that_was_written() {
        // Miri runs the twin and reads slowly, so it gets a small block in place of the large one.
        let large = if cfg!(miri) { 4096 } else { 2 * HUGE_PAGE };
        for bytes in [0, 100, large] {
            for ask in [ask_for_huge_pages, ask_for_huge_pages_twin] {
                let mut block = vec![MaybeUninit::new(0_u8); bytes];
                for (at, byte) in (0_u8..=255).cycle().zip(&mut block).step_by(997) {
                    byte.write(at);
                }
                let before = block.clone();
                ask(&mut block);
                assert_eq!(read(&block), read(&before));
            }
        }
    }

    fn read(block: &[MaybeUninit<u8>]) -> Vec<u8> {
        let value = |byte: &MaybeUninit<u8>| {
            // SAFETY: the test gives every byte a value when it makes the block, and only ever
            // writes other values over them.
            unsafe { byte.assume_init() }
        };
        block.iter().map(value).collect()
    }

    /// The kernel lists the memory that asked with the flag `hg`, so a call that it turned away
    /// would show here and nowhere else. A kernel built without huge pages has no such directory.
    #[cfg(all(target_os = "linux", not(miri)))]
    #[test]
    fn linux_marks_the_memory_that_asked_and_no_other() {
        if !std::path::Path::new("/sys/kernel/mm/transparent_hugepage").exists() {
            return;
        }
        let mut asked: Vec<u8> = Vec::with_capacity(4 * HUGE_PAGE);
        let mut left: Vec<u8> = Vec::with_capacity(4 * HUGE_PAGE);
        ask_for_huge_pages(asked.spare_capacity_mut());
        ask_for_huge_pages_twin(left.spare_capacity_mut());
        let middle = |block: &Vec<u8>| block.as_ptr().addr() + 2 * HUGE_PAGE;
        assert!(marked(middle(&asked)), "the block that asked");
        assert!(!marked(middle(&left)), "the block that did not");
    }

    /// Finds the mapping that holds `address` in the kernel's own listing and reads its flags.
    #[cfg(all(target_os = "linux", not(miri)))]
    fn marked(address: usize) -> bool {
        let listing = std::fs::read_to_string("/proc/self/smaps").expect("the kernel's listing");
        let mut inside = false;
        for line in listing.lines() {
            let first = line.split(' ').next().unwrap_or_default();
            let hex = |s| usize::from_str_radix(s, 16).ok();
            if let Some((from, to)) = first.split_once('-').and_then(|(a, b)| hex(a).zip(hex(b))) {
                inside = (from..to).contains(&address);
            } else if inside && first == "VmFlags:" {
                return line.split(' ').any(|flag| flag == "hg");
            }
        }
        panic!("no mapping holds the block");
    }
}

#[cfg(kani)]
mod proofs {
    use super::{HUGE_PAGE, whole_pages};

    /// Proves that the call is given only whole huge pages that lie inside the block, wherever the
    /// block starts and however long it is, and that it leaves out no page that would have fitted.
    #[kani::proof]
    fn the_pages_asked_for_lie_inside_the_block() {
        let start: usize = kani::any();
        let bytes: usize = kani::any();
        kani::assume(start.checked_add(bytes).is_some());
        let (skipped, len) = whole_pages(start, bytes);
        assert!(len % HUGE_PAGE == 0);
        assert!(skipped < HUGE_PAGE);
        if len > 0 {
            assert!(skipped + len <= bytes);
            assert!((start + skipped) % HUGE_PAGE == 0);
            assert!(bytes - skipped - len < HUGE_PAGE);
        }
    }
}
