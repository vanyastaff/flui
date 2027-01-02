//! The `DirectComposition` tree of a window: over its native views one layer at a time, each the
//! composition surface a swap chain of the renderer presents to (ADR-0500, ADR-0577 §4).
//!
//! ```text
//! root ─┬─ views ─┬─ cut to what the frame shows ─ brought to its place ─┬─ backing, stretched
//!       │         └─ …                                                  └─ the view's container
//!       └─ chain, the layer of the frame
//! ```

use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::Matrix4;
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::styling::OpaqueColor;
use flui_platform::native_view::{FramePlaces, NativeViewPlacement, NativeViewPlaces};
use flui_platform::{CompositionSurface, SurfaceLayers};
use rustc_hash::FxHashMap;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectComposition::{
    COMPOSITIONOBJECT_READ, COMPOSITIONOBJECT_WRITE,
    DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, DCompositionCreateDevice2,
    DCompositionCreateSurfaceHandle, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::core::Interface as _;
use windows_numerics::Matrix3x2;

use super::backing::Backing;

/// Shared DirectComposition worker of one [`WindowSet`](super::set::WindowSet): starts at most one
/// `"flui-window-layers"` thread and one handle-only `IDCompositionDevice`, multiplexing every
/// window and popup tree by a unique slot id so COM interfaces stay off `!Send` cross-thread locks
/// (ADR-0323 §3, ADR-0500 §1).
pub(crate) struct LayerComposer {
    next_slot: AtomicU64,
    composer: CrossThreadMutex<Option<Composer>>,
    #[cfg(test)]
    spawns: AtomicUsize,
}

impl Default for LayerComposer {
    fn default() -> Self {
        Self {
            next_slot: AtomicU64::new(1),
            composer: CrossThreadMutex::new(None),
            #[cfg(test)]
            spawns: AtomicUsize::new(0),
        }
    }
}

impl std::fmt::Debug for LayerComposer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayerComposer").finish_non_exhaustive()
    }
}

impl LayerComposer {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn mint_slot(&self) -> u64 {
        self.next_slot.fetch_add(1, Ordering::Relaxed)
    }

    fn ask(&self, slot: u64, hwnd: isize, work: Work) -> std::io::Result<()> {
        let mut composer = self.composer.lock();
        let composer = match &mut *composer {
            Some(composer) => composer,
            none => {
                let started = Composer::start()?;
                #[cfg(test)]
                self.spawns.fetch_add(1, Ordering::SeqCst);
                none.insert(started)
            }
        };
        composer
            .asked
            .send(Envelope { slot, hwnd, work })
            .map_err(|_| ended())
    }

