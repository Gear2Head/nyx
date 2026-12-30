//! The pictures of one monitor: Windows hands them over on the graphics card, where they are made
//! into the size and the colours the encoder takes.

use std::{
    mem::ManuallyDrop,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{HMODULE, POINT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device,
                ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
                ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
            Gdi::{
                GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
            },
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
        UI::WindowsAndMessaging::GetCursorPos,
    },
    core::{Interface, Result, factory},
};

use crate::time::{FPS, fit};

pub enum Picture {
    /// Nothing on the screen moved.
    Same,
    New(ID3D11Texture2D),
    /// The monitor has another size now.
    Resized,
}

pub struct Screen {
    monitor: HMONITOR,
    gone: Arc<AtomicBool>,
    size: SizeInt32,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    painter: Painter,
}

impl Screen {
    /// Begins to take the monitor under the pointer.
    pub fn open() -> Result<Self> {
        // SAFETY: plain calls; the one out pointer lives through its call.
        let monitor = unsafe {
            let mut at = POINT::default();
            GetCursorPos(&mut at)?;
            MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY)
        };
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: a handle Windows just gave; one that is gone only fails.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        let gone = Arc::new(AtomicBool::new(false));
        let flag = gone.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Relaxed);
            Ok(())
        }))?;
        let size = item.Size()?;
        let painter = Painter::new(size)?;
        let dxgi: IDXGIDevice = painter.device.cast()?;
        // SAFETY: a live device.
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.StartCapture()?;
        Ok(Self {
            monitor,
            gone,
            size,
            pool,
            session,
            painter,
        })
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.painter.device
    }

    /// The size of the film.
    pub fn film(&self) -> (u32, u32) {
        self.painter.film
    }

    /// Whether the monitor was taken away.
    pub fn gone(&self) -> bool {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure says its size and lives through the call.
        self.gone.load(Relaxed) || !unsafe { GetMonitorInfoW(self.monitor, &mut info) }.as_bool()
    }

    /// The newest picture since the last call.
    pub fn picture(&self) -> Result<Picture> {
        let mut newest = None;
        loop {
            match self.pool.TryGetNextFrame() {
                Ok(frame) => {
                    if let Some(old) = newest.replace(frame) {
                        old.Close()?;
                    }
                }
                // No frame is an empty answer, not a failure.
                Err(e) if e.code().is_ok() => break,
                Err(e) => return Err(e),
            }
        }
        let Some(frame) = newest else {
            return Ok(Picture::Same);
        };
        if frame.ContentSize()? != self.size {
            return Ok(Picture::Resized);
        }
        let surface: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the surface of a live frame.
        let texture: ID3D11Texture2D = unsafe { surface.GetInterface()? };
        let film = self.painter.paint(&texture)?;
        frame.Close()?;
        Ok(Picture::New(film))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // Either also ends with its last reference.
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Makes a picture of the screen into one of the film, on the graphics card.
struct Painter {
    device: ID3D11Device,
    film: (u32, u32),
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    kinds: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Painter {
    fn new(size: SizeInt32) -> Result<Self> {
        let (width, height) = (size.Width.max(1) as u32, size.Height.max(1) as u32);
        let film = fit(width, height);
        // SAFETY: plain calls on live interfaces; what they fill and read outlives them.
        unsafe {
            let (mut device, mut context) = (None::<ID3D11Device>, None::<ID3D11DeviceContext>);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(windows::core::Error::empty)?;
            let context = context.ok_or_else(windows::core::Error::empty)?;
            // The encoder draws from threads of its own.
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let (video, context) = (
                device.cast::<ID3D11VideoDevice>()?,
                context.cast::<ID3D11VideoContext>()?,
            );
            let rate = DXGI_RATIONAL {
                Numerator: FPS,
                Denominator: 1,
            };
            let kinds =
                video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: width,
                    InputHeight: height,
                    OutputFrameRate: rate,
                    OutputWidth: film.0,
                    OutputHeight: film.1,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
            let processor = video.CreateVideoProcessor(&kinds, 0)?;
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            // From the full range of the screen to BT.709 in 16-235, as `film.rs` says of it.
            context.VideoProcessorSetStreamColorSpace(
                &processor,
                0,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 },
            );
            context.VideoProcessorSetOutputColorSpace(
                &processor,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: 1 << 2 | 1 << 4,
                },
            );
            Ok(Self {
                device,
                film,
                video,
                context,
                kinds,
                processor,
            })
        }
    }

    /// Paints into a new texture, as the encoder may still read the last one.
    fn paint(&self, from: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: self.film.0,
            Height: self.film.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
            ..Default::default()
        };
        // Both views show the first and only picture of their texture, which zeroes say.
        let input = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let output = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        // SAFETY: plain calls on live interfaces; what they fill and read outlives them.
        unsafe {
            let (mut film, mut source, mut target) = (None, None, None);
            self.device.CreateTexture2D(&desc, None, Some(&mut film))?;
            let film = film.ok_or_else(windows::core::Error::empty)?;
            self.video.CreateVideoProcessorInputView(
                from,
                &self.kinds,
                &input,
                Some(&mut source),
            )?;
            self.video.CreateVideoProcessorOutputView(
                &film,
                &self.kinds,
                &output,
                Some(&mut target),
            )?;
            let target = target.ok_or_else(windows::core::Error::empty)?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(source),
                ..Default::default()
            };
            let painted = self.context.VideoProcessorBlt(
                &self.processor,
                &target,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            painted.map(|()| film)
        }
    }
}
