//! An agent's reads of a window's element, render and layer trees (ADR-0238 §6, ADR-0242), through
//! the owner inbox.
//!
//! The owner takes the typed snapshot the trees describe themselves with
//! (`flui_foundation::inspect`) and writes it as the protocol's list of nodes. A node is named by
//! the tree's own handle (`v3.2`), in the window the call names.
//!
//! The element and render trees are read at the owner's turn. The layer tree belongs to the scene
//! a frame paints, which the sink takes, so the window keeps no copy of it: a read of the layers
//! is parked on the presentation, one repaint is asked for, and the next scene the window shows is
//! snapshot before it goes to the sink and answered once the sink shows it. A frame that shows nothing costs nothing here beyond a
//! check that no read is parked.

use std::num::NonZeroU32;

use flui_foundation::inspect::{
    InspectId, Level, Link, OwnedField, OwnedValue, SnapshotError, SnapshotNode, SnapshotQuery,
    Unit, snapshot,
};

use flui_foundation::panic::{FirstPanic, catch};
use flui_protocol::{
    geometry::LogicalRect, inspect::InspectField, inspect::InspectHandle, inspect::InspectLevel,
    inspect::InspectNode, inspect::InspectParams, inspect::InspectReading, inspect::InspectShown,
    inspect::InspectUnit, inspect::InspectValue, inspect::NonFinite, tree::PreorderWriter,
};

use flui_foundation::generation::SlotName;
use flui_layer::TrackTime;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_view::__runtime::LeaseId;
use rustc_hash::FxHashMap;

use super::UiRuntime;
use super::agent::{AgentError, ReplySender, send_reply};
use super::settlement::PendingFrame;
use crate::presentation::PresentationState;

/// The most nodes one inspection reports when the caller names no limit, and at most.
const MAX_NODES: u32 = 4096;

/// The most layer reads one presentation parks for its next scene. A read past it is answered
/// [`AgentError::TreeBusy`], never dropped or put in place of an older one.
pub(crate) const MAX_PARKED_LAYER_READS: usize = 16;

/// A read of the layer tree, parked until the window shows its next scene. Owner thread only.
pub(crate) struct PendingLayerRead {
    query: SnapshotQuery,
    reply: ReplySender<InspectReading>,
    /// The lease it was asked through: its end answers the read `gone`.
    lease: LeaseId,
}

impl PendingLayerRead {
    /// Whether anyone can still take the reading.
    fn is_awaited(&self) -> bool {
        self.reply.is_awaited()
    }

    pub(crate) fn abandon(self) {
        send_reply(&self.reply, None, Err(AgentError::PresentationGone));
    }

    /// The lease it was asked through ended before the window showed a scene.
    pub(crate) fn lease_ended(self) {
        send_reply(&self.reply, None, Err(AgentError::LeaseEnded));
    }
}

/// Which of a window's trees an inspection reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InspectTarget {
    /// The element tree (`inspect.widget_tree`, ids `v3.2`).
    Widgets,
    /// The render tree (`inspect.render_tree`, ids `r12`).
    Render,
    /// The layers of the next scene the window shows (`inspect.layer_tree`, ids `l7:4.2:3`).
    Layers,
}

/// The owner half of `inspect.widget_tree` and `inspect.render_tree`, read at the owner's turn.
pub(super) fn inspect(
    state: &PresentationState,
    target: InspectTarget,
    params: &InspectParams,
) -> Result<InspectReading, AgentError> {
    let query = query_of(params, target)?;
    let mut reading = match target {
        InspectTarget::Widgets => {
            reading_from(state.widgets().inspect_elements(query), &Places::default())
        }
        InspectTarget::Render => {
            let taken = state.pipeline().inspect_render(query);
            let places = match taken {
                Ok(_) => places_in(state.pipeline(), state.hit_time(None)),
                Err(_) => Places::default(),
            };
            reading_from(taken, &places)
        }
        InspectTarget::Layers => Err(AgentError::InvalidArgument {
            reason: "this tree is not read at the owner's turn",
        }),
    }?;
    reading.frame = Some(state.last_frame_number());
    Ok(reading)
}

/// Where the window shows each render object its last frame drew, by the name its links carry.
type Places = FxHashMap<SlotName, InspectShown>;

