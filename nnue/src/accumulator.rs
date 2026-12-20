// SPDX-License-Identifier: GPL-3.0-or-later

//! The first layer's sums for both perspectives, refreshed from a board or updated from its
//! parent by the pieces a move changed, and the stack of them a search walks. A perspective indexed
//! by its own king is rebuilt from the board when that king crosses the middle or changes bucket.

use cadence_core::bitboard::Bitboard;
use cadence_core::features::KING_BUCKETS;
use cadence_core::features::{
    bucketed_feature_index, feature_index, king_bucket, mirrored_feature_index, mirrors,
};
use cadence_core::position::Board;
use cadence_core::{Colour, DirtyPieces, MAX_DIRTY, MAX_PLY, Piece, PieceType, Square};

use crate::net::{HIDDEN, Inputs, Network, WIDE};

/// Indexed by the perspective's colour, `H` lanes a perspective.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(64))]
pub struct Accumulator<const H: usize = HIDDEN> {
    pub sums: [[i16; H]; 2],
}

const COLOURS: [Colour; 2] = [Colour::White, Colour::Black];

/// How one input layout reads the board: the first-layer row of a piece, and whether a move of
/// a perspective's own king changes the row of every piece it reads.
trait Layout {
    fn index(&self, persp: Colour, king: Square, piece: Piece, sq: Square) -> usize;
    fn crossed(&self, persp: Colour, from: Square, to: Square) -> bool;
}

struct Plain;
struct Mirrored;
struct Bucketed;

impl Layout for Plain {
    fn index(&self, persp: Colour, _: Square, piece: Piece, sq: Square) -> usize {
        feature_index(persp, piece, sq)
    }

    fn crossed(&self, _: Colour, _: Square, _: Square) -> bool {
        false
    }
}

impl Layout for Mirrored {
    fn index(&self, persp: Colour, king: Square, piece: Piece, sq: Square) -> usize {
        mirrored_feature_index(persp, king, piece, sq)
    }

    fn crossed(&self, _: Colour, from: Square, to: Square) -> bool {
        mirrors(from) != mirrors(to)
    }
}

impl Layout for Bucketed {
    fn index(&self, persp: Colour, king: Square, piece: Piece, sq: Square) -> usize {
        bucketed_feature_index(persp, king, piece, sq)
    }

    fn crossed(&self, persp: Colour, from: Square, to: Square) -> bool {
        mirrors(from) != mirrors(to) || king_bucket(persp, from) != king_bucket(persp, to)
    }
}

/// The lanes an update changes in one pass: eight 256-bit registers, and a whole number of them
/// at every width a net is built at.
const BLOCK: usize = 128;

/// The most pieces a board holds, which bounds the rows a saved copy can differ by on each side.
const MAX_PIECES: usize = 32;

/// One perspective's sums for a king in one half and bucket, and the squares of each piece they
/// were summed from.
#[derive(Clone)]
struct Saved<const H: usize> {
    sums: [i16; H],
    placement: [Bitboard; Piece::ALL.len()],
}

/// For each perspective, a saved copy for every half and bucket its king can stand in, so a
/// refresh starts from the last board that king saw there and changes only what differs. Sums are
/// exact, so a refresh made this way is the refresh made from the board.
struct Cache<const H: usize> {
    saved: Box<[[Saved<H>; 2 * KING_BUCKETS]; 2]>,
}

impl<const H: usize> Cache<H> {
    /// Every copy the biases alone, built from no piece, which a first refresh fills.
    fn new(net: &Network<H>) -> Cache<H> {
        let empty = Saved {
            sums: net.bias,
            placement: [Bitboard::EMPTY; Piece::ALL.len()],
        };
        let saved: Box<[[Saved<H>; 2 * KING_BUCKETS]; 2]> =
            vec![core::array::from_fn(|_| empty.clone()); 2]
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!("a vector of two is two long"));
        Cache { saved }
    }
}

