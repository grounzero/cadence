// SPDX-License-Identifier: GPL-3.0-or-later

//! The first layer's sums for each perspective, and the stack of them a search keeps, one entry for
//! each ply. A move's few changed pieces are subtracted from and added to the parent's sums, unless
//! the king's move changes the row of every piece, and then the sums are built again.

use cadence_core::bitboard::Bitboard;
use cadence_core::features::KING_BUCKETS;
use cadence_core::features::{
    bucketed_feature_index, feature_index, king_bucket, mirrored_feature_index, mirrors,
};
use cadence_core::position::Board;
use cadence_core::{Colour, DirtyPieces, MAX_DIRTY, MAX_PLY, Piece, PieceType, Square};

use crate::net::{HIDDEN, Inputs, Network, WIDE};

/// `sums` is indexed by the perspective's colour, and each of its `H` values is called a lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(64))]
pub struct Accumulator<const H: usize = HIDDEN> {
    pub sums: [[i16; H]; 2],
}

const COLOURS: [Colour; 2] = [Colour::White, Colour::Black];

/// How one input layout picks the first-layer row of a piece. `crossed` is true when the move of a
/// perspective's own king changes the row of every piece, so that its sums cannot be updated piece
/// by piece.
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

/// How many lanes an update changes in one pass, which fill eight 256-bit registers. Every width a
/// net is built at must be a whole number of these.
const BLOCK: usize = 128;

/// A board holds at most 32 pieces, so bringing a saved copy up to date removes at most this many
/// rows and adds at most this many.
const MAX_PIECES: usize = 32;

/// `sums` must always be the sums of the pieces in `placement`, because `refreshed` changes only
/// what differs from them. It starts on a cache line, so that no wide read of `sums` has to fetch
/// two.
#[derive(Clone)]
#[repr(C, align(64))]
struct Saved<const H: usize> {
    sums: [i16; H],
    placement: [Bitboard; Piece::ALL.len()],
}

/// Keeps the last sums made for each half and bucket a king can stand in, so that building them
/// again changes only the pieces that differ. Integer sums are exact, so the result is the same as
/// adding up the whole board.
struct Cache<const H: usize> {
    saved: Box<[[Saved<H>; 2 * KING_BUCKETS]; 2]>,
}

impl<const H: usize> Cache<H> {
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
    /// Adds up the whole board. Every update must give exactly the sums this gives.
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

    /// `board` is the position after the move, from which each king's square is read.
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

    /// As `update`, but overwrites `child`, so that a search does not copy its sums twice. The
    /// layout is matched here and not inside the loop, so that no piece pays for a layout the net
    /// does not have.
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

    /// With king buckets, sums that must be built again start from `cache`. Without buckets they
    /// are added up from the board.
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

    /// Never inlined, so that the code compiled for a net without king buckets is the same as if
    /// there were no cache.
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

    /// A perspective whose own king `crossed` goes to `refresh`, because the rows of all its pieces
    /// have changed.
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

    /// Every removed row must be subtracted before any added row is added, so that a lane never
    /// holds more rows than a board has pieces, which is all the load check allows for. Never
    /// inlined, because CI looks for this function in the release binary to check that it is vector
    /// code.
    #[inline(never)]
    fn moved(&self, parent: &[i16; H], child: &mut [i16; H], removed: &[usize], added: &[usize]) {
        const { assert!(H.is_multiple_of(BLOCK), "a width of whole blocks") };
        // The rows past a smaller layout's own are zero, so reading one would give a wrong sum that
        // no index check would catch.
        debug_assert!(
            removed
                .iter()
                .chain(added)
                .all(|&row| row < self.inputs().rows()),
            "a row outside the layout's"
        );
        // A quiet move or a capture takes one pass over rows looked up once, where the loop below
        // looks every row up again for each block. This is only for nets wider than `WIDE`, because
        // at `WIDE` it measured slower on arm64.
        if H > WIDE {
            match (removed, added) {
                (&[out], &[into]) => {
                    let (out, into) = (&self.weights[out].0, &self.weights[into].0);
                    for ((to, &from), (&out, &into)) in
                        child.iter_mut().zip(parent).zip(out.iter().zip(into))
                    {
                        *to = from - out + into;
                    }
                    return;
                }
                (&[out, taken], &[into]) => {
                    let (out, taken) = (&self.weights[out].0, &self.weights[taken].0);
                    let into = &self.weights[into].0;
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
                let (rows, _) = self.weights[row].0.as_chunks::<BLOCK>();
                for (s, &w) in block.iter_mut().zip(&rows[at]) {
                    *s -= w;
                }
            }
            for &row in added {
                let (rows, _) = self.weights[row].0.as_chunks::<BLOCK>();
                for (s, &w) in block.iter_mut().zip(&rows[at]) {
                    *s += w;
                }
            }
            *to = block;
        }
    }

    /// Starts from the sums saved for the king's half and bucket and changes only the pieces that
    /// differ. The saved sums and pieces must both be left as this board's, or the next use would
    /// start from a mismatch.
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
        for (s, &w) in sums.iter_mut().zip(&self.weights[index].0) {
            *s += w;
        }
    }
}

/// One accumulator for each ply, allocated once. Whoever makes and unmakes the moves must push and
/// pop in step with the board.
pub struct AccumulatorStack<const H: usize = HIDDEN> {
    stack: Box<[Accumulator<H>; MAX_PLY + 1]>,
    top: usize,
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
    /// If this would go past `MAX_PLY` plies, which the search's own limit prevents.
    pub fn push(&mut self, net: &Network<H>, dirty: &DirtyPieces, board: &Board) {
        let (parents, children) = self.stack.split_at_mut(self.top + 1);
        let cache = &mut self.cache;
        net.update_cached(&parents[self.top], dirty, board, &mut children[0], cache);
        self.top += 1;
    }

    /// For a null move, which changes no piece.
    ///
    /// # Panics
    ///
    /// If this would go past `MAX_PLY` plies.
    pub fn push_unchanged(&mut self) {
        self.stack[self.top + 1] = self.stack[self.top];
        self.top += 1;
    }

    /// # Panics
    ///
    /// If called at the root, in a build with overflow checks. That cannot happen while every pop
    /// follows its own push.
    pub fn pop(&mut self) {
        self.top -= 1;
    }

    /// Makes `board` the new root. The saved copies start again too, because `net` may not be the
    /// one they were summed with.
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
