// SPDX-License-Identifier: GPL-3.0-or-later

//! The file that self-play games are stored in: a 512-byte header, one record for each game in
//! order, then a trailer, all little-endian. A record's bytes depend only on its game, so playing
//! the same games again gives the same records.

use cadence_core::chess960::dfrc_fen;
use cadence_core::moves::MoveList;
use cadence_core::position::Board;
use cadence_core::{Move, generate_legal};

use crate::crc32::crc32;

pub const MAGIC: [u8; 4] = *b"CDG\0";
pub const TRAILER_MAGIC: [u8; 4] = *b"CDT\0";
pub const FORMAT_VERSION: u16 = 1;
pub const HEADER_LEN: usize = 512;
pub const TRAILER_LEN: usize = 20;

/// Stands in for the score of a move whose search did not finish depth 1.
pub const NO_SCORE: i16 = i16::MIN;

/// No real score is larger than this in size, so none can be mistaken for [`NO_SCORE`].
pub const SCORE_LIMIT: i16 = 32_000;

/// Each side's starting back rank was drawn at random, with every one equally likely.
pub const KIND_UNIFORM: u8 = 0;

/// Both sides start from the standard back rank, as a run asks for in a set share of its games.
pub const KIND_STANDARD: u8 = 1;

pub const STANDARD_ARRAY: u16 = 518;

/// The length in bytes of a record's fields before its plies, counting its own length field.
const FIXED: usize = 26;

/// Bits 0 to 5 are the start square, 6 to 11 the target, 12 to 14 the promotion and 15 castling,
/// written as the king taking its own rook. This is not the engine's own form, so that a change to
/// `Move` cannot change the files.
#[must_use]
pub fn encode_move(m: Move) -> u16 {
    let promotion = m.promotion_piece().map_or(0, |p| p.index() as u16 + 1);
    m.from_sq().index() as u16
        | (m.to_sq().index() as u16) << 6
        | promotion << 12
        | u16::from(m.is_castle()) << 15
}

/// Finds only legal moves, so a game whose every move is found here is one the rules allow.
/// `GameRecord::decode` does not check that.
#[must_use]
pub fn decode_move(legal: &MoveList, bits: u16) -> Option<Move> {
    legal.iter().find(|&m| encode_move(m) == bits)
}

/// Made only from the starting back ranks, the random plies and the moves, so that two copies of a
/// game have the same key even if their scores or their places in the data differ.
#[must_use]
pub fn game_key(record: &GameRecord) -> [u8; 16] {
    let mut bytes = Vec::with_capacity(4 + 2 * record.plies.len() + 2 * record.moves.len());
    bytes.extend_from_slice(&record.white.to_le_bytes());
    bytes.extend_from_slice(&record.black.to_le_bytes());
    for ply in &record.plies {
        bytes.extend_from_slice(&ply.to_le_bytes());
    }
    for (m, _) in &record.moves {
        bytes.extend_from_slice(&m.to_le_bytes());
    }
    let digest = crate::sha256::sha256(&bytes);
    let mut key = [0; 16];
    key.copy_from_slice(&digest[..16]);
    key
}

#[must_use]
pub fn chunk_name(run_seed: u64, chunk_index: u32) -> String {
    format!("{run_seed:016x}-{chunk_index:06}.cdg")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub commit: [u8; 20],
    pub version: String,
    pub target: String,
    pub features: String,
    pub nodes: u32,
    pub screen_nodes: u32,
    pub hash_mb: u16,
    pub random_plies: u8,
    pub window: i16,
    pub standard_share: u8,
    pub run_seed: u64,
    pub chunk_index: u32,
    pub games_planned: u32,
    pub host: String,
    pub start_time: u64,
    pub net_sha256: [u8; 32],
    pub modified: u8,
    /// The hash of the full list of target features the build had, which is too long for the 64
    /// bytes of `features`.
    pub cfg_sha256: [u8; 32],
    /// A quiescence search can stop because the score for making no capture at all, the stand pat,
    /// already reaches beta. This is 1 if it then returned that score and 0 if it returned beta,
    /// and 0 must keep that meaning because older chunks hold it.
    pub stand_pat_fail_soft: u8,
    /// 1 if the pruning margins used the transposition table's score wherever its bound was better
    /// than the static evaluation, and 0 if they did not. 0 must keep that meaning, because older
    /// chunks hold it.
    pub table_margins: u8,
}