impl<const H: usize> Network<H> {
    /// Every piece on the board added to the biases, the path an update must always agree with.
    #[must_use]
    pub fn refresh(&self, board: &Board) -> Accumulator<H> {
        let mut acc = Accumulator {
            sums: [self.bias; 2],
        };
        for persp in COLOURS {
            acc.sums[persp.index()] = match self.inputs() {
                Inputs::Plain => self.rebuilt(board, persp, &Plain),
                Inputs::Mirrored => self.rebuilt(board, persp, &Mirrored),
                Inputs::Bucketed => self.rebuilt(board, persp, &Bucketed),
            };
        }
        acc
    }

    /// The child of `parent` by the pieces a move changed, as `update_into` writes it. `board` is
    /// the position the move left, which names each king's square.
    #[must_use]
    pub fn update(
        &self,
        parent: &Accumulator<H>,
        dirty: &DirtyPieces,
        board: &Board,
    ) -> Accumulator<H> {
        let mut child = *parent;
        self.update_into(parent, dirty, board, &mut child);
        child
    }

    /// `update` written into `child`, whatever it held, so a search's stack is never copied twice.
    /// The layout is matched once and each arm runs its own copy of the loop, so no piece pays
    /// for a layout the net does not have.
    pub fn update_into(
        &self,
        parent: &Accumulator<H>,
        dirty: &DirtyPieces,
        board: &Board,
        child: &mut Accumulator<H>,
    ) {
        match self.inputs() {
            Inputs::Plain => self.rebuilding(parent, dirty, board, child, &Plain),
            Inputs::Mirrored => self.rebuilding(parent, dirty, board, child, &Mirrored),
            Inputs::Bucketed => self.rebuilding(parent, dirty, board, child, &Bucketed),
        }
    }

    /// `update_into` under one layout, a perspective whose king crossed rebuilt from the board.
    fn rebuilding<L: Layout>(
        &self,
        parent: &Accumulator<H>,
        dirty: &DirtyPieces,
        board: &Board,
        child: &mut Accumulator<H>,
        layout: &L,
    ) {
        self.updated(parent, dirty, board, child, layout, |persp, sums| {
            *sums = self.rebuilt(board, persp, layout);
        });
    }

    /// `update_into` for a search's stack: under king buckets a perspective whose king crossed is
    /// refreshed from `cache`, to the same sums. Without buckets it is rebuilt from the board, as
    /// kings then cross mostly on boards of a few pieces, where the rebuild is the cheaper.
    fn update_cached(
        &self,
        parent: &Accumulator<H>,
        dirty: &DirtyPieces,
        board: &Board,
        child: &mut Accumulator<H>,
        cache: &mut Cache<H>,
    ) {
        if self.inputs() == Inputs::Bucketed {
            self.refreshing(parent, dirty, board, child, cache);
        } else {
            self.update_into(parent, dirty, board, child);
        }
    }

    /// The bucketed layout's update with its refreshes made from `cache`. Never inlined, so a net
    /// without buckets runs the code it ran before there was a cache.
    #[inline(never)]
    fn refreshing(
        &self,
        parent: &Accumulator<H>,
        dirty: &DirtyPieces,
        board: &Board,
        child: &mut Accumulator<H>,
        cache: &mut Cache<H>,
    ) {
        self.updated(parent, dirty, board, child, &Bucketed, |persp, sums| {
            self.refreshed(board, persp, &Bucketed, cache, sums);
        });
    }

