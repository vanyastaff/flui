//! [`MenuBar`]: the menus of an application, a strip of titles above the
//! content of its window (ADR-0557).
//!
//! What is written once here is the command: its key, its entry and what it
//! does are one [`GestureCommand`]. Where Flutter's `MenuBar` and
//! `PlatformMenuBar` (flutter/flutter@3.50.3, `material/menu_anchor.dart`,
//! `widgets/platform_menu_bar.dart`) are two widgets whose entries carry
//! callbacks, an entry here performs an intent at the node the user works in,
//! so Copy copies in the field that had the focus.

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::EdgeInsets;
use flui_painting::styling::Color;
use flui_painting::typography::TextStyle;
use flui_platform::menu::BarPlace;
use flui_view::BoxedView;
use flui_view::prelude::*;

use crate::interaction::{GestureCommand, MenuEntry};
use crate::localization::{Message, WidgetsMessages};
use crate::popup_menu::MenuStyle;

mod strip;
mod system;

pub use strip::MenuBarState;

/// The menus of an application around the content of its window.
///
/// It goes above the window's navigator, in
/// [`WidgetsApp::builder`](crate::WidgetsApp::builder), so that every page has
/// it:
///
/// ```no_run
/// # use flui_view::ViewExt;
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::{GestureCommand, MenuBar, MenuEntry, SingleActivator, WidgetsApp};
/// # #[derive(Clone, Debug, flui_widgets::Intent)]
/// # enum File { Open, Save }
/// # let home = Text::new("page");
/// WidgetsApp::new(home).builder(|_ctx, pages| {
///     let command = |key: &str| SingleActivator::character(key);
///     MenuBar::new(pages.expect("the application has pages"))
///         .file([
///             GestureCommand::new("Open…", File::Open).command_key(command("o")).into(),
///             MenuEntry::separator(),
///             GestureCommand::new("Save", File::Save).command_key(command("s")).into(),
///         ])
///         .boxed()
/// })
/// # ;
/// ```
///
/// An application names the places every desktop has, not their arrangement:
/// Settings goes to the end of Edit and Quit to the end of File, and the
/// application's own menus stand between View and Window. A place without
/// entries has no title. On macOS all of them stand in the system's menu bar,
/// where the system keeps Settings and Quit in the application's own menu, and
/// nothing is added to the window
/// ([`WindowCapabilities::menu_bar`](flui_platform::WindowCapabilities::menu_bar)).
///
/// An entry performs its command where the user works: through the
/// [`Actions`](crate::Actions) around the widget that had the focus before the
/// menu took it, then those above it. Where none of them does, or nothing had
/// the focus, the page's own count
/// ([`Actions::of_page`](crate::Actions::of_page)), and an entry that nothing
/// performs there is off. Its key does the same with
/// no menu open,
/// after the focused widget and those above it left the key alone. Of the keys
/// a command names, those that move the focus, activate, dismiss or type are
/// not bound; a chord that edits text goes to the focused field first.
///
/// F10 goes to the first title, and so does Alt tapped on Windows; again, or
/// with a menu open, they leave. Alt with a letter opens the title that begins
/// with it, except on Apple's systems. The arrows go through titles and
/// entries, a letter to the title or the entry that begins with it, and Escape
/// goes back one step.
#[derive(Clone, StatefulView)]
pub struct MenuBar {
    child: BoxedView,
    file: Vec<MenuEntry>,
    edit: Vec<MenuEntry>,
    view: Vec<MenuEntry>,
    window: Vec<MenuEntry>,
    help: Vec<MenuEntry>,
    settings: Option<GestureCommand>,
    quit: Option<GestureCommand>,
    own: Vec<BarMenu>,
    style: Rc<MenuBarStyle>,
    #[view(site)]
    site: CreationSite,
}

/// One menu of the bar.
#[derive(Clone)]
struct BarMenu {
    stands: Stands,
    title: Rc<str>,
    entries: Vec<MenuEntry>,
}

