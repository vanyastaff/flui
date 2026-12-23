//! The open windows of a desktop loop ([`WindowRoster`]), which it walks while
//! the windows' handlers open and close others.

use std::cell::RefCell;
use std::rc::Rc;

use flui_platform::WindowId;

/// The windows a loop holds, in the order of their ids, which is the order
/// their host began to open them in.
///
/// Nothing a method hands out borrows the roster, so a window is always
/// reached with the roster free: its handler may open a window, close any, or
/// walk the roster again. A loop asks its windows something on every turn, so
/// a [`walk`](Self::walk) keeps its place in the roster rather than copying
/// it.
pub(crate) struct WindowRoster<W: ?Sized> {
    /// By id, ascending.
    windows: RefCell<Vec<(WindowId, Rc<W>)>>,
}

/// A window's place in the order, from 1: a host's ids only grow.
fn place(id: WindowId) -> u64 {
    id.get().get()
}

/// Where `id` is in `windows`, or else where it goes.
fn search<W: ?Sized>(windows: &[(WindowId, Rc<W>)], id: WindowId) -> Result<usize, usize> {
    windows.binary_search_by_key(&place(id), |(held, _)| place(*held))
}

impl<W: ?Sized> Default for WindowRoster<W> {
    fn default() -> Self {
        Self {
            windows: RefCell::default(),
        }
    }
}

impl<W: ?Sized> WindowRoster<W> {
    /// Hold `window`, which its host opened as `id`.
    ///
    /// # Errors
    /// `window` itself when a window is held as `id`, for the caller to let go
    /// of with nothing borrowed: its handler drops with it.
    pub(crate) fn add(&self, id: WindowId, window: Rc<W>) -> Result<(), Rc<W>> {
        let mut windows = self.windows.borrow_mut();
        match search(&windows, id) {
            Ok(_) => Err(window),
            Err(at) => {
                windows.insert(at, (id, window));
                Ok(())
            }
        }
    }

    /// Take the window `id` out, for the caller to let go of with nothing
    /// borrowed.
    #[must_use = "the window drops here, with the handler it holds"]
    pub(crate) fn remove(&self, id: WindowId) -> Option<Rc<W>> {
        let mut windows = self.windows.borrow_mut();
        let at = search(&windows, id).ok()?;
        Some(windows.remove(at).1)
    }

    /// Take every window out, the first opened first.
    #[cfg(any(x11_host, target_os = "macos", test))]
    #[must_use = "the windows drop here, with the handlers they hold"]
    pub(crate) fn take_all(&self) -> Vec<Rc<W>> {
        let windows = std::mem::take(&mut *self.windows.borrow_mut());
        windows.into_iter().map(|(_, window)| window).collect()
    }

    /// The window `id`.
    pub(crate) fn get(&self, id: WindowId) -> Option<Rc<W>> {
        let windows = self.windows.borrow();
        let at = search(&windows, id).ok()?;
        Some(Rc::clone(&windows[at].1))
    }

    /// The last opened window `which` accepts. `which` runs with the roster
    /// borrowed, so it reads the window and calls no handler.
    #[cfg(any(windows, x11_host, wayland_host, test))]
    pub(crate) fn find(&self, which: impl Fn(&W) -> bool) -> Option<Rc<W>> {
        let windows = self.windows.borrow();
        let (_, window) = windows.iter().rfind(|(_, window)| which(window))?;
        Some(Rc::clone(window))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.windows.borrow().is_empty()
    }

    /// The windows open now, the first opened first. One that closes before
    /// the walk reaches it is passed over, and one that opens during the walk
    /// is left to the next.
    pub(crate) fn walk(&self) -> Walk<'_, W> {
        let last = self.windows.borrow().last().map_or(0, |(id, _)| place(*id));
        Walk {
            roster: self,
            after: 0,
            until: last,
        }
    }
}

/// How many windows are open: each is its host's to describe.
impl<W: ?Sized> std::fmt::Debug for WindowRoster<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Counted before the formatter's writer, which is not the roster's
        // code, runs.
        let open = self.windows.borrow().len();
        f.debug_struct("WindowRoster").field("open", &open).finish()
    }
}

/// A walk along a [`WindowRoster`], which borrows it only inside
/// [`next`](Iterator::next).
pub(crate) struct Walk<'a, W: ?Sized> {
    roster: &'a WindowRoster<W>,
    /// The [`place`] of the window the walk is at; 0 before the first.
    after: u64,
    /// The place of the last window open as the walk began.
    until: u64,
}

