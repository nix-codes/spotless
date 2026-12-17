//! Playlists on all the account's devices, Spotify's side: the
//! [spotless-sync] folder of the account's list holds an empty private
//! playlist per tab on all devices, its metadata playlist, named by the
//! real playlist's ID only, its description holding the position.
//!
//! What Spotless deletes on its own is only ever in that folder: the one
//! way to delete is [`delete`], which takes a [`MetaList`], and the one
//! way to have a `MetaList` is to read the folder.

use std::collections::HashSet;

use anyhow::{Result, bail};
use librespot_core::session::Session;
use librespot_core::{SpotifyId, SpotifyUri};
use librespot_protocol::playlist4_external::SelectedListContent;

use super::playlists;
use super::synced::{self, Edit, META_FOLDER};
use crate::model::sync::META_NOTE;

/// A metadata playlist, as read in the [spotless-sync] folder: made only
/// there, so that nothing else can be deleted as one.
#[derive(Debug)]
pub struct MetaList {
    uri: String,
    /// The real playlist it stands for, by URI.
    of: String,
}

/// The folder's metadata playlists sorted out.
#[derive(Debug, Default)]
struct Sorted {
    /// The first of each real playlist in the account's list.
    kept: Vec<MetaList>,
    /// A second of the same real playlist: two devices put it on all
    /// devices at once.
    extra: Vec<MetaList>,
    /// Of a real playlist not in the account's list: deleted, or
    /// unfollowed, since the folder was last read; none of them opens.
    unlisted: Vec<MetaList>,
}

/// Sorts out `metas` by `listed`, the URIs in the account's list.
fn sort_out(metas: Vec<MetaList>, listed: &HashSet<String>) -> Sorted {
    let mut seen = HashSet::new();
    let mut sorted = Sorted::default();
    for list in metas {
        if !seen.insert(list.of.clone()) {
            sorted.extra.push(list);
        } else if listed.contains(&list.of) {
            sorted.kept.push(list);
        } else {
            sorted.unlisted.push(list);
        }
    }
    sorted
}

/// The folder as read, for the controller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metas {
    /// Its metadata playlists, by URI, each with the real playlist's URI,
    /// in order; one per real playlist, and only of real playlists in the
    /// account's list.
    pub lists: Vec<(String, String)>,
    /// Of the metadata playlists asked about, those not in it that
    /// Spotify says don't exist.
    pub deleted: Vec<String>,
    /// Of those, the ones whose real playlist went too: deleted, or no
    /// longer in the account's list (unfollowed), rather than taken off
    /// all devices alone.
    pub gone: Vec<String>,
}

/// The metadata playlists in the account's list, in order, from every
/// [spotless-sync] folder; none when it has none.
async fn read(session: &Session) -> Result<Vec<MetaList>> {
    Ok(lists_in(&synced::rootlist(session).await?))
}

fn lists_in(root: &SelectedListContent) -> Vec<MetaList> {
    let items = &root.contents.items;
    let metas = &root.contents.meta_items;
    let mut seen = HashSet::new();
    (synced::find_folders(root, META_FOLDER).into_iter())
        .flat_map(|(start, end)| start + 1..end)
        // Folders made at once may overlap.
        .filter(|&i| seen.insert(i))
        .filter(|&i| items[i].uri().starts_with("spotify:playlist:"))
        .filter_map(|i| {
            let name = metas.get(i)?.attributes.name();
            let valid = name.len() == 22 && SpotifyId::from_base62(name).is_ok();
            valid.then(|| MetaList {
                uri: items[i].uri().to_string(),
                of: format!("spotify:playlist:{name}"),
            })
        })
        .collect()
}

