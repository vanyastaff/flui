//! An operation's intent opens fields to an agent (ADR-0526): what `#[derive(Intent)]` tells of them, what it
//! takes and refuses, and how a command of a row is offered with them and done.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;

use flui_foundation::inspect::Inspect;
use flui_protocol::error::ErrorCode;
use flui_testing::scenario::{CommandCall, TestError, TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::arguments::{
    Argument, ArgumentForm, ArgumentReader, ArgumentValue, ArgumentValues, OpenField, arguments_of,
};
use flui_widgets::{
    Action, ActionOutcome, Actions, Alternative, Column, ControlSpec, GestureAlternatives,
    GestureCommand, Intent, Semantics, SizedBox, Text,
};

use flui_testing::a11y::{self, ActionData, ActionRequest, TreeId};

/// A day of the year, which reads and writes itself as `03-31`.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
struct Day {
    month: u8,
    day: u8,
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}-{:02}", self.month, self.day)
    }
}

impl FromStr for Day {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (month, day) = text.split_once('-').ok_or("a day is MM-DD")?;
        let number = |text: &str| text.parse::<u8>().map_err(|error| error.to_string());
        Ok(Self {
            month: number(month)?,
            day: number(day)?,
        })
    }
}

const fn day(month: u8, day: u8) -> Day {
    Day { month, day }
}

#[derive(Clone, Copy, Debug, PartialEq, Inspect, Argument)]
enum Wrapping {
    Plain,
    Gift,
}

/// Every form a field is opened in, beside two that stay the application's.
#[derive(Clone, Debug, PartialEq, Intent)]
struct Order {
    product: &'static str,
    in_stock: u32,
    /// How many of them.
    #[argument(least = 1, most = self.in_stock)]
    count: u32,
    #[argument(least = 0.0, most = 0.5)]
    discount: f32,
    #[argument(most = 8)]
    note: String,
    #[argument]
    wrapping: Wrapping,
    /// The first day it may come.
    #[argument(parse, like = "03-31")]
    from: Day,
    /// The last one.
    #[argument(parse, like = "03-31", least = self.from)]
    until: Option<Day>,
    #[argument(one_of = [6, 12, -1])]
    r#box: i64,
}

const APRIL: Day = day(4, 1);

fn order() -> Order {
    Order {
        product: "Apples",
        in_stock: 12,
        count: 1,
        discount: 0.1,
        note: String::new(),
        wrapping: Wrapping::Plain,
        from: APRIL,
        until: None,
        r#box: 6,
    }
}

/// The order a call makes of [`order`], or what is wrong with the call.
fn ordered(given: &ArgumentValues) -> Result<Order, String> {
    let filled = order();
    let made = filled
        .with_arguments(given)
        .map_err(|wrong| wrong.to_string())?;
    let Some(made) = made else {
        return Ok(filled);
    };
    let made: &dyn Any = &*made;
    let made = made.downcast_ref::<Order>().expect("an order stays one");
    Ok(made.clone())
}

fn written(forms: &[ArgumentForm]) -> Vec<String> {
    let line = |form: &ArgumentForm| {
        let nullable = if form.nullable { "?" } else { "" };
        format!("{}{nullable}: {} = {}", form.name, form.kind, form.default)
    };
    forms.iter().map(line).collect()
}

/// The values `forms` show, as a call gives them back.
fn given_back(forms: &[ArgumentForm]) -> ArgumentValues {
    let given = ArgumentValues::new();
    forms.iter().fold(given, |given, form| {
        given.with(form.name.clone(), form.default.clone())
    })
}

/// Each open field is told by its name, its bounds as they are for this order and the value it holds, with its
/// doc comment. A field without the mark is not told of.
#[test]
fn an_intent_tells_its_open_fields() {
    let forms = order().arguments().expect("every field is in its bounds");
    assert_eq!(
        written(&forms),
        [
            "count: 1..=12 = 1",
            "discount: 0.0..=0.5 = 0.1",
            "note: text(..=8) = \"\"",
            "wrapping: Plain|Gift = \"Plain\"",
            "from: text like \"03-31\" = \"04-01\"",
            "until?: text like \"03-31\" in \"04-01\".. = null",
            "box: 6|12|-1 = 6",
        ]
    );
    let told = |name: &str| {
        let form = forms.iter().find(|form| form.name == name);
        form.map(|form| &*form.description)
    };
    assert_eq!(told("count"), Some("How many of them."));
    assert_eq!(told("note"), Some(""));
}

