//! A simulated status area: [`ScriptedStatusArea`].

use std::cell::RefCell;
use std::rc::Rc;

use flui_platform::capability::ForwardToken;
use flui_platform::menu::{MenuEntryId, MenuPicture, PictureEntry, PictureKind};

use crate::status_icon::{
    Presence, StatusArea, StatusDrawing, StatusError, StatusFeed, StatusHold, StatusIconId,
};

/// A desktop's status area, in which a test looks at the icons the application
/// shows and chooses from their menus.
///
/// Cheap to clone; clones share the area.
#[derive(Clone, Debug, Default)]
pub struct ScriptedStatusArea(Rc<RefCell<Area>>);

#[derive(Debug, Default)]
struct Area {
    icons: Vec<Icon>,
    /// Whether nobody shows the area.
    is_absent: bool,
    refuses: Option<StatusError>,
}

#[derive(Debug)]
struct Icon {
    id: StatusIconId,
    drawing: StatusDrawing,
    feed: StatusFeed,
    /// The menu the user looks at, as it was when it opened.
    open: Option<MenuPicture>,
}

impl ScriptedStatusArea {
    /// Have a panel show the area, or end the one that does.
    pub fn set_present(&self, is_present: bool) {
        self.0.borrow_mut().is_absent = !is_present;
        for feed in self.feeds() {
            feed.presence(presence(!is_present));
        }
    }

    /// Refuse every later icon with `error`; `None` takes them again.
    pub fn refuse(&self, error: Option<StatusError>) {
        self.0.borrow_mut().refuses = error;
    }

    /// The names of the icons shown, in the order they were.
    #[must_use]
    pub fn shown(&self) -> Vec<String> {
        let area = self.0.borrow();
        let names = area.icons.iter().map(|icon| icon.id.as_str().to_owned());
        names.collect()
    }

    /// What the icon `id` draws now.
    #[must_use]
    pub fn drawing(&self, id: &StatusIconId) -> Option<StatusDrawing> {
        self.icon(id, |icon| icon.drawing.clone())
    }

    /// Open the menu of the icon `id`. The user sees it as it is now until
    /// [`close`](Self::close), as on Windows.
    pub fn open(&self, id: &StatusIconId) {
        let opened = self.icon(id, |icon| {
            let menu = icon.drawing.menu.clone();
            icon.open = Some(menu.clone());
            (icon.feed.clone(), menu)
        });
        if let Some((feed, menu)) = opened {
            feed.opened(menu);
        }
    }

    /// Close the menu of the icon `id`.
    pub fn close(&self, id: &StatusIconId) {
        let feed = self.icon(id, |icon| {
            icon.open = None;
            icon.feed.clone()
        });
        if let Some(feed) = feed {
            feed.closed();
        }
    }

    /// Choose the entry that reads `label` in the menu of the icon `id`, the open
    /// one where there is one. Answers whether the user finds it there and can
    /// choose it.
    #[must_use = "nothing was chosen where no such entry is"]
    pub fn choose(&self, id: &StatusIconId, label: &str) -> bool {
        let chosen = self.icon(id, |icon| {
            let menu = icon.open.as_ref().unwrap_or(&icon.drawing.menu);
            find(menu.entries(), label).map(|entry| (icon.feed.clone(), entry))
        });
        let Some((feed, entry)) = chosen.flatten() else {
            return false;
        };
        feed.chosen(entry, None);
        true
    }

    /// Press the icon `id`: its default command, with `token` for a window to come
    /// to the front. Answers whether it has one.
    #[must_use = "nothing was chosen where the menu has no default command"]
    pub fn press(&self, id: &StatusIconId, token: Option<ForwardToken>) -> bool {
        let pressed = self.icon(id, |icon| {
            let entry = icon.drawing.menu.default_command()?;
            Some((icon.feed.clone(), entry))
        });
        let Some((feed, entry)) = pressed.flatten() else {
            return false;
        };
        feed.chosen(entry, token);
        true
    }

    /// Where the icon `id` tells what happens to it, for what no method here does.
    #[must_use]
    pub fn feed(&self, id: &StatusIconId) -> Option<StatusFeed> {
        self.icon(id, |icon| icon.feed.clone())
    }

    fn icon<R>(&self, id: &StatusIconId, of: impl FnOnce(&mut Icon) -> R) -> Option<R> {
        let mut area = self.0.borrow_mut();
        area.icons.iter_mut().find(|icon| icon.id == *id).map(of)
    }

    fn feeds(&self) -> Vec<StatusFeed> {
        let area = self.0.borrow();
        area.icons.iter().map(|icon| icon.feed.clone()).collect()
    }
}

fn presence(is_absent: bool) -> Presence {
    if is_absent {
        Presence::Absent
    } else {
        Presence::Shown
    }
}

fn find(entries: &[PictureEntry], label: &str) -> Option<MenuEntryId> {
    entries.iter().find_map(|entry| match &entry.kind {
        PictureKind::Command {
            label: said,
            is_enabled: true,
            ..
        } if **said == *label => Some(entry.id),
        PictureKind::Submenu { entries, .. } => find(entries, label),
        PictureKind::Command { .. } | PictureKind::Separator => None,
    })
}

impl StatusArea for ScriptedStatusArea {
    fn show(
        &self,
        id: &StatusIconId,
        drawing: StatusDrawing,
        feed: StatusFeed,
    ) -> Result<Box<dyn StatusHold>, StatusError> {
        let is_absent = {
            let mut area = self.0.borrow_mut();
            if let Some(error) = area.refuses {
                return Err(error);
            }
            area.icons.push(Icon {
                id: id.clone(),
                drawing,
                feed: feed.clone(),
                open: None,
            });
            area.is_absent
        };
        feed.presence(presence(is_absent));
        Ok(Box::new(Hold {
            area: self.clone(),
            id: id.clone(),
        }))
    }
}

struct Hold {
    area: ScriptedStatusArea,
    id: StatusIconId,
}

impl StatusHold for Hold {
    fn update(&self, drawing: StatusDrawing) {
        let before = self.area.icon(&self.id, |icon| {
            std::mem::replace(&mut icon.drawing, drawing)
        });
        drop(before);
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.area
            .0
            .borrow_mut()
            .icons
            .retain(|icon| icon.id != self.id);
    }
}