/// Reads the folder, deleting a second metadata playlist of the same real
/// one (two devices put it on all devices at once) and one whose real
/// playlist Spotify says was deleted (one such second, hidden from the
/// folder's reads when the real one went), and tells which of `ticked`
/// (metadata playlists here, by URI, each with its real playlist's), not
/// in it, were deleted, and whether their real playlists went too.
pub async fn read_folder(session: &Session, ticked: &[(String, String)]) -> Result<Metas> {
    let root = synced::rootlist(session).await?;
    let listed: HashSet<String> = (root.contents.items.iter())
        .map(|item| item.uri().to_string())
        .collect();
    let Sorted {
        kept,
        extra,
        unlisted,
    } = sort_out(lists_in(&root), &listed);
    for list in extra {
        match delete(session, list).await {
            // Another device deleted it first: the list read lags.
            Err(e) if e.downcast_ref::<playlists::NotListed>().is_some() => {}
            Err(e) => log::warn!("unable to delete a second metadata playlist: {e:#}"),
            Ok(()) => {}
        }
    }
    // Unfollowed, or not in the list yet, it stays: only Spotify's word
    // that the real one was deleted makes it one left behind.
    for list in unlisted {
        match synced::is_deleted(session, &list.of).await {
            Ok(true) => match delete(session, list).await {
                // Another device deleted it first: the list read lags.
                Err(e) if e.downcast_ref::<playlists::NotListed>().is_some() => {}
                Err(e) => log::warn!("unable to delete a metadata playlist left behind: {e:#}"),
                Ok(()) => {}
            },
            Ok(false) => {}
            Err(e) => log::warn!("unable to tell whether {} was deleted: {e:#}", list.of),
        }
    }
    let lists: Vec<(String, String)> = kept.into_iter().map(|list| (list.uri, list.of)).collect();
    let mut deleted = Vec::new();
    let mut gone = Vec::new();
    for (uri, real) in ticked {
        if lists.iter().any(|(listed, _)| listed == uri) {
            continue;
        }
        match synced::is_deleted(session, uri).await {
            Ok(true) => deleted.push(uri.clone()),
            Ok(false) => continue,
            Err(e) => {
                log::warn!("unable to tell whether {uri} was deleted: {e:#}");
                continue;
            }
        }
        // Taken off all devices, or its real playlist deleted or
        // unfollowed: the tab closes for the one, stays local for the other.
        let real_gone = !listed.contains(real) || synced::is_deleted(session, real).await.unwrap_or(false);
        if real_gone {
            gone.push(uri.clone());
        }
    }
    Ok(Metas {
        lists,
        deleted,
        gone,
    })
}

/// Puts playlist `real` on all devices: makes its metadata playlist, last
/// in the folder (made if there's none), or finds the one another device
/// made. Answers its URI.
pub async fn tick(session: &Session, real: &str) -> Result<String> {
    if let Some(found) = read(session).await?.into_iter().find(|l| l.of == real) {
        return Ok(found.uri);
    }
    let name = id_of(real)?;
    let uri = synced::create_in_folder(session, &name, &[], META_FOLDER).await?;
    let made = synced::read(session, &uri).await?;
    synced::edit(
        session,
        &uri,
        made.revision,
        &[Edit::Describe(META_NOTE.into())],
    )
    .await?;
    Ok(uri)
}

/// Takes playlist `real` off all devices: deletes its metadata playlists,
/// and the folder if that leaves it empty. The playlist stays.
pub async fn untick(session: &Session, real: &str) -> Result<()> {
    let lists = read(session).await?;
    for list in lists.into_iter().filter(|list| list.of == real) {
        delete(session, list).await?;
    }
    synced::remove_folder_if_empty(session, META_FOLDER).await?;
    Ok(())
}

/// Deletes a metadata playlist: the only deleting Spotless does on its own.
async fn delete(session: &Session, list: MetaList) -> Result<()> {
    playlists::unlist(session, &list.uri).await.map(|_| ())
}

