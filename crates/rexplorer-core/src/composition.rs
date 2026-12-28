//! Shows pictures in a window with their transparency, through the compositor of Windows.
//!
//! `OpenGL` drivers may draw opaque windows, those of virtual machines above all. They draw out of
//! sight then, and the result goes through here.

use std::cell::RefCell;

use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1, IDXGIFactory2,
    IDXGISwapChain1,
};
use windows::core::Interface;

use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};

const BUFFERS: u32 = 2;

/// Graphics card, as the windows of a thread share it: opening it for each would take memory.
#[derive(Debug, Clone)]
struct Card {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    composer: IDCompositionDevice,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

impl Card {
    fn shared() -> Result<Self> {
        if let Some(card) = CARD.with_borrow(Clone::clone) {
            return Ok(card);
        }
        let card = Self::open().map_err(|err| failed(&err))?;
        CARD.set(Some(card.clone()));
        Ok(card)
    }

    fn open() -> windows::core::Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: valid out-pointers, for the default graphics card, then plain COM calls.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )?;
            let (Some(device), Some(context)) = (device, context) else {
                return Err(E_FAIL.into());
            };
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            Ok(Self {
                composer: DCompositionCreateDevice(&dxgi)?,
                device,
                context,
            })
        }
    }
}

/// Whether a graphics card can take the pictures.
#[must_use]
pub fn is_available() -> bool {
    Card::shared()
        .inspect_err(|err| tracing::debug!(%err, "No graphics card for the pictures"))
        .is_ok()
}

fn failed(err: &windows::core::Error) -> CoreError {
    CoreError::from_windows("window picture", err)
}

/// Picture covering a window. Stays on the thread that created it.
#[derive(Debug)]
pub struct Layer {
    card: Card,
    chain: Option<(IDXGISwapChain1, [u32; 2])>,
    visual: IDCompositionVisual,
    /// Keeps the picture on the window.
    _target: IDCompositionTarget,
}

impl Layer {
    /// Covers `window`, a window of this process, with an empty picture.
    ///
    /// # Errors
    /// Returns an error without a graphics card, or if something already covers the window.
    pub fn new(window: WindowHandle) -> Result<Self> {
        let card = Card::shared()?;
        Self::cover(window, card).map_err(|err| failed(&err))
    }

    fn cover(window: WindowHandle, card: Card) -> windows::core::Result<Self> {
        // SAFETY: plain COM calls on objects that live as long as this value.
        unsafe {
            let target = card.composer.CreateTargetForHwnd(window.as_hwnd(), true)?;
            let visual = card.composer.CreateVisual()?;
            target.SetRoot(&visual)?;
            Ok(Self {
                card,
                chain: None,
                visual,
                _target: target,
            })
        }
    }

    /// Shows a picture of `size` made of rows of `row` bytes: BGRA pixels, with their colors
    /// already multiplied by their opacity. `waits` keeps to the pace of the screen.
    ///
    /// # Errors
    /// Returns an error if the picture is too short or the graphics card stopped.
    pub fn show(&mut self, pixels: &[u8], row: u32, size: [u32; 2], waits: bool) -> Result<()> {
        let [width, height] = size;
        let is_whole = u64::from(row) >= u64::from(width) * 4
            && pixels.len() as u64 >= u64::from(row) * u64::from(height);
        if width == 0 || height == 0 || !is_whole {
            return Err(CoreError::InvalidArgument("incomplete picture"));
        }
        self.send(pixels, row, size, waits).map_err(|err| {
            // The card may be gone: the next layer opens it again.
            CARD.set(None);
            failed(&err)
        })
    }

    /// `pixels` hold at least `row` bytes for each row of `size`.
    fn send(
        &mut self,
        pixels: &[u8],
        row: u32,
        size: [u32; 2],
        waits: bool,
    ) -> windows::core::Result<()> {
        let (chain, is_new) = self.chain(size)?;
        // SAFETY: the picture was checked to be as large as the buffer that receives it.
        unsafe {
            let buffer: ID3D11Texture2D = chain.GetBuffer(0)?;
            self.card
                .context
                .UpdateSubresource(&buffer, 0, None, pixels.as_ptr().cast(), row, 0);
            chain
                .Present(u32::from(waits), DXGI_PRESENT::default())
                .ok()?;
            if is_new {
                self.visual.SetContent(&chain)?;
                self.card.composer.Commit()?;
            }
            Ok(())
        }
    }

    /// Buffers of `size`, and whether they were just created.
    fn chain(&mut self, size: [u32; 2]) -> windows::core::Result<(IDXGISwapChain1, bool)> {
        if let Some((chain, current)) = &mut self.chain {
            if *current != size {
                // SAFETY: no buffer is in use between two pictures.
                unsafe {
                    chain.ResizeBuffers(
                        BUFFERS,
                        size[0],
                        size[1],
                        DXGI_FORMAT_UNKNOWN,
                        DXGI_SWAP_CHAIN_FLAG::default(),
                    )?;
                }
                *current = size;
            }
            return Ok((chain.clone(), false));
        }
        let look = DXGI_SWAP_CHAIN_DESC1 {
            Width: size[0],
            Height: size[1],
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..DXGI_SWAP_CHAIN_DESC1::default()
        };
        // SAFETY: plain COM calls; the description outlives them.
        let chain = unsafe {
            let factory: IDXGIFactory2 = self
                .card
                .device
                .cast::<IDXGIDevice1>()?
                .GetAdapter()?
                .GetParent()?;
            factory.CreateSwapChainForComposition(&self.card.device, &raw const look, None)?
        };
        self.chain = Some((chain.clone(), size));
        Ok((chain, true))
    }
}
