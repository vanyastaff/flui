//! [`AnimatedDefaultTextStyle`] — a [`DefaultTextStyle`] that animates to
//! each new style.

use flui_animation::MotionSpec;
use flui_foundation::CreationSite;
use flui_painting::PaintValue;
use flui_painting::styling::Color;
use flui_painting::typography::{TextAlign, TextStyle};
use flui_view::prelude::{BuildContext, StatelessView};
use flui_view::{BoxedView, IntoView, ViewExt};

use crate::animated::MotionBuilder;
use crate::{AnimatedLerp, DefaultTextStyle};

/// The ambient text style for its subtree, animating to each new style.
///
/// Sizes, spacing, line height, weight, colours and matching shadows
/// interpolate; families and other discrete properties switch half way
/// (see `Lerp for TextStyle`). A change mid-flight starts from the style
/// shown. Text alignment applies at once.
///
/// ```
/// use flui_painting::typography::TextStyle;
/// use flui_widgets::{AnimatedDefaultTextStyle, MotionBuilder, Text};
/// use std::time::Duration;
///
/// let title = AnimatedDefaultTextStyle::new(
///     TextStyle::new().with_font_size(24.0),
///     Text::new("Inbox"),
/// )
/// .duration(Duration::from_millis(200));
/// # let _ = title;
/// ```
#[derive(Clone, StatelessView)]
pub struct AnimatedDefaultTextStyle {
    style: TextStyle,
    live_color: Option<PaintValue<Color>>,
    text_align: Option<TextAlign>,
    motion: MotionSpec,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedDefaultTextStyle {
    /// Apply `style` to `child`'s text, animating later changes with the
    /// default motion.
    #[track_caller]
    pub fn new(style: TextStyle, child: impl IntoView) -> Self {
        Self {
            style,
            live_color: None,
            text_align: None,
            motion: MotionSpec::default(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Draw the subtree's text in `color`, read at each paint, in place of the fill of the style: see
    /// [`DefaultTextStyle::live_color`]. It applies at once, and the rest of the style animates.
    #[must_use]
    pub fn live_color(mut self, color: PaintValue<Color>) -> Self {
        self.style = self.style.with_fill(None);
        self.live_color = Some(color);
        self
    }

    /// The alignment for the subtree's text.
    #[must_use]
    pub fn text_align(mut self, text_align: TextAlign) -> Self {
        self.text_align = Some(text_align);
        self
    }
}

impl MotionBuilder for AnimatedDefaultTextStyle {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedDefaultTextStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedDefaultTextStyle")
            .field("style", &self.style)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

impl StatelessView for AnimatedDefaultTextStyle {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let text_align = self.text_align;
        let live_color = self.live_color.clone();
        let child = self.child.clone();
        AnimatedLerp::new(self.style.clone(), move |style: &TextStyle| {
            let mut styled = DefaultTextStyle::new(style.clone(), child.clone());
            if let Some(live_color) = &live_color {
                styled = styled.live_color(live_color.clone());
            }
            if let Some(text_align) = text_align {
                styled = styled.text_align(text_align);
            }
            styled
        })
        .motion(self.motion.clone())
    }
}