    fn retire_if_running(&self, slot: u64) {
        let composer = self.composer.lock();
        if let Some(composer) = composer.as_ref() {
            let _ = composer.asked.send(Envelope {
                slot,
                hwnd: 0,
                work: Work::Retire,
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn spawn_count_for_test(&self) -> usize {
        self.spawns.load(Ordering::SeqCst)
    }
}

impl Drop for LayerComposer {
    fn drop(&mut self) {
        if let Some(Composer { asked, thread }) = self.composer.get_mut().take() {
            drop(asked);
            let _ = thread.join();
        }
    }
}

/// The composition of one window, from its first layer or native view until the window is gone.
///
/// What presents and the window's owner both change it, and its COM interfaces are not `Send`, so
/// they live on the window set's shared [`LayerComposer`] thread, which sleeps except while a
/// frame or native view changes.
pub(crate) struct Composition {
    slot: u64,
    hwnd: isize,
    places: Arc<NativeViewPlaces>,
    composer: Arc<LayerComposer>,
    /// The window shows the tree.
    is_shown: AtomicBool,
}

impl std::fmt::Debug for Composition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Composition")
            .field("is_shown", &self.is_shown())
            .finish_non_exhaustive()
    }
}

struct Composer {
    asked: mpsc::Sender<Envelope>,
    thread: JoinHandle<()>,
}

struct Envelope {
    slot: u64,
    hwnd: isize,
    work: Work,
}

/// What the composer does for one window slot, in the order it is asked.
enum Work {
    /// The window shows the tree from now on.
    Open(mpsc::Sender<std::io::Result<()>>),
    /// It shows none.
    Close(mpsc::Sender<()>),
    /// The window's `Composition` dropped; release its visuals and target.
    Retire,
    /// The window shows this layer, and the views where its frame has them.
    Show(OwnedHandle, Option<FramePlaces>, mpsc::Sender<bool>),
    /// The views stand where the frame on the screen has them.
    Place(FramePlaces),
    /// A view whose source fills this visual, in a window of this ground.
    Hold(
        NativeViewId,
        HandedVisual,
        OpaqueColor,
        mpsc::Sender<std::io::Result<()>>,
    ),
    LetGo(NativeViewId),
    /// The ground of the window is in this colour from now on.
    Recolor(OpaqueColor),
}

/// A visual handed from one thread to another.
///
/// `DirectComposition` has no thread its objects belong to: "you can use multiple threads to modify
/// the same set of objects"
/// (<https://learn.microsoft.com/en-us/windows/win32/directcomp/basic-concepts>). The `windows`
/// crate marks no interface of it `Send`, so the reference goes as its exposed address.
pub(crate) struct HandedVisual(usize);

impl HandedVisual {
    pub(crate) fn of(visual: &IDCompositionVisual) -> Self {
        Self(visual.clone().into_raw().expose_provenance())
    }

    fn visual(&self) -> IDCompositionVisual {
        let raw = std::ptr::with_exposed_provenance_mut(self.0);
        // SAFETY: `of` made the address of a reference it gave up, which this holds until it is
        // dropped, and the clone takes one of its own.
        unsafe { IDCompositionVisual::from_raw_borrowed(&raw) }
            .expect("BUG: made of a visual")
            .clone()
    }
}

impl Drop for HandedVisual {
    fn drop(&mut self) {
        // SAFETY: the reference `of` gave up, taken back once.
        drop(unsafe {
            IDCompositionVisual::from_raw(std::ptr::with_exposed_provenance_mut(self.0))
        });
    }
}

impl Composition {
    /// The composition of `hwnd`, whose native views `places` knows, served by `composer`.
    pub(crate) fn new(
        hwnd: HWND,
        places: Arc<NativeViewPlaces>,
        composer: Arc<LayerComposer>,
    ) -> Arc<Self> {
        let slot = composer.mint_slot();
        Arc::new(Self {
            slot,
            hwnd: hwnd.0 as isize,
            places,
            composer,
            is_shown: AtomicBool::new(false),
        })
    }

    pub(crate) fn composer(&self) -> &Arc<LayerComposer> {
        &self.composer
    }

    pub(crate) fn places(&self) -> &Arc<NativeViewPlaces> {
        &self.places
    }

    /// Whether the window shows the tree, and with it what is under its surface.
    pub(crate) fn is_shown(&self) -> bool {
        self.is_shown.load(Ordering::Acquire)
    }

    /// The layers of the window, a window of this process that has none: one tree at a time may be
    /// under a window's children.
    pub(super) fn layers(self: &Arc<Self>) -> std::io::Result<WindowLayers> {
        let (answer, opened) = mpsc::channel();
        self.ask(Work::Open(answer))?;
        opened.recv().unwrap_or_else(|_| Err(ended()))?;
        self.is_shown.store(true, Ordering::Release);
        Ok(WindowLayers {
            composition: Arc::clone(self),
        })
    }

    /// The window, whose ground is `ground`, has the native view `id` from now on, whose source fills
    /// `container`. It is out of sight until a frame places it.
    pub(super) fn hold(
        &self,
        id: NativeViewId,
        container: HandedVisual,
        ground: OpaqueColor,
    ) -> std::io::Result<()> {
        let (answer, held) = mpsc::channel();
        self.ask(Work::Hold(id, container, ground, answer))?;
        held.recv().unwrap_or_else(|_| Err(ended()))
    }

    /// The colour under the views is `ground` from now on.
    pub(super) fn recolor(&self, ground: OpaqueColor) {
        let _ = self.ask(Work::Recolor(ground));
    }

    pub(crate) fn let_go(&self, id: NativeViewId) {
        // A composer that ended shows nothing of it.
        let _ = self.ask(Work::LetGo(id));
    }

    /// Has the views stand as the frame that was presented last has them.
    pub(super) fn place(&self, frame: FramePlaces) {
        let _ = self.ask(Work::Place(frame));
    }

    fn ask(&self, work: Work) -> std::io::Result<()> {
        self.composer.ask(self.slot, self.hwnd, work)
    }
}

fn ended() -> std::io::Error {
    std::io::Error::other("the thread of the window's composition ended")
}

impl Drop for Composition {
    fn drop(&mut self) {
        self.composer.retire_if_running(self.slot);
    }
}

impl Composer {
    fn start() -> std::io::Result<Self> {
        let (asked, work) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("flui-window-layers".into())
            .spawn(move || compose(&work))?;
        Ok(Self { asked, thread })
    }
}

fn stage_for<'a>(
    device: &mut Option<IDCompositionDevice>,
    stages: &'a mut FxHashMap<u64, Stage>,
    slot: u64,
) -> windows::core::Result<&'a mut Stage> {
    let dev = match device {
        Some(dev) => dev,
        none => none.insert(device_of_handles()?),
    };
    match stages.entry(slot) {
        std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
        std::collections::hash_map::Entry::Vacant(entry) => {
            Ok(entry.insert(Stage::with_device(dev)?))
        }
    }
}

