//! When the page of a popup changed last, and whether a track moves it (ADR-0536 §5).

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Corners, Edges, Matrix4, Rect, Size};
use flui_foundation::{IdMint, PopupId, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, ClipMotion, ClipRRectLayer, ClipRectLayer, ClipTrack, ContentBuilder,
    CubicBezier, CubicBezierTrack, DamageRegion, EffectLayer, FollowerLayer, LayerLink,
    LeaderLayer, MotionTrack, OverPopupsLayer, PopupLayer, SceneBackground, SceneNodeId, SceneOp,
    SceneOwner, SceneWriter, TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::Canvas;
use flui_painting::paint::{Clip, FilterQuality, TextureId};
use flui_painting::styling::OpaqueColor;

use crate::scene_damage::{SURFACE, chunk, place, publish};

const AREA: Rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);

fn recorded(writer: &mut SceneWriter<'_>) -> Arc<Chunk> {
    chunk(1, writer.next_content_version().expect("a version"), AREA)
}

fn popup_layer(popup: PopupId, width: f64) -> EffectLayer {
    PopupLayer::new(popup, Rect::from_xywh(0.0, 0.0, width, 10.0)).into()
}

fn two_popups() -> (PopupId, PopupId) {
    let ids = IdMint::new();
    let next = || ids.next().expect("a fresh mint issues");
    (next(), next())
}

fn under(
    content: &mut ContentBuilder,
    effect: impl Into<EffectLayer>,
    fill: impl FnOnce(&mut ContentBuilder),
) {
    content.push_effect(effect, RenderId::new(2), 0);
    fill(content);
    content.pop_effect();
}

/// A window with a menu, whose page is a recording in the root's content and a child, and a
/// submenu whose layer stands on the child of the menu.
struct Window {
    owner: SceneOwner,
    menu: PopupId,
    submenu: PopupId,
    /// A child of the window, the child on the menu's page and the one on the submenu's.
    nodes: [SceneNodeId; 3],
    /// What the window and the menu's page record in the root's content.
    drawn: [Arc<Chunk>; 2],
    /// What the menu's child records, and the widths of the two pages.
    on_page: Arc<Chunk>,
    widths: [f64; 2],
}

impl Window {
    fn new() -> Self {
        let (menu, submenu) = two_popups();
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let nodes = [(); 3].map(|()| writer.mint_node());
        let drawn = [(); 2].map(|()| recorded(&mut writer));
        let on_page = recorded(&mut writer);
        for node in nodes {
            writer.push(publish(node, BoundaryContent::builder().finish()));
        }
        owner.apply(SURFACE).expect("empty nodes apply");
        let mut window = Self {
            owner,
            menu,
            submenu,
            nodes,
            drawn,
            on_page,
            widths: [100.0, 50.0],
        };
        let [side, _, inner] = window.nodes;
        window.apply(|window, writer| {
            for node in [side, inner] {
                let op = leaf(writer, node);
                writer.push(op);
            }
            let op = window.page();
            writer.push(op);
            writer.push(window.root(writer));
        });
        window
    }

    fn root(&self, writer: &SceneWriter<'_>) -> SceneOp {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(&self.drawn[0]));
        content.slot(self.nodes[0]);
        under(
            &mut content,
            popup_layer(self.menu, self.widths[0]),
            |page| {
                page.chunk(Arc::clone(&self.drawn[1]));
                page.slot(self.nodes[1]);
            },
        );
        publish(writer.current().root(), content.finish())
    }

    fn page(&self) -> SceneOp {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(&self.on_page));
        under(
            &mut content,
            popup_layer(self.submenu, self.widths[1]),
            |page| {
                page.slot(self.nodes[2]);
            },
        );
        publish(self.nodes[1], content.finish())
    }

    /// Applies what `edit` pushes, and answers whether it changed the pages of the menu and of the
    /// submenu, and whether the window owes anything for it.
    fn apply(&mut self, edit: impl FnOnce(&mut Self, &mut SceneWriter<'_>)) -> [bool; 3] {
        let mut owner = std::mem::take(&mut self.owner);
        let before = owner.current().clone();
        edit(self, &mut owner.writer());
        owner.apply(SURFACE).expect("the patch applies");
        let [menu, submenu] = [self.menu, self.submenu].map(|popup| {
            let now = owner.current().popup_changed(popup);
            assert!(now.is_some(), "the scene shows it");
            let changed = now != before.popup_changed(popup);
            assert_eq!(
                now == Some(owner.current().id()),
                changed,
                "by this version"
            );
            changed
        });
        let window = owner.patch_damage() != DamageRegion::Unchanged;
        self.owner = owner;
        [menu, submenu, window]
    }
}

