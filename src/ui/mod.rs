//! The window: title bar, player strip, separator, body, status bar.
//!
//! Views read a [`View`] and push [`Action`]s; they never change state.

mod browse_view;
pub mod deck;
mod dialog;
mod equaliser_view;
mod keys;
mod player_strip;
mod playlist_view;
mod scrollbar;
mod settings_view;
pub mod skin_paint;
mod skinned_strip;
mod spotify_picker;
mod spotify_view;
pub mod theme;
mod update_view;
pub mod widgets;

use std::collections::HashMap;

use egui::{Align2, FontId, Rect, RichText, Ui, UiBuilder, ViewportCommand, vec2};

use crate::action::{
    Action, Actions, BrowseAction, PlaylistsAction, SettingsAction, SpotifyListsAction,
};
use crate::skin::format::State;
pub use browse_view::Cover;
pub use spotify_picker::Picker;
use spotless_core::browse::{Browse, Loadable};
use spotless_core::model::{EntryId, Library, Playlist, PlaylistId};
use spotless_core::playback::Output;
use spotless_core::playback::PlayerSnapshot;
use spotless_core::session::{SearchState, SessionState};
use spotless_core::settings::Settings;
use spotless_core::settings::Storage;
use spotless_core::spotify::SpotifyQueue;
use theme::Palette;
use widgets::{KeyTag, text_button};

/// Everything the views read.
pub struct View<'a> {
    pub palette: Palette,
    pub session: &'a SessionState,
    pub player: &'a PlayerSnapshot,
    /// The last error to show in the status bar.
    pub error: Option<&'a str>,
    /// News for the status bar, shown when there is no error.
    pub notice: Option<&'a str>,
    /// UNDO can put back a playlist's order.
    pub can_undo_reorder: bool,
    /// The playlist in the editor.
    pub playlist: &'a Playlist,
    /// What's left to play of it from its place, once some has played.
    pub left_ms: Option<u64>,
    pub shuffle: bool,
    pub repeat: bool,
    /// Playback stops once the playing song ends (Ctrl-click on Stop).
    pub stop_after: bool,
    pub library: &'a Library,
    /// How each playlist on Spotify stands.
    pub sync: &'a HashMap<PlaylistId, spotless_core::SyncStatus>,
    /// The tabs in order, the Spotify tab's included while it shows.
    pub tabs: &'a [PlaylistId],
    /// The playlist the player's song is from, loaded or not.
    pub playing_list: Option<PlaylistId>,
    /// The account's queue, while Spotless is in Spotify Connect.
    pub spotify: Option<&'a SpotifyQueue>,
    /// The queue as a playlist.
    pub spotify_list: &'a Playlist,
    pub browse: &'a Browse,
    /// The album covers fetched or being fetched, by image URL.
    pub covers: &'a HashMap<String, Cover>,
    pub search: &'a SearchState,
    pub lastfm: &'a spotless_core::lastfm::LastFmState,
    pub listenbrainz: &'a spotless_core::listenbrainz::ListenBrainzState,
    /// The SCROBBLED lamp.
    pub scrobble: &'a spotless_core::scrobbling::Lamp,
    /// The songs loved on ListenBrainz, for their hearts.
    pub loved: &'a spotless_core::listenbrainz::Loved,
    /// The personal app search signs in with.
    pub web_client_id: Option<&'a str>,
    pub settings: &'a Settings,
    /// The settings only the desktop has.
    pub desktop: &'a crate::settings::DesktopSettings,
    /// What the music playing sounds like, for the deck.
    pub analyser: &'a spotless_core::playback::Analyser,
    /// What the caches hold, once measured.
    pub storage: Option<Storage>,
    /// The audio outputs, once listed; None when they can't be.
    pub outputs: &'a Loadable<Option<Vec<Output>>>,
    /// A panel shows the tray icon.
    pub tray_shown: bool,
    /// The skin's pieces, when it has any.
    pub art: Option<&'a skin_paint::SkinPaint>,
    /// What the chosen skin lacks, said in Settings.
    pub skin_note: Option<&'a str>,
    /// Why the chosen skin couldn't be read.
    pub skin_error: Option<&'a str>,
    /// Where updating Spotless stands.
    pub update: &'a crate::update::Status,
}

