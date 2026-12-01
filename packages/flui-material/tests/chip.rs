//! `Chip`/`FilterChip` mounted in a window.
//!
//! Complements `chip.rs`'s own unit tests (M3 default token-table probes,
//! `chip_states`'s pure-query regression, painter geometry pins) with
//! end-to-end proof this crate's own conventions require for every interactive component (see
//! `tests/checkbox.rs`/`tests/ink_well.rs`/`tests/elevated_button.rs`): a tap reaches
//! [`Chip::on_pressed`]/[`FilterChip::on_selected`], and — the one genuinely load-bearing claim
//! the `Chip` docs make without previously proving it — that the delete icon's small nested
//! `InkWell` and the chip's own outer `InkWell` route a tap to exactly one of them, never both,
//! depending on where the pointer lands. That claim rests on the gesture arena's "most specific
//! first" nested-detector resolution; this file proves it for two plain, same-gesture-type taps
//! at genuinely disjoint (not fully overlapping) sub-regions. Each delete button is named by the
//! ambient `WidgetsLocalizations::delete_button_tooltip` ("Delete" in English, as Flutter's
//! `MaterialLocalizations.deleteButtonTooltip`), found by that name, and audited at the end of
//! each test, which refuses an unnamed control.
//!
//! **Not covered here** (see `chip.rs`'s own unit tests instead, since
//! neither needs a render tree): the M3 default token-table branch
//! order/combined-state pins, `chip_states`'s pure-query shape, and
//! `ChipBorderPainter`/`ChipCheckmarkPainter`'s own paint-invocation/
//! geometry proofs (real `Canvas`/`DisplayList` recordings).

use crate::common;

use std::cell::RefCell;
use std::rc::Rc;

use flui_material::{Chip, Theme, ThemeData};
use flui_objects::{RenderDecoratedBox, RenderParagraph, RenderPhysicalShape};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::outline;
use flui_protocol::wire::{ActionName, Role};
use flui_sdk::geometry::Size;
use flui_sdk::widgets::Text;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, find};

/// `_FilterChipDefaultsM3.padding` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/filter_chip.dart:403`,
/// `EdgeInsets.all(8.0)`) — a local re-citation of the constant
/// `chip.rs`'s own `PADDING` is (correctly) private, needed here to place a tap inside the
/// chip's body but clear of its delete icon.
const CONTAINER_PADDING: f64 = 8.0;

/// A chip's delete button's English name, `DefaultWidgetsLocalizations::delete_button_tooltip`.
const DELETE: &str = "Delete";

/// Every `Chip`/`FilterChip` needs a [`Theme`] ancestor (`Theme::of` panics
/// without one) — mirrors `tests/checkbox.rs`'s own `themed` helper — laid out at its own size
/// under a loose 300-point box at the window's top-left corner.
fn themed(child: impl flui_sdk::view::IntoView) -> Constrain {
    Constrain::loose(Size::new(300.0, 300.0)).child(Theme::new(ThemeData::light(), child))
}

/// The mounted chip's overall container size: its `Material` surface, which
/// the chip's well fills.
fn container_size(t: &mut Tester) -> Size {
    t.frame()
        .only::<RenderPhysicalShape>()
        .expect("Chip/FilterChip must compose one Material surface")
        .size
        .expect("the surface is laid out")
}

/// A press and release of the primary contact at `at` in the window, which the test places
/// itself: a point of the chip's body clear of its delete icon, or a disabled chip, which no
/// tap aimed through its node reaches.
fn tap_at(t: &mut Tester, at: LogicalPoint) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::touch(at).down().up())
            .build(),
    );
}