fn leaf(writer: &mut SceneWriter<'_>, node: SceneNodeId) -> SceneOp {
    let mut content = BoundaryContent::builder();
    content.chunk(recorded(writer));
    publish(node, content.finish())
}

/// A patch changes the surfaces of the popups whose pages it draws otherwise, the window's, or
/// both, and a popup on the page of another has a page of its own.
///
/// Red-check: note a page for any republished content that holds its layer.
/// ```diff
/// src/scene/popups.rs
/// -    if Arc::ptr_eq(old, new) {
/// -        return before.entry == after.entry;
/// -    }
/// -    same_run((old, Some(before.entry)), (new, Some(after.entry)))
/// +    Arc::ptr_eq(old, new) && before.entry == after.entry
/// ```
///
/// Red-check: note a page for a node of the window.
/// ```diff
/// src/scene/popups.rs
/// -                let page = pages.iter_mut().find(|(id, _)| Some(*id) == popup);
/// +                let page = pages.iter_mut().find(|(id, _)| popup.is_none_or(|popup| *id == popup));
/// ```
///
/// Red-check: note a page for what is on the page of a popup above it.
/// ```diff
/// src/scene/popups.rs
/// -                .any(|(_, layer)| layer.get() == at && Some(*layer) != top)
/// +                .any(|_| false)
/// ```
#[test]
fn damage_under_a_popup_counts_toward_its_surface() {
    let mut window = Window::new();
    let [side, page, inner] = window.nodes;
    type Edit = Box<dyn FnOnce(&mut Window, &mut SceneWriter<'_>)>;
    let rows: [(&str, Edit, [bool; 3]); 12] = [
        (
            "the window's own recording",
            Box::new(|window, writer| {
                window.drawn[0] = recorded(writer);
                writer.push(window.root(writer));
            }),
            [false, false, true],
        ),
        (
            "a child of the window",
            Box::new(move |_, writer| {
                let op = leaf(writer, side);
                writer.push(op);
            }),
            [false, false, true],
        ),
        (
            "a child of the window moved",
            Box::new(move |_, writer| writer.push(place(side, 50.0, 0.0))),
            [false, false, true],
        ),
        (
            "the same content again",
            Box::new(|window, writer| writer.push(window.root(writer))),
            [false; 3],
        ),
        (
            "a recording on the page",
            Box::new(|window, writer| {
                window.drawn[1] = recorded(writer);
                writer.push(window.root(writer));
            }),
            [true, false, false],
        ),
        (
            "the size of the page",
            Box::new(|window, writer| {
                window.widths[0] = 120.0;
                writer.push(window.root(writer));
            }),
            [true, false, false],
        ),
        (
            "a child of the page",
            Box::new(|window, writer| {
                window.on_page = recorded(writer);
                let op = window.page();
                writer.push(op);
            }),
            [true, false, false],
        ),
        (
            "a child of the page moved",
            Box::new(move |_, writer| writer.push(place(page, 5.0, 0.0))),
            [true, false, false],
        ),
        (
            "a child of the page put where it is",
            Box::new(move |_, writer| writer.push(place(page, 5.0, 0.0))),
            [false; 3],
        ),
        (
            "the size of the submenu, whose layer is on the menu's page",
            Box::new(|window, writer| {
                window.widths[1] = 60.0;
                writer.push(window.page());
            }),
            [false, true, false],
        ),
        (
            "a child of the submenu",
            Box::new(move |_, writer| {
                let op = leaf(writer, inner);
                writer.push(op);
            }),
            [false, true, false],
        ),
        (
            "the background",
            Box::new(|_, writer| {
                writer.set_background(SceneBackground::for_window(OpaqueColor::BLACK, true));
            }),
            [true, true, true],
        ),
    ];
    for (what, edit, expected) in rows {
        assert_eq!(window.apply(edit), expected, "{what}");
    }
}

/// The page of a popup is another once another node shows it, though the node was there before,
/// and none once nothing does.
///
/// Red-check: note a page by the contents a patch published alone, whichever node holds them.
/// ```diff
/// src/scene/popups.rs
/// -    if before.node != after.node {
/// -        return false;
/// -    }
/// ```
#[test]
fn a_popup_shown_by_another_node_has_another_page() {
    let (menu, _) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let nodes = [writer.mint_node(), writer.mint_node()];
    for node in nodes {
        let mut content = BoundaryContent::builder();
        under(&mut content, popup_layer(menu, 10.0), |_| {});
        writer.push(publish(node, content.finish()));
    }
    owner
        .apply(SURFACE)
        .expect("nodes the root does not reach apply");
    let mut show = |nodes: &[SceneNodeId]| {
        let mut content = BoundaryContent::builder();
        for &node in nodes {
            content.slot(node);
        }
        owner.writer().push(publish(root, content.finish()));
        owner.apply(SURFACE).expect("the patch applies");
        let version = owner.current();
        (version.popup_changed(menu), version.id())
    };
    let (both, first) = show(&nodes);
    assert_eq!(both, Some(first));
    let (one, second) = show(&nodes[..1]);
    assert_eq!(one, Some(second), "the first shows it now");
    let (none, _) = show(&[]);
    assert_eq!(none, None);
    let (again, last) = show(&nodes[..1]);
    assert_eq!(again, Some(last));
}

/// A follower on a page changes it as its leader in the window moves, and a track moves the page
/// it is on alone.
///
/// Red-check: leave the moved followers out of `Changes`.
/// ```diff
/// src/scene/popups.rs
/// -            for (_, follower) in changes.followers {
/// -                mark(above.entry(*follower));
/// -            }
/// ```
///
/// Red-check: answer for every track of the scene.
/// ```diff
/// src/scene/popups.rs
/// -            if popup_contents.holds(Address { node, entry }) {
/// +            if true {
/// ```
#[test]
fn a_page_follows_what_moves_it_from_the_window() {
    let (menu, submenu) = two_popups();
    let link = LayerLink::new();
    let whole = Duration::from_millis(100);
    let start = TrackTime::from_nanos(5_000_000);
    let slide = || -> MotionTrack {
        CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, start, whole, 0.0, 9.0)
            .expect("a curve track")
            .into()
    };
    let slides = EffectLayer::from(TransformLayer::tracked(
        Matrix4::IDENTITY,
        TransformTrack::translation(slide(), slide()),
    ));
    let corners = ClipTrack::new(
        AREA,
        ClipMotion::new(Edges::all(slide()), Corners::all(slide())),
    );
    let rounds = EffectLayer::from(ClipRRectLayer::new(corners, Clip::AntiAlias));
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let leader = writer.mint_node();
    let mut leading = BoundaryContent::builder();
    let anchor = LeaderLayer::new(link, Size::new(10.0, 10.0));
    under(&mut leading, anchor, |_| {});
    writer.push(publish(leader, leading.finish()));
    let recording = recorded(&mut writer);
    // Where the track is: in the window, on the menu's page, on the submenu's, or nowhere.
    let content = |follows: bool, tracked: &EffectLayer, track: [bool; 3]| {
        let mut content = BoundaryContent::builder();
        content.slot(leader);
        let [window, on_menu, on_submenu] = track;
        let draw = |content: &mut ContentBuilder, moved: bool| {
            if moved {
                under(content, tracked.clone(), |content| {
                    content.chunk(Arc::clone(&recording));
                });
            }
        };
        draw(&mut content, window);
        under(&mut content, popup_layer(menu, 10.0), |page| {
            draw(page, on_menu);
            if follows {
                under(page, FollowerLayer::new(link), |page| {
                    page.chunk(Arc::clone(&recording));
                });
            }
            under(page, popup_layer(submenu, 10.0), |page| {
                draw(page, on_submenu);
            });
        });
        publish(root, content.finish())
    };
    writer.push(content(true, &slides, [false; 3]));
    owner.apply(SURFACE).expect("the window applies");
    let before = owner.current().popup_changed(submenu);
    owner.writer().push(place(leader, 30.0, 0.0));
    owner.apply(SURFACE).expect("the leader moves");
    let moved = owner.current();
    assert_eq!(moved.popup_changed(menu), Some(moved.id()));
    assert_eq!(moved.popup_changed(submenu), before);

    for (follows, tracked, track, expected) in [
        (true, &slides, [false; 3], [false, false]),
        (true, &slides, [true, false, false], [false, false]),
        (false, &slides, [true, false, false], [false, false]),
        (false, &slides, [false, true, false], [true, false]),
        (false, &slides, [false, false, true], [false, true]),
        (false, &rounds, [true, false, false], [false, false]),
        (false, &rounds, [false, true, false], [true, false]),
    ] {
        owner.writer().push(content(follows, tracked, track));
        owner.apply(SURFACE).expect("the window applies");
        let version = owner.current();
        assert_eq!(
            [menu, submenu].map(|popup| version.popup_moved(
                popup,
                start,
                start.saturating_add(whole)
            )),
            expected,
            "{follows} {track:?}"
        );
        let rest = start.saturating_add(whole);
        assert!(
            !version.popup_moved(menu, rest, rest.saturating_add(whole)),
            "a track at rest moves nothing"
        );
    }
}

