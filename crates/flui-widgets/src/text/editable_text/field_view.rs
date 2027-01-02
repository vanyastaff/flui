//! The field's interior view: the render view wrapping `RenderEditable`, the field's
//! appearance as one value, and its assembly.

#[cfg(doc)]
use super::{EditableText, PlatformSelection};
use std::{cell::RefCell, ops::Range, rc::Rc};

use flui_foundation::{TextDirection, ValueKey};
use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::PressProbe;
use flui_objects::{AnchoredText, FieldLines, RenderEditable, TextLeader};
use flui_painting::text_boundaries::grapheme_floor;
use flui_painting::{
    styling::Color,
    typography::{TextAlign, TextPosition, TextStyle},
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::view::ScrollPosition;
use flui_view::prelude::*;
use flui_view::{BoxedView, RenderView, impl_render_view};
use smallvec::SmallVec;

use super::FieldHandles;
use super::field_semantics::{FieldSemantics, FieldSemanticsActions};
use super::obscuring::obscure;
use crate::interaction::focus_reveal::{FocusRevealScope, SharedRevealTarget};
use crate::semantics::Semantics;
use crate::text::SelectionContainer;
use crate::text::controller::TextEditingController;
use crate::text::editing_text::{EditingSnapshot, EditingText, PlaceholderId, TakesEdits};
use crate::text::selection_area::{HandleEnds, handle_leaders};
use crate::text::selection_style::SelectionStyle;
use crate::text::spelling::FieldSpelling;
use crate::{AbsorbPointer, ExcludeFocus};

#[derive(Clone, Debug)]
pub(super) struct EditableTextRenderView {
    /// Text alone: the element keeps the view until the next one, and a content held here would
    /// outlive the value that let it go and be dropped in the element's update.
    pub(super) text: EditingSnapshot,
    /// The byte offset of each placeholder's character in `text`.
    pub(super) placeholders: Vec<usize>,
    /// The child of each placeholder, in their order.
    pub(super) children: Vec<BoxedView>,
    pub(super) text_sizing: Option<flui_painting::TextSizing>,
    pub(super) font_weight_adjustment: i32,
    pub(super) caret: TextPosition,
    pub(super) lines: FieldLines,
    /// Where the text is scrolled to.
    pub(super) scroll: ScrollPosition,
    /// Whether the field takes input, and so keeps its caret in view.
    pub(super) reveals_caret: bool,
    pub(super) show_caret: bool,
    /// The IME composing region to underline, gated on `enabled &&
    /// has_primary_focus()` by [`build_field_view`]. There is no `readOnly`
    /// field, so `enabled` stands in for it (see [`EditableText::enabled`]'s
    /// doc).
    pub(super) composing_range: Option<Range<usize>>,
    /// The misspelled words, in the order of the text; none in an obscured field.
    pub(super) misspelled: Rc<[Range<usize>]>,
    /// The selected byte range, in the SAME space as `text` — masked when the
    /// field is obscured, because [`build_field_view`] masks before this point
    /// and the render object never sees the source characters.
    pub(super) selection: Option<Range<usize>>,
    pub(super) caret_height: Option<f64>,
    pub(super) caret_color: Color,
    pub(super) selection_color: Color,
    pub(super) text_style: TextStyle,
    pub(super) text_align: TextAlign,
    /// The links shown touch handles follow the start (or the caret) and
    /// the end under.
    pub(super) handle_links: HandleEnds,
    /// The places the field anchors, in the same space as `text`.
    pub(super) anchored: Vec<TextLeader>,
    /// Where the field's store finds the probe of the window's pointer
    /// targets: set from the render-object context on every build and
    /// update, so it follows the UI runtime the field is mounted in.
    pub(super) press_probe: Rc<RefCell<Option<PressProbe>>>,
}

/// What `build_field_view` mounts the editable under: the inner anchor that
/// publishes its `RenderId`, the cell its render view hands the press probe
/// to, and what the text is scrolled by.
pub(super) struct FieldMount {
    pub(super) inner_anchor: flui_objects::SubtreeAnchor,
    pub(super) press_probe: Rc<RefCell<Option<PressProbe>>>,
    pub(super) lines: FieldLines,
    pub(super) scroll: ScrollPosition,
    /// The places the field anchors, in bytes of the controller's text.
    pub(super) anchored: Vec<TextLeader>,
    /// Shows a chip that takes the focus.
    pub(super) chip_reveal: SharedRevealTarget,
    /// Whether a field that takes input scrolls to its caret.
    pub(super) reveals_caret: bool,
    pub(super) spelling: Rc<FieldSpelling>,
}

impl EditableTextRenderView {
    pub(super) fn build_render_object(&self, direction: TextDirection) -> RenderEditable {
        let style = self.text_style.clone();
        let mut editable = RenderEditable::new_shared(self.text.shared_text(), style, direction)
            .with_placeholders(&self.placeholders)
            .with_text_align(self.text_align)
            .with_text_sizing(self.text_sizing.clone())
            .with_font_weight_adjustment(self.font_weight_adjustment)
            .with_caret_byte_offset(self.caret.offset)
            .with_caret_affinity(self.caret.affinity)
            .with_lines(self.lines, Some(self.scroll.clone()))
            .with_reveals_caret(self.reveals_caret)
            .with_show_caret(self.show_caret)
            .with_caret_width(2.0)
            .with_caret_height(self.caret_height)
            .with_caret_color(self.caret_color)
            .with_selection(self.selection.clone())
            .with_selection_color(self.selection_color)
            .with_composing_range(self.composing_range.clone());
        let _ = editable.set_misspelled(Rc::clone(&self.misspelled));
        let _ = editable.set_leaders(&self.leaders());
        editable
    }

    /// The caret under the start's link while the selection is collapsed, else both its ends; then
    /// the anchored places.
    fn leaders(&self) -> SmallVec<[TextLeader; 2]> {
        let mut leaders = match &self.selection {
            Some(range) if !range.is_empty() => handle_leaders(range, self.handle_links),
            _ => self
                .handle_links
                .0
                .map(|link| TextLeader::new(link, AnchoredText::Caret(self.caret)))
                .into_iter()
                .collect(),
        };
        leaders.extend(self.anchored.iter().cloned());
        leaders
    }
}

impl RenderView for EditableTextRenderView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderEditable;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        *self.press_probe.borrow_mut() = ctx.press_probe();
        // The ambient reading direction is the line's base direction, as it
        // is for `Text` without one; a dependency, so a flip relays out.
        let (direction, language) = crate::Directionality::reading_of_render_object(ctx);
        let mut editable = self.build_render_object(direction);
        let _ = editable.set_language(language);
        editable
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        *self.press_probe.borrow_mut() = ctx.press_probe();
        let mut impact = render_object.set_shared_text(
            self.text.shared_text(),
            &self.placeholders,
            &self.text_style,
        );
        let (direction, language) = crate::Directionality::reading_of_render_object(ctx);
        impact |= render_object.set_text_direction(direction);
        impact |= render_object.set_language(language);
        impact |= render_object.set_text_align(self.text_align);
        impact |= render_object.set_text_sizing(self.text_sizing.clone());
        impact |= render_object.set_font_weight_adjustment(self.font_weight_adjustment);
        impact |= render_object.set_caret_byte_offset(self.caret.offset);
        impact |= render_object.set_caret_affinity(self.caret.affinity);
        impact |= render_object.set_lines(self.lines, Some(self.scroll.clone()));
        impact |= render_object.set_reveals_caret(self.reveals_caret);
        impact |= render_object.set_show_caret(self.show_caret);
        impact |= render_object.set_caret_size(2.0, self.caret_height);
        impact |= render_object.set_caret_color(self.caret_color);
        impact |= render_object.set_selection(self.selection.clone());
        impact |= render_object.set_selection_color(self.selection_color);
        impact |= render_object.set_composing_range(self.composing_range.clone());
        impact |= render_object.set_misspelled(Rc::clone(&self.misspelled));
        impact |= render_object.set_leaders(&self.leaders());
        impact
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.iter().for_each(visitor);
    }
}

