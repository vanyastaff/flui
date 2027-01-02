//! The app's window as it was last read: a click picks what is shown there, and the node that is
//! selected or pointed at is outlined.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui::foundation::TextDirection;
use flui::geometry::{Offset, Rect, Size};
use flui::interaction::{PointerDispatch, PointerEventExt, TapUpDetails};
use flui::painting::paint::Paint;
use flui::painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration};
use flui::painting::typography::{TextSpan, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter, TextConstraints, TextPainter};
use flui::prelude::*;
use flui::rendering::BoxConstraints;
use flui::view::SignalError;
use flui_driver::protocol::geometry::{LogicalPoint, LogicalRect, LogicalSize};

use super::{Notice, POINTED};
use crate::look::{ChosenItem, Look, SceneNow};
use crate::subject::Scene;
use crate::tree::{Pick, Tree};

/// How far from the last click another one is still at the same place.
const SAME_PLACE: f64 = 4.0;

/// The pane of the picture.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct PicturePane {
    pub(super) look: Look,
}

impl StatelessView for PicturePane {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let now = self.look.scene.get(ctx);
        let scene = match now.scene() {
            Ok(scene) => Rc::clone(scene),
            Err(why) => return Notice::new(why).boxed(),
        };
        let look = self.look.clone();
        Padding::all(12.0)
            .child(LayoutBuilder::new(move |_ctx, room| Picture {
                look: look.clone(),
                scene: Rc::clone(&scene),
                fit: Fit::new(scene.size, room),
            }))
            .boxed()
    }
}

/// How the app's window is laid out in the pane: whole, and never larger than it is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fit {
    size: Size,
    /// Pixels of the pane for one of the window.
    scale: f64,
}

impl Fit {
    fn new(window: LogicalSize, room: BoxConstraints) -> Self {
        let scale = [
            1.0,
            room.max_width / window.width.max(1.0),
            room.max_height / window.height.max(1.0),
        ]
        .into_iter()
        .fold(f64::INFINITY, f64::min);
        Self {
            size: Size::new(window.width * scale, window.height * scale),
            scale,
        }
    }

    /// The point of the window that is drawn at `at`.
    fn to_window(self, at: Offset) -> LogicalPoint {
        LogicalPoint::new(at.dx / self.scale, at.dy / self.scale)
    }

    /// Where the window's `rect` is drawn.
    fn to_pane(self, rect: &LogicalRect) -> Rect {
        Rect::from_ltwh(
            rect.x * self.scale,
            rect.y * self.scale,
            rect.width * self.scale,
            rect.height * self.scale,
        )
    }
}

/// The window, drawn as `fit` says.
#[derive(Debug, Clone, StatefulView)]
struct Picture {
    look: Look,
    scene: Rc<Scene>,
    fit: Fit,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.look == other.look && Rc::ptr_eq(&self.scene, &other.scene) && self.fit == other.fit
    }
}

/// Where the last click on the picture was.
#[derive(Default)]
struct PictureState {
    clicked: Rc<Cell<Option<Offset>>>,
}

impl StatefulView for Picture {
    type State = PictureState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> PictureState {
        PictureState::default()
    }
}

