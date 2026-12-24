// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads one line of input. A line too long to hold is thrown away as it is read, all but its
//! start.

use std::io::BufRead;

/// A longer line is thrown away, so that a sender cannot make the engine's memory grow without end.
/// The newline is not counted.
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// How much of a line that is thrown away is kept, enough to hold the command's name.
pub const DISCARDED_HEAD_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// The line is in the buffer, with its newline where it had one.
    Read,
    /// The line was longer than the cap and has been read to its end. The buffer holds its first
    /// `DISCARDED_HEAD_BYTES` after any leading blanks, or as many as the cap where that is fewer.
    TooLong,
    End,
}

/// `line` never holds more than `cap` bytes and a newline.
///
/// # Errors
///
/// A read that fails, other than one interrupted, which is tried again.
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

/// Counts the byte-order mark and the blanks a line starts with. The start kept of a long line
/// leaves them out, so that it holds the command's name however many there are.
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
