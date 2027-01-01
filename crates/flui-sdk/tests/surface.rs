//! The SDK's surface is the measured list, and each re-export is the item it
//! names, not a copy.
//! The list pins the package imports, plus `painting::DrawOp`,
//! which the design systems' paint tests read, `painting::Shadow` and
//! `painting::BlurSigma`, which a text style's shadows and the op a
//! paragraph's shadow records name (ADR-0309), `painting::BoxShadowSide` and
//! `painting::EdgePlacement`, which the op a box's
//! shadow records names, `painting::scene3d`, the 3D scene a
//! `Scene3dView` paints (ADR-0436 §4), the four decoration types
//! `TextStyle::decoration` names (ADR-0310), `view::dev_reload`, the
//! hook `flui-hot-reload`'s host drivers implement (ADR-0311 §1), and
//! `view::dev_agent`, the hook a package's development tool implements
//! (ADR-0095 §3), and `view::FrameWaker`, the one scheduler capability a
//! package hands a worker thread (ADR-0136 §2). The input-completeness surface
//! the spec places in the SDK follows: arena observation, the per-kind gesture
//! presets, system preferences and haptic feedback kinds, input regions, the
//! snap policies scrollables settle through, the anchored drag built on them,
//! the theme-free context menu the design systems style, and the collapsing
//! header the scroll channel moves. The value types the widgets take from other
//! crates (semantics roles, layout enums and delegates, pointer events) are
//! measured at their owners' paths (`semantics`, `rendering`, `interaction`,
//! `painting`), as the facade places them.
//! The typed inspection model the flui-driver spec places in the SDK (ADR-0242 §4) follows:
//! the trait with its derive, the snapshot a package's tests read, the diff and the renderer.
//! `rendering::layout` is where a render object written as its configuration lives (ADR-0521).
//! `rendering::Motion` and `rendering::PaintTransform` let a package state a transform's
//! motion (ADR-0425 §2).
//! `rendering::objects::WheelShape`, `WheelOpacity` and the values they are made of shape a
//! `ListWheelScrollView` (ADR-0544 §2).
//! `painting::ColorTrack` and `painting::TrackTime` are what a package's painter that states a
//! moving colour names (ADR-0439 §2); `painting::InkMotion`, `CubicBezier`, `CubicBezierTrack`,
//! `MotionTrack`, `RepeatTrack`, `TransformTrack` and `TrackError` are what one that grows, moves,
//! turns or fades its drawing names, and `LineTrack`, `LitLine` with its `LineFigure` and `LitPart`s,
//! `PhaseKeys` and `PhaseLeg` what one that lights parts of a line names (ADR-0606).
//! `painting::PainterLanguage` is what a render object that lends a painter its text says the
//! language with (ADR-0574 §2).
//! `widgets::scene` is what a scene with rules of its own is made of, and `images` loads and decodes
//! the pictures a package keeps by itself, as `flui-map` does both (ADR-0613 §2, §8).
//! `custom_recognizer` proves the extension surface with a recognizer written
//! against the SDK alone, and `behavioural_widget` a gesture widget whose
//! gesture and alternatives perform one intent, checked by
//! `assert_gesture_alternatives`.

#[path = "surface/behavioural_widget.rs"]
mod behavioural_widget;
#[path = "surface/custom_recognizer.rs"]
mod custom_recognizer;
#[path = "surface/package_capability.rs"]
mod package_capability;