/// A call sets the fields it names in a copy, each read into the field's own type, and the bounds hold on that
/// copy, so one field may move the bound of another.
#[test]
fn a_call_sets_the_fields_it_names() {
    let none = ArgumentValues::new();
    let is_as_filled = order().with_arguments(&none).expect("nothing is wrong");
    assert!(is_as_filled.is_none(), "nothing is copied for no arguments");

    let set = |set: fn(&mut Order)| {
        let mut order = order();
        set(&mut order);
        order
    };
    let calls = [
        (none, order()),
        (
            ArgumentValues::new().with("count", 12),
            set(|order| order.count = 12),
        ),
        (
            ArgumentValues::new().with("count", 12.0),
            set(|order| order.count = 12),
        ),
        (
            ArgumentValues::new().with("discount", 0),
            set(|order| order.discount = 0.0),
        ),
        (
            ArgumentValues::new().with("discount", 0.5),
            set(|order| order.discount = 0.5),
        ),
        (
            ArgumentValues::new().with("note", "для Анны"),
            set(|order| order.note = "для Анны".into()),
        ),
        (
            ArgumentValues::new().with("wrapping", "Gift"),
            set(|order| order.wrapping = Wrapping::Gift),
        ),
        (
            ArgumentValues::new().with("until", "04-01"),
            set(|order| order.until = Some(APRIL)),
        ),
        (
            ArgumentValues::new().with("until", ArgumentValue::Null),
            order(),
        ),
        (
            ArgumentValues::new()
                .with("until", "02-20")
                .with("from", "02-14"),
            set(|order| (order.from, order.until) = (day(2, 14), Some(day(2, 20)))),
        ),
        (
            ArgumentValues::new().with("box", -1),
            set(|order| order.r#box = -1),
        ),
        (
            given_back(&order().arguments().expect("every field is in its bounds")),
            order(),
        ),
    ];
    for (given, expected) in calls {
        assert_eq!(ordered(&given), Ok(expected), "{given:?}");
    }
}

/// Whatever is wrong is told at once, each value with what is taken for it, and nothing is made.
#[test]
fn a_call_is_told_everything_that_is_wrong() {
    let null = ArgumentValue::Null;
    let calls = [
        (
            ArgumentValues::new().with("count", 0),
            "count takes 1..=12, not 0",
        ),
        (
            ArgumentValues::new().with("count", 13),
            "count takes 1..=12, not 13",
        ),
        (
            ArgumentValues::new().with("count", 1.5),
            "count takes 1..=12, not 1.5",
        ),
        (
            ArgumentValues::new().with("count", -1),
            "count takes 1..=12, not -1",
        ),
        (
            ArgumentValues::new().with("count", null),
            "count takes 1..=12, not null",
        ),
        (
            ArgumentValues::new().with("discount", 0.6),
            "discount takes 0.0..=0.5, not 0.6",
        ),
        (
            ArgumentValues::new().with("note", "nine char"),
            "note takes text(..=8), not \"nine char\"",
        ),
        (
            ArgumentValues::new().with("wrapping", "gift"),
            "wrapping takes Plain|Gift, not \"gift\"",
        ),
        (
            ArgumentValues::new().with("box", 7),
            "box takes 6|12|-1, not 7",
        ),
        (
            ArgumentValues::new().with("from", "April"),
            "from takes text like \"03-31\", not \"April\" (\"a day is MM-DD\")",
        ),
        // The bound is that of the call's own `from`.
        (
            ArgumentValues::new()
                .with("from", "05-01")
                .with("until", "04-30"),
            "until takes text like \"03-31\" in \"05-01\".., not \"04-30\"",
        ),
        // Where that could not be read, it is that of the one the order is filled with.
        (
            ArgumentValues::new()
                .with("from", "April")
                .with("until", "03-31"),
            "from takes text like \"03-31\", not \"April\" (\"a day is MM-DD\"); \
             until takes text like \"03-31\" in \"04-01\".., not \"03-31\"",
        ),
        (
            ArgumentValues::new()
                .with("count", "many")
                .with("in_stock", 40)
                .with("note", true),
            "count takes 1..=12, not \"many\"; note takes text(..=8), not true; there is no argument in_stock",
        ),
    ];
    for (given, expected) in calls {
        assert_eq!(ordered(&given), Err(expected.to_owned()), "{given:?}");
    }
    let refused = order().with_arguments(&ArgumentValues::new().with("count", 40));
    let forms = refused.err().map(|refused| refused.forms);
    assert_eq!(
        forms,
        order().arguments().ok(),
        "a refusal says what is taken now"
    );
}

/// A price, which is shown in whole cents and read with whatever stands behind them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Price(f64);

impl fmt::Display for Price {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.2}", self.0)
    }
}

