// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Write;

/// Every line is flushed at once, because a GUI that has sent `isready` waits until it sees
/// `readyok`, and an answer left in a buffer would hang it.
pub(crate) fn say(line: std::fmt::Arguments<'_>) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}