/// Every measured item through its SDK path: removing or moving one fails to
/// build this test.
#[expect(
    unused_imports,
    reason = "each import only has to resolve; nothing here is used"
)]
mod measured {
    use flui_sdk::animation::{
        Animatable as _, AnimatedValue as _, AnimatedValueView as _, Animation as _,
        AnimationBehavior as _, AnimationController as _, AnimationError as _, AnimationInput as _,
        AnimationRegistration as _, AnimationRegistrationError as _, AnimationRegistry as _,
        AnimationRegistryPublication as _, AnimationRegistryUpdate as _, AnimationRunFuture as _,
        AnimationStatus as _, AnimationVector as _, ConstantAnimation as _, Cubic as _, Curve as _,
        CurvedAnimation as _, DrivenController as _, Interval as _, JumpAt as _, Keyframes as _,
        MotionPolicy as _, MotionSpec as _, MotionUpdate as _, MotionValue as _, PlaybackRate as _,
        RangeDefect as _, RepeatMode as _, RunCanceled as _, SharedCurve as _, Stagger as _,
        StaggerOrigin as _, Steps as _, Tween as _, ValueRange as _, curves as _,
    };
    // The spring a loading indicator's morph follows.
    use flui_sdk::animation::{
        Simulation as _, SimulationError as _, SpringDescription as _, SpringSimulation as _,
        Tolerance as _,
    };
    use flui_sdk::foundation::Listenable as _;
    use flui_sdk::foundation::observe::{
        ElementMounted as _, ElementMoved as _, ElementRebuilt as _, ElementUnmounted as _,
        TreeObserver as _,
    };
    // Typed inspection (ADR-0242): the trait, its derive and what a package's tests read.
    use flui_sdk::foundation::inspect::{
        Fields as _, Inspect as _, InspectId as _, InspectTree as _, Level as _, Link as _,
        SnapshotError as _, SnapshotNode as _, SnapshotQuery as _, ToValue as _, Unit as _,
        Value as _, diff as _, render as _, snapshot as _,
    };
    use flui_sdk::foundation::memory::MemoryPressureLevel as _;
    use flui_sdk::foundation::panic::{PanicRecovery as _, RecoveryScope as _};
    use flui_sdk::foundation::{
        ChangeNotifier as _, ElementId as _, Listenable as _, ListenerCallback as _,
        ListenerId as _, ListenerObserver as _, RebuildReason as _, TextScaleProfile as _,
        TextSizingIntent as _, ViewKey as _,
    };
    use flui_sdk::geometry::{EdgeInsets as _, RRect as _, Radius as _};
    use flui_sdk::hooks::{
        DestructorPanic as _, DisplayList as _, LayerTree as _, PAINT_PANIC_REPORT_BOUND as _,
        PaintPanic as _, PaintPanicSite as _, PluginFrameError as _, PluginPipeline as _,
        Scene as _, SceneError as _, TakenPaintPanics as _, TextContextHandle as _,
    };
    use flui_sdk::interaction::{
        ArenaMembership as _, BeginContactError as _, CancelOutcome as _, CompositionBranch as _,
        CompositionError as _, CompositionKind as _, ContactEnd as _, ContactId as _,
        ContactSnapshot as _, ContestCancel as _, DragDownDetails as _, EventTime as _,
        FocusNode as _, GestureArena as _, GestureArenaEntry as _, GestureArenaMember as _,
        GestureBranches as _, GestureComposition as _, GestureContest as _,
        GestureDisposition as _, GestureEndReason as _, GestureObservation as _,
        GestureObserver as _, GestureProfiles as _, GestureRecognizer as _, GestureSettings as _,
        GestureSettingsProvider as _, MotionRole as _, ObservedComposition as _,
        ObservedMember as _, ObserverHandle as _, PanClaim as _, PointerDispatch as _,
        PointerEvent as _, PointerEventExt as _, PointerId as _, PointerKind as _,
        PointerKindSet as _, PrimaryContact as _, RejectionReason as _, SequencedBranch as _,
        cancel_all as _,
    };
    // What a text widget's store is built from (ADR-0151 §6).
    use flui_sdk::interaction::text_input::{
        CompositionLedger as _, EditGeneration as _, LockArbiter as _, committed_text as _,
    };
    // The slot locks and the swipe the placement table puts in the SDK.
    use flui_sdk::interaction::{
        AxisLock as _, PhysicalEdge as _, SwipeDetails as _, SwipeGestureRecognizer as _,
        SwipeStart as _, TransformLock as _,
    };
    // The identity the input pipeline gives each contact, wheel, key and
    // assistive sequence, which drag sessions and haptic requests carry.
    use flui_sdk::foundation::InputSequenceId as _;
    // A behavioural widget's gesture alternatives (ADR-0216).
    use flui_sdk::painting::Alignment as _;
    // The start and end alignment a table cell resolves against the reading direction.
    use flui_sdk::painting::AlignmentDirectional as _;
    use flui_sdk::painting::styling::{
        Border as _, BorderRadius as _, BorderRadiusExt as _, BorderSide as _, BorderStyle as _,
        BoxDecoration as _, BoxShadow as _, Color as _,
    };
    // A text style's shadows and the op a paragraph's shadow records (ADR-0309).
    use flui_sdk::painting::BlurSigma as _;
    // What a map drawn from shapes is made of (ADR-0621, ADR-0623).
    use flui_sdk::painting::BoxShadowSide as _;
    use flui_sdk::painting::EdgePlacement as _;
    use flui_sdk::painting::styling::Shadow as _;
    use flui_sdk::painting::{
        AreaMesh as _, AreaMeshBuilder as _, AreaMeshError as _, LineMark as _, LineMesh as _,
        LineMeshBuilder as _, LineMeshError as _, LinePattern as _, LinePatternError as _,
        LineStroke as _, LineWidth as _, WidthStops as _, WidthStopsError as _,
    };
    // A text style's decoration (ADR-0310).
    use flui_sdk::foundation::TextDirection as _;
    use flui_sdk::painting::TextSizing as _;
    use flui_sdk::painting::TextSizingKind as _;
    use flui_sdk::painting::paint::{
        Clip as _, ClipOp as _, Paint as _, Path as _, StrokeCap as _,
    };
    use flui_sdk::painting::typography::{
        DecorationThickness as _, TextDecoration as _, TextDecorationLines as _,
        TextDecorationSkipInk as _, TextDecorationStyle as _,
    };
    use flui_sdk::painting::typography::{FontWeight as _, TextStyle as _};
    use flui_sdk::painting::{Canvas as _, DrawOp as _};
    // A value a render object paints, fixed or read from its owner's source (ADR-0423 §3).
    use flui_sdk::painting::{
        LiveValue as _, PaintField as _, PaintRecord as _, PaintSource as _, PaintValue as _,
        RecordField as _,
    };
    // The 3D scene a `Scene3dView` paints and picks from (ADR-0436 §4).
    use flui_sdk::painting::scene3d::{Camera3d as _, Mesh3d as _, Scene3d as _, SceneHit as _};
    // The shapes the Material 3 Expressive loading indicators morph between.
    use flui_sdk::painting::paint::{
        Morph as _, PathCommand as _, RoundedPolygon as _, material_shapes as _,
    };
    use flui_sdk::painting::{SemanticsRegion as _, SemanticsRegionKey as _};
    use flui_sdk::pipeline::ScrollDirection as _;
    use flui_sdk::rendering::objects::{
        RenderPhysicalModel as _, SurfaceOutline as _, TranslationFraction as _,
    };
    // The capability seam a package declares, provides and acquires with
    // (ADR-0152), the clipboard, its first capability, and the primary
    // selection.
    use flui_sdk::interaction::{
        ClipboardBackend as _, ClipboardCapability as _, ClipboardHandle as _, PrimaryClaim as _,
        PrimaryClaimId as _, PrimaryClaims as _, PrimarySelectionBackend as _,
        PrimarySelectionCapability as _, PrimarySelectionHandle as _, SelectionText as _,
    };
    use flui_sdk::platform::capability::{
        AbandonedReason as _, Capability as _, CapabilityProvider as _, CapabilityRegistrar as _,
        Completion as _, CompletionSource as _, OwnerPoster as _, OwnerRetired as _, Plugin as _,
        ProviderContext as _, Resolver as _, WindowRef as _,
    };
    // The Android Activity a provider starts activities for results through.
    use flui_sdk::interaction::{
        ButtonChange as _, DragEndDetails as _, MultiTapCount as _, MultiTapCountError as _,
        PointerDispatch as _, PointerEvent as _,
    };
    use flui_sdk::painting::{
        ColorTrack as _, CubicBezier as _, CubicBezierTrack as _, CustomPainter as _,
        InkMotion as _, LineFigure as _, LineTrack as _, LitLine as _, LitPart as _,
        MotionTrack as _, PainterLanguage as _, PhaseKeys as _, PhaseLeg as _, RepeatTrack as _,
        TrackError as _, TrackTime as _, TransformTrack as _,
    };
    use flui_sdk::platform::capability::{
        Activity as _, ActivityResult as _, DataRefused as _, IntentFrame as _,
        InvalidResultKey as _, JniFrame as _, ResultCode as _, ResultIntent as _, ResultKey as _,
        ResultOutcome as _, ResultRefused as _, ResultRequest as _, ResultTicket as _,
        ResultToken as _, RuntimeCaches as _, RuntimeCachesCapability as _,
    };
    use flui_sdk::platform::{
        AdmissionError as _, Brightness as _, ClipboardError as _, DurationScale as _,
        GesturePreferences as _, HapticFeedback as _, HostNotice as _, InvalidLocale as _,
        InvalidPreference as _, Locale as _, MotionPreference as _, NativeMouseGeometry as _,
        NativeTouchGeometry as _, SessionEndBlock as _, SessionEndRequest as _, SubmitError as _,
        SystemPreferences as _, TargetPlatform as _, TextWeightPreference as _,
        WheelPreferences as _, WheelStep as _, WindowMode as _, WindowState as _,
    };
    use flui_sdk::rendering::layout::{
        Children as _, Hooks as _, LaidOutNode as _, Mounted as _, Render as _, RenderConfig as _,
        Through as _,
    };
    use flui_sdk::rendering::objects::{
        CarouselLayout as _, CrossAxisAlignment as _, FloatingHeaderSnapConfiguration as _,
        FocusRingStyle as _, HitShape as _, MainAxisAlignment as _, MainAxisSize as _,
        OverflowBarAlignment as _, StackFit as _, TrackSize as _, WheelDiameterRatio as _,
        WheelItemExtent as _, WheelMagnification as _, WheelOffAxisFraction as _,
        WheelOpacity as _, WheelParameterError as _, WheelPerspective as _, WheelShape as _,
        WheelSqueeze as _,
    };
    use flui_sdk::rendering::{
        BoxConstraints as _, BoxProtocol as _, HitTestBehavior as _, RenderError as _,
        RenderResult as _, RenderUpdateImpact as _,
    };
    use flui_sdk::rendering::{
        FlowDelegate as _, FlowPaintingContext as _, HitTestBehavior as _,
        MultiChildLayoutContext as _, MultiChildLayoutDelegate as _,
        SingleChildLayoutDelegate as _, TableCellVerticalAlignment as _,
    };
    use flui_sdk::scheduler::{
        AsyncDriver as _, FrameWaker as _, Instant as _, PostFrameHandle as _, TaskToken as _,
        TimerHandle as _,
    };
    use flui_sdk::semantics::{
        AutoComplete as _, CellPosition as _, Current as _, HasPopup as _, HeadingLevel as _,
        Invalid as _, LiveSetting as _, NumericRange as _, NumericRangeError as _,
        SemanticsAnchor as _, SemanticsRole as _, SetSize as _, SortDirection as _,
        TableShape as _, TextSelection as _, Toggled as _,
    };
    use flui_sdk::view::LifecycleContextExt as _;
    use flui_sdk::view::dev_agent::{
        AgentAnswer as _, AgentWindow as _, DevAgentHook as _, LeaseStream as _, WindowLease as _,
    };
    use flui_sdk::view::dev_reload::{DevReloadHook as _, ReloadEvent as _, ReloadWake as _};
    use flui_sdk::view::element::ElementKind as _;
    use flui_sdk::view::element::SliverPersistentHeaderDelegate as _;
    use flui_sdk::view::environment::{AnimationRegistryScope as _, GestureArenaScope as _};
    use flui_sdk::view::environment::{MediaQuery as _, MediaQueryData as _};
    use flui_sdk::view::prelude::{BuildContext as _, Observable as _, StatelessView as _};
    use flui_sdk::view::{
        AnimatedView as _, BoxedView as _, BuildContext as _, BuildContextExt as _, Child as _,
        ConfiguredView as _, FieldMask as _, FieldOf as _, Fields as _, GlobalKey as _,
        HostNoticeSubscription as _, InheritedView as _, IntoView as _, LifecycleHandle as _,
        Observable as _, RebuildHandle as _, RebuildReason as _, RenderObjectContext as _,
        RenderView as _, StatefulView as _, View as _, ViewExt as _, ViewState as _,
        WindowClosed as _, WindowHandle as _, WindowSubscription as _, impl_animated_view as _,
        impl_inherited_view as _, impl_render_view as _, single_child_view_children as _,
    };
    use flui_sdk::widgets::__private::{
        AnchoredBox as _, FlightSeat as _, SeatClaim as _, SeatHold as _, TextFormFieldConfig as _,
        TextFormFieldCore as _,
    };
    use flui_sdk::widgets::prelude::{BoxConstraints as _, BoxFit as _};
    use flui_sdk::widgets::{
        Actions as _, ActivateIntent as _, ActivationPressIntent as _, Align as _, AnchorSnap as _,
        AnchorSnapError as _, AnchoredDrag as _, AnchoredDragController as _,
        AnchoredDragState as _, AnchorsError as _, AnimatedBuilder as _, AppBuilder as _,
        AutovalidateMode as _, BackIntent as _, BoxedLocalizationsDelegate as _,
        ButtonActivateIntent as _, CallbackAction as _, Center as _, ClipRect as _,
        ColoredBox as _, Column as _, ConstrainedBox as _, Container as _, ContentShape as _,
        CustomMultiChildLayout as _, CustomPaint as _, DecoratedBox as _,
        DefaultFocusRingStyle as _, DefaultTextStyle as _, Directionality as _, Disclosure as _,
        DisclosureState as _, DismissIntent as _, DragSlot as _, DraggableAnchors as _,
        DraggableAnchorsBuilder as _, EditableText as _, Expanded as _, ExpansionState as _,
        FadeTransition as _, Flexible as _, Focus as _, FocusRing as _, ForcePressSlot as _,
        FormFieldHandle as _, GestureDetector as _, GestureRecognizerFactory as _, HeroMode as _,
        HitSlop as _, Icon as _, IconData as _, IconTheme as _, IconThemeData as _,
        InheritedTheme as _, IntrinsicWidth as _, InvalidViewportFraction as _, LayoutId as _,
        MergeSemantics as _, MouseRegion as _, Offstage as _, Opacity as _, Padding as _,
        PageRoute as _, PageSnap as _, PanClaimRegion as _, PopupRoute as _, Positioned as _,
        PreferredSizeView as _, RawGestureDetector as _, RecognizerContext as _,
        RefreshController as _, RefreshIndicator as _, RefreshIntent as _, RouteAnimation as _,
        RouteResult as _, Row as _, SafeArea as _, SelectAllTextIntent as _, Semantics as _,
        SharedSnapPolicy as _, SizedBox as _, SlideTransition as _, Slider as _, SliderState as _,
        SliverPersistentHeader as _, SnapPolicy as _, Stack as _, SubmitCallback as _, Table as _,
        TableCell as _, TableRow as _, Text as _, TextEditingController as _, TickerMode as _,
        Transform as _, TransformSlot as _, ViewportFraction as _, WidgetState as _,
        WidgetStateConstraint as _, WidgetStateProperty as _, WidgetStates as _,
        WidgetStatesController as _, WidgetsApp as _,
    };
    use flui_sdk::widgets::{
        Actions as _, ActivateIntent as _, ActivityArc as _, ActivityIndicator as _, Align as _,
        AnimatedBuilder as _, AnimatedLerp as _, AppBuilder as _, AutovalidateMode as _,
        BoxedLocalizationsDelegate as _, ButtonActivateIntent as _, CallbackAction as _,
        Carousel as _, CarouselAutoplay as _, CarouselController as _, CarouselItemScope as _,
        Center as _, ClipRect as _, ColoredBox as _, Column as _, ConstrainedBox as _,
        Container as _, CustomMultiChildLayout as _, CustomPaint as _, DecoratedBox as _,
        DecoratedBoxTransition as _, DefaultTextStyle as _, Directionality as _, Disclosure as _,
        DisclosureState as _, EditableText as _, ExcludeSemantics as _, Expanded as _,
        ExpansionState as _, FadeTransition as _, FittedBox as _, Flexible as _, Focus as _,
        FormFieldHandle as _, GestureDetector as _, HeroMode as _, Icon as _, IconData as _,
        IconTheme as _, IconThemeData as _, IgnorePointer as _, InheritedTheme as _,
        IntrinsicWidth as _, KeylineSnap as _, LayoutBuilder as _, LayoutId as _, Listener as _,
        MergeSemantics as _, MotionBuilder as _, MouseRegion as _, Offstage as _, Opacity as _,
        Padding as _, PageController as _, PageRoute as _, PageTransitionBuilder as _,
        PageTransitions as _, PageView as _, ParallaxPageTransition as _, PopupRoute as _,
        Positioned as _, PreferredSizeView as _, RefreshIndicatorPhase as _,
        RefreshIndicatorStyle as _, RouteAnimation as _, RouteResult as _, Row as _, SafeArea as _,
        ScaleTransition as _, SelectAllTextIntent as _, Semantics as _, SizedBox as _,
        SlideTransition as _, Slider as _, SliderState as _, SliverFadeTransition as _,
        SliverPersistentHeader as _, Stack as _, SubmitCallback as _, Table as _, TableCell as _,
        TableRow as _, Text as _, TextEditingController as _, TickerMode as _, Transform as _,
        WidgetState as _, WidgetStateConstraint as _, WidgetStateProperty as _, WidgetStates as _,
        WidgetStatesController as _, WidgetsApp as _,
    };
    use flui_sdk::widgets::{
        Alternative as _, AlternativeKind as _, CommandAppearance as _, CommandHandle as _,
        CompanionGap as _, CompanionLink as _, CompanionRegistration as _, CompanionSpec as _,
        ContactAdmission as _, ContextMenuArea as _, ControlPlacement as _, ControlSpec as _,
        GestureAlternatives as _, GestureAlternativesError as _, GestureCommand as _,
        InteractiveViewer as _, MenuCause as _, MenuItem as _, MenuPresenter as _,
        MenuRequest as _, MenuSpec as _, PanIntent as _, ShowContextMenuIntent as _,
        SingleActivator as _, ZoomIntent as _,
    };
    use flui_sdk::widgets::{
        AnimatedIcon as _, AnimatedIconData as _, IconCommand as _, IconPath as _,
    };
    // What a scene with rules of its own is made of, and the pictures a package keeps itself
    // (ADR-0613 §2, §8).
    #[cfg(feature = "images")]
    use flui_sdk::images::{
        DecodedImage as _, Http as _, HttpCapability as _, HttpError as _, HttpRequest as _,
        HttpResponse as _, HttpUrl as _, ImageCache as _, ImageCacheConfig as _, ImageLoad as _,
        ImageLoadError as _, ImageLoadErrorKind as _, ImageRequest as _, ImageSource as _,
        Keep as _, LoadPriority as _, LoadServices as _, SharedPriority as _, StatusCode as _,
    };
    use flui_sdk::widgets::MatrixTransition as _;
    use flui_sdk::widgets::scene::{
        AppliedStep as _, DoubleTap as _, SceneController as _, SceneGestures as _,
        SceneInput as _, SceneReading as _, SceneRoute as _, SceneRules as _, SceneStep as _,
        SceneStretch as _,
    };
    use flui_sdk::widgets::{
        CollapsingHeader as _, CollapsingHeaderState as _, HeaderExtents as _,
        HeaderExtentsError as _, HeaderOrder as _,
    };
    use flui_sdk::widgets::{
        CopySelectionTextIntent as _, DragAnchor as _, DragCommands as _, Draggable as _,
        DropCommands as _, DropHover as _, DropTarget as _, PasteTextIntent as _,
    };
    use flui_sdk::widgets::{
        DiscreteEffect as _, IndefiniteEffect as _, PathEffect as _, RotateEffect as _, Speed as _,
        SymbolEffect as _,
    };
    use flui_sdk::widgets::{
        DismissDirection as _, DismissSide as _, DismissSideCallback as _, DismissThreshold as _,
        DismissThresholdError as _, DismissUpdateCallback as _, DismissUpdateDetails as _,
        Dismissible as _, DismissibleState as _, SwipeAction as _, SwipeActions as _,
        SwipeActionsError as _, SwipeActionsState as _, SwipeAlternative as _, SwipeEdge as _,
    };
    use flui_sdk::widgets::{
        PageIndicator as _, PageIndicatorState as _, PageIndicatorStyle as _,
        PageIndicatorStyleError as _,
    };
    use flui_sdk::widgets::{
        Reorder as _, ReorderCause as _, ReorderHandles as _, ReorderIntent as _,
        ReorderPreview as _, ReorderableGrid as _, ReorderableGridState as _, ReorderableItem as _,
        ReorderableList as _, ReorderableListState as _,
    };
    use flui_sdk::{
        geometry::{
            EdgeInsets as _, Lerp as _, Offset as _, Point as _, RRect as _, Rect as _, Size as _,
        },
        painting::{Alignment as _, styling::Color as _},
    };
}

