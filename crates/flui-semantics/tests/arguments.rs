//! What a custom action takes (ADR-0526): a node offers the arguments beside the label, an agent reads them
//! in the state the label is read in, and a change of them alone grows the revision and tells the platform
//! nothing.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::rc::Rc;

use flui_protocol::act::ActionRequest;
use flui_protocol::arguments::CommandCall;
use flui_protocol::snapshot::ChangedField;
use flui_protocol::tree::{ElementId, ReadQuery};
use flui_semantics::arguments::{
    ArgumentForm, ArgumentForms, ArgumentKind, ArgumentReader, ArgumentValues, FilledArgument,
    OpenField, arguments_of,
};
use flui_semantics::{
    ActionCall, ActionOutcome, SemanticsAction, SemanticsActionError, SemanticsActionHandler,
    SemanticsConfiguration, SemanticsOwner, SemanticsRole, Toggled, WireActionError,
};

use crate::fixture::{Fixture, element, placement};
use crate::run_alone::RunAlone as _;

/// The arguments of an operation that takes `held`, one of `most`.
fn count(held: u32, most: u32) -> Vec<ArgumentForm> {
    let count = OpenField::new("count", "How many.", &held);
    arguments_of([count.least(1).most(most).filled()]).expect("it is in its bounds")
}

/// A handler of a click or of a command that adds the count a call gives, one of twelve and one by itself, to
/// `taken`.
fn takes(taken: &Rc<RefCell<Vec<u32>>>) -> SemanticsActionHandler {
    let taken = Rc::clone(taken);
    SemanticsActionHandler::reading_arguments(move |call| {
        let mut held = 1;
        if let ActionCall::Click { arguments } | ActionCall::CustomAction { arguments, .. } = &call
            && let Some(mut reader) = ArgumentReader::new(arguments)
        {
            reader.read("count", &mut held);
            let made = OpenField::new("count", "How many.", &held);
            let made = arguments_of([made.least(1).most(12).filled()]);
            reader.finish(made, || Ok(count(1, 12)))?;
        }
        taken.borrow_mut().push(held);
        Ok(ActionOutcome::Performed)
    })
}

/// A row that offers to add apples, with `forms`, and beside it to remove them.
fn row(config: &mut SemanticsConfiguration, adds: &SemanticsActionHandler, forms: ArgumentForms) {
    config.remove_action(SemanticsAction::CustomAction);
    config.set_label("Apples");
    config.add_custom_action("Add Apples", adds.clone().offering(forms));
    config.add_custom_action("Remove Apples", SemanticsActionHandler::new(|_| {}));
}

fn shelf(adds: &SemanticsActionHandler, forms: ArgumentForms) -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_role(SemanticsRole::Window);
    });
    f.add(Some(1), 2, (0.0, 0.0, 200.0, 40.0), |c| row(c, adds, forms));
    f
}

/// The commands of `id` and the arguments each takes, as an agent reads them.
fn offered(owner: &SemanticsOwner, id: ElementId) -> Vec<String> {
    let query = ReadQuery::new().root(id).max_depth(0);
    let tree = owner.read_wire(&query, placement()).expect("a tree");
    let node = tree.nodes.iter().next().expect("the row").node().clone();
    let takes = |label: &String| {
        let mut forms = node.forms.iter();
        let form = forms.find(|form| form.command.as_ref() == Some(label));
        let arguments = form.map_or(&[][..], |form| &form.arguments);
        let mut line = label.clone();
        for ArgumentForm {
            name,
            kind,
            default,
            ..
        } in arguments
        {
            write!(line, " {name}: {kind} = {default}").expect("a text takes every write");
        }
        line
    };
    node.commands.iter().map(takes).collect()
}

