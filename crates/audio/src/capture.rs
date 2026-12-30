use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, PROPERTYKEY, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE, EDataFlow,
    ERole, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, WAVE_FORMAT_PCM,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::{Error, PCWSTR, Result, implement};

use crate::pcm::{Blocks, Format};
use crate::reactive::Source;

/// 200 ms, in 100 ns units. Must stay above the longest pause between two drains.
const BUFFER_DURATION: i64 = 2_000_000;

/// Auto-reset event.
pub struct Event(OwnedHandle);

impl Event {
    pub fn new() -> Result<Self> {
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }

    pub fn set(&self) {
        // Fails only for an invalid handle, and every wait is bounded, so a miss only delays.
        let _ = unsafe { SetEvent(self.handle()) };
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

/// Index of the first signalled event, or `None` on timeout.
pub fn wait(events: &[&Event], timeout: Duration) -> Result<Option<usize>> {
    let mut handles = [HANDLE::default(); 2];
    for (slot, event) in handles.iter_mut().zip(events) {
        *slot = event.handle();
    }
    let count = events.len().min(handles.len());
    let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    let outcome = unsafe { WaitForMultipleObjects(&handles[..count], false, millis) };
    let index = outcome.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    if index < count {
        Ok(Some(index))
    } else if outcome == WAIT_TIMEOUT {
        Ok(None)
    } else {
        Err(Error::from_thread())
    }
}

pub struct Com(());

impl Com {
    pub fn init() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self(()))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

type OnDefaultChanged = Box<dyn Fn(Source) + Send + Sync>;

#[implement(IMMNotificationClient)]
struct Listener(OnDefaultChanged);

impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if role == eConsole {
            (self.0)(if flow == eCapture {
                Source::Microphone
            } else {
                Source::System
            });
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Device enumerator that reports default device changes for as long as it lives.
pub struct Devices {
    enumerator: IMMDeviceEnumerator,
    listener: IMMNotificationClient,
}

impl Devices {
    pub fn new(on_default_changed: OnDefaultChanged) -> Result<Self> {
        let listener: IMMNotificationClient = Listener(on_default_changed).into();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            enumerator.RegisterEndpointNotificationCallback(&listener)?;
            Ok(Self {
                enumerator,
                listener,
            })
        }
    }

    pub fn endpoint(&self, flow: EDataFlow, role: ERole) -> Result<IMMDevice> {
        unsafe { self.enumerator.GetDefaultAudioEndpoint(flow, role) }
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // The listener owns everything it touches, so a failed unregister stays sound.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.listener)
        };
    }
}

struct MixFormat(*mut WAVEFORMATEX);

impl MixFormat {
    fn parse(&self) -> Option<Format> {
        let base = unsafe { self.0.read_unaligned() };
        let tag = u32::from(base.wFormatTag);
        let float = if tag == WAVE_FORMAT_EXTENSIBLE {
            let extra = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
            if usize::from(base.cbSize) < extra {
                return None;
            }
            let extended = unsafe { self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
            match extended.SubFormat {
                KSDATAFORMAT_SUBTYPE_IEEE_FLOAT => true,
                KSDATAFORMAT_SUBTYPE_PCM => false,
                _ => return None,
            }
        } else if tag == WAVE_FORMAT_IEEE_FLOAT {
            true
        } else if tag == WAVE_FORMAT_PCM {
            false
        } else {
            return None;
        };
        Format::new(
            float,
            base.wBitsPerSample,
            base.nChannels,
            base.nBlockAlign,
            base.nSamplesPerSec,
        )
    }
}

impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

pub struct Capture {
    packets: IAudioCaptureClient,
    client: IAudioClient,
    pub ready: Event,
    blocks: Blocks,
}

impl Capture {
    pub fn open(devices: &Devices, source: Source) -> Result<Self> {
        let (flow, flags) = match source {
            Source::System => (eRender, AUDCLNT_STREAMFLAGS_LOOPBACK),
            Source::Microphone => (eCapture, 0),
        };
        let ready = Event::new()?;
        unsafe {
            let device = devices.endpoint(flow, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = MixFormat(client.GetMixFormat()?);
            let format = mix.parse().ok_or(AUDCLNT_E_UNSUPPORTED_FORMAT)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                BUFFER_DURATION,
                0,
                mix.0,
                None,
            )?;
            client.SetEventHandle(ready.handle())?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Self {
                packets,
                client,
                ready,
                blocks: Blocks::new(format),
            })
        }
    }

    /// Empties the device buffer into `emit`. Returns whether anything was waiting.
    pub fn drain(&mut self, mut emit: impl FnMut(&[f32], f32)) -> Result<bool> {
        let mut any = false;
        while unsafe { self.packets.GetNextPacketSize()? } > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            unsafe {
                self.packets
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            }
            if frames == 0 {
                break;
            }
            any = true;
            if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                self.blocks.push_silence(frames, &mut emit);
            } else {
                let len = frames as usize * self.blocks.format().frame_bytes();
                let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                self.blocks.push(bytes, &mut emit);
            }
            unsafe { self.packets.ReleaseBuffer(frames)? };
        }
        Ok(any)
    }

    pub fn discard_partial(&mut self) {
        self.blocks.discard_partial();
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // An invalidated device also fails to stop; releasing the client ends the stream.
        let _ = unsafe { self.client.Stop() };
    }
}