/// Each curated item, and one type per whole-module re-export, is the facade's
/// own type: this fails to build if an SDK path becomes a wrapper, a newtype
/// or a different item of the same name.
#[test]
fn the_re_exports_are_the_facades_types() {
    let _: fn(flui::animation::AnimationController) -> flui_sdk::animation::AnimationController =
        |x| x;
    let _: fn(flui::animation::DrivenController) -> flui_sdk::animation::DrivenController = |x| x;
    let _: fn(flui::animation::AnimatedValue<f64>) -> flui_sdk::animation::AnimatedValue<f64> =
        |x| x;
    let _: fn(
        flui::animation::AnimatedValueView<f64>,
    ) -> flui_sdk::animation::AnimatedValueView<f64> = |x| x;
    let _: fn(flui::animation::AnimationRunFuture) -> flui_sdk::animation::AnimationRunFuture =
        |x| x;
    let _: fn(flui::animation::MotionSpec) -> flui_sdk::animation::MotionSpec = |x| x;
    let _: fn(flui::animation::Keyframes<f64>) -> flui_sdk::animation::Keyframes<f64> = |x| x;
    let _: fn(flui::foundation::ElementId) -> flui_sdk::foundation::ElementId = |x| x;
    let _: fn(flui::geometry::Rect) -> flui_sdk::geometry::Rect = |x| x;
    let _: fn(flui::painting::styling::Color) -> flui_sdk::painting::styling::Color = |x| x;
    let _: fn(flui::foundation::TextDirection) -> flui_sdk::foundation::TextDirection = |x| x;
    let _: fn(
        flui::foundation::memory::MemoryPressureLevel,
    ) -> flui_sdk::foundation::memory::MemoryPressureLevel = |x| x;
    let _: fn(flui::interaction::ContactEnd) -> flui_sdk::interaction::ContactEnd = |x| x;
    let _: fn(flui::interaction::TapRegionEvent) -> flui_sdk::interaction::TapRegionEvent = |x| x;
    let _: fn(flui::interaction::TapRegionGroup) -> flui_sdk::interaction::TapRegionGroup = |x| x;
    let _: fn(flui::view::RebuildHandle) -> flui_sdk::view::RebuildHandle = |x| x;
    let _: fn(flui::scheduler::PostFrameHandle) -> flui_sdk::scheduler::PostFrameHandle = |x| x;
    let _: fn(flui::view::dev_reload::ReloadWake) -> flui_sdk::view::dev_reload::ReloadWake = |x| x;
    let _: fn(flui::view::persist::SaveStatus) -> flui_sdk::view::persist::SaveStatus = |x| x;
    let _: fn(flui::widgets::Text) -> flui_sdk::widgets::Text = |x| x;

    let _: fn(flui::interaction::GestureEndReason) -> flui_sdk::interaction::GestureEndReason =
        |x| x;
    let _: fn(flui::interaction::DragDownDetails) -> flui_sdk::interaction::DragDownDetails = |x| x;
    let _: fn(flui::interaction::FocusCause) -> flui_sdk::interaction::FocusCause = |x| x;
    let _: fn(flui::interaction::FocusNode) -> flui_sdk::interaction::FocusNode = |x| x;
    let _: fn(
        flui::interaction::FocusNodeChangeCallback,
    ) -> flui_sdk::interaction::FocusNodeChangeCallback = |x| x;
    let _: fn(
        flui::interaction::FocusRequestOutcome,
    ) -> flui_sdk::interaction::FocusRequestOutcome = |x| x;
    let _: fn(flui::interaction::FocusScopeNode) -> flui_sdk::interaction::FocusScopeNode = |x| x;
    let _: fn(flui::interaction::GestureProfiles) -> flui_sdk::interaction::GestureProfiles = |x| x;
    let _: fn(flui::interaction::GestureSettings) -> flui_sdk::interaction::GestureSettings = |x| x;
    let _: fn(flui::interaction::GestureArena) -> flui_sdk::interaction::GestureArena = |x| x;
    let _: fn(flui::interaction::PrimaryContact) -> flui_sdk::interaction::PrimaryContact = |x| x;
    let _: fn(flui::interaction::GestureComposition) -> flui_sdk::interaction::GestureComposition =
        |x| x;
    let _: fn(flui::interaction::SequencedBranch) -> flui_sdk::interaction::SequencedBranch = |x| x;
    let _: fn(flui::interaction::drag::DragItem) -> flui_sdk::interaction::drag::DragItem = |x| x;
    let _: fn(flui::interaction::drag::DragAndDrop) -> flui_sdk::interaction::drag::DragAndDrop =
        |x| x;
    let _: fn(
        Box<dyn flui::interaction::drag::DropReceiver>,
    ) -> Box<dyn flui_sdk::interaction::drag::DropReceiver> = |x| x;
    let _: fn(flui::widgets::Draggable) -> flui_sdk::widgets::Draggable = |x| x;
    let _: fn(flui::interaction::MotionRole) -> flui_sdk::interaction::MotionRole = |x| x;
    let _: fn(flui::interaction::PanClaim) -> flui_sdk::interaction::PanClaim = |x| x;
    let _: fn(flui::interaction::PointerKindSet) -> flui_sdk::interaction::PointerKindSet = |x| x;
    let _: fn(
        flui::interaction::GestureSettingsProvider,
    ) -> flui_sdk::interaction::GestureSettingsProvider = |x| x;
    let _: fn(
        Box<dyn flui::interaction::GestureObserver>,
    ) -> Box<dyn flui_sdk::interaction::GestureObserver> = |x| x;
    let _: fn(flui::interaction::EventTime) -> flui_sdk::interaction::EventTime = |x| x;
    let _: fn(flui::interaction::AxisLock) -> flui_sdk::interaction::AxisLock = |x| x;
    let _: fn(flui::interaction::TransformLock) -> flui_sdk::interaction::TransformLock = |x| x;
    let _: fn(flui::interaction::SwipeStart) -> flui_sdk::interaction::SwipeStart = |x| x;
    let _: fn(
        flui::interaction::SwipeGestureRecognizer,
    ) -> flui_sdk::interaction::SwipeGestureRecognizer = |x| x;
    let _: fn(
        Box<dyn flui::interaction::GestureRecognizer>,
    ) -> Box<dyn flui_sdk::interaction::GestureRecognizer> = |x| x;
    let _: fn(flui::widgets::RecognizerContext) -> flui_sdk::widgets::RecognizerContext = |x| x;
    let _: fn(flui::platform::SystemPreferences) -> flui_sdk::platform::SystemPreferences = |x| x;
    let _: fn(flui::platform::MotionPreference) -> flui_sdk::platform::MotionPreference = |x| x;
    let _: fn(flui::platform::DurationScale) -> flui_sdk::platform::DurationScale = |x| x;
    let _: fn(flui::platform::TextWeightPreference) -> flui_sdk::platform::TextWeightPreference =
        |x| x;
    let _: fn(flui::platform::GesturePreferences) -> flui_sdk::platform::GesturePreferences = |x| x;
    let _: fn(flui::platform::NativeMouseGeometry) -> flui_sdk::platform::NativeMouseGeometry =
        |x| x;
    let _: fn(flui::platform::NativeTouchGeometry) -> flui_sdk::platform::NativeTouchGeometry =
        |x| x;
    let _: fn(flui::platform::WheelPreferences) -> flui_sdk::platform::WheelPreferences = |x| x;
    let _: fn(flui::platform::WheelStep) -> flui_sdk::platform::WheelStep = |x| x;
    let _: fn(flui::platform::SrgbColor) -> flui_sdk::platform::SrgbColor = |x| x;
    let _: fn(flui::platform::ScrollBarPreferences) -> flui_sdk::platform::ScrollBarPreferences =
        |x| x;
    let _: fn(flui::platform::ScrollBarVisibility) -> flui_sdk::platform::ScrollBarVisibility =
        |x| x;
    let _: fn(flui::platform::ScrollTrackClick) -> flui_sdk::platform::ScrollTrackClick = |x| x;
    let _: fn(flui::platform::InvalidPreference) -> flui_sdk::platform::InvalidPreference = |x| x;
    let _: fn(flui::platform::TargetPlatform) -> flui_sdk::platform::TargetPlatform = |x| x;
    let _: fn(flui::platform::HapticFeedback) -> flui_sdk::platform::HapticFeedback = |x| x;
    let _: fn(flui::painting::Canvas) -> flui_sdk::painting::Canvas = |x| x;
    let _: fn(flui::painting::SemanticsRegion) -> flui_sdk::painting::SemanticsRegion = |x| x;
    let _: fn(flui::painting::SemanticsRegionKey) -> flui_sdk::painting::SemanticsRegionKey = |x| x;
    let _: fn(flui::painting::DrawOp) -> flui_sdk::painting::DrawOp = |x| x;
    let _: fn(flui::painting::PaintValue<f64>) -> flui_sdk::painting::PaintValue<f64> = |x| x;
    let _: fn(flui::painting::LiveValue<f64>) -> flui_sdk::painting::LiveValue<f64> = |x| x;
    let _: fn(
        flui::foundation::SharedListenable<()>,
    ) -> flui_sdk::foundation::SharedListenable<()> = |x| x;
    let _: fn(flui::painting::PaintRecord<(f64,)>) -> flui_sdk::painting::PaintRecord<(f64,)> =
        |x| x;
    let _: fn(flui::painting::RecordField<0>) -> flui_sdk::painting::RecordField<0> = |x| x;
    let _: fn(flui::painting::scene3d::Scene3d) -> flui_sdk::painting::scene3d::Scene3d = |x| x;
    let _: fn(flui::painting::scene3d::SceneHit) -> flui_sdk::painting::scene3d::SceneHit = |x| x;
    let _: fn(flui::painting::BlurSigma) -> flui_sdk::painting::BlurSigma = |x| x;
    let _: fn(flui::painting::BoxShadowSide) -> flui_sdk::painting::BoxShadowSide = |x| x;
    let _: fn(flui::painting::EdgePlacement) -> flui_sdk::painting::EdgePlacement = |x| x;
    let _: fn(flui::painting::styling::Shadow) -> flui_sdk::painting::styling::Shadow = |x| x;
    let _: fn(
        flui::painting::typography::TextDecoration,
    ) -> flui_sdk::painting::typography::TextDecoration = |x| x;
    let _: fn(
        flui::painting::typography::TextDecorationLines,
    ) -> flui_sdk::painting::typography::TextDecorationLines = |x| x;
    let _: fn(
        flui::painting::typography::TextDecorationStyle,
    ) -> flui_sdk::painting::typography::TextDecorationStyle = |x| x;
    let _: fn(
        flui::painting::typography::TextDecorationSkipInk,
    ) -> flui_sdk::painting::typography::TextDecorationSkipInk = |x| x;
    let _: fn(
        flui::painting::typography::DecorationThickness,
    ) -> flui_sdk::painting::typography::DecorationThickness = |x| x;
    let _: fn(flui::painting::TextSizing) -> flui_sdk::painting::TextSizing = |x| x;
    let _: fn(flui::platform::Brightness) -> flui_sdk::platform::Brightness = |x| x;
    let _: fn(flui::platform::InvalidLocale) -> flui_sdk::platform::InvalidLocale = |x| x;
    let _: fn(flui::platform::TargetPlatform) -> flui_sdk::platform::TargetPlatform = |x| x;
    let _: fn(flui::rendering::RenderUpdateImpact) -> flui_sdk::rendering::RenderUpdateImpact =
        |x| x;
    let _: fn(flui::rendering::RenderError) -> flui_sdk::rendering::RenderError = |x| x;
    let _: fn(flui::rendering::RenderResult<()>) -> flui_sdk::rendering::RenderResult<()> = |x| x;
    let _: fn(flui::rendering::BoxConstraints) -> flui_sdk::rendering::BoxConstraints = |x| x;
    let _: fn(flui::rendering::HitTestBehavior) -> flui_sdk::rendering::HitTestBehavior = |x| x;
    let _: fn(flui::rendering::BoxProtocol) -> flui_sdk::rendering::BoxProtocol = |x| x;
    let _: fn(
        flui::rendering::objects::SurfaceOutline,
    ) -> flui_sdk::rendering::objects::SurfaceOutline = |x| x;
    let _: fn(
        flui::rendering::objects::RenderPhysicalModel,
    ) -> flui_sdk::rendering::objects::RenderPhysicalModel = |x| x;
    let _: fn(
        flui::rendering::objects::TranslationFraction,
    ) -> flui_sdk::rendering::objects::TranslationFraction = |x| x;
    let _: fn(flui::rendering::objects::StackFit) -> flui_sdk::rendering::objects::StackFit = |x| x;
    let _: fn(flui::rendering::objects::WheelShape) -> flui_sdk::rendering::objects::WheelShape =
        |x| x;
    let _: fn(
        flui::rendering::objects::FocusRingStyle,
    ) -> flui_sdk::rendering::objects::FocusRingStyle = |x| x;
    let _: fn(
        flui::rendering::TableCellVerticalAlignment,
    ) -> flui_sdk::rendering::TableCellVerticalAlignment = |x| x;
    let _: fn(
        Box<dyn flui::rendering::MultiChildLayoutDelegate>,
    ) -> Box<dyn flui_sdk::rendering::MultiChildLayoutDelegate> = |x| x;
    let _: fn(
        Box<dyn flui::painting::CustomPainter>,
    ) -> Box<dyn flui_sdk::painting::CustomPainter> = |x| x;
    let _: fn(flui::interaction::ButtonChange) -> flui_sdk::interaction::ButtonChange = |x| x;
    let _: fn(flui::interaction::MultiTapCount) -> flui_sdk::interaction::MultiTapCount = |x| x;
    let _: fn(flui::semantics::SemanticsRole) -> flui_sdk::semantics::SemanticsRole = |x| x;
    let _: fn(flui::semantics::Toggled) -> flui_sdk::semantics::Toggled = |x| x;
    let _: fn(flui::semantics::NumericRange) -> flui_sdk::semantics::NumericRange = |x| x;
}

