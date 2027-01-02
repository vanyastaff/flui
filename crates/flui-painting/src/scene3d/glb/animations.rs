//! The animations a `.glb` lists: the channels that move, turn or scale a node of its scene.

use std::{sync::Arc, time::Duration};

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::model::{Channel, Interpolation, Keys, Motion, Place, Track};
use super::{
    GlbError,
    buffers::{Buffers, MAX_VECTORS},
    json::{JsonObject, JsonValue, whole_number},
    nodes::PlacedNodes,
};

/// Vectors, weights and times all the animations of a file may hold together: an hour of a hundred nodes
/// keyed ten times a second. Many channels may name one accessor, so the bytes of a file do not bound it.
const MAX_ANIMATION_VECTORS: usize = MAX_VECTORS;

/// The animations `root` lists, for the nodes `placed_nodes`.
///
/// A channel whose target names no node, or a property that has no place here (one of an extension, or the
/// `weights` of a node without morph targets), moves nothing, and one of a node outside the scene has nothing
/// to move: their keys count for the duration alone.
pub(super) fn read_animations(
    root: &JsonObject,
    buffers: &Buffers<'_>,
    placed_nodes: &PlacedNodes,
) -> Result<Vec<Motion>, GlbError> {
    let mut source = KeySource {
        buffers,
        times: FxHashMap::default(),
        left: MAX_ANIMATION_VECTORS,
    };
    let animations = root.get("animations").and_then(JsonValue::as_arr);
    let animations = animations.unwrap_or(&[]).iter();
    animations
        .map(|animation| {
            let animation = animation.as_obj().ok_or(GlbError::MalformedChunk)?;
            read_motion(animation, placed_nodes, &mut source)
        })
        .collect()
}

fn read_motion(
    animation: &JsonObject,
    placed_nodes: &PlacedNodes,
    source: &mut KeySource<'_>,
) -> Result<Motion, GlbError> {
    let list = |name| animation.get(name).and_then(JsonValue::as_arr);
    let samplers = list("samplers").unwrap_or(&[]);
    let mut channels = Vec::new();
    let mut moved = FxHashSet::default();
    let mut end = 0.0_f32;
    for channel in list("channels").unwrap_or(&[]) {
        let channel = channel.as_obj().ok_or(GlbError::MalformedChunk)?;
        let target = channel.get("target").and_then(JsonValue::as_obj);
        let target = target.ok_or(GlbError::MalformedChunk)?;
        let sampler = channel
            .get("sampler")
            .and_then(|at| samplers.get(at.as_usize()?)?.as_obj())
            .ok_or(GlbError::MalformedChunk)?;
        let times = source.times(accessor(sampler, "input")?)?;
        end = end.max(times.last().copied().unwrap_or(0.0));

        let Some(of_file) = whole_number(target, "node")? else {
            continue;
        };

        let path = target.get("path").and_then(JsonValue::as_str);
        let Some(property) = path.and_then(Property::named) else {
            continue;
        };
        let node = placed_nodes.of_file.get(of_file);
        let Some(node) = *node.ok_or(GlbError::MalformedChunk)? else {
            continue;
        };
        if !moved.insert((node, property)) {
            return Err(GlbError::MalformedChunk);
        }
        match property {
            Property::Weights => {
                let weights = placed_nodes
                    .weights
                    .binary_search_by_key(&node, |(node, _)| *node);
                if let Ok(weights) = weights {
                    let targets = placed_nodes.weights[weights].1.weights().len();
                    let keys = read_weights(targets, sampler, times, source)?;
                    channels.push(Channel::Weights { weights, keys });
                }
            }
            Property::Place(part) => {
                if !matches!(placed_nodes.nodes[node].place, Place::Posed(_)) {
                    return Err(GlbError::MalformedChunk);
                }
                let track = read_track(part, sampler, times, source)?;
                channels.push(Channel::Node { node, track });
            }
        }
    }
    let name = animation.get("name").and_then(JsonValue::as_str);
    Ok(Motion {
        name: name.map(str::to_owned),
        duration: duration(end).ok_or(GlbError::MalformedChunk)?,
        channels,
    })
}