/// Multiplexes every window's composition tree on one handle-only `IDCompositionDevice` until the
/// owning [`LayerComposer`] drops.
fn compose(work: &mpsc::Receiver<Envelope>) {
    let mut device: Option<IDCompositionDevice> = None;
    let mut stages: FxHashMap<u64, Stage> = FxHashMap::default();
    for Envelope { slot, hwnd, work } in work {
        if matches!(work, Work::Retire) {
            if let Some(mut stage) = stages.remove(&slot) {
                let _ = stage.close();
            }
            continue;
        }
        let hwnd = HWND(hwnd as *mut _);
        let ready = stage_for(&mut device, &mut stages, slot);
        let stage = match ready {
            Ok(stage) => stage,
            Err(error) => {
                // Whoever waits for another answer hears that there is none.
                if let Work::Open(answer) | Work::Hold(_, _, _, answer) = work {
                    let _ = answer.send(Err(error.into()));
                }
                continue;
            }
        };
        let done = match work {
            Work::Retire => unreachable!("handled before stage lookup"),
            Work::Open(answer) => {
                let _ = answer.send(stage.open(hwnd).map_err(Into::into));
                Ok(())
            }
            Work::Close(answer) => {
                let closed = stage.close();
                let _ = answer.send(());
                closed
            }
            Work::Show(surface, frame, answer) => {
                let shown = stage.show(&surface, frame);
                let _ = answer.send(shown.is_ok());
                shown
            }
            Work::Place(frame) => stage.place(frame).and_then(|()| stage.commit()),
            Work::Hold(id, container, ground, answer) => {
                stage.color(ground);
                let _ = answer.send(stage.hold(id, &container).map_err(Into::into));
                Ok(())
            }
            Work::LetGo(id) => stage.let_go(id),
            Work::Recolor(ground) => {
                stage.color(ground);
                stage.commit()
            }
        };
        if let Err(error) = done {
            tracing::warn!(%error, "DirectComposition did not take a change of a window");
        }
    }
}

/// The layers of a window as the renderer that presents to them holds them.
pub(super) struct WindowLayers {
    composition: Arc<Composition>,
}

impl SurfaceLayers for WindowLayers {
    fn add(&mut self) -> Option<CompositionSurface> {
        let access = (COMPOSITIONOBJECT_READ | COMPOSITIONOBJECT_WRITE).cast_unsigned();
        // SAFETY: no security attributes: the handle is not inherited.
        let made = unsafe { DCompositionCreateSurfaceHandle(access, None) };
        // SAFETY: the call made this handle for its caller, who owns it alone.
        made.map(|handle| unsafe { OwnedHandle::from_raw_handle(handle.0) })
            .inspect_err(|error| {
                tracing::warn!(%error, "DirectComposition made no surface for a window's layer");
            })
            .ok()
            .map(CompositionSurface::from_composition)
    }

