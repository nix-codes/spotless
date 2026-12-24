//! Someone's Spotify playlist, opened from a Spotify Code: its name, whose
//! it is, OPEN AS TAB, ADD ALL and its songs.

use egui::{Align, Layout, RichText, Ui};

use super::album::song_from;
use super::code::opened_code;
use super::{Nav, note};
use crate::action::{Action, Actions, BrowseAction, SyncAction};
use crate::ui::View;
use crate::ui::widgets::{KeyTag, SMALL_HEIGHT, small_action, tip};
use spotless_core::browse::Loadable;
use spotless_core::model::Source;

pub(super) fn playlist_page(
    ui: &mut Ui,
    view: &View,
    nav: &mut Nav,
    uri: &str,
    actions: &mut Actions,
) {
    let palette = view.palette;
    let browse = view.browse;
    let Some(playlist) = browse.any_playlist(uri) else {
        return note(ui, view, "This playlist isn't open any more.");
    };
    let mut about = vec!["PLAYLIST".to_string()];
    if let Some(owner) = &playlist.owner {
        about.push(format!("by {owner}"));
    }
    about.push(match playlist.tracks {
        1 => "1 song".into(),
        n => format!("{n} songs"),
    });
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&playlist.name)
                .size(22.0)
                .color(palette.current),
        );
        ui.label(
            RichText::new(about.join(" · "))
                .monospace()
                .size(10.0)
                .color(palette.dim),
        );
    });
    ui.add_space(8.0);
    if browse.code_here().is_some() {
        opened_code(ui, view, None, actions);
        ui.add_space(10.0);
    }

    let tracks = match browse.albums.get(uri) {
        None | Some(Loadable::Loading) => return note(ui, view, "Reading the songs…"),
        Some(Loadable::Failed(error)) => return note(ui, view, error),
        Some(Loadable::Ready(tracks)) => tracks,
    };
    let find = browse.finder();
    let shown: Vec<_> = (tracks.iter().enumerate())
        .filter(|(_, track)| find.as_ref().is_none_or(|find| find.track(track)))
        .collect();
    let from = Source {
        uri: uri.to_string(),
        name: playlist.name.clone(),
    };
    let to = view
        .list(browse.target)
        .map_or(String::new(), |list| format!(" to “{}”", list.name));
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), SMALL_HEIGHT),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add_space(3.0);
            let what = match shown.len() {
                1 => "the song shown".to_string(),
                n => format!("the {n} songs shown"),
            };
            let button = small_action(ui, &palette, "+ ADD ALL", !shown.is_empty());
            let pressed = nav.add_all && !shown.is_empty();
            let button = tip(button, &format!("Adds {what}{to} (Shift+Insert)"));
            if button.key_tag("Shift+Insert").clicked() || pressed {
                actions.push(if find.is_some() {
                    let mut songs: Vec<_> = shown.iter().map(|(_, t)| (*t).clone()).collect();
                    for song in &mut songs {
                        song.source = Some(from.clone());
                    }
                    BrowseAction::AddTracks(songs)
                } else {
                    BrowseAction::AddAlbum(uri.to_string())
                });
            }
            ui.add_space(4.0);
            let (label, hint) = open_tab_label(view, uri);
            let button = tip(small_action(ui, &palette, label, true), hint);
            if button.key_tag("Ctrl+Enter").clicked() {
                for action in open_tab(view, uri) {
                    actions.push(action);
                }
            }
        },
    );
    ui.add_space(4.0);
    if shown.is_empty() {
        nav.found_none = true;
        let typed = browse.find.as_deref().unwrap_or_default().trim();
        return note(ui, view, &format!("No song here has “{typed}”."));
    }
    for (i, track) in shown {
        song_from(
            ui,
            view,
            nav,
            i + 1,
            track,
            true,
            None,
            Some(from.clone()),
            actions,
        );
    }
}

/// OPEN AS TAB's label and tip: SHOW TAB once it's open.
fn open_tab_label(view: &View, uri: &str) -> (&'static str, &'static str) {
    let browse = view.browse;
    let theirs = browse.any_playlist(uri).is_some_and(|p| p.owner.is_some());
    match () {
        _ if view.library.synced(uri).is_some() => ("SHOW TAB", "Shows its tab (Ctrl+Enter)"),
        _ if browse.spotify_playlist(uri).is_some() && theirs => (
            "OPEN AS TAB",
            "Opens it as a read-only tab, kept the same as it (Ctrl+Enter)",
        ),
        _ if browse.spotify_playlist(uri).is_some() => (
            "OPEN AS TAB",
            "Opens it as a tab, kept the same as it both ways (Ctrl+Enter)",
        ),
        _ if theirs => (
            "OPEN AS TAB",
            "Follows it on Spotify and opens it as a read-only tab, kept the same as it (Ctrl+Enter)",
        ),
        _ => (
            "OPEN AS TAB",
            "Puts it back in your Spotify playlists and opens it as a tab, kept the same as it both ways (Ctrl+Enter)",
        ),
    }
}

/// OPEN AS TAB (and Ctrl+Enter) on this page: the playlist as its tab,
/// followed first if it isn't in the account's list, Browse closed.
pub(super) fn open_tab(view: &View, uri: &str) -> Vec<Action> {
    let Some(playlist) = view.browse.any_playlist(uri) else {
        return Vec::new();
    };
    let open = SyncAction::OpenAsTab(uri.to_string(), playlist.name.clone());
    vec![Action::Sync(open), BrowseAction::CloseBrowse.into()]
}