impl FromStr for Price {
    type Err = std::num::ParseFloatError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

/// A list of values is of the field's own type, a text's of any text. A call gives one of them and no other,
/// also where another one looks the same.
#[test]
fn a_field_is_one_of_the_values_listed_for_it() {
    #[derive(Clone, Intent)]
    struct Choose {
        sizes: Vec<String>,
        #[argument(one_of = self.sizes)]
        size: String,
        #[argument(one_of = ["red", "green"])]
        colour: Option<String>,
        #[argument(one_of = [Wrapping::Gift])]
        wrapping: Wrapping,
        #[argument(parse, one_of = [Price(1.0), Price(2.0)])]
        price: Price,
    }

    let filled = Choose {
        sizes: vec!["S".to_owned(), "L".to_owned()],
        size: "S".to_owned(),
        colour: None,
        wrapping: Wrapping::Gift,
        price: Price(1.0),
    };
    assert_eq!(
        written(&filled.arguments().expect("each is one of its list")),
        [
            "size: \"S\"|\"L\" = \"S\"",
            "colour?: \"red\"|\"green\" = null",
            "wrapping: \"Gift\" = \"Gift\"",
            "price: \"1.00\"|\"2.00\" = \"1.00\"",
        ]
    );
    let given = |name: &str, value: &str| {
        let given = ArgumentValues::new().with(name, value);
        let made = filled.with_arguments(&given);
        made.map(|made| assert!(made.is_some()))
            .map_err(|wrong| wrong.to_string())
    };
    for (name, value) in [("size", "L"), ("colour", "red"), ("price", "2")] {
        assert_eq!(given(name, value), Ok(()), "{name}");
    }
    let refused = [
        ("size", "XL", "size takes \"S\"|\"L\", not \"XL\""),
        (
            "colour",
            "blue",
            "colour takes \"red\"|\"green\", not \"blue\"",
        ),
        (
            "wrapping",
            "Plain",
            "wrapping takes \"Gift\", not \"Plain\"",
        ),
        (
            "price",
            "1.004",
            "price takes \"1.00\"|\"2.00\", not \"1.004\"",
        ),
    ];
    for (name, value, expected) in refused {
        assert_eq!(given(name, value), Err(expected.to_owned()));
    }
}

/// A text a form shows stands for the value it shows, also where a part of the value is left out of it: the one
/// the field holds is kept, and another is listed only where its text names it.
#[test]
fn a_text_a_form_shows_stands_for_its_value() {
    #[derive(Clone, Debug, PartialEq, Intent)]
    struct Offer {
        #[argument(parse, one_of = [Price(1.004), Price(2.0), Price(3.004)])]
        price: Price,
        #[argument(parse, like = "1.00")]
        before: Option<Price>,
    }

    let filled = Offer {
        price: Price(1.004),
        before: Some(Price(5.004)),
    };
    let forms = filled.arguments().expect("the price is one of the list");
    assert_eq!(
        written(&forms),
        [
            "price: \"1.00\"|\"2.00\" = \"1.00\"",
            "before?: text like \"1.00\" = \"5.00\"",
        ]
    );
    let made = |given: &ArgumentValues| {
        let made = filled.with_arguments(given).expect("nothing is wrong");
        let made: &dyn Any = &*made.expect("values are given");
        made.downcast_ref::<Offer>().cloned()
    };
    assert_eq!(made(&given_back(&forms)), Some(filled.clone()));
    let other = ArgumentValues::new()
        .with("price", "2.00")
        .with("before", "5.000");
    let expected = Offer {
        price: Price(2.0),
        before: Some(Price(5.0)),
    };
    assert_eq!(made(&other), Some(expected));
}

/// A number is judged as its field holds it: whole over the whole range of an integer, and rounded for an `f32`,
/// where one too great for it is none. A range with its ends the wrong way round takes nothing.
#[test]
fn a_number_is_judged_as_its_field_holds_it() {
    #[derive(Clone, Debug, PartialEq, Intent)]
    struct Gauge {
        #[argument]
        low: i64,
        #[argument]
        high: u64,
        #[argument(most = 0.1)]
        share: f32,
        #[argument(least = 2, most = 1)]
        nothing: Option<u8>,
    }

    let filled = Gauge {
        low: 0,
        high: 0,
        share: 0.0,
        nothing: None,
    };
    let given = |name: &str, value: ArgumentValue| {
        let given = ArgumentValues::new().with(name, value);
        let made = filled.with_arguments(&given);
        let made = made.map_err(|wrong| wrong.to_string())?;
        let made: &dyn Any = &*made.expect("a value is given");
        Ok(made
            .downcast_ref::<Gauge>()
            .cloned()
            .expect("a gauge stays one"))
    };
    let taken = [
        (
            "low",
            i64::MIN.into(),
            Gauge {
                low: i64::MIN,
                ..filled.clone()
            },
        ),
        (
            "low",
            i64::MAX.into(),
            Gauge {
                low: i64::MAX,
                ..filled.clone()
            },
        ),
        (
            "high",
            u64::MAX.into(),
            Gauge {
                high: u64::MAX,
                ..filled.clone()
            },
        ),
        (
            "share",
            0.1.into(),
            Gauge {
                share: 0.1,
                ..filled.clone()
            },
        ),
        (
            "share",
            0.100_000_001.into(),
            Gauge {
                share: 0.1,
                ..filled.clone()
            },
        ),
    ];
    for (name, value, expected) in taken {
        assert_eq!(given(name, value), Ok(expected), "{name}");
    }
    let refused: [(&str, ArgumentValue, &str); 7] = [
        (
            "low",
            u64::MAX.into(),
            "low takes -9223372036854775808..=9223372036854775807, not 18446744073709551615",
        ),
        (
            "high",
            (-1).into(),
            "high takes 0..=18446744073709551615, not -1",
        ),
        ("share", 0.11.into(), "share takes ..=0.1, not 0.11"),
        (
            "share",
            1e39.into(),
            "share takes ..=0.1, not 1e39 (\"too large for a 32-bit number\")",
        ),
        (
            "share",
            (-1e39).into(),
            "share takes ..=0.1, not -1e39 (\"too large for a 32-bit number\")",
        ),
        ("nothing", 1.into(), "nothing takes 2..=1, not 1"),
        ("nothing", 2.into(), "nothing takes 2..=1, not 2"),
    ];
    for (name, value, expected) in refused {
        assert_eq!(given(name, value), Err(expected.to_owned()), "{name}");
    }
}

/// An intent may have a parameter for the type of an open field, which then is an argument's.
#[test]
fn a_field_of_a_parameters_type_is_open() {
    #[derive(Clone, Intent)]
    struct Pick<T: Clone + 'static> {
        #[argument]
        value: T,
    }