    /// One update under one layout. A perspective whose own king `crossed` is handed to `refresh`;
    /// any other is moved by every subtraction before any addition, as a DFRC castle can empty and
    /// fill one square.
    fn updated<L: Layout>(
        &self,
        parent: &Accumulator<H>,
        dirty: &DirtyPieces,
        board: &Board,
        child: &mut Accumulator<H>,
        layout: &L,
        mut refresh: impl FnMut(Colour, &mut [i16; H]),
    ) {
        for persp in COLOURS {
            let sums = &mut child.sums[persp.index()];
            let own = Piece::new(persp, PieceType::King);
            let crossed = dirty.as_slice().iter().any(|d| {
                d.piece == own
                    && matches!(
                        (d.from.get(), d.to.get()),
                        (Some(from), Some(to)) if layout.crossed(persp, from, to)
                    )
            });
            if crossed {
                refresh(persp, sums);
                continue;
            }
            let king = board.king_square(persp);
            let (mut removed, mut added) = ([0; MAX_DIRTY], [0; MAX_DIRTY]);
            let (mut r, mut a) = (0, 0);
            for d in dirty.as_slice() {
                if let Some(from) = d.from.get() {
                    removed[r] = layout.index(persp, king, d.piece, from);
                    r += 1;
                }
                if let Some(to) = d.to.get() {
                    added[a] = layout.index(persp, king, d.piece, to);
                    a += 1;
                }
            }
            self.moved(
                &parent.sums[persp.index()],
                sums,
                &removed[..r],
                &added[..a],
            );
        }
    }

    /// One perspective's lanes `BLOCK` at a time, each read from the parent, taken down by every
    /// removed row before any added row and written once, so a lane stays within the board.
    /// Never inlined, so that CI can find it in a release binary and check that it is vector code.
    #[inline(never)]
    fn moved(&self, parent: &[i16; H], child: &mut [i16; H], removed: &[usize], added: &[usize]) {
        const { assert!(H.is_multiple_of(BLOCK), "a width of whole blocks") };
        // A row past the layout's own is a zero row in a narrower layout's net, and so a wrong sum
        // that no index check would catch.
        debug_assert!(
            removed
                .iter()
                .chain(added)
                .all(|&row| row < self.inputs().rows()),
            "a row outside the layout's"
        );
        // A quiet move and a capture each run as one pass over rows found once, where the blocks
        // below find every row again in each. Only past `WIDE` lanes: at `WIDE` the pass measured
        // slower on arm64.
        if H > WIDE {
            match (removed, added) {
                (&[out], &[into]) => {
                    let (out, into) = (&self.weights[out], &self.weights[into]);
                    for ((to, &from), (&out, &into)) in
                        child.iter_mut().zip(parent).zip(out.iter().zip(into))
                    {
                        *to = from - out + into;
                    }
                    return;
                }
                (&[out, taken], &[into]) => {
                    let (out, taken) = (&self.weights[out], &self.weights[taken]);
                    let into = &self.weights[into];
                    for (((to, &from), (&out, &taken)), &into) in child
                        .iter_mut()
                        .zip(parent)
                        .zip(out.iter().zip(taken))
                        .zip(into)
                    {
                        *to = from - out - taken + into;
                    }
                    return;
                }
                _ => {}
            }
        }
        let (from, _) = parent.as_chunks::<BLOCK>();
        let (to, _) = child.as_chunks_mut::<BLOCK>();
        for (at, (from, to)) in from.iter().zip(to).enumerate() {
            let mut block = *from;
            for &row in removed {
                let (rows, _) = self.weights[row].as_chunks::<BLOCK>();
                for (s, &w) in block.iter_mut().zip(&rows[at]) {
                    *s -= w;
                }
            }
            for &row in added {
                let (rows, _) = self.weights[row].as_chunks::<BLOCK>();
                for (s, &w) in block.iter_mut().zip(&rows[at]) {
                    *s += w;
                }
            }
            *to = block;
        }
    }

