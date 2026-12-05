//! What the interface asks for. Views only emit these; `App` applies them
//! after the frame is drawn: the core's through the controller, the
//! desktop's own itself.

pub use spotless_core::action::{
    Action, BrowseAction, LastFmAction, ListenBrainzAction, LovedAction, PlaybackAction,
    PlaylistsAction, SettingsAction, SpotifyListsAction, SpotifyTabAction, SyncAction, ViewAction,
};

/// What only the desktop does, beside the core's [`Action`]s.
#[derive(Clone, Debug, PartialEq)]
pub enum Desktop {
    /// Quits, even with the tray keeping the window.
    Quit,
    /// The tray icon on or off.
    SetTray(bool),
    /// Draws with this built-in skin (None: Spotless Classic).
    SetSkin(Option<String>),
    /// Colours the lists and the display like this monitor.
    SetPhosphor(crate::ui::theme::Phosphor),
    /// Looking for updates once a day on or off.
    SetUpdates(bool),
    /// The window announcing a newer release on or off.
    SetUpdateNotices(bool),
    /// Not to be told of this release again, by its version.
    SkipUpdate(String),
    /// Looks for an update now.
    CheckForUpdate,
    /// Installs the update found.
    Update,
    /// Quits and starts the update installed.
    Restart,
    /// Copies the Spotify links of these songs, albums, artists or
    /// playlists, one a line, as the Spotify app's Share does.
    CopyLinks(Vec<String>),
    /// Fetches a cover the catalog wants to show, unless it has it.
    LoadCover(String),
    /// Asks which Spotify playlist to copy these songs to, or with `new`
    /// only the name of a new one; `name` (their tab's) is the name
    /// offered.
    PickSpotifyPlaylist {
        tracks: Vec<spotless_core::model::TrackRef>,
        name: String,
        new: bool,
    },
}

/// An action of either kind.
#[derive(Clone, Debug, PartialEq)]
pub enum AnyAction {
    Core(Action),
    Desktop(Desktop),
}

impl From<Action> for AnyAction {
    fn from(action: Action) -> Self {
        Self::Core(action)
    }
}

impl From<SettingsAction> for AnyAction {
    fn from(action: SettingsAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<LastFmAction> for AnyAction {
    fn from(action: LastFmAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<ListenBrainzAction> for AnyAction {
    fn from(action: ListenBrainzAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<LovedAction> for AnyAction {
    fn from(action: LovedAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<PlaybackAction> for AnyAction {
    fn from(action: PlaybackAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<PlaylistsAction> for AnyAction {
    fn from(action: PlaylistsAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<SyncAction> for AnyAction {
    fn from(action: SyncAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<ViewAction> for AnyAction {
    fn from(action: ViewAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<BrowseAction> for AnyAction {
    fn from(action: BrowseAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<SpotifyListsAction> for AnyAction {
    fn from(action: SpotifyListsAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<SpotifyTabAction> for AnyAction {
    fn from(action: SpotifyTabAction) -> Self {
        Self::Core(action.into())
    }
}

impl From<Desktop> for AnyAction {
    fn from(action: Desktop) -> Self {
        Self::Desktop(action)
    }
}

/// The actions the views emitted, in order.
#[derive(Debug, Default)]
pub struct Actions(Vec<AnyAction>);

impl Actions {
    pub fn push(&mut self, action: impl Into<AnyAction>) {
        self.0.push(action.into());
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The core's actions among them.
    pub fn core(&self) -> impl Iterator<Item = &Action> {
        self.0.iter().filter_map(|action| match action {
            AnyAction::Core(action) => Some(action),
            AnyAction::Desktop(_) => None,
        })
    }
}

impl IntoIterator for Actions {
    type Item = AnyAction;
    type IntoIter = std::vec::IntoIter<AnyAction>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