impl_render_view!(EditableTextRenderView);

/// The child of one placeholder in a field, known by the placeholder's id: another chip that goes
/// before it, or an undo that brings it back in time, leaves it its state.
///
/// It is a node of its own under the field's, also where an ancestor merges the field into one node,
/// so neither its label nor its actions are the field's. A text in it joins no selection area around
/// the field: the field owns the selection of its text, and the text beside the chip would be left
/// out of the area's copy. In a disabled field it takes no pointer, no focus and no action of
/// assistive technology, as nothing of the field does, and keeps its state.
#[derive(Clone, StatelessView)]
struct PlaceholderChild {
    #[view(key)]
    key: ValueKey<PlaceholderId>,
    /// Whether the field is enabled.
    enabled: bool,
    reveal: SharedRevealTarget,
    child: BoxedView,
}

impl StatelessView for PlaceholderChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let child = ExcludeFocus::new(self.child.clone()).excluding(!self.enabled);
        let child = FocusRevealScope::new(Rc::clone(&self.reveal), child);
        SelectionContainer::disabled(
            Semantics::new()
                .merge_boundary(true)
                .child(AbsorbPointer::new().absorbing(!self.enabled).child(child)),
        )
    }
}

/// Everything about how the field looks, as one value: caret size and colour,
/// text style and sizing, selection style, the obscuring pair and the
/// field's semantics.
#[derive(Clone, Debug)]
pub(super) struct FieldAppearance {
    pub(super) text_sizing: Option<flui_painting::TextSizing>,
    pub(super) font_weight_adjustment: i32,
    pub(super) caret_height: Option<f64>,
    pub(super) caret_color: Color,
    pub(super) selection_style: SelectionStyle,
    pub(super) text_style: Option<TextStyle>,
    pub(super) text_align: TextAlign,
    /// The field takes no edit: no caret, and no value from assistive
    /// technology.
    pub(super) read_only: bool,
    /// Paint each source character as [`Self::obscuring_character`].
    pub(super) obscure_text: bool,
    pub(super) obscuring_character: char,
    pub(super) semantics: FieldSemantics,
    /// The platform draws the focused field's caret, selection highlight and
    /// menu ([`PlatformSelection`]).
    pub(super) platform_selection: bool,
}

