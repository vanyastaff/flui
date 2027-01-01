//! Whose a pointer is in a window whose native views the system does not see (ADR-0577 §6): the
//! page's, or the view's it is over or was pressed on.

use flui_foundation::NativeViewId;

/// A pointer as the system names it to the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointerKey {
    /// The mouse, by the messages of its own.
    Mouse,
    /// The mouse by its number among the pointers. The system makes the messages of its own from
    /// those of this one where nobody takes them, so a view may know it by both.
    NumberedMouse(u32),
    /// A contact or a pen.
    Contact(u32),
}

impl PointerKey {
    pub(crate) fn is_mouse(self) -> bool {
        !matches!(self, Self::Contact(_))
    }
}

/// What a message says a pointer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointerStep {
    /// It moved, and whether anything of it is down. A release may never come: another window, or a
    /// loop of the system's own, took it.
    Moves { is_down: bool },
    /// A button of it, or the contact, went down.
    Presses,
    /// One went up, and whether others are still down.
    Releases { holds_more: bool },
    /// It is gone from the window.
    Goes,
    /// It is there still, and its press was taken away.
    Loses,
    /// Nothing: the system asks whose it is, or its wheel turned.
    Asks,
}

/// Whose a pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    Page,
    View(NativeViewId),
    /// Pressed on a view that went. Neither the page nor a view hears of the rest of the press.
    Nobody,
}

impl From<Option<NativeViewId>> for Whose {
    /// The view a pointer is over, or the page.
    fn from(over: Option<NativeViewId>) -> Self {
        over.map_or(Self::Page, Self::View)
    }
}

/// Where a message goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Route {
    pub(crate) to: Whose,
    /// Who had the pointer until now and hears that it left.
    pub(crate) left: Option<Whose>,
}

/// The pointers of a window and whose each is.
#[derive(Debug, Default)]
pub(crate) struct ViewRoutes {
    pointers: Vec<PointerRoute>,
}

#[derive(Debug, Clone, Copy)]
struct PointerRoute {
    pointer: PointerKey,
    /// Who heard of it last.
    of: Whose,
    is_pressed: bool,
}

impl ViewRoutes {
    /// The pointer `pointer` did `step` over `over`. A press is of whoever it
    /// began on until its last button is up, wherever it goes meanwhile.
    pub(crate) fn step(&mut self, pointer: PointerKey, step: PointerStep, over: Whose) -> Route {
        if step == PointerStep::Loses && pointer.is_mouse() {
            return self.lose_the_mouse(pointer);
        }
        let known = self.pointers.iter().position(|of| of.pointer == pointer);
        let before = known.map(|at| self.pointers[at]);
        let is_up = step == PointerStep::Moves { is_down: false };
        let was_pressed = before.is_some_and(|before| before.is_pressed);
        if is_up && was_pressed && pointer.is_mouse() {
            // Nor does the release come by the other name of the mouse.
            for of in &mut self.pointers {
                of.is_pressed &= !of.pointer.is_mouse();
            }
        }
        let is_pressed = was_pressed && !is_up;
        let to = match (before, step) {
            (Some(before), PointerStep::Goes | PointerStep::Loses) => before.of,
            (Some(before), _) if is_pressed => before.of,
            (None, PointerStep::Goes | PointerStep::Loses) => Whose::Page,
            _ => over,
        };
        if step == PointerStep::Asks {
            return Route { to, left: None };
        }
        let now = PointerRoute {
            pointer,
            of: to,
            is_pressed: match step {
                PointerStep::Moves { .. } | PointerStep::Asks => is_pressed,
                PointerStep::Presses => true,
                PointerStep::Releases { holds_more } => is_pressed && holds_more,
                PointerStep::Goes | PointerStep::Loses => false,
            },
        };
        match (known, step) {
            // A contact that lost its press is told of no more.
            (Some(at), PointerStep::Goes | PointerStep::Loses) => {
                self.pointers.swap_remove(at);
            }
            (Some(at), _) => self.pointers[at] = now,
            (None, PointerStep::Goes | PointerStep::Loses) => {}
            (None, _) => self.pointers.push(now),
        }
        let left = before
            .map(|before| before.of)
            .filter(|before| *before != to);
        Route { to, left }
    }

    /// The press of the mouse was taken away, as it is told by the name `pointer`. The mouse is
    /// where it was, and what it was over hears yet that it left.
    fn lose_the_mouse(&mut self, pointer: PointerKey) -> Route {
        let pressed = |by: PointerKey| {
            let mut pointers = self.pointers.iter();
            pointers.find(|of| of.pointer == by && of.is_pressed)
        };
        // The end of a press that was over is the page's to know, as every other one.
        let to = pressed(pointer).map_or(Whose::Page, |pressed| pressed.of);
        // The window captures it by its own messages, and its number may lose the press by that.
        if pointer == PointerKey::Mouse || pressed(PointerKey::Mouse).is_none() {
            for of in &mut self.pointers {
                of.is_pressed &= !of.pointer.is_mouse();
            }
        }
        Route { to, left: None }
    }

