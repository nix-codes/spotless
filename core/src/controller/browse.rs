//! The controller's part in Browse: search, artists' pages and their
//! albums, and the songs added from them to the target playlist.

use super::Controller;
use crate::action::BrowseAction;
use crate::backend::{Command, SearchState};
use crate::browse::{AddAll, BrowseTab, Loadable, OpenedCode, Page};
use crate::model::catalog::{Discography, MegaFolder, ReleaseTab, SearchResults, Songs};
use crate::model::playlist::from_source;
use crate::model::{ArtistRef, PlaylistId, Source, TrackRef};
use crate::spotify::code::{CodeTarget, encode};
use crate::spotify::webapi::SearchPage;

impl Controller {
    /// Opens Browse and moves through it, and adds what it shows.
    pub(super) fn apply_browse(&mut self, action: BrowseAction) {
        let browse = &mut self.state.browse;
        match action {
            BrowseAction::ToggleBrowse => {
                browse.open = !browse.open;
                if browse.open {
                    browse.target = self.state.viewed;
                    self.read_spotify_playlists();
                }
            }
            BrowseAction::CloseBrowse => browse.open = false,
            BrowseAction::Back => {
                browse.back();
                // A Spotify playlist's songs may have been let go while
                // its page was out of sight.
                if let Page::Playlist(uri) = browse.page() {
                    let uri = uri.clone();
                    self.read_album(uri);
                }
            }
            BrowseAction::Search(query) => {
                let query = query.trim().to_string();
                if query.is_empty() {
                    return;
                }
                // A Spotify link searched for opens what it points to, as a
                // Spotify Code does; a MEGA folder's link, the folder.
                if crate::browse::is_link(&query) {
                    return self.apply(BrowseAction::OpenLink(query));
                }
                browse.go(Page::Search(query.clone()));
                if self.state.search == SearchState::NoApp {
                    return;
                }
                browse.searched(&query);
                let cached = matches!(browse.searches.get(&query), Some(Loadable::Ready(_)));
                // Unapproved search asks for its approval first, by itself.
                if !cached {
                    browse.searches.insert(query.clone(), Loadable::Loading);
                    self.send(Command::Search(query));
                }
                self.mark_unsaved();
            }
            BrowseAction::MoreSongs(query) => {
                if let Some(Loadable::Ready(results)) = browse.searches.get_mut(&query)
                    && results.more_songs
                    && !results.reading_songs
                {
                    results.reading_songs = true;
                    let offset = results.songs_read;
                    self.send(Command::MoreSongs { query, offset });
                }
            }
            BrowseAction::MoreArtists(query) => {
                let Some(Loadable::Ready(results)) = browse.searches.get_mut(&query) else {
                    return;
                };
                // Those already read show first; Spotify's next ones after.
                if results.artists_shown < results.artists.len() {
                    results.artists_shown = results.artists.len();
                } else if results.more_artists && !results.reading_artists {
                    results.reading_artists = true;
                    let offset = results.artists_read;
                    self.send(Command::MoreArtists { query, offset });
                }
            }
            BrowseAction::ForgetSearch(query) => {
                match query {
                    Some(query) => browse.forget_search(&query),
                    None => browse.recent_searches.clear(),
                }
                self.mark_unsaved();
            }
            BrowseAction::OpenArtist(artist) => {
                browse.go(Page::Artist(artist.uri.clone()));
                match browse.artists.get(&artist.uri) {
                    Some(Loadable::Ready(_) | Loadable::Loading) => {
                        browse.visited(artist);
                        self.mark_unsaved();
                    }
                    _ => {
                        browse.artists.insert(artist.uri.clone(), Loadable::Loading);
                        self.send(Command::Discography(artist.uri));
                    }
                }
            }
            BrowseAction::ToggleAlbum(album) => {
                if !browse.expanded.remove(&album) {
                    browse.expanded.insert(album.clone());
                    self.read_album(album);
                }
            }
            BrowseAction::ExpandAlbums(albums) => {
                if albums.is_empty() {
                    browse.expanded.clear();
                }
                for album in albums {
                    self.state.browse.expanded.insert(album.clone());
                    self.read_album(album);
                }
            }
            BrowseAction::SetTab(tab) => {
                browse.tab = tab;
                browse.similar = false;
                browse.popular = false;
                self.read_for_find();
            }
            BrowseAction::ShowPopular => {
                browse.popular = true;
                browse.similar = false;
            }
            BrowseAction::Find(find) => {
                browse.find = find;
                self.read_for_find();
            }
            BrowseAction::ShowSimilar(artist) => {
                browse.similar = true;
                browse.popular = false;
                if matches!(
                    browse.similar_artists.get(&artist.uri),
                    Some(Loadable::Ready(_) | Loadable::Loading)
                ) {
                    return;
                }
                // Its most played songs, to find it on MusicBrainz by.
                let songs = match browse.artists.get(&artist.uri) {
                    Some(Loadable::Ready(discography)) => {
                        discography.popular.iter().map(|song| song.uri.clone()).collect()
                    }
                    _ => Vec::new(),
                };
                browse
                    .similar_artists
                    .insert(artist.uri.clone(), Loadable::Loading);
                self.send(Command::SimilarArtists { artist, songs });
            }
            BrowseAction::OpenSimilar(name) => {
                // Without search, the search page says how to set it up.
                if self.state.search == SearchState::NoApp {
                    return self.apply(BrowseAction::Search(name));
                }
                if browse.finding.as_ref().is_some_and(|(n, _)| *n == name) {
                    return;
                }
                browse.finding = Some((name.clone(), browse.page().clone()));
                self.send(Command::FindArtist(name));
            }
            BrowseAction::ToggleSort => browse.newest_first = !browse.newest_first,
            BrowseAction::SetTarget(list) => browse.target = list,
            BrowseAction::ToggleCovers => {
                browse.show_covers = !browse.show_covers;
                self.state.settings.covers = browse.show_covers;
                self.mark_unsaved();
            }
            BrowseAction::AddTracks(tracks) => {
                self.insert_tracks(self.state.browse.target, None, tracks);
            }
            BrowseAction::DropTracks(tracks, at) => {
                self.insert_tracks(self.state.browse.target, Some(at), tracks);
            }
            BrowseAction::AddAlbum(album) => self.add_album(album, None),
            BrowseAction::AddAll => match self.state.browse.add_all() {
                Some(AddAll::Releases(albums)) => self.apply(BrowseAction::AddAlbums(albums)),
                Some(AddAll::Songs(songs)) => self.apply(BrowseAction::AddTracks(songs)),
                Some(AddAll::Reading) | None => {}
            },
            BrowseAction::AddAlbums(albums) => {
                let target = self.state.browse.target;
                for album in &albums {
                    self.read_album(album.clone());
                }
                self.pending_batches.push((albums, target));
                self.add_batches_read();
            }
            BrowseAction::DropAlbum(album, at) => self.add_album(album, Some(at)),
            BrowseAction::ShowBrowseTab(tab) => {
                let browse = &mut self.state.browse;
                browse.shown = tab;
                if !browse.open {
                    browse.open = true;
                    browse.target = self.state.viewed;
                    self.read_spotify_playlists();
                }
                self.mark_unsaved();
            }
            BrowseAction::ReadCode(image) => {
                let id = self.reading_code();
                self.send(Command::ReadCode(id, image));
            }
            BrowseAction::LookUpCode(reference) => {
                let id = self.reading_code();
                self.send(Command::LookUpCode(id, reference));
            }
            BrowseAction::OpenLink(link) => {
                let link = link.trim().to_string();
                if crate::mega::is_folder_link(&link) {
                    return self.open_mega_folder(link);
                }
                let id = self.opening("Opening the link…");
                self.send(Command::ReadLink(id, link));
            }
            BrowseAction::OpenFolderPlaylist(link, at) => {
                browse.go(Page::Mega {
                    link,
                    playlist: Some(at),
                });
            }
            BrowseAction::Revealed => browse.reveal = None,
        }
    }

