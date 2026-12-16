//! The worker's part in synced playlists: sending a sync, making a
//! playlist's Spotify playlist, reading the Spotless folder, and putting
//! playlists on all devices or taking them off.

use super::Worker;
use crate::backend::{Command, Event};
use crate::spotify::{everywhere, playlists, synced};

impl Worker {
    /// Syncs a playlist, makes one's Spotify playlist, or reads the folder.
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
            Command::CreateSynced {
                list,
                name,
                replace,
            } => {
                let sent = self.on_session(move |session| async move {
                    match synced::create(&session, &name, &[], replace).await {
                        Ok(synced::Created::NameTaken) => Event::SyncNameTaken { list },
                        Ok(synced::Created::Made(uri)) => Event::SyncCreated {
                            list,
                            result: Ok(uri),
                        },
                        Err(e) => Event::SyncCreated {
                            list,
                            result: Err(format!("{e:#}")),
                        },
                    }
                });
                if !sent {
                    let result = Err("Sign in to sync a playlist.".to_string());
                    (self.emit)(Event::SyncCreated { list, result });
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
            Command::SyncFolder { linked } => {
                self.on_session(move |session| async move {
                    let result = synced::folder_with_deleted(&session, &linked)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    Event::SyncFolder(result)
                });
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
