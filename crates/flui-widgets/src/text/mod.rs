//! Text widgets: display and editing over `flui-objects`' `RenderParagraph`
//! and `RenderEditable`.

mod anchor;
mod animated_default_text_style;
mod default_text_breaks;
mod default_text_limits;
mod default_text_style;
mod edit_history;
mod editing_text;
mod inline_content;
mod linked_text;
mod placeholder_press;
mod primary_selection;
mod replaced;
mod rich_text;
pub(crate) mod selection_area;
mod selection_menu;
mod selection_style;
mod spelling;
mod text;
mod text_cut;

mod controller;
mod editable_text;
mod text_field;
mod text_store;

pub use anchor::{
    TextAnchor, TextAnchorGeometry, TextAnchorObserver, TextAnchorObserverState, TextFollower,
};
pub use animated_default_text_style::AnimatedDefaultTextStyle;
pub use controller::TextEditingController;
pub use default_text_breaks::DefaultTextBreaks;
pub(crate) use default_text_breaks::TextBreaks;
pub use default_text_limits::DefaultTextLimits;
pub(crate) use default_text_style::AmbientText;
pub use default_text_style::DefaultTextStyle;
pub use editable_text::{
    CaretHandle, EditableText, EditableTextState, LongPressSelection, SubmitCallback,
};
pub use editing_text::{
    EditRangeError, EditingPlaceholder, EditingSegment, EditingSnapshot, EditingText,
    InsertPlaceholderError, PlaceholderContent, PlaceholderHandle, PlaceholderId,
};
pub use flui_layer::{LeaderPart, LeaderParts};
pub use flui_objects::{AnchoredText, FieldLines};
pub use inline_content::{InlineContent, InlineContentBuilder};
pub use linked_text::LinkedText;
pub use rich_text::RichText;
pub use selection_area::{
    DotHandles, HandleInfo, HandleSide, SelectError, SelectedText, SelectionArea, SelectionChange,
    SelectionChangeCause, SelectionContainer, SelectionController, SelectionHandles,
    SelectionInput,
};
pub use selection_menu::{
    DefaultSelectionControls, MagnifierInfo, PlainMagnifier, PopupOrigin, SelectionMagnifier,
    SelectionMenu, SelectionMenuPolicy, SelectionPopup, ToolbarItems, ToolbarItemsController,
    ToolbarItemsState, ToolbarPageStep, ToolbarPages, ToolbarPagesState, ToolbarPlacement,
    ToolbarPlacementWatch, ToolbarSide, ToolbarUnfold, ToolbarUnfoldState,
};
pub(crate) use selection_menu::{
    MagnifierChoice, MenuHost, MenuOpening, MenuSettings, ShowSelectionMenu, ToolbarAnchors,
    editing_commands, magnifier, reading_commands, show_menu_action, toolbar,
};
pub use selection_style::{DefaultSelectionStyle, SelectionStyle};
pub use text::Text;
pub use text_cut::TextCut;
pub use text_field::{RawTextField, RawTextFieldState};
