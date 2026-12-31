//! [`WidgetsLocalizations`] and [`DefaultWidgetsLocalizations`] — localized
//! resources for the lowest levels of the widget catalog.

use std::any::Any;
use std::fmt;

use flui_foundation::TextDirection;

use crate::StandardMenu;

/// Interface for localized resource values consumed by the lowest levels of
/// the widget catalog (reorderable-list semantics labels, text-editing menu
/// labels, and the resolved reading [`TextDirection`] for a locale).
///
/// A `WidgetsLocalizations` implementation is what a [`LocalizationsDelegate`]
/// (see the sibling `localizations` module) produces for a given
/// [`Locale`](flui_platform::Locale); [`Localizations::of`] retrieves
/// it by (trait-object) type from the ambient scope.
///
/// Every string is required, so a new locale states each of its strings,
/// delegating to [`DefaultWidgetsLocalizations`] for the ones it keeps in
/// English, instead of inheriting English silently.
///
/// [`LocalizationsDelegate`]: crate::LocalizationsDelegate
/// [`Localizations::of`]: crate::Localizations::of
pub trait WidgetsLocalizations: Any + fmt::Debug {
    /// The reading direction for text in this locale.
    fn text_direction(&self) -> TextDirection;

    /// Semantics label to reorder an item to the start of a reorderable list.
    fn reorder_item_to_start(&self) -> &'static str;
    /// Semantics label to reorder an item to the end of a reorderable list.
    fn reorder_item_to_end(&self) -> &'static str;
    /// Semantics label to reorder an item one space up a reorderable list.
    fn reorder_item_up(&self) -> &'static str;
    /// Semantics label to reorder an item one space down a reorderable list.
    fn reorder_item_down(&self) -> &'static str;
    /// Semantics label to reorder an item one space left in a reorderable list.
    fn reorder_item_left(&self) -> &'static str;
    /// Semantics label to reorder an item one space right in a reorderable list.
    fn reorder_item_right(&self) -> &'static str;

    /// Semantics label announced when an autocomplete options list becomes
    /// non-empty.
    fn search_results_found(&self) -> &'static str;
    /// Semantics label announced when an autocomplete options list becomes
    /// empty.
    fn no_results_found(&self) -> &'static str;

    /// Label for "copy" edit buttons and menu items.
    fn copy_button_label(&self) -> &'static str;
    /// Label for "cut" edit buttons and menu items.
    fn cut_button_label(&self) -> &'static str;
    /// Label for "paste" edit buttons and menu items.
    fn paste_button_label(&self) -> &'static str;
    /// Label for "select all" edit buttons and menu items, and of the
    /// checkbox in a table's heading that selects every row.
    fn select_all_button_label(&self) -> &'static str;
    /// Label of the menu item that teaches a misspelled word to the system's dictionary.
    fn add_to_dictionary_button_label(&self) -> &'static str;
    /// Label of the menu item that takes a misspelled word for right until the application
    /// ends.
    fn ignore_spelling_button_label(&self) -> &'static str;
    /// Label for "look up" edit buttons and menu items.
    fn look_up_button_label(&self) -> &'static str;
    /// Label for "search web" edit buttons and menu items.
    fn search_web_button_label(&self) -> &'static str;
    /// Label for "share" edit buttons and menu items.
    fn share_button_label(&self) -> &'static str;
    /// Label of a toolbar's button that shows the commands its row has no
    /// room for.
    fn more_button_label(&self) -> &'static str;
    /// Label of a button that goes back: a toolbar's button that leaves the
    /// commands it showed and returns to its row, and a page's back button
    /// (Flutter 3.50.1's `MaterialLocalizations.backButtonTooltip`, which both
    /// read, "Back" in English).
    fn back_button_label(&self) -> &'static str;
    /// Label of the button that opens a page's drawer (Flutter 3.50.4's
    /// `MaterialLocalizations.openAppDrawerTooltip`).
    fn open_navigation_menu_label(&self) -> &'static str;
    /// Tooltip and accessible name of the button that deletes the item it sits
    /// in, such as a chip's delete button (Flutter 3.50.1's
    /// `MaterialLocalizations.deleteButtonTooltip` in
    /// `packages/flutter/lib/src/material/material_localizations.dart:69`, "Delete" in English).
    fn delete_button_tooltip(&self) -> &'static str;

    /// The accessibility hint for an unselected radio button.
    fn radio_button_unselected_label(&self) -> &'static str;

