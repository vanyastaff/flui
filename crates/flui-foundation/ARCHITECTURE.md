# flui-foundation Architecture

Design notes for the base crate every other FLUI crate builds on: IDs, geometry,
listener notification, the signal read contract and the train guard.

## Binding-owned input sequence identities

`InputSequenceId` is a nonzero, presentation-local identity issued by an
owner-local `IdMint<InputSequenceId>` (ADR-0207 §4). It is distinct from reusable
device pointer IDs and from arena-local member generations. Exhaustion refuses
permanently; earlier identities remain valid labels for accepted contacts and
their motion (`an_exhausted_sequence_mint_refuses_permanently`). Binding-driven
gesture tests cover actual admission and pointer reuse
(`binding_admits_distinct_drag_sequences_when_pointer_ids_are_reused`). This
supplies the identity contract required by
[ADR-0209](../../docs/adr/ADR-0209-nested-scroll-connection.md), without making
process-global state or serialization a second identity issuer.

## The mint family and the ids they issue

`flui_foundation::sequence` is the workspace's only issuer of identities.
`IdMint` is the owner-local mint; `AtomicIdMint` is its cross-thread twin for
an id domain more than one thread mints (the process's task identities).
Both share the sealed `MintedId` contract, whose `MINT_CEILING` keeps every
raw value convertible to the identity type's own representation, and the
same refusal rule: an issued id is never issued again, and an exhausted mint
refuses, typed (`IdExhausted`), forever
(`the_atomic_mint_issues_the_same_sequence_the_owner_local_mint_does`,
`an_exhausted_atomic_mint_refuses_permanently`,
`an_atomic_mint_admits_exactly_one_of_concurrent_requests_for_the_last_identity`,
`listener_and_scheduler_ids_span_the_full_64_bit_space`,
`scheduler_and_listener_ids_are_minted_by_the_family`).

The ids with no slab behind them (`ListenerId`, `FrameCallbackId`, `PressId`,
`InputSequenceId`) are opaque `NonZeroU64`s whose only
constructor is a mint: no `Default`, no conversion from a number, so a value
always names an issue and the never-reissue rule holds for the type, not just
for the mint. They are 64-bit on every target; a pointer-width id would run
out on wasm32 where a native one never does
(`minted_listener_and_scheduler_ids_do_not_stop_at_the_pointer_width`). A
listener ledger outside the framework mints from an `IdMint<ListenerId>` of
its own. The slab-backed ids (`ViewId`, `LayerId`, `SemanticsId`) stay the
plain `Id<T>` family, the slot plus one.

## Listener subscriptions (the owned listener)

A listener paired by hand — an id held apart from its source, removed later
through a remove call — is wrong-channel by construction:
ids are per-channel counters that start at one, so the channel they name is
not in the value. The owned form is the channel's `listen`
(`ChangeNotifier::listen`, `ValueNotifier::listen`, `Notifier::listen`, and
`Notifier::subscribe` for a listener that takes the argument),
which hands back a `Subscription`: cancel-on-drop, `detach` for an early
exit, and a detach that knows its channel, so it removes exactly its own
registration (`a_subscription_detaches_only_its_own_channel`,
`a_subscription_detached_inside_a_round_is_skipped_and_retired_at_its_tail`).
No id-based registration or withdrawal is a `Listenable` method
([ADR-0109](../../docs/adr/ADR-0109-notification-channel-surface.md) decision
5): the id machinery is the channel level's own
(`add_with_recovery` with `take_callback`/`take_listener`, `take_listeners`, each handing the
`NotificationCallback` over by value),
reached through concrete types, not through the trait.

## Slot generations and sealed counts (ADR-0313, ADR-0320, ADR-0565, ADR-0636)

A generational domain's marker names the form of its key (`GenDomain::Key`), and there are two.
A plain key (`UiRuntimeId`, `PresentationId`, `DataTransferId`, the engine's, the scene's and the
synthetic semantics slots) names one slot with a `generation::Generation`: 1-based, checked,
never wrapped, at most `Generation::LAST` (`0x7FFF_FFFF`), minted by the slot arena's
`generation::GenSlots` ledger. A sealed key (`RenderId`, `ElementId`) is a 12-bit `ArenaSeal`, a
25-bit `Count` and a 26-bit slot: its arena keeps a `generation::SealedGenSlots`, which leases its
seal from the domain's `SealPool`, mints a fresh slot one above the floor its seal returned with
last, and resolves an id with one compare of the stored count against the id's word with the seal
XORed away, so an id of another arena of the process names no slot of this one. A sealed key
gives no integer that holds its seal; outside its owner it is named by its `SlotName` (slot and
count), which the owner resolves back.

The packed key's top bit, `generation::DOMAIN_BIT`, is reserved for a domain tag: no key of
either form carries it, a raw generation enters only through `Generation::try_from`, which
answers `ReservedGenerationBit` for it, and every raw decoder (`from_u64`, `SlotName::from_u64`)
refuses the bit. Both ledgers share one per-slot counter: a release preflights its step with
`peek` before user code runs and commits it with `commit` after; a caught panic between the two
steps nothing. A sealed step is a `SealedRelease` of its own, neither `Copy` nor `Clone`, whose
commit checks the seal and the count in every build. A slot whose generation or count space is
exhausted closes at its release and never mints again; the signal graph re-lists nothing there,
and both the render slab and the element slab retire the slot.

The seal tables of the sealed id domains (`RENDER_SEALS`, `ELEMENT_SEALS`) are permanent process
state that ADR-0097 §2 lists: 4 095 seals each, a floor and a leased bit per seal. A seal returned
at or above `SPENT_FLOOR` is never leased again, so every lease gives each of its slots at least
4 194 304 ids, and a table whose every seal is spent refuses every later arena.

## The frame arena (`arena`)

`FrameArena` is an `unsafe impl Allocator for &FrameArena` over
chunks taken from the global allocator (ADR-0328). A block is handed out at most once between two
resets, because the bump cursor moves back only over the last block when that block is freed or
shrunk; a block stays valid while the `&FrameArena` that handed it out lives, because only `reset`
(`&mut self`) and the arena's drop free a chunk. A `FrameVec` alive across `reset` is a borrow
error, pinned by `tests/ui/frame_arena_reset_with_a_live_collection.rs`. Nothing that hands out memory
panics, since std's collections are unsound when an allocator unwinds: that code lives in
`arena/allocator.rs`, whose `#![deny]` refuses `expect`, `unwrap`, `panic!`, indexing and unchecked
arithmetic, and every failure there, the list of chunks included, is an `AllocError`. `reset` never allocates
(`a_reset_never_allocates`), and a reset that follows no allocation changes nothing, so idle
passes keep the chunk busy frames sized (`idle_resets_keep_the_chunk_busy_frames_need`). Miri
runs `arena::tests` with the crate's other unit tests.

## The geometry values (`geometry`)

`Matrix4::project_plane_point` checks the forward projection of the local
`z = 0` plane. It refuses the camera horizon, hidden points, non-finite inputs
and unrepresentable output. Its homogeneous quotient ignores irrelevant depth
coefficients and preserves positive common matrix scales. An affine quotient
can remain representable when its intermediate product overflows; divide
coefficients by the positive homogeneous weight before retrying that coordinate.
`checked_projection_preserves_the_local_plane_and_finite_extremes` in
`tests/geometry/matrix.rs` pins this alongside
tilted planes, tiny/huge common scales and finite extremes. Inverse planar
queries share this arithmetic, while general 3D unprojection keeps the ray-plane
intersection contract.

The `f64` implementation of `Lerp` preserves authored endpoint bits. A fused
multiply-add recovers a representable extrapolation after product overflow;
a weighted sum handles an overflowing difference. Opposite finite extremes interpolate to
representable intermediate values; extrapolation and invalid intermediate inputs
remain visible rather than being clamped. The `Offset`, `Size`, `Rect`, edge and
radius implementations share this scalar path. `tests/geometry/lerp.rs`
(`opposite_extremes_have_finite_intermediate_values`,
`endpoint_samples_keep_authored_bits`,
`extrapolation_preserves_a_representable_sum_after_product_overflow`,
`extrapolation_and_nan_remain_visible`) checks finite extreme
interpolation, signed zero and NaN endpoint bits, extrapolation product overflow
and NaN propagation.

`flui_foundation::geometry` holds the geometry values every layer shares (ADR-0098): `Point`,
`Offset`, `Size`, `Rect`, `RRect`/`Radius`, `Edges`/`EdgeInsets`, `Matrix4` (glam inside, no
glam type in a signature), the one `Axis`, and `canonical_bits` for float-keyed caches. A
logical length is a plain `f64`; the types are generic only over their scalar, and the `i32`
instantiations are the device-pixel grid (`DevicePoint`, `DeviceSize`, `DeviceRect`).
`DevicePixelRatio` rejects non-finite, zero and negative ratios. Rounding to the device grid
lives here too: `snap`, `snap_point`, `snap_edges`, `cover`, `device_rect_covering`,
`device_size` and `resolve_stroke_width`, whose `StrokeWidth` is a whole number of device pixels
at the ratio it was resolved for, never a last bit short (ADR-0425 §5); the engine decides where
they apply.

Floating `Point::midpoint` averages through
`FloatUnit::midpoint`: `f32` and `f64` use their native standard-library operation,
so same-sign finite extremes do not overflow and subnormals retain native rounding.
The trait default uses the existing `f64` conversions for custom scalar implementations.
NaN operands and opposite infinities produce NaN in the affected coordinate;
equal infinities keep their sign. Integer geometry does not expose midpoint.
In `tests/geometry/scalar.rs`, `double_precision_midpoints_keep_finite_extremes`,
`single_precision_midpoints_keep_finite_extremes`,
`midpoint_rounding_preserves_subnormal_coordinates` and
`midpoint_nonfinite_coordinates_follow_ieee_behavior`
check these boundaries through points.

Point distances convert each coordinate to `f64` before subtraction, matching
their returned scalar. Thus a distance between finite `f32` endpoints can exceed
`f32::MAX` while remaining finite, including the squared result. `f64` differences
and squared results can still exceed their representable range. In
`tests/geometry/scalar.rs`,
`single_precision_distance_uses_the_returned_double_range`,
`single_precision_squared_distance_uses_the_returned_double_range` and
`ordinary_and_coincident_distances_keep_their_geometry` check point
distances against exact power-of-two results.

`Circle::contains` and `Circle::contains_strict` compare the `hypot` distance
`Point::distance` with the radius rather than squaring both sides, which
overflows or underflows at the ends of the finite range; a distance past
`f64::MAX` is outside every valid circle. The inclusive predicate accepts the
boundary, and a zero-radius circle contains its center but has no strict
interior. `circle_containment_keeps_finite_large_and_small_radii`,
`circle_containment_keeps_zero_and_subnormal_radii` and
`circle_containment_rejects_opposite_finite_extremes` in `tests/geometry/scalar.rs` pin this.

Vector normalization refuses non-finite components and preserves its existing
`f64::EPSILON` near-zero threshold. When finite components have an overflowing
magnitude, scaling before `hypot` preserves their unit direction instead of
returning zero. In `tests/geometry/scalar.rs`,
`extreme_finite_vectors_keep_a_unit_direction`,
`invalid_and_near_zero_vectors_use_the_fallback`,
`extreme_offsets_keep_their_direction_and_step`,
`offset_normalization_refuses_invalid_and_near_zero_input` and
`circle_consumer_keeps_the_extreme_direction`
check ordinary and extreme vectors, fallback admission, and the actual
`Circle::nearest_point` consumer. Endpoint subtraction
and other vector operations retain their own floating-point range limits. `Offset::normalize`
delegates to the same `Vec2` policy, including zero and near-zero refusal and
non-finite components returning zero. Infinite offsets previously produced NaN
components; that invalid normalized output is deliberately refused. The family
also checks `Offset::move_towards` taking a finite unit step toward a target with
an overflowing magnitude. Its subtraction and maximum-distance policies are
unchanged.

Transform decomposition computes column lengths with `hypot`. It keeps a finite,
nonzero direct determinant before dividing by the first scale: prematurely
normalizing an anisotropic column can erase a smaller representable signed scale.
When direct products overflow or underflow to zero, it uses the normalized
column determinant. The existing epsilon threshold still selects zero rotation
and an unsigned second-column length. `tests/geometry/transform.rs`
(`ordinary_rotation`, `reflection`, `large`, `tiny_columns`,
`anisotropic_shear_preserves_small_scale`,
`determinant_underflow_preserves_reflection`) checks ordinary rotation,
reflections, extreme columns, anisotropic shear and determinant underflow.

`Transform::then` applies transformations in declaration order with column-vector
matrices. Horizontal and vertical shear use the same `Matrix4::skew_2d` mapping;
two-axis shear inversion delegates to the existing glam-backed matrix inverse
rather than negating angles. `tests/geometry/transform.rs`
(`horizontal_shear`, `vertical_shear`, `finite_translation_keeps_inverse_coordinates`,
`finite_rotation_keeps_inverse_coordinates`) checks actual mapped
coordinates, inverse round trips and flattened composition order.

Matrix inverse admission requires finite input, a finite nonzero computed
determinant and finite computed inverse entries (ADR-0113). The maintained
glam fallible inverse replaces the absolute epsilon cutoff; a finite tiny
scale is admitted. `is_invertible` computes the same inverse, and failed
in-place inversion preserves the original coordinates. Determinant/cofactor
underflow or overflow can still refuse mathematically invertible matrices;
there is no additional conditioning estimate or full-range inversion promise.
`tests/geometry/matrix.rs` (`ordinary_composed_inverse_keeps_coordinates`,
`tiny_scale_keeps_its_finite_inverse`, `singular_scale_refuses_inversion`,
`overflowing_inverse_refuses_inversion`, and its refusal siblings) checks
known point coordinates, tiny scaling and each refusal boundary.

Simple `Transform::inverse` variants retain analytical translation, rotation
and scale values. They require finite inputs and finite nonzero scale
reciprocals without an epsilon cutoff. Thus analytical scaling can succeed
where a general matrix determinant would exceed its computed range; complex
variants retain the matrix admission policy above. `tests/geometry/transform.rs`
(`tiny_uniform_scale_has_finite_analytical_inverse`,
`tiny_axis_scale_has_finite_analytical_inverse`,
`zero_uniform_scale_refuses_analytical_inverse`,
`overflowing_uniform_reciprocal_refuses_analytical_inverse`) checks tiny scales,
ordinary mapped coordinates and invalid scalar refusal, followed by a healthy
inverse operation (ADR-0113).

Approximate matrix equality and identity require finite components and a finite,
nonnegative tolerance. NaN must not enable the identity optimization that
removes a transform; zero tolerance permits exact equality. `tests/geometry/matrix.rs`
(`finite_boundary_is_inclusive`, `zero_tolerance_accepts_exact_identity`,
`negative_tolerance_is_refused`, `nan_tolerance_is_refused`,
`nan_matrix_is_not_discarded_as_identity`) covers these admission boundaries and
checks that conversion preserves a NaN-bearing matrix rather than dropping it.

---

## The signal read contract (`read_scope`)

`flui_foundation::read_scope` holds the *read side* of the
UI runtime's reactive graph (ADR-0085 §2); the graph itself — slot arena, reader registry, writes,
the build-time guard — lives in `flui-view`, and so does every type that names a reader.

**What it holds.** The handles (`SignalSlot`, `Signal<T>`, `SignalSender<T>`, and for a model
whose fields are bits of one source, `Model<M>`, `ModelSender<M>`, `Field<M, T>` and the
read-only `ReadSignal<T>`, ADR-0549 §2), the field vocabulary (`Observable`, `FieldOf<M, T>`,
`Fields<M>`), the error type
(`SignalError`, with `Display`/`Error` written by hand because foundation takes no
`thiserror`), the read-only graph face (`ReadGraph`: `graph_id` and `read_erased`), the
subscription sink (`ReaderSink::subscribe(slot, fields)`, with the `FieldSet` the read named;
`FieldSet` and `FieldMask<D>` live here too, ADR-0549 §1), and what a context hands a read
(`ReadScope::scope() -> ScopeRef`). `Signal::get`/`with`/`try_*` take any
`&S where S: ReadScope + ?Sized`; `&S` and `Box<S>` are scopes, so deref shapes keep working.

**What it may not name.** No write, create or release method, no driver hook, and no reader
identity: an `ElementId` appears only in the two build-phase `SignalError` variants, and
`Reader`-like types stay in `flui-view`. `ScopeRef` has private fields and no accessors, so a
scope can be passed to a read and nothing else; a sink is bound to its reader by whoever minted
it, and the sinks that subscribe real elements are private to `flui-view`. A scope built outside
`flui-view` therefore reads but cannot subscribe anyone.

**Invariants a test pins.** A handle forged with the wrong `T` (`Signal::from_slot` and
`SignalSlot::new` are public but `#[doc(hidden)]`, for `flui-view`) is
`SignalError::TypeMismatch`, never a panic; a `ReadGraph` that returns `Ok` without calling the
reader is refused as `Released`; a refused read subscribes nobody. `Signal<T>` is
`!Send + !Sync` (UI runtime-affine); `SignalSender<T>` is `Send + Sync` and carries only the slot.
For a valid read, a panic from the user closure keeps chronological priority over
loan finalization, subscription, returned-value destruction, and panic-payload
destruction. Cleanup is contained before `resume_unwind`; this is required because
`T`, the closure's captures, and the closure's `R` may have arbitrary user-defined
destructors. The public `try_with`/`with`/`peek` reader is therefore `FnMut`, although
it is called at most once. This deliberately rejects an `FnOnce` reader that consumes
a capture: `call_once` would transfer the captures into the caught invocation, where a
panicking capture destructor could abort the process while the reader panic unwinds,
before containment regains control. After a reader or graph panic, the callback envelope,
any later result and any later panic payload are destroyed under containment, and a panic
from their destructors is discarded so the first failure propagates (ADR-0281). The typed
adapter records the
original reader payload outside the graph invocation, then propagates a destructor-free
unit unwind marker through the erased reader. This makes failure visible to the graph
before it finalizes a released loan while preserving the original payload's priority
over graph cleanup and subscription failures. The released-read subprocess tests in
`flui-view`'s `tests/signal_reads.rs` (`released_read_destroys_its_value_before_resuming_failure`,
`released_read_runs_nested_release_obligations`) cover that actual cross-crate bridge.