/// The unstable input surface a package opts into with `unstable-input`:
/// each item resolves and is the owning crate's own. Compared with the owning
/// crates rather than the facade, whose dev edge here stays without the
/// feature so the workspace's doctests keep checking that the facade hides
/// these modules by default. CI's per-feature test pass builds this.
#[cfg(feature = "unstable-input")]
#[expect(
    unused_imports,
    reason = "each import only has to resolve; nothing here is used"
)]
mod measured_unstable {
    use flui_sdk::interaction::{HapticObserver as _, HapticsHandle as _};
    use flui_sdk::platform::haptics::{
        ControlPoint as _, HapticCapabilities as _, HapticEvent as _, HapticOutcome as _,
        HapticPattern as _, HapticPatternBuilder as _, HapticPatternError as _, HapticRequest as _,
        HapticTicket as _, HapticTiming as _, Intensity as _, ParameterCurve as _,
        PatternPlayback as _, Sharpness as _, UnitRangeError as _,
    };
    use flui_sdk::platform::input_capabilities::{Availability as _, InputCapabilities as _};
}

#[cfg(feature = "unstable-input")]
#[test]
fn the_unstable_input_re_exports_are_the_owning_crates_types() {
    let _: fn(
        flui_platform::input::capabilities::InputCapabilities,
    ) -> flui_sdk::platform::input_capabilities::InputCapabilities = |x| x;
    let _: fn(flui_platform::Availability) -> flui_sdk::platform::input_capabilities::Availability =
        |x| x;
    let _: fn(flui_platform::haptics::HapticPattern) -> flui_sdk::platform::haptics::HapticPattern =
        |x| x;
    let _: fn(flui_platform::haptics::HapticRequest) -> flui_sdk::platform::haptics::HapticRequest =
        |x| x;
    let _: fn(flui_platform::haptics::HapticOutcome) -> flui_sdk::platform::haptics::HapticOutcome =
        |x| x;
    let _: fn(flui_interaction::haptics::HapticsHandle) -> flui_sdk::interaction::HapticsHandle =
        |x| x;
    let _: fn(flui_interaction::haptics::HapticObserver) -> flui_sdk::interaction::HapticObserver =
        |x| x;
}

