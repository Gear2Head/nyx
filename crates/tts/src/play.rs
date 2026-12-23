//! Mono 16-bit speech to the default speaker through shared-mode WASAPI, which converts the rate.

use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

/// 500 ms device buffer, in 100 ns units.
const BUFFER: i64 = 5_000_000;
/// How far writing runs ahead of what is heard, so the mouth level lags by at most this.
const LEAD: Duration = Duration::from_millis(120);
const TICK: Duration = Duration::from_millis(5);
/// How long the device may take nothing: one that stops consuming must not hold the speaker
/// for ever.
const STALL: Duration = Duration::from_secs(2);
/// RMS of loud speech maps to about 1.
const LEVEL_GAIN: f32 = 3.0;

pub struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    pub rate: u32,
    frames: u32,
    started: bool,
}

impl Output {
    /// COM must be initialised on this thread.
    pub fn open(rate: u32) -> windows::core::Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER,
                0,
                &format,
                None,
            )?;
            let frames = client.GetBufferSize()?;
            let render = client.GetService()?;
            Ok(Self {
                client,
                render,
                rate,
                frames,
                started: false,
            })
        }
    }

    /// Writes `samples` as room frees up and tells `heard` how loud each piece is and whether the
    /// sound runs by then; `Ok(false)` with the sound cut once `stopped` says so or
    /// the device takes nothing for [`STALL`]. That is no error, as an error blames the voice.
    pub fn write(
        &mut self,
        samples: &[i16],
        heard: &dyn Fn(f32, bool),
        stopped: &dyn Fn() -> bool,
    ) -> windows::core::Result<bool> {
        let lead = (self.rate as u128 * LEAD.as_millis() / 1000) as u32;
        let mut rest = samples;
        let mut moved = Instant::now();
        while !rest.is_empty() {
            if stopped() {
                self.halt();
                return Ok(false);
            }
            let padding = unsafe { self.client.GetCurrentPadding()? };
            let room = (self.frames - padding.min(self.frames)).min(lead.saturating_sub(padding));
            if room == 0 {
                if moved.elapsed() > STALL {
                    self.halt();
                    return Ok(false);
                }
                self.begin()?;
                thread::sleep(TICK);
                continue;
            }
            let count = room.min(rest.len() as u32);
            let (now, later) = rest.split_at(count as usize);
            unsafe {
                let data = self.render.GetBuffer(count)?;
                std::ptr::copy_nonoverlapping(now.as_ptr(), data.cast::<i16>(), now.len());
                self.render.ReleaseBuffer(count, 0)?;
            }
            heard(loudness(now), self.started);
            rest = later;
            moved = Instant::now();
        }
        Ok(true)
    }

    /// Waits until everything written was heard; `Ok(false)` if `stopped` cut it, the device took
    /// nothing or nothing was left to hear.
    pub fn drain(&mut self, stopped: &dyn Fn() -> bool) -> windows::core::Result<bool> {
        let waits = unsafe { self.client.GetCurrentPadding()? } > 0;
        self.begin()?;
        let deadline = Instant::now() + STALL;
        while unsafe { self.client.GetCurrentPadding()? } > 0 && Instant::now() < deadline {
            if stopped() {
                self.halt();
                return Ok(false);
            }
            thread::sleep(TICK);
        }
        Ok(waits && unsafe { self.client.GetCurrentPadding()? } == 0)
    }

    fn begin(&mut self) -> windows::core::Result<()> {
        if !self.started {
            unsafe { self.client.Start()? };
            self.started = true;
        }
        Ok(())
    }

    /// Cuts the sound at once.
    pub fn halt(&mut self) {
        // A device that went away fails both; the client is dropped next anyway.
        unsafe {
            let _ = self.client.Stop();
            let _ = self.client.Reset();
        }
        self.started = false;
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// RMS of `samples` scaled to 0..1, the level a mouth can follow.
pub fn loudness(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let rms = (sum / samples.len() as f64).sqrt() as f32 / 32768.0;
    (rms * LEVEL_GAIN).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_is_bounded() {
        assert_eq!(loudness(&[]), 0.0);
        assert_eq!(loudness(&[0; 100]), 0.0);
        assert_eq!(loudness(&[i16::MIN, i16::MAX]), 1.0);
        let quiet = loudness(&[800, -800]);
        assert!(quiet > 0.0 && quiet < 0.2);
    }
}