impl ViewState<Picture> for PictureState {
    fn build(&self, view: &Picture, ctx: &dyn BuildContext) -> impl IntoView {
        let line = Theme::of(ctx).color_scheme.outline_variant;
        let Fit { size, .. } = view.fit;
        let window = match &view.scene.picture {
            Ok(picture) => Image::from_image(picture.clone())
                .width(size.width)
                .height(size.height)
                .fit(BoxFit::Fill)
                .boxed(),
            Err(refusal) => Sketch {
                render: Arc::clone(&view.scene.forest.render),
                fit: view.fit,
                why: Arc::clone(&refusal.why),
            }
            .boxed(),
        };
        let hover = {
            let view = view.clone();
            // `MouseRegion::on_hover` tells where the mouse is in this window; the picture needs
            // the point in its own box.
            move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                let under = match dispatch.local.position() {
                    Some(at) => view.nodes_at(ctx, at)?,
                    None => Vec::new(),
                };
                view.look.point_at(ctx, under.into_iter().next())
            }
        };
        let leave = {
            let look = view.look.clone();
            move |ctx: &mut EventContext<'_>, _, _| look.point_at(ctx, None)
        };
        let pick = {
            let (view, clicked) = (view.clone(), Rc::clone(&self.clicked));
            move |ctx: &mut EventContext<'_>, tap: TapUpDetails| {
                if !view.look.is_here(ctx)? {
                    // It picks nothing, so the next one there is the first.
                    return Ok(());
                }
                let at = tap.local_position;
                let is_again = clicked
                    .replace(Some(at))
                    .is_some_and(|last| (last - at).distance() <= SAME_PLACE);
                view.pick(ctx, at, is_again)
            }
        };
        let shown = Stack::new((
            RepaintBoundary::new().child(
                DecoratedBox::new(BoxDecoration::new().set_border(Some(Border::all(
                    BorderSide::new(line, 1.0, BorderStyle::Solid),
                ))))
                .foreground()
                .child(window),
            ),
            Positioned::fill(Marks {
                look: view.look.clone(),
                scene: Rc::clone(&view.scene),
                fit: view.fit,
            }),
        ));
        let clicked = GestureDetector::new().on_tap_up(pick).child(
            Semantics::new()
                .label("The app's window")
                .identifier("picture")
                .child(shown),
        );
        let pointed = MouseRegion::new()
            .on_exit(leave)
            .child(Listener::new().on_pointer_hover(hover).child(clicked));
        Center::new().child(SizedBox::new(size.width, size.height).child(pointed))
    }
}

impl Picture {
    /// The listed nodes shown at `at`, the front one first.
    fn nodes_at(&self, ctx: &EventContext<'_>, at: Offset) -> Result<Vec<Pick>, SignalError> {
        let kind = self.look.tree.peek(ctx, |kind| *kind)?;
        let widgets = self.look.widgets.peek(ctx, |widgets| *widgets)?;
        let point = self.fit.to_window(at);
        Ok(self.scene.forest.listed_at(point, kind, widgets))
    }

    /// Selects the front node at `at`; where the click `is_again` at the last one's place, the
    /// one behind the node it selected.
    fn pick(
        &self,
        ctx: &mut EventContext<'_>,
        at: Offset,
        is_again: bool,
    ) -> Result<(), SignalError> {
        let found = self.nodes_at(ctx, at)?;
        let chosen_item = self.look.chosen_item.peek(ctx, Clone::clone)?;
        let selected = chosen_item.and_then(|chosen_item| match chosen_item {
            ChosenItem::Node(node) => Some(node),
            ChosenItem::Frame(_) => None,
        });
        let next = selected
            .filter(|_| is_again)
            .and_then(|selected| found.iter().position(|node| node.is_same_node(&selected)))
            .map_or(0, |at| (at + 1) % found.len());
        self.look.pick(ctx, found.get(next).cloned())
    }
}

/// The boxes of the render objects, in place of a picture the app does not give.
#[derive(Clone, StatelessView)]
struct Sketch {
    render: Arc<Tree>,
    fit: Fit,
    /// Why there is no picture.
    why: Arc<str>,
}

impl PartialEq for Sketch {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.render, &other.render) && self.fit == other.fit && self.why == other.why
    }
}

impl StatelessView for Sketch {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let boxes: Vec<Rect> = self
            .render
            .items()
            .filter_map(|item| Some(self.fit.to_pane(&item.shown?.visible?)))
            .collect();
        CustomPaint::new()
            .painter(Boxes {
                boxes,
                line: colors.outline_variant,
            })
            .size(self.fit.size)
            .child(Notice::new(format!("No picture: {}", self.why)))
    }
}