/// What is on the page of a popup whose layer stands beside what another page holds, in one
/// content, is no part of that other page.
///
/// Red-check: compare the whole of the outer layer's scope.
/// ```diff
/// src/scene/popups.rs
/// -                .any(|(_, layer)| layer.get() == at && Some(*layer) != top)
/// +                .any(|_| false)
/// ```
#[test]
fn a_popup_on_the_page_of_another_is_no_part_of_it() {
    let (menu, submenu) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let [page_run, first, second] = [(); 3].map(|()| recorded(&mut writer));
    let mut changed = |inner: Option<&Arc<Chunk>>| {
        let mut content = BoundaryContent::builder();
        under(&mut content, popup_layer(menu, 10.0), |page| {
            if let Some(inner) = inner {
                under(page, popup_layer(submenu, 10.0), |page| {
                    page.chunk(Arc::clone(inner));
                });
            }
            page.chunk(Arc::clone(&page_run));
        });
        owner.writer().push(publish(root, content.finish()));
        owner.apply(SURFACE).expect("the menu applies");
        let version = owner.current();
        [menu, submenu].map(|popup| version.popup_changed(popup) == Some(version.id()))
    };
    assert_eq!(changed(Some(&first)), [true, true], "both open");

    assert_eq!(changed(Some(&second)), [false, true], "the submenu's");
    assert_eq!(changed(None), [false, false], "the submenu is gone");
}

