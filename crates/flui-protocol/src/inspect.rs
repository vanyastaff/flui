//! The owned snapshot of an inspected tree, as it travels (ADR-0242 §5, ADR-0238).
//!
//! The framework describes its element, render and layer trees through
//! `flui_foundation::inspect`; a snapshot of one is an [`InspectReading`] here: its
//! [`InspectNode`]s in [`Preorder`], every field typed ([`InspectValue`]) and carrying its
//! detail [`InspectLevel`] and [`InspectUnit`]. Nodes and the links between them are named by
//! [`InspectHandle`]s.

use std::fmt;
use std::str::FromStr;

use crate::geometry::LogicalRect;
use crate::tree::{ParseHandleError, Preorder};
use crate::version::canonical_decimal;

/// A node of an inspected tree, as its tree names it: `v3.2` an element, `r12` a render object,
/// `s7` a semantics node, `l7:4.2` a layer.
///
/// The letter is the tree's, and the number is the node's slot in it, with `.N` for a generation
/// past the first, so a slot used again never reads as the node it held before. A layer stands
/// behind its scene: `l7:4.2` is a boundary of scene 7, which keeps that name while it stays in the
/// scene, and `l7:4.2:3` is entry 3 of what it paints.
///
/// The app mints it, and a client hands back what it read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InspectHandle(Box<str>);

impl InspectHandle {
    /// The handle as it is written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name of the render object at `slot`, the `generation`th that stood there.
    pub(crate) fn render_object(slot: u32, generation: u32) -> Self {
        Self(if generation > 1 {
            format!("r{slot}.{generation}").into()
        } else {
            format!("r{slot}").into()
        })
    }
}

impl fmt::Display for InspectHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

/// Whether `text` is a slot, with its generation where that is past the first: `12`, `12.4`.
fn is_slot(text: &str) -> bool {
    let (slot, generation) = match text.split_once('.') {
        Some((slot, generation)) => (slot, Some(generation)),
        None => (text, None),
    };
    // A first generation is not written: spelled out, it would be a second name of the node.
    canonical_decimal::<u32>(slot).is_some()
        && generation.is_none_or(|text| canonical_decimal::<u32>(text).is_some_and(|it| it > 1))
}

impl FromStr for InspectHandle {
    type Err = ParseHandleError;

    /// Only the spelling a tree writes, so a node has one name.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_one = match text.split_at_checked(1) {
            Some(("v" | "r" | "s", slot)) => is_slot(slot),
            Some(("l", layer)) => {
                let mut parts = layer.split(':');
                let scene = parts.next().and_then(canonical_decimal::<u64>);
                let boundary = parts.next().is_some_and(is_slot);
                let entry = parts.next().map(canonical_decimal::<u32>);
                scene.is_some_and(|scene| scene > 0)
                    && boundary
                    && entry.is_none_or(|entry| entry.is_some())
                    && parts.next().is_none()
            }
            _ => false,
        };
        if is_one {
            Ok(Self(text.into()))
        } else {
            Err(ParseHandleError::new(
                text,
                "a node of an inspected tree, such as `v3.2`, `r12` or `l7:4.2:3`",
            ))
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for InspectHandle {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for InspectHandle {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for InspectHandle {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "InspectHandle".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^([vrs](0|[1-9][0-9]*)(\\.([2-9]|[1-9][0-9]+))?|l[1-9][0-9]*:(0|[1-9][0-9]*)(\\.([2-9]|[1-9][0-9]+))?(:(0|[1-9][0-9]*))?)$"
        })
    }
}

vocabulary! {
    /// How much detail a field is.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum InspectLevel {
        /// Shown everywhere.
        #[default]
        Summary => "summary",
        /// Shown when detail is asked for.
        Detail => "detail",
        /// Shown only when debugging the framework itself.
        Debug => "debug",
    }
}

vocabulary! {
    /// What a number measures.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum InspectUnit {
        /// Logical pixels.
        LogicalPx => "logical_px",
        /// Device pixels.
        DevicePx => "device_px",
        /// Seconds.
        Seconds => "seconds",
        /// Degrees.
        Degrees => "degrees",
        /// Radians.
        Radians => "radians",
        /// A fraction, `0.0..=1.0`.
        Fraction => "fraction",
    }
}

vocabulary! {
    /// A float JSON cannot write as a number.
    ///
    /// `Float` carries every finite value as a JSON number. Infinity is how a bound says
    /// "unbounded" (an unconstrained maximum) and NaN is nearly always a bug, so neither is left
    /// out or written as `null`: they travel as `{"type": "non_finite", "value": "pos_inf"}`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum NonFinite {
        /// Positive infinity.
        PosInf => "pos_inf",
        /// Negative infinity.
        NegInf => "neg_inf",
        /// Not a number.
        NaN => "nan",
    }
}

