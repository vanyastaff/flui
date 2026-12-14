//! A route result is owner-thread state and not Send.

fn main() {
    fn crosses_a_thread<T: Send>() {}
    crosses_a_thread::<flui_widgets::RouteResult<u32>>();
}
