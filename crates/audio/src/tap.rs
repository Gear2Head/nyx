//! The sound itself, for a screen recording: 48 kHz stereo with the moment each packet was heard.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, WAVE_FORMAT_PCM,
    WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::Result;

use crate::capture::Devices;
use crate::reactive::Source;

pub const TAP_RATE: u32 = 48_000;
/// One second, in 100 ns units: the encoder may hold the thread that reads for a while.
const BUFFER: i64 = 10_000_000;
const RETRY: Duration = Duration::from_secs(1);

/// Follows the default device of its source. The thread that uses it has COM initialised.
pub struct Tap {
    source: Source,
    devices: Devices,
    changed: Arc<AtomicBool>,
    stream: Option<Stream>,
    tried: Instant,
}

impl Tap {
    pub fn new(source: Source) -> Result<Self> {
        let changed = Arc::new(AtomicBool::new(false));
        let flag = changed.clone();
        let devices = Devices::new(Box::new(move |which| {
            if which == source {
                flag.store(true, Relaxed);
            }
        }))?;
        let stream = Stream::open(&devices, source).ok();
        Ok(Self {
            source,
            devices,
            changed,
            stream,
            tried: Instant::now(),
        })
    }

    /// Whether there is a device to listen to now.
    pub fn hears(&self) -> bool {
        self.stream.is_some()
    }

    /// Hands on what came since the last call: when it was heard, on the performance counter in
    /// 100 ns units (`None` when Windows does not know), and its frames. Loopback gives nothing
    /// while nothing plays. A lost device is looked for again once a second.
    pub fn read(&mut self, mut emit: impl FnMut(Option<u64>, &[[i16; 2]])) {
        let changed = self.changed.swap(false, Relaxed);
        if changed || (self.stream.is_none() && self.tried.elapsed() >= RETRY) {
            // The old one lets go of its device first.
            self.stream = None;
            self.stream = Stream::open(&self.devices, self.source).ok();
            self.tried = Instant::now();
        }
        if self
            .stream
            .as_ref()
            .is_some_and(|s| s.drain(&mut emit).is_err())
        {
            self.stream = None;
            self.tried = Instant::now();
        }
    }
}

struct Stream {
    packets: IAudioCaptureClient,
    client: IAudioClient,
}

impl Stream {
    fn open(devices: &Devices, source: Source) -> Result<Self> {
        let (flow, flags) = match source {
            Source::System => (eRender, AUDCLNT_STREAMFLAGS_LOOPBACK),
            Source::Microphone => (eCapture, 0),
        };
        let align = size_of::<[i16; 2]>() as u16;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: TAP_RATE,
            nAvgBytesPerSec: TAP_RATE * u32::from(align),
            nBlockAlign: align,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: plain calls on live interfaces; the format outlives the call that reads it.
        unsafe {
            let device = devices.endpoint(flow, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER,
                0,
                &format,
                None,
            )?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Self { packets, client })
        }
    }

    fn drain(&self, emit: &mut impl FnMut(Option<u64>, &[[i16; 2]])) -> Result<()> {
        // SAFETY: a packet is read only between its GetBuffer and ReleaseBuffer, and holds `frames`
        // frames of the format asked for in `open`.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                self.packets
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                if frames == 0 {
                    break;
                }
                let known = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0;
                let at = known.then_some(at);
                if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    emit(at, &vec![[0; 2]; frames as usize]);
                } else {
                    emit(
                        at,
                        std::slice::from_raw_parts(data.cast::<[i16; 2]>(), frames as usize),
                    );
                }
                self.packets.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: a live interface. An invalidated device also fails to stop; releasing the client
        // ends the stream.
        let _ = unsafe { self.client.Stop() };
    }
}