/// Draws the outline of each of its boxes.
#[derive(Debug, PartialEq)]
struct Boxes {
    boxes: Vec<Rect>,
    line: Color,
}

impl CustomPainter for Boxes {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let line = Paint::stroke(self.line, 1.0);
        for rect in &self.boxes {
            ctx.canvas().draw_rect(*rect, &line);
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// The outlines of the selected node and of the one pointed at, over the picture.
#[derive(Clone, StatelessView)]
struct Marks {
    look: Look,
    scene: Rc<Scene>,
    fit: Fit,
}

impl PartialEq for Marks {
    fn eq(&self, other: &Self) -> bool {
        self.look == other.look && Rc::ptr_eq(&self.scene, &other.scene) && self.fit == other.fit
    }
}

impl StatelessView for Marks {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let is_here = self.look.scene.with(ctx, SceneNow::is_here);
        let mark = |node: Option<Pick>| {
            let item = self.scene.forest.get(&node.filter(|_| is_here)?)?;
            let shown = item.shown?;
            Some(Mark {
                rect: self.fit.to_pane(&shown.rect),
                name: format!(
                    "{}  {:.0} × {:.0}",
                    item.kind, shown.rect.width, shown.rect.height
                ),
            })
        };
        CustomPaint::new().painter(Outlines {
            selected: mark(self.look.chosen_node(ctx)),
            pointed: mark(self.look.pointed.get(ctx)),
            color: colors.primary,
            ink: colors.on_primary,
        })
    }
}

/// A node on the picture.
#[derive(Debug, PartialEq)]
struct Mark {
    rect: Rect,
    name: String,
}

/// Draws the marks: the selected node framed, the one pointed at filled and named.
#[derive(Debug, PartialEq)]
struct Outlines {
    selected: Option<Mark>,
    pointed: Option<Mark>,
    color: Color,
    ink: Color,
}

impl CustomPainter for Outlines {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        if let Some(pointed) = &self.pointed {
            let ground = Paint::fill(self.color.with_opacity(POINTED));
            ctx.canvas().draw_rect(pointed.rect, &ground);
        }
        if let Some(selected) = &self.selected {
            let frame = Paint::stroke(self.color, 2.0);
            ctx.canvas().draw_rect(selected.rect, &frame);
        }
        if let Some(named) = self.pointed.as_ref().or(self.selected.as_ref()) {
            self.draw_name(ctx, named);
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

impl Outlines {
    /// Writes the name of `mark` under it, or over it where the picture ends below it.
    fn draw_name(&self, ctx: &mut CustomPaintContext<'_>, mark: &Mark) {
        const MARGIN: f64 = 4.0;
        let room = ctx.size();
        let style = TextStyle::new().with_font_size(12.0).with_color(self.ink);
        let mut name = TextPainter::new()
            .with_text(TextSpan::styled(mark.name.as_str(), style))
            .with_text_direction(TextDirection::Ltr);
        let is_shaped = ctx.text().is_ok_and(|mut text| {
            text.measurement()
                .layout(&mut name, TextConstraints::of_width(0.0, room.width))
                .is_ok()
        });
        if !is_shaped {
            return;
        }
        let size = name.size();
        let (width, height) = (size.width + 2.0 * MARGIN, size.height + 2.0 * MARGIN);
        let below = mark.rect.bottom() + MARGIN;
        let top = if below + height <= room.height {
            below
        } else {
            (mark.rect.top() - MARGIN - height).max(0.0)
        };
        let left = mark.rect.left().clamp(0.0, (room.width - width).max(0.0));
        ctx.canvas().draw_rect(
            Rect::from_ltwh(left, top, width, height),
            &Paint::fill(self.color),
        );
        name.paint(ctx.canvas(), Offset::new(left + MARGIN, top + MARGIN));
    }
}