**Why here.** An item added to this module re-checks every crate above foundation, so the module
stays small and changes rarely; the graph, which changes often, stays in `flui-view` (ADR-0085 §6
records the measured re-check sets).

**Every public item here is promised by the facade.** `flui::view` re-exports the module's items
and `BuildContext: ReadScope` reaches all of them (`ScopeRef::new` names `ReadGraph` and
`ReaderSink`), so a change to any public signature, the `#[doc(hidden)]` constructors included,
is a breaking change of `flui` (ADR-0085 Consequences, ADR-0089 §1).

---

## The train guard (`links = "flui_train"`)

This crate's manifest declares `links = "flui_train"`, and `build.rs` exists only because Cargo
requires a build script beside `links`; it prints nothing but its own rerun condition. Cargo
allows one package per `links` value in a dependency graph, so two releases ("trains") of FLUI
cannot meet in one build: an application on one train and a package on another resolve to one
train or fail in the resolver, never later with a type mismatch (ADR-0088 §5).

The guard sits here, not on `flui-sdk`, because this is the crate every train shares: the facade,
`flui-sdk`, `flui-platform` and every crate above them except `flui-log`, `flui-assets` and
the `flui-cli` tool have it in their normal dependency closure, while the facade does not depend
on the SDK. A guard on the SDK alone would not separate an application on one
`flui` train from a package on another `flui-sdk` train.

