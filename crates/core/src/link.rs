use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{
    ble::{AddressType, BleError},
    protocol::{Frame, FrameKind},
    strip::{Strip, StripProfile},
};

/// 20 frames per second, the documented limit of the controller.
pub(crate) const WRITE_GAP: Duration = Duration::from_millis(50);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FAILURES: u8 = 3;
const BACKOFF: [u64; 5] = [1, 2, 4, 8, 15];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkState {
    #[default]
    Idle,
    Connecting,
    /// Lost or failed; another attempt is running or scheduled.
    Reconnecting,
    Ready,
    /// The device lacks the required writable characteristic.
    Unsupported,
}

/// State of one controller connection. Holds no handles and does no I/O.
pub(crate) struct Link {
    pub name: String,
    pub state: LinkState,
    pub error: Option<String>,
    pub firmware: Option<String>,
    /// The user wants this link; it is redialled until that changes.
    pub wanted: bool,
    /// Identifies the running attempt or connection. Events with another number are stale.
    pub attempt: u64,
    pub retry_at: Option<Instant>,
    /// A scan looks for the device; it is dialled the moment it is seen.
    pub hunting: bool,
    pub address_type: Option<AddressType>,
    pub with_response: bool,
    strip: Strip,
    /// Failed attempts since the last success or user request.
    pub tries: usize,
    /// A scan has looked for the device since then.
    pub hunted: bool,
    queue: VecDeque<Frame>,
    in_flight: Option<(Frame, Instant)>,
    next_write: Option<Instant>,
    failures: u8,
}

impl Link {
    pub fn new(name: String) -> Self {
        Link {
            name,
            state: LinkState::Idle,
            error: None,
            firmware: None,
            wanted: false,
            attempt: 0,
            retry_at: None,
            hunting: false,
            address_type: None,
            with_response: false,
            strip: Strip::new(None),
            tries: 0,
            hunted: false,
            queue: VecDeque::new(),
            in_flight: None,
            next_write: None,
            failures: 0,
        }
    }

    pub fn ready(&self) -> bool {
        self.state == LinkState::Ready
    }

    /// Nothing is waiting to be written, or nothing can be.
    pub fn idle(&self) -> bool {
        !self.ready() || (self.queue.is_empty() && self.in_flight.is_none())
    }

    /// A user request starts over with the shortest delay.
    pub fn want(&mut self) {
        self.wanted = true;
        self.tries = 0;
        self.hunted = false;
    }

    pub fn dialling(&mut self, attempt: u64) {
        self.state = if self.tries == 0 {
            LinkState::Connecting
        } else {
            LinkState::Reconnecting
        };
        self.attempt = attempt;
        self.retry_at = None;
        self.hunting = false;
    }

    /// Waits for a scan to see the device, and dials anyway at `until` at the latest.
    pub fn hunt(&mut self, until: Instant) {
        self.state = if self.tries == 0 {
            LinkState::Connecting
        } else {
            LinkState::Reconnecting
        };
        self.hunting = true;
        self.hunted = true;
        self.retry_at = Some(self.retry_at.map_or(until, |t| t.max(until)));
    }

    /// `profile` is `None` while strips are measured.
    pub fn connected(
        &mut self,
        with_response: bool,
        firmware: Option<String>,
        profile: Option<StripProfile>,
    ) {
        self.reset();
        self.strip = Strip::new(profile);
        self.state = LinkState::Ready;
        self.error = None;
        self.firmware = firmware;
        self.with_response = with_response;
        self.tries = 0;
        self.hunted = false;
    }

    pub fn lost(&mut self, reason: String, now: Instant) {
        self.reset();
        // Attempt numbers start at 1, so 0 never matches: a late event of this attempt is stale.
        self.attempt = 0;
        self.state = LinkState::Reconnecting;
        self.error = Some(reason);
        let delay = BACKOFF[self.tries.min(BACKOFF.len() - 1)];
        self.retry_at = Some(now + Duration::from_secs(delay));
        self.tries += 1;
    }

    pub fn stop(&mut self, state: LinkState, error: Option<String>) {
        self.reset();
        self.state = state;
        self.error = error;
        self.wanted = false;
        self.retry_at = None;
    }

    fn reset(&mut self) {
        self.hunting = false;
        self.queue.clear();
        self.in_flight = None;
        self.next_write = None;
        self.failures = 0;
    }

    /// Queues what this strip needs to show what `frame` means.
    pub fn show(&mut self, frame: Frame, now: Instant) {
        for frame in self.strip.show(frame, now) {
            self.push(frame);
        }
    }

    pub fn set_profile(&mut self, profile: Option<StripProfile>, now: Instant) {
        for frame in self.strip.set_profile(profile, now) {
            self.push(frame);
        }
    }

