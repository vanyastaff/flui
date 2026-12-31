//! The inspector's look: quiet grey panels, thin controls and colour kept for what was measured.

use std::rc::Rc;
use std::sync::Arc;

use flui::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration};
use flui::painting::typography::{TextOverflow, TextStyle};
use flui::prelude::*;
use flui::semantics::Toggled;
use flui::view::SignalError;
use flui::view::handler::value_callback;
use flui::widgets::MergeSemantics;

/// How large the text of a control and of a row is.
pub(super) const TEXT: f64 = 13.0;

/// How large the text of a note is.
pub(super) const NOTE: f64 = 11.5;

/// How tall a control is at the least.
pub(super) const CONTROL: f64 = 28.0;

/// `text` on one line, as large as a note.
pub(super) fn line(text: impl Into<String>, color: Color) -> Text {
    Text::new(text.into())
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
        .style(TextStyle::new().with_font_size(NOTE).with_color(color))
}

/// The theme of `brightness`: the ground is `surface`, a panel `surface_container`, what is
/// pointed at `surface_container_high` and what is chosen `secondary_container`.
pub(super) fn theme(brightness: Brightness) -> ThemeData {
    let is_dark = brightness == Brightness::Dark;
    let mut theme = if is_dark {
        ThemeData::dark()
    } else {
        ThemeData::light()
    };
    let shade = |dark: u32, light: u32| Color::from_argb(if is_dark { dark } else { light });
    let colors = &mut theme.color_scheme;
    colors.primary = shade(0xFF6B_A6FF, 0xFF1F_63D0);
    colors.on_primary = shade(0xFF10_1317, 0xFFFF_FFFF);
    colors.secondary = shade(0xFF9A_A2AF, 0xFF5C_6470);
    colors.secondary_container = shade(0xFF34_3B47, 0xFFDC_E4F1);
    colors.on_secondary_container = shade(0xFFDA_DDE3, 0xFF1D_2129);
    colors.error = shade(0xFFFF_7A70, 0xFFC4_3228);
    colors.surface = shade(0xFF17_191D, 0xFFFF_FFFF);
    colors.surface_dim = colors.surface;
    colors.surface_container_low = shade(0xFF1B_1E22, 0xFFFA_FBFC);
    colors.surface_container = shade(0xFF1E_2126, 0xFFF5_F6F8);
    colors.surface_container_high = shade(0xFF2B_3038, 0xFFE9_ECF1);
    colors.surface_container_highest = shade(0xFF34_3B47, 0xFFDC_E4F1);
    colors.on_surface = shade(0xFFDA_DDE3, 0xFF1D_2129);
    colors.on_surface_variant = shade(0xFF9A_A2AF, 0xFF5C_6470);
    colors.tertiary = shade(0xFF7F_C8D8, 0xFF1F_7486);
    colors.outline = shade(0xFF8B_93A1, 0xFFAE_B5C0);
    colors.outline_variant = shade(0xFF30_353D, 0xFFDD_E0E6);
    colors.surface_tint = Color::TRANSPARENT;
    // Material spaces its small letters for reading at arm's length; rows of numbers are denser.
    let texts = &mut theme.text_theme;
    for style in [
        &mut texts.body_large,
        &mut texts.body_medium,
        &mut texts.body_small,
        &mut texts.label_large,
        &mut texts.label_medium,
        &mut texts.label_small,
    ] {
        *style = style.take().map(|style| style.with_letter_spacing(0.0));
    }
    // One thin line: the ring goes around the whole chart too.
    theme.focus_ring.outer = theme.color_scheme.primary;
    theme.focus_ring.outer_width = 1.5;
    theme.focus_ring.inner_width = 0.0;
    theme
}

/// What a [`Toggle`] does with what it is to be.
type Turn = Rc<dyn Fn(&mut EventContext<'_>, bool)>;

/// A thin button that is on or off, with a ground of its own where it is on or pointed at.
#[derive(Clone, StatefulView)]
pub(super) struct Toggle {
    label: Text,
    /// A mark before the label, in the colour of what it stands for.
    mark: Option<Color>,
    identifier: Arc<str>,
    is_on: bool,
    turn: Option<Turn>,
}

impl Toggle {
    pub(super) fn new(label: Text) -> Self {
        Self {
            label,
            mark: None,
            identifier: "".into(),
            is_on: false,
            turn: None,
        }
    }

    /// Draws a round mark of `color` before the label.
    pub(super) fn mark(mut self, color: Color) -> Self {
        self.mark = Some(color);
        self
    }

    pub(super) fn identifier(mut self, identifier: impl Into<Arc<str>>) -> Self {
        self.identifier = identifier.into();
        self
    }

    pub(super) fn selected(mut self, is_on: bool) -> Self {
        self.is_on = is_on;
        self
    }

    /// Calls `turn` with what it is to be when it is pressed.
    #[track_caller]
    pub(super) fn on_selected(
        mut self,
        turn: impl Fn(&mut EventContext<'_>, bool) -> Result<(), SignalError> + 'static,
    ) -> Self {
        self.turn = Some(value_callback(turn));
        self
    }
}

pub(super) struct ToggleState {
    is_pointed: Signal<bool>,
}

impl StatefulView for Toggle {
    type State = ToggleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> ToggleState {
        ToggleState {
            is_pointed: ctx.signal(false),
        }
    }
}

impl ViewState<Toggle> for ToggleState {
    fn build(&self, view: &Toggle, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let (ground, ink) = if view.is_on {
            (colors.secondary_container, colors.on_surface)
        } else if self.is_pointed.get(ctx) {
            (colors.surface_container_high, colors.on_surface)
        } else {
            (Color::TRANSPARENT, colors.on_surface_variant)
        };
        let label = view
            .label
            .clone()
            .max_lines(1)
            .style(TextStyle::new().with_font_size(TEXT).with_color(ink));
        let mut parts: Vec<BoxedView> = Vec::new();
        if let Some(color) = view.mark {
            let mark = BoxDecoration::with_color(color)
                .set_border_radius(Some(BorderRadius::circular(4.0)));
            parts.push(DecoratedBox::new(mark).child(SizedBox::square(8.0)).boxed());
        }
        parts.push(label.boxed());
        let shown = DecoratedBox::new(
            BoxDecoration::with_color(ground).set_border_radius(Some(BorderRadius::circular(6.0))),
        )
        .child(
            ConstrainedBox::new(BoxConstraints::UNCONSTRAINED.with_min_height(CONTROL)).child(
                Padding::symmetric(10.0, 0.0).child(
                    Row::new(parts)
                        .spacing(7.0)
                        .main_axis_size(MainAxisSize::Min)
                        .cross_axis_alignment(CrossAxisAlignment::Center),
                ),
            ),
        );
        let mut button = RawButton::new(shown).identifier(Arc::clone(&view.identifier));
        if let Some(turn) = view.turn.clone() {
            let next = !view.is_on;
            button = button.on_pressed(move |ctx| turn(ctx, next));
        }
        let is_pointed = self.is_pointed;
        let points = move |to: bool| {
            move |ctx: &mut EventContext<'_>, _, _| is_pointed.set_if_changed(ctx, to).map(|_| ())
        };
        // The button's node says whether it is on.
        MergeSemantics::new().child(
            Semantics::new()
                .toggled(Toggled::from_bool(view.is_on))
                .child(
                    MouseRegion::new()
                        .on_enter(points(true))
                        .on_exit(points(false))
                        .child(button),
                ),
        )
    }
}