/// The places in the window `pipeline` draws, its motion tracks at `at`. None while its layout is withdrawn, since a frame
/// that stopped part-way leaves places no window showed, and none when a paint hook of a render
/// object panics: the tree is still answered, as it is when a description panics.
fn places_in(pipeline: &PipelineCell, at: TrackTime) -> Places {
    match catch(|| pipeline.try_with_layout(|owner| places_of(owner, at))) {
        Ok(places) => places.unwrap_or_default(),
        Err(panic) => {
            tracing::warn!(
                panic = panic.text().unwrap_or("not a text"),
                "a render object panicked when asked where it is drawn; the inspected tree has \
                 no places"
            );
            Places::default()
        }
    }
}

/// One walk over what the last paint drew, whatever part of the tree is asked for: a node's place
/// in the paint order is known only from the whole.
fn places_of(pipeline: &PipelineOwner, at: TrackTime) -> Places {
    (0..)
        .zip(pipeline.presented_nodes(at))
        .map(|(order, node)| {
            let mut shown = InspectShown::new(rect_to_wire(node.rect), order);
            shown.visible = node.visible.map(rect_to_wire);
            shown.opacity = node.opacity;
            (node.id.name(), shown)
        })
        .collect::<Places>()
}

impl UiRuntime {
    /// The owner half of a read of the layer tree: parks it for the window's next scene and asks
    /// for a repaint, so a window with nothing dirty shows one. Answers at once what cannot wait:
    /// a root that is not a layer handle, a reference to another window, a full parking list.
    pub(super) fn park_agent_layer_read(
        &self,
        state: &PresentationState,
        params: &InspectParams,
        lease: LeaseId,
        reply: ReplySender<InspectReading>,
    ) {
        let query = match query_of(params, InspectTarget::Layers) {
            Ok(query) => query,
            Err(error) => {
                send_reply(&reply, None, Err(error));
                return;
            }
        };
        // Reads nobody takes any more hold no place against the limit: a window that is covered
        // shows no scene to answer them with, however often it is asked.
        state
            .agent_layer_reads
            .borrow_mut()
            .retain(PendingLayerRead::is_awaited);
        // Reads staged with a frame whose settlement has not arrived still owe a reply.
        let parked = state.agent_layer_reads.borrow().len();
        if parked + state.staged_agent_layer_read_count() >= MAX_PARKED_LAYER_READS {
            send_reply(
                &reply,
                None,
                Err(AgentError::TreeBusy(
                    "the window parks as many layer reads as it admits",
                )),
            );
            return;
        }
        state.pipeline().with_mut(|pipeline| {
            if let Some(root) = pipeline.root_id() {
                pipeline.mark_needs_paint(root);
            }
        });
        // The repaint is asked for before the read is parked: the wake reaches the platform, user
        // code, and one that panics has parked nothing, so the serving turn's answer is true.
        self.request_redraw_for(state);
        state.agent_layer_reads.borrow_mut().push(PendingLayerRead {
            query,
            reply,
            lease,
        });
    }
}

/// A parked layer read and what the scene about to be submitted says to it, held until the sink
/// has classified the submit.
pub(crate) struct StagedLayerRead {
    read: PendingLayerRead,
    reading: Result<InspectReading, AgentError>,
}

impl StagedLayerRead {
    /// The lease the read was asked through.
    pub(crate) fn lease(&self) -> LeaseId {
        self.read.lease
    }
}

/// Runs `deliver` for every item even if one panics, and returns the first panic: a reply goes
/// to a receiver whose drop or trace is user code, and the obligations behind it must not be
/// lost with it.
pub(crate) fn deliver_each<T>(items: Vec<T>, mut deliver: impl FnMut(T)) -> FirstPanic {
    let mut first = FirstPanic::new();
    for item in items {
        // A reply receiver's drop or trace runs contained for the next item.
        first.contain(|| deliver(item));
    }
    first
}

