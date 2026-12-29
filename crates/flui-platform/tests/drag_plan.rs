//! The drag start and escalation decision, and the identity representation (ADR-0211).

use std::num::NonZeroU64;
use std::sync::Arc;

use flui_foundation::{DataTransferId, DragSessionId, IdMint, UiRuntimeId};
use flui_platform::transfer::data::{
    DataTransferOffer, DropFeedback, Mime, RepresentationDescriptor, TransferActions,
    TransferFormat,
};
use flui_platform::transfer::drag::{
    AllowedActions, DragError, DragMoment, DragReach, DragRequestError, DragSessionKey,
    IDENTITY_ESSENCE, OsDragStart, OsDragTerms, OsOffer, OsSessionPlan, ProcessNonce,
    plan_os_session, validate_session,
};
use flui_platform::{Unsupported, UnsupportedReason};

const COPY: TransferActions = TransferActions::COPY;
const MOVE: TransferActions = TransferActions::MOVE;
const AT_LEAVE: OsDragStart = OsDragStart::OnLeavingWindow;
const AT_START: OsDragStart = OsDragStart::AtStart;
const AT_LIFT: OsDragStart = OsDragStart::AtLift;

fn key() -> DragSessionKey {
    let session = IdMint::<DragSessionId>::new().next().expect("fresh mint");
    DragSessionKey::new(
        ProcessNonce::from_raw(NonZeroU64::new(0xfeed_beef).expect("nonzero")),
        UiRuntimeId::new(3),
        session,
    )
}

fn plan(
    start: OsDragStart,
    moment: DragMoment,
    reach: DragReach,
    allowed: AllowedActions,
    sibling: bool,
) -> Result<Option<OsSessionPlan>, DragError> {
    plan_os_session(start, moment, reach, allowed, sibling, true)
}

fn offer_of(
    representations: Vec<flui_platform::transfer::data::RepresentationDescriptor>,
) -> DataTransferOffer {
    DataTransferOffer::new(
        DataTransferId::new_gen(0, flui_foundation::generation::Generation::FIRST),
        Arc::from(representations),
    )
}

#[test]
fn the_identity_survives_the_offer() {
    let key = key();
    let offer = offer_of(vec![key.representation()]);
    assert_eq!(DragSessionKey::from_offer(&offer), Some(key));
}

/// The terms of an OS session hold their rules as they are built: an action
/// to advertise, every representation addressable, and the identity last and
/// only there.
///
/// Red-check: build the terms from the parts unchecked.
/// ```diff
/// src/transfer/drag.rs
/// +        if true {
/// +            serialized.push(key.representation());
/// +            return Ok(Self { key, representations: serialized, allowed });
/// +        }
///          if allowed.is_empty() {
///              return Err(DragRequestError::NoActions);
/// ```
#[test]
fn os_drag_terms_refuse_what_no_os_session_may_offer() {
    let text = || RepresentationDescriptor {
        format: TransferFormat::Text,
        declared_len: None,
    };
    let claimed = || RepresentationDescriptor {
        format: custom(&format!("{IDENTITY_ESSENCE};session=9")),
        declared_len: None,
    };
    let of = |format| RepresentationDescriptor {
        format,
        declared_len: None,
    };
    let image = |mime: &str| TransferFormat::Image {
        mime: Mime::new(mime),
    };
    let most = usize::from(u16::MAX);
    // `vec![text(); n]` repeats one media type, so the long rows use a custom
    // type per representation.
    let distinct = |n: usize| -> Vec<RepresentationDescriptor> {
        (0..n)
            .map(|i| of(custom(&format!("application/x-row-{i}"))))
            .collect()
    };
    for (name, serialized, allowed, expected) in [
        ("text under copy", vec![text()], COPY, Ok(2)),
        ("identity alone", Vec::new(), MOVE, Ok(1)),
        (
            "every variant once",
            vec![
                text(),
                of(TransferFormat::Html),
                of(TransferFormat::UriList),
                of(image("image/png")),
                of(custom("application/json")),
            ],
            COPY,
            Ok(6),
        ),
        (
            "an image under the identity's type",
            vec![text(), of(image(IDENTITY_ESSENCE))],
            COPY,
            Err(DragRequestError::ClaimsIdentity),
        ),
        (
            "the identity's type spelled with capitals and parameters",
            vec![of(custom("Application/X-Flui-Drag-Session; process=1"))],
            COPY,
            Err(DragRequestError::ClaimsIdentity),
        ),
        (
            "text and a custom text/plain",
            vec![text(), of(custom("text/plain;charset=utf-8"))],
            COPY,
            Err(DragRequestError::DuplicateFormat),
        ),
        (
            "one image type twice",
            vec![of(image("image/png")), of(image("image/png"))],
            COPY,
            Err(DragRequestError::DuplicateFormat),
        ),
        (
            "two image types",
            vec![of(image("image/png")), of(image("image/jpeg"))],
            COPY,
            Ok(3),
        ),
        (
            "no action",
            vec![text()],
            TransferActions::empty(),
            Err(DragRequestError::NoActions),
        ),
        (
            "a claimed identity",
            vec![text(), claimed()],
            COPY,
            Err(DragRequestError::ClaimsIdentity),
        ),
        (
            "the last index taken by the identity",
            distinct(most),
            COPY,
            Ok(most + 1),
        ),
        (
            "past the last index",
            distinct(most + 1),
            COPY,
            Err(DragRequestError::TooManyRepresentations),
        ),
    ] {
        let key = key();
        let terms = OsDragTerms::try_new(key, serialized, allowed);
        assert_eq!(
            terms
                .as_ref()
                .map(|terms| terms.representations().len())
                .map_err(|error| *error),
            expected,
            "{name}"
        );
        if let Ok(terms) = terms {
            let (last, identity) = terms.indexed().last().expect("the identity");
            assert_eq!(
                DragSessionKey::from_offer(&offer_of(vec![identity.clone()])),
                Some(key),
                "{name}: the identity is last"
            );
            assert_eq!(
                usize::from(last.0),
                terms.representations().len() - 1,
                "{name}"
            );
            assert_eq!(terms.allowed(), allowed, "{name}");
        }
    }
}

