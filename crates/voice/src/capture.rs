use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::mpsc::{Sender, SyncSender, TrySendError};
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, PROPERTYKEY, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE, EDataFlow, ERole, IAudioCaptureClient,
    IAudioClient, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::{Error, HRESULT, PCWSTR, Result, implement};

use crate::resample::{Format, Resampler};
use crate::{Event, Input, VoiceError};

/// 200 ms, in 100 ns units.
const BUFFER_DURATION: i64 = 2_000_000;
const RETRY: Duration = Duration::from_secs(2);

/// Auto-reset event.
pub struct Signal(OwnedHandle);

impl Signal {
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
fn wait(events: &[&Signal], timeout: Duration) -> Result<Option<usize>> {
    let mut handles = [HANDLE::default(); 3];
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

struct Com;

impl Com {
    fn init() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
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

#[implement(IMMNotificationClient)]
struct Listener(Arc<Signal>);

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
        if flow == eCapture && role == eConsole {
            self.0.set();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Device enumerator that sets `changed` whenever the default microphone changes, for as long as it lives.
struct Devices {
    enumerator: IMMDeviceEnumerator,
    listener: IMMNotificationClient,
}

impl Devices {
    fn new(changed: Arc<Signal>) -> Result<Self> {
        let listener: IMMNotificationClient = Listener(changed).into();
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

struct Microphone {
    packets: IAudioCaptureClient,
    client: IAudioClient,
    ready: Signal,
    resampler: Resampler,
}

impl Microphone {
    fn open(devices: &Devices) -> Result<Self> {
        let ready = Signal::new()?;
        unsafe {
            let device = devices
                .enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = MixFormat(client.GetMixFormat()?);
            let format = mix.parse().ok_or(AUDCLNT_E_UNSUPPORTED_FORMAT)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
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
                resampler: Resampler::new(format),
            })
        }
    }

    fn drain(&mut self, emit: &mut impl FnMut(&[i16; crate::gate::FRAME])) -> Result<()> {
        while unsafe { self.packets.GetNextPacketSize()? } > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            unsafe {
                self.packets
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?
            };
            if frames == 0 {
                break;
            }
            if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                self.resampler.push_silence(frames, emit);
            } else {
                let len = frames as usize * self.resampler.format().frame_bytes();
                let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                self.resampler.push(bytes, emit);
            }
            unsafe { self.packets.ReleaseBuffer(frames)? };
        }
        Ok(())
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        // An invalidated device also fails to stop; releasing the client ends the stream.
        let _ = unsafe { self.client.Stop() };
    }
}

/// What the hub was last told of the microphone: a missing one is reported once, not on every
/// retry, and its return once.
#[derive(Default)]
struct Told(Option<HRESULT>);

impl Told {
    fn failed(&mut self, error: Error) -> Option<Event> {
        let news = self.0.replace(error.code()) != Some(error.code());
        news.then(|| Event::Error(VoiceError::Audio(error)))
    }

    fn hears(&mut self) -> Option<Event> {
        self.0.take().map(|_| Event::Microphone)
    }
}

/// Feeds 16 kHz frames to `input` until `stop` is set, reopening the default microphone after errors.
pub fn run(input: SyncSender<Input>, events: Sender<Event>, stop: Arc<Signal>) {
    let started = Com::init().and_then(|com| {
        let changed = Arc::new(Signal::new()?);
        Ok((com, Devices::new(changed.clone())?, changed))
    });
    // Bindings drop in reverse, so the device listener goes before COM is uninitialised.
    let (_com, devices, changed) = match started {
        Ok(started) => started,
        Err(error) => {
            let _ = events.send(Event::Error(VoiceError::Audio(error)));
            return;
        }
    };
    let mut emit = |frame: &[i16; crate::gate::FRAME]| {
        // Never block on processing; a full ring drops the newest audio instead.
        if let Err(TrySendError::Disconnected(_)) = input.try_send(Input::Frame(*frame)) {
            stop.set();
        }
    };
    let mut told = Told::default();
    'reopen: loop {
        let error = match Microphone::open(&devices) {
            Ok(mut microphone) => loop {
                match wait(&[&microphone.ready, &stop, &changed], RETRY) {
                    Ok(Some(1)) => return,
                    Ok(Some(2)) => continue 'reopen,
                    Ok(_) => {}
                    Err(error) => break error,
                }
                if let Err(error) = microphone.drain(&mut emit) {
                    break error;
                }
                // Only now: a device can open and fail at its first sound.
                if let Some(news) = told.hears() {
                    // A hub that is gone also ends this thread.
                    let _ = events.send(news);
                }
            },
            Err(error) => error,
        };
        if let Some(news) = told.failed(error)
            && events.send(news).is_err()
        {
            return;
        }
        match wait(&[&stop, &changed], RETRY) {
            Ok(Some(0)) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_microphone_that_goes_and_comes_back_is_told_once_each() {
        let gone = || Error::from_hresult(AUDCLNT_E_UNSUPPORTED_FORMAT);
        let mut told = Told::default();
        assert!(told.hears().is_none(), "it was never gone");
        assert!(matches!(
            told.failed(gone()),
            Some(Event::Error(VoiceError::Audio(_)))
        ));
        assert!(told.failed(gone()).is_none(), "the same on every retry");
        assert!(told.failed(Error::empty()).is_some(), "another reason");
        assert!(matches!(told.hears(), Some(Event::Microphone)));
        assert!(told.hears().is_none());
        assert!(told.failed(gone()).is_some(), "gone again");
    }
}
