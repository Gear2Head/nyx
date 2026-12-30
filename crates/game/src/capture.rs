//! Screen capture through DXGI Desktop Duplication. The window is copied and scaled down on
//! the GPU; only small pictures reach the CPU.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG, HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::core::{Error, Interface, Result};

use crate::vision::{Image, Region, half_to_f32, scrgb_to_srgb8};

const MAX_TEXTURE: i32 = 16_384;
/// Smallest mip level is about this wide; nothing needs less.
const SMALLEST_SIDE: u32 = 80;
const STAGING_SLOTS: usize = 12;

/// Duplicates the monitor a window is on. Any error means: drop it and open a new one.
pub struct Capture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    desktop: RECT,
    rotation: DXGI_MODE_ROTATION,
    picture: Option<Picture>,
    staging: Vec<(u32, u32, ID3D11Texture2D)>,
    /// Last, so the duplication is gone before the output counts as free again.
    _turn: Turn,
}

/// Windows refuses a second duplication of an output in the same process, so the captures of
/// this process take turns per monitor: the watcher's own always win, and a guest (the room
/// picture of the app) gives way and sees the watcher's small pictures instead. The last in the row
/// (the glass behind the island) gives way to both.
struct Turns {
    /// Monitors with a watcher capture that is open or being opened, once per capture.
    watchers: Vec<usize>,
    /// The monitor of the guest capture.
    guest: Option<usize>,
    /// The monitor of the capture that is last in the row.
    last: Option<usize>,
    /// The monitor whose watcher pictures a guest wants, and the newest of them.
    wanted: Option<usize>,
    latest: Option<Image>,
}

static TURNS: Mutex<Turns> = Mutex::new(Turns {
    watchers: Vec::new(),
    guest: None,
    last: None,
    wanted: None,
    latest: None,
});
/// How long a capture waits for one behind it to give its place back.
const GUEST_YIELD: Duration = Duration::from_millis(600);

fn turns() -> MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handles are compared only, never used, so they are kept as numbers.
fn key(monitor: HMONITOR) -> usize {
    monitor.0 as usize
}

/// A place in [`TURNS`] that is given back when it is dropped, also on a panic.
struct Turn {
    monitor: usize,
    rank: Rank,
}

#[derive(Clone, Copy, PartialEq)]
enum Rank {
    Watcher,
    Guest,
    Last,
}

impl Turn {
    fn watcher(monitor: HMONITOR) -> Self {
        let monitor = key(monitor);
        turns().watchers.push(monitor);
        Self {
            monitor,
            rank: Rank::Watcher,
        }
    }

    /// `None` while another capture uses the monitor, or another guest exists.
    fn guest(monitor: HMONITOR) -> Option<Self> {
        let monitor = key(monitor);
        let mut t = turns();
        if t.guest.is_some() || t.watchers.contains(&monitor) {
            return None;
        }
        t.guest = Some(monitor);
        Some(Self {
            monitor,
            rank: Rank::Guest,
        })
    }

    /// `None` while anything watches a game, or another capture uses the monitor.
    fn last(monitor: HMONITOR) -> Option<Self> {
        if last_yields(monitor) {
            return None;
        }
        let monitor = key(monitor);
        let mut t = turns();
        if t.last.is_some() {
            return None;
        }
        t.last = Some(monitor);
        Some(Self {
            monitor,
            rank: Rank::Last,
        })
    }

    /// Waits a moment until those behind this one have given its monitor back.
    fn wait(&self) {
        let until = Instant::now() + GUEST_YIELD;
        let busy = || {
            let t = turns();
            let guest = self.rank == Rank::Watcher && t.guest == Some(self.monitor);
            guest || t.last == Some(self.monitor)
        };
        while busy() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut t = turns();
        match self.rank {
            Rank::Guest => t.guest = None,
            Rank::Last => t.last = None,
            Rank::Watcher => {
                if let Some(i) = t.watchers.iter().position(|m| *m == self.monitor) {
                    t.watchers.swap_remove(i);
                }
            }
        }
    }
}