impl View<'_> {
    /// A playlist by ID, the Spotify tab's included.
    pub fn list(&self, id: PlaylistId) -> Option<&Playlist> {
        if id == PlaylistId::SPOTIFY {
            self.spotify.map(|_| self.spotify_list)
        } else {
            self.library.get(id)
        }
    }
}

/// Values the views edit in place: text fields and sliders.
#[derive(Default)]
pub struct Inputs {
    pub volume: u8,
    /// The seek slider's position while it is being dragged, in seconds.
    pub seeking: Option<f32>,
    pub selection: playlist_view::Selection,
    /// The catalog's search field.
    pub query: String,
    /// The Spotify Code whose link the search field was last given.
    pub code_shown: Option<spotless_core::browse::OpenedCode>,
    /// What the search field held when a Spotify Code started being read
    /// (it's emptied meanwhile), put back if no page opens.
    pub query_before_code: Option<String>,
    /// Put the keyboard in the search field next frame.
    pub focus_search: bool,
    /// The tab being renamed, and the name typed so far.
    pub renaming: Option<(PlaylistId, String)>,
    /// How far the tabs are scrolled, when they don't all fit.
    pub tab_scroll: playlist_view::TabScroll,
    /// The playlist waiting for Close to be confirmed.
    pub closing: Option<PlaylistId>,
    /// The tab waiting for Remove from Spotify to be confirmed.
    pub untying: Option<PlaylistId>,
    /// Songs waiting for the Spotify playlist they are copied to.
    pub spotify_pick: Option<spotify_picker::Picker>,
    /// The volume to go back to after muting with M.
    pub unmuted: Option<u8>,
    /// A row to select once its playlist is the one shown (J).
    pub jump: Option<(PlaylistId, EntryId)>,
    /// The F1 list of keys is open.
    pub help: bool,
    /// When F1 went down, while it's held: the buttons show their keys.
    pub f1_since: Option<f64>,
    /// Tab presses this frame, minus Shift+Tab ones.
    pub tab: isize,
    /// Browse's areas and highlighted rows.
    pub nav: browse_view::Nav,
    /// The settings screen, while it is open.
    pub settings: Option<settings_view::Form>,
    /// The settings category shown last, to open on next time.
    pub settings_category: settings_view::Category,
    /// How the window was last sized for PL and EQ.
    pub fit: Fit,
    /// The name being typed to save the equaliser's bands as a preset.
    pub preset_name: Option<String>,
    /// The window announcing a newer release.
    pub update: update_view::Popup,
    /// The deck's reels, bars and needles as they move.
    pub deck: deck::Motion,
    /// Play or Pause pressed and not yet answered by the player.
    pub pressed: Option<player_strip::Pressed>,
}

/// The window's size for PL: while the player shows alone, the height
/// (and scale) it was fitted to, and the height to give back after.
#[derive(Default)]
pub struct Fit {
    collapsed: Option<(f32, f32)>,
    expanded: Option<f32>,
    /// Which of the deck and the equaliser showed when last drawn, and the
    /// height they took below the player.
    sections: Option<(Sections, f32)>,
    /// The smallest height last asked of the window while the playlists
    /// show, and the scale it was asked at.
    least: Option<(f32, f32)>,
}

impl Fit {
    /// The window's height, `height` points now, as it is with the
    /// playlists showing.
    pub fn with_playlists(&self, height: f32) -> f32 {
        match self.collapsed {
            Some(_) => self.expanded.unwrap_or(DEFAULT_HEIGHT),
            None => height,
        }
    }
}

