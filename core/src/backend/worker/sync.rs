//! The worker's part in playlists on Spotify: sending a sync, putting a
//! tab on Spotify, and putting playlists on all devices or taking them
//! off.

use super::Worker;
use crate::backend::{Command, Event};
use crate::spotify::{everywhere, playlists, synced};

impl Worker {
    /// Syncs a playlist, makes one's Spotify playlist, or puts one on all
    /// devices or takes it off.
    pub(super) fn handle_sync(&mut self, command: Command) {
        match command {
            Command::Sync { list, job } => {
                let sent = self.on_session(move |session| async move {
                    let result = synced::sync_or_gone(&session, job)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    match result {
                        Ok(None) => Event::SyncGone { list },
                        Ok(Some(done)) => Event::Synced {
                            list,
                            result: Ok(done),
                        },
                        Err(error) => {
                            log::warn!("unable to sync a playlist: {error}");
                            Event::Synced {
                                list,
                                result: Err(error),
                            }
                        }
                    }
                });
                if !sent {
                    let result = Err("offline".to_string());
                    (self.emit)(Event::Synced { list, result });
                }
            }
            Command::PutOnSpotify { list, name } => {
                let sent = self.on_session(move |session| async move {
                    let result = playlists::create(&session, &name, true, &[])
                        .await
                        .map_err(|e| format!("{e:#}"));
                    Event::PutOnSpotify { list, result }
                });
                if !sent {
                    let result = Err("Sign in to put a playlist on Spotify.".to_string());
                    (self.emit)(Event::PutOnSpotify { list, result });
                }
            }
            Command::Tick { list, real } => {
                let sent = self.on_session(move |session| async move {
                    let result = everywhere::tick(&session, &real)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    Event::Ticked { list, result }
                });
                if !sent {
                    let result = Err("offline".to_string());
                    (self.emit)(Event::Ticked { list, result });
                }
            }
            Command::Untick { real } => {
                self.on_session(move |session| async move {
                    let result = everywhere::untick(&session, &real)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    Event::Unticked(result)
                });
            }
            Command::MetaFolder { ticked } => {
                self.on_session(move |session| async move {
                    let result = everywhere::read_folder(&session, &ticked)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    Event::MetaFolder(result)
                });
            }
            _ => {}
        }
    }
}