#[test]
fn a_foreign_offer_carries_no_identity() {
    assert_eq!(DragSessionKey::from_offer(&offer_of(Vec::new())), None);
}

#[test]
fn the_identity_format_is_known_by_its_media_type_alone() {
    assert!(key().representation().format.is_drag_identity());
    for (format, identity) in [
        (custom(IDENTITY_ESSENCE), true),
        (
            TransferFormat::Image {
                mime: Mime::new(IDENTITY_ESSENCE),
            },
            true,
        ),
        (custom("application/x-flui-drag-session-other"), false),
        (custom("text/plain"), false),
        (TransferFormat::Text, false),
    ] {
        assert_eq!(format.is_drag_identity(), identity, "{format:?}");
    }
}

/// A target's cached answer resolves to the one action a drop takes: the
/// accepted actions the source permits, copy before move before link.
#[test]
fn a_drop_answer_resolves_to_one_permitted_action() {
    const LINK: TransferActions = TransferActions::LINK;
    for (accept, allowed, resolved) in [
        (Some(COPY | MOVE), COPY | MOVE, Some(COPY)),
        (Some(COPY | MOVE), MOVE | LINK, Some(MOVE)),
        (Some(COPY | MOVE | LINK), LINK, Some(LINK)),
        (Some(COPY), COPY, Some(COPY)),
        (Some(MOVE), COPY, None),
        (Some(TransferActions::empty()), COPY, None),
        (None, COPY, None),
    ] {
        assert_eq!(
            DropFeedback { accept }.resolve(allowed),
            resolved,
            "{accept:?} within {allowed:?}"
        );
    }
}

fn custom(mime: &str) -> TransferFormat {
    TransferFormat::Custom {
        mime: Mime::new(mime),
    }
}