const TITLE_HEIGHT: f32 = 20.0;
const TITLE: &str = "S P O T L E S S";
const EQUALISER: &str = "E Q U A L I Z E R";
const STATUS_HEIGHT: f32 = 30.0;
const GUTTER: f32 = 10.0;
/// The smallest the window can be made, while the playlists show with
/// neither the deck nor the equaliser.
pub const MIN_WINDOW: egui::Vec2 = vec2(560.0, 360.0);
/// The least height left to the playlists, Browse or the settings, as
/// MIN_WINDOW leaves them with the player alone above.
const MIN_BODY: f32 = 148.0;
/// The window's height for the playlists when none is known yet.
const DEFAULT_HEIGHT: f32 = 600.0;

/// A playlist's order before a sort or shuffle, or songs or a playlist just
/// removed on Spotify, can be put back: UNDO is in the status bar, and
/// Ctrl+Z does it. There's one UNDO, for whichever came last.
fn undo_shown(view: &View) -> bool {
    view.can_undo_reorder
        || view
            .browse
            .undo
            .as_ref()
            .is_some_and(|undo| view.error.is_none() && view.notice == Some(undo.notice()))
}

fn undo(view: &View, actions: &mut Actions) {
    if view.can_undo_reorder {
        actions.push(PlaylistsAction::UndoReorder);
    } else if undo_shown(view) {
        actions.push(SpotifyListsAction::UndoSpotifyRemoval);
    }
}