/// Each text field's first byte in the header, then its length.
const VERSION_FIELD: (usize, usize) = (28, 32);
const TARGET_FIELD: (usize, usize) = (60, 32);
const FEATURES_FIELD: (usize, usize) = (92, 64);
const HOST_FIELD: (usize, usize) = (186, 32);
const MODIFIED_AT: usize = 258;
const CFG_AT: usize = 259;
const STAND_PAT_AT: usize = 291;
const MARGINS_AT: usize = 292;
const RESERVED_AT: usize = 293;

impl Header {
    /// # Errors
    ///
    /// A text that is too long for its field, is not ASCII or holds a zero byte, or a stand-pat or
    /// margins byte other than 0 or 1.
    pub fn encode(&self) -> Result<[u8; HEADER_LEN], String> {
        if self.stand_pat_fail_soft > 1 {
            return Err(format!("a stand-pat byte of {}", self.stand_pat_fail_soft));
        }
        if self.table_margins > 1 {
            return Err(format!("a margins byte of {}", self.table_margins));
        }
        let mut b = [0_u8; HEADER_LEN];
        b[0..4].copy_from_slice(&MAGIC);
        b[4..6].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&(HEADER_LEN as u16).to_le_bytes());
        b[8..28].copy_from_slice(&self.commit);
        put_text(&mut b, VERSION_FIELD, "version", &self.version)?;
        put_text(&mut b, TARGET_FIELD, "target", &self.target)?;
        put_text(&mut b, FEATURES_FIELD, "features", &self.features)?;
        b[156..160].copy_from_slice(&self.nodes.to_le_bytes());
        b[160..164].copy_from_slice(&self.screen_nodes.to_le_bytes());
        b[164..166].copy_from_slice(&self.hash_mb.to_le_bytes());
        b[166] = self.random_plies;
        b[167..169].copy_from_slice(&self.window.to_le_bytes());
        b[169] = self.standard_share;
        b[170..178].copy_from_slice(&self.run_seed.to_le_bytes());
        b[178..182].copy_from_slice(&self.chunk_index.to_le_bytes());
        b[182..186].copy_from_slice(&self.games_planned.to_le_bytes());
        put_text(&mut b, HOST_FIELD, "host", &self.host)?;
        b[218..226].copy_from_slice(&self.start_time.to_le_bytes());
        b[226..258].copy_from_slice(&self.net_sha256);
        b[MODIFIED_AT] = self.modified;
        b[CFG_AT..STAND_PAT_AT].copy_from_slice(&self.cfg_sha256);
        b[STAND_PAT_AT] = self.stand_pat_fail_soft;
        b[MARGINS_AT] = self.table_margins;
        Ok(b)
    }

    /// # Errors
    ///
    /// A magic, format version or header length that is not this format's, a text field that is not
    /// ASCII filled up with zeros, a stand-pat or margins byte other than 0 or 1, or a reserved
    /// byte that is not 0.
    pub fn decode(b: &[u8; HEADER_LEN]) -> Result<Header, String> {
        if b[0..4] != MAGIC {
            return Err("not a chunk: the magic is wrong".to_string());
        }
        let version = u16_at(b, 4);
        if version != FORMAT_VERSION {
            return Err(format!("format version {version}, not {FORMAT_VERSION}"));
        }
        let length = u16_at(b, 6);
        if usize::from(length) != HEADER_LEN {
            return Err(format!("header length {length}, not {HEADER_LEN}"));
        }
        if b[RESERVED_AT..].iter().any(|&byte| byte != 0) {
            return Err("a reserved header byte is not zero".to_string());
        }
        if b[STAND_PAT_AT] > 1 {
            return Err(format!("a stand-pat byte of {}", b[STAND_PAT_AT]));
        }
        if b[MARGINS_AT] > 1 {
            return Err(format!("a margins byte of {}", b[MARGINS_AT]));
        }
        let mut commit = [0; 20];
        commit.copy_from_slice(&b[8..28]);
        let mut net_sha256 = [0; 32];
        net_sha256.copy_from_slice(&b[226..258]);
        let mut cfg_sha256 = [0; 32];
        cfg_sha256.copy_from_slice(&b[CFG_AT..STAND_PAT_AT]);
        Ok(Header {
            commit,
            version: get_text(b, VERSION_FIELD, "version")?,
            target: get_text(b, TARGET_FIELD, "target")?,
            features: get_text(b, FEATURES_FIELD, "features")?,
            nodes: u32_at(b, 156),
            screen_nodes: u32_at(b, 160),
            hash_mb: u16_at(b, 164),
            random_plies: b[166],
            window: i16::from_le_bytes([b[167], b[168]]),
            standard_share: b[169],
            run_seed: u64_at(b, 170),
            chunk_index: u32_at(b, 178),
            games_planned: u32_at(b, 182),
            host: get_text(b, HOST_FIELD, "host")?,
            start_time: u64_at(b, 218),
            net_sha256,
            modified: b[MODIFIED_AT],
            cfg_sha256,
            stand_pat_fail_soft: b[STAND_PAT_AT],
            table_margins: b[MARGINS_AT],
        })
    }
}

