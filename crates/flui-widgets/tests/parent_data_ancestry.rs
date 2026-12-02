//! Negative `ParentDataView` ancestry diagnostics.
//!
//! Misplacing `Expanded` under `Stack` or `Positioned` under `Row` must fail at
//! the element-tree parent-data attach seam — before layout's
//! `RawBoxLayoutContext::from_erased` TypeId assert — with a message that names the
//! offending view, the typical ancestor family, and the actual render parent.

use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::geometry::Size;
use flui_foundation::panic::{discard_payload, payload_text};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::{Expanded, SizedBox, Stack};

pub(crate) fn expanded_under_stack_panics_at_attach_with_ancestry_diagnostic() {
    let payload = catch_unwind(AssertUnwindSafe(|| {
        let _tester = Tester::mount(
            Constrain::tight(Size::new(100.0, 100.0))
                .child(Stack::new((Expanded::new(SizedBox::new(20.0, 20.0)),))),
        );
    }))
    .expect_err("Expanded under Stack must panic");
    // The payload is discarded before anything here can panic, so a payload that is not text
    // is still dropped under containment.
    let message = payload_text(payload.as_ref()).map(str::to_owned);
    discard_payload(payload);
    let message = message.expect("the refusal is a text panic");
    assert!(
        message.contains("Incorrect use of ParentDataView `Expanded`"),
        "missing provider name: {message}"
    );
    assert!(
        message.contains("Flex (Row, Column, or Flex)"),
        "missing typical ancestor: {message}"
    );
    assert!(
        message.contains("RenderStack") || message.contains("Stack"),
        "missing actual render parent: {message}"
    );
    assert!(
        !message.contains("RawBoxLayoutContext::from_erased"),
        "must fail before layout TypeId assert: {message}"
    );
}