pub fn draw(ui: &mut Ui, view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    let palette = view.palette;
    let settings_open = inputs.settings.is_some();
    // A newer release is announced once no other question is open; it
    // takes the keys before anything else can.
    let announcing = inputs.closing.is_none()
        && inputs.untying.is_none()
        && inputs.renaming.is_none()
        && inputs.spotify_pick.is_none()
        && !inputs.help
        && update_view::shown(view, &inputs.update).is_some();
    if announcing {
        update_view::draw(ui, view, &mut inputs.update, actions);
    }
    keys::global(ui, view, inputs, actions);
    // A key for another screen (Ctrl+B, J, Ctrl+T…) leaves the settings.
    let elsewhere = actions.core().any(|action| {
        matches!(
            action,
            Action::Browse(BrowseAction::ToggleBrowse)
                | Action::Browse(BrowseAction::ShowBrowseTab(_))
                | Action::Playlists(PlaylistsAction::SelectPlaylist(_))
                | Action::Playlists(PlaylistsAction::NewPlaylist)
        )
    });
    if settings_open && (elsewhere || inputs.renaming.is_some() || inputs.focus_search) {
        close_settings(inputs);
    }
    keys::help(ui, view, inputs);
    spotify_picker::draw(ui, view, inputs, actions);
    let full = ui.max_rect();
    if ui.input(|i| !i.raw.hovered_files.is_empty()) {
        drop_hint(ui, view, full);
    }
    if !skin_paint::chrome(ui.painter(), "window", State::Normal, full) {
        ui.painter().rect_filled(full, 0.0, palette.frame);
        theme::bevel(ui.painter(), full, true, &palette);
    }

    let skinned = view.art.filter(|paint| paint.has("titlebar"));
    // A bar of stripes with a name: the window's title, and the separator
    // between the player and the screen below, as Winamp's playlist editor
    // had its own title bar under the main window.
    let bar = |ui: &Ui, top: f32, label: &str| match skinned {
        Some(paint) => {
            let unit = skinned_strip::unit(paint, full.width() - 2.0 * GUTTER);
            let height = paint
                .size("titlebar", unit)
                .map_or(TITLE_HEIGHT, |size| size.y);
            let rect =
                Rect::from_min_size(egui::pos2(full.left(), top), vec2(full.width(), height));
            skinned_strip::title_bar(ui, rect, view, paint, unit, label);
            rect
        }
        None => {
            let rect = Rect::from_min_size(
                egui::pos2(full.left(), top),
                vec2(full.width(), TITLE_HEIGHT),
            );
            title_bar(ui, rect, &palette, label);
            rect
        }
    };
    let title = bar(ui, full.top(), TITLE);

    let strip_top = title.bottom() + 4.0;
    let strip = Rect::from_min_max(
        egui::pos2(full.left() + GUTTER, strip_top),
        egui::pos2(full.right() - GUTTER, strip_top + player_strip::HEIGHT),
    );
    let deck_shown = view.settings.deck_shown;
    ui.scope_builder(UiBuilder::new().max_rect(strip), |ui| {
        player_strip::draw(ui, view, inputs, actions, !deck_shown);
    });
    let mut below = strip.bottom();
    if deck_shown {
        below = deck::draw(ui, strip, view, inputs, actions);
    }
    if view.settings.equaliser_shown {
        let title = bar(ui, below + 6.0, EQUALISER);
        let width = full.width() - 2.0 * GUTTER;
        let section = Rect::from_min_size(
            egui::pos2(full.left() + GUTTER, title.bottom()),
            vec2(width, equaliser_view::height(view, width)),
        );
        equaliser_view::draw(ui, section, view, inputs, actions);
        below = section.bottom();
    }
    let sections_height = below - strip.bottom();

    // With PL off the window is the player alone, unless Browse, the
    // settings, the keys or a question needs the room.
    let collapsed = !view.settings.playlists
        && !view.browse.open
        && inputs.settings.is_none()
        && !inputs.help
        && inputs.closing.is_none()
        && inputs.untying.is_none()
        && !announcing;
    let sections = Sections {
        equaliser: view.settings.equaliser_shown,
        deck: deck_shown.then_some(view.settings.deck_media),
    };
    fit_sections(ui, &mut inputs.fit, sections, sections_height, collapsed);
    let status_top = below + 6.0;
    let restored = fit_window(
        ui,
        full,
        &mut inputs.fit,
        collapsed.then(|| status_top + STATUS_HEIGHT - full.top()),
    );
    if collapsed {
        let status = Rect::from_min_size(
            egui::pos2(full.left(), status_top),
            vec2(full.width(), STATUS_HEIGHT),
        );
        status_bar(ui, status, view, inputs, actions);
        inputs.tab = 0;
        return;
    }
    let screen = if settings_open {
        "S E T T I N G S"
    } else if view.browse.open {
        "B R O W S E"
    } else {
        "P L A Y L I S T S"
    };
    let separator = bar(ui, below + 6.0, screen);

    let status = Rect::from_min_max(
        egui::pos2(full.left(), full.bottom() - STATUS_HEIGHT),
        full.max,
    );
    let body = Rect::from_min_max(
        egui::pos2(full.left() + GUTTER, separator.bottom() + 4.0),
        egui::pos2(full.right() - GUTTER, status.top() - 6.0),
    );
    // The deck and the equaliser raise the least height, so the status bar
    // never comes up over the playlists; the settings raise it further, to
    // fit their categories.
    let least_body = if inputs.settings.is_some() {
        settings_view::MIN_HEIGHT
    } else {
        MIN_BODY
    };
    fit_least(
        ui,
        full,
        &mut inputs.fit,
        body.top() + least_body + 6.0 + STATUS_HEIGHT - full.top(),
        restored,
    );
    if let Some(form) = &mut inputs.settings {
        if settings_view::draw(ui, body, view, form, &mut inputs.tab, actions) {
            close_settings(inputs);
        }
        status_bar(ui, status, view, inputs, actions);
        inputs.tab = 0;
        return;
    }
    if view.browse.open {
        browse_view::draw(ui, body, view, inputs, actions);
        status_bar(ui, status, view, inputs, actions);
        inputs.tab = 0;
        return;
    }
    theme::panel(ui.painter(), body, &palette);
    let padding = if sign_in_shown(view) { 16.0 } else { 8.0 };
    ui.scope_builder(UiBuilder::new().max_rect(body.shrink(padding)), |ui| {
        body_contents(ui, view, inputs, actions);
    });

    status_bar(ui, status, view, inputs, actions);
    // Tab only means something in Browse.
    inputs.tab = 0;
}