/// A follower on a page is found where one comes before it on its link as their leader moves.
///
/// Red-check: note the followers the patch pairs, alone.
/// ```diff
/// src/scene/popups.rs
/// -                    for (_, entry) in new.followers() {
/// -                        mark(above.entry(Address { node, entry }));
/// -                    }
/// ```
#[test]
fn a_follower_on_a_page_is_found_past_one_that_arrives() {
    let (menu, _) = two_popups();
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let leader = writer.mint_node();
    let mut leading = BoundaryContent::builder();
    under(
        &mut leading,
        LeaderLayer::new(link, Size::new(10.0, 10.0)),
        |_| {},
    );
    writer.push(publish(leader, leading.finish()));
    let recording = recorded(&mut writer);
    let content = |arrived: bool| {
        let mut content = BoundaryContent::builder();
        content.slot(leader);
        let follow = |content: &mut ContentBuilder| {
            under(content, FollowerLayer::new(link), |content| {
                content.chunk(Arc::clone(&recording));
            });
        };
        if arrived {
            follow(&mut content);
        }
        under(&mut content, popup_layer(menu, 10.0), follow);
        publish(root, content.finish())
    };
    writer.push(content(false));
    owner.apply(SURFACE).expect("the menu applies");
    let mut writer = owner.writer();
    writer.push(content(true));
    writer.push(place(leader, 30.0, 0.0));
    owner.apply(SURFACE).expect("another follower arrives");
    let version = owner.current();
    assert_eq!(version.popup_changed(menu), Some(version.id()));
}

/// A recording that leaves the effect over it changes the page, though the page holds the same
/// entries in the same order.
///
/// Red-check: compare the entries of a page without the depth each stands at.
/// ```diff
/// src/scene/popups.rs
/// -            (Some((a, depth)), Some((b, now))) if depth == now && same_entry(old, a, new, b) => {}
/// +            (Some((a, _)), Some((b, _))) if same_entry(old, a, new, b) => {}
/// ```
#[test]
fn a_page_changes_as_a_recording_leaves_its_effect() {
    let (menu, _) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let recording = recorded(&mut writer);
    let mut changed = |inside: bool| {
        let mut content = BoundaryContent::builder();
        under(&mut content, popup_layer(menu, 10.0), |page| {
            let shifted = TransformLayer::at_rest(Matrix4::translation(4.0, 0.0, 0.0));
            under(page, shifted, |page| {
                if inside {
                    page.chunk(Arc::clone(&recording));
                }
            });
            if !inside {
                page.chunk(Arc::clone(&recording));
            }
        });
        owner.writer().push(publish(root, content.finish()));
        owner.apply(SURFACE).expect("the menu applies");
        let version = owner.current();
        version.popup_changed(menu) == Some(version.id())
    };
    assert_eq!([true, true, false].map(&mut changed), [true, false, true]);
}