    fn show(&mut self, layer: &CompositionSurface) -> bool {
        // Another thread's, so a handle of its own.
        let Ok(surface) = layer.as_handle().try_clone_to_owned() else {
            return false;
        };
        let frame = self.composition.places.announced();
        let (answer, shown) = mpsc::channel();
        let asked = self.composition.ask(Work::Show(surface, frame, answer));
        asked.is_ok() && shown.recv().unwrap_or(false)
    }
}

/// The window shows no layer once this returns, and no native view.
impl Drop for WindowLayers {
    fn drop(&mut self) {
        self.composition.is_shown.store(false, Ordering::Release);
        let (answer, closed) = mpsc::channel();
        if self.composition.ask(Work::Close(answer)).is_ok() {
            let _ = closed.recv();
        }
    }
}

/// The tree itself.
struct Stage {
    device: IDCompositionDevice,
    /// The visuals of the views that stand, under the chain.
    views: IDCompositionVisual,
    /// The window's hold on the tree: it shows nothing of it once this is released.
    shown_view: Option<ShownView>,
    held: Vec<LayeredView>,
    /// The views that stand, back to front.
    standing: Vec<NativeViewId>,
    /// What is under each view, from the first one on.
    backing: Option<Backing>,
}

struct ShownView {
    target: IDCompositionTarget,
    /// Shows the layer of the frame, as large as its swap chain and cut at the window's edge.
    chain: IDCompositionVisual,
}

struct LayeredView {
    id: NativeViewId,
    /// In device pixels, cut to what the frame shows of the view.
    cut: IDCompositionVisual,
    /// In the view's logical pixels.
    placed: IDCompositionVisual,
    /// The one pixel of [`Stage::backing`], stretched to the size of the view.
    stretch: IDCompositionVisual,
}

/// A device with no rendering device, so none it may lose: it makes visuals and surfaces of
/// handles, and others through a factory that is given what draws them.
pub(super) fn device_of_handles() -> windows::core::Result<IDCompositionDevice> {
    // SAFETY: a call that is given nothing.
    unsafe { DCompositionCreateDevice2(None) }
}

impl Stage {
    fn with_device(device: &IDCompositionDevice) -> windows::core::Result<Self> {
        // SAFETY: a call on the live handle-only device owned by this worker thread.
        unsafe {
            Ok(Self {
                views: device.CreateVisual()?,
                device: device.clone(),
                shown_view: None,
                held: Vec::new(),
                standing: Vec::new(),
                backing: None,
            })
        }
    }

    fn open(&mut self, hwnd: HWND) -> windows::core::Result<()> {
        // SAFETY: calls on objects made here and held for each call. The window is of another
        // thread of the process, and one already destroyed makes the call that names it fail.
        unsafe {
            // Under the window's child windows, if it has any. The window refuses a second tree.
            let target = self.device.CreateTargetForHwnd(hwnd, false)?;
            let (root, chain) = (self.device.CreateVisual()?, self.device.CreateVisual()?);
            root.AddVisual(&chain, false, None)?;
            root.AddVisual(&self.views, false, &chain)?;
            target.SetRoot(&root)?;
            self.shown_view = Some(ShownView { target, chain });
        }
        Ok(())
    }

    fn close(&mut self) -> windows::core::Result<()> {
        let Some(shown_view) = self.shown_view.take() else {
            return Ok(());
        };
        // SAFETY: calls on objects of this tree. The views leave it, for the next one to take.
        unsafe {
            shown_view.target.SetRoot(None)?;
        }
        self.place(FramePlaces::default())?;
        self.commit()
    }

    /// The window shows `surface` alone, and its views as `frame` has them, in one step.
    fn show(
        &mut self,
        surface: &OwnedHandle,
        frame: Option<FramePlaces>,
    ) -> windows::core::Result<()> {
        // SAFETY: a call on the device, and `surface` is an open composition surface handle for
        // the call that reads it.
        let content =
            unsafe { (self.device).CreateSurfaceFromHandle(HANDLE(surface.as_raw_handle()))? };
        let shown_view = self
            .shown_view
            .as_ref()
            .ok_or_else(windows::core::Error::empty)?;
        // SAFETY: a call on objects of this tree. Nothing changes on the screen before the commit.
        unsafe { shown_view.chain.SetContent(&content)? };
        if let Some(frame) = frame {
            self.place(frame)?;
        }
        self.commit()
    }