    /// A Spotify Code or link is being opened, saying so meanwhile: the ID
    /// to ask with. One asked for before it no longer opens.
    fn opening(&mut self, notice: &str) -> u64 {
        self.state.notice = Some(notice.into());
        self.state.browse.reading_code = false;
        self.last_open += 1;
        self.last_open
    }

    /// A Spotify Code is being read: Browse shows it on SEARCH, in place of
    /// the page, till the code's page opens (or the page comes back, on an
    /// error). The ID to ask with.
    fn reading_code(&mut self) -> u64 {
        let id = self.opening("Reading the code…");
        self.apply(BrowseAction::ShowBrowseTab(BrowseTab::Search));
        self.state.browse.reading_code = true;
        id
    }

    /// Opens what a Spotify Code points to in Browse's SEARCH tab: an
    /// artist's page; an album or song on its artist's page, opened and
    /// shown; a playlist on its own page. Unless another code or link has
    /// been asked for since.
    pub(super) fn code_read(&mut self, id: u64, result: Result<(u64, CodeTarget), String>) {
        if id != self.last_open {
            return;
        }
        self.state.browse.reading_code = false;
        match result {
            // Its bars are drawn again from its number.
            Ok((reference, target)) => self.open_target(Some(encode(reference)), target),
            Err(error) => {
                self.state.notice = None;
                self.state.error = Some(error);
            }
        }
    }

