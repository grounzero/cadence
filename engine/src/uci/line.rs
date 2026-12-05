// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading one input line, with a line too long to hold discarded unread past its start.

use std::io::BufRead;

/// Longer lines are discarded unread, so a sender cannot grow the engine's memory without bound.
/// The newline is not counted.
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// What a discarded line keeps of its start, enough for a byte-order mark and the command's name.
pub const DISCARDED_HEAD_BYTES: usize = 32;

/// What [`read_line`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// In the buffer, with its newline where it had one.
    Read,
    /// Past the cap, and read to its newline or the end of input with only its first
    /// `DISCARDED_HEAD_BYTES` after any leading blanks, or the cap where that is fewer, kept.
    TooLong,
    End,
}

/// One line into `line`, of which no more than `cap` bytes are ever kept.
///
/// # Errors
///
/// A read that fails, other than one interrupted, which is retried.
pub fn read_line(
    input: &mut impl BufRead,
    line: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Line> {
    line.clear();
    let (mut read, mut over) = (false, false);
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(match (read, over) {
                (false, _) => Line::End,
                (true, false) => Line::Read,
                (true, true) => Line::TooLong,
            });
        }
        read = true;
        let newline = chunk.iter().position(|&b| b == b'\n');
        let used = newline.map_or(chunk.len(), |i| i + 1);
        let head = DISCARDED_HEAD_BYTES.min(cap);
        if !over && line.len() + newline.unwrap_or(chunk.len()) > cap {
            over = true;
            let blanks = blank_prefix(line);
            line.drain(..blanks);
            line.truncate(head);
            line.shrink_to(head);
        }
        if !over {
            line.extend_from_slice(&chunk[..used]);
        } else if line.len() < head {
            let mut part = &chunk[..used];
            if line.is_empty() {
                part = &part[blank_prefix(part)..];
            }
            line.extend_from_slice(&part[..(head - line.len()).min(part.len())]);
        }
        input.consume(used);
        if newline.is_some() {
            return Ok(if over { Line::TooLong } else { Line::Read });
        }
    }
}

/// The byte-order mark and blanks a line starts with, which a discarded line's head skips, so
/// however many there are the head still holds the command's name.
fn blank_prefix(bytes: &[u8]) -> usize {
    let mark = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    mark + bytes[mark..]
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
}
