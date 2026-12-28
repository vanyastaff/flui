//! The `DirectComposition` tree of a window: a root that shows one layer at a
//! time, each the composition surface a swap chain of the renderer presents to
//! (ADR-0500).

use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::mpsc;
use std::thread::JoinHandle;

use flui_platform::{LayerSurface, SurfaceLayers};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::DirectComposition::{
    COMPOSITIONOBJECT_READ, COMPOSITIONOBJECT_WRITE, DCompositionCreateDevice2,
    DCompositionCreateSurfaceHandle, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};

/// The layers of one window, whose tree lives on a thread of its own.
///
/// The renderer that holds this moves between threads until it presents, and the
/// tree's COM interfaces are not `Send`. The thread sleeps but for the moment a
/// layer is shown.
pub(super) struct WindowLayers {
    /// Surfaces to show, taken by the thread. `None` once dropped, which ends it.
    to_show: Option<mpsc::Sender<OwnedHandle>>,
    /// One answer to each: whether the window shows it.
    shown: mpsc::Receiver<bool>,
    composer: Option<JoinHandle<()>>,
}

impl WindowLayers {
    /// The layers of `hwnd`, a window of this process that has none: one tree at
    /// a time may be under a window's children.
    pub(super) fn try_new(hwnd: HWND) -> std::io::Result<Self> {
        let (to_show, surfaces) = mpsc::channel::<OwnedHandle>();
        let (answer, shown) = mpsc::channel();
        let (made, tree) = mpsc::channel();
        let window = hwnd.0.addr();
        let composer = std::thread::Builder::new()
            .name("flui-window-layers".into())
            .spawn(move || {
                let hwnd = HWND(std::ptr::without_provenance_mut(window));
                let tree = match LayerTree::try_new(hwnd) {
                    Ok(tree) => tree,
                    Err(error) => {
                        let _ = made.send(Err(error.into()));
                        return;
                    }
                };
                let _ = made.send(Ok(()));
                for surface in surfaces {
                    let result = tree.show(&surface);
                    if let Err(error) = &result {
                        tracing::warn!(%error, "DirectComposition did not show a window's layer");
                    }
                    let _ = answer.send(result.is_ok());
                }
            })?;
        let layers = Self {
            to_show: Some(to_show),
            shown,
            composer: Some(composer),
        };
        tree.recv()
            .unwrap_or_else(|_| Err(std::io::Error::other("the layer tree's thread ended")))?;
        Ok(layers)
    }
}

impl SurfaceLayers for WindowLayers {
    fn add(&mut self) -> Option<LayerSurface> {
        let access = (COMPOSITIONOBJECT_READ | COMPOSITIONOBJECT_WRITE).cast_unsigned();
        // SAFETY: no security attributes: the handle is not inherited.
        let made = unsafe { DCompositionCreateSurfaceHandle(access, None) };
        // SAFETY: the call made this handle for its caller, who owns it alone.
        made.map(|handle| unsafe { OwnedHandle::from_raw_handle(handle.0) })
            .inspect_err(|error| {
                tracing::warn!(%error, "DirectComposition made no surface for a window's layer");
            })
            .ok()
            // SAFETY: the call above made the handle for a surface.
            .map(|handle| unsafe { LayerSurface::from_composition(handle) })
    }

    fn show(&mut self, layer: &LayerSurface) -> bool {
        // Another thread's, so a handle of its own.
        let (Ok(surface), Some(to_show)) = (layer.as_handle().try_clone_to_owned(), &self.to_show)
        else {
            return false;
        };
        to_show.send(surface).is_ok() && self.shown.recv().unwrap_or(false)
    }
}

/// The window shows no layer once this returns.
impl Drop for WindowLayers {
    fn drop(&mut self) {
        self.to_show = None;
        if let Some(composer) = self.composer.take() {
            let _ = composer.join();
        }
    }
}

/// The tree itself. A layer is a visual under the root, as large as its swap
/// chain and cut at the window's edge.
struct LayerTree {
    device: IDCompositionDevice,
    /// The window's hold on the tree: it shows nothing of it once this is
    /// released.
    _target: IDCompositionTarget,
    root: IDCompositionVisual,
}

impl LayerTree {
    fn try_new(hwnd: HWND) -> windows::core::Result<Self> {
        // SAFETY: calls on objects made here and held for each call. The window
        // is of another thread of the process, and one already destroyed makes
        // the call that names it fail.
        unsafe {
            let device: IDCompositionDevice = DCompositionCreateDevice2(None)?;
            // Under the window's child windows, if it has any.
            let target = device.CreateTargetForHwnd(hwnd, false)?;
            let root = device.CreateVisual()?;
            target.SetRoot(&root)?;
            Ok(Self {
                device,
                _target: target,
                root,
            })
        }
    }

    /// The root shows `surface` alone.
    fn show(&self, surface: &OwnedHandle) -> windows::core::Result<()> {
        // SAFETY: calls on objects of this tree, and `surface` is an open
        // composition surface handle for the call that reads it. Nothing
        // changes on the screen before the commit, which changes it at once.
        unsafe {
            let content = self
                .device
                .CreateSurfaceFromHandle(HANDLE(surface.as_raw_handle()))?;
            let layer = self.device.CreateVisual()?;
            layer.SetContent(&content)?;
            self.root.RemoveAllVisuals()?;
            self.root.AddVisual(&layer, false, None)?;
            self.device.Commit()
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::{LayerSurface, WindowOptions};
    use flui_testing::{
        window_commands::AdmitAndApply as _, window_handler::RecordingWindowHandler,
    };

    use crate::platform::Platform as _;

    /// A window shows its layers one after the other, any one it is given and again,
    /// and says when it shows none. It has one tree at a time: a second is refused
    /// while the first lives, and a window whose layers are dropped takes new ones
    /// at once.
    ///
    /// Red-check: keep the tree's thread running past the drop, and the window
    /// refuses the tree after it; answer `show` before the thread did, and a handle
    /// of a file counts as shown.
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
            // SAFETY: a file is no surface, which is the case under test: no swap chain
            // is made on it, and DirectComposition refuses to show it.
            let file = unsafe { LayerSurface::from_composition(file.into()) };
            assert!(!layers.show(&file));
        }
        window.close_now();
        assert!(target.layers().is_none(), "the window is closed");
    }
}
