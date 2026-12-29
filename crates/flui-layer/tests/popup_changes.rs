//! When the page of a popup changed last, and whether a track moves it (ADR-0536 §5).

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Corners, Edges, Matrix4, Rect, Size};
use flui_foundation::{IdMint, PopupId, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, ClipMotion, ClipRRectLayer, ClipTrack, ContentBuilder, CubicBezier,
    CubicBezierTrack, DamageRegion, Effect, FollowerLayer, LayerLink, LeaderLayer, MotionTrack,
    PopupLayer, SceneBackground, SceneNodeId, SceneOp, SceneOwner, SceneWriter, TrackTime,
    TransformLayer, TransformTrack,
};
use flui_painting::Canvas;
use flui_painting::paint::{Clip, FilterQuality, TextureId};
use flui_painting::styling::OpaqueColor;

use crate::scene_damage::{SURFACE, chunk, place, publish};

const AREA: Rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);

fn recorded(writer: &mut SceneWriter<'_>) -> Arc<Chunk> {
    chunk(1, writer.next_content_version().expect("a version"), AREA)
}

fn popup_layer(popup: PopupId, width: f64) -> Effect {
    PopupLayer::new(popup, Rect::from_xywh(0.0, 0.0, width, 10.0)).into()
}

fn two_popups() -> (PopupId, PopupId) {
    let ids = IdMint::new();
    let next = || ids.next().expect("a fresh mint issues");
    (next(), next())
}

fn under(
    content: &mut ContentBuilder,
    effect: impl Into<Effect>,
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
/// Red-check: note a page for any republished content that holds its layer, for a node of the
/// window, or for one on the page of a popup above it.
pub(crate) fn damage_under_a_popup_counts_toward_its_surface() {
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
/// Red-check: note a page by the contents a patch published alone.
pub(crate) fn a_popup_shown_by_another_node_has_another_page() {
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
/// Red-check: leave the moved followers out of `Changes`, or answer for every track of the scene.
pub(crate) fn a_page_follows_what_moves_it_from_the_window() {
    let (menu, submenu) = two_popups();
    let link = LayerLink::new();
    let whole = Duration::from_millis(100);
    let start = TrackTime::from_nanos(5_000_000);
    let slide = || -> MotionTrack {
        CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, start, whole, 0.0, 9.0)
            .expect("a curve track")
            .into()
    };
    let slides = Effect::from(TransformLayer::tracked(
        Matrix4::IDENTITY,
        TransformTrack::translation(slide(), slide()),
    ));
    let corners = ClipTrack::new(
        AREA,
        ClipMotion::new(Edges::all(slide()), Corners::all(slide())),
    );
    let rounds = Effect::from(ClipRRectLayer::new(corners, Clip::AntiAlias));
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
    let content = |follows: bool, tracked: &Effect, track: [bool; 3]| {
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
pub(crate) fn a_popup_on_the_page_of_another_is_no_part_of_it() {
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
pub(crate) fn a_follower_on_a_page_is_found_past_one_that_arrives() {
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
pub(crate) fn a_page_changes_as_a_recording_leaves_its_effect() {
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
/// Red-check: answer for every user of the texture, or for the detached ones too.
pub(crate) fn a_texture_draws_the_page_it_is_on() {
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