/// A bound that changed by itself is read beside the label it belongs to, before the flush and after it. The
/// flush tells the platform nothing, which has no word for it, and the tree has another revision; equal
/// arguments made anew are no change.
#[test]
fn a_bound_that_changed_alone_is_an_agents_to_read() {
    let adds = takes(&Rc::default());
    let mut f = shelf(&adds, count(1, 12).into());
    let told = Rc::new(Cell::new(0));
    let tells = Rc::clone(&told);
    f.owner
        .set_callback(Rc::new(move |_| tells.set(tells.get() + 1)));
    f.owner.flush();
    let apples = element(2).element;
    let full = ["Add Apples count: 1..=12 = 1", "Remove Apples"];
    assert_eq!(offered(&f.owner, apples), full);
    let (told_first, first) = (told.get(), f.owner.revision());
    let before = f.owner.snapshot_wire(placement()).expect("a tree");

    f.rebuild(2, &[], |c| row(c, &adds, count(1, 12).into()));
    f.owner.flush();
    assert_eq!(f.owner.revision(), first, "the same arguments, made anew");

    f.rebuild(2, &[], |c| row(c, &adds, count(1, 3).into()));
    let fewer = ["Add Apples count: 1..=3 = 1", "Remove Apples"];
    assert_eq!(offered(&f.owner, apples), fewer, "before the flush");
    f.owner.flush();
    assert_eq!(offered(&f.owner, apples), fewer, "after it");
    assert!(f.owner.revision() > first, "the tree is another one");
    assert_eq!(told.get(), told_first, "the platform is told nothing");
    let after = f.owner.snapshot_wire(placement()).expect("a tree");
    let delta = before.delta_to(&after, false, 10);
    let changed = delta.changed.iter().map(|of| (of.node.id, &*of.changed));
    let changed: Vec<_> = changed.collect();
    assert_eq!(changed, [(apples, &[ChangedField::Actions][..])]);
}

/// The values of a call reach the handler of the command, which refuses the wrong ones with nothing done. A
/// command that takes none refuses any, and only a command is given some.
#[test]
fn the_values_of_a_call_reach_the_command() {
    let taken = Rc::<RefCell<Vec<u32>>>::default();
    let f = shelf(&takes(&taken), count(1, 12).into());
    let apples = element(2).element;
    let asked = |call: CommandCall| {
        let request = ActionRequest::command(apples, call);
        let resolved = f
            .owner
            .resolve_wire_action(&request)
            .expect("it is offered");
        let resolved = f.owner.resolve_action(resolved);
        resolved.expect("the owner routes it").run_alone()
    };
    let add = |count: i32| CommandCall::new("Add Apples").with("count", count);
    assert_eq!(asked(add(12)), Ok(ActionOutcome::Performed));
    assert_eq!(asked("Add Apples".into()), Ok(ActionOutcome::Performed));
    let refused = asked(add(13)).expect_err("there are twelve");
    assert_eq!(refused.to_string(), "count takes 1..=12, not 13");
    assert_eq!(refused.forms, count(1, 12));
    assert_eq!(*taken.borrow(), [12, 1]);

    let refused = asked(CommandCall::new("Remove Apples").with("count", 1));
    let refused = refused.expect_err("it takes nothing");
    assert_eq!(refused.to_string(), "there is no argument count");

    let refused = |request: ActionRequest| {
        let refused = f.owner.resolve_wire_action(&request);
        let refused = refused.expect_err("the request is wrong");
        assert!(matches!(refused, WireActionError::InvalidArgument { .. }));
        refused.to_string()
    };
    let mut focus = ActionRequest::new(apples, flui_protocol::wire::ActionName::Focus);
    focus.arguments = add(1).arguments;
    assert_eq!(refused(focus), "only a click and command take arguments");
    let long = CommandCall::new("Add Apples").with("note", "x".repeat(64 * 1024));
    let long = ActionRequest::command(apples, long);
    assert_eq!(
        refused(long),
        "the arguments of a call are larger than 64 KiB"
    );
}