    /// Shows a public MEGA folder in Browse's SEARCH tab, reading it unless
    /// it's read. One that couldn't be read is read again.
    fn open_mega_folder(&mut self, link: String) {
        // Opening anything else drops what a link opening before asked.
        self.last_open += 1;
        self.state.browse.reading_code = false;
        self.state.notice = None;
        self.apply(BrowseAction::ShowBrowseTab(BrowseTab::Search));
        let browse = &mut self.state.browse;
        browse.code = None;
        browse.go(Page::Mega {
            link: link.clone(),
            playlist: None,
        });
        if !matches!(
            browse.megas.get(&link),
            Some(Loadable::Ready(_) | Loadable::Loading)
        ) {
            browse.megas.insert(link.clone(), Loadable::Loading);
            self.send(Command::ReadMegaFolder(link));
        }
    }

    /// A public MEGA folder read, by its link.
    pub(super) fn mega_folder_read(&mut self, link: String, result: Result<MegaFolder, String>) {
        let loaded = match result {
            Ok(folder) => Loadable::Ready(folder),
            Err(error) => Loadable::Failed(error),
        };
        self.state.browse.megas.insert(link, loaded);
    }

    /// Opens what a Spotify link points to, as a code does.
    pub(super) fn link_read(&mut self, id: u64, result: Result<CodeTarget, String>) {
        if id != self.last_open {
            return;
        }
        match result {
            Ok(target) => self.open_target(None, target),
            Err(error) => {
                self.state.notice = None;
                self.state.error = Some(error);
            }
        }
    }

    /// Opens what a Spotify Code (with its `bars`) or link points to.
    fn open_target(&mut self, bars: Option<[u8; 23]>, target: CodeTarget) {
        self.state.notice = None;
        self.apply(BrowseAction::ShowBrowseTab(BrowseTab::Search));
        // A code is drawn on the page it opened; a link draws none.
        let opened = |page, uri| bars.map(|bars| OpenedCode { page, bars, uri });
        let (artist, album, reveal) = match target {
            CodeTarget::Artist(artist) => {
                let page = Page::Artist(artist.uri.clone());
                self.state.browse.code = opened(page, artist.uri.clone());
                return self.apply(BrowseAction::OpenArtist(artist));
            }
            CodeTarget::Playlist(playlist) => {
                let uri = playlist.uri.clone();
                let browse = &mut self.state.browse;
                browse.playlists.insert(uri.clone(), playlist);
                browse.go(Page::Playlist(uri.clone()));
                browse.code = opened(Page::Playlist(uri.clone()), uri.clone());
                return self.read_album(uri);
            }
            CodeTarget::Album { artist, album } => (artist, album.clone(), album),
            CodeTarget::Track {
                artist,
                album,
                track,
            } => (artist, album, track),
        };
        let page = Page::Artist(artist.uri.clone());
        self.apply(BrowseAction::OpenArtist(artist));
        // Whatever kind of release it is, its tab shows it.
        let browse = &mut self.state.browse;
        browse.code = opened(page, reveal.clone());
        browse.tab = ReleaseTab::All;
        browse.expanded.insert(album.clone());
        browse.reveal = Some(reveal);
        self.read_album(album);
    }