/// A watcher capture of `monitor` is open or being opened, so a guest must not hold one.
pub fn watcher_busy(monitor: HMONITOR) -> bool {
    turns().watchers.contains(&key(monitor))
}

/// A game is watched, or a guest captures `monitor`, so the last in the row must not hold it.
pub fn last_yields(monitor: HMONITOR) -> bool {
    let t = turns();
    !t.watchers.is_empty() || t.guest == Some(key(monitor))
}

/// Asks for the watcher's pictures of `monitor`, or with `None` stops them.
pub fn share_pictures(monitor: Option<HMONITOR>) {
    let mut t = turns();
    t.wanted = monitor.map(key);
    if t.wanted.is_none() {
        t.latest = None;
    }
}

/// The watcher's newest picture since the last call, at most 160 pixels a side.
pub fn shared_picture() -> Option<Image> {
    turns().latest.take()
}

/// Hands the watcher's current picture of `monitor` to a guest that asked for it.
pub(crate) fn offer_picture(monitor: HMONITOR, picture: &Image) {
    let mut t = turns();
    if t.wanted == Some(key(monitor)) {
        t.latest = Some(picture.clone());
    }
}

/// GPU copy of the window with mip levels, in the panel's own orientation.
struct Picture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    format: DXGI_FORMAT,
    /// Upright window size.
    size: (i32, i32),
    levels: u32,
}

impl Capture {
    /// Opens a capture for the watcher. A guest capture of the monitor is asked to close first.
    pub fn open(monitor: HMONITOR) -> Result<Self> {
        let turn = Turn::watcher(monitor);
        turn.wait();
        Self::create(monitor, turn)
    }

    /// Opens a capture that closes as soon as [`watcher_busy`] says so. Refused while the
    /// watcher captures the same monitor.
    pub fn open_guest(monitor: HMONITOR) -> Result<Self> {
        let turn = Turn::guest(monitor).ok_or_else(|| Error::from(E_ACCESSDENIED))?;
        turn.wait();
        Self::create(monitor, turn)
    }

    /// Opens a capture that closes as soon as [`last_yields`] says so, for what is only pretty.
    pub fn open_last(monitor: HMONITOR) -> Result<Self> {
        let turn = Turn::last(monitor).ok_or_else(|| Error::from(E_ACCESSDENIED))?;
        Self::create(monitor, turn)
    }

