// SPDX-License-Identifier: GPL-3.0-or-later

//! The binpack layout: blocks of chains, each a packed position with its move, score, ply, result
//! and counter, then a bit stream of moves and scores coded against the position before each.

use std::io::{self, Read};

use cadence_core::attacks::{
    bishop_attacks, king_attacks, knight_attacks, pawn_attacks, queen_attacks, rook_attacks,
};
use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{Bitboard, Colour, Move, PieceType, Square, generate_legal};

/// The score a minimised file gives a position that joins two chains and is not data.
pub(super) const NO_SCORE: i16 = 32_002;

const MAGIC: [u8; 4] = *b"BINP";
const HEADER: usize = 8;
const STEM: usize = 32;
/// A stem and the movetext's count, the least a chain takes.
const SMALLEST: usize = STEM + 2;
/// The longest payload taken as sane, far past the mebibyte a writer closes a block at.
const LONGEST: usize = 1 << 27;

/// One position a chain holds, the move played from it, and what the file stores beside it.
pub(super) struct Position<'a> {
    pub(super) board: &'a Board,
    pub(super) played: Move,
    /// From the side to move's point of view, `NO_SCORE` for a position to skip.
    pub(super) score: i16,
    pub(super) ply: u16,
    /// The game's result for the side to move: 1 a win, 0 a draw, -1 a loss.
    pub(super) result: i8,
    pub(super) first: bool,
}

/// What reading on from a block boundary found.
pub(super) enum Block {
    /// A whole block, its header included.
    Whole(Vec<u8>),
    /// The file ends inside a block after this many of its bytes.
    Cut(u64),
    End,
}

/// The next block of `file`, read whole.
///
/// # Errors
///
/// A read that fails, a block that does not open with its letters, or a length past any writer's.
pub(super) fn next_block(file: &mut impl Read) -> Result<Block, String> {
    let mut header = [0; HEADER];
    let got = fill(file, &mut header)?;
    if got == 0 {
        return Ok(Block::End);
    }
    if got < HEADER {
        return Ok(Block::Cut(got as u64));
    }
    if header[..4] != MAGIC {
        return Err("a block that does not open with its four letters".to_string());
    }
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > LONGEST {
        return Err(format!("a block of {len} bytes"));
    }
    let mut block = vec![0; HEADER + len];
    block[..HEADER].copy_from_slice(&header);
    let got = fill(file, &mut block[HEADER..])?;
    if got < len {
        return Ok(Block::Cut((HEADER + got) as u64));
    }
    Ok(Block::Whole(block))
}

/// Bytes read into `buf` until it is full or the file ends, and how many.
fn fill(file: &mut impl Read, buf: &mut [u8]) -> Result<usize, String> {
    let mut got = 0;
    while got < buf.len() {
        match file.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(got)
}

/// Every position of every chain in a whole `block`, in order, each through `each`.
///
/// # Errors
///
/// A chain that does not decode, or bytes left over after the last chain.
pub(super) fn walk(block: &[u8], each: &mut dyn FnMut(&Position)) -> Result<(), String> {
    let mut at = HEADER;
    while at < block.len() {
        let rest = &block[at..];
        if rest.len() < SMALLEST {
            return Err(format!("{} bytes left after the last chain", rest.len()));
        }
        at += chain(rest, each).map_err(|e| format!("the chain at byte {at}: {e}"))?;
    }
    Ok(())
}

/// One chain from the start of `bytes`, and the bytes it took.
fn chain(bytes: &[u8], each: &mut dyn FnMut(&Position)) -> Result<usize, String> {
    let word = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let (mut ply, mut result) = (word(28) & 0x3fff, result_of(word(28) >> 14)?);
    let raw = word(24);
    let castle_to = (raw >> 14 == 2).then_some(usize::from((raw >> 2) & 63));
    let (mut board, mut coded) = unpack(&bytes[..24], bytes[31], ply, castle_to)?;
    let count = word(32);
    let mut score = unmap(word(26));
    let Some(mut played) = stem_move(&board, raw)? else {
        if count > 0 {
            return Err("a stem with no move and a movetext".to_string());
        }
        let none = Move::from_bits(0);
        let p = position(&board, none, NO_SCORE, ply, result, true);
        each(&p);
        return Ok(SMALLEST);
    };
    if count > 0 && misplayed(played) {
        return Err("a movetext after a castle the format plays on the other side".to_string());
    }
    each(&position(&board, played, score, ply, result, true));
    let mut bits = Bits {
        bytes: &bytes[SMALLEST..],
        at: 0,
    };
    for _ in 0..count {
        coded.drop(played);
        board.play(played);
        let passed = passed_after(&board, played);
        ply = ply.wrapping_add(1);
        result = -result;
        played = coded_move(&board, coded, passed, &mut bits)?;
        score = next_score(varint(&mut bits)?, score);
        each(&position(&board, played, score, ply, result, false));
    }
    Ok(SMALLEST + bits.at.div_ceil(8))
}

fn position(
    board: &Board,
    played: Move,
    score: i16,
    ply: u16,
    result: i8,
    first: bool,
) -> Position<'_> {
    Position {
        board,
        played,
        score,
        ply,
        result,
        first,
    }
}

