//! Text values the layers below the text engine share: the direction text
//! flows in, the sizes an author asks for, and the edit between two versions of a text.

mod direction;
mod edit;
mod sizing;

pub use direction::TextDirection;
pub use edit::TextEdit;
pub use sizing::{TextScaleProfile, TextSize, TextSizeError, TextSizeRequest, TextSizingIntent};
