//! The master volume of the default speakers, through Core Audio on a thread of its own. Windows
//! reports every change, so nothing polls; the thread runs only while the panel is open.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, Sender, channel},
};

use windows::{
    Win32::{
        Media::Audio::{
            AUDIO_VOLUME_NOTIFICATION_DATA,
            Endpoints::{
                IAudioEndpointVolume, IAudioEndpointVolumeCallback,
                IAudioEndpointVolumeCallback_Impl,
            },
            IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::{GUID, implement},
};

/// Marks the changes this thread makes, so their late echoes do not pull a drag back.
const OURS: GUID = GUID::from_u128(0x6e79_7800_7600_4f6c_8000_6e79_7876_6f6c);

/// The volume in whole percent, 0 to 100.
pub fn percent(scalar: f32) -> i32 {
    if scalar.is_nan() {
        return 0;
    }
    (scalar.clamp(0.0, 1.0) * 100.0).round() as i32
}

/// What Core Audio takes for a percent; anything outside 0 to 100 is held at the end.
pub fn scalar(percent: i32) -> f32 {
    percent.clamp(0, 100) as f32 / 100.0
}

enum Job {
    Set(f32),
    /// Windows reports a new volume.
    Changed(f32),
    Stop,
}

/// What the island hears: the volume in percent, or why there is none.
pub type Heard = Result<i32, String>;

pub struct Volume {
    jobs: Sender<Job>,
    generation: u64,
}

impl Volume {
    /// `deliver` gets every value with the thread's [`Volume::generation`].
    pub fn start(deliver: fn(u64, Heard)) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let generation = NEXT.fetch_add(1, Ordering::Relaxed);
        let (jobs, inbox) = channel();
        let me = jobs.clone();
        // Not joined: a stuck audio driver must not hold the main thread. It ends at `Stop`.
        std::thread::Builder::new()
            .name("island-volume".into())
            .spawn(move || run(&inbox, me, |heard| deliver(generation, heard)))?;
        Ok(Self { jobs, generation })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn set(&self, percent: i32) {
        // Fails only once the thread has ended, and then it has said why.
        let _ = self.jobs.send(Job::Set(scalar(percent)));
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Stop);
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct Notify(Sender<Job>);

impl IAudioEndpointVolumeCallback_Impl for Notify_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        // SAFETY: Windows passes valid data for the length of the call, or null.
        if let Some(data) = unsafe { data.as_ref() }.filter(|d| d.guidEventContext != OURS) {
            let _ = self.0.send(Job::Changed(data.fMasterVolume));
        }
        Ok(())
    }
}

fn run(inbox: &Receiver<Job>, me: Sender<Job>, deliver: impl Fn(Heard)) {
    // SAFETY: this thread joins the multithreaded apartment once and leaves it at the end.
    let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if let Err(e) = joined.ok() {
        return deliver(Err(e.message()));
    }
    if let Err(e) = serve(inbox, me, &deliver) {
        deliver(Err(e.message()));
    }
    // SAFETY: pairs the successful CoInitializeEx above; every COM object is gone by now.
    unsafe { CoUninitialize() };
}

/// The default speakers' volume control, in the calling thread's apartment.
fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    // SAFETY: plain COM calls in this thread's apartment.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)
    }
}

/// Moves the master volume by `delta` percent and answers the new one. Core Audio can block, so
/// this runs off the main thread.
pub fn step(delta: i32) -> Result<i32, String> {
    // SAFETY: this thread joins the multithreaded apartment for the call and leaves it after.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.message())?;
    let moved = endpoint().and_then(|endpoint| {
        // SAFETY: plain calls; the context outlives them. A null context lets the open panel hear it.
        unsafe {
            let next = scalar(percent(endpoint.GetMasterVolumeLevelScalar()?) + delta);
            endpoint.SetMasterVolumeLevelScalar(next, &GUID::zeroed())?;
            Ok(percent(next))
        }
    });
    // SAFETY: pairs the successful CoInitializeEx above; the endpoint is gone by now.
    unsafe { CoUninitialize() };
    moved.map_err(|e| e.message())
}

fn serve(
    inbox: &Receiver<Job>,
    me: Sender<Job>,
    deliver: &impl Fn(Heard),
) -> windows::core::Result<()> {
    let endpoint = endpoint()?;
    let notify: IAudioEndpointVolumeCallback = Notify(me).into();
    // SAFETY: the callback lives until it is unregistered below.
    unsafe { endpoint.RegisterControlChangeNotify(&notify)? };
    // SAFETY: a plain query.
    let first = unsafe { endpoint.GetMasterVolumeLevelScalar() };
    if let Ok(first) = first {
        deliver(Ok(percent(first)));
    }
    let result = first.map(|_| ()).and_then(|()| {
        while let Ok(job) = inbox.recv() {
            // A drag sends many values; only the last of a burst matters.
            let (mut set, mut heard) = (None, None);
            for job in std::iter::once(job).chain(inbox.try_iter()) {
                match job {
                    Job::Set(v) => set = Some(v),
                    Job::Changed(v) => heard = Some(v),
                    Job::Stop => return Ok(()),
                }
            }
            if let Some(v) = set {
                // SAFETY: a plain call; the context outlives it.
                unsafe { endpoint.SetMasterVolumeLevelScalar(v, &OURS)? };
            }
            if let Some(v) = heard {
                deliver(Ok(percent(v)));
            }
        }
        Ok(())
    });
    // SAFETY: the callback registered above.
    let _ = unsafe { endpoint.UnregisterControlChangeNotify(&notify) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_converts_and_clamps() {
        assert_eq!(percent(0.0), 0);
        assert_eq!(percent(0.455), 46);
        assert_eq!(percent(1.0), 100);
        assert_eq!(percent(1.7), 100);
        assert_eq!(percent(-0.2), 0);
        assert_eq!(percent(f32::NAN), 0);
        assert_eq!(scalar(45), 0.45);
        assert_eq!(scalar(-5), 0.0);
        assert_eq!(scalar(250), 1.0);
        for p in 0..=100 {
            assert_eq!(percent(scalar(p)), p, "round trip");
        }
    }
}
