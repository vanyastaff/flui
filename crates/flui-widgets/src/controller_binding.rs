//! The controller a widget uses: the one its caller gives, or one of its own.

/// Ownership slot for a widget controller or handle that may either be
/// caller-supplied (`External`) or lazily owned by state (`Owned`).
///
/// Reconciling through [`Self::reconcile`] handles all four transitions
/// (`Owned <-> External`, `External(A) -> External(B)`, `Owned -> Owned`)
/// exhaustively so `Some -> None` detaches cannot be forgotten.
#[derive(Debug)]
pub(crate) enum ControllerBinding<T> {
    Owned(T),
    External(T),
}

/// Outcome of reconciling a [`ControllerBinding`] against a rebuilt view's
/// `Option<T>`.
#[derive(Debug)]
pub(crate) enum BindingChange<T> {
    Unchanged,
    Replaced {
        #[expect(
            dead_code,
            reason = "carried for callers that retire or dispose the outgoing controller"
        )]
        outgoing: T,
        #[expect(
            dead_code,
            reason = "carried for callers that dispose only owned controllers"
        )]
        was_owned: bool,
    },
}

impl<T> ControllerBinding<T> {
    pub(crate) fn mount(external: Option<T>, make_owned: impl FnOnce() -> T) -> Self {
        match external {
            Some(c) => Self::External(c),
            None => Self::Owned(make_owned()),
        }
    }

    pub(crate) fn get(&self) -> &T {
        match self {
            Self::Owned(c) | Self::External(c) => c,
        }
    }

    pub(crate) fn into_inner(self) -> T {
        match self {
            Self::Owned(c) | Self::External(c) => c,
        }
    }

    #[must_use]
    pub(crate) fn reconcile(
        &mut self,
        new_external: Option<T>,
        same: impl FnOnce(&T, &T) -> bool,
        make_owned: impl FnOnce(&T) -> T,
    ) -> BindingChange<T> {
        let next = match (&*self, new_external) {
            (Self::Owned(_), None) => return BindingChange::Unchanged,
            (Self::External(cur), Some(ext)) if same(cur, &ext) => return BindingChange::Unchanged,
            (_, Some(ext)) => Self::External(ext),
            (Self::External(cur), None) => Self::Owned(make_owned(cur)),
        };
        let was_owned = matches!(self, Self::Owned(_));
        let outgoing = std::mem::replace(self, next).into_inner();
        BindingChange::Replaced {
            outgoing,
            was_owned,
        }
    }
}