    let number = Pick { value: 3_u8 }.arguments();
    assert_eq!(written(&number.expect("it is one")), ["value: 0..=255 = 3"]);
    let flag = Pick { value: true }.arguments();
    assert_eq!(
        written(&flag.expect("it is one")),
        ["value: true|false = true"]
    );
}

/// An intent that opens nothing takes nothing.
#[test]
fn an_intent_without_open_fields_takes_no_arguments() {
    #[derive(Intent)]
    struct Save;
    struct Print;
    impl Intent for Print {}

    let given = ArgumentValues::new().with("count", 1);
    for intent in [&Save as &dyn Intent, &Print] {
        assert_eq!(intent.arguments(), Ok(Vec::new()));
        let refused = intent.with_arguments(&given).err();
        let refused = refused.map(|refused| refused.to_string());
        assert_eq!(refused.as_deref(), Some("there is no argument count"));
        assert!(matches!(
            intent.with_arguments(&ArgumentValues::new()),
            Ok(None)
        ));
    }
}

/// What a shelf holds and what was taken from it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shelf {
    apples: u32,
    taken: Vec<u32>,
}

/// Takes apples off the shelf.
#[derive(Clone, Intent)]
struct Take {
    left: u32,
    #[argument(least = 1, most = self.left)]
    count: u32,
}