/// Fits the window to the player alone, `height` points of the window's
/// content `full`, and holds it there; with None, gives the playlists back
/// the height the window had before, and returns it.
fn fit_window(ui: &Ui, full: Rect, fit: &mut Fit, height: Option<f32>) -> Option<f32> {
    let ctx = ui.ctx();
    let screen = ctx.content_rect();
    let send = |command| ctx.send_viewport_cmd(command);
    match height {
        Some(height) => {
            let height = height + screen.height() - full.height();
            let wanted = (height, ctx.pixels_per_point());
            if fit.collapsed == Some(wanted) {
                return None;
            }
            if fit.collapsed.is_none() {
                fit.expanded = Some(screen.height());
            }
            fit.collapsed = Some(wanted);
            fit.least = None;
            send(ViewportCommand::MinInnerSize(vec2(MIN_WINDOW.x, height)));
            // A point of play: with the least and most height the same, the
            // window manager takes the window as not resizable and redraws
            // its frame, moving the whole window for a moment.
            send(ViewportCommand::MaxInnerSize(vec2(16384.0, height + 1.0)));
            send(ViewportCommand::InnerSize(vec2(screen.width(), height)));
            None
        }
        None => {
            fit.collapsed.take()?;
            let height = fit.expanded.unwrap_or(DEFAULT_HEIGHT);
            send(ViewportCommand::MaxInnerSize(egui::Vec2::INFINITY));
            send(ViewportCommand::InnerSize(vec2(screen.width(), height)));
            Some(height)
        }
    }
}

/// Keeps the window at least `height` points of its content `full` tall
/// (and MIN_WINDOW), while the playlists show; a shorter one grows.
/// `restored` is the height fit_window just gave back, which the window
/// doesn't have yet this frame.
fn fit_least(ui: &Ui, full: Rect, fit: &mut Fit, height: f32, restored: Option<f32>) {
    let ctx = ui.ctx();
    let screen = ctx.content_rect();
    let current = restored.unwrap_or(screen.height());
    let height = height.max(MIN_WINDOW.y) + screen.height() - full.height();
    let wanted = (height, ctx.pixels_per_point());
    if fit.least == Some(wanted) {
        return;
    }
    fit.least = Some(wanted);
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(MIN_WINDOW.x, height)));
    if current < height {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(screen.width(), height)));
    }
}

/// What shows below the player's top rows.
#[derive(Clone, Copy, PartialEq)]
struct Sections {
    equaliser: bool,
    /// The deck, and what it plays on.
    deck: Option<spotless_core::settings::DeckMedia>,
}

/// Grows or shrinks the window by the change in height when EQ or VIS
/// shows or hides a section, or the deck switches device (`extent`, what
/// they take below the strip), so the playlists keep theirs. While the
/// player shows alone, the height to give back changes instead.
fn fit_sections(ui: &Ui, fit: &mut Fit, sections: Sections, extent: f32, collapsed: bool) {
    // The first frame's window is as it was left, the sections included.
    let Some((before_sections, before)) = fit.sections.replace((sections, extent)) else {
        return;
    };
    // Their height also follows a skin's scale; only EQ, VIS and the
    // deck's device move the window.
    if sections == before_sections {
        return;
    }
    let change = extent - before;
    if collapsed {
        if let Some(height) = &mut fit.expanded {
            *height += change;
        }
        return;
    }
    let screen = ui.ctx().content_rect();
    ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(vec2(
        screen.width(),
        screen.height() + change,
    )));
}

fn title_bar(ui: &Ui, rect: Rect, palette: &Palette, label: &str) {
    let painter = ui.painter();
    let font = FontId::monospace(10.0);
    let text_width = painter
        .layout_no_wrap(label.into(), font.clone(), palette.chrome)
        .size()
        .x;
    let groove = |left: f32, right: f32| {
        Rect::from_min_max(
            egui::pos2(left, rect.center().y - 3.5),
            egui::pos2(right, rect.center().y + 3.5),
        )
    };
    let gap = text_width / 2.0 + 10.0;
    theme::stripes(
        painter,
        groove(rect.left() + 8.0, rect.center().x - gap),
        palette,
    );
    theme::stripes(
        painter,
        groove(rect.center().x + gap, rect.right() - 8.0),
        palette,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        palette.chrome,
    );
}