Invariant: this crate declares the guard and no other member does.
Two copies of this crate with this
manifest's `links` value in one graph are refused by the resolver. Dropping the key,
or moving it to a crate that not every train depends on, re-opens the E0308 failure the guard
exists to prevent.

---

## Typed inspection (`inspect`)

`inspect` is ADR-0242's description model; it replaced the `Diagnosticable` property builders,
which the workspace has left. Invariants:

- **Describing allocates only in the sink.** `Inspect::inspect` writes borrowed `Field`s into
  one `&mut dyn Sink`; `Value` is `Copy` and owns nothing. `inspect_allocation` (its own test
  target, because it installs a counting allocator) walks every value kind, a sequence and a
  `Debug` field with a counting sink and requires zero allocations; the snapshot sink is its
  positive control.
- **A description says what the object holds, infinity and NaN included.** An unconstrained
  maximum is infinity, which is meaningful, and a NaN is usually a bug worth seeing, so `Fields`
  never turns either into an absent value. The wire carries them as a typed value
  (`flui_protocol::inspect::InspectValue::NonFinite`), a composite holding one as its `Debug` text.
  `a_non_finite_number_is_described_as_itself` pins it.
- **The value set is closed.** A consumer that handles every `Value` handles every description,
  which is what lets the owned snapshot be a wire contract (`flui_protocol::inspect::InspectNode`). The
  colour type lives in `flui-painting`, so a description carries `Rgba` channels.