    fn create(monitor: HMONITOR, turn: Turn) -> Result<Self> {
        let (adapter, output, desc) = find_output(monitor)?;
        let (mut device, mut context) = (None, None);
        // SAFETY: plain COM calls; out-pointers refer to live locals.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_SINGLETHREADED
                    | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                Some(&[D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device = device.ok_or_else(Error::empty)?;
        let context = context.ok_or_else(Error::empty)?;
        // The newer call keeps HDR desktops in their float format. It needs per-monitor DPI
        // awareness and Windows 10 1703; the older one always delivers 8-bit.
        let formats = [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT];
        // SAFETY: the device outlives the call.
        let duplication = unsafe {
            output
                .cast::<IDXGIOutput5>()
                .and_then(|o| o.DuplicateOutput1(&device, 0, &formats))
                .or_else(|_| output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device))?
        };
        Ok(Self {
            device,
            context,
            duplication,
            desktop: desc.DesktopCoordinates,
            rotation: desc.Rotation,
            picture: None,
            staging: Vec::new(),
            _turn: turn,
        })
    }

    pub(crate) fn has_picture(&self) -> bool {
        self.picture.is_some()
    }

    /// Copies the newest frame of `window` (screen pixels) to the GPU picture. Returns false
    /// when the screen did not change. Never waits for a frame.
    pub fn acquire(&mut self, window: RECT) -> Result<bool> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: both pointers refer to live locals.
        match unsafe {
            self.duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
        } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(e) => return Err(e),
        }
        // Without a present time only the mouse pointer moved.
        let copied = if info.LastPresentTime == 0 && self.picture.is_some() {
            Ok(false)
        } else {
            resource
                .ok_or_else(Error::empty)
                .and_then(|r| r.cast())
                .and_then(|frame| self.copy_window(&frame, window))
                .map(|()| true)
        };
        // SAFETY: a frame is held since the acquire above.
        unsafe { self.duplication.ReleaseFrame()? };
        copied
    }

    fn copy_window(&mut self, frame: &ID3D11Texture2D, window: RECT) -> Result<()> {
        let d = self.desktop;
        let (desktop_w, desktop_h) = (d.right - d.left, d.bottom - d.top);
        let size = (window.right - window.left, window.bottom - window.top);
        if size.0 <= 0 || size.1 <= 0 || size.0 > MAX_TEXTURE || size.1 > MAX_TEXTURE {
            return Err(E_INVALIDARG.into());
        }
        let area = to_panel(
            [
                window.left - d.left,
                window.top - d.top,
                window.right - d.left,
                window.bottom - d.top,
            ],
            self.rotation,
            (desktop_w, desktop_h),
        );
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` is a live local.
        unsafe { frame.GetDesc(&mut desc) };
        let panel = ((area[2] - area[0]) as u32, (area[3] - area[1]) as u32);
        if !self
            .picture
            .as_ref()
            .is_some_and(|p| p.format == desc.Format && p.size == size)
        {
            self.staging.clear();
            self.picture = None;
            self.picture = Some(Picture::new(&self.device, desc.Format, size, panel)?);
        }
        let Some(picture) = &self.picture else {
            return Err(Error::empty());
        };
        // Parts of the window outside this monitor stay black.
        let left = area[0].max(0);
        let top = area[1].max(0);
        let right = area[2].min(desc.Width as i32);
        let bottom = area[3].min(desc.Height as i32);
        if left >= right || top >= bottom {
            return Err(E_INVALIDARG.into());
        }
        let source = D3D11_BOX {
            left: left as u32,
            top: top as u32,
            front: 0,
            right: right as u32,
            bottom: bottom as u32,
            back: 1,
        };
        // SAFETY: the box is inside the frame, and the target has the size of the whole window.
        unsafe {
            self.context.CopySubresourceRegion(
                &picture.texture,
                0,
                (left - area[0]) as u32,
                (top - area[1]) as u32,
                0,
                frame,
                0,
                Some(&source),
            );
            self.context.GenerateMips(&picture.view);
        }
        Ok(())
    }

    /// Reads part of the last copied window, scaled down until no side exceeds `max_side`.
    pub fn read(&mut self, region: Region, max_side: u32) -> Result<Image> {
        let Some(picture) = &self.picture else {
            return Err(Error::empty());
        };
        if !region.is_valid() {
            return Err(E_INVALIDARG.into());
        }
        let (w, h) = (picture.size.0 as u32, picture.size.1 as u32);
        let (l, t, r, b) = region.pixels(w, h);
        let level = mip_level((r - l).max(b - t), max_side, picture.levels);
        let (w, h) = ((w >> level).max(1), (h >> level).max(1));
        let (l, t, r, b) = region.pixels(w, h);
        let area = to_panel(
            [l as i32, t as i32, r as i32, b as i32],
            self.rotation,
            (w as i32, h as i32),
        )
        .map(|v| v as u32);
        let (width, height) = (area[2] - area[0], area[3] - area[1]);
        let staging = match self
            .staging
            .iter()
            .position(|s| (s.0, s.1) == (width, height))
        {
            Some(i) => self.staging[i].2.clone(),
            None => {
                let texture = staging_texture(&self.device, picture.format, width, height)?;
                if self.staging.len() == STAGING_SLOTS {
                    self.staging.remove(0);
                }
                self.staging.push((width, height, texture.clone()));
                texture
            }
        };
        let source = D3D11_BOX {
            left: area[0],
            top: area[1],
            front: 0,
            right: area[2],
            bottom: area[3],
            back: 1,
        };
        let hdr = picture.format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let pixel_size = if hdr { 8 } else { 4 };
        let (up_w, up_h) = (r - l, b - t);
        let mut rgba = Vec::with_capacity((up_w * up_h * 4) as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the box is inside the mip level and as large as the staging texture. While it
        // is mapped, every row holds at least `width` pixels and the last row ends inside it.
        unsafe {
            self.context.CopySubresourceRegion(
                &staging,
                0,
                0,
                0,
                0,
                &picture.texture,
                level,
                Some(&source),
            );
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let len = pitch * (height as usize - 1) + width as usize * pixel_size;
            let data = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), len);
            for y in 0..up_h as i32 {
                for x in 0..up_w as i32 {
                    let [px, py, ..] = to_panel(
                        [x, y, x + 1, y + 1],
                        self.rotation,
                        (up_w as i32, up_h as i32),
                    );
                    let at = py as usize * pitch + px as usize * pixel_size;
                    rgba.extend(to_rgba(&data[at..at + pixel_size], hdr));
                }
            }
            self.context.Unmap(&staging, 0);
        }
        Ok(Image {
            width: up_w,
            height: up_h,
            rgba,
        })
    }
}

impl Picture {
    fn new(
        device: &ID3D11Device,
        format: DXGI_FORMAT,
        size: (i32, i32),
        panel: (u32, u32),
    ) -> Result<Self> {
        if format != DXGI_FORMAT_B8G8R8A8_UNORM && format != DXGI_FORMAT_R16G16B16A16_FLOAT {
            return Err(DXGI_ERROR_UNSUPPORTED.into());
        }
        let largest = panel.0.max(panel.1);
        let levels = mip_level(largest, SMALLEST_SIDE, u32::MAX) + 1;
        // An sRGB view makes the mips average light, as the room mixes it, not encoded values.
        // Copies keep the bytes, so frames and staging stay in the plain format.
        let srgb = DXGI_FORMAT_B8G8R8A8_UNORM_SRGB;
        let mips = D3D11_FORMAT_SUPPORT_MIP_AUTOGEN.0 as u32;
        // SAFETY: plain COM call.
        let srgb_mips = unsafe { device.CheckFormatSupport(srgb) }.is_ok_and(|s| s & mips != 0);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: panel.0,
            Height: panel.1,
            MipLevels: levels,
            ArraySize: 1,
            Format: if format == DXGI_FORMAT_B8G8R8A8_UNORM && srgb_mips {
                srgb
            } else {
                format
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        };
        let (mut texture, mut view) = (None, None);
        // SAFETY: descriptions and out-pointers refer to live locals.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(Error::empty)?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            let view = view.ok_or_else(Error::empty)?;
            Ok(Self {
                texture,
                view,
                format,
                size,
                levels,
            })
        }
    }
}

fn staging_texture(
    device: &ID3D11Device,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: the description and the out-pointer refer to live locals.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    texture.ok_or_else(Error::empty)
}

/// Finds the output on whichever adapter drives the monitor.
fn find_output(monitor: HMONITOR) -> Result<(IDXGIAdapter1, IDXGIOutput, DXGI_OUTPUT_DESC)> {
    // SAFETY: plain COM calls; both loops end at the first index without an entry.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapters = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        for adapter in adapters {
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                let desc = output.GetDesc()?;
                if desc.Monitor == monitor {
                    return Ok((adapter, output, desc));
                }
            }
        }
    }
    Err(DXGI_ERROR_NOT_FOUND.into())
}

/// Lowest level at which a side of `length` fits into `max_side`.
fn mip_level(length: u32, max_side: u32, levels: u32) -> u32 {
    (0..levels.min(16))
        .find(|l| length >> l <= max_side)
        .unwrap_or(levels.min(16) - 1)
}

/// Maps an upright rectangle `[left, top, right, bottom]` inside an upright area to the
/// orientation in which a rotated monitor delivers its frames.
fn to_panel([l, t, r, b]: [i32; 4], rotation: DXGI_MODE_ROTATION, (w, h): (i32, i32)) -> [i32; 4] {
    match rotation {
        DXGI_MODE_ROTATION_ROTATE90 => [t, w - r, b, w - l],
        DXGI_MODE_ROTATION_ROTATE180 => [w - r, h - b, w - l, h - t],
        DXGI_MODE_ROTATION_ROTATE270 => [h - b, l, h - t, r],
        _ => [l, t, r, b],
    }
}

fn to_rgba(pixel: &[u8], hdr: bool) -> [u8; 4] {
    if hdr {
        let channel =
            |i: usize| scrgb_to_srgb8(half_to_f32(u16::from_le_bytes([pixel[i], pixel[i + 1]])));
        [channel(0), channel(2), channel(4), 255]
    } else {
        [pixel[2], pixel[1], pixel[0], 255]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_maps_rectangles_and_stays_in_bounds() {
        let rect = [10, 20, 40, 30];
        let size = (100, 200);
        assert_eq!(to_panel(rect, DXGI_MODE_ROTATION_IDENTITY, size), rect);
        assert_eq!(
            to_panel(rect, DXGI_MODE_ROTATION_ROTATE90, size),
            [20, 60, 30, 90]
        );
        assert_eq!(
            to_panel(rect, DXGI_MODE_ROTATION_ROTATE180, size),
            [60, 170, 90, 180]
        );
        assert_eq!(
            to_panel(rect, DXGI_MODE_ROTATION_ROTATE270, size),
            [170, 10, 180, 40]
        );
    }

    /// Tests that change [`TURNS`] run one at a time.
    static TURNS_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn a_guest_gives_way_to_the_watcher_of_its_monitor_only() {
        let _one = TURNS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let [here, there] = [7usize, 8].map(|i| HMONITOR(i as _));
        let watcher = Turn::watcher(here);
        assert!(watcher_busy(here) && !watcher_busy(there));
        let refused = Capture::open_guest(here);
        assert_eq!(refused.err().map(|e| e.code()), Some(E_ACCESSDENIED));
        let guest = Turn::guest(there).expect("another monitor is free");
        assert!(Turn::guest(there).is_none(), "one guest at a time");
        drop((watcher, guest));
        assert!(!watcher_busy(here));
        assert!(Turn::guest(here).is_some(), "given back on drop");
    }

    #[test]
    fn the_last_in_the_row_gives_way_to_all() {
        let _one = TURNS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let [here, there] = [7usize, 8].map(|i| HMONITOR(i as _));
        let last = Turn::last(here).expect("nobody else captures");
        assert!(Turn::last(there).is_none(), "one at a time");
        let guest = Turn::guest(here).expect("the last one does not keep a guest out");
        assert!(last_yields(here) && !last_yields(there));
        let holds = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(last);
        });
        guest.wait();
        assert!(turns().last.is_none(), "waited for its place");
        holds.join().unwrap();
        assert!(Turn::last(here).is_none());
        drop(guest);
        let watcher = Turn::watcher(there);
        assert!(
            Turn::last(here).is_none(),
            "nothing while a game is watched"
        );
        drop(watcher);
        assert!(Turn::last(here).is_some(), "given back on drop");
    }

    #[test]
    fn a_guest_sees_only_the_pictures_it_asked_for() {
        let _one = TURNS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let [here, there] = [7usize, 8].map(|i| HMONITOR(i as _));
        let picture = Image {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        };
        offer_picture(here, &picture);
        assert_eq!(shared_picture(), None, "nobody asked");
        share_pictures(Some(here));
        offer_picture(there, &picture);
        assert_eq!(shared_picture(), None, "another monitor");
        offer_picture(here, &picture);
        assert_eq!(shared_picture(), Some(picture.clone()));
        assert_eq!(shared_picture(), None, "taken once");
        offer_picture(here, &picture);
        share_pictures(None);
        assert_eq!(shared_picture(), None, "dropped when no longer wanted");
    }

    #[test]
    fn mip_levels() {
        assert_eq!(mip_level(1920, 160, 10), 4);
        assert_eq!(mip_level(100, 160, 10), 0);
        assert_eq!(mip_level(3840, 10, 3), 2);
    }

    #[test]
    fn pixel_formats() {
        assert_eq!(to_rgba(&[1, 2, 3, 4], false), [3, 2, 1, 255]);
        assert_eq!(
            to_rgba(&[0, 0x7e, 0, 0xfc, 0, 0, 0, 0], true),
            [0, 0, 0, 255]
        );
        assert_eq!(
            to_rgba(&[0, 0x41, 0, 0, 0, 0, 0, 0], true),
            [255, 0, 0, 255]
        );
    }
}
