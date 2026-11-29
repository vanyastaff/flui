//! The image a development build's tree adopts into between reassembles (ADR-0394 §2).

use std::fmt;
use std::rc::Rc;

use crate::dev_reload::{Adoptions, ImageCode};

/// The code of the image of the UI runtime's version, as the last reassemble to a version was
/// lent it, and what the tree did since with each element it found behind as it updated or
/// mounted one.
///
/// A reassemble adopts the tree it marks; this is how an element found behind after that pass
/// is adopted too: one a retained closure of an earlier image built, a kept-alive or lazily built
/// child, a presentation that builds later.
#[derive(Default)]
pub(crate) struct KeptImage {
    /// `None` until a reassemble to a version lends one, and in a build without `reload`.
    pub(crate) image: Option<Rc<dyn ImageCode>>,
    /// What was done with the elements found behind since the last drain.
    pub(crate) adoptions: Adoptions,
}

impl fmt::Debug for KeptImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptImage")
            .field("image", &self.image.is_some())
            .field("adoptions", &self.adoptions)
            .finish()
    }
}