- **Values compare by value; `Value::Debug` equals nothing,** itself included, because its type
  is unknown. A snapshot counts `Debug` fields per node so a ratchet can drive them down.
- **Identity and structure belong to the tree.** An object never describes its children or its
  id: `InspectTree` yields `InspectId`s over the generational ids, children, `Links` and the
  tree's own facts. A reused slot prints with its generation (`r12.2`), so a stale id never reads
  as the node that replaced it.
- **One pinned text form.** `Display` for `Size` (`360x48`), `Offset` (`@8,8`), `Rect`
  (`8,8 344x32`), `EdgeInsets` (`8` or `top,right,bottom,left`) and every `Value` prints numbers
  in Rust's shortest round-trip form, and `geometry_text_parses_back_to_the_same_values` parses
  them back bit for bit. `Debug` is not an output format.
- **What a hold finds changed waits in one store.** `testing::references` (ADR-0610) owns the policy of a
  run that holds files, its log and the store of what differs, in the directory a variable names and in no
  other. A slot belongs to one test and one reference; a hold replaces or withdraws its own alone, since
  another test may hold the same file to something else. The reader is `flui-cli`'s.
- **A seam record is a snapshot printed without what a process mints.** `testing::seam::Record`
  (the `testing` feature, ADR-0406 §1) prints the snapshot of an `InspectTree` a node a line
  in the snapshot's order: the kind, then the kept facts and fields as `name=value` in the
  pinned text form, a colour by its channels since its `Display` rounds them to bytes. It
  walks nothing itself, so what the snapshot decides holds in a record: a node whose
  description panics, in its `inspect` or in what its tree says of it, keeps its line with
  `inspect_failed`, recorded with the part the panic cut short (a field for `inspect`, a fact
  for the tree) and printed with its message only in a record whose names for that part keep
  `inspect_failed`, so a
  record of another part cannot be blamed for it (`a_description_that_panics_keeps_its_line`,
  `a_tree_that_panics_over_a_node_prints_its_message_with_the_facts`,
  `a_panic_over_a_node_s_facts_is_recorded_on_that_node_and_the_walk_goes_on`); the name is
  reserved, so a field a description writes under it is not recorded
  (`a_field_written_under_the_failure_s_name_is_not_recorded`); and a shared
  object prints its number, one
  numbering for everything written into a record, which borrows it all for its lifetime so
  that no address is taken twice (`a_shared_object_prints_its_number_in_the_record`). A
  node has no id, a `Value::Link` field prints its name alone, and an identity the process
  minted is a shared object (`SharedObject::minted`: a layer link, a texture), numbered as the
  others are, so two mounts of one tree print one text and two nodes that hold one identity
  still read as holding one (`an_identity_prints_as_where_it_was_met`). A line break inside a
  value is escaped, so a line is always a node.