/// Under a right-to-left `Directionality` a chip's row runs from the right, for
/// `Chip` and `FilterChip` alike: the avatar sits in the right half, the delete
/// icon against the left edge, a tap there deletes, and a tap near the right
/// edge activates the chip.
pub fn a_right_to_left_chip_puts_its_delete_icon_on_the_left() {
    use flui_material::FilterChip;
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::painting::styling::Color;
    use flui_sdk::view::{BoxedView, ViewExt};
    use flui_sdk::widgets::{ColoredBox, Directionality, SizedBox};

    type Counter = Rc<RefCell<u32>>;
    let avatar = || ColoredBox::new(Color::BLACK).child(SizedBox::new(18.0, 18.0));
    let chip = |activations: Counter, deletions: Counter| -> BoxedView {
        Chip::new(Text::new("Tag"))
            .avatar(avatar())
            .on_pressed(move |_ctx| *activations.borrow_mut() += 1)
            .on_deleted(move |_ctx| *deletions.borrow_mut() += 1)
            .boxed()
    };
    let filter_chip = |activations: Counter, deletions: Counter| -> BoxedView {
        FilterChip::new(Text::new("Tag"))
            .avatar(avatar())
            .on_selected(move |_ctx, _selected| *activations.borrow_mut() += 1)
            .on_deleted(move |_ctx| *deletions.borrow_mut() += 1)
            .boxed()
    };

    for (name, build) in [
        ("Chip", &chip as &dyn Fn(Counter, Counter) -> BoxedView),
        ("FilterChip", &filter_chip),
    ] {
        let activations = Rc::new(RefCell::new(0_u32));
        let deletions = Rc::new(RefCell::new(0_u32));
        let mut t = Tester::mount_in(
            Directionality::new(
                TextDirection::Rtl,
                themed(build(Rc::clone(&activations), Rc::clone(&deletions))),
            ),
            TestWindow::default(),
        );
        let size = container_size(&mut t);
        // The avatar is the only 18-wide decorated box: a `ColoredBox` paints
        // through `RenderDecoratedBox`.
        let avatar = t
            .frame()
            .render_all::<RenderDecoratedBox>()
            .into_iter()
            .find_map(|geometry| geometry.rect().filter(|rect| rect.width() == 18.0))
            .expect("the avatar is laid out");
        let avatar_center = avatar.left() + avatar.width() / 2.0;
        assert!(
            avatar_center > size.width / 2.0,
            "{name}: the avatar leads from the right, centred at {avatar_center} of {}",
            size.width
        );

        let delete = find::button(DELETE);
        let delete_center = t.rect(&delete).center();
        assert!(
            delete_center.x < size.width / 2.0,
            "{name}: the delete icon is at the left edge, centred at {} of {}",
            delete_center.x,
            size.width
        );
        t.tap(&delete);
        assert_eq!(
            (*deletions.borrow(), *activations.borrow()),
            (1, 0),
            "{name}: a tap on the delete icon only deletes"
        );
        tap_at(
            &mut t,
            LogicalPoint::new(size.width - CONTAINER_PADDING - 2.0, size.height / 2.0),
        );
        assert_eq!(
            (*deletions.borrow(), *activations.borrow()),
            (1, 1),
            "{name}: the right edge is the chip's body, and a tap there only activates it"
        );
        t.finish();
    }
}

/// The shared root arena the window installs makes the nested delete
/// target and chip body compete exactly as they do in a production `UiRuntime`.
pub fn tapping_the_delete_icon_fires_on_deleted_only_not_the_chip_tap() {
    let presses = Rc::new(RefCell::new(0_u32));
    let deletions = Rc::new(RefCell::new(0_u32));
    let press_counter = Rc::clone(&presses);
    let delete_counter = Rc::clone(&deletions);

    let mut t = Tester::mount_in(
        themed(
            Chip::new(Text::new("Tag"))
                .on_pressed(move |_ctx| {
                    *press_counter.borrow_mut() += 1;
                })
                .on_deleted(move |_ctx| {
                    *delete_counter.borrow_mut() += 1;
                }),
        ),
        TestWindow::default(),
    );

    t.tap(&find::button(DELETE));

    assert_eq!(
        *deletions.borrow(),
        1,
        "a tap on the delete icon must fire on_deleted",
    );
    assert_eq!(
        *presses.borrow(),
        0,
        "a tap on the delete icon must NOT also fire the chip's own on_pressed — the nested \
         delete InkWell must win the shared arena, not let both recognizers fire",
    );
    t.finish();
}