impl PresentationState {
    /// Reads the scene the window is about to submit for every layer read parked on it, and
    /// returns the readings, which travel with that frame: they are delivered only if its scene
    /// is shown ([`Self::settle_agent_layer_reads`]). The version is read in place, and only when
    /// a read is parked.
    pub(crate) fn stage_agent_layer_reads(
        &self,
        scene: &flui_layer::SceneVersion,
    ) -> Vec<StagedLayerRead> {
        let parked = std::mem::take(&mut *self.agent_layer_reads.borrow_mut());
        parked
            .into_iter()
            .filter(PendingLayerRead::is_awaited)
            .map(|read| {
                let reading = reading_from(snapshot(scene, read.query), &Places::default());
                StagedLayerRead { read, reading }
            })
            .collect()
    }

    /// The frame `staged` was read from settled. A scene the window shows answers them, with the
    /// number of the frame `shown` it is in; a scene it did not show returns them to the parked
    /// list, for the next one. Returns the first panic of a reply's delivery, after every reply was
    /// attempted.
    pub(crate) fn settle_agent_layer_reads(
        &self,
        staged: Vec<StagedLayerRead>,
        shown: Option<u64>,
    ) -> FirstPanic {
        if shown.is_none() {
            self.repark_staged_agent_layer_reads(staged);
            return FirstPanic::new();
        }
        deliver_each(staged, |staged| {
            let reading = staged.reading.map(|mut reading| {
                reading.frame = shown;
                reading
            });
            send_reply(&staged.read.reply, None, reading);
        })
    }

    /// The staged reads wait again, ahead of any parked since. Returns whether there were any.
    fn repark_staged_agent_layer_reads(&self, staged: Vec<StagedLayerRead>) -> bool {
        if staged.is_empty() {
            return false;
        }
        let mut parked = self.agent_layer_reads.borrow_mut();
        let later = std::mem::take(&mut *parked);
        parked.extend(staged.into_iter().map(|staged| staged.read));
        parked.extend(later);
        true
    }

    /// The scene `staged` was read from never reaches the screen (the sink panicked, or a later
    /// frame superseded it): the reads wait for the next scene, and a repaint is owed to produce
    /// one.
    pub(crate) fn restore_staged_agent_layer_reads(&self, staged: Vec<StagedLayerRead>) {
        if self.repark_staged_agent_layer_reads(staged) {
            self.pipeline().with_mut(|pipeline| {
                if let Some(root) = pipeline.root_id() {
                    pipeline.mark_needs_paint(root);
                }
            });
        }
    }

    /// How many layer reads the frames still pending hold, which still owe a reply.
    fn staged_agent_layer_read_count(&self) -> usize {
        self.pending_frames
            .borrow()
            .iter()
            .map(PendingFrame::staged_layer_reads)
            .sum::<usize>()
    }

    /// The layer reads asked through `lease`, parked or staged with a frame still pending, taken
    /// off the window, to be answered `gone`.
    pub(crate) fn take_agent_layer_reads_of(&self, lease: LeaseId) -> Vec<PendingLayerRead> {
        let mut taken: Vec<PendingLayerRead> = {
            let mut parked = self.agent_layer_reads.borrow_mut();
            let (taken, kept) = std::mem::take(&mut *parked)
                .into_iter()
                .partition(|read: &PendingLayerRead| read.lease == lease);
            *parked = kept;
            taken
        };
        for frame in self.pending_frames.borrow_mut().iter_mut() {
            taken.extend(
                frame
                    .take_layer_reads_of(lease)
                    .into_iter()
                    .map(|staged| staged.read),
            );
        }
        taken
    }

    /// The window closes: every read parked, or staged with a frame still pending, is answered
    /// `gone`. Returns the first panic of a reply's delivery, after every reply was attempted.
    pub(crate) fn abandon_agent_layer_reads(&self) -> FirstPanic {
        let pending = std::mem::take(&mut *self.pending_frames.borrow_mut());
        let mut owed = pending
            .into_iter()
            .flat_map(PendingFrame::into_layer_reads)
            .map(|staged| staged.read)
            .collect::<Vec<PendingLayerRead>>();
        owed.append(&mut *self.agent_layer_reads.borrow_mut());
        deliver_each(owed, PendingLayerRead::abandon)
    }
}