/// Assemble the visual render view for the text field interior.
///
/// Wraps `EditableTextRenderView` directly in `inner_anchor` (the inner
/// anchor, ADR-0030): a second, inner `SubtreeAnchor` whose only job is to publish
/// exactly the editable's own `RenderId`, so the IME cursor-area loop's
/// `transform_to` starts right at the editable — not at the outer `anchor`
/// wrapping this whole field (which also spans the `AnimatedBuilder` between
/// the two, zero-offset by convention only).
pub(super) fn build_field_view(
    controller: &TextEditingController,
    focus_node: &Rc<FocusNode>,
    enabled: bool,
    appearance: &FieldAppearance,
    mount: FieldMount,
    actions: &FieldSemanticsActions,
    handles: &FieldHandles,
) -> BoxedView {
    // `enabled` is defensive here: `did_update_view` already unfocuses a
    // field that becomes disabled while focused, so `has_primary_focus`
    // should already be `false` by the time this runs.
    let focused = enabled && focus_node.has_primary_focus();
    // The platform draws the focused field's caret, selection highlight and
    // menu over it; the field keeps its text and composing underline.
    let platform_draws = focused && appearance.platform_selection;
    // The masking happens HERE, at the one point the controller's text becomes
    // the render view's, so nothing below ever receives the real characters.
    // The masking happens HERE, so every offset below is in MASKED space and
    // the render object never receives the real characters — the selection
    // included. Mapping it here, beside the caret it has to stay consistent
    // with, is what keeps the two from being masked in different places.
    let source = controller.value();
    let source_selection = controller.selection();
    let mut anchored = mount.anchored;
    let (text, caret, selection) = if appearance.obscure_text {
        // Caret, both selection ends and the anchored places mapped in the one walk the mask
        // needs anyway, and by the one rule (see `obscure`).
        let mut offsets: SmallVec<[usize; 8]> = smallvec::smallvec![
            controller.caret_byte_offset(),
            source_selection.start,
            source_selection.end,
        ];
        for leader in &anchored {
            let _ = leader.place.map_offsets(|offset| {
                offsets.push(grapheme_floor(source.as_str(), offset));
                offset
            });
        }
        let masked = obscure(
            source.as_str(),
            &mut offsets,
            appearance.obscuring_character,
        );
        let mut mapped = offsets.into_iter();
        let mut next = || {
            mapped
                .next()
                .expect("BUG: `obscure` maps each offset it is given")
        };
        let (caret, start, end) = (next(), next(), next());
        for leader in &mut anchored {
            leader.place = leader.place.map_offsets(|_| next());
        }
        (
            EditingText::from(masked).into(),
            TextPosition::downstream(caret),
            start..end,
        )
    } else {
        (source, controller.caret_position(), source_selection)
    };
    // A collapsed selection is the caret's business, and the render object
    // skips it anyway — `None` says so at the seam rather than relying on it.
    let selection = (!selection.is_empty() && !platform_draws).then_some(selection);
    let show_caret =
        focused && !appearance.read_only && !controller.caret_hidden_by_ime() && !platform_draws;
    // An unfocused field keeps no underline for text it no longer owns input for. An obscured one
    // has none at all: its extent would say how many characters are being composed, and the range
    // counts the source's bytes, not the mask's.
    let composing_range = (focused && !appearance.obscure_text)
        .then(|| controller.composing_range())
        .flatten();
    // Everything above is read from one state of the controller: a content's `build` is
    // application code and may edit it, which builds the field again. A masked text holds no
    // placeholder, so an obscured field asks no content.
    let takes_edits = TakesEdits {
        enabled: Rc::clone(&actions.enabled),
        read_only: Rc::clone(&actions.read_only),
    };
    let placeholders = text.placeholders();
    let children = placeholders
        .map(|placeholder| {
            let child = PlaceholderChild {
                key: ValueKey::new(placeholder.id()),
                enabled,
                reveal: Rc::clone(&mount.chip_reveal),
                child: placeholder.build(controller, &takes_edits),
            };
            child.boxed()
        })
        .collect();
    // The field's node for assistive technology (text field, obscured, value),
    // outside the inner anchor so the IME loop still finds the editable as that anchor's first child. The
    // value is the text the render object shows — the mask when obscured.
    // The node is no semantics boundary, as Flutter's `RenderEditable` is none
    // for an editable field (flutter/flutter@3.50.1
    // packages/flutter/lib/src/rendering/editable.dart:1323-1338 makes one
    // only for read-only text whose spans have recognizers, which FLUI
    // publishes as runs, ADR-0204): a `Semantics` that annotates the field
    // from above (a label, a hint) absorbs it, so the field and its name are
    // one node. An ancestor whose own states or actions conflict with the
    // field's (an annotated `Focus`) is refused and keeps a node of its own,
    // as Flutter's `isCompatibleWith` refuses it.
    let mut semantics = Semantics::new()
        .role(if appearance.obscure_text {
            flui_semantics::SemanticsRole::PasswordInput
        } else if mount.lines.is_one() {
            flui_semantics::SemanticsRole::TextInput
        } else {
            flui_semantics::SemanticsRole::MultilineTextInput
        })
        .enabled(enabled)
        .stands_for(focus_node)
        .focused(focused)
        .invalid(flui_semantics::Invalid::from_bool(
            appearance.semantics.invalid,
        ))
        .required(appearance.semantics.required)
        .identifier_if(appearance.semantics.identifier.as_ref())
        .shared_value(text.shared_text());
    if appearance.read_only {
        semantics = semantics.read_only(true);
    }
    if let Some(label) = &appearance.semantics.label {
        semantics = semantics.label(label.as_str());
    }
    if let Some(placeholder) = &appearance.semantics.placeholder {
        semantics = semantics.placeholder(placeholder.as_str());
    }
    if let Some(hint) = &appearance.semantics.hint {
        semantics = semantics.hint(hint.as_str());
    }
    if enabled && !appearance.read_only {
        let edit = actions.clone();
        semantics = semantics.on_set_value(move |ctx, text| edit.set_text(ctx, text));
        let replace = actions.clone();
        semantics = semantics
            .on_replace_selected_text(move |ctx, text| replace.replace_selected_text(ctx, text));
    }
    if enabled {
        let obscuring = appearance
            .obscure_text
            .then_some(appearance.obscuring_character);
        let select = actions.clone();
        semantics = semantics.on_set_text_selection(move |ctx, selection| {
            select.set_selection(ctx, selection, obscuring);
        });
        // Focus eligibility is independent of the enabled document's value
        // mutability. A queued focus request rechecks eligibility at delivery.
        if focus_node.can_request_focus() {
            let focus = actions.clone();
            semantics = semantics.on_focus(move |ctx| focus.focus(ctx));
        }
        if !platform_draws {
            let focus = actions.clone();
            semantics = crate::text::show_menu_action(semantics, handles.menu(), move |ctx| {
                focus.focus(ctx);
            });
        }
    }
    let field = crate::__private::AnchoredBox::new(
        mount.inner_anchor,
        EditableTextRenderView {
            text: text.text_alone(),
            placeholders: text.placeholders().map(|held| held.offset()).collect(),
            children,
            text_sizing: appearance.text_sizing.clone(),
            font_weight_adjustment: appearance.font_weight_adjustment,
            caret,
            lines: mount.lines,
            scroll: mount.scroll,
            reveals_caret: focused && mount.reveals_caret,
            show_caret,
            composing_range,
            misspelled: mount.spelling.shown(focused),
            selection,
            caret_height: appearance.caret_height,
            caret_color: appearance.caret_color,
            // A blur keeps the selection and dims it, as in a `SelectionArea`.
            selection_color: if focused {
                appearance.selection_style.active
            } else {
                appearance.selection_style.inactive
            },
            text_style: appearance.text_style.clone().unwrap_or_default(),
            text_align: appearance.text_align,
            handle_links: handles.published_links(),
            anchored,
            press_probe: mount.press_probe,
        },
    );
    semantics.child(field).boxed()
}

// The key handler, the obscuring mask and the render-view assembly, tested
// without a mounted tree. The mounted suite lives in
// `crates/flui-widgets/tests/editable_text.rs`.
