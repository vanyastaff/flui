//! Where a follower stands for hit tests after each frame, and which followers a frame places
//! anew: those the applied patch moved and those painted again, whatever the number beside them.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Point, Size};
use flui_layer::{LayerLink, SurfaceKey};
use flui_objects::{
    RenderColoredBox, RenderFlex, RenderFollowerLayer, RenderLeaderLayer, RenderRepaintBoundary,
    RenderTransform,
};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{SceneHost, TreeNode, box_node, tree, update_render_object};

/// A leader and a follower of it for each link, each over a square and in a repaint boundary of
/// its own, a leader and the spinner that ends the row under a transform too.
struct Row {
    owner: PipelineOwner,
    host: SceneHost,
    links: Vec<LayerLink>,
    /// The transform over each leader.
    leaders: Vec<RenderId>,
    followers: Vec<RenderId>,
    spinner: RenderId,
}

fn bounded(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderRepaintBoundary)).child(child)
}

fn square() -> TreeNode {
    box_node(RenderColoredBox::red(2.0, 2.0))
}

impl Row {
    fn of(count: usize) -> Self {
        let links: Vec<LayerLink> = (0..count).map(|_| LayerLink::new()).collect();
        let turning =
            |child| bounded(box_node(Mounted::new(RenderTransform::identity())).child(child));
        let leader =
            |&link| turning(box_node(Mounted::new(RenderLeaderLayer::new(link))).child(square()));
        let follower =
            |&link| bounded(box_node(Mounted::new(RenderFollowerLayer::new(link))).child(square()));
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, _) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderFlex::row()))
                .children(links.iter().map(leader))
                .children(links.iter().map(follower))
                .child(turning(square())),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(400.0, 200.0))));
        let tree = owner.render_tree();
        let mut held: Vec<RenderId> = (tree.children(root).iter())
            .map(|&boundary| tree.children(boundary)[0])
            .collect();
        let spinner = held.pop().expect("the spinner ends the row");
        let followers = held.split_off(count);
        Self {
            leaders: held,
            followers,
            spinner,
            links,
            owner,
            host: SceneHost::new(),
        }
    }

    fn slide(&mut self, node: RenderId, y: f64) {
        update_render_object::<Mounted<RenderTransform>>(&mut self.owner, node, |transform| {
            transform.update(&mut RenderTransform::new(Matrix4::translation(0.0, y, 0.0)))
        });
    }

    fn follow(&mut self, at: usize, link: LayerLink) {
        let mut next = RenderFollowerLayer::new(link).with_show_when_unlinked(false);
        let id = self.followers[at];
        update_render_object::<Mounted<RenderFollowerLayer>>(&mut self.owner, id, |follower| {
            follower.update(&mut next)
        });
    }

    /// Runs a frame and answers how many followers it placed.
    fn placed(&mut self) -> u64 {
        let before = self.owner.probes().followers_read;
        self.host.run_frame(&mut self.owner).expect("a frame");
        self.owner.probes().followers_read - before
    }

    /// Where the square `depth` levels under `at` is drawn, `None` when it is not.
    fn shown(&self, at: RenderId, depth: usize) -> Option<Point> {
        let below = |id: &RenderId| self.owner.render_tree().children(*id).first().copied();
        let square = std::iter::successors(Some(at), below).nth(depth)?;
        let placement = self.owner.presented_placement(square)?;
        let (x, y) = placement.transform.transform_point(0.0, 0.0);
        Some(Point::new(x, y))
    }

    fn follower_at(&self, at: usize) -> Option<Point> {
        self.shown(self.followers[at], 1)
    }

    /// Every follower still in the tree stands on its leader.
    fn assert_followed(&self, case: &str) {
        for (at, &leader) in self.leaders.iter().enumerate() {
            let stands = self.shown(leader, 2);
            assert!(stands.is_some(), "{case}: leader {at} is drawn");
            assert_eq!(self.follower_at(at), stands, "{case}: follower {at}");
        }
    }
}

/// A frame places the followers it moved, whatever their number: none beside a spinner, one where
/// one leader slides, where one is painted again and where one follows another link.
#[test]
fn a_frame_places_the_followers_it_moved_and_no_other() {
    for count in [10_u32, 40] {
        let mut row = Row::of(count as usize);
        assert_eq!(row.placed(), u64::from(count), "the first frame");
        row.assert_followed("the first frame");
        for step in 1..4 {
            row.slide(row.spinner, f64::from(step));
            assert_eq!(row.placed(), 0, "{count} followers beside a spinner");
        }
        row.slide(row.leaders[3], 9.0);
        assert_eq!(row.placed(), 1, "one of {count} leaders slid");
        row.assert_followed("a leader slid");

        row.owner.mark_needs_paint(row.followers[4]);
        assert_eq!(row.placed(), 1, "one of {count} followers is painted again");
        row.assert_followed("a follower is painted again");

        row.follow(5, LayerLink::new());
        assert_eq!(row.placed(), 1, "one of {count} followers lost its leader");
        assert_eq!(row.follower_at(5), None, "hidden without a leader");
        row.slide(row.spinner, 7.0);
        assert_eq!(row.placed(), 0, "{count} followers beside a spinner again");
        assert_eq!(row.follower_at(5), None, "hidden still");
        row.follow(5, row.links[5]);
        assert_eq!(row.placed(), 1, "one of {count} followers has its leader");
        row.assert_followed("a follower came back");
    }
}

/// A follower that leaves the tree, with its boundary or out of one that stays, leaves no place
/// behind, and those beside it, laid out anew, stand on their leaders.
#[test]
fn a_follower_that_left_has_no_place() {
    let shown = |row: &Row| {
        let printed = format!("{:?}", row.owner);
        (0..=4).find(|count| printed.contains(&format!("followers_shown: {count},")))
    };
    for with_its_boundary in [true, false] {
        let mut row = Row::of(4);
        row.placed();
        assert_eq!(shown(&row), Some(4));
        let left = row.followers.remove(1);
        row.leaders.remove(1);
        let boundary = row.owner.render_tree().parent(left).expect("its boundary");
        let gone = if with_its_boundary { boundary } else { left };
        row.owner.remove_render_object(gone);
        row.placed();
        assert_eq!(shown(&row), Some(3));
        row.assert_followed("one left");
    }
}

/// A version applied without the pipeline hearing of it moves followers no patch after it names:
/// the next frame places them all.
#[test]
fn a_version_the_pipeline_did_not_read_places_every_follower() {
    let mut row = Row::of(6);
    row.placed();
    row.slide(row.spinner, 1.0);
    assert_eq!(row.placed(), 0);
    let surface = SurfaceKey::new((400, 200), flui_foundation::SurfaceGeneration::ZERO);
    let owner = row.host.owner_mut();
    drop(owner.apply(surface).expect("a patch of nothing"));
    row.slide(row.spinner, 2.0);
    assert_eq!(row.placed(), 6);
    row.assert_followed("after a version not read");
    row.slide(row.spinner, 3.0);
    assert_eq!(row.placed(), 0);
}
