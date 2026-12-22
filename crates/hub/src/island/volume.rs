//! The master volume of the default speakers, and the apps that play through them, through Core
//! Audio on a thread of its own. Windows reports every change of the volume and of the default
//! speakers, so nothing polls; only the open mixer reads the apps again every few seconds.

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole,
            Endpoints::{
                IAudioEndpointVolume, IAudioEndpointVolumeCallback,
                IAudioEndpointVolumeCallback_Impl,
            },
            IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
            MMDeviceEnumerator, eConsole, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::{GUID, PCWSTR, implement},
};

use super::mixer::{self, App, Known};

/// Marks the changes this thread makes, so their late echoes do not pull a drag back.
const OURS: GUID = GUID::from_u128(0x6e79_7800_7600_4f6c_8000_6e79_7876_6f6c);
/// The open mixer reads the apps again this often, for the ones that came or went.
const APPS_EVERY: Duration = Duration::from_secs(2);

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
    /// Windows reports a new volume, and whether it is muted.
    Changed(f32, bool),
    /// Other speakers became the default.
    Speakers,
    /// The mixer shows, or not.
    Apps(bool),
    App {
        pid: u32,
        level: Option<i32>,
        mute: Option<bool>,
    },
    Stop,
}

/// What the island hears from the volume thread.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// The master volume; `news` when it changed after the speakers were first read.
    Level {
        percent: i32,
        muted: bool,
        news: bool,
    },
    /// The mixer's apps, when they differ from the last list.
    Apps(Vec<App>),
    /// No speakers are left; the thread waits for new ones.
    NoSpeakers,
    /// The thread has ended, and this is why.
    Failed(String),
}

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
            .spawn(move || run(&inbox, &me, |heard| deliver(generation, heard)))?;
        Ok(Self { jobs, generation })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    // Each send fails only once the thread has ended, and then it has said why.
    pub fn set(&self, percent: i32) {
        let _ = self.jobs.send(Job::Set(scalar(percent)));
    }

    /// Reads the apps while the mixer shows.
    pub fn apps(&self, on: bool) {
        let _ = self.jobs.send(Job::Apps(on));
    }

    pub fn set_app(&self, pid: u32, percent: i32) {
        let _ = self.jobs.send(Job::App {
            pid,
            level: Some(percent.clamp(0, 100)),
            mute: None,
        });
    }

    pub fn mute_app(&self, pid: u32, mute: bool) {
        let _ = self.jobs.send(Job::App {
            pid,
            level: None,
            mute: Some(mute),
        });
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
            let _ = self
                .0
                .send(Job::Changed(data.fMasterVolume, data.bMuted.as_bool()));
        }
        Ok(())
    }
}

/// Hears when other speakers become the default, for the volume and the meter.
#[implement(IMMNotificationClient)]
pub struct Speakers(pub Box<dyn Fn() + Send + Sync>);

