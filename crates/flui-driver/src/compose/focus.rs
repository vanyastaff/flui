//! The keyboard focus of an act that types, where the driver composes the act.
//!
//! A key and a text go to whatever holds the window's focus, so nothing is sent until the app says
//! the focus is on the target, by the rule the app's own agent follows (ADR-0400 §2): an element
//! that holds the focus, itself or in a node under it, keeps it and is not tapped, so the caret an
//! earlier call placed stays; a point is tapped, and has the focus once its tap moved it to another
//! node, or on the node a pointer at the point reaches. Unlike the agent, the driver cannot hold
//! other input back between its check and its keys.

use std::time::Duration;

use flui_protocol::act::{
    ActParams, ActionabilityCheck, ActionabilityParams, Effect, EffectKind, FocusPlace,
};
use flui_protocol::error::ErrorCode;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::gestures::{self, Defaults};
use flui_protocol::input::{GestureOptions, PointerButton};
use flui_protocol::locator::{LocateParams, Locator};
use flui_protocol::method::{self, Method};
use flui_protocol::tree::{ElementRef, WindowId};
use flui_protocol::wire::ActionName;

use super::{Aim, act, quiet, until};
use crate::driver::Driver;
use crate::error::{Error, Result};

/// How long past its deadline an act that has just moved the focus waits to see it there: the
/// frames that take the operating system's input and draw the focus.
const FOCUS_SHOWS: Duration = Duration::from_millis(100);

/// How an act that types gives its target the focus.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusBy {
    /// A tap by the act's own path, as a person focuses a field.
    Tap,
    /// The element's focus action, whatever the act's path: a tap would press what the keys are
    /// about to press. A point, which offers no action, is tapped.
    Action,
}

/// The focus an act that types gives what `aim` names, and holds it to.
pub(super) struct Focus {
    aim: Aim,
    /// The check the target has to pass: [`ActionabilityCheck::Focused`], or
    /// [`ActionabilityCheck::Editable`] for a text, which a field has to take.
    wanted: ActionabilityCheck,
    /// On the connection's clock.
    deadline: Duration,
    /// How long the act was given, for its refusal.
    timeout: Duration,
    /// The app says where its focus is. One that serves no `element.locate` does not for a point,
    /// which is then tapped and typed into as it stands.
    says: bool,
    /// The act has asked for the focus: a refusal from here on is `incidental`.
    asked: bool,
    /// The element the focus was found on: the target, or for a point the node its tap left the focus
    /// on.
    landed: Option<ElementRef>,
}

/// What the app says of the focus and the target.
struct Reading {
    place: FocusPlace,
    editable: bool,
}

impl Focus {
    /// The focus of an act on `aim` that has `timeout`, up to `deadline`.
    pub(super) fn new(
        driver: &Driver,
        aim: Aim,
        wanted: ActionabilityCheck,
        (deadline, timeout): (Duration, Duration),
    ) -> Self {
        Self {
            aim,
            wanted,
            deadline,
            timeout,
            says: aim.element.is_some() || driver.serves(method::ElementLocate::NAME),
            asked: false,
            landed: None,
        }
    }

    /// Give the target the focus, unless it has it, and hold the act until the app says that it is
    /// there.
    ///
    /// # Errors
    ///
    /// [`Error::NotActionable`] naming the check that never held within the act's timeout, with the
    /// effect `incidental` once the act had asked for the focus.
    pub(super) fn give(
        &mut self,
        driver: &mut Driver,
        options: &GestureOptions,
        by: FocusBy,
    ) -> Result<()> {
        // Where the focus is before the act moves it. A move no frame has drawn yet is waited for,
        // since a tap on a field that has just taken the focus would move its caret.
        let aim = self.aim;
        let (place, before) = match aim.element {
            Some(element) => {
                let reading = self.until(driver, |driver| Self::of_element(driver, element))?;
                (reading.place, None)
            }
            None if self.says => (
                FocusPlace::Elsewhere,
                self.until(driver, |driver| drawn_focus(driver, aim.window))?,
            ),
            None => (FocusPlace::Elsewhere, None),
        };
        if place != FocusPlace::Within {
            self.move_focus(driver, options, by, place)?;
        }
        if !self.says {
            return Ok(());
        }
        let deadline = driver.clock().saturating_add(FOCUS_SHOWS);
        self.deadline = self.deadline.max(deadline);
        let wanted = self.wanted;
        let landed = self.until(driver, |driver| {
            let (element, reading) = if let Some(element) = aim.element {
                (element, Self::of_element(driver, element)?)
            } else {
                let Some(focused) = focused(driver, aim.window)? else {
                    return Ok(Err(ActionabilityCheck::Focused));
                };
                let reading = Self::of_point(driver, focused, aim.point, before)?;
                (focused, reading)
            };
            Ok(reading.and_then(|reading| reading.passes(wanted).map(|()| element)))
        })?;
        self.landed = Some(landed);
        Ok(())
    }