/// A new image of a texture draws the page it is on again, and no other: not a page whose popup
/// shows on it, nor one of a popup the window took out.
///
/// Red-check: answer for every user of the texture.
/// ```diff
/// src/scene/popups.rs
/// -        .any(|user| geometry.is_attached(user.node) && popup_contents.holds(*user))
/// +        .any(|user| geometry.is_attached(user.node))
/// ```
///
/// Red-check: answer for the detached users too.
/// ```diff
/// src/scene/popups.rs
/// -        .any(|user| geometry.is_attached(user.node) && popup_contents.holds(*user))
/// +        .any(|user| popup_contents.holds(*user))
/// ```
#[test]
fn a_texture_draws_the_page_it_is_on() {
    let (menu, submenu) = two_popups();
    let [window, on_menu, on_submenu] = [1, 2, 3].map(TextureId::new);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let page = writer.mint_node();
    let textured = |writer: &mut SceneWriter<'_>, texture| {
        let mut canvas = Canvas::new();
        canvas.draw_texture(texture, AREA, None, FilterQuality::Low, 1.0);
        let version = writer.next_content_version().expect("a version");
        Arc::new(Chunk::new(RenderId::new(3), 0, version, canvas.finish()))
    };
    let drawn = [window, on_menu, on_submenu].map(|texture| textured(&mut writer, texture));
    let mut held = BoundaryContent::builder();
    held.chunk(Arc::clone(&drawn[1]));
    under(&mut held, popup_layer(submenu, 10.0), |page| {
        page.chunk(Arc::clone(&drawn[2]));
    });
    writer.push(publish(page, held.finish()));
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::clone(&drawn[0]));
    under(&mut content, popup_layer(menu, 10.0), |content| {
        content.slot(page);
    });
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("the menu applies");
    let version = owner.current();
    let draws = |popup| [window, on_menu, on_submenu].map(|t| version.popup_draws(popup, [t]));
    assert_eq!(draws(menu), [false, true, false]);
    assert_eq!(draws(submenu), [false, false, true]);
    assert!(version.popup_draws(menu, [window, on_submenu, on_menu]));

    let empty = BoundaryContent::builder().finish();
    owner.writer().push(publish(root, empty));
    owner.apply(SURFACE).expect("the menu leaves");
    assert!(!owner.current().popup_draws(submenu, [on_submenu]));
}

