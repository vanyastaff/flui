//! `layout.explain` as the agent serves it (ADR-0582): which of the two elements a refusal is
//! about, and that the neighbours an answer names can be acted on.

use std::sync::atomic::Ordering;

use flui_protocol::act::ActionabilityParams;
use flui_protocol::error::{ErrorCode, HandleKind};
use flui_protocol::layout::ExplainParams;
use flui_protocol::method;
use flui_protocol::tree::{ElementRef, WindowId};
use flui_protocol::wire::ActionName;

use super::agent_semantics::{act_params, answer, counter, find, frame, read};
use super::*;

#[test]
fn an_element_is_explained_until_it_goes_and_only_against_one_of_its_window() {
    let ui_runtime = UiRuntime::for_test();
    let presses = counter(&ui_runtime, Some(1));
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    let id = WindowId::from_u64(ui_runtime.presentation_id().as_u64()).expect("a window's id");
    let tree = read(&ui_runtime, &window);
    let button = ElementRef::new(id, find(&tree, "Increment").id);
    let explain = |params: ExplainParams| {
        let reply = window.call::<method::LayoutExplain>(params);
        answer(&ui_runtime, reply.expect("the inbox has room"))
    };

    let reading = explain(ExplainParams::new(button)).expect("the button is shown");
    let column = reading.column.expect("the count stands over the button");
    let count = column.gaps[0].after.expect("an element names the count");
    let facts = window
        .call::<method::ElementActionability>(ActionabilityParams::new(count))
        .expect("the inbox has room");
    assert!(answer(&ui_runtime, facts).expect("it was issued").attached);

    let elsewhere = WindowId::from_u64(id.as_u64() + (1 << 32)).expect("another window's id");
    let other = ElementRef::new(elsewhere, count.element);
    let refused = explain(ExplainParams::new(button).against(other));
    assert_eq!(
        refused.expect_err("another window").code,
        ErrorCode::InvalidArgument
    );

    let tap = act_params(&window, button.element, ActionName::Invoke);
    let tap = window.call::<method::ElementPerformAction>(tap);
    answer(&ui_runtime, tap.expect("the inbox has room")).expect("the handler runs");
    frame(&ui_runtime, &mut sink);
    frame(&ui_runtime, &mut sink);
    assert_eq!(presses.load(Ordering::Relaxed), 1);
    let gone = explain(ExplainParams::new(count).against(button)).expect_err("the button went");
    assert_eq!(
        (gone.code, gone.kind, gone.handle.as_deref()),
        (
            ErrorCode::Gone,
            Some(HandleKind::Element),
            Some(button.element.to_string().as_str())
        )
    );
}
