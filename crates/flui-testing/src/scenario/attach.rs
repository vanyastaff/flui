//! [`Tester::attach`]: a test over a window that was opened elsewhere, an application on a device
//! among them (ADR-0400 §1). The scenario stays the one its headless `#[test]` runs: attaching
//! checks that the window is the one it was written for, and adds no verb.
//! [`Tester::attach_any`] checks nothing of the window, for a test of what holds in any.

use std::panic::Location;

use flui_protocol::client::{CallError, Connection};
use flui_protocol::method::{WindowEnvironment, WindowPlacement};
use flui_protocol::session::WindowParams;

use super::error::{Diagnosis, TestError};
use super::tester::Tester;
use super::window::WindowSpec;

impl<C: Connection> Tester<C> {
    /// Drive the window `connection` holds, which `spec` describes: its size, its scale, its safe
    /// area, and the platform it follows when the spec names one. A window that is another is
    /// refused before the first step, since a scenario run in a window it was not written for
    /// proves nothing about the one it was: a target that is out of reach at 640 by 480 was not
    /// at 800 by 600.
    ///
    /// A spec that names no platform is met by a window of any, so one scenario runs on every
    /// target its [`each`](crate::scenarios) visits.
    ///
    /// The verbs are the ones a [mounted](Tester::mount) tester has over any [`Connection`]. The
    /// virtual clock's and the frame's are not among them: a device's frames are its own.
    ///
    /// # Panics
    ///
    /// As [`Self::try_attach`] fails.
    #[track_caller]
    #[must_use]
    pub fn attach(connection: C, spec: WindowSpec) -> Self {
        match Self::try_attach(connection, spec) {
            Ok(tester) => tester,
            Err(error) => error.raise(),
        }
    }

    /// [`attach`](Self::attach), for a window that may not be the spec's.
    ///
    /// # Errors
    ///
    /// [`TestError::WindowMismatch`] when the window is not the one `spec` describes, naming each
    /// fact that differs; [`TestError::Agent`] when the application showed no window, and
    /// [`TestError::Unanswered`] when it did not say what its window is. The connection is
    /// released with the error, so an application it launched ends.
    #[track_caller]
    pub fn try_attach(mut connection: C, spec: WindowSpec) -> Result<Self, TestError> {
        let caller = Location::caller();
        let read = connection.window().and_then(|window| {
            let params = WindowParams::new(window);
            let placement = connection.call::<WindowPlacement>(params)?;
            // Asked only by a spec that fixes a platform, so one that does not runs against an
            // application that answers no such read.
            let environment = spec
                .names_a_platform()
                .then(|| connection.call::<WindowEnvironment>(params))
                .transpose()?;
            Ok((placement, environment))
        });
        let (placement, environment) = match read {
            Ok(read) => read,
            Err(error) => return Err(unplaced(&connection, "attach", caller, error)),
        };
        let mut tester = Self::over(connection, placement.window);
        if spec
            .differences(&placement, environment.as_ref())
            .is_empty()
        {
            return Ok(tester);
        }
        let (step, _running) = tester.begin("attach", caller);
        Err(TestError::WindowMismatch {
            spec: Box::new(spec),
            placement: Box::new(placement),
            environment: environment.map(Box::new),
            diagnosis: Box::new(tester.diagnosis(&step, Vec::new(), Vec::new())),
        })
    }

    /// Drive the window `connection` holds, whatever its size and its scale are: for a test of what holds in
    /// any window, as a device's own is. A scenario written for one window is [attached](Self::attach) to it.
    ///
    /// # Panics
    ///
    /// As [`Self::try_attach_any`] fails.
    #[track_caller]
    #[must_use]
    pub fn attach_any(connection: C) -> Self {
        match Self::try_attach_any(connection) {
            Ok(tester) => tester,
            Err(error) => error.raise(),
        }
    }

    /// [`attach_any`](Self::attach_any), for an application that may show no window.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the application showed no window in time, [`TestError::NotSupported`] when
    /// the connection lacks what it needed to say which, and [`TestError::Unanswered`] when it did not
    /// answer.
    #[track_caller]
    pub fn try_attach_any(mut connection: C) -> Result<Self, TestError> {
        let caller = Location::caller();
        match connection.window() {
            Ok(window) => Ok(Self::over(connection, window)),
            Err(error) => Err(unplaced(&connection, "attach_any", caller, error)),
        }
    }
}

