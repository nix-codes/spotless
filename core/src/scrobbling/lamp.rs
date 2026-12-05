//! The SCROBBLED lamp: how the song playing stands with the scrobbling
//! services, for the player to show. Dim until the song has been listened
//! to long enough, then lit once a service has it, or lit in warning when
//! one couldn't take it yet.

use std::time::{Duration, Instant};

use super::listen::Listening;

/// The scrobbling services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    LastFm,
    ListenBrainz,
}

impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Service::LastFm => "Last.fm",
            Service::ListenBrainz => "ListenBrainz",
        }
    }
}

/// What became of a listen sent to a service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// Kept to send again later, and why.
    Waiting(String),
    /// The service wouldn't take it, and it won't be sent again.
    Refused(String),
}

/// How far the listen in progress is from counting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// 30 s or shorter: never scrobbled.
    TooShort,
    /// This much more listening until it counts.
    Left(Duration),
    /// Listened to long enough: sent, or being sent.
    Counted,
}

/// How the lamp shines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// Not scrobbled (yet).
    Dim,
    /// Every service that answered took it.
    Lit,
    /// A service is keeping it to send later, or refused it.
    Trouble,
}

#[derive(Clone, Debug, Default)]
pub struct Lamp {
    listening: Option<Listening>,
    /// When `listening` was told.
    told: Option<Instant>,
    /// What each service made of this listen, in the order they answered.
    pub deliveries: Vec<(Service, Delivery)>,
    /// When the first service answered: the lamp blinks from then.
    pub answered: Option<Instant>,
}

impl Lamp {
    /// A song is playing, or paused, that the lamp is about.
    pub fn shown(&self) -> bool {
        self.listening.is_some()
    }

    /// How far the listen is from counting at `now`: the time left runs
    /// down while the song plays.
    pub fn progress(&self, now: Instant) -> Option<Progress> {
        let listening = self.listening.as_ref()?;
        Some(match (listening.progress, self.told) {
            (Progress::Left(left), Some(told)) if listening.playing => {
                Progress::Left(left.saturating_sub(now.saturating_duration_since(told)))
            }
            (progress, _) => progress,
        })
    }

    pub fn light(&self) -> Light {
        if self.deliveries.is_empty() {
            Light::Dim
        } else if self
            .deliveries
            .iter()
            .all(|(_, delivery)| *delivery == Delivery::Sent)
        {
            Light::Lit
        } else {
            Light::Trouble
        }
    }

    /// What the lamp says of the listen to the `services` connected (at
    /// least one), at `now`: how long until it counts, or what each
    /// service made of it.
    pub fn tip(&self, services: &[Service], now: Instant) -> String {
        if self.deliveries.is_empty() {
            return match self.progress(now) {
                Some(Progress::TooShort) => "Too short to scrobble (30 s or less)".into(),
                Some(Progress::Left(left)) if !left.is_zero() => {
                    let s = left.as_secs() + u64::from(left.subsec_nanos() > 0);
                    format!("Scrobbles after {}:{:02} more listening", s / 60, s % 60)
                }
                _ => "Scrobbling…".into(),
            };
        }
        let mut tip = String::from("Scrobbled");
        for service in services {
            let name = service.name();
            let known = self.deliveries.iter().find(|(s, _)| s == service);
            tip.push_str(&match known.map(|(_, delivery)| delivery) {
                Some(Delivery::Sent) => format!("\n{name}: sent"),
                Some(Delivery::Waiting(why)) => {
                    format!("\n{name}: waiting, sent once it can be\n    {why}")
                }
                Some(Delivery::Refused(why)) => format!("\n{name}: refused\n    {why}"),
                None => format!("\n{name}: sending…"),
            });
        }
        tip
    }

    /// The backend says how the listen in progress stands.
    pub(crate) fn listening(&mut self, listening: Option<Listening>, now: Instant) {
        let serial = |l: &Option<Listening>| l.as_ref().map(|l| l.serial);
        if serial(&listening) != serial(&self.listening) {
            self.deliveries.clear();
            self.answered = None;
        }
        self.listening = listening;
        self.told = Some(now);
    }

    /// A service says what became of the listen that started at
    /// `timestamp`; only this listen's light the lamp.
    pub(crate) fn delivered(
        &mut self,
        service: Service,
        timestamp: u64,
        delivery: Delivery,
        now: Instant,
    ) {
        let ours = self
            .listening
            .as_ref()
            .is_some_and(|l| l.started == Some(timestamp));
        if !ours {
            return;
        }
        match self.deliveries.iter_mut().find(|(s, _)| *s == service) {
            Some((_, known)) => *known = delivery,
            None => self.deliveries.push((service, delivery)),
        }
        self.answered.get_or_insert(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listening(serial: u64, progress: Progress, playing: bool) -> Listening {
        Listening {
            serial,
            started: Some(1_000 + serial),
            progress,
            playing,
        }
    }

    #[test]
    fn the_time_left_runs_down_only_while_playing() {
        let now = Instant::now();
        let left = Progress::Left(Duration::from_secs(60));
        let mut lamp = Lamp::default();
        assert!(!lamp.shown());
        lamp.listening(Some(listening(1, left, true)), now);
        assert_eq!(
            lamp.progress(now + Duration::from_secs(20)),
            Some(Progress::Left(Duration::from_secs(40)))
        );
        assert_eq!(
            lamp.progress(now + Duration::from_secs(90)),
            Some(Progress::Left(Duration::ZERO))
        );
        lamp.listening(Some(listening(1, left, false)), now);
        assert_eq!(lamp.progress(now + Duration::from_secs(20)), Some(left));
    }

    #[test]
    fn it_lights_once_a_service_has_the_listen_and_warns_while_one_waits() {
        let now = Instant::now();
        let mut lamp = Lamp::default();
        lamp.listening(Some(listening(1, Progress::Counted, true)), now);
        assert_eq!(lamp.light(), Light::Dim);
        lamp.delivered(Service::LastFm, 1_001, Delivery::Sent, now);
        assert_eq!(lamp.light(), Light::Lit);
        assert_eq!(lamp.answered, Some(now));
        let later = now + Duration::from_secs(5);
        lamp.delivered(
            Service::ListenBrainz,
            1_001,
            Delivery::Waiting("offline".into()),
            later,
        );
        assert_eq!(lamp.light(), Light::Trouble);
        lamp.delivered(Service::ListenBrainz, 1_001, Delivery::Sent, later);
        assert_eq!(lamp.light(), Light::Lit);
        // It blinked when the first answered, not again.
        assert_eq!(lamp.answered, Some(now));
    }

    #[test]
    fn an_older_listen_sent_late_does_not_light_it() {
        let now = Instant::now();
        let mut lamp = Lamp::default();
        lamp.listening(Some(listening(2, Progress::Counted, true)), now);
        lamp.delivered(Service::LastFm, 1_001, Delivery::Sent, now);
        assert_eq!(lamp.light(), Light::Dim);
    }

    #[test]
    fn the_next_listen_starts_dim() {
        let now = Instant::now();
        let mut lamp = Lamp::default();
        lamp.listening(Some(listening(1, Progress::Counted, true)), now);
        lamp.delivered(Service::LastFm, 1_001, Delivery::Sent, now);
        let left = Progress::Left(Duration::from_secs(60));
        lamp.listening(Some(listening(2, left, true)), now);
        assert_eq!(lamp.light(), Light::Dim);
        assert_eq!(lamp.answered, None);
        lamp.listening(None, now);
        assert!(!lamp.shown());
    }
}
