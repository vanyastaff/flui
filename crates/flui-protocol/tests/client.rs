//! The client vocabulary of ADR-0400 §1 and §7: what a call's failure says to a report, what a
//! test's end asks by default, and that a passed check is never an unpassed one.

use flui_protocol::audit::{AuditFinding, AuditReport, AuditRule};
use flui_protocol::client::{CallError, EndChecks};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::report::{Check, CheckFailure, Outcome, UnpassedCheck};
use flui_protocol::tree::{ElementId, ElementRef, WindowId};

#[test]
fn a_call_s_failure_is_cannot_verify_only_when_the_target_lacks_something() {
    let mut lacking = ErrorObject::new(ErrorCode::NotSupported, "no OS lane");
    lacking.capability = Some("os_input".to_owned());
    let table = [
        (
            "lacks a named capability",
            CallError::Failed(lacking),
            Some("os_input"),
        ),
        (
            "lacks an unnamed one",
            CallError::Failed(ErrorObject::new(ErrorCode::NotSupported, "no")),
            Some("unnamed"),
        ),
        (
            "refused",
            CallError::Failed(ErrorObject::new(ErrorCode::NotFound, "nothing matched")),
            None,
        ),
        (
            "unanswered",
            CallError::Unanswered {
                may_have_run: true,
                released: false,
            },
            None,
        ),
    ];
    for (case, error, capability) in table {
        assert_eq!(error.is_cannot_verify(), capability.is_some(), "{case}");
        assert_eq!(error.missing_capability().as_deref(), capability, "{case}");
        let check = Check::from_result::<(), _>(case, &Err(error));
        match capability {
            Some(lacking) => assert!(
                matches!(
                    &check.outcome,
                    Outcome::CannotVerify { capability: Some(named), .. } if named == lacking
                ),
                "{case}: {check:?}"
            ),
            None => assert!(
                matches!(check.outcome, Outcome::Failed { .. }),
                "{case}: {check:?}"
            ),
        }
    }
}

#[test]
fn a_test_s_end_asks_every_check_by_default() {
    let checks = EndChecks::default();
    assert!(checks.settle && checks.semantics && checks.drop_ledger && checks.left_behind);
    assert_eq!(
        checks.audit,
        [
            AuditRule::Unnamed,
            AuditRule::ContentOverflow,
            AuditRule::TextCut,
            AuditRule::Unreachable,
            AuditRule::NoKeyboard,
            AuditRule::FocusOrder,
            AuditRule::OffCentre,
            AuditRule::NoAlternative,
            AuditRule::SameName,
            AuditRule::Covered,
            AuditRule::NearMiss,
        ]
    );
    assert_eq!(checks.expected, []);
    let none = EndChecks::none();
    assert!(!none.settle && !none.semantics && !none.drop_ledger);
    assert!(!none.left_behind && none.audit.is_empty());
    assert_eq!(
        EndChecks::none()
            .settle(true)
            .audit(vec![AuditRule::TextContrast]),
        EndChecks::default()
            .semantics(false)
            .drop_ledger(false)
            .left_behind(false)
            .audit(vec![AuditRule::TextContrast])
    );
}

#[test]
fn a_passed_check_is_never_unpassed() {
    assert_eq!(
        UnpassedCheck::try_from_check(Check::new("held", Outcome::Passed)),
        None
    );
    let failed = Check::new(
        "released",
        Outcome::Failed {
            reason: "a key stays down".to_owned(),
        },
    );
    assert_eq!(
        UnpassedCheck::try_from_check(failed.clone()).map(|unpassed| unpassed.check().clone()),
        Some(failed)
    );
    assert!(matches!(
        UnpassedCheck::cannot_verify("ledger", "no ledger", None)
            .check()
            .outcome,
        Outcome::CannotVerify { .. }
    ));
}

/// What an audit at a test's end leaves unpassed: a finding nobody expects, an expected one that is
/// missing, and whatever a report cut short or a rule not run whole leaves unknown.
#[test]
fn an_audit_at_the_end_passes_only_what_the_test_expects() {
    let window = WindowId::nth(1).expect("nonzero");
    let found = |rule, count: usize| {
        let element = ElementRef::new(window, ElementId::nth(3).expect("nonzero"));
        vec![AuditFinding::new(rule, element, "no room".to_owned()); count]
    };
    let cut = AuditRule::TextCut;
    let checks = EndChecks::none().expect_finding(cut, "cut on purpose");
    let past_the_list = AuditReport::MAX_FINDINGS + 1;
    let outcomes = |report: &AuditReport| -> Vec<(String, bool)> {
        checks
            .judge_audit(report)
            .into_iter()
            .map(|unpassed| {
                let check = unpassed.check();
                let failed = matches!(check.outcome, Outcome::Failed { .. });
                (check.name.clone(), failed)
            })
            .collect()
    };
    let audit = |rule| format!("audit {rule:?}");
    let table = [
        ("found", AuditReport::new(vec![cut], found(cut, 1)), vec![]),
        (
            "missing",
            AuditReport::new(vec![cut], Vec::new()),
            vec![(audit(cut), true)],
        ),
        (
            "another rule's",
            AuditReport::new(
                vec![cut],
                [found(cut, 1), found(AuditRule::Unnamed, 1)].concat(),
            ),
            vec![("audit".to_owned(), true)],
        ),
        (
            "cut short with only expected ones listed",
            AuditReport::new(vec![cut], found(cut, past_the_list)),
            vec![("audit".to_owned(), false)],
        ),
        (
            "cut short before the expected rule",
            AuditReport::new(vec![cut], found(AuditRule::Unnamed, past_the_list)),
            vec![("audit".to_owned(), true)],
        ),
        (
            "not run",
            AuditReport::new(Vec::new(), Vec::new()).not_checked(cut, "no frame"),
            vec![(audit(cut), false)],
        ),
    ];
    for (case, report, expected) in table {
        assert_eq!(outcomes(&report), expected, "{case}");
    }
}