/// No one is signed in to Spotify (connecting is still signed in): its
/// songs don't play.
pub(super) fn signed_out(view: &View) -> bool {
    matches!(
        view.session,
        SessionState::SignedOut
            | SessionState::SigningIn
            | SessionState::Failed(_)
            | SessionState::Outdated
    )
}

/// Signed out with no songs anywhere, as at the first start, the playlists
/// show how to sign in, or to play from a MEGA folder.
fn sign_in_shown(view: &View) -> bool {
    signed_out(view) && view.library.playlists().iter().all(|list| list.is_empty())
}

fn body_contents(ui: &mut Ui, view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    if !sign_in_shown(view) {
        return playlist_view::draw(ui, view, inputs, actions);
    }
    let palette = view.palette;
    let heading = |text: &str| RichText::new(text).size(15.0).color(palette.current);
    let dim = |text: &str| RichText::new(text).color(palette.dim);
    ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
    match view.session {
        SessionState::SigningIn => {
            ui.label(heading("Waiting for your browser"));
            ui.label(dim(
                "Approve Spotless in the Spotify page that opened, then come back here.",
            ));
            // The page may have been closed: a new one takes its place.
            if text_button(ui, &palette, "OPEN THE PAGE AGAIN", false, true).clicked() {
                actions.push(SettingsAction::SignIn);
            }
        }
        SessionState::Failed(message) => {
            ui.label(heading("Couldn't connect"));
            ui.label(RichText::new(message).color(palette.list_fg));
            if text_button(ui, &palette, "SIGN IN AGAIN", false, true).clicked() {
                actions.push(SettingsAction::SignIn);
            }
        }
        SessionState::Outdated => {
            ui.label(heading("Update Spotless"));
            ui.label(
                RichText::new(
                    "Your playlists were saved by a newer Spotless. Update this one to open \
                     them: until then it leaves them as they are.",
                )
                .color(palette.list_fg),
            );
            return;
        }
        _ => {
            ui.label(heading("Sign in to play"));
            ui.label(dim("Spotless plays through your Spotify Premium account. \
                 Your browser opens for Spotify's approval."));
            if text_button(ui, &palette, "SIGN IN WITH SPOTIFY", false, true).clicked() {
                actions.push(SettingsAction::SignIn);
            }
        }
    }
    ui.label(dim(
        "Or paste a MEGA folder's link (Ctrl+V) to play from it, with no account.",
    ));
}

