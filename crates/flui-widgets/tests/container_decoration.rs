//! A `Container`'s decoration reaches the `RenderContainer` it configures, at mount and when
//! the container is built again with another one.

use flui_objects::RenderContainer;
use flui_painting::styling::{BoxDecoration, Color};
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_widgets::Container;

fn decorated(color: Color) -> Container {
    Container::new()
        .width(40.0)
        .height(20.0)
        .decoration(BoxDecoration::with_color(color))
}

/// The decoration of every container of the frame, in tree order.
fn decorations(t: &mut Tester) -> Vec<Option<BoxDecoration>> {
    t.frame()
        .read_all::<Mounted<RenderContainer>, _>(|node| node.configuration().decoration().cloned())
        .into_iter()
        .map(|(_, decoration)| decoration)
        .collect()
}

#[test]
fn a_containers_decoration_reaches_its_render_object_and_follows_a_rebuild() {
    let expected = |color| Some(BoxDecoration::with_color(color));
    let mut t = Tester::mount(decorated(Color::RED));
    assert_eq!(decorations(&mut t), [expected(Color::RED)]);

    t.replace_root(decorated(Color::BLUE));
    t.pump();
    assert_eq!(decorations(&mut t), [expected(Color::BLUE)]);

    t.replace_root(Container::new().width(40.0).height(20.0));
    t.pump();
    assert_eq!(decorations(&mut t), [None]);
    t.finish();
}