/// Where a menu of the bar stands, or the entry a system with a bar of its own
/// keeps in the application's menu, which is then a [`BarMenu`] for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    At(BarPlace),
    Settings,
    Quit,
}

/// The menus every desktop knows, whose titles the bar says itself in the
/// language of the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StandardMenu {
    /// Documents: open, save, print.
    File,
    /// What changes the content: undo, the clipboard, find.
    Edit,
    /// How the content is shown.
    View,
    /// The windows of the application.
    Window,
    /// How the application is used.
    Help,
}

impl StandardMenu {
    /// The menu's title, a message of the widgets' catalog.
    pub(crate) fn title(self) -> Message {
        match self {
            Self::File => WidgetsMessages::MENU_FILE,
            Self::Edit => WidgetsMessages::MENU_EDIT,
            Self::View => WidgetsMessages::MENU_VIEW,
            Self::Window => WidgetsMessages::MENU_WINDOW,
            Self::Help => WidgetsMessages::MENU_HELP,
        }
    }
}

impl MenuBar {
    /// A bar with no menus around `child`. Without entries it shows nothing.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            file: Vec::new(),
            edit: Vec::new(),
            view: Vec::new(),
            window: Vec::new(),
            help: Vec::new(),
            settings: None,
            quit: None,
            own: Vec::new(),
            style: Rc::default(),
            site: CreationSite::here(),
        }
    }

    /// The entries of the File menu.
    #[must_use]
    pub fn file(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.file = entries.into_iter().collect();
        self
    }

    /// The entries of the Edit menu.
    #[must_use]
    pub fn edit(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.edit = entries.into_iter().collect();
        self
    }

    /// The entries of the View menu.
    #[must_use]
    pub fn view(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.view = entries.into_iter().collect();
        self
    }

    /// The entries of the Window menu.
    #[must_use]
    pub fn window(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.window = entries.into_iter().collect();
        self
    }

    /// The entries of the Help menu, the last one.
    #[must_use]
    pub fn help(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.help = entries.into_iter().collect();
        self
    }

    /// The command that opens the application's settings.
    #[must_use]
    pub fn settings(mut self, command: GestureCommand) -> Self {
        self.settings = Some(command);
        self
    }

    /// The command that quits the application.
    #[must_use]
    pub fn quit(mut self, command: GestureCommand) -> Self {
        self.quit = Some(command);
        self
    }

    /// A menu of the application's own, after those added before it.
    #[must_use]
    pub fn menu(
        mut self,
        title: impl Into<Rc<str>>,
        entries: impl IntoIterator<Item = MenuEntry>,
    ) -> Self {
        self.own.push(BarMenu {
            stands: Stands::At(BarPlace::Own),
            title: title.into(),
            entries: entries.into_iter().collect(),
        });
        self
    }

    /// How the strip and its menus look, in place of the theme-free
    /// [`MenuBarStyle::new`].
    #[must_use]
    pub fn style(mut self, style: MenuBarStyle) -> Self {
        self.style = Rc::new(style);
        self
    }

    /// The menus that have something to show, in the order of the bar.
    /// `title` names those every desktop knows. In the system's bar
    /// (`in_system`) the settings and the quitting stand apart, at the end;
    /// in the strip they end Edit and File.
    fn arranged(&self, in_system: bool, title: impl Fn(StandardMenu) -> Rc<str>) -> Rc<[BarMenu]> {
        let last = |entries: &[MenuEntry], command: Option<&GestureCommand>| {
            let mut entries = entries.to_vec();
            if let Some(command) = command.filter(|_| !in_system) {
                entries.extend([MenuEntry::separator(), command.clone().into()]);
            }
            entries
        };
        let standard = |menu, entries| BarMenu {
            stands: Stands::At(match menu {
                StandardMenu::File => BarPlace::File,
                StandardMenu::Edit => BarPlace::Edit,
                StandardMenu::View => BarPlace::View,
                StandardMenu::Window => BarPlace::Window,
                StandardMenu::Help => BarPlace::Help,
            }),
            title: title(menu),
            entries,
        };
        let apart = [
            (Stands::Settings, self.settings.as_ref()),
            (Stands::Quit, self.quit.as_ref()),
        ];
        let apart = apart.into_iter().filter_map(|(stands, command)| {
            Some(BarMenu {
                stands,
                title: Rc::from(""),
                entries: vec![command.filter(|_| in_system)?.clone().into()],
            })
        });
        let before = [
            standard(StandardMenu::File, last(&self.file, self.quit.as_ref())),
            standard(StandardMenu::Edit, last(&self.edit, self.settings.as_ref())),
            standard(StandardMenu::View, self.view.clone()),
        ];
        let after = [
            standard(StandardMenu::Window, self.window.clone()),
            standard(StandardMenu::Help, self.help.clone()),
        ];
        before
            .into_iter()
            .chain(self.own.iter().cloned())
            .chain(after)
            .chain(apart)
            .filter(|menu| menu.commands().next().is_some())
            .collect()
    }
}