/// Every line of `src/lib.rs` that declares public surface, trimmed and sorted.
///
/// Any `pub` item counts, not only `pub use` and `pub mod`, and so does
/// `#[macro_export]`. Because the list compares whole lines, a re-export must
/// name one item per line: a brace group spread over lines shows up as its
/// `pub use x::{` line, which is not in the list.
fn declared_surface() -> Vec<&'static str> {
    let mut lines: Vec<&str> = include_str!("../src/lib.rs")
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("pub ") || line.starts_with("#[macro_export]"))
        .collect();
    lines.sort_unstable();
    lines
}

/// Adding an item to the SDK is a decision (ADR-0088 §4 caps the Evolving
/// surface), so it changes this list in the same change.
#[test]
fn the_public_surface_is_the_measured_list() {
    let pinned = [
        "pub mod animation {",
        "pub mod capability {",
        "pub mod drag {",
        "pub mod haptics {",
        "pub mod hooks {",
        "pub mod images {",
        "pub mod input_capabilities {",
        "pub mod interaction {",
        "pub mod objects {",
        "pub mod painting {",
        "pub mod pipeline {",
        "pub mod platform {",
        "pub mod rendering {",
        "pub mod scheduler {",
        "pub mod semantics {",
        "pub mod text_input {",
        "pub mod text_store {",
        "pub mod view {",
        "pub use flui_animation::*;",
        "pub use flui_assets::ImageCache;",
        "pub use flui_assets::ImageCacheConfig;",
        "pub use flui_assets::ImageLoad;",
        "pub use flui_assets::ImageLoadError;",
        "pub use flui_assets::ImageLoadErrorKind;",
        "pub use flui_assets::ImageSource;",
        "pub use flui_assets::LoadPriority;",
        "pub use flui_assets::LoadServices;",
        "pub use flui_assets::SharedPriority;",
        "pub use flui_foundation as foundation;",
        "pub use flui_foundation::geometry;",
        "pub use flui_interaction::drag::AllowedActions;",
        "pub use flui_interaction::drag::Autoscroll;",
        "pub use flui_interaction::drag::DragAndDrop;",
        "pub use flui_interaction::drag::DragError;",
        "pub use flui_interaction::drag::DragIdentity;",
        "pub use flui_interaction::drag::DragItem;",
        "pub use flui_interaction::drag::DragObserver;",
        "pub use flui_interaction::drag::DragOutcome;",
        "pub use flui_interaction::drag::DragPoint;",
        "pub use flui_interaction::drag::DragReach;",
        "pub use flui_interaction::drag::DragSession;",
        "pub use flui_interaction::drag::DragStart;",
        "pub use flui_interaction::drag::DragTrigger;",
        "pub use flui_interaction::drag::DragView;",
        "pub use flui_interaction::drag::DropReceiver;",
        "pub use flui_interaction::drag::DropReceiverSlot;",
        "pub use flui_interaction::drag::MoveOutcome;",
        "pub use flui_interaction::drag::SpringLoading;",
        "pub use flui_interaction::events::PointerEvent;",
        "pub use flui_interaction::events::PointerEventExt;",
        "pub use flui_interaction::focus::FocusCause;",
        "pub use flui_interaction::focus::FocusNode;",
        "pub use flui_interaction::focus::FocusNodeChangeCallback;",
        "pub use flui_interaction::focus::FocusRequestOutcome;",
        "pub use flui_interaction::focus::FocusScopeNode;",
        "pub use flui_interaction::gesture::ArenaMembership;",
        "pub use flui_interaction::gesture::AxisLock;",
        "pub use flui_interaction::gesture::BeginContactError;",
        "pub use flui_interaction::gesture::CancelOutcome;",
        "pub use flui_interaction::gesture::CompositionBranch;",
        "pub use flui_interaction::gesture::CompositionError;",
        "pub use flui_interaction::gesture::CompositionKind;",
        "pub use flui_interaction::gesture::ContactEnd;",
        "pub use flui_interaction::gesture::ContactId;",
        "pub use flui_interaction::gesture::ContactSnapshot;",
        "pub use flui_interaction::gesture::ContestCancel;",
        "pub use flui_interaction::gesture::DownTake;",
        "pub use flui_interaction::gesture::DragDownDetails;",
        "pub use flui_interaction::gesture::DragEndDetails;",
        "pub use flui_interaction::gesture::GestureArena;",
        "pub use flui_interaction::gesture::GestureArenaEntry;",
        "pub use flui_interaction::gesture::GestureArenaMember;",
        "pub use flui_interaction::gesture::GestureBranches;",
        "pub use flui_interaction::gesture::GestureComposition;",
        "pub use flui_interaction::gesture::GestureContest;",
        "pub use flui_interaction::gesture::GestureDisposition;",
        "pub use flui_interaction::gesture::GestureEndReason;",
        "pub use flui_interaction::gesture::GestureObservation;",
        "pub use flui_interaction::gesture::GestureObserver;",
        "pub use flui_interaction::gesture::GestureProfiles;",
        "pub use flui_interaction::gesture::GestureRecognizer;",
        "pub use flui_interaction::gesture::GestureSettings;",
        "pub use flui_interaction::gesture::GestureSettingsProvider;",
        "pub use flui_interaction::gesture::MotionRole;",
        "pub use flui_interaction::gesture::MultiTapCount;",
        "pub use flui_interaction::gesture::MultiTapCountError;",
        "pub use flui_interaction::gesture::ObservedComposition;",
        "pub use flui_interaction::gesture::ObservedMember;",
        "pub use flui_interaction::gesture::ObserverHandle;",
        "pub use flui_interaction::gesture::PanClaim;",
        "pub use flui_interaction::gesture::PhysicalEdge;",
        "pub use flui_interaction::gesture::PointerGestures;",
        "pub use flui_interaction::gesture::PrimaryContact;",
        "pub use flui_interaction::gesture::RejectionReason;",
        "pub use flui_interaction::gesture::SequencedBranch;",
        "pub use flui_interaction::gesture::SwipeDetails;",
        "pub use flui_interaction::gesture::SwipeGestureRecognizer;",
        "pub use flui_interaction::gesture::SwipeStart;",
        "pub use flui_interaction::gesture::TransformLock;",
        "pub use flui_interaction::gesture::cancel_all;",
        "pub use flui_interaction::haptics::HapticObserver;",
        "pub use flui_interaction::haptics::HapticsHandle;",
        "pub use flui_interaction::ids::PointerId;",
        "pub use flui_interaction::pointer::HitTestBehavior;",
        "pub use flui_interaction::pointer::PointerDispatch;",
        "pub use flui_interaction::pointer::TapContactId;",
        "pub use flui_interaction::pointer::TapOrigin;",
        "pub use flui_interaction::pointer::TapPhase;",
        "pub use flui_interaction::pointer::TapRegionEvent;",
        "pub use flui_interaction::pointer::TapRegionGroup;",
        "pub use flui_interaction::pointer::TapSide;",
        "pub use flui_interaction::text_input::ClipboardBackend;",
        "pub use flui_interaction::text_input::ClipboardCapability;",
        "pub use flui_interaction::text_input::ClipboardHandle;",
        "pub use flui_interaction::text_input::CompositionLedger;",
        "pub use flui_interaction::text_input::EditGeneration;",
        "pub use flui_interaction::text_input::LockArbiter;",
        "pub use flui_interaction::text_input::PrimaryClaim;",
        "pub use flui_interaction::text_input::PrimaryClaimId;",
        "pub use flui_interaction::text_input::PrimaryClaims;",
        "pub use flui_interaction::text_input::PrimarySelectionBackend;",
        "pub use flui_interaction::text_input::PrimarySelectionCapability;",
        "pub use flui_interaction::text_input::PrimarySelectionHandle;",
        "pub use flui_interaction::text_input::SelectionText;",
        "pub use flui_interaction::text_input::committed_text;",
        "pub use flui_layer::LayerTree;",
        "pub use flui_layer::Scene;",
        "pub use flui_layer::SceneError;",
        "pub use flui_layer::{ColorTrack, CubicBezier, CubicBezierTrack, MotionTrack};",
        "pub use flui_layer::{LineFigure, LineTrack, LitLine, LitPart, PhaseKeys, PhaseLeg};",
        "pub use flui_layer::{RepeatTrack, TrackError, TrackTime, TransformTrack};",
        "pub use flui_objects::CarouselLayout;",
        "pub use flui_objects::CrossAxisAlignment;",
        "pub use flui_objects::FloatingHeaderSnapConfiguration;",
        "pub use flui_objects::FocusRingStyle;",
        "pub use flui_objects::HitShape;",
        "pub use flui_objects::MainAxisAlignment;",
        "pub use flui_objects::MainAxisSize;",
        "pub use flui_objects::OverflowBarAlignment;",
        "pub use flui_objects::StackFit;",
        "pub use flui_objects::TrackSize;",
        "pub use flui_objects::WheelDiameterRatio;",
        "pub use flui_objects::WheelItemExtent;",
        "pub use flui_objects::WheelMagnification;",
        "pub use flui_objects::WheelOffAxisFraction;",
        "pub use flui_objects::WheelOpacity;",
        "pub use flui_objects::WheelParameterError;",
        "pub use flui_objects::WheelPerspective;",
        "pub use flui_objects::WheelShape;",
        "pub use flui_objects::WheelSqueeze;",
        "pub use flui_objects::{RenderPhysicalModel, SurfaceOutline, TranslationFraction};",
        "pub use flui_painting::Alignment;",
        "pub use flui_painting::AlignmentDirectional;",
        "pub use flui_painting::AlignmentGeometry;",
        "pub use flui_painting::AreaMesh;",
        "pub use flui_painting::AreaMeshBuilder;",
        "pub use flui_painting::AreaMeshError;",
        "pub use flui_painting::BlurSigma;",
        "pub use flui_painting::BoxShadowSide;",
        "pub use flui_painting::Canvas;",
        "pub use flui_painting::DisplayList;",
        "pub use flui_painting::DrawOp;",
        "pub use flui_painting::EdgePlacement;",
        "pub use flui_painting::LineMark;",
        "pub use flui_painting::LineMesh;",
        "pub use flui_painting::LineMeshBuilder;",
        "pub use flui_painting::LineMeshError;",
        "pub use flui_painting::LinePattern;",
        "pub use flui_painting::LinePatternError;",
        "pub use flui_painting::LineStroke;",
        "pub use flui_painting::LineWidth;",
        "pub use flui_painting::LiveValue;",
        "pub use flui_painting::PaintField;",
        "pub use flui_painting::PaintRecord;",
        "pub use flui_painting::PaintSource;",
        "pub use flui_painting::PaintValue;",
        "pub use flui_painting::RecordField;",
        "pub use flui_painting::ShapedParagraph;",
        "pub use flui_painting::TextConstraints;",
        "pub use flui_painting::TextPainter;",
        "pub use flui_painting::TextSizing;",
        "pub use flui_painting::TextSizingKind;",
        "pub use flui_painting::WidthStops;",
        "pub use flui_painting::WidthStopsError;",
        "pub use flui_painting::paint::DecodedImage;",
        "pub use flui_painting::paint::ImageRequest;",
        "pub use flui_painting::{paint, scene3d, styling, typography};",
        "pub use flui_platform::AdmissionError;",
        "pub use flui_platform::Availability;",
        "pub use flui_platform::Brightness;",
        "pub use flui_platform::ClipboardEntryId;",
        "pub use flui_platform::ClipboardError;",
        "pub use flui_platform::ClipboardExpiry;",
        "pub use flui_platform::ClipboardExpiryError;",
        "pub use flui_platform::ClipboardRead;",
        "pub use flui_platform::ClipboardWrite;",
        "pub use flui_platform::Concealment;",
        "pub use flui_platform::DurationScale;",
        "pub use flui_platform::EventTime;",
        "pub use flui_platform::ExpiryClearing;",
        "pub use flui_platform::GesturePreferences;",
        "pub use flui_platform::HapticFeedback;",
        "pub use flui_platform::HostNotice;",
        "pub use flui_platform::HourCycle;",
        "pub use flui_platform::InvalidLocale;",
        "pub use flui_platform::InvalidPreference;",
        "pub use flui_platform::InvalidRegionalFormat;",
        "pub use flui_platform::Locale;",
        "pub use flui_platform::MeasurementSystem;",
        "pub use flui_platform::MotionPreference;",
        "pub use flui_platform::NativeMouseGeometry;",
        "pub use flui_platform::NativeTouchGeometry;",
        "pub use flui_platform::NumberingSystem;",
        "pub use flui_platform::RegionOverride;",
        "pub use flui_platform::RegionalFormats;",
        "pub use flui_platform::ScrollBarPreferences;",
        "pub use flui_platform::ScrollBarVisibility;",
        "pub use flui_platform::ScrollTrackClick;",
        "pub use flui_platform::SessionEndBlock;",
        "pub use flui_platform::SessionEndRequest;",
        "pub use flui_platform::SrgbColor;",
        "pub use flui_platform::SubmitError;",
        "pub use flui_platform::SystemPreferences;",
        "pub use flui_platform::SystemUiOverlayStyle;",
        "pub use flui_platform::TargetPlatform;",
        "pub use flui_platform::TextWeightPreference;",
        "pub use flui_platform::Unsupported;",
        "pub use flui_platform::UnsupportedReason;",
        "pub use flui_platform::Weekday;",
        "pub use flui_platform::WheelPreferences;",
        "pub use flui_platform::WheelStep;",
        "pub use flui_platform::WindowMode;",
        "pub use flui_platform::WindowState;",
        "pub use flui_platform::capability::AbandonedReason;",
        "pub use flui_platform::capability::Activity;",
        "pub use flui_platform::capability::ActivityResult;",
        "pub use flui_platform::capability::Capability;",
        "pub use flui_platform::capability::CapabilityProvider;",
        "pub use flui_platform::capability::CapabilityRegistrar;",
        "pub use flui_platform::capability::Completion;",
        "pub use flui_platform::capability::CompletionSource;",
        "pub use flui_platform::capability::DataRefused;",
        "pub use flui_platform::capability::IntentFrame;",
        "pub use flui_platform::capability::InvalidResultKey;",
        "pub use flui_platform::capability::JniFrame;",
        "pub use flui_platform::capability::MainThreadRefused;",
        "pub use flui_platform::capability::OwnerPoster;",
        "pub use flui_platform::capability::OwnerRetired;",
        "pub use flui_platform::capability::Plugin;",
        "pub use flui_platform::capability::ProviderContext;",
        "pub use flui_platform::capability::Resolver;",
        "pub use flui_platform::capability::ResultCode;",
        "pub use flui_platform::capability::ResultIntent;",
        "pub use flui_platform::capability::ResultKey;",
        "pub use flui_platform::capability::ResultOutcome;",
        "pub use flui_platform::capability::ResultRefused;",
        "pub use flui_platform::capability::ResultRequest;",
        "pub use flui_platform::capability::ResultTicket;",
        "pub use flui_platform::capability::ResultToken;",
        "pub use flui_platform::capability::RuntimeCaches;",
        "pub use flui_platform::capability::RuntimeCachesCapability;",
        "pub use flui_platform::capability::WindowRef;",
        "pub use flui_platform::haptics::ControlPoint;",
        "pub use flui_platform::haptics::HapticCapabilities;",
        "pub use flui_platform::haptics::HapticEvent;",
        "pub use flui_platform::haptics::HapticOutcome;",
        "pub use flui_platform::haptics::HapticPattern;",
        "pub use flui_platform::haptics::HapticPatternBuilder;",
        "pub use flui_platform::haptics::HapticPatternError;",
        "pub use flui_platform::haptics::HapticRequest;",
        "pub use flui_platform::haptics::HapticTicket;",
        "pub use flui_platform::haptics::HapticTiming;",
        "pub use flui_platform::haptics::Intensity;",
        "pub use flui_platform::haptics::ParameterCurve;",
        "pub use flui_platform::haptics::PatternPlayback;",
        "pub use flui_platform::haptics::Sharpness;",
        "pub use flui_platform::haptics::UnitRangeError;",
        "pub use flui_platform::http::Http;",
        "pub use flui_platform::http::HttpCapability;",
        "pub use flui_platform::http::HttpError;",
        "pub use flui_platform::http::HttpRequest;",
        "pub use flui_platform::http::HttpResponse;",
        "pub use flui_platform::http::HttpUrl;",
        "pub use flui_platform::http::Keep;",
        "pub use flui_platform::http::StatusCode;",
        "pub use flui_platform::input::capabilities::InputCapabilities;",
        "pub use flui_platform::input::capabilities::PointerKindSet;",
        "pub use flui_platform::input::pointer::ButtonChange;",
        "pub use flui_platform::input::pointer::PointerKind;",
        "pub use flui_platform::text::store::Autofill;",
        "pub use flui_platform::text::store::Capitalization;",
        "pub use flui_platform::text::store::Correction;",
        "pub use flui_platform::text::store::EnterAction;",
        "pub use flui_platform::text::store::NumberFormat;",
        "pub use flui_platform::text::store::TextInputOptions;",
        "pub use flui_platform::text::store::TextInputPurpose;",
        "pub use flui_platform::transfer::TransferActions;",
        "pub use flui_rendering::constraints::BoxConstraints;",
        "pub use flui_rendering::delegates::CustomPaintContext;",
        "pub use flui_rendering::delegates::CustomPainter;",
        "pub use flui_rendering::delegates::FlowDelegate;",
        "pub use flui_rendering::delegates::FlowPaintingContext;",
        "pub use flui_rendering::delegates::InkMotion;",
        "pub use flui_rendering::delegates::MultiChildLayoutContext;",
        "pub use flui_rendering::delegates::MultiChildLayoutDelegate;",
        "pub use flui_rendering::delegates::PainterLanguage;",
        "pub use flui_rendering::delegates::SingleChildLayoutDelegate;",
        "pub use flui_rendering::layout;",
        "pub use flui_rendering::parent_data::TableCellVerticalAlignment;",
        "pub use flui_rendering::pipeline::PAINT_PANIC_REPORT_BOUND;",
        "pub use flui_rendering::pipeline::PaintPanic;",
        "pub use flui_rendering::pipeline::PaintPanicSite;",
        "pub use flui_rendering::pipeline::TakenPaintPanics;",
        "pub use flui_rendering::pipeline::TextContextHandle;",
        "pub use flui_rendering::protocol::BoxProtocol;",
        "pub use flui_rendering::traits::{PaintTransform, TransformMotion};",
        "pub use flui_rendering::view::ScrollDirection;",
        "pub use flui_rendering::{RenderError, RenderResult, RenderUpdateImpact};",
        "pub use flui_scheduler::AsyncDriver;",
        "pub use flui_scheduler::FrameWaker;",
        "pub use flui_scheduler::Instant;",
        "pub use flui_scheduler::PostFrameHandle;",
        "pub use flui_scheduler::TaskToken;",
        "pub use flui_scheduler::TimerHandle;",
        "pub use flui_semantics::AutoComplete;",
        "pub use flui_semantics::CellPosition;",
        "pub use flui_semantics::Current;",
        "pub use flui_semantics::HasPopup;",
        "pub use flui_semantics::HeadingLevel;",
        "pub use flui_semantics::Invalid;",
        "pub use flui_semantics::LiveSetting;",
        "pub use flui_semantics::NumericRange;",
        "pub use flui_semantics::NumericRangeError;",
        "pub use flui_semantics::SemanticsAnchor;",
        "pub use flui_semantics::SemanticsConfiguration;",
        "pub use flui_semantics::SemanticsRegion;",
        "pub use flui_semantics::SemanticsRegionKey;",
        "pub use flui_semantics::SemanticsRole;",
        "pub use flui_semantics::SetSize;",
        "pub use flui_semantics::SortDirection;",
        "pub use flui_semantics::TableShape;",
        "pub use flui_semantics::TextSelection;",
        "pub use flui_semantics::Toggled;",
        "pub use flui_view::*;",
        "pub use flui_widgets as widgets;",
        "pub use plugin_pipeline::DestructorPanic;",
        "pub use plugin_pipeline::PluginFrameError;",
        "pub use plugin_pipeline::PluginPipeline;",
    ];
    assert_eq!(declared_surface(), pinned);
}
