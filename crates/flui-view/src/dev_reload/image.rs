//! What a loader of images lends the build owner of one UI runtime (ADR-0394 §2): which code an
//! element runs, and the adopter an image's table holds for a view type.

use std::fmt;
use std::rc::Rc;

/// An address inside the code that implements an element, as the element answers it.
///
/// A loader compares it with the address ranges of the images it mapped. It names code only and
/// is never read through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeAddress(usize);

impl CodeAddress {
    /// The address, for a loader's comparison with the ranges it mapped.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }

    /// The address `address`, as a loader's test states one inside an image it mapped.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub const fn new(address: usize) -> Self {
        Self(address)
    }

    /// An address inside the code monomorphized for `T`, in the image that compiled `T`'s
    /// code: one generic function's instance, which every image instantiates for its own types.
    #[cfg(any(test, flui_dev_reload, feature = "testing"))]
    pub(crate) fn of<T: ?Sized + 'static>() -> Self {
        /// Never called: only its address is taken. Returning `TypeId::of::<T>()` keeps
        /// identical-COMDAT folding (`/OPT:ICF`, `--icf=all`) from merging distinct types'
        /// markers onto one address within an image.
        fn marker<T: ?Sized + 'static>() -> std::any::TypeId {
            std::any::TypeId::of::<T>()
        }
        let marker: fn() -> std::any::TypeId = marker::<T>;
        Self(marker as usize)
    }
}

/// The adopter an image's table holds for one view type: [`adopt`](crate::reload::adopt) of the
/// element that view type mounts, monomorphized in that image.
#[derive(Clone, Copy)]
// One function pointer, so that an all-zero `Option<Adopter>` in an image's table is `None`.
#[repr(transparent)]
pub struct Adopter {
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    adopt: fn(crate::element::ElementKind) -> crate::reload::Adoption,
    #[cfg(not(any(flui_dev_reload, feature = "testing")))]
    _never: std::convert::Infallible,
}

#[cfg(any(flui_dev_reload, feature = "testing"))]
impl Adopter {
    /// The adopter `adopt` is: the entry an image's table holds for a view type, as its loader
    /// resolved it, or `adopt::<E>` itself.
    #[must_use]
    pub const fn new(adopt: fn(crate::element::ElementKind) -> crate::reload::Adoption) -> Self {
        Self { adopt }
    }

    /// Adopt `element` into the image whose adopter this is.
    #[must_use]
    pub fn adopt(self, element: crate::element::ElementKind) -> crate::reload::Adoption {
        (self.adopt)(element)
    }
}

impl fmt::Debug for Adopter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Adopter").finish_non_exhaustive()
    }
}

/// What a loader lends the build owner of one UI runtime, for the image of that runtime's
/// version (ADR-0394 §2), which the loop asks for at a reassemble of that runtime to the version
/// and the runtime's build owner keeps until the next one.
pub trait ImageCode {
    /// Whether an element whose code is at `code` runs the code of this image's version: `true`
    /// for an address in this image, and for one in no image the loader mapped (the development
    /// dylib's, whose code no reload replaces); `false` for one in an earlier image.
    fn is_current(&self, code: CodeAddress) -> bool;

    /// The adopter this image's table holds for the view type named `view`, as
    /// [`core::any::type_name`] names it; `None` when it holds none.
    fn adopter(&self, view: &'static str) -> Option<Adopter>;
}

/// What a reassemble did with the elements that were behind (ADR-0394 §2): the view types of
/// those still behind after it, and the first whose adopt was refused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Adoptions {
    behind: Vec<&'static str>,
    refused: Option<&'static str>,
}

impl Adoptions {
    /// The view types of the elements still running an earlier image's code, each named once,
    /// in the order the reassemble met them.
    #[must_use]
    pub fn behind(&self) -> &[&'static str] {
        &self.behind
    }

    /// The view type of the first element whose adopt was refused (its size or alignment
    /// changed), which only a restart brings onto the new code.
    #[must_use]
    pub const fn refused(&self) -> Option<&'static str> {
        self.refused
    }

    /// An element of `view` stays behind; each view type is named once.
    pub(crate) fn left_behind(&mut self, view: &'static str) {
        if !self.behind.contains(&view) {
            self.behind.push(view);
        }
    }

    /// An element of `view` was refused; it stays behind.
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    pub(crate) fn refuse(&mut self, view: &'static str) {
        self.refused.get_or_insert(view);
        self.left_behind(view);
    }

    /// Fold `other`, the reassemble of another presentation of the same UI runtime, into these:
    /// each view type behind in either is named once, and the first refused stays the first.
    pub fn merge(&mut self, other: Self) {
        for view in other.behind {
            self.left_behind(view);
        }
        if self.refused.is_none() {
            self.refused = other.refused;
        }
    }
}

/// The image a reassemble adopts into (ADR-0394 §2).
#[derive(Clone)]
#[non_exhaustive]
pub enum ReassembleImage {
    /// The one the build owner kept from its last reassemble to a version: for a reassemble the
    /// UI runtime ran on its own command.
    Kept,
    /// The code of the image of the version the reassemble is to, as the reload hook lent it,
    /// which the build owner keeps from now on.
    Lent(Rc<dyn ImageCode>),
    /// A reassemble to a version the hook lent no image for: nothing is adopted, and the build
    /// owner keeps no image, since the one it kept is an earlier version's.
    Without,
}

impl fmt::Debug for ReassembleImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Kept => "Kept",
            Self::Lent(_) => "Lent(..)",
            Self::Without => "Without",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::CodeAddress;

    struct ViewAlpha;
    struct ViewBeta;
    struct ElementGamma<T>(std::marker::PhantomData<T>);

    #[test]
    fn code_address_distinguishes_distinct_types() {
        let alpha = CodeAddress::of::<ViewAlpha>();
        let beta = CodeAddress::of::<ViewBeta>();
        let gamma_alpha = CodeAddress::of::<ElementGamma<ViewAlpha>>();
        let gamma_beta = CodeAddress::of::<ElementGamma<ViewBeta>>();
        assert_ne!(alpha, beta);
        assert_ne!(alpha, gamma_alpha);
        assert_ne!(beta, gamma_beta);
        assert_ne!(gamma_alpha, gamma_beta);
    }
}
