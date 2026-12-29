//! Where a phrase stands beside the baseline of its line.

/// Text off the baseline of its line: the 2 of x², the 2 of H₂O, a phrase moved by hand.
///
/// A script makes no line higher that is as high as its font asks, so a footnote mark does not part
/// the lines of a paragraph. A shift by hand makes one higher once it lifts the text out of it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum BaselineShift {
    /// Raised and drawn smaller, by what the font says of its superscripts.
    Superscript,
    /// Lowered and drawn smaller, by what the font says of its subscripts.
    Subscript,
    /// Raised by so many of its font size, or lowered where that is negative, and drawn as large
    /// as it is. `Em(0.0)` stands on the baseline, whatever the enclosing style says.
    Em(f64),
}
