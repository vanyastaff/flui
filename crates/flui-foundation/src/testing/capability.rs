//! What a test needs from the machine it runs on: a display server, a program, a device.
//!
//! A machine without it is no defect of the code, so the test ends early there. On GitHub Actions
//! the same early end is a check that quietly stopped running, so there the test fails, unless the
//! job says that it has no such thing:
//!
//! ```yaml
//! env:
//!   FLUI_LACKS: x11, dbus-daemon
//! ```
//!
//! For FLUI's own tests: another project's workflow sets the same `GITHUB_ACTIONS`.

/// The variable in which a job names what it lacks, separated by commas.
const LACKS: &str = "FLUI_LACKS";

/// Something a machine may lack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Capability {
    /// `x11`: the X server `DISPLAY` names, bare as `xvfb-run` starts it, with no window manager and
    /// no settings manager on it.
    X11,
    /// `xvfb`: the program `Xvfb`, for a server of the test's own.
    Xvfb,
    /// `dbus-daemon`: the program, for a bus of the test's own.
    DbusDaemon,
    /// `xkbcommon`: the library `libxkbcommon`.
    Xkbcommon,
    /// `xkbcommon-x11`: the library `libxkbcommon-x11`, which reads an X server's keymap.
    XkbcommonX11,
}

impl Capability {
    /// Every capability a job may name.
    pub const ALL: [Self; 5] = [
        Self::X11,
        Self::Xvfb,
        Self::DbusDaemon,
        Self::Xkbcommon,
        Self::XkbcommonX11,
    ];

    /// The name a job gives it in `FLUI_LACKS`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::X11 => "x11",
            Self::Xvfb => "xvfb",
            Self::DbusDaemon => "dbus-daemon",
            Self::Xkbcommon => "xkbcommon",
            Self::XkbcommonX11 => "xkbcommon-x11",
        }
    }

    /// Passes on what the test found of this capability. `None` tells the test to end: the machine
    /// lacks it and may, which the test's output says.
    ///
    /// A capability a job names and has all the same is used.
    ///
    /// # Panics
    ///
    /// On GitHub Actions, where nothing was found and the job does not name the capability in
    /// `FLUI_LACKS`; and anywhere, where the variable holds a name that is none of [`Self::ALL`].
    #[track_caller]
    #[must_use = "`None` tells the test to end"]
    pub fn offered<T>(self, found: Option<T>) -> Option<T> {
        let named = self.is_named_lacking();
        if found.is_none() {
            let on_actions =
                std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true");
            assert!(
                named || !on_actions,
                "this job has no {name} and does not say so: install it, or add `{name}` to {LACKS}",
                name = self.name()
            );
            #[expect(
                clippy::print_stderr,
                reason = "the output of the test says what it skipped"
            )]
            {
                eprintln!("skipped: no {}", self.name());
            }
        }
        found
    }

    #[track_caller]
    fn is_named_lacking(self) -> bool {
        let lacks = match std::env::var(LACKS) {
            Ok(lacks) => lacks,
            Err(std::env::VarError::NotPresent) => return false,
            Err(error) => panic!("{LACKS}: {error}"),
        };
        let mut named = false;
        for name in lacks
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let known = Self::ALL.into_iter().find(|known| known.name() == name);
            let known = known.unwrap_or_else(|| panic!("{LACKS} names `{name}`, no capability"));
            named |= known == self;
        }
        named
    }
}