/// The result field's two bits, undone from the signed mapping.
fn result_of(bits: u16) -> Result<i8, String> {
    match bits {
        0 => Ok(0),
        1 => Ok(-1),
        2 => Ok(1),
        _ => Err("a result of -2".to_string()),
    }
}

/// The signed mapping undone: an even number is half itself, an odd one minus half of one more.
fn unmap(u: u16) -> i16 {
    let u = i32::from(u);
    let v = if u % 2 == 0 { u / 2 } else { -(u + 1) / 2 };
    i16::try_from(v).unwrap_or(i16::MIN)
}

/// A position's score from its coded difference: the writer stores this score plus the previous
/// one, each from its own side to move, and every sum wraps at 16 bits.
fn next_score(stored: u16, previous: i16) -> i16 {
    unmap(stored).wrapping_sub(previous)
}

/// The rights the format's codec holds, K, Q, k and q: set by a coded rook's corner and dropped
/// by square alone, so in a Chess960 game they count a king's choices and are not its rights.
#[derive(Clone, Copy)]
struct Coded([bool; 4]);

impl Coded {
    /// A move from or to e1 drops both of white's, h1 its short and a1 its long, as rank 8 does
    /// black's.
    fn drop(&mut self, played: Move) {
        for sq in [played.from_sq().index(), played.to_sq().index()] {
            let gone: &[usize] = match sq {
                4 => &[0, 1],
                7 => &[0],
                0 => &[1],
                60 => &[2, 3],
                63 => &[2],
                56 => &[3],
                _ => &[],
            };
            for &i in gone {
                self.0[i] = false;
            }
        }
    }

    /// Whether `us` holds its long right and its short one.
    fn held(self, us: Colour) -> (bool, bool) {
        let at = if us == Colour::White { 0 } else { 2 };
        (self.0[at + 1], self.0[at])
    }
}

/// Whether the format plays this stem castle wrongly: it castles short only with the rook on the
/// h-file, so a short castle whose rook stands elsewhere lands on the long side.
fn misplayed(played: Move) -> bool {
    let (king, rook) = (played.from_sq().index() % 8, played.to_sq().index() % 8);
    played.is_castle() && rook > king && rook != 7
}