    pub(super) fn search_results(&mut self, query: String, results: Result<SearchResults, String>) {
        let loaded = match results {
            Ok(results) => Loadable::Ready(results),
            Err(error) => Loadable::Failed(error),
        };
        self.state.browse.searches.insert(query, loaded);
    }

    pub(super) fn more_songs_read(
        &mut self,
        query: String,
        result: Result<SearchPage<TrackRef>, String>,
    ) {
        let Some(Loadable::Ready(results)) = self.state.browse.searches.get_mut(&query) else {
            return;
        };
        results.reading_songs = false;
        match result {
            Ok(page) => {
                // Spotify's pages can overlap: a song shows once.
                for song in page.items {
                    if !results.songs.iter().any(|s| s.uri == song.uri) {
                        results.songs.push(song);
                    }
                }
                results.songs_read += page.read;
                results.more_songs = page.more;
            }
            Err(error) => self.state.error = Some(error),
        }
    }

    pub(super) fn more_artists_read(
        &mut self,
        query: String,
        result: Result<SearchPage<ArtistRef>, String>,
    ) {
        let Some(Loadable::Ready(results)) = self.state.browse.searches.get_mut(&query) else {
            return;
        };
        results.reading_artists = false;
        match result {
            Ok(page) => {
                // Spotify's pages can overlap: an artist shows once.
                for artist in page.items {
                    if !results.artists.iter().any(|a| a.uri == artist.uri) {
                        results.artists.push(artist);
                    }
                }
                results.artists_read += page.read;
                results.more_artists = page.more;
                results.artists_shown = results.artists.len();
            }
            Err(error) => self.state.error = Some(error),
        }
    }

    pub(super) fn discography_read(&mut self, artist: String, result: Result<Discography, String>) {
        let loaded = match result {
            Ok(discography) => {
                self.state.browse.visited(discography.artist.clone());
                self.mark_unsaved();
                Loadable::Ready(discography)
            }
            Err(error) => Loadable::Failed(error),
        };
        self.state.browse.artists.insert(artist, loaded);
        self.read_for_find();
    }

    pub(super) fn similar_artists_read(
        &mut self,
        artist: String,
        result: Result<Vec<String>, String>,
    ) {
        let loaded = match result {
            Ok(names) => Loadable::Ready(names),
            Err(error) => Loadable::Failed(error),
        };
        self.state.browse.similar_artists.insert(artist, loaded);
    }

    /// An album's or a Spotify playlist's songs read: those waiting for
    /// them go to their playlists.
    pub(super) fn album_read(&mut self, album: String, result: Result<Songs, String>) {
        let pending: Vec<(PlaylistId, Option<usize>)> = self
            .pending_adds
            .iter()
            .filter(|(uri, _, _)| *uri == album)
            .map(|(_, list, at)| (*list, *at))
            .collect();
        self.pending_adds.retain(|(uri, _, _)| *uri != album);
        match result {
            Ok(songs) => {
                for (list, at) in pending {
                    let tracks = self.added_from(&album, songs.tracks.clone());
                    self.insert_tracks(list, at, tracks);
                }
                let browse = &mut self.state.browse;
                if songs.places.is_empty() {
                    browse.places.remove(&album);
                } else {
                    browse
                        .places
                        .insert(album.clone(), (songs.revision, songs.places));
                }
                browse.albums.insert(album, Loadable::Ready(songs.tracks));
            }
            Err(error) => {
                if !pending.is_empty() {
                    self.state.error = Some(error.clone());
                }
                self.state
                    .browse
                    .albums
                    .insert(album, Loadable::Failed(error));
            }
        }
        self.add_batches_read();
    }