/// A disabled chip and its delete icon swallow a contact on either: the presses go to the
/// window at the delete icon's centre and at a point of the body clear of it, since the
/// window's agent refuses a tap aimed through a disabled node.
pub fn disabled_chip_and_its_delete_icon_are_both_inert_through_dispatch() {
    let presses = Rc::new(RefCell::new(0_u32));
    let deletions = Rc::new(RefCell::new(0_u32));
    let press_counter = Rc::clone(&presses);
    let delete_counter = Rc::clone(&deletions);

    let mut t = Tester::mount_in(
        themed(
            Chip::new(Text::new("Tag"))
                .enabled(false)
                .on_pressed(move |_ctx| {
                    *press_counter.borrow_mut() += 1;
                })
                .on_deleted(move |_ctx| {
                    *delete_counter.borrow_mut() += 1;
                }),
        ),
        TestWindow::default(),
    );

    let delete = t.rect(&find::button(DELETE)).center();
    tap_at(&mut t, delete);
    tap_at(&mut t, LogicalPoint::new(CONTAINER_PADDING + 2.0, 16.0));

    assert_eq!(
        *presses.borrow(),
        0,
        "a disabled chip must swallow taps on its own body"
    );
    assert_eq!(
        *deletions.borrow(),
        0,
        "a disabled chip must swallow taps on its delete icon too",
    );
    t.finish();
}

/// A filter chip announces its selection as a toggle button's pressed state,
/// the state ARIA gives a button, in both directions.
pub fn a_filter_chip_announces_its_selection_as_pressed() {
    use flui_material::FilterChip;
    use flui_protocol::wire::Checked;

    for (selected, pressed) in [(true, Checked::True), (false, Checked::False)] {
        let mut t = Tester::mount_in(
            themed(
                FilterChip::new(Text::new("Vegetarian"))
                    .selected(selected)
                    .on_selected(|_ctx, _next| {}),
            ),
            TestWindow::default(),
        );
        let chip = t.read(&find::role(Role::Button));
        assert_eq!(chip.checked, Some(pressed), "selected: {selected}");
        t.finish();
    }
}