/// A playlist's ID, as its metadata playlist is named.
fn id_of(real: &str) -> Result<String> {
    match SpotifyUri::from_uri(real) {
        Ok(SpotifyUri::Playlist { id, .. }) => Ok(id.to_base62()),
        _ => bail!("not a Spotify playlist: {real}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::playlist4_external::{Item, ListAttributes, MetaItem};
    use protobuf::MessageField;

    const ID: &str = "37i9dQZF1DXcBWIGoYBM5M";

    #[test]
    fn only_the_folders_playlists_named_by_an_id_are_metadata() {
        let item = |uri: &str| Item {
            uri: Some(uri.into()),
            ..Default::default()
        };
        let meta = |name: &str| MetaItem {
            attributes: MessageField::some(ListAttributes {
                name: Some(name.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut root = SelectedListContent::new();
        let contents = root.contents.mut_or_insert_default();
        contents.items = vec![
            item("spotify:playlist:outside"),
            item("spotify:start-group:2a:%5Bspotless-sync%5D"),
            item("spotify:playlist:m1"),
            item("spotify:playlist:m2"),
            item("spotify:end-group:2a"),
        ];
        contents.meta_items = vec![
            meta(ID),
            meta(""),
            meta(ID),
            meta("Not an ID"),
            meta(""),
        ];
        let lists = lists_in(&root);
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].uri, "spotify:playlist:m1");
        assert_eq!(lists[0].of, format!("spotify:playlist:{ID}"));
    }

    #[test]
    fn every_folder_made_at_once_is_read_overlapping_or_not() {
        let item = |uri: &str| Item {
            uri: Some(uri.into()),
            ..Default::default()
        };
        let meta = |name: &str| MetaItem {
            attributes: MessageField::some(ListAttributes {
                name: Some(name.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut root = SelectedListContent::new();
        let contents = root.contents.mut_or_insert_default();
        // As the list was left by ticks at once: one folder, then two
        // overlapping, a playlist between them out of any.
        contents.items = vec![
            item("spotify:start-group:1a:%5Bspotless-sync%5D"),
            item("spotify:playlist:m1"),
            item("spotify:end-group:1a"),
            item("spotify:playlist:outside"),
            item("spotify:start-group:2b:%5Bspotless-sync%5D"),
            item("spotify:playlist:m2"),
            item("spotify:start-group:3c:%5Bspotless-sync%5D"),
            item("spotify:playlist:m3"),
            item("spotify:end-group:2b"),
            item("spotify:playlist:m4"),
            item("spotify:end-group:3c"),
        ];
        contents.meta_items = (contents.items.iter())
            .map(|item| meta(if item.uri().starts_with("spotify:playlist:") { ID } else { "" }))
            .collect();
        let uris: Vec<_> = lists_in(&root).into_iter().map(|list| list.uri).collect();
        assert_eq!(
            uris,
            ["m1", "m2", "m3", "m4"].map(|m| format!("spotify:playlist:{m}"))
        );
    }

    #[test]
    fn a_second_and_one_whose_playlist_left_the_list_are_not_kept() {
        let meta = |uri: &str, of: &str| MetaList {
            uri: format!("spotify:playlist:{uri}"),
            of: format!("spotify:playlist:{of}"),
        };
        let listed: HashSet<String> = ["a", "b"]
            .map(|of| format!("spotify:playlist:{of}"))
            .into();
        let sorted = sort_out(
            vec![meta("m1", "a"), meta("m2", "gone"), meta("m3", "a"), meta("m4", "b")],
            &listed,
        );
        let uris = |lists: &[MetaList]| -> Vec<String> {
            lists.iter().map(|list| list.uri.replace("spotify:playlist:", "")).collect()
        };
        assert_eq!(uris(&sorted.kept), ["m1", "m4"]);
        assert_eq!(uris(&sorted.extra), ["m3"]);
        assert_eq!(uris(&sorted.unlisted), ["m2"]);
    }

    #[test]
    fn a_metadata_playlist_is_named_by_the_id() {
        assert_eq!(id_of(&format!("spotify:playlist:{ID}")).unwrap(), ID);
        assert!(id_of("spotify:track:x").is_err());
    }
}