- **The diff's tolerance is the unit's.** Pixels for geometry and `logical_px`/`device_px`
  fields, and an exact comparison for a field with no unit.

---

## Diagnostics serialization

Diagnostics nodes expose their structured properties and children and their
human-readable tree formatting. The existing `serde` feature implements value
serialization through serde, including string escaping. There is no separate
JSON string exporter: the removed hand-written exporter had no callers and
could emit unescaped ASCII control characters. Agent transports serialize the
typed protocol tree rather than this diagnostics representation (ADR-0095).

---

## Architecture Decision Summary

| Decision | FLUI |
|----------|------|
| Tree hierarchy | `Debug` trait + custom traits |
| State notification | `Notifier` / `ChangeNotifier` (this crate) |
| Error handling | `thiserror` + `anyhow` |
| Identity | `Key` trait + impls |
| IDs | `Id<T: Marker>` (wgpu-style) |
| Tree storage | A slab with typed IDs; the element and render trees in pages (`PagedVec`, `PagedSlab`) |
| Platform channels | `bytes` crate |
| Binding system | Trait composition; every binding-shaped value is constructed and owned per `UiRuntime`/`AppRuntime`, never process-global |

---

## Thread safety

`flui-foundation` sits in tier V with no FLUI dependencies; concurrency primitives are minimal and live at well-defined seams.