/// The 24 packed bytes as a board, with the counter and ply the stem gives and the en-passant
/// square they hold as it stands, and the codec's rights beside it.
fn unpack(
    packed: &[u8],
    counter: u8,
    ply: u16,
    castle_to: Option<usize>,
) -> Result<(Board, Coded), String> {
    let occupied = u64::from_be_bytes(packed[..8].try_into().map_err(|_| "a short stem")?);
    if occupied.count_ones() > 32 {
        return Err("more than 32 pieces".to_string());
    }
    let mut grid = ['.'; 64];
    // The rights in the order a placement names them: K, Q, k, q.
    let (mut black, mut rights, mut passed) = (false, [false; 4], None);
    let mut coded = 0_u64;
    let mut rest = occupied;
    let mut i = 0;
    while rest != 0 {
        let sq = rest.trailing_zeros() as usize;
        rest &= rest - 1;
        let byte = packed[8 + i / 2];
        let code = if i % 2 == 0 { byte & 0x0f } else { byte >> 4 };
        i += 1;
        grid[sq] = match code {
            0..=11 => char::from(b"PpNnBbRrQqKk"[usize::from(code)]),
            12 if sq / 8 == 3 => {
                passed = Some(sq - 8);
                'P'
            }
            12 => {
                passed = Some(sq + 8);
                'p'
            }
            13 => {
                rights[usize::from(sq == 0)] = true;
                coded |= 1 << sq;
                'R'
            }
            14 => {
                rights[2 + usize::from(sq == 56)] = true;
                coded |= 1 << sq;
                'r'
            }
            _ => {
                black = true;
                'k'
            }
        };
    }
    // The board holds only rights it can be shown to play: king on e1 or e8 with its coded rook in
    // the corner, as the codec's own castle is, or the rook the stem's castle names.
    let corners = [
        (4, 'K', 7, 'R'),
        (4, 'K', 0, 'R'),
        (60, 'k', 63, 'r'),
        (60, 'k', 56, 'r'),
    ];
    let mut castling: String = "KQkq"
        .chars()
        .zip(corners)
        .filter(|&(_, (king, k, rook, r))| {
            grid[king] == k && grid[rook] == r && coded & (1 << rook) != 0
        })
        .map(|(letter, _)| letter)
        .collect();
    let file = |to: usize| b'a' + (to % 8) as u8;
    match castle_to.map(|to| (grid[to], file(to))) {
        Some(('R', f)) => castling.push(char::from(f.to_ascii_uppercase())),
        Some(('r', f)) => castling.push(char::from(f)),
        _ => {}
    }
    if castling.is_empty() {
        castling.push('-');
    }
    let ep = passed.map_or_else(|| "-".to_string(), name);
    let side = if black { 'b' } else { 'w' };
    let fen = format!(
        "{} {side} {castling} {ep} {counter} {}",
        placement(&grid),
        ply / 2 + 1
    );
    let board = Board::from_fen(&fen).map_err(|e| format!("{fen}: {e:?}"))?;
    Ok((board, Coded(rights)))
}

/// The pieces of a 64-square grid, a1 first, as a placement field from rank 8 down.
fn placement(grid: &[char; 64]) -> String {
    let mut text = String::new();
    for rank in (0..8).rev() {
        let mut empty = 0;
        for file in 0..8 {
            match grid[rank * 8 + file] {
                '.' => empty += 1,
                piece => {
                    if empty > 0 {
                        text.push_str(&empty.to_string());
                        empty = 0;
                    }
                    text.push(piece);
                }
            }
        }
        if empty > 0 {
            text.push_str(&empty.to_string());
        }
        if rank > 0 {
            text.push('/');
        }
    }
    text
}

/// A square's name from its number, a1 being 0.
fn name(sq: usize) -> String {
    let file = char::from(b'a' + (sq % 8) as u8);
    let rank = char::from(b'1' + (sq / 8) as u8);
    format!("{file}{rank}")
}

/// The stem's move as the legal move of `board` it names, `None` for no move.
fn stem_move(board: &Board, raw: u16) -> Result<Option<Move>, String> {
    if raw == 0 {
        return Ok(None);
    }
    let (from, to) = ((raw >> 8) & 63, (raw >> 2) & 63);
    let promoted = PromoPiece::ALL[usize::from(raw & 3)];
    let found = match raw >> 14 {
        0 => legal(board, from, to, |m| {
            !m.is_castle() && !m.is_promotion() && !m.is_en_passant()
        }),
        1 => legal(board, from, to, |m| m.promotion_piece() == Some(promoted)),
        2 => legal(board, from, to, Move::is_castle),
        _ => legal(board, from, to, Move::is_en_passant),
    };
    found.map(Some)
}

