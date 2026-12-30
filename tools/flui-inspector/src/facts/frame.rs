//! What a frame says about itself, as a person reads it: what it took, and what led to it.

use flui_driver::protocol::events::FrameWork;
use flui_driver::protocol::input::JournalEntry;
use flui_driver::protocol::trail::TrailEntry;

use super::{Property, number};
use crate::subject::Code;
use crate::timeline::{Frame, GestureTurn, Turn, raster_work_us};

/// `frame` in one line.
pub(crate) fn summary(frame: &Frame) -> String {
    let took = match frame.work {
        None => "the app does not say what it took".to_owned(),
        Some(work) => match late_by(work) {
            None => ms(work.took_us),
            Some(over_us) => format!("{}, {} late", ms(work.took_us), ms(over_us)),
        },
    };
    let raster = match frame.raster {
        Some(raster) if frame.is_late_in_raster() => {
            format!(", raster {}, late", ms(raster_work_us(raster)))
        }
        Some(raster) => format!(", raster {}", ms(raster_work_us(raster))),
        None => String::new(),
    };
    let shown = if frame.presented { "" } else { ", not shown" };
    format!("Frame {}: {took}{raster}{shown}", frame.number)
}

/// What the parts of `work` took.
pub(crate) fn time(work: FrameWork) -> Vec<Property> {
    let mut parts = vec![
        Property::new("build", ms(work.build_us)),
        Property::new("layout", ms(work.layout_us)),
        Property::new("paint", ms(work.paint_us)),
        Property::new("the rest", ms(rest_us(work))),
        Property::new("whole frame", ms(work.took_us)),
    ];
    parts.push(match work.period_us {
        Some(period) => Property::new("time for it", ms(period)),
        None => Property::new("time for it", "not known: the display tells no rate"),
    });
    parts
}

/// What `work` took beside its three phases.
pub(crate) fn rest_us(work: FrameWork) -> u64 {
    [work.build_us, work.layout_us, work.paint_us]
        .into_iter()
        .fold(work.took_us, u64::saturating_sub)
}

/// What `frame`'s raster took, the steps it ran in their order, and what the GPU took of it.
pub(crate) fn raster(frame: &Frame) -> Vec<Property> {
    let mut parts = Vec::new();
    if let Some(raster) = frame.raster {
        parts.push(Property::new("work", ms(raster_work_us(raster))));
        let steps = raster.steps.named().into_iter();
        parts.extend(steps.filter_map(|(name, us)| Some(Property::new(name, ms(us?)))));
        parts.push(Property::new("waited for its thread", ms(raster.waited_us)));
        if raster.built_pipelines() {
            let built = format!("{}, each compiles a shader", raster.pipelines_built);
            parts.push(Property::new("pipelines built", built));
        }
    }
    if let Some(gpu_us) = frame.gpu_us {
        parts.push(Property::new("on the GPU", ms(gpu_us)));
    }
    parts
}

/// What the app held after `frame`.
pub(crate) fn memory(frame: &Frame) -> Vec<Property> {
    let heap = frame
        .heap_bytes
        .map(|held| Property::new("heap", bytes(held)));
    let gpu = frame.raster.and_then(|raster| raster.gpu_memory_bytes);
    let gpu = gpu.map(|held| Property::new("engine, on the GPU", bytes(held)));
    heap.into_iter().chain(gpu).collect()
}

/// `count` bytes in the unit a person reads them in.
pub(crate) fn bytes(count: u64) -> String {
    const KIB: u64 = 1 << 10;
    const MIB: u64 = 1 << 20;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a person reads one digit behind the point"
    )]
    let of = |unit: u64| count as f64 / unit as f64;
    if count >= MIB {
        format!("{:.1} MiB", of(MIB))
    } else if count >= KIB {
        format!("{:.1} KiB", of(KIB))
    } else {
        format!("{count} B")
    }
}

/// By how much `work` took longer than there was time for it.
fn late_by(work: FrameWork) -> Option<u64> {
    let over = work.took_us.checked_sub(work.period_us?)?;
    (over > 0).then_some(over)
}

/// The inputs that led to `frame`, those of a kind in a row as one.
pub(crate) fn inputs(frame: &Frame) -> Vec<Property> {
    let mut told = Vec::new();
    if frame.earlier_inputs > 0 {
        told.push(Property::new(
            "earlier",
            format!("{} more, not kept", frame.earlier_inputs),
        ));
    }
    let is_alike = |one: &JournalEntry, other: &JournalEntry| {
        (one.kind, one.device, one.injected) == (other.kind, other.device, other.injected)
    };
    told.extend(frame.inputs.chunk_by(is_alike).map(|alike| {
        let last = &alike[alike.len() - 1];
        let device = last.device.name();
        let at = last
            .at
            .map_or_default(|at| format!(" at {}, {}", number(at.x), number(at.y)));
        let times = times(alike.len() as u64);
        let by = if last.injected {
            ", sent by an agent"
        } else {
            ""
        };
        Property::new(last.kind.name(), format!("{device}{at}{times}{by}"))
    }));
    told
}

/// What the app had no room to tell before `frame`.
pub(crate) fn missing(frame: &Frame) -> Vec<Property> {
    let missed = (frame.missed > 0).then(|| {
        let told = format!("{} before it, for want of room", frame.missed);
        Property::new("events", told)
    });
    missed.into_iter().collect()
}

