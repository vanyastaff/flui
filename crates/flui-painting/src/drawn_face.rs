//! A face whose glyphs say which characters the host is to draw, in place of outlines (ADR-0644 §1).
//!
//! It is a font file as far as a shaper reads one. The table `FLdr` holds the characters of each glyph,
//! so whoever holds the bytes of a face knows that the host draws it, and what.
//!
//! - [`table`]: what `FLdr` holds, and its reader.
//! - [`sfnt`]: the writer of the file.

pub(crate) mod sfnt;
pub(crate) mod table;

pub(crate) use sfnt::{CharBlock, DrawnCluster, DrawnFace, Joining};
pub(crate) use table::{DrawnGlyphs, MAX_CLUSTER};
