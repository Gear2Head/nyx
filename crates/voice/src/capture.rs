use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Sender, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_NOINTERFACE, HANDLE, PROPERTYKEY, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDIO_EFFECT, AUDIO_EFFECT_STATE_ON, AUDIO_STREAM_CATEGORY,
    AudioCategory_Speech, AudioClientProperties, DEVICE_STATE, EDataFlow, ERole,
    IAcousticEchoCancellationControl, IAudioCaptureClient, IAudioClient, IAudioClient2,
    IAudioEffectsManager, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{
    AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION, KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::{Error, HRESULT, Interface, PCWSTR, Result, implement};

use crate::resample::{Format, Resampler};
use crate::{Event, Input, VoiceError};

/// 200 ms, in 100 ns units.
const BUFFER_DURATION: i64 = 2_000_000;
const RETRY: Duration = Duration::from_secs(2);
/// How often Windows is asked whether it still cancels the echo.
const ECHO_LOOK: Duration = Duration::from_secs(5);
/// The kind of stream Windows is asked to cancel the echo of. Never a communications one: Windows
/// turns all other programs down while one is open, and the microphone always is.
const ECHO_KIND: AUDIO_STREAM_CATEGORY = AudioCategory_Speech;

/// Whether the microphone is to be opened with Windows' echo cancellation.
static WANTED: AtomicBool = AtomicBool::new(false);
/// What came of it, as [`Echo`].
static ECHO: AtomicU8 = AtomicU8::new(0);

/// Whether the echo of the speakers is taken out of what the microphone hears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Echo {
    /// Not asked for, or no microphone is open.
    Off,
    /// Windows says that it cancels it.
    Active,
    /// Neither the driver nor Windows offers it; the microphone is open as without it.
    Unsupported,
}

/// Asks for echo cancellation or ends it; an open microphone follows with its next sound.
pub fn cancel_echo(on: bool) {
    WANTED.store(on, Ordering::Relaxed);
}

/// What the open microphone has of it.
pub fn echo() -> Echo {
    match ECHO.load(Ordering::Relaxed) {
        1 => Echo::Active,
        2 => Echo::Unsupported,
        _ => Echo::Off,
    }
}

/// Keeps `echo` for [`echo`]; whether that is news.
fn set_echo(echo: Echo) -> bool {
    let value = match echo {
        Echo::Off => 0,
        Echo::Active => 1,
        Echo::Unsupported => 2,
    };
    ECHO.swap(value, Ordering::Relaxed) != value
}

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

/// Whether one of a stream's `effects` cancels the echo now.
fn cancels(effects: &[AUDIO_EFFECT]) -> bool {
    effects.iter().any(|effect| {
        effect.id == AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION
            && effect.state == AUDIO_EFFECT_STATE_ON
    })
}

/// The effects Windows runs on a stream.
fn effects(manager: &IAudioEffectsManager) -> Result<Vec<AUDIO_EFFECT>> {
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        manager.GetAudioEffects(&mut list, &mut count)?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let effects = std::slice::from_raw_parts(list, count as usize).to_vec();
        CoTaskMemFree(Some(list.cast()));
        Ok(effects)
    }
}

/// Has the initialized `client` cancel the echo of the default speakers, which her voice and the
/// music play on; `None` when Windows does not say that it does.
fn echo_free(devices: &Devices, client: &IAudioClient) -> Option<IAudioEffectsManager> {
    unsafe {
        // Without this interface Windows picks the speakers itself, which are the default ones too.
        if let Ok(control) = client.GetService::<IAcousticEchoCancellationControl>()
            && let Ok(speakers) = devices
                .enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
            && let Ok(id) = speakers.GetId()
        {
            let set = control.SetEchoCancellationRenderEndpoint(PCWSTR(id.0));
            CoTaskMemFree(Some(id.0.cast()));
            // Else the echo of other speakers might be what is cancelled.
            set.ok()?;
        }
        let manager: IAudioEffectsManager = client.GetService().ok()?;
        let off = effects(&manager).ok()?.into_iter().any(|effect| {
            effect.id == AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION
                && effect.state != AUDIO_EFFECT_STATE_ON
                && effect.canSetState.as_bool()
        });
        if off {
            // Looked at again below: only what Windows then says counts.
            let _ = manager.SetAudioEffectState(
                AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION,
                AUDIO_EFFECT_STATE_ON,
            );
        }
        cancels(&effects(&manager).ok()?).then_some(manager)
    }
}