| Site | Primitive | Where | Why |
|------|-----------|-------|-----|
| `GlobalKey` ID counter | `AtomicU64` (static) | `key.rs:140, 462` | Monotonic key allocator. `fetch_add` only, no contention pattern. Off any hot path. |
| `Notifier::storage` | `OnceCell<Rc<ListenerStorage>>`, made by the first registration, clone, minted id or round with an observer (a channel nobody listens to or observes allocates nothing; a disposal before then is the notifier's own `disposed_unshared` flag, which the storage starts from, so retiring an idle owner allocates nothing), with `RefCell<Listeners>`: registrations sorted by `ListenerId`, each a `NotificationCallback` held by value (the caller's own closure `Rc`, no envelope around it), the first inline, a withdrawn one an empty slot until the empty outnumber the live | `notifier/channel.rs` | Owner-local membership. Delivery snapshots registration order and releases every borrow before invocation or retirement. `ChangeNotifier` adapts this same storage. |
| `Notifier::next_id` | `IdMint<ListenerId>` | `notifier/channel.rs` | Monotonic owner-local identities. Exhaustion refuses permanently before an identity can be reissued. |

No `RwLock` in `flui-foundation`. No primitive listed here sits inside `perform_layout` / `paint` / `View::build`.

---

### Threads that take turns in a test

With the `testing` feature the types of `sync` ask `sync::turns` before each operation whether the
calling thread belongs to an explored run (`testing::schedules`), and if so pass the turn to the
thread the run's seed picks. Without the feature `sync::no_turns` stands in its place, whose
functions are empty, and `sync::atomic` is `std`'s.

- **Invariant:** in a run one thread executes at a time, and it gives its turn away only inside an
  operation of `sync`. So a held lock is found by `try_lock`, and a thread that waits is known to
  the run: when none can go on, that is the failure.
- **Not loom or shuttle.** Both replace the types when the crate is compiled, so the explored tests
  would be a second build of the graph below `flui-engine` and a job of their own. shuttle (0.9.12)
  also runs its threads as coroutines of one: `std::thread::panicking` and the thread-locals, which
  `panic` and the engine's pulse read, would answer for all of them. loom explores every order, which
  a turn of the raster executor, some hundred operations, puts out of reach. Here the threads are the
  operating system's and the choice is made at run time, for a switch of threads at each step: a run
  of the executor takes about half a millisecond.
- **Three ways to choose,** by the seed: evenly; staying with the running thread for a while; and by
  rank with rare demotions, as in probabilistic concurrency testing. One alone missed a wake-up left
  out of `RasterSender::drain_outcomes`: an even choice rarely lets one thread do a hundred
  operations while another does none.

## Friction log

Notification state is owner-local. A round owns its snapshot while reentrant
registration changes live membership; new listeners join the next round.
The framework's pre-delivery observation hook runs after that snapshot and its
capture custody are established, with no state borrow held. Disposal and removal
from the hook silence the remaining selection; additions wait for the next round.
`flui-animation`'s `tests/contracts/diagnostics.rs` exercises this seam through real animation
profiling subscribers at span creation and entry.
Framework relays borrow enclosing failure custody rather than create another
notification path. Worker replies and wakes retain their separate Send edges.

---

## Outstanding refactors

Items below are concrete cleanups visible from `flui-foundation` outward. Each is sized for an `/aif-implement` dispatch without out-of-band clarification.

- **`Notifier` re-entrancy semantics.** Both `ChangeNotifier::notify_listeners` and `Notifier::notify` now document the round-N-vs-round-N+1 behaviour (snapshot-then-fire, mid-notify removals skipped, post-snapshot additions deferred to the next round, each callback contained by `panic::catch`).
- **State notification** — `Notifier`/`ChangeNotifier` is the owner-local listener channel (ADR-0178). Runtime-scoped signals retain their separate graph and dependency tracking in `flui-view`; their read contract lives in `read_scope` (ADR-0085).

---

## Mapping decisions

### A value shared through one `Rc` holds its listeners in a `SharedListenable`