    /// The mouse goes over the page by its number, and the system makes no more messages of its own
    /// from that: the view that knew it by those, but for a press they have yet to end.
    pub(crate) fn end_the_mouse(&mut self) -> Option<NativeViewId> {
        let at = (self.pointers.iter())
            .position(|of| of.pointer == PointerKey::Mouse && !of.is_pressed)?;
        match self.pointers.swap_remove(at).of {
            Whose::View(view) => Some(view),
            Whose::Page | Whose::Nobody => None,
        }
    }

    /// Whether a pointer is of a view, or of none.
    pub(crate) fn are_shared(&self) -> bool {
        self.pointers.iter().any(|of| of.of != Whose::Page)
    }

    /// `view` is gone, and what is pressed on it is nobody's until its last button is up: whoever
    /// is under it by then was not pressed, and the window still has the mouse for that release.
    pub(crate) fn forget(&mut self, view: NativeViewId) {
        self.pointers
            .retain(|pointer| pointer.is_pressed || pointer.of != Whose::View(view));
        for pointer in &mut self.pointers {
            if pointer.of == Whose::View(view) {
                pointer.of = Whose::Nobody;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::{IdMint, NativeViewId};

    use super::PointerKey::{Contact, Mouse, NumberedMouse};
    use super::PointerStep::{self, Asks, Goes, Loses, Presses, Releases};
    use super::Whose::{Nobody, Page, View};
    use super::{Route, ViewRoutes, Whose};

    const UP: PointerStep = Releases { holds_more: false };
    const HOVERS: PointerStep = PointerStep::Moves { is_down: false };
    const DRAGS: PointerStep = PointerStep::Moves { is_down: true };

    fn views() -> [NativeViewId; 2] {
        let ids = IdMint::new();
        [(); 2].map(|()| ids.next().expect("two are made"))
    }

    fn to(to: Whose) -> Route {
        Route { to, left: None }
    }

    fn from(left: Whose, to: Whose) -> Route {
        let left = Some(left);
        Route { to, left }
    }

    #[test]
    fn a_pointer_is_of_what_it_is_over_and_what_it_left_hears_of_it() {
        let [web, map] = views().map(View);
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Mouse, HOVERS, Page), to(Page));
        assert_eq!(routes.step(Mouse, HOVERS, web), from(Page, web));
        assert_eq!(routes.step(Mouse, HOVERS, web), to(web));
        assert_eq!(routes.step(Mouse, HOVERS, map), from(web, map));
        // It leaves the window from the view, wherever the message says it is.
        assert_eq!(routes.step(Mouse, Goes, Page), to(map));
        // One that comes to the window over a view left nobody.
        assert_eq!(routes.step(Mouse, HOVERS, web), to(web));
    }

    #[test]
    fn a_press_is_of_whoever_it_began_on_until_its_last_button_is_up() {
        let [web, map] = views().map(View);
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Mouse, Presses, web), to(web));
        assert_eq!(routes.step(Mouse, Presses, map), to(web));
        assert_eq!(routes.step(Mouse, DRAGS, Page), to(web));
        let one_up = Releases { holds_more: true };
        assert_eq!(routes.step(Mouse, one_up, Page), to(web));
        assert_eq!(routes.step(Mouse, UP, Page), to(web));
        // The window lets go of the mouse then, and the system says so. The view has yet to hear
        // that the mouse left it.
        assert_eq!(routes.step(Mouse, Loses, Page), to(Page));
        assert_eq!(routes.step(Mouse, HOVERS, Page), from(web, Page));

