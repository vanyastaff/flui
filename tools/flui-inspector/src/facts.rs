//! What a node says about itself, as a person reads it.

use std::fmt::Write as _;
use std::time::Duration;

use flui_driver::protocol::geometry::LogicalRect;
use flui_driver::protocol::inspect::{
    InspectField, InspectNode, InspectUnit, InspectValue, NonFinite,
};
use flui_driver::protocol::tree::Node;
use flui_driver::protocol::wire::CheckedState;

use crate::tree::{Pick, TreeKind};

pub(crate) mod frame;
pub(crate) mod step;

/// A node and its properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The tree the node is in.
    pub(crate) tree: TreeKind,
    /// The node.
    pub(crate) node: Pick,
    /// What it is.
    pub(crate) kind: String,
    /// Its properties, in its own order.
    pub(crate) properties: Vec<Property>,
}

/// One property of a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Property {
    /// What it is called.
    pub(crate) name: String,
    /// What it is.
    pub(crate) value: String,
    /// Whether it is what a node that was told nothing has.
    pub(crate) is_default: bool,
}

impl Property {
    pub(crate) fn new(name: &str, value: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            value: value.into(),
            is_default: false,
        }
    }
}

/// The properties of `node`, an element, a render object or a layer.
pub(crate) fn properties(node: &InspectNode) -> Vec<Property> {
    node.fields
        .iter()
        .map(|field| Property {
            is_default: field.default.as_ref() == Some(&field.value),
            ..Property::new(&field.name, value_text(field))
        })
        .collect()
}

/// What a screen reader is told of `node`.
pub(crate) fn announced(node: &Node) -> Vec<Property> {
    let texts = [
        ("name", &node.name),
        ("value", &node.value),
        ("description", &node.description),
        ("identifier", &node.identifier),
    ];
    let states = [
        ("focusable", Some(node.focusable)),
        ("focused", Some(node.focused)),
        ("disabled", Some(node.disabled)),
        ("selected", node.selected),
        ("expanded", node.expanded),
    ];
    let mut properties: Vec<Property> = texts
        .into_iter()
        .filter_map(|(name, text)| Some(Property::new(name, format!("\"{}\"", text.as_ref()?))))
        .collect();
    properties.extend(states.into_iter().filter_map(|(name, state)| {
        let state = state?;
        Some(Property {
            is_default: !state,
            ..Property::new(name, if state { "yes" } else { "no" })
        })
    }));
    if let Some(checked) = node.checked {
        let state = match checked {
            CheckedState::True => "yes",
            CheckedState::False => "no",
            CheckedState::Mixed => "partly",
        };
        properties.push(Property::new("checked", state));
    }
    if let Some(level) = node.level {
        properties.push(Property::new("level", level.to_string()));
    }
    if !node.actions.is_empty() {
        let actions: Vec<&str> = node.actions.iter().map(|action| action.name()).collect();
        properties.push(Property::new("actions", actions.join(", ")));
    }
    properties
}

/// The value of `field` with its unit.
fn value_text(field: &InspectField) -> String {
    let mut text = String::new();
    write_value(&mut text, &field.value);
    let unit = match field.unit {
        Some(InspectUnit::Seconds) => " s",
        Some(InspectUnit::Degrees) => "°",
        Some(InspectUnit::Radians) => " rad",
        Some(InspectUnit::DevicePx) => " device px",
        // A length is in logical pixels, and a fraction needs no word.
        _ => "",
    };
    text.push_str(unit);
    text
}

/// `rect` as its corner and its size.
fn rect_text(rect: &LogicalRect) -> String {
    format!(
        "{} × {} at {}, {}",
        number(rect.width),
        number(rect.height),
        number(rect.x),
        number(rect.y)
    )
}

/// `value` with two digits behind the point at most.
fn number(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

fn write_value(text: &mut String, value: &InspectValue) {
    match value {
        InspectValue::Bool(value) => text.push_str(if *value { "yes" } else { "no" }),
        InspectValue::Int(value) => push(text, value),
        InspectValue::Uint(value) => push(text, value),
        InspectValue::Float(value) => text.push_str(&number(*value)),
        InspectValue::NonFinite(value) => text.push_str(match value {
            NonFinite::PosInf => "unbounded",
            NonFinite::NegInf => "unbounded below",
            _ => "not a number",
        }),
        InspectValue::Str(value) => push(text, &format_args!("\"{value}\"")),
        InspectValue::Variant { name, .. } => text.push_str(name),
        InspectValue::Size { width, height } => {
            push(
                text,
                &format_args!("{} × {}", number(*width), number(*height)),
            );
        }
        InspectValue::Offset { dx, dy } => {
            push(text, &format_args!("{}, {}", number(*dx), number(*dy)));
        }
        InspectValue::Rect(rect) => text.push_str(&rect_text(rect)),
        InspectValue::Color {
            red,
            green,
            blue,
            alpha,
        } => {
            text.push('#');
            for channel in [red, green, blue] {
                push(text, &format_args!("{:02x}", byte(*channel)));
            }
            if *alpha < 1.0 {
                push(
                    text,
                    &format_args!(" at {}%", number(f64::from(*alpha) * 100.0)),
                );
            }
        }
        InspectValue::EdgeInsets {
            top,
            right,
            bottom,
            left,
        } => push(
            text,
            &format_args!(
                "top {}, right {}, bottom {}, left {}",
                number(*top),
                number(*right),
                number(*bottom),
                number(*left)
            ),
        ),
        InspectValue::Matrix(entries) => {
            for (at, column) in entries.as_chunks::<4>().0.iter().enumerate() {
                text.push_str(if at == 0 { "[" } else { "; " });
                let column: Vec<String> = column.iter().map(|entry| number(*entry)).collect();
                text.push_str(&column.join(" "));
            }
            text.push(']');
        }
        InspectValue::Duration { nanos } => {
            push(text, &format_args!("{:?}", Duration::from_nanos(*nanos)));
        }
        InspectValue::Link { node } => push(text, node),
        InspectValue::Debug(value) => text.push_str(value),
        InspectValue::None => text.push_str("none"),
        InspectValue::Seq(items) => {
            text.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    text.push_str(", ");
                }
                write_value(text, item);
            }
            text.push(']');
        }
        _ => text.push('?'),
    }
}

fn push(text: &mut String, value: &impl std::fmt::Display) {
    write!(text, "{value}").expect("BUG: writing to a String cannot fail");
}

/// A colour channel of 0 to 1 as 0 to 255.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is held between 0 and 255 first"
)]
fn byte(channel: f32) -> u8 {
    (channel * 255.0).round().clamp(0.0, 255.0) as u8
}