/// What a window draws over its popups is on the surface of each whose page it meets, at its place
/// from the corner of the page in device pixels, and a patch that changes it there changes that
/// page alone: not one it does not meet, nor one it stands beside.
///
/// Red-check: note no page for it.
/// ```diff
/// src/scene/popups.rs
/// -        note_what_is_over((base, next), &mut pages, changes);
/// ```
///
/// Red-check: note every page of the window.
/// ```diff
/// src/scene/popups.rs
/// -        if !kept || before.next().is_some() {
/// +        if true {
/// ```
///
/// Red-check: place it from the page's corner in the page layer's own space, not in the window.
/// ```diff
/// src/scene/geometry/over_page.rs
/// -        let (left, top) = to_window.project_plane_point(page.left(), page.top())?;
/// +        let (left, top) = (page.left(), page.top());
/// ```
#[test]
fn what_is_over_the_popups_is_on_the_pages_it_meets() {
    let (menu, other) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let [over, held] = [writer.mint_node(), writer.mint_node()];
    let op = leaf(&mut writer, held);
    writer.push(op);
    let on_page = recorded(&mut writer);
    let shown = |content: &mut ContentBuilder| {
        under(content, OverPopupsLayer, |content| {
            content.slot(held);
        });
    };
    let mut content = BoundaryContent::builder();
    shown(&mut content);
    writer.push(publish(over, content.finish()));
    // A window of two device pixels to one, with a page 100 by 10 at (200, 100) and one at (0, 50).
    let mut content = BoundaryContent::builder();
    let scaled = |at| TransformLayer::at_rest(at);
    under(
        &mut content,
        scaled(Matrix4::scaling(2.0, 2.0, 1.0)),
        |window| {
            for (popup, x, y) in [(menu, 200.0, 100.0), (other, 0.0, 50.0)] {
                let at = scaled(Matrix4::translation(x, y, 0.0));
                under(window, at, |window| {
                    under(window, popup_layer(popup, 100.0), |page| {
                        page.chunk(Arc::clone(&on_page));
                    });
                });
            }
            // It cuts all of it in the window.
            under(window, ClipRectLayer::new(AREA, Clip::HardEdge), |window| {
                window.slot(over);
            });
        },
    );
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("the window applies");

    type Edit<'a> = &'a dyn Fn(&mut SceneWriter<'_>);
    let to = |x, y| move |writer: &mut SceneWriter<'_>| writer.push(place(over, x, y));
    let draws_again = |writer: &mut SceneWriter<'_>| {
        let op = leaf(writer, held);
        writer.push(op);
    };
    let inner_moves = |writer: &mut SceneWriter<'_>| writer.push(place(held, 1.0, 0.0));
    let twice = |writer: &mut SceneWriter<'_>| {
        let mut content = BoundaryContent::builder();
        for _ in 0..2 {
            under(&mut content, OverPopupsLayer, |_| {});
        }
        writer.push(publish(over, content.finish()));
    };
    // Whether the page of each changed, and where the layer is on it.
    type Row<'a> = (&'a str, Edit<'a>, [bool; 2], [Option<(f64, f64)>; 2]);
    let rows: [Row<'_>; 9] = [
        (
            "onto the menu",
            &to(195.0, 95.0),
            [true, false],
            [Some((-10.0, -10.0)), None],
        ),
        (
            "where it is",
            &to(195.0, 95.0),
            [false; 2],
            [Some((-10.0, -10.0)), None],
        ),
        (
            "along the menu",
            &to(250.0, 95.0),
            [true, false],
            [Some((100.0, -10.0)), None],
        ),
        (
            "drawn again",
            &draws_again,
            [true, false],
            [Some((100.0, -10.0)), None],
        ),
        (
            "what it holds moved",
            &inner_moves,
            [true, false],
            [Some((100.0, -10.0)), None],
        ),
        (
            "what it holds put where it is",
            &inner_moves,
            [false; 2],
            [Some((100.0, -10.0)), None],
        ),
        (
            "onto the other",
            &to(5.0, 55.0),
            [true, true],
            [None, Some((10.0, 10.0))],
        ),
        ("off both", &to(150.0, 0.0), [false, true], [None; 2]),
        ("drawn again off both", &draws_again, [false; 2], [None; 2]),
    ];
    let mut run = |what: &str, edit: Edit<'_>| {
        let before = owner.current().clone();
        edit(&mut owner.writer());
        owner.apply(SURFACE).expect("the patch applies");
        let now = owner.current();
        [menu, other].map(|popup| {
            let corners: Vec<_> = now
                .over_popup(popup)
                .map(|(_, to_page)| {
                    let (x, y) = to_page.transform_point(0.0, 0.0);
                    let far = to_page.transform_point(10.0, 10.0);
                    assert_eq!(far, (x + 20.0, y + 20.0), "{what}");
                    (x, y)
                })
                .collect();
            assert!(corners.len() <= 1, "{what}");
            let changed = now.popup_changed(popup) != before.popup_changed(popup);
            (changed, corners.first().copied())
        })
    };
    for (what, edit, changed, at) in rows {
        let expected = [(changed[0], at[0]), (changed[1], at[1])];
        assert_eq!(run(what, edit), expected, "{what}");
    }
    // Two that draw nothing meet no page.
    let _ = run("onto the menu again", &to(195.0, 95.0));
    assert_eq!(run("holds nothing", &twice)[0], (true, None));
}