/// The legal move of `board` from `from` to `to` that `kind` takes.
fn legal(board: &Board, from: u16, to: u16, kind: impl Fn(Move) -> bool) -> Result<Move, String> {
    let (from, to) = (usize::from(from), usize::from(to));
    generate_legal(board)
        .as_slice()
        .iter()
        .copied()
        .find(|&m| m.from_sq().index() == from && m.to_sq().index() == to && kind(m))
        .ok_or_else(|| missing(from, to))
}

/// Why no legal move answers a coded one, built only when none does.
fn missing(from: usize, to: usize) -> String {
    let (from, to) = (name(from), name(to));
    format!("no legal move of its kind from {from} to {to}")
}

/// The en-passant square after `played`, kept only where the side now to move has a pawn whose
/// capture there leaves its king clear of every enemy slider.
fn passed_after(board: &Board, played: Move) -> Option<Square> {
    if !played.is_double_push() {
        return None;
    }
    let (from, to) = (played.from_sq().index(), played.to_sq().index());
    let passed = Square::new(u8::try_from(from.midpoint(to)).ok()?);
    let us = board.side_to_move();
    let them = us.flip();
    let king = board.king_square(us);
    let diagonal = board.pieces(them, PieceType::Bishop) | board.pieces(them, PieceType::Queen);
    let straight = board.pieces(them, PieceType::Rook) | board.pieces(them, PieceType::Queen);
    let mut capturers = pawn_attacks(them, passed) & board.pieces(us, PieceType::Pawn);
    while let Some(sq) = capturers.pop_lsb() {
        let after = board
            .occupied()
            .without(sq)
            .without(played.to_sq())
            .with(passed);
        let clear = (bishop_attacks(king, after) & diagonal).is_empty()
            && (rook_attacks(king, after) & straight).is_empty();
        if clear {
            return Some(passed);
        }
    }
    None
}

/// The number of bits a field of `choices` values takes.
fn width(choices: u32) -> u32 {
    if choices <= 1 {
        0
    } else {
        (choices - 1).bit_width()
    }
}

/// The square of `set` at index `n` in square order.
fn nth(set: Bitboard, n: u32) -> Option<Square> {
    let mut rest = set;
    for _ in 0..n {
        rest.pop_lsb()?;
    }
    rest.lsb()
}