#[test]
fn escalation_decision_table() {
    let outside = AllowedActions::new(MOVE, COPY);
    let within = AllowedActions::within(MOVE);
    // Leaving the window with outside actions offers everything and advertises both scopes.
    assert_eq!(
        plan(
            AT_LEAVE,
            DragMoment::LeavesWindow,
            DragReach::System,
            outside,
            false
        ),
        Ok(Some(OsSessionPlan {
            offer: OsOffer::Full,
            advertised: COPY | MOVE
        }))
    );
    // Inside the window nothing escalates on an at-leave backend.
    assert_eq!(
        plan(
            AT_LEAVE,
            DragMoment::Start,
            DragReach::System,
            outside,
            true
        ),
        Ok(None)
    );
    // No outside actions and no sibling: leaving is a move with no target.
    assert_eq!(
        plan(
            AT_LEAVE,
            DragMoment::LeavesWindow,
            DragReach::Runtime,
            within,
            false
        ),
        Ok(None)
    );
    // A sibling presentation makes an identity-only session advertising within_app.
    assert_eq!(
        plan(
            AT_LEAVE,
            DragMoment::LeavesWindow,
            DragReach::Runtime,
            within,
            true
        ),
        Ok(Some(OsSessionPlan {
            offer: OsOffer::IdentityOnly,
            advertised: MOVE
        }))
    );
    // A window-reach session never becomes an OS session.
    assert_eq!(
        plan(
            AT_LEAVE,
            DragMoment::LeavesWindow,
            DragReach::Window,
            outside,
            true
        ),
        Ok(None)
    );
    assert_eq!(
        plan(
            AT_START,
            DragMoment::Start,
            DragReach::Window,
            outside,
            true
        ),
        Ok(None)
    );
    // At-start backends decide at the start and never escalate mid-drag.
    assert_eq!(
        plan(
            AT_START,
            DragMoment::Start,
            DragReach::Runtime,
            within,
            true
        ),
        Ok(Some(OsSessionPlan {
            offer: OsOffer::IdentityOnly,
            advertised: MOVE
        }))
    );
    assert_eq!(
        plan(
            AT_START,
            DragMoment::LeavesWindow,
            DragReach::System,
            outside,
            true
        ),
        Ok(None)
    );
    assert_eq!(
        plan(
            AT_START,
            DragMoment::Start,
            DragReach::Runtime,
            within,
            false
        ),
        Ok(None)
    );
}

/// Where the system lifts the press, the lift alone decides; it decides for no other backend.
#[test]
fn a_lift_is_the_one_moment_of_a_backend_that_lifts() {
    let outside = AllowedActions::new(MOVE, COPY);
    let within = AllowedActions::within(MOVE);
    let full = OsSessionPlan {
        offer: OsOffer::Full,
        advertised: COPY | MOVE,
    };
    let identity = OsSessionPlan {
        offer: OsOffer::IdentityOnly,
        advertised: MOVE,
    };
    let rows = [
        (AT_LIFT, DragMoment::Start, DragReach::System, outside, None),
        (
            AT_LIFT,
            DragMoment::LeavesWindow,
            DragReach::System,
            outside,
            None,
        ),
        (
            AT_LIFT,
            DragMoment::Lift,
            DragReach::System,
            outside,
            Some(full),
        ),
        (
            AT_LIFT,
            DragMoment::Lift,
            DragReach::Runtime,
            within,
            Some(identity),
        ),
        (AT_LIFT, DragMoment::Lift, DragReach::Window, outside, None),
        (AT_START, DragMoment::Lift, DragReach::System, outside, None),
        (AT_LEAVE, DragMoment::Lift, DragReach::System, outside, None),
    ];
    for (start, moment, reach, allowed, expected) in rows {
        assert_eq!(
            plan(start, moment, reach, allowed, true),
            Ok(expected),
            "{start:?} at {moment:?}, reaching {reach:?}"
        );
    }
}

#[test]
fn a_backend_without_a_drag_source_refuses_what_needs_the_os() {
    let outside = AllowedActions::new(MOVE, COPY);
    assert_eq!(
        plan_os_session(
            AT_LEAVE,
            DragMoment::LeavesWindow,
            DragReach::System,
            outside,
            false,
            false
        ),
        Err(DragError::Unsupported(Unsupported::new(
            UnsupportedReason::NotOnThisPlatform
        )))
    );
    assert_eq!(
        plan_os_session(
            AT_LEAVE,
            DragMoment::Start,
            DragReach::System,
            outside,
            false,
            false
        ),
        Ok(None)
    );
}

#[test]
fn session_validation_refusals() {
    let outside = AllowedActions::new(MOVE, COPY);
    assert_eq!(
        validate_session(AllowedActions::default(), DragReach::Runtime, false),
        Err(DragError::NoAllowedActions)
    );
    assert_eq!(
        validate_session(AllowedActions::within(MOVE), DragReach::System, true),
        Err(DragError::NoOutsideActions)
    );
    assert_eq!(
        validate_session(outside, DragReach::System, false),
        Err(DragError::NoSerializedRepresentation)
    );
    // A narrower reach does not excuse outside actions nothing could redeem.
    assert_eq!(
        validate_session(outside, DragReach::Window, false),
        Err(DragError::NoSerializedRepresentation)
    );
    assert_eq!(validate_session(outside, DragReach::System, true), Ok(()));
    assert_eq!(
        validate_session(AllowedActions::within(MOVE), DragReach::Window, false),
        Ok(())
    );
}