/// A chip that gains or loses its handler is updated in place: its label's
/// render object survives the rebuild, so a stateful label, an avatar or a
/// focused delete button would too. Both chips are rows: `Chip` gains
/// `on_pressed`, `FilterChip` gains `on_selected`.
pub fn a_chip_that_gains_or_loses_its_handler_keeps_its_subtree() {
    use std::cell::Cell;

    use flui_material::FilterChip;
    use flui_sdk::view::SignalWriteExt;
    use flui_sdk::view::prelude::*;

    type Row = (&'static str, fn(bool) -> BoxedView);
    let rows: [Row; 2] = [
        ("chip", |handled| {
            let chip = Chip::new(Text::new("Tag"));
            if handled {
                chip.on_pressed(|_ctx| {}).boxed()
            } else {
                chip.boxed()
            }
        }),
        ("filter chip", |handled| {
            let chip = FilterChip::new(Text::new("Tag"));
            if handled {
                chip.on_selected(|_ctx, _selected| {}).boxed()
            } else {
                chip.boxed()
            }
        }),
    ];
    let label = |t: &mut Tester| {
        t.frame()
            .only::<RenderParagraph>()
            .expect("the chip shows one label")
            .render
    };
    for (name, chip) in rows {
        let handled = Rc::new(Cell::new(false));
        let signals = Rc::new(Cell::new(None));
        let probe = {
            let (handled, signals) = (Rc::clone(&handled), Rc::clone(&signals));
            common::SignalProbe::new(move |probe_signals| {
                signals.set(Some(probe_signals));
                themed(chip(handled.get()))
            })
        };
        let mut t = Tester::mount_in(probe.view(), TestWindow::default());
        let mounted = label(&mut t);
        for now in [true, false] {
            handled.set(now);
            let count = signals.get().expect("the probe built").count;
            probe
                .write(|ctx| count.update(ctx, |n| *n += 1))
                .expect("the probe's signal takes a write");
            t.pump();
            assert_eq!(
                label(&mut t),
                mounted,
                "{name}: the label was remounted when the handler became {now}",
            );
        }
        t.finish();
    }
}

/// A chip is a node of its own whether or not it has a handler, as Flutter's
/// `RawChip` is (`Semantics(container: true, …)`): its label, its identifier
/// and its switch stay on it and never describe the toolbar or row holding
/// it. It is a button only with `on_pressed`, disabled only when it says so,
/// and takes a click and focus only when both hold. Its delete button is a
/// button node of its own in every case, so a click on the chip never
/// deletes it. A contact at the chip's top-left corner, which the test places in the window
/// itself, presses it as the click does.
///
/// Red-check: on `main` before the chip described itself on its well, a chip
/// without `on_pressed` folded into the toolbar, which then carried its
/// label and, when the chip was off, its `disabled`, and lost its
/// identifier. With the delete button's well left without a description, an
/// enabled chip with `on_deleted` and no `on_pressed` offers a click and
/// focus, and the click deletes it.
pub fn a_chip_is_its_own_node_and_disabled_only_when_it_says_so() {
    use flui_protocol::act::ActParams;
    use flui_protocol::client::Connection as _;
    use flui_protocol::method::SemanticsAct;
    use flui_sdk::semantics::SemanticsRole;
    use flui_sdk::widgets::Semantics;

    for enabled in [true, false] {
        for handler in [true, false] {
            for deletable in [false, true] {
                let taps = Rc::new(RefCell::new(0_usize));
                let deletions = Rc::new(RefCell::new(0_usize));
                let mut chip = Chip::new(Text::new("Tag"))
                    .enabled(enabled)
                    .identifier("tag-chip");
                if handler {
                    let counted = Rc::clone(&taps);
                    chip = chip.on_pressed(move |_ctx| *counted.borrow_mut() += 1);
                }
                if deletable {
                    let counted = Rc::clone(&deletions);
                    chip = chip.on_deleted(move |_ctx| *counted.borrow_mut() += 1);
                }
                let mut t = Tester::mount_in(
                    themed(
                        Semantics::new()
                            .container(true)
                            .role(SemanticsRole::Toolbar)
                            .child(chip),
                    ),
                    TestWindow::default(),
                );
                let case =
                    format!("enabled: {enabled}, handler: {handler}, deletable: {deletable}");
                let operable = enabled && handler;
                let chip = find::text("Tag");
                let node = t.read(&chip);
                let tree = t.snapshot();
                let shown = outline(&tree.roots);
                assert_ne!(
                    node.role,
                    Role::Toolbar,
                    "{case}: the chip is its own node\n{shown}"
                );
                assert_eq!(
                    node.identifier.as_deref(),
                    Some("tag-chip"),
                    "{case}: the identifier names the chip\n{shown}"
                );
                assert_eq!(
                    node.role == Role::Button,
                    handler,
                    "{case}: a button only with a handler\n{shown}"
                );
                assert_eq!(node.disabled, !enabled, "{case}: disabled\n{shown}");
                assert_eq!(
                    node.actions.contains(&ActionName::Invoke),
                    operable,
                    "{case}: click\n{shown}"
                );
                assert_eq!(
                    node.actions.contains(&ActionName::Focus),
                    operable,
                    "{case}: focus\n{shown}"
                );
                let delete_buttons: Vec<_> = nodes_below_window(&tree)
                    .into_iter()
                    .filter(|other| other.role == Role::Button && other.id != node.id)
                    .collect();
                assert_eq!(
                    delete_buttons.len(),
                    usize::from(deletable),
                    "{case}: the delete button is a button of its own\n{shown}"
                );
                for delete in &delete_buttons {
                    assert_eq!(
                        delete.disabled, !enabled,
                        "{case}: the delete button follows the chip's switch\n{shown}"
                    );
                    assert_eq!(
                        delete.actions.contains(&ActionName::Invoke),
                        enabled,
                        "{case}: the delete button's click\n{shown}"
                    );
                }
                let toolbar = t.read(&find::role(Role::Toolbar));
                assert!(
                    !toolbar.disabled,
                    "{case}: the toolbar is never disabled\n{shown}"
                );
                assert_eq!(
                    toolbar.name, None,
                    "{case}: the toolbar takes no label\n{shown}"
                );
                if operable {
                    t.connection_mut()
                        .call::<SemanticsAct>(ActParams::new(
                            chip.locator().clone(),
                            ActionName::Invoke,
                        ))
                        .unwrap_or_else(|error| {
                            panic!("{case}: the chip takes a click: {error:?}")
                        });
                    t.pump();
                }
                tap_at(&mut t, LogicalPoint::new(4.0, 4.0));
                assert_eq!(*taps.borrow(), 2 * usize::from(operable), "{case}: taps");
                assert_eq!(
                    *deletions.borrow(),
                    0,
                    "{case}: activating the chip never deletes it"
                );
                // The delete button deletes through its own node, and only
                // while the chip is on.
                if deletable && enabled {
                    t.connection_mut()
                        .call::<SemanticsAct>(ActParams::new(
                            find::button(DELETE).locator().clone(),
                            ActionName::Invoke,
                        ))
                        .unwrap_or_else(|error| {
                            panic!("{case}: the delete button takes a click: {error:?}")
                        });
                    t.pump();
                    assert_eq!(
                        *deletions.borrow(),
                        1,
                        "{case}: a click on the delete button deletes the chip"
                    );
                    assert_eq!(
                        *taps.borrow(),
                        2 * usize::from(operable),
                        "{case}: a click on the delete button does not press the chip"
                    );
                }
                t.finish();
            }
        }
    }
}

/// A chip's delete button is named by the ambient `WidgetsLocalizations::delete_button_tooltip`,
/// as Flutter 3.50.1 names it by `MaterialLocalizations.deleteButtonTooltip`: "Delete" with no
/// `Localizations` above the chip, "Löschen" under a German one, for `Chip` and `FilterChip`
/// alike. The button is found by that name alone and its click deletes the chip; the other
/// language's name finds nothing.
pub fn a_chip_names_its_delete_button_from_the_localizations() {
    use std::cell::Cell;

    use flui_material::FilterChip;
    use flui_protocol::act::ActParams;
    use flui_protocol::client::Connection as _;
    use flui_protocol::method::SemanticsAct;
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::platform::Locale;
    use flui_sdk::view::{BoxedView, ViewExt};
    use flui_sdk::widgets::{
        BoxedLocalizationsDelegate, BoxedWidgetsLocalizations, DefaultWidgetsLocalizations,
        Localizations, LocalizationsDelegate, WidgetsLocalizations,
    };

    /// German widgets localizations: Flutter 3.50.1's German `deleteButtonTooltip`, "Löschen", and
    /// the English default for every other string.
    #[derive(Debug)]
    struct German;

    impl WidgetsLocalizations for German {
        fn text_direction(&self) -> TextDirection {
            TextDirection::Ltr
        }
        fn reorder_item_to_start(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_to_start()
        }
        fn reorder_item_to_end(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_to_end()
        }
        fn reorder_item_up(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_up()
        }
        fn reorder_item_down(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_down()
        }
        fn reorder_item_left(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_left()
        }
        fn reorder_item_right(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_right()
        }
        fn copy_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.copy_button_label()
        }
        fn cut_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.cut_button_label()
        }
        fn paste_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.paste_button_label()
        }
        fn select_all_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.select_all_button_label()
        }
        fn look_up_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.look_up_button_label()
        }
        fn search_web_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.search_web_button_label()
        }
        fn share_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.share_button_label()
        }
        fn more_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.more_button_label()
        }
        fn back_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.back_button_label()
        }
        fn delete_button_tooltip(&self) -> &'static str {
            "Löschen"
        }
        fn modal_barrier_dismiss_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.modal_barrier_dismiss_label()
        }
        fn menu_dismiss_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.menu_dismiss_label()
        }
        fn radio_button_unselected_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.radio_button_unselected_label()
        }
        fn search_results_found(&self) -> &'static str {
            DefaultWidgetsLocalizations.search_results_found()
        }
        fn no_results_found(&self) -> &'static str {
            DefaultWidgetsLocalizations.no_results_found()
        }
        fn context_menu_button_label(&self, target: Option<&str>) -> String {
            DefaultWidgetsLocalizations.context_menu_button_label(target)
        }
        fn page_label(&self, page: usize, page_count: usize) -> String {
            DefaultWidgetsLocalizations.page_label(page, page_count)
        }
        fn scroll_position_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.scroll_position_label()
        }
        fn autoplay_pause_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.autoplay_pause_label()
        }
        fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String {
            DefaultWidgetsLocalizations.reorder_item_moved(item, position, count)
        }
        fn autoplay_resume_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.autoplay_resume_label()
        }
        fn minimize_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.minimize_window_label()
        }
        fn maximize_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.maximize_window_label()
        }
        fn restore_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.restore_window_label()
        }
        fn close_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.close_window_label()
        }
    }

    #[derive(Debug)]
    struct GermanDelegate;
    impl LocalizationsDelegate for GermanDelegate {
        type Resources = BoxedWidgetsLocalizations;
        fn is_supported(&self, _locale: &Locale) -> bool {
            true
        }
        fn load(&self, _locale: &Locale) -> Self::Resources {
            BoxedWidgetsLocalizations::new(German)
        }
    }

    type Deletions = Rc<Cell<u32>>;
    type Build = fn(Deletions) -> BoxedView;
    let chips: [(&str, Build); 2] = [
        ("Chip", |deletions| {
            Chip::new(Text::new("Tag"))
                .on_deleted(move |_ctx| deletions.set(deletions.get() + 1))
                .boxed()
        }),
        ("FilterChip", |deletions| {
            FilterChip::new(Text::new("Tag"))
                .on_selected(|_ctx, _selected| {})
                .on_deleted(move |_ctx| deletions.set(deletions.get() + 1))
                .boxed()
        }),
    ];
    for (control, chip) in chips {
        for (language, name, other) in [
            ("English", DELETE, "Löschen"),
            ("German", "Löschen", DELETE),
        ] {
            let case = format!("{control} in {language}");
            let deletions: Deletions = Rc::new(Cell::new(0));
            let chip = chip(Rc::clone(&deletions));
            let view = if language == "German" {
                Localizations::new(
                    Locale::try_new("de", None::<&str>).expect("valid German locale"),
                    vec![BoxedLocalizationsDelegate::new(GermanDelegate)],
                    chip,
                )
                .boxed()
            } else {
                chip
            };
            let mut t = Tester::mount_in(themed(view), TestWindow::default());
            let shown = outline(&t.snapshot().roots);
            assert!(
                t.try_read(&find::button(other)).is_err(),
                "{case}: no delete button is named {other:?}\n{shown}"
            );
            t.connection_mut()
                .call::<SemanticsAct>(ActParams::new(
                    find::button(name).locator().clone(),
                    ActionName::Invoke,
                ))
                .unwrap_or_else(|error| {
                    panic!(
                        "{case}: the delete button named {name:?} takes a click: {error:?}\n{shown}"
                    )
                });
            t.pump();
            assert_eq!(deletions.get(), 1, "{case}: the click deletes the chip");
            t.finish();
        }
    }
}