/// A click takes arguments under every name the element offers it by, and by no other. What it takes is told of
/// as a command's is: a bound that changed alone is another revision.
#[test]
fn a_click_takes_arguments_by_every_name_it_goes_by() {
    use flui_protocol::wire::ActionName;

    type Is = fn(&mut SemanticsConfiguration);
    let elements: [(Is, &[ActionName]); 3] = [
        (
            |c| {
                c.set_role(SemanticsRole::Button);
            },
            &[ActionName::Invoke],
        ),
        (
            |c| {
                c.set_role(SemanticsRole::CheckBox);
                c.set_toggled(Some(Toggled::Off));
            },
            &[ActionName::Toggle],
        ),
        (
            |c| {
                c.set_role(SemanticsRole::Tab);
                c.set_selected(true);
            },
            &[ActionName::Select],
        ),
    ];
    for (is, names) in elements {
        let taken = Rc::<RefCell<Vec<u32>>>::default();
        let adds = takes(&taken);
        let of = |c: &mut SemanticsConfiguration, most| {
            is(c);
            let click = adds.clone().offering(count(1, most).into());
            c.add_action(SemanticsAction::Click, click);
        };
        let mut f = Fixture::new();
        f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
            c.set_role(SemanticsRole::Window);
        });
        f.add(Some(1), 2, (0.0, 0.0, 200.0, 40.0), |c| of(c, 12));
        f.owner.flush();
        let button = element(2).element;
        let read = |owner: &SemanticsOwner| {
            let query = ReadQuery::new().root(button).max_depth(0);
            let tree = owner.read_wire(&query, placement()).expect("a tree");
            tree.nodes.iter().next().expect("it").node().clone()
        };
        let node = read(&f.owner);
        let clicks = [ActionName::Invoke, ActionName::Toggle, ActionName::Select];
        let (offered, others): (Vec<_>, Vec<_>) = clicks
            .into_iter()
            .partition(|name| node.actions.contains(name));
        assert_eq!(offered, names, "{node:?}");
        let forms = node.forms.iter().map(|form| (form.action, &form.command));
        let told = offered.iter().map(|name| (*name, &None));
        assert!(forms.eq(told), "{node:?}");

        let asked = |name| {
            let mut request = ActionRequest::new(button, name);
            request.arguments = ArgumentValues::new().with("count", 12);
            f.owner.resolve_wire_action(&request)
        };
        for name in others {
            assert!(asked(name).is_err(), "{name:?} is no name of it");
        }
        for (at, name) in offered.into_iter().enumerate() {
            let resolved = asked(name).expect("it is offered");
            let routed = f.owner.resolve_action(resolved);
            let routed = routed.expect("the owner routes it");
            assert_eq!(routed.run_alone(), Ok(ActionOutcome::Performed));
            assert_eq!(taken.borrow()[at..], [12], "{name:?}");
        }

        let first = f.owner.revision();
        f.rebuild(2, &[], |c| of(c, 12));
        f.owner.flush();
        assert_eq!(f.owner.revision(), first, "the same arguments, made anew");
        f.rebuild(2, &[], |c| of(c, 3));
        f.owner.flush();
        assert!(f.owner.revision() > first, "the tree is another one");
        let least = read(&f.owner).forms[0].arguments[0].kind.to_string();
        assert_eq!(least, "1..=3");
    }
}

/// A command keeps being the one an agent read while its arguments change.
#[test]
fn a_command_whose_arguments_changed_is_the_same_command() {
    let taken = Rc::<RefCell<Vec<u32>>>::default();
    let adds = takes(&taken);
    let mut f = shelf(&adds, count(1, 12).into());
    let add = CommandCall::new("Add Apples").with("count", 2);
    let request = ActionRequest::command(element(2).element, add);
    let resolved = f
        .owner
        .resolve_wire_action(&request)
        .expect("it is offered");
    f.rebuild(2, &[], |c| row(c, &adds, count(1, 3).into()));
    let resolved: Result<_, SemanticsActionError> = f.owner.resolve_action(resolved);
    let did = resolved.expect("it is the same command").run_alone();
    assert_eq!(did, Ok(ActionOutcome::Performed));
    assert_eq!(*taken.borrow(), [2]);
}

