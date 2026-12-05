//! The SCROBBLED lamp.

use std::time::Duration;

use super::*;
use crate::scrobbling::listen::Listening;
use crate::scrobbling::{Delivery, Light, Progress, Service};

fn listening(serial: u64, progress: Progress) -> Event {
    Event::Listening(Some(Listening {
        serial,
        started: Some(1_000 + serial),
        progress,
        playing: true,
    }))
}

fn delivered(service: Service, timestamp: u64, delivery: Delivery) -> Event {
    Event::Delivered {
        service,
        timestamp,
        delivery,
    }
}

#[test]
fn the_lamp_lights_when_the_services_have_the_listen() {
    let mut rig = Rig::new("scrobble-lamp");
    assert!(!rig.controller.state().scrobble.shown());
    rig.tell(listening(1, Progress::Left(Duration::from_secs(60))));
    let lamp = &rig.controller.state().scrobble;
    assert!(lamp.shown());
    assert_eq!(lamp.light(), Light::Dim);
    rig.tell(listening(1, Progress::Counted));
    rig.tell(delivered(Service::LastFm, 1_001, Delivery::Sent));
    rig.tell(delivered(
        Service::ListenBrainz,
        1_001,
        Delivery::Waiting("offline".into()),
    ));
    let lamp = &rig.controller.state().scrobble;
    assert_eq!(lamp.light(), Light::Trouble);
    assert!(lamp.answered.is_some());
    rig.tell(delivered(Service::ListenBrainz, 1_001, Delivery::Sent));
    assert_eq!(rig.controller.state().scrobble.light(), Light::Lit);
    // The next song starts dim; nothing loaded hides it.
    rig.tell(listening(2, Progress::Left(Duration::from_secs(60))));
    assert_eq!(rig.controller.state().scrobble.light(), Light::Dim);
    rig.tell(Event::Listening(None));
    assert!(!rig.controller.state().scrobble.shown());
}
