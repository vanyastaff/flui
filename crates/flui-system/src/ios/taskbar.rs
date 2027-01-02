//! The launcher entry as the count on the application's icon, the one part
//! iOS has. The system shows it once the user let the application notify them
//! (`Notifications::ask` asks for the badge too) and says nothing otherwise,
//! so it is not confirmed.

use crate::taskbar::TaskbarCapabilities;

/// What the icon shows: the count alone, where the user allows it.
const HONOURED: TaskbarCapabilities = TaskbarCapabilities::new(false, false, true, false);

/// The number the icon carries for `count`: zero takes it down, which is what
/// no count is.
fn badge(count: Option<u64>) -> isize {
    count.map_or(0, |count| isize::try_from(count).unwrap_or(isize::MAX))
}

#[cfg(target_os = "ios")]
pub(crate) use uikit::{IconBadge, ShownCount};

#[cfg(target_os = "ios")]
mod uikit {
    use std::cell::Cell;
    use std::rc::Rc;

    use objc2::MainThreadMarker;
    use objc2_ui_kit::UIApplication;

    use super::{HONOURED, badge};
    use crate::apple::notifications::set_badge;
    use crate::taskbar::{EntryState, TaskbarBackend, TaskbarCapabilities};

    /// [`TaskbarBackend`] over the application's icon.
    pub(crate) struct IconBadge {
        pub(crate) mtm: MainThreadMarker,
        /// The number last put there by the runtime. A change of the progress
        /// leaves it alone, and on iOS 15 with it the notifications shown.
        pub(crate) shown: Rc<ShownCount>,
    }

    /// The number on the icon as this runtime left it, `None` before the
    /// first.
    #[derive(Default)]
    pub(crate) struct ShownCount(Cell<Option<isize>>);

    impl TaskbarBackend for IconBadge {
        fn show(&self, state: EntryState) {
            let count = badge(state.count);
            let application = UIApplication::sharedApplication(self.mtm);
            // The first time the icon may carry an earlier process's count.
            #[expect(deprecated, reason = "nothing newer reads it at once")]
            let before = (self.shown.0.replace(Some(count)))
                .unwrap_or_else(|| application.applicationIconBadgeNumber());
            if before == count || set_badge(count) {
                return;
            }
            // On iOS 15 a zero takes the shown notifications down too.
            #[expect(deprecated, reason = "iOS 15 has no other")]
            application.setApplicationIconBadgeNumber(count);
        }

        fn honours(&self) -> TaskbarCapabilities {
            HONOURED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HONOURED, badge};
    use crate::taskbar::TaskbarCapabilities;

    #[test]
    fn the_icon_carries_the_count_and_says_nothing_else_is_shown() {
        assert_eq!(badge(None), 0);
        assert_eq!(badge(Some(3)), 3);
        assert_eq!(badge(Some(u64::MAX)), isize::MAX);
        assert_eq!(
            HONOURED,
            TaskbarCapabilities::new(false, false, true, false)
        );
    }
}
