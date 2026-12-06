// SPDX-License-Identifier: GPL-3.0-or-later

//! The one crate of Cadence's own that may hold `unsafe` code, only for primitives offered through
//! safe functions, each with a stated contract, a safe twin its tests compare it with, Miri and
//! `AddressSanitizer` runs in CI, and a Kani proof of its contract with the instruction stubbed. CI
//! refuses `unsafe` anywhere else in the tree, and a prefetch, which takes no data, has no fuzzing.

#![deny(
    clippy::undocumented_unsafe_blocks,
    clippy::multiple_unsafe_ops_per_block
)]

/// Asks the processor to bring the cache line holding `value` towards the core; on other targets
/// than x86-64 and 64-bit ARM, and under Kani, it is [`prefetch_twin`].
///
/// The contract: it reads nothing a program can observe and writes nothing, so every value is as
/// it was and every result is the twin's.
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

/// The bits of `value` that `mask` selects, packed into the low end in order; without BMI2 it is
/// [`pext_twin`].
#[inline(always)]
#[must_use]
pub fn pext(value: u64, mask: u64) -> u64 {
    #[cfg(all(target_arch = "x86_64", target_feature = "bmi2"))]
    {
        // SAFETY: PEXT reads two registers and writes one, and the build this is compiled into
        // has its target feature, BMI2, on for every function.
        #[allow(unused_unsafe)]
        unsafe {
            core::arch::x86_64::_pext_u64(value, mask)
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "bmi2")))]
    pext_twin(value, mask)
}

/// The safe twin of [`pext`]: one bit of the mask at a time.
#[must_use]
pub const fn pext_twin(value: u64, mut mask: u64) -> u64 {
    let (mut out, mut bit) = (0u64, 1u64);
    while mask != 0 {
        if value & mask & mask.wrapping_neg() != 0 {
            out |= bit;
        }
        bit <<= 1;
        mask &= mask - 1;
    }
    out
}

/// The safe twin of [`prefetch`]: it does nothing, all a prefetch may be seen to do.
#[inline(always)]
pub fn prefetch_twin<T>(value: &T) {
    let _ = value;
}

#[cfg(test)]
mod tests {
    use super::{prefetch, prefetch_twin};

    /// Both, on the same reference, leave the value as it was.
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

    /// The first and last elements of a heap block, and a byte at every offset of a cache line, so
    /// the addresses are unaligned for anything wider and straddle a line's end.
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

    /// A value of a type wider than a cache line, whose reference names only its start.
    #[test]
    fn a_prefetch_of_a_wide_value_leaves_it_alone() {
        let wide: Box<[u64; 64]> = Box::new(std::array::from_fn(|i| i as u64));
        both_leave(&*wide);
    }

    /// A block freed after its prefetch frees cleanly, which Miri and `AddressSanitizer` check.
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

    /// The contract: a value of any content, at any alignment its type allows, is unchanged by a
    /// prefetch, and the address it is given is that value's own.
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