/// The error of an attach whose connection could not say what its window is: there is no window
/// to read, so the diagnosis holds the clock alone.
fn unplaced(
    connection: &impl Connection,
    verb: &'static str,
    caller: &'static Location<'static>,
    error: CallError,
) -> TestError {
    let reading = connection.now();
    TestError::of_call(
        error,
        Diagnosis {
            step: 1,
            verb,
            caller,
            frame: reading.frame,
            time: reading.time,
            candidates: Vec::new(),
            outline: "(no window was attached)".to_owned(),
            unsettled: Vec::new(),
            journal: Vec::new(),
            capture: None,
            registration: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets};
    use flui_platform::TargetPlatform;
    use flui_protocol::client::CallError;
    use flui_protocol::error::{ErrorCode, ErrorObject};
    use flui_protocol::geometry::{LogicalInsets, LogicalSize};
    use flui_protocol::input_recording::Brightness;
    use flui_protocol::report::CheckFailure as _;
    use flui_protocol::session::{Placement, Platform};
    use flui_protocol::tree::WindowId;
    use flui_protocol::window::Environment;
    use flui_protocol::wire::Role;
    use flui_widgets::{RawTextField, Text, TextEditingController};

    use super::super::headless::Headless;
    use super::super::matcher::{exists, value};
    use super::super::testing::{FramelessConnection, RecordingConnection, WindowlessConnection};
    use super::super::window::{TestWindow, WindowSpec};
    use super::super::{TestError, find};
    use super::Tester;

    fn hello(spec: WindowSpec) -> Headless {
        Headless::mount(Text::new("Hello"), &TestWindow::new(spec))
    }

    /// A tester attached to the window its spec describes runs a scenario as a mounted one does,
    /// on whatever platform the window is when the spec names none.
    #[test]
    fn a_window_that_is_the_specs_is_driven() {
        let written = WindowSpec::new(390, 844);
        for platform in TargetPlatform::ALL {
            let mut t = Tester::attach(hello(written.platform(platform)), written);
            t.expect(&find::text("Hello"), exists());
            t.finish();
        }
    }

    /// A window that differs from the spec in one fact is refused, and the refusal names that
    /// fact alone, with what the window has and what the spec fixes.
    #[test]
    fn a_window_that_is_another_is_refused_by_the_fact_that_differs() {
        let spec = WindowSpec::new(390, 844)
            .platform(TargetPlatform::iOS)
            .safe_area(EdgeInsets::new(47.0, 0.0, 34.0, 0.0));
        let twice = DevicePixelRatio::try_new(2.0).expect("2 is a screen's ratio");
        let table = [
            (
                WindowSpec::new(390, 800)
                    .platform(TargetPlatform::iOS)
                    .safe_area(EdgeInsets::new(47.0, 0.0, 34.0, 0.0)),
                ": its size is 390 x 800, not 390 x 844\n",
            ),
            (spec.scale(twice), ": its scale is 2, not 1\n"),
            (
                spec.platform(TargetPlatform::Android),
                ": it follows the conventions of android, not of ios\n",
            ),
            (
                spec.safe_area(EdgeInsets::ZERO),
                ": its safe area is top 0, right 0, bottom 0, left 0, \
                 not top 47, right 0, bottom 34, left 0\n",
            ),
        ];
        for (window, named) in table {
            let refused = Tester::try_attach(hello(window), spec)
                .expect_err("the window is not the one the scenario is written for");
            assert!(
                matches!(refused, TestError::WindowMismatch { .. }),
                "{refused:?}"
            );
            let shown = refused.to_string();
            let named = format!("the scenario is written for another window{named}");
            assert!(shown.contains(&named), "{shown} does not name {named}");
            assert_eq!(refused.diagnosis().verb, "attach");
        }
        Tester::attach(hello(spec), spec).finish();
    }

    /// A tester over a lent connection drives its window whatever the size, asks its end only the checks
    /// the connection can make.
    #[test]
    fn a_lent_connection_is_driven_in_any_window() {
        let field = || RawTextField::new(TextEditingController::new());
        let odd = TestWindow::new(WindowSpec::new(333, 777));
        let mut lent = FramelessConnection::new(Headless::mount(field(), &odd));
        let mut t = Tester::attach_any(&mut lent);
        let written = find::role(Role::TextInput);
        t.set_value(&written, "one");
        t.expect(&written, value("one"));
        t.finish();

        let mut audited = Headless::mount(field(), &odd);
        let t = Tester::attach_any(&mut audited);
        let report = t.try_finish().expect_err("the audit finds the field");
        assert!(!report.unpassed.is_empty(), "{report}");
    }

    /// Only a step whose target lacks what it needed leaves a check undecided, and the check names it.
    #[test]
    fn a_step_the_target_cannot_do_is_cannot_verify() {
        let mut lacking = ErrorObject::new(ErrorCode::NotSupported, "no lane");
        lacking.capability = Some("os_input".to_owned());
        let unnamed = ErrorObject::new(ErrorCode::NotSupported, "no lane");
        let missing = ErrorObject::new(ErrorCode::NotFound, "no window");
        for (error, capability) in [
            (lacking, Some("os_input")),
            (unnamed, Some("unnamed")),
            (missing, None),
        ] {
            let window = WindowlessConnection::new(CallError::Failed(error));
            let error = Tester::try_attach_any(window).expect_err("there is no window to drive");
            assert_eq!(error.is_cannot_verify(), capability.is_some(), "{error:?}");
            assert_eq!(error.missing_capability().as_deref(), capability);
            assert_eq!(error.diagnosis().verb, "attach_any");
        }
    }

    /// The spec's size and safe area hold within half a pixel along each side, and a fact the window does
    /// not say is a difference where the spec fixes it.
    #[test]
    fn a_placement_differs_by_more_than_half_a_pixel_and_by_what_it_does_not_say() {
        let spec = WindowSpec::new(390, 844);
        let sized = |width: f64, height: f64| {
            let window = WindowId::nth(1).expect("one is a handle");
            Placement::new(window, LogicalSize::new(width, height), 1.0)
        };
        assert_eq!(
            spec.differences(&sized(390.5, 843.5), None),
            Vec::<String>::new()
        );
        for (width, height) in [(391.0, 844.0), (390.0, 843.0)] {
            assert_eq!(
                spec.differences(&sized(width, height), None),
                [format!("its size is {width} x {height}, not 390 x 844")]
            );
        }
        let fixed = spec
            .platform(TargetPlatform::iOS)
            .safe_area(EdgeInsets::new(47.0, 0.0, 34.0, 0.0));
        assert_eq!(
            fixed.differences(&sized(390.0, 844.0), None),
            [
                "it does not say whose conventions it follows, not of ios",
                "it does not say its safe area, not top 47, right 0, bottom 34, left 0",
            ]
        );
        let mut on_ios = Environment::new(sized(0.0, 0.0).window, Brightness::Light);
        on_ios.platform = Some(Platform::Ios);
        let safe = |top, right, bottom, left| {
            fixed.differences(
                &sized(390.0, 844.0).safe_area(LogicalInsets::new(top, right, bottom, left)),
                Some(&on_ios),
            )
        };
        assert_eq!(safe(47.5, 0.5, 33.5, 0.0), Vec::<String>::new());
        for (top, right, bottom, left) in [
            (48.0, 0.0, 34.0, 0.0),
            (47.0, 1.0, 34.0, 0.0),
            (47.0, 0.0, 33.0, 0.0),
            (47.0, 0.0, 34.0, 1.0),
        ] {
            assert_eq!(
                safe(top, right, bottom, left),
                [format!(
                    "its safe area is top {top}, right {right}, bottom {bottom}, left {left}, \
                     not top 47, right 0, bottom 34, left 0"
                )]
            );
        }
    }

    /// An application that showed no window is no tester: each way the connection fails is its
    /// own error, which says the attach failed and where.
    #[test]
    fn a_connection_without_a_window_is_refused_with_its_own_error() {
        let refusal = |code| CallError::Failed(ErrorObject::new(code, "no window"));
        let attach = |error| {
            Tester::try_attach(WindowlessConnection::new(error), WindowSpec::default())
                .expect_err("there is no window to drive")
        };
        let missing = attach(refusal(ErrorCode::NotFound));
        assert!(matches!(missing, TestError::Agent { .. }), "{missing:?}");
        assert_eq!(missing.diagnosis().verb, "attach");
        assert_eq!(missing.diagnosis().step, 1);
        assert_eq!(missing.diagnosis().outline, "(no window was attached)");
        assert_eq!(missing.diagnosis().caller.file(), file!());
        let unable = attach(refusal(ErrorCode::NotSupported));
        assert!(
            matches!(unable, TestError::NotSupported { .. }),
            "{unable:?}"
        );
        let silent = attach(CallError::Unanswered {
            may_have_run: false,
            released: true,
        });
        assert!(
            matches!(
                silent,
                TestError::Unanswered {
                    may_have_run: false,
                    released: true,
                    ..
                }
            ),
            "{silent:?}"
        );
    }

    /// The end of a test asks its connection the checks the connection says it can make: a field
    /// nobody named fails the end of a test in process, and the end of a test over a connection
    /// that audits nothing releases it and passes.
    #[test]
    fn an_end_is_judged_by_the_checks_its_connection_can_make() {
        let unnamed = || {
            Headless::mount(
                RawTextField::new(TextEditingController::new()),
                &TestWindow::default(),
            )
        };
        let spec = WindowSpec::default();
        let report = Tester::attach(RecordingConnection::new(unnamed()), spec)
            .try_finish()
            .expect_err("the audit finds the field");
        assert!(!report.unpassed.is_empty(), "{report}");
        Tester::attach(FramelessConnection::new(unnamed()), spec).finish();
    }
}
