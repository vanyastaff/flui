# ADR-0577: A native view lies under the window's surface and shows through a hole the frame cuts for it

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:**
  [ADR-0469](ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)
  §3 in part: a window that shows a native view takes a premultiplied surface too, so the mode is
  chosen again when the first view mounts and when the last one goes; and
  [ADR-0255](ADR-0255-mobile-and-web-hosts.md) decision 16 for the order of elements in such a window
- **Related:** [ADR-0255](ADR-0255-mobile-and-web-hosts.md) §9 (the Activity Android needs first),
  [ADR-0286](ADR-0286-window-chrome-regions-answer-the-system-hit-test.md) (regions that answer the
  system's hit test), [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the retained scene), [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (one raster executor), [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (motion the raster side samples), [ADR-0500](ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md)
  (a window composed of layers on Windows), [ADR-0152](ADR-0152-capability-seam-revised.md) (capability
  crates hold no window)

## Context and problem statement

A web page, a map and a protected video cannot be drawn by FLUI: the system gives a view, not
pixels. Such a view has to stand inside the interface: it scrolls with the page, a menu opens over
it, a dialog dims it, it takes presses and the keyboard, and a screen reader walks into it.

FLUI draws a window on one GPU surface, on a raster thread on Windows, Wayland and X11. What is known of
the ways others took:

| Way | Who | What it costs |
|---|---|---|
| The view is drawn into a texture | Flutter's texture layer on Android | "Janky during quick scrolling"; a `SurfaceView` loses accessibility, the magnifier breaks ([Flutter](https://docs.flutter.dev/platform-integration/android/platform-views)) |
| The interface is split into a surface under the view and one over it | Flutter's hybrid composition and HCPP; its web build | On Android the raster thread is merged into the platform thread, or Android 14 with Vulkan is needed (same page). On the Web each overlay costs memory and time, and a browser allows few ([`HtmlElementView`](https://api.flutter.dev/flutter/widgets/HtmlElementView-class.html)) |
| The view lies over the interface | a child window; Compose's `placedAsOverlay` | Nothing of the interface can lie on it |
| The view lies under the interface, which leaves a hole | Compose Multiplatform on iOS, by default | Glass of the system samples what is behind the window and not the interface |

The question: where does a native view lie relative to what FLUI draws, who places it in step with
the frame, and who takes its presses?

## Decision drivers

- Anything of the interface can lie over a view: a menu, a shadow, a rounded corner, with antialiased
  edges.
- The view and the hole move in one composition where the system can say so.
- A window without a native view pays nothing: no alpha, no extra surface, no extra pass.
- One mechanism on every host, so that a page behaves alike and headless tests hold it.
- A press belongs to what the user sees at the point, by the same hit test the rest of the page uses.
- The frame path stays synchronous, and no host call runs under a borrow of a runtime.
- What a system cannot do is a typed answer, not a view shown in the wrong place.

## Considered options

1. **One surface with holes, the views under it.**
2. **The interface split into surfaces around each view.**
3. **The view as a texture.**
4. **The view over the interface.**

## Decision

Chosen option: 1, because it is the only one where the interface lies over a view with no second
surface, and the compositor shows the view's own frames with no frame of ours.

### §1. The view is a draw of a picture

`Canvas::draw_native_view` records `DrawOp::NativeView`: a `NativeViewId` and the rectangle it stands in. The id is minted by the window
and never reused. `RenderNativeView` paints it over its child, the placeholder, and `flui_widgets::NativeView` mounts it, on every host alike.
The clips, the transforms, the opacities and the tracks above it are the scene's as for any draw, and what is painted after it lies over it.

Its footprint is the hole's, so a view that moves damages where it was and where it is. A new frame of the view's own content
damages nothing: FLUI does not hear of it.

A view is **placed** in a frame when it has an area, some of it is inside the window and its clips, it is
`Ready` (§5: the draw is recorded from then on), the surface can show it (§3) and the host can give it its transform (§4). The thread that
draws the frame decides. A view that is not placed is hidden with that frame and no hole is cut: the placeholder, which is painted in every
frame, is seen, so no frame shows neither. `NativeViewEvent::Placed` and `NativeViewEvent::NotPlaced(reason)` tell the widget
once the frame settled, which stops the placeholder's animations while the view hides them and changes nothing else. Two places in the scene
are never placed: the surface of a popup (ADR-0536), and under a perspective, a filter, a shader mask or a blend mode other than `SrcOver`,
since each draws what is under it aside and brings it back changed, and nothing of ours reaches the view's pixels. A view drawn twice is placed
where it is painted last, and only that drawing cuts a hole.

### §2. The hole

The draw is a rectangle in `BlendMode::DstOut` under its clips, at its opacity. What was drawn under it goes, alpha included, with the
coverage of the clip's own edge. The hole is all that shapes the view: the host gives it a transform and cuts it to one rectangle (`visible`, §4),
and knows no corner, path or opacity. That rectangle, out to whole pixels, is the draw's footprint too.

**In a window that shows its backdrop** (`SceneBackground::Transparent`, the default on Windows 11) there is
no page to cut, and the view would show whole behind its corners. So a frame first fills each placed view's
footprint with the background's opaque `fallback`: a corner of the view shows that colour where the page
paints nothing.

**In a group drawn aside** (an opacity `a` over several children, a clip that needs a mask) the pixels under
the group are in another target. One texture cannot say both how much of the page the group hides and how
much of the view shows in it, so the group is recorded as two layers:
- `covered`, with the view drawn as opaque black: its alpha is how much the group hides, the view included;
- `drawn`, with the view as a hole: its alpha is how much of it is the interface.

They are composited with fixed blend states and one clip coverage: the target, colour and alpha, times
`1 - a·covered.a` (`DstOut`), and then plus `a·drawn` (`Plus`). The page keeps `1 - a·covered.a` of its colour and
the view shows with `a·(covered.a - drawn.a)` over an opaque page, which is what the group would be if the view were a
picture in it, at every coverage and opacity, for what lies over the view in the group too. The sum never passes one, so nothing is clamped.
Colour comes from `drawn` alone, so a shape with a blend mode that reads what is under it does the same in a group as in the window. Two modes
are the exception, `SrcOut` and `Xor`, which draw less where there is more under them: over a view in a group `covered` keeps less of the shape than
`drawn` has, so the shape's colour is added to a page that was not taken away for it, and clamps.

A group inside a group is recorded as two layers in the outer `drawn` and as one in the outer `covered`, so an item under `k` such groups
is drawn `k + 1` times. Only a group that is drawn aside anyway and holds a placed view pays, for a second target of
the group's own box, and for as long as it fades.

What a compositor under us still rules out, and the widget says:
- glass over a view shows its tint over a sharp view, and a blend mode that reads the pixels under it reads
  none where the view is;
- a readback of the window (a screenshot of a test) has the hole and not the view.

### §3. The surface keeps alpha while a view is mounted

The window's `SurfaceTarget` answers for its views: `native_view_layer()` is `None` while it holds none, and otherwise says what it does with them.
The thread that presents asks before each frame it draws. No command to that thread and no field of a frame carries the answer, so none can come late.
A view that scrolls out of a list and back is mounted all the while and changes nothing of the surface. While the answer is `Some`, the slot takes:
- the alpha mode `PreMultiplied`. A held swap chain cannot change its mode on DX12, but there the window's
  chain is a composition chain and the slot makes a new one on a new layer, which the window shows once it
  holds a frame (ADR-0500); elsewhere the held surface is configured again. ADR-0469's driver that the mode
  lasts as long as the surface holds for DX12 for that reason alone;
- no format with two bits of alpha: `Rgb10a2Unorm`, the first choice of a wide-gamut window, gives way to
  `Rgba16Float` or 8 bits, or an antialiased edge over a view would have four steps.

A surface that offers no `PreMultiplied` shows none of what is under it, on a rebuilt device too, and the frame says so
(`surface_shows_them`): its views are `NotPlaced(OpaqueSurface)` and their placeholders are seen. Two answers of the target qualify it. A browser
composites a WebGL canvas by its alpha while `wgpu` lists `Opaque` alone (`always_shows_alpha`), and shows nothing under a page's canvas that
alone fills the screen (`is_covered`).

### §4. The one who presents places the views

A view that stands where the frame before had its hole shows as a band of the wrong pixels at each step of a
scroll. The place of a view is therefore a fact of the drawn frame, handed to the host by whoever presents it:

```rust
// flui_platform::SurfaceTarget
fn native_view_layer(&self) -> Option<NativeViewLayer> { None }
/// The native views of the frame about to be drawn, before its swap chain image is taken.
fn native_views_of_frame(&self, _frame: NativeViewsOfFrame<'_>) {}
/// That frame was presented, or not.
fn native_views_settled(&self, _presented: bool) {}

pub struct NativeViewsOfFrame<'a> {
    /// Back to front.
    pub placed: &'a [NativeViewPlacement],
    pub surface_shows_them: bool,
}

pub struct NativeViewPlacement {
    pub view: NativeViewId,
    /// In logical pixels.
    pub size: Size<f64>,
    /// From the view's own space onto the surface, in device pixels.
    pub transform: Matrix4,
    /// What the host shows of it, on the surface: the hole lies in this rectangle, and the
    /// host cuts the view to it.
    pub visible: Rect<f64>,
}
```

The painter cuts its holes from the same list, so a view and its hole cannot disagree. Both stand on the device grid (ADR-0425): a hole's edges
are whole pixels wherever the grid holds, under a move that is carried in whole pixels too, and the view's box is brought onto those very pixels, moved
by less than one and stretched by less than one where its size is no whole number of them. The painter's own `Ctm` answers for both. The list is resolved for the whole window, with the tracks
sampled at the frame's time, and not by the walk that draws, which steps over what the
damage does not touch. It has every placed view in every frame, so a view that is not in it is hidden, and a host that
finds nothing changed returns. The target says which transforms it takes (`NativeViewTransforms::{Upright, Affine}`). A guard of the
slot pairs the two calls: a frame that ends with no present, by a lost surface, an occluded window or a panic, settles as `false`. A scene lent
outside the window's frames has no views, so they are hidden until the window's next frame.

The size comes with the place, so a resize is part of the frame that shows it. The source is told of it afterwards
on the owner thread, and until the view has painted at the new size the container shows its backing (§5) in the
rest. A size is sent once a frame at most, and never a zero one.

Where the call may run is the host's: a host whose views belong to its owner thread is one whose windows are
presented there, which is so on Apple, the Web and Android, and a `DirectComposition` tree is free of threads.

| Host | The view | In step with the frame |
|---|---|---|
| Web | an element in a layer under the canvas | the same animation frame |
| macOS, iOS | a view under the one that holds the Metal layer, in a container the window owns | one `CATransaction`; `presentsWithTransaction` is set before the drawable is taken when the frame moves a view |
| Windows | a visual under the swap chain's | a `Commit` right after the present. The two reach one composition of the desktop as a rule and no call promises it. On Windows 11 at 144 Hz, 30 views in a list turned by the wheel, the desktop read back in each of its compositions: 1739 of them with the list moved, and in none a gap beside a view |
| Wayland | `NotYetOnThisHost` | |
| X11 | `NotOnThisPlatform`: siblings have no alpha between them | |
| Android | `NotYetOnThisHost`, until an Activity of our own (ADR-0255 §9) | |
| Headless | a recorded placement; refuses as a host without views would when the test asks | the frame |

**Apple.** The content of a window is a root that holds the view with the Metal layer and, under it, the native ones; on macOS a material is
its lowest view, and glass holds the root. Every window has one from the start: putting it in with the first view would take the keyboard from
FLUI's view and end a composition under way. The first native view brings what holds them all, and each stands in a view of its own that cuts it
to what the frame shows. On iOS the root has the window's colour, behind FLUI's view, which has none. AppKit gives a view no transform that its
input follows but the scale of its bounds, so a view there stands `Upright`, and the scale is that of the box that cuts it: what the source put
in its container is laid out again for a new size and never for a scale. UIKit's `transform` takes any in the plane. On iOS the frame may be
drawn inside the animation of a rotation, and the views are moved outside it: the hole is where the frame has it from the start. Each surface of
`wgpu` there adds a layer and none goes with its surface, so the first frame of a new one takes out the layer that kept the last picture, in the
transaction that shows it.

A frame that moves a view is presented in the transaction of the display pass that draws it, and the views are placed in that pass; the next frame
is presented as any other. The views change their order among themselves with none taken out of the window, which would lose the keyboard it has and
what it does there.

**Windows.** The composition tree belongs to the window: a node for the views and over it a node for the chain, of which
`SurfaceLayers::show` replaces the content alone, in one commit with the places of the frame it shows. It is replaced with the surface
no more, and lives until the window closes or the slot leaves its layers (ADR-0500 §4). A window takes one tree, so leaving them hides the
views as `NotPlaced` and releases the tree before the window's own chain is made. Only visuals are taken. A child `HWND` would be moved
by a message loop out of step with the frame and
cannot be shaped by it. WebView2 offers a visual
([hosting modes](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/windowed-vs-visual-hosting)).

A view is four visuals: one cut to what the frame shows, in it one with the view's transform, and in that the backing and the container the
source fills, which counts in logical pixels. The tree is changed on the thread that shows the layers. The owner makes the container of a device of
its own, so that a source commits what it changes at any time and commits none of the window's: DirectComposition lets a visual hang from one of another
device and ties none to a thread
([basic concepts](https://learn.microsoft.com/en-us/windows/win32/directcomp/basic-concepts)). Neither device has a graphics card to lose. The backing
is one pixel stretched, which WARP draws once and again for another theme, a surface of the tree's own device.

**Wayland**, for whoever builds it: a subsurface below the window's surface, not synchronized, since a synchronized one
shows no frame of its own until the parent commits; its place is the parent's state in either mode; a `wp_viewport` cuts it
at the window's edge, past which a subsurface would hang.

### §5. Who makes the view, and when it goes

A capability crate or the application makes it, and neither sees a host. `flui_platform::native_view` holds:

```rust
/// Clones are one source.
pub struct NativeViewSource(/* Fn(NativeViewMounting) -> Result<Box<dyn MountedNativeView>, NativeViewError> */);

pub struct NativeViewMounting {
    pub container: NativeContainer,
    pub size: Size<f64>,
    pub scale: f64,
    pub events: NativeViewEvents,
}

pub trait MountedNativeView: 'static {
    /// The container has another size.
    fn resized(&mut self, _size: Size<f64>, _scale: f64) {}
    /// The frame on the screen has its corner there, for the windows of the system it opens beside itself.
    fn moved(&mut self, _origin: Point<f64>) {}
    /// The keyboard comes to the view, from this side.
    fn focus(&mut self, _from: FocusSide) {}
    /// What the user does over it, where the system finds FLUI's window there (§6, Windows).
    fn message(&mut self, _message: &NativeViewMessage) -> Option<isize> { None }
}
```

`NativeContainer::get::<T>()` answers the host's own parent for the view as its type (`web_sys::HtmlElement` on the Web), so `flui-platform`
names no system and stays without `unsafe`. The host sizes, moves and hides it; the source fills it. A visual has no window that could tell the
source where it is, and Edge opens its menus and the input method's list by that place, so `moved` tells it, on Windows after the window moved too.

The commands (`Mount`, `Unmount`, `Focus`, `Unfocus`, `ShowToReaders`) reach the window as those of a popup do, by `WindowCommand::NativeView`, and the reports come back
through `WindowHandler::native_view`. `NativeViews`, one owner-thread state machine in `flui-platform`, serves every host and the headless window:
a host opens, places and closes containers and decides nothing of a view's life.

**Before.** The source is called once, after the first layout that gives the view an area, with that size, at a turn of the owner and
never inside build, layout or paint. A layout asks the native side for nothing. The widget reads its source once; another source needs
another key. The container has an opaque backing in the window's colour, so that no hole ever shows the desktop: behind a page that has painted
nothing yet, whose process died, or that lags a resize. The source says `Ready` through `NativeViewEvents`, `Send` and usable from any thread,
once it has something to show. WebView2 makes its controller asynchronously, so an answer of the call cannot mean that.

**After.** The element's unmount hides nothing by itself: a frame with the hole may be on the raster thread or on the
screen. The view goes at once when the last presented frame did not place it and no frame under way does. Otherwise it goes when a
frame without it settles. While the window shows nothing (minimized, covered) the mounted view goes at once, so that no closed video plays on,
and its container waits with its backing. Both are dropped in that order on the owner thread. A closing window drops its views before its own
surface. A frame whose present failed leaves the places of the frame before, and the next one drawn brings its own.

**Out of sight** a view stays mounted: a page keeps what was typed into it. An application that wants it gone unmounts it.

The source, `resized`, `moved`, `focus` and the drops are user code. Each runs with nothing borrowed and contained. A panic of the
source is a refusal, and a panic of another takes the view down: both are reported as `Gone`, after which the placeholder stays.

### §6. Who takes a press

What the hit test of the page finds at the point. Where it finds the view, the view takes the press; everything else is
FLUI's: a menu over it, the barrier of a dialog, a transparent region that absorbs.

**The parts.** `InputRegionKind` gains `NativeView(NativeViewId)`. A region of that kind is a part of the hole that is the
view's own. It travels as every input region does (ADR-0286): staged with the frame, handed to the host once that frame is
presented, so the answer is about the pixels on the screen and the system's callback runs no code of the framework. The host's answer comes
from it: `hitTest:` on Apple, the browser's clip, the host's routing on Windows.

The parts are what is left of the view's place once each box painted over it that takes a press there is cut out of it, and the hit test says
which do, so that no second rule says what absorbs. It is asked at nine points of a box: the centre, the middle of each side and
each corner. A box taken at the centre and at the sides is cut out whole, so a round button is its rectangle. Of one that is taken elsewhere
the children are asked, and a point taken that no child answers for cuts the box out too. The parts are disjoint rectangles. For boxes this is exact, which a test
compares with the hit test pixel by pixel. At most 512 boxes are asked for a view and it has at most 512 parts: what is past either is FLUI's as a whole. Only a window with a view asks.

The tracks above a view are read at rest, as those of every input region are (ADR-0286): a page that slides in takes its presses where it comes to
stand. A view takes a press, is read by a screen reader and has the keyboard only while the frame on the screen shows it (`Placed`): until then the
point is the placeholder's, and focus that comes to the view waits for it.

`InputCapabilities` gains the kind's `Availability` (`native_views`), counted among those a host honours and recorded with the
others (ADR-0286 §4). It is no part of the window's chrome, and the walk that looks for chrome passes over it.

**On Apple** FLUI's view answers that a part is not its own (`hitTest:`, `pointInside:withEvent:`), and the system goes on to the view under it, with
presses, scrolls and the pointer's hover alike. On macOS a move of the mouse still comes to FLUI's tracking area there: the host reports it as the
pointer leaving the window, and shows the page's cursor again as it comes back.

**A press belongs to whoever it began on** until it ends or is cancelled. A selection that began in a web page and left it still
ends there, and a drag of a slider that passes over a map stays FLUI's.

**On the Web** the first view brings two elements into the page. `flui-native-views`, before the canvas, holds the views. `flui-pointer`, after it, is a
clear pane that takes the pointer in the canvas's place: the canvas has `pointer-events: none`, and the listeners a pointer brings, noted as the
canvas got them, those of the text input's tap among them, hear the pane too. The browser finds what is under a press by the pane's `clip-path`, which leaves the parts out, so an `iframe`
gets its own input with nothing forwarded. Both elements go with the last view, once no press or drag that began on the pane is under way, and what the host set on the canvas with them. A window that holds
no view has a page as it was, and a page that listens to its own canvas for presses hears them then. The pane has `touch-action` and the cursor; the keyboard, its focus, the
`EditContext` and the pointer lock stay with the canvas, to which the pane hands the focus of a press.
Both elements share the canvas's `z-index` and follow its box, and a canvas with no `position` gets `relative`, so that the order of the document is the
order on the screen. What has the focus inside a view's container counts as the window's own, so a press in a web page does not deactivate the window.
The order of [ADR-0255](ADR-0255-mobile-and-web-hosts.md) decision 16 becomes: views, canvas, pane, text host, semantics host. A window of the
host's own fills the screen with its root, all of them inside; a page's canvas fills it alone, and its views are not placed meanwhile.

**On Windows** a visual is no window, so the system finds FLUI's under the pointer, and the host passes the view the very message it got
(`MountedNativeView::message`), with the place in the view's own pixels: the mouse, its wheels, `WM_POINTER*`, `WM_SETCURSOR`. It is called inside the
system's own call, for what answers only there (`GetPointerInfo`), and the view's answer is the system's; `None` leaves the message to the default procedure (the turn of a wheel to the page), which
makes the mouse's older messages of a pointer's, and those come the same way. The window settles its own part, the capture of the press, before the call:
the view may open a menu in it, whose loop sees the release. A pointer that goes from a view to the page tells the view by
`WM_MOUSELEAVE` or `WM_POINTERLEAVE`, and the page hears that it left as at the window's edge. The other half of the rule above is the host's
too: a press has the capture, and what it does is told to the view until the last button is up. If the view goes meanwhile, the rest of the press is
nobody's. A wheel over a popup of FLUI's is the popup's, and a locked pointer is over no view. A touchpad's contact over a view is not offered to
FLUI's own scrolling. One type of the host's, with no call of the system's in it, holds whose each pointer is.

**A gesture.** A contact that begins on a view is the view's alone, a wheel over it too: no recognizer above it hears of it, and none waits for it.
On Windows the view answers each message, and a turn of the wheel it has no use for goes on to the page, as Win32 hands it to the window around. A list
does not scroll by a drag that begins on a map in it. Compose gives the page's recognizers the contact first and the view the held events when none has claimed it
([its touch rules](https://kotlinlang.org/docs/multiplatform/compose-ios-touch.html)). That is a delay on each press of a web page, and a browser takes
no event back, so it is no default here. A host that can hold a contact (Apple, Windows) may offer it as a choice of the application.

### §7. Focus and semantics

The keyboard is in one of two places the system keeps apart, FLUI's interface or the view, and the page's focus follows it. The view is one
`FocusNode`. Focus that comes to it by Tab, by the arrows or by the application's own word asks for `Focus` with the side it came from, which
`FocusNode::focus_cause` tells (`Traversal`, or `TraversalBack` for Shift+Tab). A view left by Tab reports `Leaves(side)`: the window's content gets the
keyboard back, and the traversal goes on from the node, round into the view again where nothing else takes the focus. A view that took the keyboard by a
press is reported `Focused`, by its source or by the host, which sees where the system's focus is, and FLUI's own text input ends as with any change of
focus. The host reports `Unfocused` where the keyboard went from the view to the window or to another view by itself, and the page's focus leaves the view
with it. Focus that goes elsewhere while the view has the keyboard sends `Unfocus`, and a view that goes gives the keyboard back first. The system's input
method is the view's while it has the keyboard. A key the view did not use reaches the page's shortcuts where the system says so, which the parity table
states per host.

On the Web the browser takes Tab out of an `iframe` to the next element of the page, another view or something outside the window, and tells nobody.
While a view has the keyboard, an element that shows nothing stands on each side of it as that next one, and the focus that reaches it is the view's
`Leaves`. A page cannot say from which side an `iframe` of another origin is entered, so Shift+Tab enters it at its start.

A frame that leaves out the view with the keyboard hides it and takes nothing: giving the keyboard up runs the view's own code, and that comes at the
owner's next turn, where the window hears `NotPlaced`. A source may take the keyboard as it makes its view, so the host looks for it after each.

AppKit tells of a window's first responder by key-value observing, whoever moved it, and a view that shows nothing stands on each side of a native one in
AppKit's order, as on the Web: before the first of what takes the keyboard in it and after the last. Those between them that name no neighbour of
their own follow each other as they lie. On the way from one view to another the first responder is the window for a moment, so the host reads it at the owner's
next turn. The keyboard that a view lost to nobody is the page's again.
UIKit tells no window's first responder: FLUI's text input says when it became it and when it no longer is, the
keyboard and the system's text fields when they come and go, FLUI's view when it lost it, and the host looks then whether it is in a view. It tells nothing of Tab out of a view,
whose source has to. While neither a field of FLUI's nor a view has the keyboard, FLUI's view is the first responder there, which brings up no keyboard
on the screen. It takes nothing while the system shows something over the page, which may have the keyboard in a process of its own.
On Windows what takes the keyboard for a view is a window of its own inside FLUI's, and nothing says whose view that is: the source tells when it gets
it. The host takes it back at a press on the page, which moves no focus by itself there, and gives it to the view again when the window is the active
one again, where the system would bring it to FLUI's window.

In the semantics tree the node of the view speaks for nothing: it grafts a tree, AccessKit's own word for a tree that another provider fills
(`Node::tree_id`), named by the view (`flui_semantics::grafted_native_view`). The host puts the view's own tree there: `aria-owns` on the Web, the view as a
child of the node on Apple, the provider of the view's fragment on Windows. A screen reader then finds the web page between what stands before and after
it. The view's stop in the page's focus is not published: whether the focus is in the view is the view's to say.

A view in sight is not always one to read: under the barrier of a dialog, or in what the application keeps from readers, it has no node in the
published tree. After each frame the window is told of every view whose node came to the tree or left it (`ShowToReaders`), and the host hides what
is in such a view from assistive technologies. The tree is asked and not the regions that take presses: what a transparent layer keeps from presses is still
there to read. While no tree is published every view is found.

### §8. What other frameworks' trackers say, answered

| Flutter issue | Here |
|---|---|
| #139230, stretched content on a resize | the size is the frame's; the rest shows the backing (§4) |
| #31243, a resize on every tick and a drag not handed back | a view has the size its layout gives it, and a scroll moves it without a resize; a contact on it is its own (§6) |
| #20456, a zero size | never sent (§4) |
| #190833, a place asked for before the first layout | `mount` runs after it, and layout asks nothing (§5) |
| #53490, #49084, a widget over or around a view gets no tap | the parts (§6); a contact on the view is no recognizer's |
| #50183, #143747, a blur that cannot read the view | defined in §2; a filter over the view itself is not placed (§1) |
| #164899, a video over the interface as it scrolls out | the view lies under everything (§2) |
| #19718, no keyboard | §7 |
| PR #171916, #163288, #164405, the fits of a web image | FLUI draws images; a view has a box and no fit |
| PR #193408, an element's source kept after disposal | the source's own `Drop` runs with the unmount (§5) |

### Consequences

- Good, because a menu, a shadow and a rounded corner lie over a web page as over any widget.
- Good, because a video or a scrolling web page costs FLUI no frame.
- Good, because a window without a view keeps its opaque surface and its scene has nothing new.
- Good, because the raster thread stays: the thread that presents places the views.
- Bad, because a window with a view loses direct scan-out of an opaque surface and 10-bit formats.
- Bad, because nothing of ours filters the view, and glass over it does not blur.
- Bad, because a group with a view in it that is drawn aside takes a second target of its box, and its items are drawn twice.
- Bad, because a view that a track moves takes its presses where it comes to stand, not where it is seen on the way.
- Bad, because the parts of a view that is turned are cut from the upright box around it, so a press beside its slanted side is the view's.
- Bad, because Linux has no web page of the system to embed: WebKitGTK draws into a GTK window. A page there
  waits for a source that gives frames, which is an external texture (ADR-0444) and not this record.
- Bad, because a finger's drag that begins on a view does not scroll the list around it.
- Bad, because a browser says nothing when the focus goes from one `iframe` to another by a press, so the page's focus stays with the first until it
  comes back to the window.

### Confirmation

- `flui-layer`, `tests/native_views.rs`: where a chain puts a view and where its track has it, what puts it out of sight, what it is not shown
  under, that it comes back to front, and `a_view_that_moves_damages_both_places`.
- `flui-engine`, readbacks: `a_view_shows_as_a_picture_would_wherever_it_stands` compares a hole over a page with a picture in its place, on edge
  pixels too, under a rounded clip, in groups and in a group in a group; `a_multiply_over_a_view_is_the_same_in_a_group`,
  `a_view_over_a_backdrop_shows_only_in_its_hole`, `a_view_that_is_not_shown_leaves_no_hole`, `a_view_drawn_twice_leaves_one_hole`,
  `the_hole_of_a_view_between_pixels_is_whole`, whose scenes `the_placement_is_on_the_pixels_of_the_hole` places.
- `flui-engine`, the slot: `a_surface_shows_what_is_under_it_while_the_window_holds_a_native_view` (the alpha mode and the format of each frame),
  `every_announced_frame_settles_its_views_once` (each way out, a panic included), `the_placement_is_of_the_presented_frame` with a track above the
  view, `a_view_the_frame_cannot_show_is_not_placed`, `native_views_move_as_the_window_shows_the_layer_of_their_frame`.
- `flui-platform`, `tests/native_views.rs`: the life of a view in `NativeViews`, a host that refuses, code that panics and a window that closes.
- `flui-native`: on a real window `win32_native_views` (whose the pointer, the wheel, a contact and the keyboard are, a view that goes under
  a press, one whose code panics), `win32_a_visual_sets_the_cursor` and `a_window_is_composed_of_the_layers_of_one_tree`; the tests of `input::view_routes` for §6 on Windows.
- `flui-objects`, the harness: `native_view_has_the_presses_nothing_over_it_takes` compares the parts with the hit test pixel by pixel over six scenes.
- `flui-widgets`, `tests/native_view.rs`, over the headless host; `tab_goes_through_a_view`, `the_page_s_focus_and_the_keyboard_stay_together` and
  `a_view_alone_on_its_page_is_gone_round` for §7.
- `flui-native`, `tests/web_browser/native_views.rs`: an `iframe` in Chrome stands where each frame has it, and the browser finds it under a press in
  its parts and the window everywhere else; the focus goes in, comes back and leaves past a side.
- Rows in `platform-parity.toml` for each host, with the runs owed on devices.

## Pros and cons of the options

### 1. One surface with holes

- Good, because one draw per view is all the engine adds.
- Good, because it asks nothing newer than a compositor.
- Bad, because a view with transparent pixels of its own shows its backing through them and not the interface.

### 2. Surfaces around each view

- Good, because a view can be translucent over the interface.
- Bad, because each view over which something lies adds a full surface, its memory and its composition, and a
  scroll that brings a view in allocates one.
- Bad, because every surface has to be presented in one transaction, which Android gives from version 14.

### 3. A texture

- Good, because transforms, filters and blending are the scene's.
- Bad, because each frame of the view is copied and is one of ours, and few systems hand out a view's pixels:
  not WKWebView, not an `iframe`, not protected video.

### 4. Over the interface

- Good, because nothing has to be cut.
- Bad, because a menu or a dialog disappears behind the view.