impl IMMNotificationClient_Impl for Speakers_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        // Comes on Windows' own thread: only a message goes out, never the island.
        if flow == eRender && role == eConsole {
            (self.0)();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Calls `changed` while it lives whenever other speakers become the default.
pub struct Watch {
    devices: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Watch {
    pub fn new(
        devices: &IMMDeviceEnumerator,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> windows::core::Result<Self> {
        let client: IMMNotificationClient = Speakers(Box::new(changed)).into();
        // SAFETY: the client lives until it is unregistered in `drop`.
        unsafe { devices.RegisterEndpointNotificationCallback(&client)? };
        Ok(Self {
            devices: devices.clone(),
            client,
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the client registered in `new`.
        let _ = unsafe {
            self.devices
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

pub fn devices() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: a plain COM call in this thread's apartment.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn run(inbox: &Receiver<Job>, me: &Sender<Job>, deliver: impl Fn(Heard)) {
    // SAFETY: this thread joins the multithreaded apartment once and leaves it at the end.
    let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if let Err(e) = joined.ok() {
        return deliver(Heard::Failed(e.message()));
    }
    if let Err(e) = serve(inbox, me, &deliver) {
        deliver(Heard::Failed(e.message()));
    }
    // SAFETY: pairs the successful CoInitializeEx above; every COM object is gone by now.
    unsafe { CoUninitialize() };
}

/// The default speakers' volume control, in the calling thread's apartment.
fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    // SAFETY: plain COM calls in this thread's apartment.
    unsafe {
        devices()?
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)
    }
}

/// Sets the master volume to `to` of its current percent and answers the new one. Core Audio can
/// block, so this runs off the main thread.
pub fn change(to: impl FnOnce(i32) -> i32) -> Result<i32, String> {
    crate::gate::pass("volume")?;
    // SAFETY: this thread joins the multithreaded apartment for the call and leaves it after.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.message())?;
    let moved = endpoint().and_then(|endpoint| {
        // SAFETY: plain calls; the context outlives them. A null context lets the island hear it.
        unsafe {
            let next = scalar(to(percent(endpoint.GetMasterVolumeLevelScalar()?)));
            endpoint.SetMasterVolumeLevelScalar(next, &GUID::zeroed())?;
            Ok(percent(next))
        }
    });
    // SAFETY: pairs the successful CoInitializeEx above; the endpoint is gone by now.
    unsafe { CoUninitialize() };
    moved.map_err(|e| e.message())
}

/// Why one binding to the speakers ended.
#[derive(Debug, PartialEq)]
enum End {
    Stop,
    Speakers,
}

/// The jobs that came together, folded: a drag sends many values and only the last of each
/// matters.
#[derive(Debug, Default, PartialEq)]
struct Burst {
    set: Option<f32>,
    heard: Option<(f32, bool)>,
    apps: Option<bool>,
    /// The last volume and mute asked of each app, in the order the apps were first asked.
    changes: Vec<(u32, Option<i32>, Option<bool>)>,
    /// A stop wins over a speaker change anywhere in the burst.
    end: Option<End>,
}

impl Burst {
    fn of(jobs: impl Iterator<Item = Job>) -> Self {
        let mut burst = Self::default();
        for job in jobs {
            match job {
                Job::Set(v) => burst.set = Some(v),
                Job::Changed(v, muted) => burst.heard = Some((v, muted)),
                Job::Speakers => {
                    burst.end.get_or_insert(End::Speakers);
                }
                Job::Stop => burst.end = Some(End::Stop),
                Job::Apps(on) => burst.apps = Some(on),
                Job::App { pid, level, mute } => {
                    match burst.changes.iter_mut().find(|c| c.0 == pid) {
                        Some(change) => {
                            change.1 = level.or(change.1);
                            change.2 = mute.or(change.2);
                        }
                        None => burst.changes.push((pid, level, mute)),
                    }
                }
            }
        }
        burst
    }
}

/// Without default speakers the island shows no volume and the thread waits for new ones;
/// answers whether some came, or a stop. The mixer's showing is kept meanwhile; the rest waits
/// for no one.
fn wait_for_speakers(inbox: &Receiver<Job>, apps_on: &mut bool) -> End {
    loop {
        let Ok(job) = inbox.recv() else {
            return End::Stop;
        };
        let burst = Burst::of(std::iter::once(job).chain(inbox.try_iter()));
        if let Some(on) = burst.apps {
            *apps_on = on;
        }
        if let Some(end) = burst.end {
            return end;
        }
    }
}

/// What lasts across speaker changes.
struct State {
    apps_on: bool,
    apps: Vec<App>,
    known: Known,
}

fn serve(
    inbox: &Receiver<Job>,
    me: &Sender<Job>,
    deliver: &impl Fn(Heard),
) -> windows::core::Result<()> {
    let devices = devices()?;
    let tx = me.clone();
    // Without it the volume stays on the old speakers until the island starts again.
    let watch = Watch::new(&devices, move || {
        let _ = tx.send(Job::Speakers);
    })
    .ok();
    let watching = watch.is_some();
    let mut state = State {
        apps_on: false,
        apps: Vec::new(),
        known: Known::default(),
    };
    loop {
        // SAFETY: a plain COM call in this thread's apartment.
        let device = match unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) } {
            Ok(device) => device,
            // Unplugged and none left: wait for the next ones rather than end.
            Err(_) if watching => {
                deliver(Heard::NoSpeakers);
                if !state.apps.is_empty() {
                    state.apps.clear();
                    deliver(Heard::Apps(Vec::new()));
                }
                match wait_for_speakers(inbox, &mut state.apps_on) {
                    End::Stop => return Ok(()),
                    End::Speakers => continue,
                }
            }
            Err(e) => return Err(e),
        };
        match bind(&device, inbox, me, deliver, &mut state)? {
            End::Stop => return Ok(()),
            End::Speakers => state.known = Known::default(),
        }
    }
}

fn bind(
    device: &IMMDevice,
    inbox: &Receiver<Job>,
    me: &Sender<Job>,
    deliver: &impl Fn(Heard),
    state: &mut State,
) -> windows::core::Result<End> {
    // SAFETY: plain COM calls in this thread's apartment.
    let endpoint: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None)? };
    let notify: IAudioEndpointVolumeCallback = Notify(me.clone()).into();
    // SAFETY: the callback lives until it is unregistered below.
    unsafe { endpoint.RegisterControlChangeNotify(&notify)? };
    let result = listen(device, &endpoint, inbox, deliver, state);
    // SAFETY: the callback registered above.
    let _ = unsafe { endpoint.UnregisterControlChangeNotify(&notify) };
    result
}

fn listen(
    device: &IMMDevice,
    endpoint: &IAudioEndpointVolume,
    inbox: &Receiver<Job>,
    deliver: &impl Fn(Heard),
    state: &mut State,
) -> windows::core::Result<End> {
    // SAFETY: plain queries.
    let (level, muted) = unsafe { (endpoint.GetMasterVolumeLevelScalar()?, endpoint.GetMute()?) };
    deliver(Heard::Level {
        percent: percent(level),
        muted: muted.as_bool(),
        news: false,
    });
    let mut read_apps = state.apps_on;
    loop {
        if read_apps && state.apps_on {
            // A session that fails to read leaves the last list.
            if let Ok(sessions) = mixer::sessions(device, &mut state.known) {
                let apps = mixer::apps(&state.apps, &sessions);
                if apps != state.apps {
                    state.apps.clone_from(&apps);
                    deliver(Heard::Apps(apps));
                }
            }
        }
        read_apps = false;
        let job = if state.apps_on {
            match inbox.recv_timeout(APPS_EVERY) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    read_apps = true;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(End::Stop),
            }
        } else {
            match inbox.recv() {
                Ok(job) => job,
                Err(_) => return Ok(End::Stop),
            }
        };
        let burst = Burst::of(std::iter::once(job).chain(inbox.try_iter()));
        if let Some(end) = burst.end {
            return Ok(end);
        }
        if let Some(on) = burst.apps {
            if on && !state.apps_on {
                state.apps.clear();
                // Even an empty list is news: the mixer says nothing plays.
                deliver(Heard::Apps(Vec::new()));
            }
            state.apps_on = on;
            read_apps = on;
        }
        for &(pid, level, mute) in &burst.changes {
            if crate::gate::pass("app volume").is_err() {
                continue;
            }
            // A player that quit in between only fails this once.
            let _ = mixer::change(device, pid, level, mute, &OURS);
            read_apps = true;
        }
        let Burst { set, heard, .. } = burst;
        if let Some(v) = set
            && crate::gate::pass("volume").is_ok()
        {
            // SAFETY: a plain call; the context outlives it.
            unsafe { endpoint.SetMasterVolumeLevelScalar(v, &OURS)? };
        }
        if let Some((v, muted)) = heard {
            deliver(Heard::Level {
                percent: percent(v),
                muted,
                news: true,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(pid: u32, level: Option<i32>, mute: Option<bool>) -> Job {
        Job::App { pid, level, mute }
    }

    #[test]
    fn a_burst_keeps_the_last_of_each_and_a_stop_wins() {
        let burst = Burst::of(
            [
                Job::Set(0.2),
                Job::Set(0.4),
                app(7, Some(10), None),
                app(3, None, Some(true)),
                app(7, Some(30), None),
                app(7, None, Some(false)),
                Job::Changed(0.5, true),
                Job::Apps(true),
            ]
            .into_iter(),
        );
        assert_eq!(burst.set, Some(0.4));
        assert_eq!(burst.heard, Some((0.5, true)));
        assert_eq!(burst.apps, Some(true));
        assert_eq!(
            burst.changes,
            [(7, Some(30), Some(false)), (3, None, Some(true))],
            "one change per app, its latest volume and mute"
        );
        assert_eq!(burst.end, None);
        let end = |jobs: Vec<Job>| Burst::of(jobs.into_iter()).end;
        assert_eq!(end(vec![Job::Speakers, Job::Stop]), Some(End::Stop));
        assert_eq!(end(vec![Job::Stop, Job::Speakers]), Some(End::Stop));
        assert_eq!(end(vec![Job::Set(0.1), Job::Speakers]), Some(End::Speakers));
    }

    #[test]
    fn without_speakers_the_thread_waits_for_new_ones_or_a_stop() {
        let (tx, rx) = channel();
        let mut apps_on = false;
        for job in [Job::Set(0.3), Job::Apps(true), Job::Speakers] {
            tx.send(job).unwrap();
        }
        assert_eq!(wait_for_speakers(&rx, &mut apps_on), End::Speakers);
        assert!(apps_on, "the mixer opened meanwhile");
        tx.send(Job::Speakers).unwrap();
        tx.send(Job::Stop).unwrap();
        assert_eq!(wait_for_speakers(&rx, &mut apps_on), End::Stop);
        drop(tx);
        assert_eq!(
            wait_for_speakers(&rx, &mut apps_on),
            End::Stop,
            "the island is gone"
        );
    }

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
