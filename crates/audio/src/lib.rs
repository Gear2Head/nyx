//! Reacts to system audio or the microphone. Samples are processed in memory and never stored here;
//! only [`Tap`] hands them on, to a screen recording the user began.

mod analyzer;
mod beat;
mod capture;
mod live;
mod pcm;
mod reactive;
mod tap;
mod tempo;

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_NOT_FOUND};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_RESOURCES_INVALIDATED, AUDCLNT_E_UNSUPPORTED_FORMAT,
};

pub use analyzer::{AudioAnalyzer, AudioFrame, fft};
pub use beat::Beat;
pub use reactive::{AudioConfig, MOODS, Reaction, ReactiveMapper, Source};
pub use tap::{TAP_RATE, Tap};

use capture::{Capture, Com, Devices, Event, wait};
use tempo::Taps;

/// Every analysis block passes. The light draws a frame every 50 ms, so it never repeats an old
/// colour.
const SEND_INTERVAL: Duration = Duration::from_millis(20);
/// Batches packets while sound plays, about one analysis block per wake.
const ACTIVE_PAUSE: Duration = Duration::from_millis(20);
/// Applies when something keeps a silent stream open. Must stay below the capture buffer length.
const QUIET_PAUSE: Duration = Duration::from_millis(100);
/// Loopback delivers nothing while no application plays.
const STARVED_AFTER: Duration = Duration::from_millis(40);
/// Also bounds how late a lost device is noticed when Windows sends no notification.
const QUIET_WAIT: Duration = Duration::from_secs(2);
const QUIET_AFTER_SECS: f64 = 0.5;
const RETRY_MIN: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(30);
const STABLE_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Starting,
    Running,
    /// No default device for the selected source. Recovers when one appears.
    NoDevice,
    /// Windows privacy settings block desktop apps from the microphone.
    MicrophoneDenied,
    UnsupportedFormat,
    /// HRESULT of the failed audio call. Retried with backoff.
    Error(i32),
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Levels {
    pub status: Status,
    pub bass: f32,
    pub mid: f32,
    pub high: f32,
    /// -140 in digital silence; meaningful only while `status` is `Running`.
    pub db: f32,
    /// Tapped tempo if set, otherwise the detected one.
    pub bpm: Option<f32>,
}

struct State {
    config: AudioConfig,
    config_changed: bool,
    reopen: bool,
    stop: bool,
    taps: Taps,
    levels: Levels,
}

struct Shared {
    wake: Event,
    state: Mutex<State>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Hands what the PC plays to `sink` as mono blocks with their sample rate, until it breaks.
/// `sink` also gets empty blocks, at least every [`QUIET_PAUSE`], because nothing arrives while
/// nothing plays; it must not block. Blocks the thread itself, which must not be a UI thread.
/// It follows the default output, so the rate can change on the way.
pub fn listen(mut sink: impl FnMut(&[f32], f32) -> ControlFlow<()>) -> Result<(), Status> {
    let mut run = || {
        let _com = Com::init()?;
        let moved = Arc::new(AtomicBool::new(false));
        let notice = Arc::clone(&moved);
        let devices = Devices::new(Box::new(move |source| {
            if source == Source::System {
                notice.store(true, Relaxed);
            }
        }))?;
        let mut flow = sink(&[], 0.0);
        while flow.is_continue() {
            moved.store(false, Relaxed);
            let heard = Capture::open(&devices, Source::System).and_then(|mut capture| {
                while flow.is_continue() && !moved.load(Relaxed) {
                    wait(&[&capture.ready], QUIET_PAUSE)?;
                    capture.drain(|samples, rate| {
                        if flow.is_continue() {
                            flow = sink(samples, rate);
                        }
                    })?;
                    if flow.is_continue() {
                        flow = sink(&[], 0.0);
                    }
                }
                Ok(())
            });
            if let Err(error) = heard {
                // An unplugged device usually leaves another one as the default.
                if classify(&error, Source::System) != Status::Starting {
                    return Err(error);
                }
                std::thread::sleep(QUIET_PAUSE);
                if flow.is_continue() {
                    flow = sink(&[], 0.0);
                }
            }
        }
        Ok(())
    };
    run().map_err(|error| classify(&error, Source::System))
}

/// Captures and analyzes audio on its own thread until dropped.
pub struct AudioReactor {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl AudioReactor {
    /// `sink` runs on the audio thread, at most 50 times a second and only when the colour changes.
    /// It gets `None` when audio stops driving the light: on stop, or while capture is failing.
    /// It must not block and must not drop the reactor, because drop waits for it.
    pub fn spawn(
        config: AudioConfig,
        sink: impl FnMut(Option<[u8; 3]>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            wake: Event::new()?,
            state: Mutex::new(State {
                config,
                config_changed: false,
                reopen: false,
                stop: false,
                taps: Taps::default(),
                levels: Levels::default(),
            }),
        });
        let worker = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("lantern-audio".into())
            .spawn(move || run(&worker, sink))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn update(&self, config: AudioConfig) {
        let mut state = self.shared.state();
        state.reopen |= state.config.source != config.source;
        state.config_changed = true;
        state.config = config;
        drop(state);
        self.shared.wake.set();
    }