    /// Label of the control that opens an item's context menu, naming the
    /// item when `target` does ("Actions for Alice"), or a generic one
    /// without it.
    fn context_menu_button_label(&self, target: Option<&str>) -> String;
    /// Semantics label of a page view showing `page` (1-based) of
    /// `page_count`.
    fn page_label(&self, page: usize, page_count: usize) -> String;
    /// Semantics label of the adjustable position control every scroll view
    /// publishes for assistive technology.
    fn scroll_position_label(&self) -> &'static str;
    /// Semantics label of a carousel's control that pauses its autoplay.
    fn autoplay_pause_label(&self) -> &'static str;
    /// Semantics label of a carousel's control that resumes its paused autoplay.
    fn autoplay_resume_label(&self) -> &'static str;
    /// Semantics label of a caption button that minimizes the window.
    fn minimize_window_label(&self) -> &'static str;
    /// Semantics label of a caption button that maximizes the window.
    fn maximize_window_label(&self) -> &'static str;
    /// Semantics label of a caption button that restores a maximized window.
    fn restore_window_label(&self) -> &'static str;
    /// Semantics label of a caption button that closes the window.
    fn close_window_label(&self) -> &'static str;
    /// Semantics label of a dismissible modal route's barrier, the control
    /// that closes a dialog without a pointer.
    fn modal_barrier_dismiss_label(&self) -> &'static str;
    /// Semantics label of the barrier behind an open popup menu.
    fn menu_dismiss_label(&self) -> &'static str;
    /// The title of `menu` in a [`MenuBar`](crate::MenuBar).
    fn menu_title(&self, menu: StandardMenu) -> &'static str;
    /// Semantics label of the checkbox that selects data row `row` (1-based,
    /// below the heading) of a table. Flutter 3.50.1's `DataTable` leaves its
    /// row checkboxes unnamed (`_buildCheckbox`); the heading's checkbox is
    /// named by [`select_all_button_label`](Self::select_all_button_label).
    fn select_row_label(&self, row: usize) -> String;
    /// What assistive technology hears after an item moved in a reorderable
    /// list: the item, when it is named, at `position` (1-based) of `count`.
    fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String;
}

/// US English localizations for the widgets library — the only locale FLUI
/// ships resource strings for today.
///
/// Always [`TextDirection::Ltr`]; only
/// [`GlobalWidgetsLocalizations`](super::GlobalWidgetsLocalizations)
/// resolves RTL locales.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultWidgetsLocalizations;

impl WidgetsLocalizations for DefaultWidgetsLocalizations {
    fn text_direction(&self) -> TextDirection {
        TextDirection::Ltr
    }

    fn reorder_item_to_start(&self) -> &'static str {
        "Move to the start"
    }
    fn reorder_item_to_end(&self) -> &'static str {
        "Move to the end"
    }
    fn reorder_item_up(&self) -> &'static str {
        "Move up"
    }
    fn reorder_item_down(&self) -> &'static str {
        "Move down"
    }
    fn reorder_item_left(&self) -> &'static str {
        "Move left"
    }
    fn reorder_item_right(&self) -> &'static str {
        "Move right"
    }

    fn copy_button_label(&self) -> &'static str {
        "Copy"
    }
    fn cut_button_label(&self) -> &'static str {
        "Cut"
    }
    fn paste_button_label(&self) -> &'static str {
        "Paste"
    }
    fn select_all_button_label(&self) -> &'static str {
        "Select all"
    }
    fn add_to_dictionary_button_label(&self) -> &'static str {
        "Add to dictionary"
    }
    fn ignore_spelling_button_label(&self) -> &'static str {
        "Ignore"
    }
    fn look_up_button_label(&self) -> &'static str {
        "Look Up"
    }
    fn search_web_button_label(&self) -> &'static str {
        "Search Web"
    }
    fn share_button_label(&self) -> &'static str {
        "Share"
    }
    fn more_button_label(&self) -> &'static str {
        "More"
    }
    fn back_button_label(&self) -> &'static str {
        "Back"
    }
    fn open_navigation_menu_label(&self) -> &'static str {
        "Open navigation menu"
    }
    fn delete_button_tooltip(&self) -> &'static str {
        "Delete"
    }

    fn radio_button_unselected_label(&self) -> &'static str {
        "Not selected"
    }

    fn search_results_found(&self) -> &'static str {
        "Search results found"
    }

    fn no_results_found(&self) -> &'static str {
        "No results found"
    }

    fn context_menu_button_label(&self, target: Option<&str>) -> String {
        match target {
            Some(target) => format!("Actions for {target}"),
            None => "More actions".to_owned(),
        }
    }

    fn page_label(&self, page: usize, page_count: usize) -> String {
        format!("Page {page} of {page_count}")
    }

    fn scroll_position_label(&self) -> &'static str {
        "Scroll position"
    }

    fn autoplay_pause_label(&self) -> &'static str {
        "Pause autoplay"
    }

    fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String {
        match item {
            Some(item) => format!("Moved {item} to position {position} of {count}"),
            None => format!("Moved to position {position} of {count}"),
        }
    }

    fn autoplay_resume_label(&self) -> &'static str {
        "Resume autoplay"
    }

    fn minimize_window_label(&self) -> &'static str {
        "Minimize"
    }

    fn maximize_window_label(&self) -> &'static str {
        "Maximize"
    }

    fn restore_window_label(&self) -> &'static str {
        "Restore"
    }

    fn close_window_label(&self) -> &'static str {
        "Close"
    }

    fn modal_barrier_dismiss_label(&self) -> &'static str {
        "Dismiss"
    }

    fn menu_dismiss_label(&self) -> &'static str {
        "Dismiss menu"
    }

    fn menu_title(&self, menu: StandardMenu) -> &'static str {
        match menu {
            StandardMenu::File => "File",
            StandardMenu::Edit => "Edit",
            StandardMenu::View => "View",
            StandardMenu::Window => "Window",
            StandardMenu::Help => "Help",
        }
    }

    fn select_row_label(&self, row: usize) -> String {
        format!("Select row {row}")
    }
}