/// Takes them, but never seven, and notes each intent it is asked of.
struct TakeAction {
    shelf: Signal<Shelf>,
    asked: Rc<RefCell<Vec<u32>>>,
}

impl Action<Take> for TakeAction {
    fn is_enabled(&self, take: &Take) -> bool {
        self.asked.borrow_mut().push(take.count);
        take.count != 7
    }

    fn invoke(&self, ctx: &mut EventContext<'_>, take: &Take) -> ActionOutcome {
        let changed = self.shelf.update(ctx, |shelf| {
            shelf.apples -= take.count;
            shelf.taken.push(take.count);
        });
        ActionOutcome::performed_if(changed.is_ok())
    }
}

/// A row of apples whose control takes one.
#[derive(Clone, StatefulView)]
struct Shop {
    shelf: SharedSignal<Shelf>,
    asked: Rc<RefCell<Vec<u32>>>,
}

struct ShopState {
    shelf: Signal<Shelf>,
}

impl StatefulView for Shop {
    type State = ShopState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ShopState {
            shelf: self.shelf.bind(ctx),
        }
    }
}

impl ViewState<Shop> for ShopState {
    fn build(&self, view: &Shop, ctx: &dyn BuildContext) -> impl IntoView {
        let left = self.shelf.with(ctx, |shelf| shelf.apples);
        let take = GestureCommand::new("Take Apples", Take { left, count: 1 });
        let control = SizedBox::new(24.0, 24.0).child(Text::new("-"));
        let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(
            ControlSpec::new(take, control),
        ))
        .expect("the label names the apples")
        .target("Apples");
        let row = alternatives.child(SizedBox::new(300.0, 50.0).child(Text::new("Apples")));
        Actions::new(Column::new((row,))).action(TakeAction {
            shelf: self.shelf,
            asked: Rc::clone(&view.asked),
        })
    }
}

/// The shop with so many apples, the shelf it shows, and what its action was asked about.
fn shop(apples: u32) -> Shop {
    let taken = Vec::new();
    Shop {
        shelf: SharedSignal::new(Shelf { apples, taken }),
        asked: Rc::default(),
    }
}

/// [`shop`], open.
fn open_shop(apples: u32) -> (Tester, SharedSignal<Shelf>, Rc<RefCell<Vec<u32>>>) {
    let shop = shop(apples);
    let (shelf, asked) = (shop.shelf.clone(), Rc::clone(&shop.asked));
    (Tester::mount(shop), shelf, asked)
}

fn arguments_offered(t: &mut Tester) -> Vec<String> {
    let row = t.read(&find::text("Apples"));
    assert_eq!(row.forms.len(), row.commands.len());
    let forms = row.forms.iter();
    forms.flat_map(|form| written(&form.arguments)).collect()
}

/// A row's command is offered with the arguments of its intent, does the operation with those of a call and as
/// it is filled for a call without any, and is told by the next frame what the new state allows.
#[test]
fn a_command_is_done_with_the_arguments_of_a_call() {
    let (mut t, shelf, asked) = open_shop(20);
    let apples = find::text("Apples");
    assert_eq!(arguments_offered(&mut t), ["count: 1..=20 = 1"]);

    asked.borrow_mut().clear();
    t.command(&apples, CommandCall::new("Take Apples").with("count", 12));
    // Once by the gate for the intent the row shows, once for the one it does.
    assert_eq!(asked.borrow()[..2], [1, 12]);
    t.pump();
    assert_eq!(arguments_offered(&mut t), ["count: 1..=8 = 1"]);
    t.command(&apples, "Take Apples");
    t.pump();
    assert_eq!(shelf.peek(|shelf| shelf.taken.clone()), [12, 1]);
    t.finish();
}

/// What a command does not take is refused with what it takes, and no action is asked of it; an intent its
/// action is disabled for is declined.
#[test]
fn a_wrong_argument_runs_no_action() {
    let (mut t, shelf, asked) = open_shop(20);
    let apples = find::text("Apples");
    asked.borrow_mut().clear();
    let refused = t
        .try_command(
            &apples,
            CommandCall::new("Take Apples")
                .with("count", 21)
                .with("colour", "red"),
        )
        .expect_err("there are twenty");
    let TestError::Agent { error, .. } = &refused else {
        panic!("{refused}");
    };
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    let wrong = error.arguments.as_ref().expect("the error says which");
    assert_eq!(
        wrong.to_string(),
        "count takes 1..=20, not 21; there is no argument colour"
    );
    assert_eq!(written(&wrong.forms), ["count: 1..=20 = 1"]);
    assert_eq!(*asked.borrow(), [1], "the gate alone asked the action");
    drop(refused);

    let seven = CommandCall::new("Take Apples").with("count", 7);
    let declined = t.try_command(&apples, seven).expect_err("never seven");
    assert!(matches!(declined, TestError::Declined { .. }), "{declined}");
    drop(declined);
    assert!(shelf.peek(|shelf| shelf.taken.is_empty()));
    t.finish();
}