impl MenuBar {
    /// Which titles the strip has, in order.
    fn shape(&self) -> Vec<Rc<str>> {
        let menus = self.arranged(false, |menu| Rc::from(format!("{menu:?}")));
        menus.iter().map(|menu| Rc::clone(&menu.title)).collect()
    }
}

impl BarMenu {
    /// Its commands, those of its submenus among them.
    fn commands(&self) -> impl Iterator<Item = &GestureCommand> + '_ {
        MenuEntry::commands(&self.entries).into_iter()
    }
}

impl fmt::Debug for MenuBar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuBar")
            .field(
                "own",
                &self.own.iter().map(|menu| &menu.title).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

/// How a [`MenuBar`] looks: its surface, its titles and its menus.
///
/// [`MenuBarStyle::new`] is theme-free: black titles on a light grey strip,
/// the title of an open menu on a darker grey, and the menus of
/// [`MenuStyle::new`] with a hover and items at least 32 px high.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuBarStyle {
    surface: Color,
    highlight: Color,
    title: TextStyle,
    title_padding: EdgeInsets,
    menu: Rc<MenuStyle>,
}

const STRIP: Color = Color::rgb(0xF2, 0xF2, 0xF2);
const HIGHLIGHT: Color = Color::rgb(0xD9, 0xD9, 0xD9);

impl Default for MenuBarStyle {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuBarStyle {
    /// The theme-free look.
    #[must_use]
    pub fn new() -> Self {
        Self {
            surface: STRIP,
            highlight: HIGHLIGHT,
            title: TextStyle::default().with_color(Color::BLACK),
            title_padding: EdgeInsets::symmetric(6.0, 10.0),
            menu: Rc::new(
                MenuStyle::new()
                    .hover(HIGHLIGHT)
                    .item_height(32.0)
                    .item_padding(EdgeInsets::symmetric(6.0, 12.0)),
            ),
        }
    }

    /// The colour of the strip.
    #[must_use]
    pub fn surface(mut self, color: Color) -> Self {
        self.surface = color;
        self
    }

    /// The colour under the title of the open menu, and under the one the
    /// pointer is on.
    #[must_use]
    pub fn highlight(mut self, color: Color) -> Self {
        self.highlight = color;
        self
    }

    /// The titles' style. A style without a fill keeps the strip's black, so
    /// an application's text colour cannot make a title vanish on it.
    #[must_use]
    pub fn title(mut self, style: TextStyle) -> Self {
        self.title = if style.fill().is_some() {
            style
        } else {
            style.with_color(Color::BLACK)
        };
        self
    }

    /// The room around each title. A side that is not finite and positive is
    /// none.
    #[must_use]
    pub fn title_padding(mut self, padding: EdgeInsets) -> Self {
        self.title_padding = crate::popup_menu::room(padding);
        self
    }

    /// How the menus look.
    #[must_use]
    pub fn menu(mut self, style: MenuStyle) -> Self {
        self.menu = Rc::new(style);
        self
    }
}
