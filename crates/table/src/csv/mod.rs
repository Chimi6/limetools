//! CSV: any single-byte separator, quotes doubled inside quotes.

pub mod read;
pub mod sniff;
pub mod write;

pub use read::{CsvOptions, Notes, Reader};
pub use sniff::{Sniff, sniff};
pub use write::{CsvOut, JsonOut, Writer, formula_like};