/// A command filled with a value out of its own bounds, one apple of none, is offered to nobody, and its control
/// does nothing.
#[test]
fn a_command_that_cannot_be_done_as_filled_is_not_offered() {
    let (mut t, shelf, _) = open_shop(1);
    t.command(&find::text("Apples"), "Take Apples");
    t.pump();
    let row = t.read(&find::text("Apples"));
    assert!(row.commands.is_empty() && row.forms.is_empty(), "{row:?}");
    t.tap(&find::text("Take Apples"));
    t.pump();
    assert_eq!(shelf.peek(|shelf| shelf.taken.clone()), [1]);
    t.finish();
}

/// Do the custom action named `label`, as a screen reader does it from its menu.
fn custom_action(t: &mut Tester, label: &str) {
    let tree = t.platform().accessibility_tree();
    let named = tree.nodes().find_map(|node| {
        let mut actions = node.raw().custom_actions().iter();
        let action = actions.find(|action| action.description == label)?;
        Some((node.id(), action.id))
    });
    let (target_node, id) = named.unwrap_or_else(|| panic!("no node offers {label:?}"));
    let request = ActionRequest {
        action: a11y::Action::CustomAction,
        target_tree: TreeId::ROOT,
        target_node,
        data: Some(ActionData::CustomAction(id)),
    };
    let did = t.platform().accessibility_action(request);
    did.expect("the custom action is delivered");
}

/// Assistive technology knows no arguments: it does the command as it is filled in.
#[test]
fn a_screen_reader_does_the_command_as_it_is_filled() {
    let shop = shop(20);
    let shelf = shop.shelf.clone();
    let mut t = Tester::mount_in(shop, TestWindow::new(WindowSpec::new(400, 300)));
    custom_action(&mut t, "Take Apples");
    t.pump();
    assert_eq!(shelf.peek(|shelf| shelf.taken.clone()), [1]);
    t.finish();
}

/// An action that performs no intent takes arguments of its own.
#[test]
fn an_action_of_an_annotation_takes_arguments() {
    #[derive(Clone, StatelessView)]
    struct Volume(Rc<Cell<u32>>);
    impl StatelessView for Volume {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            let takes = |level: u32| {
                let level = OpenField::new("level", "How loud.", &level).most(10);
                arguments_of([level.filled()])
            };
            let set = Rc::clone(&self.0);
            let forms = takes(5).expect("five of ten").into();
            Semantics::new()
                .container(true)
                .label("Music")
                .custom_action_with(
                    "Set the volume",
                    || true,
                    forms,
                    move |_ctx, given| {
                        let mut level = 5;
                        if let Some(mut reader) = ArgumentReader::new(given) {
                            reader.read("level", &mut level);
                            reader.finish(takes(level), || takes(5))?;
                        }
                        set.set(level);
                        Ok(ActionOutcome::Performed)
                    },
                )
                .child(SizedBox::new(80.0, 48.0))
        }
    }

    let level = Rc::<Cell<u32>>::default();
    let mut t = Tester::mount(Volume(Rc::clone(&level)));
    let music = find::text("Music");
    let row = t.read(&music);
    assert_eq!(written(&row.forms[0].arguments), ["level: 0..=10 = 5"]);
    let to = |level: u32| CommandCall::new("Set the volume").with("level", level);
    t.command(&music, to(9));
    assert_eq!(level.get(), 9);
    let refused = t.try_command(&music, to(11)).expect_err("ten at most");
    assert!(
        refused.to_string().contains("level takes 0..=10, not 11"),
        "{refused}"
    );
    drop(refused);
    assert_eq!(level.get(), 9);
    t.command(&music, "Set the volume");
    assert_eq!(level.get(), 5);
    t.finish();
}