fn put_text(b: &mut [u8], (at, len): (usize, usize), name: &str, text: &str) -> Result<(), String> {
    if !text.is_ascii() || text.len() > len || text.bytes().any(|c| c == 0) {
        return Err(format!(
            "the {name} `{text}` is not ASCII of at most {len} bytes"
        ));
    }
    b[at..at + text.len()].copy_from_slice(text.as_bytes());
    Ok(())
}

/// The text ends at the first zero byte, and every byte after that must be zero too.
fn get_text(b: &[u8], (at, len): (usize, usize), name: &str) -> Result<String, String> {
    let field = &b[at..at + len];
    let end = field.iter().position(|&c| c == 0).unwrap_or(len);
    if !field[..end].is_ascii() || field[end..].iter().any(|&c| c != 0) {
        return Err(format!("the {name} field is not NUL-padded ASCII"));
    }
    Ok(String::from_utf8_lossy(&field[..end]).into_owned())
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut word = [0; 8];
    word.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(word)
}

/// Everything needed to play one game again and to give each of its positions a score and a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRecord {
    pub index: u32,
    pub seed: u64,
    pub kind: u8,
    pub white: u16,
    pub black: u16,
    /// The random moves the game opens with, as [`encode_move`] writes them. They have no scores,
    /// so they are not in `moves`.
    pub plies: Vec<u16>,
    /// Each move as [`encode_move`] writes it, with its score as the side to move sees it, or
    /// [`NO_SCORE`].
    pub moves: Vec<(u16, i16)>,
    /// The winner: 0 for White, 1 for Black, 2 for a draw.
    pub outcome: u8,
    /// How the game ended: 0 mate, 1 stalemate, 2 repetition, 3 the fifty-move rule, 4 too little
    /// material to mate.
    pub ending: u8,
    /// How many starts were refused before this one, or the largest a `u16` holds if there were
    /// more.
    pub refused: u16,
}