`Hosted<T>` is a value and a `ChangeNotifier`'s listener list held inline in the one `Rc`
allocation the value is shared through. `SharedListenable::new` builds it with `Rc::new_cyclic` and keeps a
weak reference to that allocation in it; a `Subscription` holds that weak reference as its
channel and detaches from the list of the allocation it holds, so the list needs no allocation of
its own, where a `ChangeNotifier` allocates its list apart the first time it is listened to. The
layout is this crate's: no code of the value runs to find the list, so the `SubscribedChannel`
implementations stay this crate's storages. A `SharedListenable` moved out of its `Rc` (`Rc::into_inner`)
is orphaned, since the subscriptions made while it was shared can no longer reach it: it admits
no listener (the subscription is inert), and its next `notify` delivers nothing and drops the
listeners it still holds. Either use is its caller's defect, so a debug build panics after that
cleanup and a release build warns. Moving it out is the only way a value leaves its allocation:
the weak reference it keeps makes `Rc::get_mut` refuse. `notify` delivers as
`ChangeNotifier::notify_listeners` does, through the channel's own `deliver` (registration order,
each listener contained, the first panic resumed after the round, a nested round after a
contained panic returning to its caller, ADR-0287), and keeps the allocation alive for the round.
It is ADR-0423 §1, and `flui_painting::PaintSource` is its first user: the M3 buttons'
source, its painted record and the listener list its surface subscribes to are one allocation.
`tests/hosted.rs` (`listeners_run_in_order_and_read_the_committed_value` and its siblings) covers the order and the committed value a listener reads,
a detach, a panicking listener, two panicking listeners, a listener that notifies again, a nested
round after a contained panic, a listener detached during a round, a subscription that outlives
its value and a value moved out of its allocation.

### Notification channels retain only the surfaces they serve

`Notifier<T>` lends typed arguments; `ChangeNotifier` adapts it to zero-argument
listeners. `ValueNotifier<T>` owns its value without a `Clone` requirement on
reading, mutation or extraction. Its derived `Clone` remains available for
cloneable values, copying the value while sharing the listener channel.
`into_value` disposes that shared channel before extracting the value.
The public `notifier_ownership_and_recovery` family includes a non-Clone owned
value's mutation/extraction sequence and clone compatibility.

`ValueNotifier<T>` implements `Drop` to order its owned parts, so borrowed data inside `T` must
outlive the notifier; this is a drop-check requirement, not a `T: 'static`
bound.

The separate `ListenerRegistry`/`ListenerSubscription` surface is removed.
It had no production consumer; its lazy first/last hooks duplicated notification
ownership and exposed a callback-under-lock transaction. Typed and zero-argument
notification continue through the channels above.

### Claim slots commit outcomes before delivering borrowed wakes

The ADR-0039 claim-slot state machine remains the authority for ownership of a
reply. Executor cloning and displaced-waker destruction run outside the slot's
locks; a clone can synchronously deliver, and the subsequent state check must
observe that outcome. Delivery and owner disconnection publish their terminal
state before notifying blocked or asynchronous requesters. Abandonment keeps
the reply for the owner to reclaim even when its wake callback fails, and still
attempts the task wake.

Wake invocation borrows the withdrawn executor envelope, then destroys it; both
run contained. The first caught wake or destructor failure propagates during
ordinary calls; later failures, and every failure during an existing unwind,
are discarded with `panic::discard_payload`. Shared state and envelopes are
destroyed normally on every path: a destructor that panics while the thread is
already unwinding aborts, as in std (ADR-0281).

The public subprocess family `claim_slot_executor_and_owner_recovery` covers
clone reentry, failed clone and replacement retirement, committed delivery
followed by wake or retirement failure, owner disconnection during unwind,
owner/task failure competition on abandonment, and reclamation of an unclaimed
reply after failure. Each scenario counts the destroyed captures and checks the
next request.

### Borrow arguments and destroy withdrawn notification obligations

Clearing, disposal and final-owner destruction take the listener map out of
its borrow, then drop callbacks one at a time in registration order; surviving
notifier clones keep the map alive. `ValueNotifier` drops its value, then its
channel; `into_value` disposes the channel before returning the value. If a
destructor panics, the remaining captures are still dropped and the first panic
propagates; a destructor that panics while the thread is already unwinding
aborts, as in std (ADR-0281). Pinned by `notifier_ownership_and_recovery`.

Typed notification callbacks borrow their argument and do not require Clone.
The first callback failure resumes after the healthy tail; removing a listener
or disposing the channel immediately silences its remaining snapshot entries.
Active delivery defers outgoing callbacks until the outermost round retires
them. Framework relays borrow `panic::RecoveryScope` from an owning
`PanicRecovery`; only the owner can complete the enclosing delivery. Reentrant owner cleanup
inherits active channel failure custody without an ambient registry (ADR-0178).
The borrowed recovery marks all active channel signals as soon as a nested relay
catches a failure, including before returning to its parent. Channel depth owns
signal reset; nested completion cannot clear an enclosing failed delivery.
Signal links borrow their enclosing stack frames and channel-local atomics;
wrapper depth does not grow a heap collection or retain channel storage.
The recovery decisions also keep independent scopes: destruction of caught
payloads and withdrawn values is
[ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md),
and live notification membership plus borrowed first-failure custody is
[ADR-0178](../../docs/adr/ADR-0178-notification-first-failure-custody.md). An enclosing
operation owns recovery; this map does not join independent runtime or platform
operations into one global failure boundary.

