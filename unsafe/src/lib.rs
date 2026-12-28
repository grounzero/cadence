// SPDX-License-Identifier: GPL-3.0-or-later

//! The only crate in Cadence that may hold `unsafe` code, which CI refuses anywhere else. Each
//! piece is offered through a safe function with a stated contract, and needs four checks: a safe
//! twin that its tests compare it with, Miri and `AddressSanitizer` runs in CI, a Kani proof of the
//! contract with the twin in place of the instruction, and fuzzing if it takes data, which a
//! prefetch does not.

#![deny(
    clippy::undocumented_unsafe_blocks,
    clippy::multiple_unsafe_ops_per_block
)]

mod huge_pages;
mod output;

pub use huge_pages::{HUGE_PAGE, ask_for_huge_pages, ask_for_huge_pages_twin};
pub use output::{LANES as OUTPUT_LANES, output_dot, output_dot_twin};

/// Asks the processor to bring the cache line where `value` starts closer before it is needed. It
/// does nothing under Kani, under Miri on 64-bit ARM, or on targets other than x86-64 and 64-bit
/// ARM.
///
/// The contract: it reads nothing that a program can observe and writes nothing, so every value
/// stays as it was and every result is the same as the twin's.
#[inline(always)]
pub fn prefetch<T>(value: &T) {
    let p: *const T = value;
    #[cfg(all(target_arch = "x86_64", not(kani)))]
    {
        // SAFETY: PREFETCHT0 is a hint that reads no memory and cannot fault at any address. Its
        // target feature, SSE, is in every x86-64 build.
        unsafe {
            core::arch::x86_64::_mm_prefetch::<{ core::arch::x86_64::_MM_HINT_T0 }>(p.cast());
        }
    }
    #[cfg(all(target_arch = "aarch64", not(any(kani, miri))))]
    {
        // SAFETY: PRFM is a hint that writes no memory, register or flag, and cannot fault at any
        // address. The address comes from a reference, though any address would be safe.
        unsafe {
            core::arch::asm!(
                "prfm pldl1keep, [{p}]",
                p = in(reg) p,
                options(nostack, readonly, preserves_flags),
            );
        }
    }
    #[cfg(any(kani, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    prefetch_twin(value);
    let _ = p;
}

/// The safe twin of [`prefetch`]. It does nothing, because a program must not be able to see that a
/// prefetch did anything.
#[inline(always)]
pub fn prefetch_twin<T>(value: &T) {
    let _ = value;
}

#[cfg(test)]
mod tests {
    use super::{prefetch, prefetch_twin};

    fn both_leave<T: PartialEq + std::fmt::Debug + Clone>(value: &T) {
        let before = value.clone();
        prefetch(value);
        assert_eq!(*value, before);
        prefetch_twin(value);
        assert_eq!(*value, before);
    }

    #[test]
    fn a_prefetch_of_a_stack_value_leaves_it_alone() {
        both_leave(&0x0123_4567_89ab_cdef_u64);
        both_leave(&[7_u8; 3]);
        both_leave(&());
    }

    /// Tries both ends of a heap block, then a byte at every offset within a cache line, so that
    /// half of the addresses are odd and not aligned for anything wider.
    #[test]
    fn a_prefetch_inside_a_heap_block_leaves_it_alone() {
        let block: Vec<u64> = (0..4096_u64)
            .map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15))
            .collect();
        both_leave(&block[0]);
        both_leave(&block[block.len() - 1]);
        let bytes: Vec<u8> = (0..=255).collect();
        for byte in &bytes {
            both_leave(byte);
        }
        assert_eq!(bytes, (0..=255).collect::<Vec<u8>>());
    }

    /// The value is wider than a cache line, and the prefetch is given only the address of its
    /// start.
    #[test]
    fn a_prefetch_of_a_wide_value_leaves_it_alone() {
        let wide: Box<[u64; 64]> = Box::new(std::array::from_fn(|i| i as u64));
        both_leave(&*wide);
    }

    /// The block is freed after its prefetch, and it is Miri and `AddressSanitizer` that check
    /// nothing still uses it.
    #[test]
    fn a_prefetch_holds_nothing_past_its_return() {
        let boxed = Box::new(5_u32);
        prefetch(&*boxed);
        let moved = *boxed;
        drop(boxed);
        assert_eq!(moved, 5);
    }
}

#[cfg(kani)]
mod proofs {
    use super::prefetch;

    /// Proves the contract: a value of any content, at any alignment its type allows, is unchanged
    /// by a prefetch, and the address the prefetch is given is that value's own.
    #[kani::proof]
    fn a_prefetch_changes_no_value() {
        let words: [u64; 4] = kani::any();
        let before = words;
        prefetch(&words);
        assert!(words == before);
        let bytes: [u8; 9] = kani::any();
        let at: usize = kani::any();
        kani::assume(at < bytes.len());
        let byte = &bytes[at];
        assert!(core::ptr::eq(byte, bytes.as_ptr().wrapping_add(at)));
        prefetch(byte);
        assert!(bytes[at] == *byte);
    }
}
