use std::time::{Duration, Instant};

pub(super) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
pub(super) const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);
// Match the remote setup allowance without extending established transport health checks.
const INITIAL_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(60);

/// The slowest line a picture gets time for. A ping waits behind the picture, so the answer of a
/// live machine comes this much later.
const SLOWEST_IMAGE_BYTES_PER_SECOND: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HealthAction {
    None,
    Ping,
    Expired,
}

pub(super) struct EndpointHealth {
    connected_at: Instant,
    last_received: Option<Instant>,
    ping_sent_at: Option<Instant>,
    ready: bool,
    probe_due: bool,
    pings: u64,
    pongs: u64,
    image: Option<ImageOnItsWay>,
}

/// A picture sent to the machine, until the answer to a ping sent after it.
struct ImageOnItsWay {
    /// No probe expires before this plus its usual time.
    until: Instant,
    arrived_with_pong: u64,
}

impl EndpointHealth {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            connected_at: now,
            last_received: None,
            ping_sent_at: None,
            ready: false,
            probe_due: false,
            pings: 0,
            pongs: 0,
            image: None,
        }
    }

    /// A picture of `bytes` goes out now. A ping right behind it tells when it is there, so a
    /// machine that goes away later is noticed as fast as ever.
    pub(super) fn image_sent(&mut self, bytes: usize, now: Instant) {
        let start = self
            .image
            .as_ref()
            .map_or(now, |image| image.until.max(now));
        self.image = Some(ImageOnItsWay {
            until: start + Duration::from_secs(bytes as u64 / SLOWEST_IMAGE_BYTES_PER_SECOND),
            arrived_with_pong: self.pings + 1,
        });
        self.probe_due = true;
    }

    pub(super) fn image_on_its_way(&self) -> bool {
        self.image.is_some()
    }

    pub(super) fn pong_received(&mut self) {
        self.pongs += 1;
        if self
            .image
            .as_ref()
            .is_some_and(|image| self.pongs >= image.arrived_with_pong)
        {
            self.image = None;
        }
    }

    pub(super) fn received(&mut self, now: Instant) {
        self.last_received = Some(now);
        self.ping_sent_at = None;
    }

    pub(super) fn ready(&mut self) {
        self.ready = true;
    }

    pub(super) fn resume(&mut self) {
        self.ping_sent_at = None;
        self.probe_due = true;
    }

    pub(super) fn action(&self, now: Instant) -> HealthAction {
        let initial_snapshot_expired = !self.ready
            && now.saturating_duration_since(self.connected_at) >= INITIAL_SNAPSHOT_TIMEOUT;
        // Welcome precedes state-loop registration, which can postpone the first pong.
        let probe_expired = (self.ready || self.last_received.is_some())
            && self.ping_sent_at.is_some_and(|sent_at| {
                let waiting_since = self
                    .image
                    .as_ref()
                    .map_or(sent_at, |image| image.until.max(sent_at));
                now.saturating_duration_since(waiting_since) >= HEARTBEAT_TIMEOUT
            });
        if initial_snapshot_expired || probe_expired {
            HealthAction::Expired
        } else if self.probe_due
            || (self.ping_sent_at.is_none()
                && now.saturating_duration_since(self.last_received.unwrap_or(self.connected_at))
                    >= HEARTBEAT_INTERVAL)
        {
            HealthAction::Ping
        } else {
            HealthAction::None
        }
    }

    pub(super) fn ping_sent(&mut self, now: Instant) {
        self.probe_due = false;
        self.pings += 1;
        self.ping_sent_at = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_connection_is_probed_then_expires_without_a_reply() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.ready();
        assert_eq!(health.action(now), HealthAction::None);
        assert_eq!(health.action(now + HEARTBEAT_INTERVAL), HealthAction::Ping);
        health.ping_sent(now + HEARTBEAT_INTERVAL);
        assert_eq!(
            health.action(now + HEARTBEAT_INTERVAL + HEARTBEAT_TIMEOUT),
            HealthAction::Expired
        );
    }

    #[test]
    fn pause_reprobes_without_extending_initial_readiness_budget() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.received(now);
        health.ping_sent(now);
        health.resume();
        assert_eq!(
            health.action(now + Duration::from_secs(59)),
            HealthAction::Ping
        );
        health.ping_sent(now + Duration::from_secs(59));
        health.resume();
        assert_eq!(
            health.action(now + Duration::from_secs(60)),
            HealthAction::Expired
        );
    }

    #[test]
    fn any_incoming_message_satisfies_an_outstanding_probe() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.ready();
        health.ping_sent(now);
        health.received(now + HEARTBEAT_TIMEOUT - Duration::from_millis(1));
        assert_eq!(health.action(now + HEARTBEAT_TIMEOUT), HealthAction::None);
    }

    #[test]
    fn a_picture_on_its_way_is_not_a_machine_that_does_not_answer() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.ready();
        health.received(now);
        // One minute at the slowest line.
        health.image_sent(60 * SLOWEST_IMAGE_BYTES_PER_SECOND as usize, now);
        assert_eq!(health.action(now), HealthAction::Ping);
        health.ping_sent(now);
        assert_eq!(
            health.action(now + Duration::from_secs(69)),
            HealthAction::None
        );
        // Still nothing: the machine is gone.
        assert_eq!(
            health.action(now + Duration::from_secs(70)),
            HealthAction::Expired
        );
    }

    #[test]
    fn an_arrived_picture_gives_no_more_time() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.ready();
        health.ping_sent(now);
        health.image_sent(60 * SLOWEST_IMAGE_BYTES_PER_SECOND as usize, now);
        health.ping_sent(now);
        // The answer to the ping before the picture says nothing about the picture.
        health.received(now);
        health.pong_received();
        assert!(health.image_on_its_way());
        health.received(now);
        health.pong_received();
        assert!(!health.image_on_its_way());
        health.ping_sent(now + HEARTBEAT_INTERVAL);
        assert_eq!(
            health.action(now + HEARTBEAT_INTERVAL + HEARTBEAT_TIMEOUT),
            HealthAction::Expired
        );
    }

    #[test]
    fn delayed_registration_can_reply_after_the_normal_probe_deadline() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.ping_sent(now + HEARTBEAT_INTERVAL);
        let registered = now + Duration::from_secs(45);
        assert_eq!(health.action(registered), HealthAction::None);
        health.received(registered);
        health.ready();
        assert_eq!(health.action(registered), HealthAction::None);
    }

    #[test]
    fn responding_startup_gets_time_for_its_snapshot_but_cannot_wait_forever() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        for seconds in (5..60).step_by(5) {
            let reply = now + Duration::from_secs(seconds);
            health.received(reply);
            assert_eq!(health.action(reply), HealthAction::None);
        }
        assert_eq!(
            health.action(now + Duration::from_secs(60)),
            HealthAction::Expired
        );
    }

    #[test]
    fn startup_silence_is_bounded_and_confirmed_transport_keeps_normal_probe_timeout() {
        let now = Instant::now();
        let mut health = EndpointHealth::new(now);
        health.ping_sent(now + HEARTBEAT_INTERVAL);
        assert_eq!(
            health.action(now + Duration::from_secs(60)),
            HealthAction::Expired
        );

        let mut health = EndpointHealth::new(now);
        health.received(now + Duration::from_secs(6));
        health.ping_sent(now + Duration::from_secs(11));
        assert_eq!(
            health.action(now + Duration::from_secs(20)),
            HealthAction::None
        );
        assert_eq!(
            health.action(now + Duration::from_secs(21)),
            HealthAction::Expired
        );
    }
}