impl NonFinite {
    /// The kind of `value`, or `None` for a finite one.
    #[must_use]
    pub fn of(value: f64) -> Option<Self> {
        if value.is_nan() {
            Some(Self::NaN)
        } else if value == f64::INFINITY {
            Some(Self::PosInf)
        } else if value == f64::NEG_INFINITY {
            Some(Self::NegInf)
        } else {
            None
        }
    }

    /// The float this kind stands for.
    #[must_use]
    pub const fn value(self) -> f64 {
        match self {
            Self::PosInf => f64::INFINITY,
            Self::NegInf => f64::NEG_INFINITY,
            Self::NaN => f64::NAN,
        }
    }
}

/// One field's value: `{"type": "size", "value": {"width": 360, "height": 48}}`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", content = "value", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum InspectValue {
    /// A flag.
    Bool(bool),
    /// A signed integer.
    Int(i64),
    /// An unsigned integer.
    Uint(u64),
    /// A finite float.
    Float(f64),
    /// A float that is infinite or not a number: no bound, or a bug worth seeing.
    NonFinite(NonFinite),
    /// Text.
    Str(String),
    /// A fieldless enum variant.
    Variant {
        /// The enum's name.
        ty: String,
        /// The variant's name.
        name: String,
    },
    /// A logical size.
    Size {
        /// Width.
        width: f64,
        /// Height.
        height: f64,
    },
    /// A logical offset.
    Offset {
        /// Horizontal.
        dx: f64,
        /// Vertical.
        dy: f64,
    },
    /// A logical rectangle.
    Rect(LogicalRect),
    /// A colour: straight-alpha sRGB-encoded channels, alpha in `0.0..=1.0` and the colour
    /// channels finite, outside `0.0..=1.0` for a colour wider than sRGB.
    Color {
        /// Red.
        red: f32,
        /// Green.
        green: f32,
        /// Blue.
        blue: f32,
        /// Alpha.
        alpha: f32,
    },
    /// Insets on the four edges.
    EdgeInsets {
        /// Top.
        top: f64,
        /// Right.
        right: f64,
        /// Bottom.
        bottom: f64,
        /// Left.
        left: f64,
    },
    /// A transform's 16 entries, column by column.
    Matrix([f64; 16]),
    /// A span of time.
    Duration {
        /// Nanoseconds.
        nanos: u64,
    },
    /// Another tree's node.
    Link {
        /// The node.
        node: InspectHandle,
    },
    /// A value the framework could only describe by its `Debug` text: untyped.
    Debug(String),
    /// No value.
    None,
    /// A sequence field's items.
    Seq(Vec<InspectValue>),
}

/// One field of a node.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InspectField {
    /// The field's name.
    pub name: String,
    /// Its value.
    pub value: InspectValue,
    /// How much detail it is; left out at `summary`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub level: InspectLevel,
    /// What it measures.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub unit: Option<InspectUnit>,
    /// The value at which it says nothing notable.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub default: Option<InspectValue>,
}

impl InspectField {
    /// A summary field with no unit and no default.
    #[must_use]
    pub fn new(name: impl Into<String>, value: InspectValue) -> Self {
        Self {
            name: name.into(),
            value,
            level: InspectLevel::Summary,
            unit: None,
            default: None,
        }
    }
}

/// Where a window shows a render object: in the window's logical coordinates, under every
/// transform, clip and opacity between the object and the window.
///
/// What is laid out where and in which order is the last frame's. An opacity or a transform that
/// changed since is already the new one, and a motion the compositor plays by itself reads as it
/// comes to rest.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InspectShown {
    /// Its box: the upright rectangle round it, where it is drawn turned.
    pub rect: LogicalRect,
    /// The part of the box inside the window and the clip of everything above it; absent when it
    /// covers no area, since all of the box is cut away or the box has none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub visible: Option<LogicalRect>,
    /// How opaque it is drawn, from 0 to 1, with everything above it; absent for 1.
    #[cfg_attr(
        feature = "serde",
        serde(default = "opaque", skip_serializing_if = "is_opaque")
    )]
    pub opacity: f64,
    /// Its place in the order the window is painted in. What is painted later lies over it.
    pub order: u32,
}

#[cfg(feature = "serde")]
const fn opaque() -> f64 {
    1.0
}