    pub fn levels(&self) -> Levels {
        self.shared.state().levels
    }

    /// Records a tap. From the third on, returns the tempo that now replaces the detected one.
    pub fn tap_tempo(&self) -> Option<f32> {
        self.shared.state().taps.tap(Instant::now())
    }

    /// Returns to the detected tempo.
    pub fn clear_tempo(&self) {
        self.shared.state().taps = Taps::default();
    }
}

impl Drop for AudioReactor {
    fn drop(&mut self) {
        self.shared.state().stop = true;
        self.shared.wake.set();
        if let Some(thread) = self.thread.take() {
            // An error means the sink panicked, which the panic hook has already reported.
            let _ = thread.join();
        }
    }
}

struct Output<S> {
    sink: S,
    last: Option<Option<[u8; 3]>>,
    sent_at: Option<Instant>,
}

impl<S: FnMut(Option<[u8; 3]>)> Output<S> {
    fn color(&mut self, color: [u8; 3], now: Instant) {
        let due = self
            .sent_at
            .is_none_or(|at| now.duration_since(at) >= SEND_INTERVAL);
        if due && self.last != Some(Some(color)) {
            self.sent_at = Some(now);
            self.last = Some(Some(color));
            (self.sink)(Some(color));
        }
    }

    fn release(&mut self) {
        if self.last != Some(None) {
            self.last = Some(None);
            (self.sink)(None);
        }
    }
}

struct Engine {
    analyzer: AudioAnalyzer,
    mapper: ReactiveMapper,
    tapped_bpm: Option<f32>,
    /// Sample time while audio flows, wall time across gaps.
    clock: f64,
    silent_for: f64,
    frame: AudioFrame,
    color: Option<[u8; 3]>,
}

impl Engine {
    fn new(config: AudioConfig) -> Self {
        Self {
            analyzer: AudioAnalyzer::new(),
            mapper: ReactiveMapper::new(config),
            tapped_bpm: None,
            clock: 0.0,
            silent_for: 0.0,
            frame: AudioFrame::default(),
            color: None,
        }
    }

    fn process(&mut self, samples: &[f32], rate: f32, seconds: f64) {
        self.clock += seconds;
        self.analyzer.set_tempo(self.tapped_bpm);
        let mut frame = self.analyzer.process(samples, rate, self.clock);
        if self.tapped_bpm.is_some() {
            frame.bpm = self.tapped_bpm;
            frame.onset |= frame.beat_passed;
        }
        self.silent_for = if frame.silent {
            self.silent_for + seconds
        } else {
            0.0
        };
        self.color = Some(self.mapper.map(&frame, seconds as f32));
        self.frame = frame;
    }