/// What `params` asks for, as the query the trees answer.
fn query_of(params: &InspectParams, target: InspectTarget) -> Result<SnapshotQuery, AgentError> {
    Ok(SnapshotQuery {
        root: params
            .root
            .as_ref()
            .map(|handle| root_of(handle, target))
            .transpose()?,
        max_depth: params.max_depth,
        max_nodes: Some(
            NonZeroU32::try_from(
                params
                    .max_nodes
                    .and_then(NonZeroU32::new)
                    .map_or(MAX_NODES, |nodes| nodes.get().min(MAX_NODES)),
            )
            .expect("BUG: the node limit is clamped to a non-zero count"),
        ),
        level: level_of(params.level),
    })
}

fn reading_from(
    taken: Result<SnapshotNode, SnapshotError>,
    places: &Places,
) -> Result<InspectReading, AgentError> {
    match taken {
        Ok(node) => Ok(reading_of(node, places)),
        Err(SnapshotError::Empty) => Ok(InspectReading::default()),
        Err(SnapshotError::Gone(node)) => Err(AgentError::NodeGone {
            node: handle_of(node),
        }),
        Err(SnapshotError::Busy(why)) => Err(AgentError::TreeBusy(why)),
        Err(_) => Err(AgentError::Malformed),
    }
}

/// The node a caller names as the root of an inspection of `target`.
fn root_of(handle: &InspectHandle, target: InspectTarget) -> Result<InspectId, AgentError> {
    let link = handle
        .as_str()
        .parse::<Link>()
        .map_err(|_| AgentError::InvalidArgument {
            reason: "root is not a node handle",
        })?;
    let of_target = matches!(
        (target, link),
        (InspectTarget::Widgets, Link::Element(_))
            | (InspectTarget::Render, Link::Render(_))
            | (InspectTarget::Layers, Link::Layer(_))
    );
    if !of_target {
        return Err(AgentError::InvalidArgument {
            reason: "root names a node of another tree",
        });
    }
    Ok(InspectId::from(link))
}

fn level_of(level: InspectLevel) -> Level {
    match level {
        InspectLevel::Detail => Level::Detail,
        InspectLevel::Debug => Level::Debug,
        _ => Level::Summary,
    }
}

fn level_to_wire(level: Level) -> InspectLevel {
    match level {
        Level::Detail => InspectLevel::Detail,
        Level::Debug => InspectLevel::Debug,
        Level::Summary => InspectLevel::Summary,
    }
}

fn unit_to_wire(unit: Unit) -> Option<InspectUnit> {
    Some(match unit {
        Unit::LogicalPx => InspectUnit::LogicalPx,
        Unit::DevicePx => InspectUnit::DevicePx,
        Unit::Seconds => InspectUnit::Seconds,
        Unit::Degrees => InspectUnit::Degrees,
        Unit::Radians => InspectUnit::Radians,
        Unit::Fraction => InspectUnit::Fraction,
        _ => return None,
    })
}

/// A composite holding an infinite or NaN component, which JSON cannot write as numbers: its
/// `Debug` text, so the value is neither `null` nor missing.
fn non_finite_text(value: &impl core::fmt::Debug) -> InspectValue {
    InspectValue::Debug(format!("{value:?}"))
}