        // The page's slider goes over the map and stays the page's.
        assert_eq!(routes.step(Mouse, Presses, Page), to(Page));
        assert_eq!(routes.step(Mouse, DRAGS, map), to(Page));
        assert_eq!(routes.step(Mouse, UP, map), to(Page));
        assert_eq!(routes.step(Mouse, HOVERS, map), from(Page, map));
    }

    #[test]
    fn a_question_of_the_systems_moves_no_pointer() {
        let [web, map] = views().map(View);
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Mouse, Asks, web), to(web));
        assert_eq!(routes.step(Mouse, HOVERS, map), to(map));
        assert_eq!(routes.step(Mouse, Asks, web), to(web));
        assert_eq!(routes.step(Mouse, HOVERS, map), to(map));
        assert_eq!(routes.step(Mouse, Presses, map), to(map));
        assert_eq!(routes.step(Mouse, Asks, web), to(map));
        assert_eq!(routes.step(Mouse, DRAGS, Page), to(map));
    }

    #[test]
    fn a_press_on_a_view_that_went_is_nobodys() {
        let [web, map] = views();
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Contact(1), Presses, View(web)), to(View(web)));
        assert_eq!(routes.step(Contact(2), Presses, View(map)), to(View(map)));
        routes.forget(web);
        assert_eq!(routes.step(Contact(1), DRAGS, Page), to(Nobody));
        assert_eq!(routes.step(Contact(1), UP, View(map)), to(Nobody));
        assert_eq!(routes.step(Contact(1), HOVERS, Page), from(Nobody, Page));
        assert_eq!(routes.step(Contact(2), DRAGS, Page), to(View(map)));
        // One that was over it alone is of what it comes to next.
        assert_eq!(routes.step(Mouse, HOVERS, View(web)), to(View(web)));
        routes.forget(web);
        assert_eq!(routes.step(Mouse, HOVERS, Page), to(Page));
    }

    #[test]
    fn the_mouse_by_its_number_and_by_its_own_messages_is_one() {
        let [web, map] = views().map(View);
        let mut routes = ViewRoutes::default();
        let number = NumberedMouse(1);
        assert_eq!(routes.step(number, Presses, web), to(web));
        assert_eq!(routes.step(Mouse, Presses, web), to(web));
        assert!(routes.are_shared());
        // The window captures the mouse for the press, which its number may lose by that.
        assert_eq!(routes.step(number, Loses, Page), to(web));
        assert_eq!(routes.step(number, DRAGS, Page), to(web));
        assert_eq!(routes.step(Mouse, DRAGS, Page), to(web));
        // Its own messages have yet to end the press as its number is over the page.
        assert_eq!(routes.step(number, UP, Page), to(web));
        assert_eq!(routes.step(number, HOVERS, Page), from(web, Page));
        assert_eq!(routes.end_the_mouse(), None);
        assert_eq!(routes.step(Mouse, UP, Page), to(web));
        assert_eq!(routes.end_the_mouse().map(View), Some(web));
        assert_eq!(routes.end_the_mouse(), None);
        assert!(!routes.are_shared());

        // A menu took the mouse, and the end of the press with it.
        assert_eq!(routes.step(number, Presses, map), from(Page, map));
        assert_eq!(routes.step(Mouse, Presses, map), to(map));
        assert_eq!(routes.step(Mouse, Loses, Page), to(map));
        assert_eq!(routes.step(number, HOVERS, Page), from(map, Page));
    }

    #[test]
    fn a_press_that_was_taken_away_leaves_the_pointer_where_it_was() {
        let [web, map] = views().map(View);
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Mouse, Presses, web), to(web));
        assert_eq!(routes.step(Mouse, DRAGS, map), to(web));
        assert_eq!(routes.step(Mouse, Loses, Page), to(web));
        assert_eq!(routes.step(Mouse, HOVERS, map), from(web, map));
    }

    /// A drag of the system's own (`DoDragDrop`) and another window that is activated take the
    /// release for themselves.
    #[test]
    fn a_press_whose_release_never_came_ends_as_the_mouse_moves_with_nothing_down() {
        let [web, map] = views().map(View);
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Mouse, Presses, Page), to(Page));
        assert_eq!(routes.step(Mouse, DRAGS, web), to(Page));
        assert_eq!(routes.step(Mouse, HOVERS, web), from(Page, web));
        assert_eq!(routes.step(Mouse, Presses, web), to(web));
        assert_eq!(routes.step(Mouse, HOVERS, map), from(web, map));

        // By its number, over the page, from which no more messages of the older kind come.
        let number = NumberedMouse(1);
        assert_eq!(routes.step(number, Presses, map), to(map));
        assert_eq!(routes.step(Mouse, Presses, map), to(map));
        assert_eq!(routes.step(number, HOVERS, Page), from(map, Page));
        assert_eq!(routes.end_the_mouse().map(View), Some(map));
    }

    #[test]
    fn each_contact_has_a_press_of_its_own() {
        let [web, _] = views().map(View);
        let mut routes = ViewRoutes::default();
        assert_eq!(routes.step(Contact(1), Presses, web), to(web));
        assert_eq!(routes.step(Contact(2), Presses, Page), to(Page));
        assert_eq!(routes.step(Contact(1), DRAGS, Page), to(web));
        assert_eq!(routes.step(Contact(2), DRAGS, web), to(Page));
        assert_eq!(routes.step(Contact(1), UP, Page), to(web));
        assert_eq!(routes.step(Contact(1), Loses, Page), to(web));
        assert_eq!(routes.step(Contact(1), Goes, Page), to(Page));
        // One nobody was told of leaves no view.
        assert_eq!(routes.step(Contact(2), Goes, web), to(Page));
        assert_eq!(routes.step(Contact(2), Goes, web), to(Page));
    }
}