/// Whether other speakers have the microphone opened anew: only as what the echo comes from, so not
/// where Windows does not cancel it. `Off` is a microphone just being opened.
fn follows_speakers(wanted: bool, echo: Echo) -> bool {
    wanted && echo != Echo::Unsupported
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
        let speakers = flow == eRender && follows_speakers(WANTED.load(Ordering::Relaxed), echo());
        if (flow == eCapture || speakers) && role == eConsole {
            self.0.set();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Device enumerator that sets `changed` whenever the default microphone changes, or the speakers
/// whose echo is cancelled, for as long as it lives.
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
    /// Whether it was opened with echo cancellation wanted, and what came of it.
    wanted: bool,
    echo: Echo,
    /// Tells whether Windows still cancels the echo, and when that was looked at.
    effects: Option<IAudioEffectsManager>,
    looked: Instant,
}

impl Microphone {
    /// With echo cancellation when that is wanted and Windows has it, else as ever.
    fn open(devices: &Devices) -> Result<Self> {
        let wanted = WANTED.load(Ordering::Relaxed);
        let device = unsafe {
            devices
                .enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)?
        };
        // One that cannot be opened so is no error: the plain one tells what is wrong, if anything.
        let echo_free = wanted.then(|| Self::on(devices, &device, true).ok());
        let mut microphone = match echo_free.flatten() {
            Some(microphone) => microphone,
            None => Self::on(devices, &device, false)?,
        };
        microphone.wanted = wanted;
        if wanted && microphone.effects.is_none() {
            microphone.echo = Echo::Unsupported;
        }
        Ok(microphone)
    }

    /// Opens `device`; with `cancel` only if Windows cancels the echo.
    fn on(devices: &Devices, device: &IMMDevice, cancel: bool) -> Result<Self> {
        let ready = Signal::new()?;
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            if cancel {
                client
                    .cast::<IAudioClient2>()?
                    .SetClientProperties(&AudioClientProperties {
                        cbSize: size_of::<AudioClientProperties>() as u32,
                        eCategory: ECHO_KIND,
                        ..Default::default()
                    })?;
            }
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
            let effects = if cancel {
                Some(echo_free(devices, &client).ok_or(E_NOINTERFACE)?)
            } else {
                None
            };
            client.SetEventHandle(ready.handle())?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Self {
                packets,
                client,
                ready,
                resampler: Resampler::new(format),
                wanted: false,
                echo: if cancel { Echo::Active } else { Echo::Off },
                effects,
                looked: Instant::now(),
            })
        }
    }

    /// Whether it no longer is what the settings and Windows say, and has to be opened anew.
    fn outdated(&mut self) -> bool {
        if WANTED.load(Ordering::Relaxed) != self.wanted {
            return true;
        }
        let Some(manager) = &self.effects else {
            return false;
        };
        if self.looked.elapsed() < ECHO_LOOK {
            return false;
        }
        self.looked = Instant::now();
        !effects(manager).is_ok_and(|effects| cancels(&effects))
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

/// [`echo`] is off whenever no microphone is open, however the capture ends.
struct Shut;

impl Drop for Shut {
    fn drop(&mut self) {
        set_echo(Echo::Off);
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
    let _shut = Shut;
    'reopen: loop {
        let error = match Microphone::open(&devices) {
            Ok(mut microphone) => loop {
                if set_echo(microphone.echo) && events.send(Event::Echo).is_err() {
                    return;
                }
                match wait(&[&microphone.ready, &stop, &changed], RETRY) {
                    Ok(Some(1)) => return,
                    Ok(Some(2)) => continue 'reopen,
                    Ok(_) => {}
                    Err(error) => break error,
                }
                if let Err(error) = microphone.drain(&mut emit) {
                    break error;
                }
                if microphone.outdated() {
                    continue 'reopen;
                }
                // Only now: a device can open and fail at its first sound.
                if let Some(news) = told.hears() {
                    // A hub that is gone also ends this thread.
                    let _ = events.send(news);
                }
            },
            Err(error) => error,
        };
        if set_echo(Echo::Off) && events.send(Event::Echo).is_err() {
            return;
        }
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
    use windows::Win32::Media::Audio::AUDIO_EFFECT_STATE_OFF;
    use windows::Win32::Media::KernelStreaming::AUDIO_EFFECT_TYPE_NOISE_SUPPRESSION;

    #[test]
    fn only_an_echo_cancellation_that_is_on_counts() {
        let effect = |id, state| AUDIO_EFFECT {
            id,
            state,
            ..Default::default()
        };
        let (echo, noise) = (
            AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION,
            AUDIO_EFFECT_TYPE_NOISE_SUPPRESSION,
        );
        assert!(!cancels(&[]));
        assert!(!cancels(&[effect(noise, AUDIO_EFFECT_STATE_ON)]));
        assert!(!cancels(&[effect(echo, AUDIO_EFFECT_STATE_OFF)]));
        assert!(cancels(&[
            effect(noise, AUDIO_EFFECT_STATE_OFF),
            effect(echo, AUDIO_EFFECT_STATE_ON)
        ]));
    }

    #[test]
    fn no_stream_that_turns_other_programs_down_is_opened() {
        use windows::Win32::Media::Audio::AudioCategory_Communications;
        assert_ne!(ECHO_KIND, AudioCategory_Communications);
    }

    #[test]
    fn other_speakers_matter_only_where_their_echo_is_cancelled() {
        assert!(follows_speakers(true, Echo::Active));
        assert!(follows_speakers(true, Echo::Off), "it is being opened");
        assert!(!follows_speakers(true, Echo::Unsupported));
        assert!(!follows_speakers(false, Echo::Off));
    }

    #[test]
    fn what_came_of_it_is_news_once_and_gone_with_the_microphone() {
        assert_eq!(echo(), Echo::Off);
        for state in [Echo::Active, Echo::Unsupported] {
            let _shut = Shut;
            assert!(set_echo(state));
            assert!(!set_echo(state));
            assert_eq!(echo(), state);
        }
        assert_eq!(echo(), Echo::Off);
    }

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
