//! The window's colour under its native views, seen until a view has painted.
//!
//! One pixel of it is drawn once and stretched under each view. It is drawn without the graphics
//! card (`WARP`), so it outlives a reset of the card's driver, and shown by the device of the tree
//! it is under: a visual of another device stayed unseen there in a run on Windows 11.

use flui_platform::Brightness;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDevice, IDCompositionDevice2, IDCompositionSurface,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface as _;

/// The pixel, and what draws it.
pub(super) struct Backing {
    painter: ID3D11Device,
    strokes: ID3D11DeviceContext,
    pixel: IDCompositionSurface,
    /// What it was painted for, `None` while a painting failed halfway.
    painted: Option<Brightness>,
}

impl Backing {
    /// The colour of a window that is drawn in `appearance`, for the tree of `device`, whose
    /// commit shows it.
    pub(super) fn new(
        device: &IDCompositionDevice,
        appearance: Brightness,
    ) -> windows::core::Result<Self> {
        let (mut painter, mut strokes) = (None, None);
        // SAFETY: the two out-parameters are stack locals, and no adapter, module or list of
        // feature levels is given.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut painter),
                None,
                Some(&raw mut strokes),
            )?;
        }
        let (painter, strokes) = (painter.zip(strokes)).ok_or_else(windows::core::Error::empty)?;
        let device: IDCompositionDevice2 = device.cast()?;
        // SAFETY: calls on objects made here and on the caller's device.
        let pixel = unsafe {
            let factory = device.CreateSurfaceFactory(&painter.cast::<IDXGIDevice>()?)?;
            factory.CreateSurface(1, 1, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_IGNORE)?
        };
        let mut backing = Self {
            painter,
            strokes,
            pixel,
            painted: None,
        };
        backing.paint(appearance)?;
        Ok(backing)
    }

    /// Has it in the colour of a window that is drawn in `appearance` from the next commit.
    pub(super) fn paint(&mut self, appearance: Brightness) -> windows::core::Result<()> {
        if self.painted != Some(appearance) {
            self.painted = None;
            self.draw(appearance)?;
            self.painted = Some(appearance);
        }
        Ok(())
    }

    pub(super) fn pixel(&self) -> &IDCompositionSurface {
        &self.pixel
    }

    fn draw(&self, appearance: Brightness) -> windows::core::Result<()> {
        // `COLOR_WINDOW` of the light theme, and the ground of the dark one.
        let level = if appearance.is_dark() {
            32.0 / 255.0
        } else {
            1.0
        };
        let mut offset = windows::Win32::Foundation::POINT::default();
        // SAFETY: the texture is the surface's until `EndDraw`, which follows whatever the drawing
        // answers; the out-parameters are stack locals.
        unsafe {
            let texture: ID3D11Texture2D = self.pixel.BeginDraw(None, &raw mut offset)?;
            let mut target: Option<ID3D11RenderTargetView> = None;
            let made = (self.painter).CreateRenderTargetView(&texture, None, Some(&raw mut target));
            if let Some(target) = &target {
                (self.strokes).ClearRenderTargetView(target, &[level, level, level, 1.0]);
            }
            let ended = self.pixel.EndDraw();
            made.and(ended)
        }
    }
}