    /// What changed since the last commit is on the screen in one step.
    fn commit(&self) -> windows::core::Result<()> {
        // SAFETY: a call on the device.
        unsafe { self.device.Commit() }
    }

    /// What is under the views is `ground` from the next commit. A window
    /// whose system draws none has its views without it.
    fn color(&mut self, ground: OpaqueColor) {
        let colored = if let Some(backing) = &mut self.backing {
            backing.paint(ground)
        } else {
            Backing::new(&self.device, ground).and_then(|made| {
                let made = self.backing.insert(made);
                // The views held since an earlier try failed have none.
                self.held.iter().try_for_each(|held| held.lay_on(made))
            })
        };
        if let Err(error) = colored {
            tracing::warn!(%error, "the native views of a window have no fresh colour under them");
        }
    }

    fn hold(&mut self, id: NativeViewId, container: &HandedVisual) -> windows::core::Result<()> {
        // SAFETY: calls on objects made here, and on one of another device, which a visual may be
        // the parent of (DirectComposition, "Application library").
        unsafe {
            let [cut, placed, stretch] = [
                self.device.CreateVisual()?,
                self.device.CreateVisual()?,
                self.device.CreateVisual()?,
            ];
            placed.AddVisual(&stretch, false, None)?;
            placed.AddVisual(&container.visual(), true, &stretch)?;
            cut.AddVisual(&placed, false, None)?;
            let held = LayeredView {
                id,
                cut,
                placed,
                stretch,
            };
            if let Some(backing) = &self.backing {
                held.lay_on(backing)?;
            }
            // Not under the window yet. The container's device is to commit after this one has it.
            self.commit()?;
            self.held.push(held);
        }
        Ok(())
    }

    fn let_go(&mut self, id: NativeViewId) -> windows::core::Result<()> {
        let Some(at) = self.held.iter().position(|held| held.id == id) else {
            return Ok(());
        };
        let held = self.held.swap_remove(at);
        // SAFETY: calls on objects of this tree. The visuals of the other device leave it here, and
        // not whenever the last reference to it goes.
        unsafe {
            held.placed.RemoveAllVisuals()?;
            held.stretch.RemoveAllVisuals()?;
            if self.standing.contains(&id) {
                self.views.RemoveVisual(&held.cut)?;
            }
        }
        // Last: the next frame lays all anew where a view it does not have is said to stand.
        self.standing.retain(|standing| *standing != id);
        self.commit()
    }

    /// The views stand as `frame` has them once this is committed; none is seen that is not in it.
    fn place(&mut self, frame: FramePlaces) -> windows::core::Result<()> {
        let order: Vec<_> = (frame.placed.iter().map(|place| place.view))
            .filter(|view| self.held.iter().any(|held| held.id == *view))
            .collect();
        if order != self.standing {
            let (all, standing) = (&self.held, &mut self.standing);
            // SAFETY: calls on objects of this tree.
            unsafe {
                self.views.RemoveAllVisuals()?;
                standing.clear();
                let mut under: Option<&IDCompositionVisual> = None;
                for view in order {
                    let Some(held) = all.iter().find(|held| held.id == view) else {
                        continue;
                    };
                    self.views.AddVisual(&held.cut, under.is_some(), under)?;
                    under = Some(&held.cut);
                    standing.push(view);
                }
            }
        }
        for place in &frame.placed {
            if let Some(held) = self.held(place.view) {
                held.stand(place)?;
            }
        }
        Ok(())
    }

    fn held(&self, id: NativeViewId) -> Option<&LayeredView> {
        self.held.iter().find(|held| held.id == id)
    }
}

impl LayeredView {
    fn lay_on(&self, backing: &Backing) -> windows::core::Result<()> {
        // SAFETY: calls on a visual and a surface of one device.
        unsafe {
            self.stretch.SetContent(backing.pixel())?;
            self.stretch
                .SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR)
        }
    }

    fn stand(&self, place: &NativeViewPlacement) -> windows::core::Result<()> {
        let visible = place.visible;
        let clip = D2D_RECT_F {
            left: visible.left() as f32,
            top: visible.top() as f32,
            right: visible.right() as f32,
            bottom: visible.bottom() as f32,
        };
        let stretch = Matrix3x2 {
            M11: place.size.width as f32,
            M22: place.size.height as f32,
            ..Matrix3x2::default()
        };
        let onto_the_window = in_the_plane(&place.transform);
        // SAFETY: calls on objects of the tree, which read the values given for the call.
        unsafe {
            self.cut.SetClip2(&raw const clip)?;
            self.placed.SetTransform2(&raw const onto_the_window)?;
            self.stretch.SetTransform2(&raw const stretch)
        }
    }
}