    /// One perspective's sums from the copy saved for its king's half and bucket: the pieces that
    /// left since are taken down before those that came are added, so no lane holds more than a
    /// board's pieces, and the copy is left holding this board.
    fn refreshed<L: Layout>(
        &self,
        board: &Board,
        persp: Colour,
        layout: &L,
        cache: &mut Cache<H>,
        sums: &mut [i16; H],
    ) {
        let king = board.king_square(persp);
        let slot = usize::from(mirrors(king)) * KING_BUCKETS + king_bucket(persp, king);
        let saved = &mut cache.saved[persp.index()][slot];
        let (mut removed, mut added) = ([0; MAX_PIECES], [0; MAX_PIECES]);
        let (mut r, mut a) = (0, 0);
        for piece in Piece::ALL {
            let now = board.pieces(piece.colour(), piece.piece_type());
            let was = core::mem::replace(&mut saved.placement[piece.index()], now);
            for sq in was & !now {
                removed[r] = layout.index(persp, king, piece, sq);
                r += 1;
            }
            for sq in now & !was {
                added[a] = layout.index(persp, king, piece, sq);
                a += 1;
            }
        }
        self.moved(&saved.sums, sums, &removed[..r], &added[..a]);
        saved.sums = *sums;
    }

    /// One perspective's sums from every piece on the board.
    fn rebuilt<L: Layout>(&self, board: &Board, persp: Colour, layout: &L) -> [i16; H] {
        let king = board.king_square(persp);
        let mut sums = self.bias;
        for sq in board.occupied() {
            if let Some(piece) = board.piece_at(sq) {
                self.add(&mut sums, layout.index(persp, king, piece, sq));
            }
        }
        sums
    }

    fn add(&self, sums: &mut [i16; H], index: usize) {
        debug_assert!(index < self.inputs().rows(), "a row outside the layout's");
        for (s, &w) in sums.iter_mut().zip(&self.weights[index]) {
            *s += w;
        }
    }
}

/// One accumulator a ply, allocated once and never resized, its cursor kept in step with the
/// board's by whoever makes and unmakes the moves.
pub struct AccumulatorStack<const H: usize = HIDDEN> {
    stack: Box<[Accumulator<H>; MAX_PLY + 1]>,
    top: usize,
    /// What a perspective is refreshed from when its king crosses; it holds boards this stack saw.
    cache: Cache<H>,
}

impl<const H: usize> AccumulatorStack<H> {
    #[must_use]
    pub fn new(net: &Network<H>, board: &Board) -> AccumulatorStack<H> {
        let root = net.refresh(board);
        let stack: Box<[Accumulator<H>; MAX_PLY + 1]> = vec![root; MAX_PLY + 1]
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!("a vector of MAX_PLY + 1 is MAX_PLY + 1 long"));
        AccumulatorStack {
            stack,
            top: 0,
            cache: Cache::new(net),
        }
    }

    #[must_use]
    pub fn current(&self) -> &Accumulator<H> {
        &self.stack[self.top]
    }

    /// # Panics
    ///
    /// Past `MAX_PLY` plies, which the search's own bound keeps it from reaching.
    pub fn push(&mut self, net: &Network<H>, dirty: &DirtyPieces, board: &Board) {
        let (parents, children) = self.stack.split_at_mut(self.top + 1);
        let cache = &mut self.cache;
        net.update_cached(&parents[self.top], dirty, board, &mut children[0], cache);
        self.top += 1;
    }

    /// A null move changes no piece, so the child is the parent.
    ///
    /// # Panics
    ///
    /// Past `MAX_PLY` plies.
    pub fn push_unchanged(&mut self) {
        self.stack[self.top + 1] = self.stack[self.top];
        self.top += 1;
    }

    /// # Panics
    ///
    /// Below the root, which a make and unmake in step never reach.
    pub fn pop(&mut self) {
        self.top -= 1;
    }

    /// The board a `position` command or a played game move leaves becomes the new root. The saved
    /// copies start again with it, since the net they were summed with may have changed.
    pub fn reset(&mut self, net: &Network<H>, board: &Board) {
        self.top = 0;
        self.stack[0] = net.refresh(board);
        self.cache = Cache::new(net);
    }

    #[must_use]
    pub fn depth(&self) -> usize {
        self.top
    }
}