/// A movetext's bits, each byte's most significant first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next field of `width` bits, its most significant bit first.
    fn read(&mut self, width: u32) -> Result<u32, String> {
        let mut value = 0;
        for _ in 0..width {
            let byte = self
                .bytes
                .get(self.at / 8)
                .ok_or("a movetext past its block's end")?;
            value = (value << 1) | u32::from((byte >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    /// The next field of `width` bits, refused when it is not below `choices`.
    fn index(&mut self, choices: u32) -> Result<u32, String> {
        let value = self.read(width(choices))?;
        if value >= choices {
            return Err(format!("an index of {value} among {choices} choices"));
        }
        Ok(value)
    }
}

/// A variable-length number: groups of five bits, the first a flag that another follows and the
/// other four the next four bits up, the least significant group first.
fn varint(bits: &mut Bits) -> Result<u16, String> {
    let mut value = 0_u32;
    for group in 0..4 {
        let next = bits.read(5)?;
        value |= (next & 0x0f) << (4 * group);
        if next & 0x10 == 0 {
            return u16::try_from(value).map_err(|_| "a score past 16 bits".to_string());
        }
    }
    Err("a score of more than four groups".to_string())
}

/// The next move of a movetext, read against `board` before it is played.
fn coded_move(
    board: &Board,
    coded: Coded,
    passed: Option<Square>,
    bits: &mut Bits,
) -> Result<Move, String> {
    let us = board.side_to_move();
    let own = board.by_colour(us);
    let from = nth(own, bits.index(own.count())?).ok_or("no such piece")?;
    let occupied = board.occupied();
    let to_squares = |set: Bitboard| set & !own;
    let piece = board.piece_at(from).ok_or("an empty square")?.piece_type();
    let from_index = u16::try_from(from.index()).map_err(|_| "a square past 63")?;
    let to_index = |sq: Square| u16::try_from(sq.index()).unwrap_or(u16::MAX);
    let ordinary = |m: Move| !m.is_castle() && !m.is_promotion() && !m.is_en_passant();
    match piece {
        PieceType::Pawn => {
            let candidates = pawn_targets(board, from, passed);
            let rank = from.index() / 8;
            if (us == Colour::White && rank == 6) || (us == Colour::Black && rank == 1) {
                let value = bits.index(4 * candidates.count())?;
                let to = nth(candidates, value / 4).ok_or("no such square")?;
                let promoted = PromoPiece::ALL[(value % 4) as usize];
                return legal(board, from_index, to_index(to), |m| {
                    m.promotion_piece() == Some(promoted)
                });
            }
            let index = bits.index(candidates.count())?;
            let to = nth(candidates, index).ok_or("no such square")?;
            if Some(to) == passed {
                legal(board, from_index, to_index(to), Move::is_en_passant)
            } else {
                legal(board, from_index, to_index(to), ordinary)
            }
        }
        PieceType::King => {
            let candidates = to_squares(king_attacks(from));
            let (long, short) = coded.held(us);
            let count = candidates.count();
            let value = bits.index(count + u32::from(long) + u32::from(short))?;
            if value < count {
                let to = nth(candidates, value).ok_or("no such square")?;
                return legal(board, from_index, to_index(to), ordinary);
            }
            // Castling is the fixed pair of squares, king to rook, whatever square the king is on.
            let rook = if value == count && long { 0 } else { 7 };
            let back = if us == Colour::White { 0 } else { 56 };
            legal(board, back + 4, back + rook, Move::is_castle)
        }
        _ => {
            let attacked = match piece {
                PieceType::Knight => knight_attacks(from),
                PieceType::Bishop => bishop_attacks(from, occupied),
                PieceType::Rook => rook_attacks(from, occupied),
                _ => queen_attacks(from, occupied),
            };
            let candidates = to_squares(attacked);
            let index = bits.index(candidates.count())?;
            let to = nth(candidates, index).ok_or("no such square")?;
            legal(board, from_index, to_index(to), ordinary)
        }
    }
}

/// A pawn's candidate squares: its captures of enemy pieces or onto the en-passant square, and
/// its single and, from its first rank, double step where the squares are empty.
fn pawn_targets(board: &Board, from: Square, passed: Option<Square>) -> Bitboard {
    let us = board.side_to_move();
    let enemy = board.by_colour(us.flip()) | passed.map_or(Bitboard::EMPTY, Square::bb);
    let empty = !board.occupied();
    let mut candidates = pawn_attacks(us, from) & enemy;
    let one = from.bb().forward(us) & empty;
    candidates |= one;
    let start = if us == Colour::White { 1 } else { 6 };
    if from.index() / 8 == start {
        candidates |= one.forward(us) & empty;
    }
    candidates
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use cadence_core::fen::START_FEN;
    use cadence_core::position::Board;
    use cadence_core::{Colour, Square};

    use super::{Bits, Block, NO_SCORE, next_block, next_score, unmap, varint, walk, width};

    /// A stem of `fen`'s position with the rooks on `coded` holding a right, its move `raw`, a score
    /// of zero at ply 20 in a drawn game, and `count` moves of movetext to follow.
    fn stem(fen: &str, coded: &[usize], raw: u16, count: u16) -> Vec<u8> {
        let board = Board::from_fen(fen).expect("a position");
        let black = board.side_to_move() == Colour::Black;
        let (mut occupied, mut codes) = (0_u64, Vec::new());
        for sq in 0..64_u8 {
            let Some(piece) = board.piece_at(Square::new(sq)) else {
                continue;
            };
            occupied |= 1 << sq;
            let letter = piece.to_char();
            let plain = "PpNnBbRrQqKk".find(letter).expect("a piece letter");
            let code = match letter {
                'R' if coded.contains(&usize::from(sq)) => 13,
                'r' if coded.contains(&usize::from(sq)) => 14,
                'k' if black => 15,
                _ => u8::try_from(plain).expect("under 12"),
            };
            codes.push(code);
        }
        let mut nibbles = [0_u8; 16];
        for (i, code) in codes.into_iter().enumerate() {
            nibbles[i / 2] |= if i % 2 == 0 { code } else { code << 4 };
        }
        let mut bytes = occupied.to_be_bytes().to_vec();
        bytes.extend(nibbles);
        bytes.extend(raw.to_be_bytes());
        bytes.extend([0, 0, 0, 20, 0, 0]);
        bytes.extend(count.to_be_bytes());
        bytes
    }

    /// `chains` as one block.
    fn block(chains: &[Vec<u8>]) -> Vec<u8> {
        let body = chains.concat();
        let mut bytes = b"BINP".to_vec();
        bytes.extend(u32::try_from(body.len()).expect("small").to_le_bytes());
        bytes.extend(body);
        bytes
    }

    /// Four Chess960 castles as stem moves, king to rook, each followed by one reply: the three the
    /// format plays rightly go on, and the short one with its rook off the h-file stands alone but
    /// is refused with a movetext after it.
    #[test]
    fn a_chess960_castle_in_a_stem_is_played_and_one_the_format_misplays_ends_its_chain() {
        let cases = [
            (
                "4k3/8/8/8/8/8/8/RK6 w - - 0 1",
                0,
                0x8100,
                0b0010_0000,
                "4k3/8/8/8/8/8/8/2KR4 b",
            ),
            (
                "4k3/8/8/8/8/8/8/5K1R w - - 0 1",
                7,
                0x851C,
                0,
                "4k3/8/8/8/8/8/8/5RK1 b",
            ),
            (
                "5k1r/8/8/8/8/8/8/4K3 b - - 0 1",
                63,
                0xBDFC,
                0,
                "5rk1/8/8/8/8/8/8/4K3 w",
            ),
        ];
        for (fen, rook, raw, reply, after) in cases {
            let bytes = block(&[[stem(fen, &[rook], raw, 1), vec![reply]].concat()]);
            let mut seen = Vec::new();
            walk(&bytes, &mut |p| {
                seen.push((p.board.key(), p.played.is_castle()));
            })
            .expect(fen);
            let after = Board::from_fen(&format!("{after} - - 1 1"))
                .expect("after")
                .key();
            assert_eq!(seen.len(), 2, "{fen}");
            assert!(seen[0].1, "{fen}");
            assert_eq!(seen[1].0, after, "{fen}");
        }
        let fen = "4k3/8/8/8/8/8/8/5KR1 w - - 0 1";
        assert!(walk(&block(&[stem(fen, &[6], 0x8518, 0)]), &mut |_| {}).is_ok());
        let on = block(&[[stem(fen, &[6], 0x8518, 1), vec![0]].concat()]);
        assert!(walk(&on, &mut |_| {}).is_err_and(|e| e.contains("on the other side")));
    }

    /// A rook coded beside a king off the e-file gives the board no right, yet the codec counts it
    /// among the king's choices after the king has moved, which only the codec's own rule keeps.
    #[test]
    fn the_codec_s_rights_count_a_king_s_choices_where_the_board_holds_none() {
        let fen = "4k3/8/8/8/8/8/8/5K1R w - - 0 1";
        // Black's king e8 to d7, the first of five, then White's king f2 to f1, the second of nine.
        let movetext = vec![0b0000_0000, 0b1000_1000, 0b0000_0000];
        let bytes = block(&[[stem(fen, &[7], 0x0534, 2), movetext].concat()]);
        let mut seen = Vec::new();
        walk(&bytes, &mut |p| {
            let m = p.played;
            seen.push((p.board.key(), m.from_sq().index(), m.to_sq().index()));
        })
        .expect("decodes");
        let none = Board::from_fen("4k3/8/8/8/8/8/8/5K1R w - - 0 11").expect("no rights");
        let moves: Vec<_> = seen.iter().map(|&(_, from, to)| (from, to)).collect();
        assert_eq!(moves, vec![(5, 13), (60, 51), (13, 5)]);
        assert_eq!(seen[0].0, none.key());
    }

    /// The format note's worked example: the start, e2 to e4 scored 30 in a game White won, then
    /// e7 to e5 scored -25 from Black's side.
    const EXAMPLE: [u8; 44] = [
        0x42, 0x49, 0x4E, 0x50, 0x24, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF,
        0xFF, 0x2D, 0x84, 0x4A, 0xD2, 0x00, 0x00, 0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0x3E, 0x95,
        0x5B, 0xE3, 0x0C, 0x70, 0x00, 0x3C, 0x80, 0x00, 0x00, 0x00, 0x00, 0x01, 0x42, 0x80,
    ];

    #[test]
    fn the_worked_example_decodes_to_its_two_positions() {
        let mut seen = Vec::new();
        walk(&EXAMPLE, &mut |p| {
            let m = p.played;
            let squares = (m.from_sq().index(), m.to_sq().index());
            seen.push((p.board.key(), squares, p.score, p.ply, p.result, p.first));
        })
        .expect("decodes");
        let start = Board::from_fen(START_FEN).expect("the start").key();
        let after = Board::from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1")
            .expect("after e4")
            .key();
        assert_eq!(
            seen,
            vec![
                (start, (12, 28), 30, 0, 1, true),
                (after, (52, 36), -25, 1, -1, false),
            ]
        );
    }

    #[test]
    fn a_block_cut_at_any_byte_is_dropped_and_counted() {
        let mut file = Cursor::new(EXAMPLE.to_vec());
        assert!(matches!(next_block(&mut file), Ok(Block::Whole(b)) if b == EXAMPLE));
        assert!(matches!(next_block(&mut file), Ok(Block::End)));
        for cut in [1, 5, 8, 9, 30, 43] {
            let mut file = Cursor::new(EXAMPLE[..cut].to_vec());
            let got = next_block(&mut file);
            assert!(matches!(got, Ok(Block::Cut(n)) if n == cut as u64), "{cut}");
        }
        let mut wrong = EXAMPLE;
        wrong[0] = b'X';
        assert!(next_block(&mut Cursor::new(wrong.to_vec())).is_err());
    }

    #[test]
    fn bytes_left_after_the_last_chain_are_refused() {
        let mut longer = EXAMPLE.to_vec();
        longer.push(0);
        longer[4] = 0x25;
        assert!(walk(&longer, &mut |_| {}).is_err());
    }

    /// The signed mapping, the widths of a field, and the sum a writer stores wrapping at 16 bits:
    /// two neighbouring skipped positions decode to the skip value only with wrapping.
    #[test]
    fn mappings_widths_and_wrapping_sums_decode_as_the_note_gives_them() {
        let pairs = [(0, 0), (1, -1), (2, 1), (3, -2), (4, 2)];
        assert!(pairs.iter().all(|&(u, v)| unmap(u) == v));
        assert_eq!(unmap(u16::MAX), i16::MIN);
        let widths = [
            (0, 0),
            (1, 0),
            (2, 1),
            (3, 2),
            (4, 2),
            (5, 3),
            (16, 4),
            (17, 5),
            (32, 5),
        ];
        assert!(widths.iter().all(|&(n, w)| width(n) == w));
        let sum = NO_SCORE.wrapping_add(NO_SCORE);
        let stored = if sum >= 0 {
            sum.unsigned_abs() * 2
        } else {
            sum.unsigned_abs() * 2 - 1
        };
        assert_eq!(next_score(stored, NO_SCORE), NO_SCORE);
        assert_eq!(next_score(10, 30), -25);
    }

    /// 291 is three groups: 3 with the flag, 2 with the flag, then 1 alone.
    #[test]
    fn a_number_of_several_groups_reads_least_significant_first() {
        let stream = [0b1001_1100, 0b1000_0010, 0b0000_0000];
        let mut bits = Bits {
            bytes: &stream,
            at: 0,
        };
        assert_eq!(varint(&mut bits), Ok(291));
        assert_eq!(bits.at, 15);
    }
}
