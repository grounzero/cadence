// SPDX-License-Identifier: GPL-3.0-or-later

//! A file that adds one value to every move in a chunk, written afterwards into a directory of the
//! caller's choice and read by the converter. It holds that chunk's SHA-256, so that it can never
//! be used with a different one.

use crate::crc32::crc32;

pub const MAGIC: [u8; 4] = *b"CDV\0";
pub const FORMAT_VERSION: u16 = 1;

/// The magic, the version, what the values are, a zero byte and the chunk's SHA-256.
pub const HEADER_LEN: usize = 40;

/// The handcrafted evaluation of the position before each move, as the mover sees it.
pub const HANDCRAFTED: u8 = 0;

/// The result that the endgame tablebases prove for the mover, with the fifty-move count taken into
/// account: 1 for a win, 0 for a draw, -1 for a loss, or [`UNPROVEN`].
pub const PROVEN: u8 = 1;

/// In a [`PROVEN`] file, a position whose result the tablebases do not settle.
pub const UNPROVEN: i16 = i16::MIN;

/// The score, as the mover sees it, of a second search at positions that training keeps: with the
/// tablebases at 6 to 9 pieces, or at every such position where a node count was named. A mate or
/// tablebase result is stored as [`DECIDED_WIN`] or [`DECIDED_LOSS`], and [`UNSEARCHED`] means that
/// there is no score.
pub const RESEARCHED: u8 = 2;

/// In a [`RESEARCHED`] file, a position that was not searched again, or whose search did not finish
/// depth 1.
pub const UNSEARCHED: i16 = i16::MIN;

/// In a [`RESEARCHED`] file, a mate or tablebase win for the mover, and below it one against.
pub const DECIDED_WIN: i16 = i16::MAX;
pub const DECIDED_LOSS: i16 = -i16::MAX;

#[must_use]
pub fn values_name(chunk: &str) -> String {
    format!("{chunk}.cdv")
}

/// There is one list for each game, in the chunk's order, and each is as long as that game's moves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    pub what: u8,
    pub chunk: [u8; 32],
    pub games: Vec<Vec<i16>>,
}

impl Values {
    /// # Errors
    ///
    /// A game of more moves than a `u32` counts.
    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        let mut b = Vec::with_capacity(HEADER_LEN);
        b.extend_from_slice(&MAGIC);
        b.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        b.push(self.what);
        b.push(0);
        b.extend_from_slice(&self.chunk);
        for game in &self.games {
            let count = u32::try_from(game.len()).map_err(|_| "a game too long")?;
            b.extend_from_slice(&count.to_le_bytes());
            for value in game {
                b.extend_from_slice(&value.to_le_bytes());
            }
        }
        let crc = crc32(&b);
        b.extend_from_slice(&crc.to_le_bytes());
        Ok(b)
    }

    /// # Errors
    ///
    /// A file that is too short, whose CRC does not match, that is of another format or version, or
    /// that ends inside a game.
    pub fn read(b: &[u8]) -> Result<Values, String> {
        if b.len() < HEADER_LEN + 4 {
            return Err("shorter than a header and a CRC".to_string());
        }
        let (body, tail) = b.split_at(b.len() - 4);
        if crc32(body).to_le_bytes() != *tail {
            return Err("the CRC does not hold".to_string());
        }
        if body[0..4] != MAGIC {
            return Err("the magic is wrong".to_string());
        }
        let version = u16::from_le_bytes([body[4], body[5]]);
        if version != FORMAT_VERSION {
            return Err(format!("version {version} is not read"));
        }
        let mut chunk = [0; 32];
        chunk.copy_from_slice(&body[8..HEADER_LEN]);
        let mut games = Vec::new();
        let mut rest = &body[HEADER_LEN..];
        while !rest.is_empty() {
            let Some((count, after)) = rest.split_first_chunk::<4>() else {
                return Err("cut inside a game's count".to_string());
            };
            let count = u32::from_le_bytes(*count) as usize;
            let Some(len) = count.checked_mul(2).filter(|&len| len <= after.len()) else {
                return Err("cut inside a game's values".to_string());
            };
            let (values, next) = after.split_at(len);
            let (pairs, _) = values.as_chunks::<2>();
            games.push(pairs.iter().map(|&p| i16::from_le_bytes(p)).collect());
            rest = next;
        }
        Ok(Values {
            what: body[6],
            chunk,
            games,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{HANDCRAFTED, Values};
    use crate::crc32::crc32;

    fn sample() -> Values {
        Values {
            what: HANDCRAFTED,
            chunk: [7; 32],
            games: vec![vec![12, -340, 0], Vec::new(), vec![i16::MIN, i16::MAX]],
        }
    }

    #[test]
    fn a_file_reads_back_as_written() {
        let values = sample();
        let bytes = values.bytes().expect("encoded");
        assert_eq!(Values::read(&bytes), Ok(values));
    }

    #[test]
    fn a_cut_or_altered_file_is_refused() {
        let bytes = sample().bytes().expect("encoded");
        for cut in [0, 10, bytes.len() - 1] {
            assert!(Values::read(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        for at in [0, 4, 6, 20, bytes.len() - 5] {
            let mut altered = bytes.clone();
            altered[at] ^= 1;
            assert!(Values::read(&altered).is_err(), "byte {at}");
        }
    }

    #[test]
    fn another_format_or_version_is_refused_by_name() {
        for (at, word) in [(0, "magic"), (4, "version")] {
            let mut bytes = sample().bytes().expect("encoded");
            let body = bytes.len() - 4;
            bytes[at] ^= 1;
            let crc = crc32(&bytes[..body]).to_le_bytes();
            bytes[body..].copy_from_slice(&crc);
            let refusal = Values::read(&bytes).expect_err("refused");
            assert!(refusal.contains(word), "{refusal}");
        }
    }
}