/// `transform` without its depth, as `DirectComposition` takes it: a row for each axis.
fn in_the_plane(transform: &Matrix4) -> Matrix3x2 {
    let [x_x, y_x, _, _, x_y, y_y, _, _, _, _, _, _, x, y, ..] = transform.to_col_major_array();
    Matrix3x2 {
        M11: x_x as f32,
        M12: y_x as f32,
        M21: x_y as f32,
        M22: y_y as f32,
        M31: x as f32,
        M32: y as f32,
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Matrix4;
    use flui_platform::{CompositionSurface, WindowOptions, testing::RecordingWindowHandler};
    use flui_testing::window_commands::AdmitAndApply as _;

    use crate::platform::Platform as _;

    /// `DirectComposition` puts a point where the frame drew it: a row vector by its matrix.
    #[test]
    fn a_view_is_turned_as_the_frame_turns_it() {
        let onto = Matrix4::translation(30.0, 40.0, 0.0)
            * Matrix4::rotation_z(0.5)
            * Matrix4::scaling(2.0, 3.0, 1.0);
        let taken = super::in_the_plane(&onto);
        let (x, y) = onto.transform_point(5.0, 7.0);
        let at_x = 5.0 * taken.M11 + 7.0 * taken.M21 + taken.M31;
        let at_y = 5.0 * taken.M12 + 7.0 * taken.M22 + taken.M32;
        assert!((f64::from(at_x) - x).abs() < 1e-3 && (f64::from(at_y) - y).abs() < 1e-3);
    }

    /// A window shows its layers one after the other, any one it is given and again,
    /// and says when it shows none. It has one tree at a time: a second is refused
    /// while the first lives, and a window whose layers are dropped takes new ones
    /// at once.
    ///
    /// Red-check: leave the tree in the window as its layers are dropped (`Work::Close`), and the
    /// window refuses the one after it; answer `show` before the thread did, and a handle of a
    /// file counts as shown.
    /// ```diff windows
    /// src/window/windows/layers.rs
    /// -                let closed = stage.close();
    /// +                let closed = Ok(());
    /// ```
    /// ```diff windows
    /// src/window/windows/layers.rs
    /// -        asked.is_ok() && shown.recv().unwrap_or(false)
    /// +        asked.is_ok()
    /// ```
    #[test]
    fn a_window_is_composed_of_the_layers_of_one_tree() {
        let platform = crate::WindowsPlatform::try_new().expect("platform");
        let window = platform
            .open_window(
                WindowOptions::default().title("flui layers"),
                RecordingWindowHandler::new(),
            )
            .expect("a Win32 window opens");
        let target = window.surface_target();
        for _ in 0..2 {
            let mut layers = target
                .layers()
                .expect("the window is composed by DirectComposition");
            assert!(target.layers().is_none(), "a second tree under one window");
            let first = layers.add().expect("a composition surface");
            let second = layers.add().expect("one more");
            assert!(layers.show(&first));
            assert!(layers.show(&second));
            assert!(layers.show(&first));
            let program = std::env::current_exe().expect("this test's program");
            let file = std::fs::File::open(program).expect("it opens for reading");
            assert!(!layers.show(&CompositionSurface::from_composition(file.into())));
        }
        window.close_now();
        assert!(target.layers().is_none(), "the window is closed");
    }

    /// Multiple windows on one platform share one `"flui-window-layers"` worker thread while
    /// keeping independent composition trees and retiring each window's tree when it closes.
    #[test]
    fn multiple_windows_share_one_layer_composer_thread() {
        let platform = crate::WindowsPlatform::try_new().expect("platform");
        let open = |title: &str| {
            platform
                .open_window(
                    WindowOptions::default().title(title).visible(false),
                    RecordingWindowHandler::new(),
                )
                .expect("a Win32 window opens")
        };
        let w1 = open("layers-shared-1");
        let w2 = open("layers-shared-2");
        let w3 = open("layers-shared-3");
        let composer = std::sync::Arc::clone(
            (&*w1 as &dyn std::any::Any)
                .downcast_ref::<crate::window::windows::WindowsWindow>()
                .expect("Win32 window")
                .layer_composer(),
        );
        assert_eq!(composer.spawn_count_for_test(), 0);

        let mut l1 = w1.surface_target().layers().expect("w1 layers");
        let mut l2 = w2.surface_target().layers().expect("w2 layers");
        let mut l3 = w3.surface_target().layers().expect("w3 layers");

        let s1 = l1.add().expect("s1");
        let s2 = l2.add().expect("s2");
        let s3 = l3.add().expect("s3");
        assert!(l1.show(&s1));
        assert!(l2.show(&s2));
        assert!(l3.show(&s3));
        assert_eq!(
            composer.spawn_count_for_test(),
            1,
            "all windows of one WindowSet share one DirectComposition worker thread"
        );

        drop(l1);
        w1.close_now();
        // Remaining windows continue presenting over the shared worker.
        assert!(l2.show(&s2));
        assert!(l3.show(&s3));
        assert_eq!(composer.spawn_count_for_test(), 1);

        drop((l2, l3));
        w2.close_now();
        w3.close_now();
    }

    #[test]
    fn layer_composer_multiplexes_three_live_hwnds_on_one_worker_thread() {
        use flui_platform::SurfaceLayers as _;
        use flui_platform::native_view::{NativeViewLayer, NativeViewPlaces, NativeViewTransforms};
        use std::sync::Arc;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CW_USEDEFAULT, CreateWindowExW, DestroyWindow, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        let composer = super::LayerComposer::new();
        assert_eq!(composer.spawn_count_for_test(), 0);

        let make_hwnd = || {
            // SAFETY: creates a hidden top-level `STATIC` window on this test thread without
            // calling `dwmapi.dll`.
            unsafe {
                let hinstance = GetModuleHandleW(None).expect("module handle");
                CreateWindowExW(
                    WS_EX_APPWINDOW,
                    w!("STATIC"),
                    w!("flui-dcomp-mux"),
                    WS_OVERLAPPEDWINDOW,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    240,
                    160,
                    None,
                    None,
                    Some(hinstance.into()),
                    None,
                )
                .expect("create hidden HWND")
            }
        };
        let make_comp = |hwnd| {
            let layer = NativeViewLayer::new(NativeViewTransforms::Affine);
            super::Composition::new(
                hwnd,
                Arc::new(NativeViewPlaces::new(layer)),
                Arc::clone(&composer),
            )
        };

        let (h1, h2, h3) = (make_hwnd(), make_hwnd(), make_hwnd());
        let (c1, c2, c3) = (make_comp(h1), make_comp(h2), make_comp(h3));

        let mut l1 = c1.layers().expect("h1 layers");
        let mut l2 = c2.layers().expect("h2 layers");
        let mut l3 = c3.layers().expect("h3 layers");
        let s1 = l1.add().expect("s1");
        let s2 = l2.add().expect("s2");
        let s3 = l3.add().expect("s3");
        assert!(l1.show(&s1));
        assert!(l2.show(&s2));
        assert!(l3.show(&s3));
        assert_eq!(
            composer.spawn_count_for_test(),
            1,
            "three live HWNDs share one DirectComposition worker thread and device"
        );

        // Retiring c1 leaves c2 and c3 composing on the shared worker.
        drop(l1);
        drop(c1);
        // SAFETY: destroys h1 created on this thread.
        unsafe { DestroyWindow(h1) }.expect("destroy h1");
        assert!(l2.show(&s2));
        assert!(l3.show(&s3));
        assert_eq!(composer.spawn_count_for_test(), 1);

        drop((l2, l3, c2, c3));
        // SAFETY: destroys h2 and h3 created on this thread.
        unsafe {
            DestroyWindow(h2).expect("destroy h2");
            DestroyWindow(h3).expect("destroy h3");
        }
    }
}