    /// Ask for the focus from `place`.
    fn move_focus(
        &mut self,
        driver: &mut Driver,
        options: &GestureOptions,
        by: FocusBy,
        place: FocusPlace,
    ) -> Result<()> {
        if let (FocusBy::Action, Some(element)) = (by, self.aim.element) {
            let focus = ActParams::new(element, ActionName::Focus).timeout_ms(0);
            let on_line = place.is_on_line();
            // An element that offers the focus and refuses it may take it a frame later, once a dialog over it
            // has closed, say.
            let given = self.until(driver, |driver| {
                match driver.agent::<method::ElementPerformAction>(focus.clone(), Duration::ZERO) {
                    Ok(outcome) if outcome.effect.kind != EffectKind::Declined => Ok(Ok(true)),
                    Ok(_) if !on_line => Ok(Err(ActionabilityCheck::Focused)),
                    Ok(_) | Err(Error::ActionUnsupported { .. }) => Ok(Ok(false)),
                    Err(error) => Err(error),
                }
            })?;
            if !given {
                // The control it is part of has the focus, and it takes none of its own.
                return if on_line {
                    Ok(())
                } else {
                    Err(self.refused(ActionabilityCheck::Focused))
                };
            }
        } else {
            let tap = gestures::tap(
                self.aim.point,
                PointerButton::Primary,
                &Defaults::WINDOWLESS,
            );
            act(
                driver,
                self.aim,
                &quiet(options),
                tap,
                Some(ActionName::Focus),
            )?;
        }
        self.asked = true;
        Ok(())
    }

    /// Hold the act until the target passes again, after keys of the act's own: what they reached
    /// may have moved the focus on.
    pub(super) fn check_again(&mut self, driver: &mut Driver) -> Result<()> {
        let Some(landed) = self.landed else {
            return Ok(());
        };
        self.asked = true;
        let deadline = driver.clock().saturating_add(FOCUS_SHOWS);
        self.deadline = self.deadline.max(deadline);
        let wanted = self.wanted;
        self.until(driver, |driver| {
            let reading = Self::of_element(driver, landed)?;
            Ok(reading.and_then(|reading| reading.passes(wanted)))
        })
    }

    /// Read with `read` after each frame until the act's deadline ([`until`]).
    fn until<T>(
        &self,
        driver: &mut Driver,
        read: impl FnMut(&mut Driver) -> Result<std::result::Result<T, ActionabilityCheck>>,
    ) -> Result<T> {
        until(driver, self.aim.window, self.deadline, read)
            .map_err(|error| self.failed(error))?
            .map_err(|failed| self.refused(failed))
    }

    /// `error`, which ended the act: with the effect `incidental` once the act had asked for the
    /// focus and `error` names no effect of its own.
    pub(super) fn failed(&self, error: Error) -> Error {
        if self.asked {
            error.after_incidental()
        } else {
            error
        }
    }

    fn of_element(
        driver: &mut Driver,
        element: ElementRef,
    ) -> Result<std::result::Result<Reading, ActionabilityCheck>> {
        let params = ActionabilityParams::new(element);
        let facts = driver.agent::<method::ElementActionability>(params, Duration::ZERO)?;
        Ok(facts
            .focus
            .map(|place| Reading {
                place,
                editable: facts.editable,
            })
            .ok_or(ActionabilityCheck::Focused))
    }

    /// The node that holds the focus, `focused`, against the point `at`, whose tap found the focus on
    /// `before`.
    fn of_point(
        driver: &mut Driver,
        focused: ElementRef,
        at: LogicalPoint,
        before: Option<ElementRef>,
    ) -> Result<std::result::Result<Reading, ActionabilityCheck>> {
        let mut params = ActionabilityParams::new(focused);
        params.point = Some(at);
        let facts = driver.agent::<method::ElementActionability>(params, Duration::ZERO)?;
        if facts.focus.is_none() {
            return Ok(Err(ActionabilityCheck::Focused));
        }
        let place = if before != Some(focused) || facts.receives {
            FocusPlace::Within
        } else {
            FocusPlace::Elsewhere
        };
        Ok(Ok(Reading {
            place,
            editable: facts.editable,
        }))
    }

    fn refused(&self, failed: ActionabilityCheck) -> Error {
        Error::NotActionable {
            failed: Some(failed),
            covered_by: None,
            message: format!(
                "the target was not {} within {} ms",
                failed.name(),
                self.timeout.as_millis()
            ),
            effect: self.asked.then(|| Effect::new(EffectKind::Incidental)),
            retry: ErrorCode::NotActionable.default_retry(),
        }
    }
}

impl Reading {
    /// `Ok` once the keys go to the target and it passes `wanted`; else the check that fails.
    fn passes(&self, wanted: ActionabilityCheck) -> std::result::Result<(), ActionabilityCheck> {
        if !self.place.is_on_line() {
            Err(ActionabilityCheck::Focused)
        } else if wanted == ActionabilityCheck::Editable && !self.editable {
            Err(ActionabilityCheck::Editable)
        } else {
            Ok(())
        }
    }
}

/// The element of `window` that holds the keyboard focus, `None` with it on nothing the tree shows.
fn focused(driver: &mut Driver, window: WindowId) -> Result<Option<ElementRef>> {
    let mut focused = Locator::default();
    focused.state.focused = Some(true);
    first_of(driver, window, focused)
}

/// The first element of `window` that `locator` matches.
fn first_of(driver: &mut Driver, window: WindowId, locator: Locator) -> Result<Option<ElementRef>> {
    let mut params = LocateParams::new(locator.in_window(window));
    params.max_matches = Some(1);
    let found = driver.agent::<method::ElementLocate>(params, Duration::ZERO)?;
    Ok(found.matches.first().map(|first| first.element))
}

/// [`focused`], once the tree shows the focus the window has. Any element says whether it does, so
/// with the focus on none the window's first one is asked: the focus may have just left nothing.
fn drawn_focus(
    driver: &mut Driver,
    window: WindowId,
) -> Result<std::result::Result<Option<ElementRef>, ActionabilityCheck>> {
    let focused = focused(driver, window)?;
    let asked = match focused {
        Some(focused) => Some(focused),
        None => first_of(driver, window, Locator::default())?,
    };
    let Some(asked) = asked else {
        return Ok(Ok(None));
    };
    Ok(Focus::of_element(driver, asked)?.map(|_| focused))
}
