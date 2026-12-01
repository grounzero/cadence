// SPDX-License-Identifier: GPL-3.0-or-later

//! What the machine can give a table, read where the system says it: on Linux, `/proc/meminfo`.

/// How many times the free memory a request may be before it is refused. Past it, zeroing the new
/// table would be paid in swap or ended by the system.
const REFUSED_BEYOND: u64 = 2;

/// `MemAvailable` in mebibytes, or `None` where the text names none, as an old kernel's does.
#[must_use]
pub fn available_mb(meminfo: &str) -> Option<u64> {
    let rest = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kib: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib / 1024)
}

/// Whether `asked` mebibytes are too many for a machine with `free` of them.
#[must_use]
pub fn too_large(asked: usize, free: u64) -> bool {
    u64::try_from(asked).unwrap_or(u64::MAX) > free.saturating_mul(REFUSED_BEYOND)
}

/// `None` off Linux and wherever the file cannot be read, where the allocation's own refusal
/// stands.
#[must_use]
pub fn free_mb() -> Option<u64> {
    if cfg!(target_os = "linux") {
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        available_mb(&meminfo)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{available_mb, too_large};

    const MEMINFO: &str = "MemTotal:       16393932 kB\nMemFree:          412345 kB\n\
                           MemAvailable:   12345678 kB\nBuffers:          123456 kB\n";

    #[test]
    fn the_available_line_is_read_in_mebibytes() {
        assert_eq!(available_mb(MEMINFO), Some(12_345_678 / 1024));
        assert_eq!(available_mb("MemAvailable:          0 kB\n"), Some(0));
    }

    #[test]
    fn a_text_without_the_line_or_with_another_shape_gives_nothing() {
        for text in [
            "",
            "MemTotal:       16393932 kB\nMemFree:          412345 kB\n",
            "MemAvailable:   lots kB\n",
            "MemAvailable:   12345678\n",
            "MemAvailable:   -5 kB\n",
            "  MemAvailable:   12345678 kB\n",
        ] {
            assert_eq!(available_mb(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_request_is_too_large_past_twice_what_is_free() {
        assert!(!too_large(2_000, 1_000));
        assert!(too_large(2_001, 1_000));
        assert!(!too_large(0, 0));
        assert!(too_large(1, 0));
        assert!(!too_large(usize::MAX, u64::MAX));
    }
}