/// The time `end`, in seconds, to the nanosecond above it and not the one below: an animation asked for its
/// duration answers its last key.
fn duration(end: f32) -> Option<Duration> {
    let end = f64::from(end);
    let nearest = Duration::try_from_secs_f64(end).ok()?;
    Some(if nearest.as_secs_f64() < end {
        nearest.saturating_add(Duration::from_nanos(1))
    } else {
        nearest
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Property {
    Place(PlacePart),
    Weights,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PlacePart {
    Translation,
    Rotation,
    Scale,
}

impl Property {
    fn named(path: &str) -> Option<Self> {
        match path {
            "translation" => Some(Self::Place(PlacePart::Translation)),
            "rotation" => Some(Self::Place(PlacePart::Rotation)),
            "scale" => Some(Self::Place(PlacePart::Scale)),
            "weights" => Some(Self::Weights),
            _ => None,
        }
    }
}

fn accessor(sampler: &JsonObject, name: &str) -> Result<usize, GlbError> {
    let at = whole_number(sampler, name)?;
    at.ok_or(GlbError::MalformedChunk)
}

/// How `sampler` goes between its keys, and the accessor of their values, taken from what is `left`.
fn read_sampler(
    sampler: &JsonObject,
    source: &mut KeySource<'_>,
) -> Result<(Interpolation, usize), GlbError> {
    let interpolation = match sampler.get("interpolation").and_then(JsonValue::as_str) {
        None | Some("LINEAR") => Interpolation::Linear,
        Some("STEP") => Interpolation::Step,
        Some("CUBICSPLINE") => Interpolation::CubicSpline,
        Some(_) => return Err(GlbError::MalformedChunk),
    };
    let output = accessor(sampler, "output")?;
    source.take(source.buffers.count(output)?)?;
    Ok((interpolation, output))
}

/// The track of a `part` of a node's place.
fn read_track(
    part: PlacePart,
    sampler: &JsonObject,
    times: Arc<[f32]>,
    source: &mut KeySource<'_>,
) -> Result<Track, GlbError> {
    let (interpolation, output) = read_sampler(sampler, source)?;
    let buffers = source.buffers;
    Ok(match part {
        PlacePart::Translation => {
            Track::Translation(keys(times, buffers.floats(output)?, 1, interpolation)?)
        }
        PlacePart::Scale => Track::Scale(keys(times, buffers.floats(output)?, 1, interpolation)?),
        PlacePart::Rotation => {
            let turns = keys(times, buffers.normalized(output)?, 1, interpolation)?;
            // Between two keys that point somewhere there is always an arc.
            let points = |turn: [f64; 4]| turn.iter().any(|part| part.abs() > 1e-6);
            if !turns.values().all(points) {
                return Err(GlbError::MalformedChunk);
            }
            Track::Rotation(turns)
        }
    })
}

/// The keys of the weights of `targets` morph targets.
fn read_weights(
    targets: usize,
    sampler: &JsonObject,
    times: Arc<[f32]>,
    source: &mut KeySource<'_>,
) -> Result<Keys<1>, GlbError> {
    let (interpolation, output) = read_sampler(sampler, source)?;
    let weights = source.buffers.normalized(output)?;
    keys(times, weights, targets, interpolation)
}

fn keys<const N: usize>(
    times: Arc<[f32]>,
    values: Vec<[f32; N]>,
    row: usize,
    interpolation: Interpolation,
) -> Result<Keys<N>, GlbError> {
    if !values.iter().flatten().all(|part| part.is_finite()) {
        return Err(GlbError::InvalidAccessor);
    }
    Keys::try_new(times, values, row, interpolation).ok_or(GlbError::InvalidAccessor)
}

/// The accessors the samplers of a file read, within what its animations may hold.
struct KeySource<'a> {
    buffers: &'a Buffers<'a>,
    /// The times read so far: the channels of an animation mostly share them.
    times: FxHashMap<usize, Arc<[f32]>>,
    left: usize,
}

impl KeySource<'_> {
    fn take(&mut self, vectors: usize) -> Result<(), GlbError> {
        let left = self.left.checked_sub(vectors);
        self.left = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }

    /// The times at `accessor`: one at least, none before zero, and each after the one before.
    fn times(&mut self, accessor: usize) -> Result<Arc<[f32]>, GlbError> {
        if let Some(times) = self.times.get(&accessor) {
            return Ok(Arc::clone(times));
        }
        self.take(self.buffers.count(accessor)?)?;
        let times = self.buffers.floats::<1>(accessor)?;
        let times: Arc<[f32]> = times.into_iter().flatten().collect();
        let start = times.first().is_some_and(|&first| first >= 0.0);
        let is_rising = times.is_sorted_by(|before, after| before < after);
        let is_finite = times.last().is_some_and(|last| last.is_finite());
        if !start || !is_rising || !is_finite {
            return Err(GlbError::InvalidAccessor);
        }
        self.times.insert(accessor, Arc::clone(&times));
        Ok(times)
    }
}