The notifier's owned snapshot prevents a removed callback from disappearing
while it runs: it shares each registration's closure `Rc` (a count, no allocation),
so a withdrawal during the round hands its owner a callback the snapshot still
holds until the tail retires it.
After a caught listener failure, the recovery owns the original
payload until completing delivery, and outgoing callbacks retire one
at a time under its containment (ADR-0281 §3). Healthy live listeners and later
notification rounds still progress. Reporting borrows the original payload behind a separate
unwind boundary; a panicking tracing subscriber cannot interrupt notification,
and its secondary payload is discarded under containment. Normal success retires callback
callbacks one at a time in registration order; the first retirement failure
propagates after the remaining callbacks are retired. A capture aggregate that
panics again while one of its own fields unwinds aborts, as in std.

The public subprocess table `notifier_ownership_and_recovery` checks borrowed
non-Clone arguments, hostile payloads and self-removal captures, tracing failure
in competition with a listener failure, chronological retirement competition
and subsequent progress, including recursive relay retirement through the same
channel. This contract is recorded in
[ADR-0104](../../docs/adr/ADR-0104-borrowed-notification-and-opaque-panic-retention.md),
with current delivery/propagation custody under ADR-0178. Caught payloads that
are not propagated are dropped where the decision is made
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)):
a payload or capture whose destructor panics while the thread unwinds aborts,
as in std.


### Owners commit state before running user code

[ADR-0287](../../docs/adr/ADR-0287-owner-state-is-committed-before-user-code-runs.md).
`panic::commit` borrows an owner's `RefCell` for one mutation and hands it the
state and an `Outbox`, never the cell; `Outbox` has no public constructor. User
code the change owes is queued there (`call`, `wake`, `release`) and runs after
the borrow ends, in order, each item contained, the first panic resumed once
every item ran. A call is an `FnMut` called at most once, so its captures are
destroyed after it, contained, and never by its own unwind (ADR-0281 §3). A
mutation that panics runs none of its calls but still wakes
its wakers. `commit_into` does the same inside an operation's `PanicRecovery`.
`panic::Obligation` claims an owed flag and sets it again unless the delivery
discharges it. `TicketSource<K>` issues opaque `Ticket<K>`s from an `IdMint`
and accepts an answer only for the current ticket, once. Pinned by
`tests/commit.rs`.

## `Matrix4::lerp` decomposes in `f64` and borrows orientation for a collapsed axis

[ADR-0149](../../docs/adr/ADR-0149-interpolation-contracts.md) item 3.
`Matrix4::lerp` does its own decomposition (`geometry/matrix4_decompose.rs`)
rather than glam's scale/rotation/translation split, which divides by a zero
scale (NaN on every interior frame of a scale-in from zero) and drops skew and
perspective. Gram–Schmidt on the linear block's columns gives scale, shear and
an orthonormal rotation (a quaternion, slerped along the shorter arc); the
bottom row gives perspective. A column whose residual is within `1e-12` of the
longest column is a collapsed axis: that endpoint keeps its scales, translation
and perspective and takes the other endpoint's rotation and skew, so a
scale-in grows in place. This rule is FLUI's own; CSS has no such case. `m33 = 0`, an `m33` whose division overflows,
or a perspective row over a singular block switch at `t = 0.5`. Locked by
`tests/geometry/matrix4_lerp.rs` (`zero_scale_axis_interpolates_finitely`,
`zero_scale_end_borrows_the_other_ends_rotation`,
`singular_projection_switches_at_the_midpoint`, and their siblings) and the property test
`matrix4_lerp_endpoints_and_finiteness`.

### `Angle` keeps whole turns

[ADR-0149](../../docs/adr/ADR-0149-interpolation-contracts.md) item 4. `Angle`
is not reduced modulo a turn, so its `Lerp` is numeric and a multi-turn rotation
is a value. `nearest_equivalent` reduces the difference to a reference into
`(-½, ½]` turn; the exact half turn goes to the increasing angle. Locked by
`tests/geometry/angle.rs` (`three_quarters_back_is_a_quarter_forward`,
`an_exact_half_turn_resolves_toward_increasing_angle`, and their siblings).

### Closed signal graph

Once a presentation closes, its signal graph refuses reads, writes and new
signals with `SignalError::OwnerClosed`
([ADR-0123](../../docs/adr/ADR-0123-exceptional-presentation-close.md)). After an
exceptional close the graph's existing values are not released element by element; they stay
in the graph, which cannot read or write them, until it is destroyed with its presentation under
the close's containment
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)
§3).
