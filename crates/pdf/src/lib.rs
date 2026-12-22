//! limetools `pdf`: editing PDF files. Opening (damaged files, object and
//! cross-reference streams, incremental updates, encryption), page
//! operations (copy across documents, reorder, rotate, delete, insert,
//! boxes), drawing (text in the standard 14 fonts or embedded TrueType and
//! OpenType subsets, JPEG and PNG images, shapes and SVG paths with
//! opacity and blend modes), metadata (Info and XMP), and saving as a
//! compact full rewrite with object streams, optionally encrypted with
//! AES-256. From 0.2: page text with each glyph's position
//! (`Document::page_text`), true redaction (`Document::redact_page`),
//! metadata scrubbing (`Document::scrub_text`) and compression that keeps
//! pages as pages (`Document::compress`). From 0.3: form fields and
//! bookmarks that come along with copied pages, and filling in and
//! flattening forms (`Document::form`).
//!
//! The content features (text, redaction, scrubbing, compression, forms)
//! are the default feature `full`; without it the crate is the core:
//! everything else above, with neither the content interpreter nor a
//! JPEG codec.
//!
//! The object layer is Sublime's (`sublime::io::pdf`), pinned by tag: see
//! `cos` for what is shared and what is here until Sublime exposes it.
//!
//! ```
//! use pdf::{Document, SaveOptions, StandardFont, Color};
//! let mut doc = Document::new();
//! let page = doc.insert_page(0, 200.0, 100.0);
//! let font = doc.standard_font(StandardFont::Helvetica);
//! doc.draw_text(page, "Hello", font, 24.0, 20.0, 40.0, 0.0, Color::BLACK, 1.0).unwrap();
//! let bytes = doc.save(&SaveOptions::default()).unwrap();
//! let again = Document::open(bytes, "").unwrap();
//! assert_eq!(again.page_count(), 1);
//! ```

mod carry;
#[cfg(feature = "full")]
pub mod compress;
#[cfg(feature = "full")]
pub mod content;
pub mod cos;
pub mod crypt;
mod doc;
mod draw;
mod font;
#[cfg(feature = "full")]
mod fonts;
#[cfg(feature = "full")]
mod forms;
pub mod geom;
mod image;
#[cfg(feature = "full")]
mod interp;
#[cfg(feature = "full")]
mod jpeg;
#[cfg(feature = "full")]
mod look;
#[cfg(feature = "full")]
mod raster;
#[cfg(feature = "full")]
mod redact;
mod save;
#[cfg(feature = "full")]
mod scrub;
mod svg;
#[cfg(feature = "full")]
mod text;

pub use carry::{Carried, Extras};
#[cfg(feature = "full")]
pub use compress::{CompressOptions, CompressReport};
pub use crypt::{Permissions, Security};
pub use doc::{Data, Document, PageInfo, Stream, decode_text, encode_text, normalize_rotation};
pub use draw::{Blend, Color, Paint};
pub use font::{FontId, StandardFont};
#[cfg(feature = "full")]
pub use forms::{Field, FieldKind, Filled, Form, Format, Widget};
pub use image::ImageId;
#[cfg(feature = "full")]
pub use redact::{GLYPH_INSET, ImageMode, PathMode, RedactOptions, RedactReport};
pub use save::{Encryption, SaveOptions};
pub use svg::{Segment, parse as parse_svg_path};
#[cfg(feature = "full")]
pub use text::{PageText, TextGlyph};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The bytes are not a PDF.
    NotPdf,
    /// The file is encrypted and the password does not open it.
    Password,
    /// Something this module does not handle.
    Unsupported(String),
    /// The file is damaged past repair.
    Damaged(String),
    /// No page with this index.
    NoPage(usize),
    NoFont,
    NoImage,
    /// No form field with this id.
    NoField,
    Font(String),
    Image(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotPdf => f.write_str("not a PDF"),
            Error::Password => f.write_str("the password does not open this PDF"),
            Error::Unsupported(what) => write!(f, "{what} is not supported"),
            Error::Damaged(what) => write!(f, "the PDF is damaged ({what})"),
            Error::NoPage(i) => write!(f, "there is no page {}", i + 1),
            Error::NoFont => f.write_str("no such font"),
            Error::NoImage => f.write_str("no such image"),
            Error::NoField => f.write_str("no such form field"),
            Error::Font(what) => write!(f, "font: {what}"),
            Error::Image(what) => write!(f, "image: {what}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// A short machine-readable kind, for the JavaScript side.
    pub fn kind(&self) -> &'static str {
        match self {
            Error::NotPdf => "not-pdf",
            Error::Password => "password",
            Error::Unsupported(_) => "unsupported",
            Error::Damaged(_) => "damaged",
            Error::NoPage(_) => "no-page",
            Error::NoFont | Error::NoImage | Error::NoField => "bad-handle",
            Error::Font(_) => "font",
            Error::Image(_) => "image",
        }
    }
}