    /// Newest frame per command wins, so slider drags and streams never build a backlog.
    fn push(&mut self, frame: Frame) {
        use FrameKind::{Brightness, Clock, Power, Speed, Timer};
        // Timers for different times are different commands.
        let same = |f: &Frame| f.kind == frame.kind && (f.kind != Timer || *f == frame);
        if let Some(i) = self.queue.iter().position(same) {
            // A level keeps its place, or a stream that is renewed every tick would starve it.
            // Everything else moves to the back, because the last command decides the look.
            let keeps_place = matches!(frame.kind, Brightness | Speed | Clock)
                && !self.queue.iter().skip(i).any(|f| f.kind == Power);
            if keeps_place {
                self.queue[i] = frame;
                return;
            }
            self.queue.remove(i);
        }
        self.queue.push_back(frame);
    }

    /// The frame to write now, if the gap has passed and nothing is in flight.
    pub fn take(&mut self, now: Instant) -> Option<Frame> {
        if !self.ready() {
            return None;
        }
        if let Some(frame) = self.strip.tick(now) {
            self.push(frame);
        }
        if self.in_flight.is_some() || self.next_write.is_some_and(|t| now < t) {
            return None;
        }
        let frame = self.queue.pop_front()?;
        self.in_flight = Some((frame, now));
        self.next_write = Some(now + WRITE_GAP);
        Some(frame)
    }

    /// Returns false when the link should be dropped and redialled.
    pub fn written(&mut self, error: Option<BleError>) -> bool {
        let Some((frame, _)) = self.in_flight.take() else {
            return true;
        };
        let Some(error) = error else {
            self.failures = 0;
            self.error = None;
            return true;
        };
        self.failures += 1;
        self.error = Some(error.to_string());
        if !self.queue.iter().any(|f| f.kind == frame.kind) {
            self.queue.push_front(frame);
        }
        self.failures < MAX_FAILURES
    }

    pub fn write_stuck(&self, now: Instant) -> bool {
        self.in_flight
            .is_some_and(|(_, at)| now >= at + WRITE_TIMEOUT)
    }

    /// When this link next needs attention without an event.
    pub fn wake(&self) -> Option<Instant> {
        if let Some((_, at)) = self.in_flight {
            return Some(at + WRITE_TIMEOUT);
        }
        if !self.ready() {
            return self.retry_at;
        }
        if self.queue.is_empty() {
            self.strip.due()
        } else {
            self.next_write
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb;

    fn ready() -> Link {
        let mut link = Link::new("ELK-BLEDOM".into());
        link.connected(false, None, None);
        link
    }

    fn drain(link: &mut Link) -> Vec<Frame> {
        let mut now = Instant::now();
        let mut out = Vec::new();
        while let Some(frame) = link.take(now) {
            assert!(link.written(None));
            assert!(link.take(now).is_none(), "gap ignored");
            out.push(frame);
            now += WRITE_GAP;
        }
        out
    }

    #[test]
    fn bursts_keep_only_the_newest_value() {
        let mut link = ready();
        for i in 0..100 {
            link.push(Frame::color(rgb(i, 0, 0)));
        }
        assert_eq!(drain(&mut link), [Frame::color(rgb(99, 0, 0))]);
    }

    #[test]
    fn different_commands_are_all_sent_and_the_last_look_wins() {
        let mut link = ready();
        let effect = Frame::effect(&crate::protocol::HARDWARE_EFFECTS[7]);
        let (old, new) = (Frame::color(rgb(1, 1, 1)), Frame::color(rgb(2, 2, 2)));
        for f in [
            old,
            Frame::brightness(10),
            effect,
            Frame::brightness(40),
            new,
        ] {
            link.push(f);
        }
        assert_eq!(drain(&mut link), [Frame::brightness(40), effect, new]);
    }

    #[test]
    fn a_stream_does_not_starve_brightness() {
        let mut link = ready();
        let mut now = Instant::now();
        let mut sent = Vec::new();
        for i in 0..10 {
            link.push(Frame::color_stream(rgb(i, 0, 0)));
            link.push(Frame::brightness(i));
            sent.extend(link.take(now).map(|f| f.kind));
            link.written(None);
            now += WRITE_GAP;
        }
        assert!(sent.contains(&FrameKind::Brightness) && sent.contains(&FrameKind::ColorStream));
    }

    #[test]
    fn a_failed_write_is_repeated_then_gives_up() {
        let mut link = ready();
        link.push(Frame::power(true));
        let fail = || Some(BleError::Other("unreachable".into()));
        let mut now = Instant::now();
        for expected in [true, true, false] {
            assert_eq!(link.take(now), Some(Frame::power(true)));
            assert_eq!(link.written(fail()), expected);
            now += WRITE_GAP;
        }
    }

    #[test]
    fn loss_invalidates_the_attempt() {
        let mut link = Link::new("lamp".into());
        link.want();
        link.dialling(7);
        link.lost("gone".into(), Instant::now());
        assert_eq!(link.attempt, 0);
        link.dialling(8);
        assert_eq!(link.attempt, 8);
    }

    #[test]
    fn backoff_grows_to_fifteen_seconds() {
        let mut link = ready();
        let now = Instant::now();
        for seconds in [1, 2, 4, 8, 15, 15] {
            link.lost("gone".into(), now);
            assert_eq!(link.retry_at, Some(now + Duration::from_secs(seconds)));
        }
    }
}
