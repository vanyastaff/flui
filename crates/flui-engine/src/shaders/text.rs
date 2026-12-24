//! The WGSL of one shader module, held as the pieces it is made of.

use std::{borrow::Cow, fmt};

/// The WGSL a pipeline compiles as one module: a piece of text, or an assembly of other texts,
/// one after the other.
///
/// Every shader is linked into every application, and the assemblies share most of what they
/// are made of: each shader that cuts its draws begins with the same distance fields. So an
/// assembly names its pieces and does not copy them: a piece is in the binary once, whatever
/// number of assemblies hold it, and [`Self::wgsl`] joins them where a device compiles the
/// module.
///
/// Two texts are equal when they are the same pieces grouped alike, which is what
/// [`ShaderModules`] finds a compiled module by.
///
/// [`ShaderModules`]: crate::device::shader_modules::ShaderModules
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShaderText {
    /// One text, as it is linked into the binary.
    Piece(&'static str),
    /// Texts one after the other.
    Assembly(&'static [ShaderText]),
}

impl ShaderText {
    /// The whole text: a piece as it is, the pieces of an assembly joined in a new string.
    pub(crate) fn wgsl(self) -> Cow<'static, str> {
        match self {
            Self::Piece(text) => Cow::Borrowed(text),
            Self::Assembly(_) => Cow::Owned(self.to_string()),
        }
    }
}

/// Writes the whole text.
impl fmt::Display for ShaderText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Piece(text) => f.write_str(text),
            Self::Assembly(texts) => texts.iter().try_for_each(|text| text.fmt(f)),
        }
    }
}