    fn quiet(&self) -> bool {
        self.silent_for >= QUIET_AFTER_SECS && self.mapper.resting()
    }
}

fn run(shared: &Arc<Shared>, sink: impl FnMut(Option<[u8; 3]>)) {
    let mut output = Output {
        sink,
        last: None,
        sent_at: None,
    };
    let status = match supervise(shared, &mut output) {
        Ok(()) => Status::Stopped,
        Err(error) => Status::Error(error.code().0),
    };
    set_status(shared, status);
    output.release();
}

fn set_status(shared: &Shared, status: Status) {
    shared.state().levels = Levels {
        status,
        ..Levels::default()
    };
}

/// Keeps a capture stream open until stopped. An error here means capture can never start.
fn supervise(
    shared: &Arc<Shared>,
    output: &mut Output<impl FnMut(Option<[u8; 3]>)>,
) -> windows::core::Result<()> {
    let _com = Com::init()?;
    let listener = Arc::clone(shared);
    let devices = Devices::new(Box::new(move |source| {
        let mut state = listener.state();
        if state.config.source == source {
            state.reopen = true;
            drop(state);
            listener.wake.set();
        }
    }))?;
    let mut retry = RETRY_MIN;
    loop {
        let source = {
            let mut state = shared.state();
            if state.stop {
                return Ok(());
            }
            state.reopen = false;
            state.config.source
        };
        let opened_at = Instant::now();
        let outcome = Capture::open(&devices, source).and_then(|mut capture| {
            // Tempo and loudness of another source would mislead the light for a long time.
            let mut engine = {
                let mut state = shared.state();
                state.levels.status = Status::Running;
                Engine::new(state.config.clone())
            };
            stream(shared, &mut capture, &mut engine, output)
        });
        let Err(error) = outcome else {
            retry = RETRY_MIN;
            continue;
        };
        if opened_at.elapsed() >= STABLE_AFTER {
            retry = RETRY_MIN;
        }
        let status = classify(&error, source);
        set_status(shared, status);
        // A vanished device usually comes back at once, so the light holds its colour meanwhile.
        if status != Status::Starting {
            output.release();
        }
        wait_for_retry(shared, retry)?;
        retry = (retry * 2).min(RETRY_MAX);
    }
}

fn classify(error: &windows::core::Error, source: Source) -> Status {
    match error.code() {
        AUDCLNT_E_DEVICE_INVALIDATED | AUDCLNT_E_RESOURCES_INVALIDATED => Status::Starting,
        AUDCLNT_E_UNSUPPORTED_FORMAT => Status::UnsupportedFormat,
        E_ACCESSDENIED if source == Source::Microphone => Status::MicrophoneDenied,
        code if code == ERROR_NOT_FOUND.to_hresult() => Status::NoDevice,
        code => Status::Error(code.0),
    }
}

/// Sleeps out the backoff unless a stop or a device or source change makes it pointless.
fn wait_for_retry(shared: &Shared, delay: Duration) -> windows::core::Result<()> {
    let until = Instant::now() + delay;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if wait(&[&shared.wake], left)?.is_none() {
            return Ok(());
        }
        let state = shared.state();
        if state.stop || state.reopen {
            return Ok(());
        }
    }
}

struct Rested {
    /// The data event when it fired, `None` when the wait ran out.
    woken: Option<usize>,
    /// Since before the pause: the time that silence has to make up for.
    passed: Duration,
    /// Of that, the wait for data.
    waited: Duration,
}

/// Pauses, then waits for data. `None` when somebody else woke the thread.
fn rest(
    wake: &Event,
    ready: &Event,
    pause: Duration,
    patience: Duration,
) -> windows::core::Result<Option<Rested>> {
    let began = Instant::now();
    if wait(&[wake], pause)?.is_some() {
        return Ok(None);
    }
    let waiting_since = Instant::now();
    let woken = wait(&[wake, ready], patience)?;
    if woken == Some(0) {
        return Ok(None);
    }
    Ok(Some(Rested {
        woken,
        passed: began.elapsed(),
        waited: waiting_since.elapsed(),
    }))
}

/// Runs until a stop or reopen request.
fn stream(
    shared: &Shared,
    capture: &mut Capture,
    engine: &mut Engine,
    output: &mut Output<impl FnMut(Option<[u8; 3]>)>,
) -> windows::core::Result<()> {
    loop {
        let changed = {
            let mut state = shared.state();
            if state.stop || state.reopen {
                return Ok(());
            }
            engine.tapped_bpm = state.taps.bpm();
            std::mem::take(&mut state.config_changed).then(|| state.config.clone())
        };
        if let Some(config) = changed {
            engine.mapper.set_config(config);
            // Leaves the long wait so a new colour or floor shows at once.
            engine.silent_for = 0.0;
        }
        let quiet = engine.quiet();
        let (pause, patience) = if quiet {
            (QUIET_PAUSE, QUIET_WAIT)
        } else {
            (ACTIVE_PAUSE, STARVED_AFTER)
        };
        let Some(rested) = rest(&shared.wake, &capture.ready, pause, patience)? else {
            continue;
        };
        let woken = rested.woken;
        // The data that woke brings its own time for the pause.
        if quiet && woken.is_some() {
            engine.clock += rested.waited.as_secs_f64();
        }
        let received = capture.drain(|samples, rate| {
            engine.process(samples, rate, samples.len() as f64 / f64::from(rate));
        })?;
        if !received && woken.is_none() {
            capture.discard_partial();
            engine.process(&[], 48_000.0, rested.passed.as_secs_f64());
        }
        if let Some(color) = engine.color {
            output.color(color, Instant::now());
            let frame = &engine.frame;
            shared.state().levels = Levels {
                status: Status::Running,
                bass: frame.bass,
                mid: frame.mid,
                high: frame.high,
                db: frame.db,
                bpm: frame.bpm,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_paced_and_deduplicated() {
        let mut sent = Vec::new();
        let mut output = Output {
            sink: |color| sent.push(color),
            last: None,
            sent_at: None,
        };
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        output.color([1; 3], at(0));
        output.color([2; 3], at(15));
        output.color([1; 3], at(30));
        output.color([3; 3], at(40));
        output.release();
        output.release();
        output.color([3; 3], at(70));
        assert_eq!(sent, [Some([1; 3]), Some([3; 3]), None, Some([3; 3])]);
    }

    #[test]
    fn tapped_tempo_adds_beats_without_detected_onsets() {
        let mut engine = Engine::new(AudioConfig {
            reaction: Reaction::BeatStep,
            palette: vec![[255, 0, 0], [0, 255, 0]],
            ..AudioConfig::default()
        });
        engine.tapped_bpm = Some(120.0);
        let mut steps = 0;
        let mut previous = None;
        // A constant signal never triggers an onset by itself.
        for _ in 0..470 {
            engine.process(&[0.2; 1024], 48_000.0, 1024.0 / 48_000.0);
            let color = engine.color.unwrap();
            let channel = Some(usize::from(color[1] > color[0]));
            steps += usize::from(channel != previous);
            previous = channel;
        }
        assert_eq!(engine.frame.bpm, Some(120.0));
        assert!((19..=22).contains(&steps), "{steps}");
    }

    #[test]
    fn silence_becomes_quiet_and_sound_ends_it() {
        let mut engine = Engine::new(AudioConfig::default());
        engine.process(&[], 48_000.0, 0.3);
        assert!(!engine.quiet());
        engine.process(&[], 48_000.0, 0.3);
        assert!(engine.quiet());
        engine.process(&[0.5; 1024], 48_000.0, 0.02);
        assert!(!engine.quiet());
    }

    #[test]
    fn failures_map_to_distinct_states() {
        let denied = E_ACCESSDENIED.into();
        assert_eq!(
            classify(&denied, Source::Microphone),
            Status::MicrophoneDenied
        );
        assert_eq!(
            classify(&denied, Source::System),
            Status::Error(E_ACCESSDENIED.0)
        );
        let missing = ERROR_NOT_FOUND.to_hresult().into();
        assert_eq!(classify(&missing, Source::System), Status::NoDevice);
    }

    #[test]
    fn a_silent_wait_counts_the_pause_before_it() {
        let (wake, ready) = (Event::new().unwrap(), Event::new().unwrap());
        let [pause, patience] = [600, 40].map(Duration::from_millis);
        let rested = rest(&wake, &ready, pause, patience).unwrap().unwrap();
        // Timers of Windows may fire a few milliseconds early.
        assert!(
            rested.passed >= pause + patience - Duration::from_millis(15),
            "{:?}",
            rested.passed
        );
        // What was not waited for the data is the pause; a busy PC may wake the thread late.
        assert!(rested.passed >= rested.waited + pause / 2);
        assert!(rested.waited < pause, "{:?}", rested.waited);
        assert!(rested.woken.is_none());
        wake.set();
        assert!(rest(&wake, &ready, pause, patience).unwrap().is_none());
    }

    /// Passes with or without an audio device.
    #[test]
    fn drop_stops_the_thread_and_releases_the_light() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&sent);
        let reactor = AudioReactor::spawn(AudioConfig::default(), move |color| {
            log.lock().unwrap().push(color);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        reactor.update(AudioConfig {
            palette: vec![[9; 3]],
            ..AudioConfig::default()
        });
        let started = Instant::now();
        drop(reactor);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(Arc::strong_count(&sent), 1);
        assert_eq!(sent.lock().unwrap().last(), Some(&None));
    }
}