#[cfg(feature = "serde")]
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde hands the field by reference; a 32-bit target finds no fault in that"
)]
#[expect(clippy::float_cmp, reason = "only the exact 1 is left out")]
const fn is_opaque(opacity: &f64) -> bool {
    *opacity == 1.0
}

impl InspectShown {
    /// A box at `rect`, painted at place `order`, wholly visible and opaque.
    #[must_use]
    pub const fn new(rect: LogicalRect, order: u32) -> Self {
        Self {
            rect,
            visible: Some(rect),
            opacity: 1.0,
            order,
        }
    }
}

/// One node of an inspected tree.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InspectNode {
    /// The node: `r12`.
    pub id: InspectHandle,
    /// Its kind: `RenderPadding`.
    pub kind: String,
    /// Its kind's type arguments, for a generic kind.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub kind_args: Vec<String>,
    /// The tree's facts, then the object's own fields.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub fields: Vec<InspectField>,
    /// Its committed bounds in its parent's logical coordinates.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub rect: Option<LogicalRect>,
    /// Where the window shows it. Only a render object has one, and only while the window's last
    /// frame drew it: not one that is offstage, covered by an opaque page or left out by a list.
    /// What changed since that frame has none until the next one, neither it nor what is below it,
    /// where it waits to be laid out again or no longer paints. No node has one while the window
    /// has no complete frame, or when a render object panics as it is asked where it is drawn.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub shown: Option<InspectShown>,
    /// Its counterparts in the other trees: an element names its render object, and a render object
    /// its semantics node.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub links: Vec<InspectHandle>,
    /// Children left out by a depth or node limit.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub omitted_children: u32,
    /// How many of its fields are [`InspectValue::Debug`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub debug_fields: u32,
}

impl InspectNode {
    /// A node with no fields, bounds or links.
    #[must_use]
    pub fn new(id: InspectHandle, kind: impl Into<String>) -> Self {
        Self {
            id,
            kind: kind.into(),
            kind_args: Vec::new(),
            fields: Vec::new(),
            rect: None,
            shown: None,
            links: Vec::new(),
            omitted_children: 0,
            debug_fields: 0,
        }
    }
}

/// `inspect.widget_tree`, `inspect.render_tree` and `inspect.layer_tree`: a snapshot of one of a window's
/// trees, or of a subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InspectParams {
    /// The window.
    pub window: crate::tree::WindowId,
    /// Under this node instead of from the tree's root.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub root: Option<InspectHandle>,
    /// Levels below the root to read.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_depth: Option<u32>,
    /// Nodes to report at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_nodes: Option<u32>,
    /// The most detailed fields to include.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub level: InspectLevel,
}

impl InspectParams {
    /// The whole tree of `window`, summary fields only.
    #[must_use]
    pub fn new(window: crate::tree::WindowId) -> Self {
        Self {
            window,
            root: None,
            max_depth: None,
            max_nodes: None,
            level: InspectLevel::Summary,
        }
    }
}

/// What an inspection answers.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InspectReading {
    /// The nodes read: the one the reading starts at, and what is below it. None for a tree that is
    /// empty.
    pub nodes: Preorder<InspectNode>,
    /// Whether the depth or node budget left anything out; each cut node counts its
    /// `omitted_children`.
    pub truncated: bool,
    /// The window's last frame that is in what was read, by its number in `window.frame`: once a
    /// later one is told, a new reading may differ. Of a layer tree it is the frame that shows the
    /// layers, which the reading itself asked the window for.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle has the one spelling its tree writes, and holds no `@`, behind which a front end
    /// writes the run of the app.
    #[test]
    fn a_node_has_one_name() {
        for written in ["v0", "v3.2", "r12", "s7", "l7:4", "l7:4.2", "l7:0.2:0"] {
            let read = written.parse::<InspectHandle>();
            assert_eq!(
                read.map(|handle| handle.to_string()),
                Ok(written.to_owned())
            );
        }
        for refused in [
            "",
            "v",
            "12",
            "e12",
            "v012",
            "v3.1",
            "v3.0",
            "v3.02",
            "v3.",
            "v3:1",
            "v-1",
            " v3",
            "v3 ",
            "l4",
            "l4.2",
            "l0:4",
            "l7:",
            "l7:4:",
            "l7:4:3:2",
            "l7:4.2:03",
            "l4.2:3@7",
            "r12@7",
            "é12",
            "r99999999999",
        ] {
            assert!(refused.parse::<InspectHandle>().is_err(), "`{refused}`");
        }
    }
}