    /// Opens the similar artist found, unless the user has gone elsewhere
    /// since. Spotify knowing no artist by that name searches for it.
    pub(super) fn artist_found(&mut self, name: String, result: Result<Option<ArtistRef>, String>) {
        let browse = &mut self.state.browse;
        match browse.finding.take() {
            Some((wanted, from)) if wanted == name => {
                if *browse.page() != from {
                    return;
                }
            }
            other => {
                browse.finding = other;
                return;
            }
        }
        match result {
            Ok(Some(artist)) => self.apply(BrowseAction::OpenArtist(artist)),
            Ok(None) => self.apply(BrowseAction::Search(name)),
            Err(error) => self.state.error = Some(error),
        }
    }

    fn add_album(&mut self, album: String, at: Option<usize>) {
        let target = self.state.browse.target;
        match self.state.browse.albums.get(&album) {
            Some(Loadable::Ready(tracks)) => {
                let tracks = self.added_from(&album, tracks.clone());
                self.insert_tracks(target, at, tracks);
            }
            _ => {
                self.pending_adds.push((album.clone(), target, at));
                self.state.notice = Some("Reading the songs…".into());
                self.read_album(album);
            }
        }
    }

    /// Adds the batches of albums whose songs are all read now (those that
    /// couldn't be, left out), each in its order.
    fn add_batches_read(&mut self) {
        let albums = &self.state.browse.albums;
        let (read, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_batches)
            .into_iter()
            .partition(|(batch, _)| {
                batch
                    .iter()
                    .all(|album| !matches!(albums.get(album), None | Some(Loadable::Loading)))
            });
        self.pending_batches = waiting;
        for (batch, list) in read {
            let mut tracks = Vec::new();
            let mut unread = 0;
            for album in batch {
                match self.state.browse.albums.get(&album) {
                    Some(Loadable::Ready(songs)) => {
                        tracks.extend(self.added_from(&album, songs.clone()));
                    }
                    _ => unread += 1,
                }
            }
            if !tracks.is_empty() {
                self.insert_tracks(list, None, tracks);
            }
            if unread > 0 {
                self.state.error = Some(match unread {
                    1 => "One of the releases couldn't be read.".into(),
                    n => format!("{n} of the releases couldn't be read."),
                });
            }
        }
        if !self.pending_batches.is_empty() {
            self.state.notice = Some("Reading the songs…".into());
        }
    }

    /// An album's or a Spotify playlist's songs, as added from it.
    fn added_from(&self, uri: &str, tracks: Vec<TrackRef>) -> Vec<TrackRef> {
        let name = match self.state.browse.any_playlist(uri) {
            Some(playlist) => playlist.name.clone(),
            None => match tracks.first() {
                Some(track) if track.album.uri == uri => track.album.name.clone(),
                _ => return tracks,
            },
        };
        let source = Source {
            uri: uri.to_string(),
            name,
        };
        from_source(tracks, &source)
    }

    /// Reads an album's songs unless they are read or being read.
    /// With the find open on an artist's page, its tab's releases' songs
    /// are read, for the find to look through.
    fn read_for_find(&mut self) {
        let browse = &self.state.browse;
        let Page::Artist(uri) = browse.page() else {
            return;
        };
        let Some(Loadable::Ready(discography)) = browse.artists.get(uri) else {
            return;
        };
        // Popular songs are found among themselves.
        if browse.find.is_none() || browse.popular {
            return;
        }
        let albums: Vec<String> = discography
            .releases
            .iter()
            .filter(|release| browse.tab.includes(release.group))
            .map(|release| release.uri.clone())
            .collect();
        for album in albums {
            self.read_album(album);
        }
    }

    pub(super) fn read_album(&mut self, album: String) {
        if matches!(
            self.state.browse.albums.get(&album),
            Some(Loadable::Ready(_) | Loadable::Loading)
        ) {
            return;
        }
        self.state
            .browse
            .albums
            .insert(album.clone(), Loadable::Loading);
        self.send(Command::Album(album));
    }
}