fn status_bar(ui: &mut Ui, rect: Rect, view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    let palette = view.palette;
    let painter = ui.painter();
    if !skin_paint::chrome(painter, "statusbar", State::Normal, rect) {
        painter.line_segment(
            [
                rect.left_top() + vec2(1.0, 0.0),
                rect.right_top() - vec2(1.0, 0.0),
            ],
            egui::Stroke::new(1.0, palette.lo),
        );
    }
    let (text, color) = match view.error {
        Some(error) => (error.to_string(), palette.current),
        None if view.notice.is_some() => (view.notice.unwrap_or_default().to_string(), palette.dim),
        None => (
            match view.session {
                SessionState::Ready { user } => format!("Signed in as {user}"),
                SessionState::Connecting => "Connecting…".into(),
                SessionState::SigningIn => "Waiting for Spotify's approval in your browser".into(),
                SessionState::Failed(message) => format!("Couldn't connect: {message}"),
                SessionState::SignedOut => "Not signed in to Spotify".into(),
                SessionState::Outdated => "Your playlists need a newer Spotless".into(),
            },
            palette.dim,
        ),
    };
    let inner = rect.shrink2(vec2(GUTTER, 0.0));
    // Buttons from the right: SETTINGS, then KEYS, then UNDO after a
    // removal.
    let mut right = inner.right();
    let mut button = |ui: &mut Ui, label: &str, tip: &str, key: &str| {
        let width = widgets::small_button_width(ui, label);
        let at = Rect::from_center_size(
            egui::pos2(right - width / 2.0, inner.center().y),
            vec2(width, widgets::SMALL_HEIGHT),
        );
        right -= width + 6.0;
        let mut child = ui.new_child(UiBuilder::new().max_rect(at));
        let response = widgets::small_button(&mut child, &palette, label, false).key_tag(key);
        if tip.is_empty() {
            response.clicked()
        } else {
            response.on_hover_text(keys::shown(tip)).clicked()
        }
    };
    if button(ui, "F10 · SETTINGS", "", "F10") {
        toggle_settings(view, inputs, actions);
    }
    if button(ui, "F1 · KEYS", "", "F1 tap") {
        inputs.help = true;
    }
    if undo_shown(view) && button(ui, "UNDO", "Puts it back as it was (Ctrl+Z)", "Ctrl+Z") {
        undo(view, actions);
    }
    // Signed out with the playlists showing, signing in is here.
    let sign_in = match view.session {
        SessionState::SignedOut => Some("SIGN IN"),
        SessionState::SigningIn => Some("OPEN THE PAGE AGAIN"),
        SessionState::Failed(_) => Some("SIGN IN AGAIN"),
        SessionState::Ready { .. } | SessionState::Connecting | SessionState::Outdated => None,
    };
    if let Some(label) = sign_in.filter(|_| !sign_in_shown(view))
        && button(
            ui,
            label,
            "Signs in to Spotify: your browser opens for its approval",
            "",
        )
    {
        actions.push(SettingsAction::SignIn);
    }
    if let Some(label) = update_view::status_label(view)
        && button(ui, &label, "", "")
    {
        show_settings(view, inputs, actions, settings_view::Category::About);
    }
    ui.painter()
        .with_clip_rect(inner.with_max_x(right - 10.0))
        .text(
            inner.left_center(),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(12.0),
            color,
        );
}

/// Shows the settings in place of the playlists or Browse.
pub(super) fn open_settings(view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    inputs.settings = Some(settings_view::open(view, inputs.settings_category));
    actions.push(BrowseAction::CloseBrowse);
    actions.push(SettingsAction::MeasureStorage);
    actions.push(SettingsAction::ListOutputs);
}

/// Shows the settings at `category`, whether they are open or not.
fn show_settings(
    view: &View,
    inputs: &mut Inputs,
    actions: &mut Actions,
    category: settings_view::Category,
) {
    close_settings(inputs);
    inputs.settings_category = category;
    open_settings(view, inputs, actions);
}

/// Leaves the settings, remembering the category shown.
fn close_settings(inputs: &mut Inputs) {
    if let Some(form) = inputs.settings.take() {
        inputs.settings_category = form.category();
    }
}

/// F10 and the SETTINGS button: open, or close when open.
pub(super) fn toggle_settings(view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    if inputs.settings.is_some() {
        close_settings(inputs);
    } else {
        open_settings(view, inputs, actions);
    }
}

/// While a file is dragged over the window: what dropping it does.
fn drop_hint(ui: &Ui, view: &View, full: Rect) {
    let palette = view.palette;
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-code"));
    let painter = ui.ctx().layer_painter(layer);
    painter.rect_filled(full, 0.0, palette.frame.gamma_multiply(0.9));
    let inner = full.shrink(24.0);
    painter.rect_stroke(
        inner,
        0.0,
        egui::Stroke::new(2.0, palette.current),
        egui::StrokeKind::Inside,
    );
    painter.text(
        inner.center(),
        egui::Align2::CENTER_CENTER,
        "DROP A SPOTIFY CODE TO OPEN IT",
        egui::FontId::monospace(16.0),
        palette.current,
    );
}
