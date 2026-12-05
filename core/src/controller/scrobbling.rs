//! The controller's part in the SCROBBLED lamp: how the listen in
//! progress stands, and what the scrobbling services made of it.

use std::time::Instant;

use super::Controller;
use crate::scrobbling::listen::Listening;
use crate::scrobbling::{Delivery, Service};

impl Controller {
    pub(super) fn listening(&mut self, listening: Option<Listening>) {
        self.state.scrobble.listening(listening, Instant::now());
    }

    pub(super) fn delivered(&mut self, service: Service, timestamp: u64, delivery: Delivery) {
        self.state
            .scrobble
            .delivered(service, timestamp, delivery, Instant::now());
    }
}
