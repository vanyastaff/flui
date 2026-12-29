//! What an interface at rest costs the application's loop.

use flui_embed::NextTurn;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

use crate::support::{Application, FRAME, Panel};

/// A thousand turns with nothing due give no frame, ask for no turn and ask nothing of the heap.
#[test]
fn an_interface_at_rest_draws_nothing() {
    assert!(CountingAllocator::is_installed());
    let mut app = Application::new(Panel::default());
    app.settle();
    let _ = app.turn_after(FRAME);
    app.take_wakes();
    let (asked, ()) = HeapCounts::during(|| {
        for _ in 0..1000 {
            let turn = app.turn_after(FRAME);
            assert!(turn.frame.is_none());
            assert_eq!(turn.next, NextTurn::WhenWoken);
        }
    });
    assert_eq!(asked, HeapCounts::default());
    assert_eq!(app.take_wakes(), 0, "nobody asks for a turn");
}