impl GameRecord {
    /// The board that the first of `moves` is played from. Every reader of a record must start
    /// here, so that none can set up a game differently.
    ///
    /// # Errors
    ///
    /// Back ranks that give no position, or a random ply that is not legal.
    pub fn start(&self) -> Result<Board, String> {
        let fen = dfrc_fen(u32::from(self.white), u32::from(self.black));
        let mut board = Board::from_fen(&fen).map_err(|e| format!("{fen}: {e:?}"))?;
        for &bits in &self.plies {
            let m = decode_move(&generate_legal(&board), bits)
                .ok_or_else(|| format!("random ply {bits:#06x} is not legal"))?;
            board.play(m);
        }
        Ok(board)
    }

    /// # Errors
    ///
    /// More random plies than a byte can count, or more moves than the length field allows.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let plies = u8::try_from(self.plies.len()).map_err(|_| "too many random plies")?;
        let moves = u16::try_from(self.moves.len()).map_err(|_| "too many moves")?;
        let length = FIXED - 2 + 2 * self.plies.len() + 4 * self.moves.len() + 4;
        let length = u16::try_from(length).map_err(|_| "a record too long for its length field")?;
        let mut b = Vec::with_capacity(2 + usize::from(length));
        b.extend_from_slice(&length.to_le_bytes());
        b.extend_from_slice(&self.index.to_le_bytes());
        b.extend_from_slice(&self.seed.to_le_bytes());
        b.push(self.kind);
        b.extend_from_slice(&self.white.to_le_bytes());
        b.extend_from_slice(&self.black.to_le_bytes());
        b.push(plies);
        b.extend_from_slice(&moves.to_le_bytes());
        b.push(self.outcome);
        b.push(self.ending);
        b.extend_from_slice(&self.refused.to_le_bytes());
        for ply in &self.plies {
            b.extend_from_slice(&ply.to_le_bytes());
        }
        for (m, score) in &self.moves {
            b.extend_from_slice(&m.to_le_bytes());
            b.extend_from_slice(&score.to_le_bytes());
        }
        let crc = crc32(&b);
        b.extend_from_slice(&crc.to_le_bytes());
        Ok(b)
    }

    /// Gives the record at the start of `b`, and how many bytes it takes up.
    ///
    /// # Errors
    ///
    /// A length that is too short or runs past the end of `b`, a CRC that does not match, counts
    /// that disagree with the length, or a field out of its range.
    pub fn decode(b: &[u8]) -> Result<(GameRecord, usize), String> {
        if b.len() < 2 {
            return Err("a record's length runs past the end".to_string());
        }
        let total = 2 + usize::from(u16_at(b, 0));
        if total > b.len() {
            return Err("a record's length runs past the end".to_string());
        }
        if total < FIXED + 4 {
            return Err("a record shorter than its fixed fields".to_string());
        }
        let stored = u32_at(b, total - 4);
        if crc32(&b[..total - 4]) != stored {
            return Err("a record whose CRC does not hold".to_string());
        }
        let (plies, moves) = (usize::from(b[19]), usize::from(u16_at(b, 20)));
        if FIXED + 2 * plies + 4 * moves + 4 != total {
            return Err("a record whose counts disagree with its length".to_string());
        }
        let mut record = GameRecord {
            index: u32_at(b, 2),
            seed: u64_at(b, 6),
            kind: b[14],
            white: u16_at(b, 15),
            black: u16_at(b, 17),
            plies: Vec::with_capacity(plies),
            moves: Vec::with_capacity(moves),
            outcome: b[22],
            ending: b[23],
            refused: u16_at(b, 24),
        };
        let mut at = FIXED;
        for _ in 0..plies {
            record.plies.push(u16_at(b, at));
            at += 2;
        }
        for _ in 0..moves {
            let score = i16::from_le_bytes([b[at + 2], b[at + 3]]);
            record.moves.push((u16_at(b, at), score));
            at += 4;
        }
        record.check()?;
        Ok((record, total))
    }

    fn check(&self) -> Result<(), String> {
        let index = self.index;
        if self.kind > KIND_STANDARD {
            return Err(format!("game {index}: start kind {}", self.kind));
        }
        if self.white >= 960 || self.black >= 960 {
            return Err(format!(
                "game {index}: arrays {} {}",
                self.white, self.black
            ));
        }
        if self.kind == KIND_STANDARD
            && (self.white, self.black) != (STANDARD_ARRAY, STANDARD_ARRAY)
        {
            return Err(format!(
                "game {index}: a standard start at arrays {} {}",
                self.white, self.black
            ));
        }
        if self.outcome > 2 || self.ending > 4 {
            return Err(format!(
                "game {index}: outcome {} ending {}",
                self.outcome, self.ending
            ));
        }
        if let Some((_, score)) = self
            .moves
            .iter()
            .find(|&&(_, s)| s != NO_SCORE && !(-SCORE_LIMIT..=SCORE_LIMIT).contains(&s))
        {
            return Err(format!("game {index}: a score of {score}"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trailer {
    pub games: u32,
    /// The number of moves in all the games together, without their random plies.
    pub plies: u64,
    pub header_crc: u32,
}

impl Trailer {
    #[must_use]
    pub fn encode(&self) -> [u8; TRAILER_LEN] {
        let mut b = [0; TRAILER_LEN];
        b[0..4].copy_from_slice(&TRAILER_MAGIC);
        b[4..8].copy_from_slice(&self.games.to_le_bytes());
        b[8..16].copy_from_slice(&self.plies.to_le_bytes());
        b[16..20].copy_from_slice(&self.header_crc.to_le_bytes());
        b
    }

    /// # Errors
    ///
    /// A trailer magic that is not this format's.
    pub fn decode(b: &[u8; TRAILER_LEN]) -> Result<Trailer, String> {
        if b[0..4] != TRAILER_MAGIC {
            return Err("no trailer: the trailer magic is wrong".to_string());
        }
        Ok(Trailer {
            games: u32_at(b, 4),
            plies: u64_at(b, 8),
            header_crc: u32_at(b, 16),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub header: Header,
    pub records: Vec<GameRecord>,
    pub trailer: Trailer,
}

impl Chunk {
    /// # Errors
    ///
    /// A header or a record that cannot be encoded.
    pub fn bytes(header: &Header, records: &[GameRecord]) -> Result<Vec<u8>, String> {
        let head = header.encode()?;
        let mut out = head.to_vec();
        let mut plies = 0_u64;
        for record in records {
            out.extend_from_slice(&record.encode()?);
            plies += record.moves.len() as u64;
        }
        let games = u32::try_from(records.len()).map_err(|_| "too many games")?;
        let trailer = Trailer {
            games,
            plies,
            header_crc: crc32(&head),
        };
        out.extend_from_slice(&trailer.encode());
        Ok(out)
    }

    /// # Errors
    ///
    /// Any part that does not decode, a trailer that disagrees with the header or the records
    /// before it, more games than the header planned, games out of order, a record with a different
    /// number of random plies from the header's, or a byte after the trailer.
    pub fn read(b: &[u8]) -> Result<Chunk, String> {
        if b.len() < HEADER_LEN + TRAILER_LEN {
            return Err("shorter than a header and a trailer".to_string());
        }
        let head: &[u8; HEADER_LEN] = b[..HEADER_LEN].try_into().map_err(|_| "no header")?;
        let header = Header::decode(head)?;
        let tail: &[u8; TRAILER_LEN] = b[b.len() - TRAILER_LEN..]
            .try_into()
            .map_err(|_| "no trailer")?;
        let trailer = Trailer::decode(tail)?;
        if trailer.header_crc != crc32(head) {
            return Err("the header's CRC does not hold".to_string());
        }
        let body = &b[HEADER_LEN..b.len() - TRAILER_LEN];
        let records = read_records(&header, body)?;
        let plies: u64 = records.iter().map(|r| r.moves.len() as u64).sum();
        if u64::from(trailer.games) != records.len() as u64 || trailer.plies != plies {
            return Err(format!(
                "the trailer counts {} games and {} plies, and the records {} and {plies}",
                trailer.games,
                trailer.plies,
                records.len()
            ));
        }
        if trailer.games > header.games_planned {
            return Err(format!(
                "{} games where the header plans {}",
                trailer.games, header.games_planned
            ));
        }
        Ok(Chunk {
            header,
            records,
            trailer,
        })
    }
}

fn read_records(header: &Header, mut body: &[u8]) -> Result<Vec<GameRecord>, String> {
    let mut records = Vec::new();
    while !body.is_empty() {
        let (record, used) = GameRecord::decode(body)?;
        let due = records.len();
        if record.index as usize != due {
            return Err(format!("game {} where game {due} is due", record.index));
        }
        if record.plies.len() != usize::from(header.random_plies) {
            return Err(format!(
                "game {due}: {} random plies where the header names {}",
                record.plies.len(),
                header.random_plies
            ));
        }
        records.push(record);
        body = &body[used..];
    }
    Ok(records)
}

/// `body` is what follows the header of a `.tmp` file that a stopped run left behind. Gives the
/// complete records at its start and how many bytes of `body` they take up, which is where to cut
/// it.
#[must_use]
pub fn whole_records(body: &[u8]) -> (Vec<GameRecord>, usize) {
    let mut records = Vec::new();
    let mut at = 0;
    while let Ok((record, used)) = GameRecord::decode(&body[at..]) {
        if record.index as usize != records.len() {
            break;
        }
        records.push(record);
        at += used;
    }
    (records, at)
}

#[cfg(test)]
mod tests {
    use cadence_core::chess960::dfrc_fen;
    use cadence_core::types::{PromoPiece, Square};
    use cadence_core::{FenStyle, Move, START_FEN, generate_legal, position::Board};

    use super::{
        Chunk, GameRecord, Header, KIND_STANDARD, KIND_UNIFORM, NO_SCORE, STANDARD_ARRAY,
        decode_move, encode_move, whole_records,
    };
    use crate::sha256::hex;

    fn square(name: &str) -> Square {
        let b = name.as_bytes();
        Square::new((b[1] - b'1') * 8 + (b[0] - b'a'))
    }

    fn header() -> Header {
        Header {
            commit: [0xab; 20],
            version: "0.6.0-dev-abc1234".to_string(),
            target: "aarch64-apple-darwin".to_string(),
            features: "+neon".to_string(),
            nodes: 5_000,
            screen_nodes: 5_000,
            hash_mb: 16,
            random_plies: 2,
            window: 200,
            standard_share: 50,
            run_seed: 0x0123_4567_89ab_cdef,
            chunk_index: 3,
            games_planned: 4,
            host: "mac".to_string(),
            start_time: 1_794_600_000,
            net_sha256: [0; 32],
            modified: 0,
            cfg_sha256: [7; 32],
            stand_pat_fail_soft: 0,
            table_margins: 0,
        }
    }

    #[test]
    fn a_record_starts_after_its_random_plies() {
        let arrays = dfrc_fen(u32::from(STANDARD_ARRAY), 77);
        let mut board = Board::from_fen(&arrays).expect("the arrays");
        let mut plies = Vec::new();
        for pick in [3, 0, 5, 1] {
            let m = generate_legal(&board).as_slice()[pick];
            plies.push(encode_move(m));
            board.play(m);
        }
        let mut record = hand_built();
        (record.white, record.black) = (STANDARD_ARRAY, 77);
        record.plies = plies;
        let fen = |b: &Board| b.to_fen(FenStyle::Shredder);
        let start = record.start().expect("a start");
        assert_eq!(fen(&start), fen(&board));
        let unplayed = Board::from_fen(&arrays).expect("the arrays");
        assert_ne!(
            fen(&start),
            fen(&unplayed),
            "the random plies were not played"
        );
        record.plies.push(0xffff);
        let refused = record.start().map(|b| fen(&b));
        assert_eq!(refused, Err("random ply 0xffff is not legal".to_string()));
    }

    /// Holds one of each kind of move that is stored in a special way. It is written out by hand,
    /// so that a change to the search cannot change its bytes.
    fn hand_built() -> GameRecord {
        let castle = Move::new_castle(square("b1"), square("a1"));
        let promotions = [
            PromoPiece::Knight,
            PromoPiece::Bishop,
            PromoPiece::Rook,
            PromoPiece::Queen,
        ]
        .map(|p| Move::new_promotion(square("c7"), square("c8"), p));
        let passant = Move::new_en_passant(square("e5"), square("d6"));
        let mut moves = vec![(encode_move(castle), 12)];
        moves.extend(promotions.iter().map(|&m| (encode_move(m), -5)));
        moves.push((encode_move(passant), NO_SCORE));
        GameRecord {
            index: 0,
            seed: 0xfeed_beef_0000_0001,
            kind: KIND_UNIFORM,
            white: 17,
            black: 900,
            plies: vec![encode_move(Move::new_quiet(square("g1"), square("f3"))); 2],
            moves,
            outcome: 2,
            ending: 3,
            refused: 4,
        }
    }

    /// Files already on disk use these bytes, so a change to the layout, or one to `Move` that
    /// reaches the files, must fail here.
    #[test]
    fn a_hand_built_record_encodes_to_its_pinned_bytes() {
        let castle = Move::new_castle(square("b1"), square("a1"));
        assert_eq!(
            encode_move(castle),
            0x8001,
            "b1 is 1, a1 is 0, the castle bit set"
        );
        let queen = Move::new_promotion(square("c7"), square("c8"), PromoPiece::Queen);
        assert_eq!(
            encode_move(queen),
            0x4eb2,
            "c7 is 50, c8 is 58, the queen 4"
        );
        let bytes = hand_built().encode().expect("encodes");
        assert_eq!(
            hex(&bytes),
            "38000000000001000000efbeedfe0011008403020600020304004605460501800c00b21efbffb22efbf\
             fb23efbffb24efbffe40a0080e350b385"
        );
        let (back, used) = GameRecord::decode(&bytes).expect("decodes");
        assert_eq!((back, used), (hand_built(), bytes.len()));
    }

    #[test]
    fn a_header_round_trips_and_refuses_what_it_cannot_hold() {
        let bytes = header().encode().expect("encodes");
        assert_eq!(Header::decode(&bytes).expect("decodes"), header());
        let mut long = header();
        long.host = "h".repeat(33);
        assert!(long.encode().is_err(), "a 33-byte host was taken");
        for (at, what) in [
            (0, "magic"),
            (4, "format version"),
            (6, "header length"),
            (400, "reserved"),
        ] {
            let mut bad = bytes;
            bad[at] ^= 1;
            assert!(Header::decode(&bad).is_err(), "a changed {what} was read");
        }
        let soft = Header {
            stand_pat_fail_soft: 1,
            ..header()
        };
        let soft_bytes = soft.encode().expect("encodes");
        assert_eq!(soft_bytes[291], 1, "the stand-pat byte");
        assert_eq!(Header::decode(&soft_bytes).expect("decodes"), soft);
        let mut bad = soft_bytes;
        bad[291] = 2;
        assert!(
            Header::decode(&bad).is_err(),
            "a stand-pat byte of 2 was read"
        );
        let two = Header {
            stand_pat_fail_soft: 2,
            ..header()
        };
        assert!(two.encode().is_err(), "a stand-pat byte of 2 was written");
        let table = Header {
            table_margins: 1,
            ..header()
        };
        let table_bytes = table.encode().expect("encodes");
        assert_eq!(
            (table_bytes[291], table_bytes[292]),
            (0, 1),
            "the margins byte"
        );
        assert_eq!(Header::decode(&table_bytes).expect("decodes"), table);
        let mut bad = table_bytes;
        bad[292] = 2;
        assert!(
            Header::decode(&bad).is_err(),
            "a margins byte of 2 was read"
        );
        let two = Header {
            table_margins: 2,
            ..header()
        };
        assert!(two.encode().is_err(), "a margins byte of 2 was written");
    }

    #[test]
    fn a_chunk_round_trips_and_refuses_each_planted_fault() {
        let mut second = hand_built();
        second.index = 1;
        second.kind = KIND_STANDARD;
        (second.white, second.black) = (518, 518);
        let records = vec![hand_built(), second];
        let bytes = Chunk::bytes(&header(), &records).expect("a chunk");
        let chunk = Chunk::read(&bytes).expect("reads");
        assert_eq!(chunk.records, records);
        assert_eq!(chunk.trailer.games, 2);

        let at_record = super::HEADER_LEN;
        let length = usize::from(u16::from_le_bytes([bytes[at_record], bytes[at_record + 1]]));
        let mut faults: Vec<(&str, Vec<u8>)> = Vec::new();
        let mut b = bytes.clone();
        b[at_record + 10] ^= 1;
        faults.push(("a record's byte flipped, its CRC not", b));
        let mut b = bytes.clone();
        b[at_record] = 0xff;
        b[at_record + 1] = 0xff;
        faults.push(("a record length past the end", b));
        let mut b = bytes.clone();
        b[3] = b'X';
        faults.push(("the magic", b));
        let mut b = bytes.clone();
        b[100] ^= 1;
        faults.push(("a header byte, its CRC in the trailer not", b));
        let mut b = bytes.clone();
        let games_at = b.len() - super::TRAILER_LEN + 4;
        b[games_at] = 3;
        faults.push(("a trailer counting one game more", b));
        let mut b = bytes.clone();
        b.push(0);
        faults.push(("a byte after the trailer", b));
        let mut b = bytes.clone();
        b.truncate(super::HEADER_LEN + 2 + length);
        b.extend_from_slice(&bytes[bytes.len() - super::TRAILER_LEN..]);
        faults.push(("a record missing before the trailer", b));
        for (what, b) in faults {
            assert!(Chunk::read(&b).is_err(), "{what} was read");
        }
    }

    #[test]
    fn a_score_past_the_limit_is_refused_and_no_score_is_not() {
        let mut record = hand_built();
        record.moves[0].1 = 32_500;
        let bytes = record.encode().expect("encodes");
        assert!(
            GameRecord::decode(&bytes).is_err(),
            "a score of 32,500 was read"
        );
        record.moves[0].1 = NO_SCORE;
        assert!(GameRecord::decode(&record.encode().expect("encodes")).is_ok());
        let mut standard = hand_built();
        standard.kind = KIND_STANDARD;
        assert!(GameRecord::decode(&standard.encode().expect("encodes")).is_err());
    }

    #[test]
    fn a_move_decodes_only_against_its_legal_list() {
        let board = Board::from_fen(START_FEN).expect("the start");
        let legal = generate_legal(&board);
        for m in legal.iter() {
            assert_eq!(decode_move(&legal, encode_move(m)), Some(m));
        }
        let rook = encode_move(Move::new_quiet(square("a1"), square("a5")));
        assert_eq!(decode_move(&legal, rook), None);
    }

    #[test]
    fn whole_records_keep_exactly_what_is_complete_at_every_cut() {
        let mut second = hand_built();
        second.index = 1;
        let first = hand_built().encode().expect("encodes");
        let body = [first.clone(), second.encode().expect("encodes")].concat();
        for cut in 0..=body.len() {
            let (records, used) = whole_records(&body[..cut]);
            let want = if cut == body.len() {
                2
            } else {
                usize::from(cut >= first.len())
            };
            assert_eq!(records.len(), want, "cut at {cut}");
            assert_eq!(used, [0, first.len(), body.len()][want], "cut at {cut}");
        }
    }
}