/// What moves or is textured over the popups is drawn again on the page it is over, and what is on
/// the page of a popup itself is that page's alone, though it asks to be over the popups.
///
/// Red-check: answer `popup_moved` and `popup_draws` for the page alone.
/// ```diff
/// src/scene/popups.rs
/// -            over: over.map(|(at, _)| at).collect(),
/// +            over: SmallVec::new(),
/// ```
///
/// Red-check: show a layer under a popup over the others.
/// ```diff
/// src/scene/popups.rs
/// -                Above::new(geometry).entry(at).is_some()
/// +                false
/// ```
#[test]
fn what_moves_over_a_popup_moves_its_page() {
    let (menu, submenu) = two_popups();
    let texture = TextureId::new(1);
    let start = TrackTime::from_nanos(5_000_000);
    let whole = Duration::from_millis(100);
    let slide = CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, start, whole, 0.0, 9.0);
    let slide: MotionTrack = slide.expect("a curve track").into();
    let slides =
        TransformLayer::tracked(Matrix4::IDENTITY, TransformTrack::translation(slide, slide));
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut canvas = Canvas::new();
    canvas.draw_texture(texture, AREA, None, FilterQuality::Low, 1.0);
    let version = writer.next_content_version().expect("a version");
    let textured = Arc::new(Chunk::new(RenderId::new(3), 0, version, canvas.finish()));
    let over = |content: &mut ContentBuilder| {
        under(content, OverPopupsLayer, |content| {
            under(content, slides.clone(), |content| {
                content.chunk(Arc::clone(&textured));
            });
        });
    };
    // On the page of the submenu, or in the window, beside the menu's page.
    // Or in the window apart from both.
    let mut shown = |on_submenu: bool, apart: f64| {
        let mut content = BoundaryContent::builder();
        under(&mut content, popup_layer(menu, 10.0), |_| {});
        under(&mut content, popup_layer(submenu, 10.0), |page| {
            if on_submenu {
                over(page);
            }
        });
        if !on_submenu {
            let at = TransformLayer::at_rest(Matrix4::translation(apart, 0.0, 0.0));
            under(&mut content, at, |content| over(content));
        }
        owner.writer().push(publish(root, content.finish()));
        owner.apply(SURFACE).expect("the window applies");
        let version = owner.current();
        [menu, submenu].map(|popup| {
            let answers = [
                version.over_popup(popup).next().is_some(),
                version.popup_moved(popup, start, start.saturating_add(whole)),
                version.popup_draws(popup, [texture]),
            ];
            answers.map(usize::from)
        })
    };
    assert_eq!(shown(false, 0.0), [[1, 1, 1], [1, 1, 1]], "over both");
    assert_eq!(shown(false, 100.0), [[0; 3]; 2], "over neither");
    assert_eq!(shown(true, 0.0), [[0, 0, 0], [0, 1, 1]], "on one");
}

/// Two layers over one page are on it in the order the window paints them, whichever was published
/// last, and the page is drawn again where they change places. One inside another is drawn with it,
/// and one that holds the popup itself lies under its page.
///
/// Red-check: answer them in the order they are indexed.
/// ```diff
/// src/scene/popups.rs
/// -                over.sort_by_cached_key(|over| painted_at(geometry, *over));
/// ```
///
/// Red-check: leave out the rule that one inside another is held.
/// ```diff
/// src/scene/popups.rs
/// -                    || (self.over.iter()).any(|over| !under(*over) && geometry.is_inside(at, *over))
/// ```
///
/// Red-check: leave out that one which holds the popup holds nothing.
/// ```diff
/// src/scene/popups.rs
/// -                    || (self.over.iter()).any(|over| !under(*over) && geometry.is_inside(at, *over))
/// +                    || (self.over.iter()).any(|over| geometry.is_inside(at, *over))
/// ```
#[test]
fn what_is_over_a_popup_is_in_the_order_of_the_window() {
    let (menu, _) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let nodes = [writer.mint_node(), writer.mint_node()];
    let holds = |writer: &mut SceneWriter<'_>, at, layers: usize| {
        let mut content = BoundaryContent::builder();
        for _ in 0..layers {
            content.push_effect(OverPopupsLayer, RenderId::new(2), 0);
        }
        content.chunk(recorded(writer));
        for _ in 0..layers {
            content.pop_effect();
        }
        writer.push(publish(at, content.finish()));
    };
    for node in nodes {
        holds(&mut writer, node, 1);
    }
    let beside = recorded(&mut writer);
    let window = |nodes: [SceneNodeId; 2], holds_popup: bool| {
        let mut content = BoundaryContent::builder();
        if holds_popup {
            content.push_effect(OverPopupsLayer, RenderId::new(3), 0);
        }
        under(&mut content, popup_layer(menu, 10.0), |_| {});
        if holds_popup {
            content.chunk(Arc::clone(&beside));
            content.pop_effect();
        }
        for node in nodes {
            content.slot(node);
        }
        publish(root, content.finish())
    };
    writer.push(window(nodes, false));
    owner.apply(SURFACE).expect("the window applies");
    let mut apply = |edit: &dyn Fn(&mut SceneWriter<'_>)| {
        edit(&mut owner.writer());
        owner.apply(SURFACE).expect("the patch applies");
        let version = owner.current();
        let over: Vec<_> = version.over_popup(menu).map(|(at, _)| at.node).collect();
        (version.popup_changed(menu) == Some(version.id()), over)
    };
    let [first, second] = nodes;
    assert_eq!(apply(&|_| ()).1, [first, second]);
    let again = apply(&|writer| holds(writer, first, 2));
    assert_eq!(again, (true, vec![first, second]), "one inside another");
    let swapped = apply(&|writer| writer.push(window([second, first], false)));
    assert_eq!(swapped, (true, vec![second, first]));
    let held = apply(&|writer| writer.push(window([second, first], true)));
    assert_eq!(held.1, [second, first], "it holds the popup");
    let both = apply(&|writer| {
        let mut content = BoundaryContent::builder();
        under(&mut content, OverPopupsLayer, |content| {
            under(content, popup_layer(menu, 10.0), |_| {});
            content.slot(first);
        });
        content.slot(second);
        writer.push(publish(root, content.finish()));
    });
    assert_eq!(
        both.1,
        [first, second],
        "it holds the popup and one of them"
    );
    let empty = apply(&|writer| {
        let mut content = BoundaryContent::builder();
        under(&mut content, popup_layer(menu, 0.0), |_| {});
        content.slot(first);
        writer.push(publish(root, content.finish()));
    });
    assert_eq!(empty.1, [], "a page of no area");
}

