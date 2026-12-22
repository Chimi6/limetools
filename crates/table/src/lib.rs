//! Tables of millions of rows for a browser tool, written from scratch.
//!
//! The rule everything here follows: **a cell is the text the file had.** A
//! type is a *reading* of that text ([`ReadSpec`]), kept beside it for
//! sorting, filtering and arithmetic; what is shown and written is the text,
//! until a step replaces it. A cell its reading cannot handle is a *problem*
//! cell: it keeps its text.
//!
//! - [`csv`]: a streaming reader (any split of the input gives the same
//!   table), a sniffer, and writers for CSV and JSON.
//! - [`number`], [`date`], [`read`], [`guess`]: reading text as values, and
//!   finding out which reading fits every row.
//! - [`Table`]: columns in chunks of 65,536 rows, shared between tables, and
//!   one list of row numbers for the order and the selection.
//! - [`join`], [`group`]: two tables brought together, and one summed up.
//! - [`ops`], [`filter`], [`sort`], [`distinct`], [`stats`]: what steps do.
//!   Everything long is a [`Job`], done a chunk at a time, so the caller can
//!   answer something else in between or stop.
//!
//! Input is hostile by default: nothing here panics on it, and the memory a
//! reader takes is in proportion to the bytes it was given.

pub mod bits;
pub mod column;
pub mod csv;
pub mod date;
pub mod distinct;
pub mod filter;
pub mod group;
pub mod guess;
pub mod hash;
pub mod job;
pub mod join;
pub mod number;
pub mod ops;
pub mod read;
pub mod sort;
pub mod stats;
pub mod text;
pub mod wire;

pub use bits::Bits;
pub use column::{CHUNK, Chunk, ChunkBuilder, Column, Table, TextCol};
pub use job::{Job, Output, Work};
pub use read::{Data, Kind, ReadSpec, Values};

/// Why a call was refused. Bad *data* is never an error: it is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadHandle,
    BadOptions,
    BadProgram,
    /// Past a fixed limit (columns, rows, one cell's size).
    TooLarge,
    NoMemory,
}

pub type Result<T> = core::result::Result<T, Error>;

/// Most columns a table may have (Excel's own limit).
pub const MAX_COLS: usize = 16_384;
/// Most rows.
pub const MAX_ROWS: usize = 100_000_000;
/// The longest cell.
pub const MAX_CELL: usize = 64 << 20;

/// An empty vector with room for `n`, or [`Error::NoMemory`].
pub(crate) fn room<T>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::NoMemory)?;
    Ok(v)
}

/// `n` copies of `x`, or [`Error::NoMemory`].
pub(crate) fn filled<T: Clone>(n: usize, x: T) -> Result<Vec<T>> {
    let mut v = room(n)?;
    v.resize(n, x);
    Ok(v)
}