/// What came of the gestures of `frame`.
pub(crate) fn gestures(frame: &Frame) -> Vec<Property> {
    let told = |turn: &GestureTurn| {
        let turned = match turn.turn {
            Turn::Won => "won the pointer",
            Turn::Lost => "gave the pointer up",
            Turn::TimeCame => "had waited long enough",
        };
        Property::new(&gesture_name(&turn.recognizer), turned)
    };
    frame.gestures.iter().map(told).collect()
}

/// The gesture that `recognizer`, the name of a type, recognizes: `LongPress` of
/// `flui_interaction::LongPressGestureRecognizer`.
fn gesture_name(recognizer: &str) -> String {
    let name = short_name(recognizer);
    let gesture = ["GestureRecognizer", "ArenaMember", "Contact"]
        .iter()
        .find_map(|role| name.strip_suffix(role));
    match gesture {
        Some(gesture) if !gesture.is_empty() => gesture.to_owned(),
        _ => name,
    }
}

/// The name of a type or a function without the way to it: `Counter` of `app::Counter`, and
/// `Counter::build` of `<app::Counter as flui_view::StatelessView>::build::{{closure}}`.
fn short_name(path: &str) -> String {
    // A closure is named for the function it is written in.
    let path = path.trim_end_matches("::{{closure}}");
    let of_trait = path
        .strip_prefix('<')
        .and_then(|path| path.split_once(" as "));
    if let Some((of, method)) = of_trait {
        let method = method.rsplit("::").next().unwrap_or_default();
        return format!("{}::{method}", short_name(of));
    }
    let path = match (path.split_once('<'), path.rsplit_once('>')) {
        (Some((of, _)), Some((_, method))) => format!("{of}{method}"),
        _ => path.to_owned(),
    };
    let mut from_the_end = path.rsplit("::");
    let last = from_the_end.next().unwrap_or_default();
    match from_the_end.next() {
        // A method keeps the type it is of.
        Some(of) if of.starts_with(char::is_uppercase) => format!("{of}::{last}"),
        _ => last.to_owned(),
    }
}

/// The code that led to a frame.
pub(crate) fn code(code: &Code) -> Vec<Property> {
    let mut told = Vec::new();
    if code.dropped > 0 {
        let earlier = format!("{} more, which the app no longer holds", code.dropped);
        told.push(Property::new("earlier", earlier));
    }
    told.extend(code.entries.iter().map(ran));
    if code.omitted > 0 {
        told.push(Property::new("later", format!("{} more", code.omitted)));
    }
    if code.framework > 0 {
        // As an animation that a widget of FLUI's runs.
        let left_out = format!("{} entries, left out", code.framework);
        told.push(Property::new("FLUI's own", left_out));
    }
    told
}

/// One entry of the app's trail.
fn ran(entry: &TrailEntry) -> Property {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(entry.name.as_deref().map(short_name));
    parts.extend(entry.text.clone());
    if let Some(at) = &entry.at {
        parts.push(format!("{}:{}:{}", at.file, at.line, at.column));
    }
    parts.extend(entry.taken.map(|taken| {
        let taken = if taken { "taken" } else { "taken by nobody" };
        taken.to_owned()
    }));
    parts.extend(entry.readers.map(|readers| match readers {
        1 => "read by 1 view".to_owned(),
        readers => format!("read by {readers} views"),
    }));
    let value = parts.join(", ") + &times(entry.times);
    Property::new(entry.kind.name(), value)
}

/// ` × 3` where something happened three times, and nothing where once.
fn times(times: u64) -> String {
    if times > 1 {
        format!(" × {times}")
    } else {
        String::new()
    }
}

/// `us` microseconds as milliseconds.
pub(crate) fn ms(us: u64) -> String {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a person reads one digit behind the point"
    )]
    let ms = us as f64 / 1_000.0;
    format!("{ms:.1} ms")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_told_without_the_way_to_it() {
        let names = [
            ("app::Counter", "Counter"),
            ("app::page::count_up", "count_up"),
            (
                "app::Counter::add::{{closure}}::{{closure}}",
                "Counter::add",
            ),
            ("app::List<alloc::string::String>", "List"),
            ("app::List<app::Row>::add::{{closure}}", "List::add"),
            (
                "<app::List<app::Row> as flui_view::StatelessView>::build::{{closure}}",
                "List::build",
            ),
        ];
        for (path, name) in names {
            assert_eq!(short_name(path), name, "{path}");
        }
        for (recognizer, name) in [
            ("flui_interaction::LongPressGestureRecognizer", "LongPress"),
            ("flui_interaction::arena::TapArenaMember", "Tap"),
            ("app::Pinch", "Pinch"),
            ("app::Contact", "Contact"),
        ] {
            assert_eq!(gesture_name(recognizer), name);
        }
    }

    #[test]
    fn bytes_are_told_in_the_unit_a_person_reads() {
        for (count, told) in [
            (0, "0 B"),
            (1_023, "1023 B"),
            (1_024, "1.0 KiB"),
            (1_048_575, "1024.0 KiB"),
            (1_048_576, "1.0 MiB"),
            (13 * 1_048_576 + 524_288, "13.5 MiB"),
        ] {
            assert_eq!(bytes(count), told);
        }
    }
}