/// What one field takes, and the text of the refusal where it is filled out of its bounds.
fn written(filled: FilledArgument) -> Result<String, String> {
    let forms = arguments_of([filled]).map_err(|wrong| wrong.to_string())?;
    Ok(format!("{} = {}", forms[0].kind, forms[0].default))
}

/// A form lists the first of many choices and says how many more there are. Each of them is one a field may
/// hold, listed or not.
#[test]
fn one_of_many_choices_is_told_by_the_first_of_them() {
    let all: Vec<u32> = (0..70).collect();
    let held = |held: u32| written(OpenField::new("page", "", &held).one_of(&all).filled());
    let line = held(69).expect("it is the last of them");
    assert!(line.starts_with("0|1|2|"), "{line}");
    assert!(line.contains("|63|") && !line.contains("64"), "{line}");
    assert!(
        line.contains(" 6 more") && line.ends_with(" = 69"),
        "{line}"
    );
    assert!(held(70).is_err());

    let forms = arguments_of([OpenField::new("page", "", &0_u32).one_of(&all).filled()]);
    let [form] = &*forms.expect("the first of them") else {
        panic!("one field is one form");
    };
    let ArgumentKind::Choice { values, more } = &form.kind else {
        panic!("{form:?}");
    };
    assert_eq!((values.len(), *more), (ArgumentKind::MAX_LISTED, 6));
}

/// A text takes at most what its form says, and one that is listed is taken however long it is.
#[test]
fn only_the_limit_a_form_tells_holds_for_a_text() {
    let long = "x".repeat(5_000);
    let values = ArgumentValues::new().with("note", long.as_str());
    let read = |form: fn(&String) -> FilledArgument| {
        let mut reader = ArgumentReader::new(&values).expect("a value is given");
        let mut note = String::new();
        reader.read("note", &mut note);
        let made = arguments_of([form(&note)]);
        reader.finish(made, || Ok(Vec::new()))
    };
    let refused = read(|note| OpenField::new("note", "", note).filled());
    let refused = refused.expect_err("it is longer than any text of a call");
    assert!(
        refused.to_string().starts_with("note takes text"),
        "{refused}"
    );
    let taken = read(|note| {
        let templates = ["short".to_owned(), "x".repeat(5_000)];
        OpenField::new("note", "", note).one_of(&templates).filled()
    });
    assert_eq!(taken, Ok(()));
}

/// An intent written by hand may read a value and tell nothing of it, or tell of one it does not read. A call
/// that gives such a value is refused rather than done without it.
#[test]
fn a_value_that_is_only_read_or_only_told_of_is_refused() {
    let given = ArgumentValues::new().with("count", "many").with("size", 2);
    let mut reader = ArgumentReader::new(&given).expect("values are given");
    reader.read("count", &mut 1_u32);
    let told = arguments_of([OpenField::new("size", "", &1_u32).filled()]);
    let refused = reader.finish(told, || Ok(Vec::new()));
    let refused = refused.expect_err("neither is an argument");
    assert_eq!(
        refused.to_string(),
        "there is no argument count; there is no argument size"
    );
}

/// An intent written by hand may refuse a value and leave out the form of its field. The value is told once, as
/// the intent refused it.
#[test]
fn a_value_refused_without_its_form_is_told_once() {
    let given = ArgumentValues::new().with("count", 9);
    let mut reader = ArgumentReader::new(&given).expect("a value is given");
    let mut count = 1_u32;
    reader.read("count", &mut count);
    let mut refused = arguments_of([OpenField::new("count", "", &count).most(4).filled()])
        .expect_err("nine is too many");
    refused.forms.clear();
    let refused = reader.finish(Err(refused), || Ok(Vec::new()));
    let refused = refused.expect_err("nine is too many");
    assert_eq!(refused.to_string(), "count takes 0..=4, not 9");
}
