// Without its `scripted` feature the core host has no `testing` module, so it
// names none of the headless host's doubles and controls: of the facade's features
// `testing`, which `golden` implies, alone turns it on.
#[allow(unused_imports)] // With the feature the names resolve, and a warning fails the case.
use flui_native::testing::{
    DisplayChange, DisplayChangeError, DisplaySpec, FakeAccessibility, FakeTextInput,
    HeadlessDeferredWindowOpens, HeadlessDisplayControls, HeadlessDragAndDrop,
    HeadlessExitReevaluation, HeadlessHostEvents, HeadlessHostWindow, HeadlessInputDevices,
    HeadlessOpenWindows, HeadlessOwnerTurns, HeadlessPlatform, HeadlessPreferences,
    HeadlessWindowPolicy, HeadlessWindowSystem, UnknownDisplay,
};

fn main() {}