pub(super) fn value_to_wire(value: &OwnedValue) -> InspectValue {
    match value {
        OwnedValue::Bool(value) => InspectValue::Bool(*value),
        OwnedValue::Int(value) => InspectValue::Int(*value),
        OwnedValue::Uint(value) => InspectValue::Uint(*value),
        OwnedValue::Float(value) => {
            NonFinite::of(*value).map_or(InspectValue::Float(*value), InspectValue::NonFinite)
        }
        OwnedValue::Str(text) => InspectValue::Str(text.clone()),
        OwnedValue::Variant { ty, name } => InspectValue::Variant {
            ty: (*ty).to_owned(),
            name: (*name).to_owned(),
        },
        OwnedValue::Size(size) if !size.is_finite() => non_finite_text(size),
        OwnedValue::Size(size) => InspectValue::Size {
            width: size.width,
            height: size.height,
        },
        OwnedValue::Offset(offset) if !offset.is_finite() => non_finite_text(offset),
        OwnedValue::Offset(offset) => InspectValue::Offset {
            dx: offset.dx,
            dy: offset.dy,
        },
        OwnedValue::Rect(rect) if !rect.is_finite() => non_finite_text(rect),
        OwnedValue::Rect(rect) => InspectValue::Rect(rect_to_wire(*rect)),
        OwnedValue::Color(color) => InspectValue::Color {
            red: color.red,
            green: color.green,
            blue: color.blue,
            alpha: color.alpha,
        },
        OwnedValue::EdgeInsets(insets)
            if ![insets.top, insets.right, insets.bottom, insets.left]
                .iter()
                .all(|edge| edge.is_finite()) =>
        {
            non_finite_text(insets)
        }
        OwnedValue::EdgeInsets(insets) => InspectValue::EdgeInsets {
            top: insets.top,
            right: insets.right,
            bottom: insets.bottom,
            left: insets.left,
        },
        OwnedValue::Matrix(matrix) if matrix.m.iter().any(|entry| !entry.is_finite()) => {
            non_finite_text(matrix)
        }
        OwnedValue::Matrix(matrix) => InspectValue::Matrix(matrix.m),
        OwnedValue::Duration(duration) => InspectValue::Duration {
            nanos: u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX),
        },
        OwnedValue::Link(link) => InspectValue::Link {
            node: handle_of(link),
        },
        // An object nodes share has no wire form of its own: it is named by type and number.
        // The number holds within one reading (the snapshot numbers in walk order), so two
        // readings name one link or texture alike only when their trees share it in one order.
        OwnedValue::Shared { ty, number } => InspectValue::Str(format!("{ty}#{number}")),
        OwnedValue::Debug(text) => InspectValue::Debug(text.clone()),
        OwnedValue::Seq(items) => {
            InspectValue::Seq(items.iter().map(value_to_wire).collect::<Vec<_>>())
        }
        // `None` and a value added later: nothing to say.
        _ => InspectValue::None,
    }
}

pub(super) fn rect_to_wire(rect: flui_foundation::geometry::Rect) -> LogicalRect {
    LogicalRect::new(
        rect.min.x,
        rect.min.y,
        rect.max.x - rect.min.x,
        rect.max.y - rect.min.y,
    )
}

fn field_to_wire(field: &OwnedField) -> InspectField {
    let mut wire = InspectField::new(field.name, value_to_wire(&field.value));
    wire.level = level_to_wire(field.level);
    wire.unit = field.unit.and_then(unit_to_wire);
    wire.default = field.default.as_ref().map(value_to_wire);
    wire
}

/// The name of `node`, a link or an id, on the wire.
pub(super) fn handle_of(node: impl std::fmt::Display) -> InspectHandle {
    node.to_string()
        .parse::<InspectHandle>()
        .expect("BUG: a tree writes its node's name as the protocol reads it")
}

/// The node itself, without what is below it.
fn node_to_wire(node: &SnapshotNode, places: &Places) -> InspectNode {
    let own = node.id.link();
    let mut wire = InspectNode::new(handle_of(node.id), node.kind);
    wire.kind_args = node
        .kind_args
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect::<Vec<_>>();
    wire.fields = node
        .facts
        .iter()
        .chain(&node.fields)
        .map(field_to_wire)
        .collect::<Vec<_>>();
    wire.rect = node.rect.map(rect_to_wire);
    wire.shown = match own {
        Link::Render(name) => places.get(&name).copied(),
        _ => None,
    };
    wire.links = node
        .links
        .iter()
        .filter(|&link| link != own)
        .map(handle_of)
        .collect::<Vec<_>>();
    wire.omitted_children = node.omitted_children;
    wire.debug_fields = node.debug_fields;
    wire
}

/// The snapshot as the protocol's list. The walk keeps its own stack, as the snapshot's does, so
/// a deep chain costs no Rust stack.
fn reading_of(root: SnapshotNode, places: &Places) -> InspectReading {
    let mut reading = InspectReading::default();
    let mut nodes = PreorderWriter::new();
    // What is left to write below each open node, after what is left of the root.
    let mut path = vec![vec![root].into_iter()];
    while let Some(siblings) = path.last_mut() {
        let Some(mut node) = siblings.next() else {
            path.pop();
            nodes.close();
            continue;
        };
        reading.truncated |= node.omitted_children > 0;
        nodes.open(node_to_wire(&node, places));
        // A snapshot node frees its own children, so they are taken out rather than moved out.
        path.push(std::mem::take(&mut node.children).into_iter());
    }
    reading.nodes = nodes.finish();
    reading
}