impl<W: ?Sized> Iterator for Walk<'_, W> {
    type Item = Rc<W>;

    fn next(&mut self) -> Option<Rc<W>> {
        let windows = self.roster.windows.borrow();
        let next = windows.partition_point(|(id, _)| place(*id) <= self.after);
        let (id, window) = windows
            .get(next)
            .filter(|(id, _)| place(*id) <= self.until)?;
        self.after = place(*id);
        Some(Rc::clone(window))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_platform::{WindowId, WindowIdMint};

    use super::WindowRoster;

    /// A host with the windows `1` to `4`, each a digit.
    struct Host {
        ids: WindowIdMint,
        windows: WindowRoster<char>,
        opened: [WindowId; 4],
    }

    impl Host {
        fn new() -> Self {
            let ids = WindowIdMint::new();
            let windows = WindowRoster::default();
            let opened = ['1', '2', '3', '4'].map(|window| {
                let id = ids.next().expect("the mint issues an id");
                assert_eq!(windows.add(id, Rc::new(window)), Ok(()));
                id
            });
            Self {
                ids,
                windows,
                opened,
            }
        }

        fn open(&self, window: char) {
            let id = self.ids.next().expect("the mint issues an id");
            assert_eq!(self.windows.add(id, Rc::new(window)), Ok(()));
        }

        fn close(&self, window: char) {
            let at = "1234".find(window).expect("a window opened first");
            let closed = self.windows.remove(self.opened[at]);
            assert_eq!(closed.as_deref(), Some(&window));
        }

        fn walked(&self) -> String {
            self.windows.walk().map(|window| *window).collect()
        }
    }

    /// Windows are walked in the order their host began to open them,
    /// whichever was held first, and a closed one is found by nothing.
    #[test]
    fn windows_are_walked_in_the_order_they_opened() {
        let host = Host::new();
        let [first, second] = [(); 2].map(|()| host.ids.next().expect("the mint issues an id"));
        assert_eq!(host.windows.add(second, Rc::new('6')), Ok(()));
        assert_eq!(host.windows.add(first, Rc::new('5')), Ok(()));
        host.close('2');
        assert_eq!(host.walked(), "13456");
        assert_eq!(format!("{:?}", host.windows), "WindowRoster { open: 5 }");

        assert_eq!(host.windows.get(first).as_deref(), Some(&'5'));
        assert_eq!(host.windows.get(host.opened[1]), None);
        assert_eq!(host.windows.remove(host.opened[1]), None);
        let found = host.windows.find(|window| *window < '5');
        assert_eq!(found.as_deref(), Some(&'4'), "the last opened of three");
    }

    /// A roster is empty once its last window closed, and not before.
    #[test]
    fn a_roster_is_empty_once_its_last_window_closes() {
        let host = Host::new();
        for window in ['1', '2', '3', '4'] {
            assert!(!host.windows.is_empty(), "before {window} closes");
            host.close(window);
        }
        assert!(host.windows.is_empty());
    }

    /// The window held as an id stays when another comes as it, and the other
    /// is handed back.
    #[test]
    fn an_id_holds_one_window() {
        let host = Host::new();
        let refused = host.windows.add(host.opened[1], Rc::new('9'));
        assert_eq!(refused, Err(Rc::new('9')));
        assert_eq!(host.walked(), "1234");
    }

    /// What a window's handler does to the roster as the walk reaches it
    /// decides what the walk still meets: a window that closed is passed over
    /// and one that opened waits for the next walk.
    #[test]
    fn a_walk_meets_the_windows_open_when_it_began_and_still_open() {
        // (case, the window whose handler runs, the handler, met, left)
        type Case = (&'static str, char, fn(&Host), &'static str, &'static str);
        let table: [Case; 6] = [
            (
                "it closes itself",
                '2',
                |host| host.close('2'),
                "1234",
                "134",
            ),
            (
                "it closes the next",
                '2',
                |host| host.close('3'),
                "124",
                "124",
            ),
            (
                "it closes one already met",
                '3',
                |host| host.close('1'),
                "1234",
                "234",
            ),
            (
                "it closes them all",
                '2',
                |host| assert_eq!(host.windows.take_all().len(), 4),
                "12",
                "",
            ),
            ("it opens one", '4', |host| host.open('5'), "1234", "12345"),
            (
                "it closes the last and opens one",
                '3',
                |host| {
                    host.close('4');
                    host.open('5');
                },
                "123",
                "1235",
            ),
        ];
        for (case, at, handler, met, left) in table {
            let host = Host::new();
            let mut seen = String::new();
            for window in host.windows.walk() {
                seen.push(*window);
                if *window == at {
                    handler(&host);
                }
            }
            assert_eq!(seen, met, "{case}");
            assert_eq!(host.walked(), left, "{case}: the next walk");
            assert_eq!(host.windows.is_empty(), left.is_empty(), "{case}");
        }
    }

    /// The last handle to a window drops with the roster free, so a handler
    /// whose drop reaches the roster finds it.
    #[test]
    fn a_window_drops_with_the_roster_free() {
        struct Window {
            roster: Rc<WindowRoster<Window>>,
            left: Rc<RefCell<Vec<usize>>>,
        }
        impl Drop for Window {
            fn drop(&mut self) {
                self.left.borrow_mut().push(self.roster.walk().count());
            }
        }
        let ids = WindowIdMint::new();
        let roster = Rc::new(WindowRoster::default());
        let left = Rc::new(RefCell::new(Vec::new()));
        let window = || {
            Rc::new(Window {
                roster: Rc::clone(&roster),
                left: Rc::clone(&left),
            })
        };
        let opened = [(); 4].map(|()| {
            let id = ids.next().expect("the mint issues an id");
            assert!(roster.add(id, window()).is_ok());
            id
        });
        drop(roster.add(opened[0], window()));
        drop(roster.remove(opened[0]));
        drop(roster.take_all());
        assert_eq!(*left.borrow(), [4, 3, 0, 0, 0]);
    }
}