/// The page of a popup under a scale is drawn at the window's, so what goes over it is there as far
/// as the page is drawn, not as far as it would be in the window.
///
/// Red-check: bound the page by the place it has in the window.
/// ```diff
/// src/scene/geometry/over_page.rs
/// -            shown.width().max(page.width()),
/// -            shown.height().max(page.height()),
/// +            shown.width(),
/// +            shown.height(),
/// ```
#[test]
fn a_page_under_a_scale_is_whole_for_what_is_over_it() {
    let (menu, _) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let over = writer.mint_node();
    let mut content = BoundaryContent::builder();
    let ink = recorded(&mut writer);
    under(&mut content, OverPopupsLayer, |content| {
        content.chunk(ink);
    });
    writer.push(publish(over, content.finish()));
    let mut content = BoundaryContent::builder();
    let half = TransformLayer::at_rest(Matrix4::scaling(0.5, 0.5, 1.0));
    under(&mut content, half, |content| {
        under(content, popup_layer(menu, 100.0), |_| {});
    });
    content.slot(over);
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("the window applies");
    for (x, meets) in [(70.0, true), (110.0, false)] {
        owner.writer().push(place(over, x, 0.0));
        owner.apply(SURFACE).expect("the window applies");
        let on_page = owner.current().over_popup(menu).next().is_some();
        assert_eq!(on_page, meets, "{x}");
    }
}

/// A backdrop filter inside a popup belongs to that popup's page, not the
/// window surface (ADR-0536 §5): damaging the window under the popup's
/// coordinates must not expand window damage by the popup's blur radius.
#[test]
fn a_popup_backdrop_filter_does_not_expand_window_damage() {
    let (menu, _) = two_popups();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let moved = writer.mint_node();
    let mut moved_content = BoundaryContent::builder();
    let ink = recorded(&mut writer);
    moved_content.chunk(ink);
    writer.push(publish(moved, moved_content.finish()));

    let mut content = BoundaryContent::builder();
    content.slot(moved);
    under(&mut content, popup_layer(menu, 100.0), |page| {
        let sigma = flui_painting::paint::FilterLength::new(20.0);
        let blur = flui_layer::BackdropFilterLayer::new(
            flui_painting::paint::ImageFilter::blur(sigma),
            flui_painting::paint::BlendMode::SrcOver,
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        );
        under(page, blur, |_| {});
    });
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("the initial scene applies");

    owner.writer().push(place(moved, 5.0, 0.0));
    owner.apply(SURFACE).expect("the window update applies");
    // The 10x10 chunk moved from (0,0) to (5,0), so window damage stays
    // inside [0..15, 0..10] and must NOT expand to the popup's 100x100 blur.
    match owner.patch_damage() {
        flui_layer::DamageRegion::Region(region) => {
            let bounds = region.bounds();
            assert!(
                bounds.right() <= 20 && bounds.bottom() <= 20,
                "popup backdrop filter expanded window damage: {bounds:?}"
            );
        }
        other => panic!("expected small partial damage, got {other:?}"),
    }
}
