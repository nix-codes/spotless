//! The settings screen, laid out like Winamp's Preferences: the categories
//! on the left, the chosen one's options on the right.
//!
//! Opens with F10 (or Ctrl+,) or SETTINGS in the status bar, in place of the
//! body. Up/Down move through the categories, or through the options once
//! Enter or Tab went into them; Tab and Shift+Tab go on through the options
//! and back to the categories. Enter uses the framed option, Esc goes back.

use crate::ui::keys;
use egui::{
    Align, Align2, FontId, Id, Key, Layout, Rect, Response, RichText, Sense, Stroke, TextEdit, Ui,
    UiBuilder, pos2, vec2,
};

use super::skin_paint;
use super::theme::{self, Palette, Phosphor};
use super::update_view::{release, update_button};
use super::widgets::{field, small_action, small_button, text_button};
use super::{View, scrollbar};
use crate::action::{
    Actions, BrowseAction, Desktop, LastFmAction, ListenBrainzAction, SettingsAction,
    SpotifyTabAction,
};
use crate::skin;
use crate::tray;
use crate::update::{self, Status};
use spotless_core::browse::Loadable;
use spotless_core::lastfm::LastFmStatus;
use spotless_core::lastfm::is_key;
use spotless_core::listenbrainz::{ListenBrainzStatus, is_token};
use spotless_core::session::{SearchState, SessionState};
use spotless_core::settings::Store;
use spotless_core::settings::{AUDIO_CACHE_SIZES, SPOTIFY_TAB};
use spotless_core::spotify::REDIRECT_URI;

const DASHBOARD: &str = "https://developer.spotify.com/dashboard";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const LASTFM_CREATE: &str = "https://www.last.fm/api/account/create";
const LISTENBRAINZ_SETTINGS: &str = "https://listenbrainz.org/settings/";
const FIELD_ID: &str = "settings-client-id";
const KEY_FIELD_ID: &str = "settings-lastfm-key";
const SECRET_FIELD_ID: &str = "settings-lastfm-secret";
const TOKEN_FIELD_ID: &str = "settings-listenbrainz-token";
/// The interface sizes − and + step through.
const ZOOMS: [f32; 9] = [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5];

const LIST_WIDTH: f32 = 150.0;
const LIST_ROW: f32 = 26.0;
const LABEL_WIDTH: f32 = 150.0;
const ROW_GAP: f32 = 14.0;
const PAD: f32 = 10.0;
/// The header's height, and the gap below it.
const HEADER: f32 = 30.0;
const HEADER_GAP: f32 = 6.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Account,
    Scrobbling,
    Playback,
    Display,
    Window,
    Storage,
    About,
}

/// Window holds only the tray's switch, so it's left out where Spotless
/// has no tray (macOS).
const CATEGORIES: &[(Category, &str)] = if tray::EXISTS {
    &[
        (Category::Account, "Account"),
        (Category::Scrobbling, "Scrobbling"),
        (Category::Playback, "Playback"),
        (Category::Display, "Display"),
        (Category::Window, "Window"),
        (Category::Storage, "Storage"),
        (Category::About, "About"),
    ]
} else {
    &[
        (Category::Account, "Account"),
        (Category::Scrobbling, "Scrobbling"),
        (Category::Playback, "Playback"),
        (Category::Display, "Display"),
        (Category::Storage, "Storage"),
        (Category::About, "About"),
    ]
};

/// The screen's state while it is open.
pub struct Form {
    category: Category,
    /// The keyboard is in the options, not the categories.
    in_options: bool,
    /// The option the keyboard is on, framed.
    item: Option<Item>,
    /// The keyboard was used last: the frames show.
    keyboard: bool,
    /// The keyboard just moved: scroll the framed option into view.
    reveal: bool,
    client_id: String,
    lastfm_key: String,
    lastfm_secret: String,
    listenbrainz_token: String,
    /// The text field to put the keyboard in next frame.
    focus_field: Option<Item>,
    copied: bool,
}

impl Form {
    pub fn category(&self) -> Category {
        self.category
    }
}

/// The options, in the order the keyboard goes through them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    SignOut,
    ClientId,
    /// CONNECT, or DISCONNECT once connected.
    SearchConnect,
    Link,
    Copy,
    LastFmKey,
    LastFmSecret,
    /// CONNECT, or DISCONNECT once connected.
    LastFmConnect,
    LastFmLink,
    ListenBrainzToken,
    /// CONNECT, or DISCONNECT once connected.
    ListenBrainzConnect,
    ListenBrainzLink,
    Levelling,
    SpotifyTab,
    /// One of the outputs listed, 0 being the system's default.
    Output(usize),
    ReleaseOutput,
    Smaller,
    Larger,
    Covers,
    /// One of the skins listed, 0 being Spotless Classic.
    Skin(usize),
    /// One of the phosphors, in their order.
    Phosphor(usize),
    Tray,
    /// Looking for updates once a day.
    Updates,
    /// The bar announcing a newer release.
    Notices,
    /// CHECK NOW, UPDATE, TRY AGAIN or RESTART, as updating stands.
    UpdateNow,
    /// The update's release notes.
    ReleaseNotes,
    AudioCache,
    CacheDown,
    CacheUp,
    ClearAudio,
    ClearCovers,
    Source,
}

pub fn open(view: &View, category: Category) -> Form {
    Form {
        category,
        in_options: false,
        item: None,
        keyboard: false,
        reveal: false,
        client_id: view.web_client_id.unwrap_or_default().to_string(),
        lastfm_key: view.lastfm.api_key.clone(),
        lastfm_secret: view.lastfm.secret.clone(),
        listenbrainz_token: view.listenbrainz.token.clone(),
        focus_field: None,
        copied: false,
    }
}

/// The least height the screen needs: the header and every category.
pub const MIN_HEIGHT: f32 = HEADER + HEADER_GAP + LIST_ROW * CATEGORIES.len() as f32 + 12.0;

/// Draws the screen in `rect`. True when it should close.
pub fn draw(
    ui: &mut Ui,
    rect: Rect,
    view: &View,
    form: &mut Form,
    tab: &mut isize,
    actions: &mut Actions,
) -> bool {
    let palette = view.palette;
    let outputs = output_rows(view);
    let items = items(form.category, view, outputs.len());
    let typing = ui.ctx().text_edit_focused();
    if ui.input(|i| i.pointer.any_pressed()) {
        form.keyboard = false;
    }
    if *tab != 0 {
        step_tab(ui, form, &items, *tab);
        *tab = 0;
    }
    let (up, down, enter, escape) = ui.input(|i| {
        let plain = i.modifiers.is_none();
        (
            plain && i.key_pressed(Key::ArrowUp),
            plain && i.key_pressed(Key::ArrowDown),
            plain && i.key_pressed(Key::Enter),
            plain && i.key_pressed(Key::Escape),
        )
    });
    if !typing && (up || down) {
        form.keyboard = true;
        form.reveal = true;
        if form.in_options {
            let at = form
                .item
                .and_then(|item| items.iter().position(|&i| i == item));
            let to = match at {
                Some(at) if up => at.saturating_sub(1),
                Some(at) => (at + 1).min(items.len().saturating_sub(1)),
                None => 0,
            };
            form.item = items.get(to).copied();
        } else {
            let at = CATEGORIES
                .iter()
                .position(|(c, _)| *c == form.category)
                .unwrap_or(0);
            let to = if up {
                at.saturating_sub(1)
            } else {
                (at + 1).min(CATEGORIES.len() - 1)
            };
            form.category = CATEGORIES[to].0;
        }
    }
    // Enter on a category goes into its options; on an option, uses it.
    let mut activated = None;
    if !typing && enter {
        form.keyboard = true;
        if form.in_options {
            activated = form.item;
        } else if let Some(&first) = items.first() {
            enter_option(ui, form, first);
        }
    }
    let pressed = |item: Item| activated == Some(item);
    let mut close = !typing && escape;

    // The header, the categories and the panel.
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER));
    let body = Rect::from_min_max(pos2(rect.left(), header.bottom() + HEADER_GAP), rect.max);
    let list = Rect::from_min_size(body.min, vec2(LIST_WIDTH, body.height()));
    let panel = Rect::from_min_max(pos2(list.right() + PAD, body.top()), body.max);
    ui.scope_builder(UiBuilder::new().max_rect(header), |ui| {
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("Settings").size(15.0).color(palette.current));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_button(ui, &palette, "ESC · BACK", false, true).clicked() {
                    close = true;
                }
            });
        });
    });
    categories(ui, list, &palette, form);
    theme::panel(ui.painter(), panel, &palette);
    if form.keyboard && !form.in_options {
        theme::focus_ring(ui.painter(), list, &palette);
    }
    let title = CATEGORIES
        .iter()
        .find(|(c, _)| *c == form.category)
        .map_or("", |(_, name)| name)
        .to_uppercase();
    let title_at = pos2(panel.left() + 14.0, panel.top() + 16.0);
    ui.painter().text(
        title_at,
        Align2::LEFT_CENTER,
        title,
        FontId::monospace(10.0),
        palette.dim,
    );
    ui.painter().hline(
        panel.left() + 12.0..=panel.right() - 12.0,
        panel.top() + 28.0,
        Stroke::new(1.0, palette.lo),
    );
    let content = Rect::from_min_max(
        pos2(panel.left() + 14.0, panel.top() + 40.0),
        pos2(panel.right() - 8.0, panel.bottom() - 8.0),
    );
    ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
        let id = Id::new("settings-scrollbar");
        scrollbar::show(ui, view, id, egui::ScrollArea::vertical(), |area, ui| {
            area.show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                let mut c = Controls {
                    view,
                    palette: &palette,
                    form,
                    pressed: &pressed,
                    actions,
                    close: &mut close,
                };
                match c.form.category {
                    Category::Account => {
                        c.account(ui);
                        c.search(ui);
                    }
                    Category::Scrobbling => {
                        c.lastfm(ui);
                        c.listenbrainz(ui);
                    }
                    Category::Playback => c.playback(ui, &outputs),
                    Category::Display => c.display(ui),
                    Category::Window => c.window(ui),
                    Category::Storage => c.storage(ui),
                    Category::About => c.about(ui),
                }
            })
        });
    });
    form.reveal = false;
    close
}

/// The category list, the chosen one lit with a bar at its left.
fn categories(ui: &mut Ui, rect: Rect, palette: &Palette, form: &mut Form) {
    theme::panel(ui.painter(), rect, palette);
    let mut top = rect.top() + 6.0;
    for &(category, name) in CATEGORIES {
        let row = Rect::from_min_size(
            pos2(rect.left() + 3.0, top),
            vec2(rect.width() - 6.0, LIST_ROW),
        );
        top += LIST_ROW;
        let response = ui.interact(row, Id::new(("settings-category", name)), Sense::click());
        let chosen = form.category == category;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, name)
        });
        if chosen {
            ui.painter().rect_filled(row, 0.0, palette.selected_bg);
            ui.painter().rect_filled(
                Rect::from_min_size(row.min, vec2(3.0, row.height())),
                0.0,
                palette.accent,
            );
        } else if response.hovered() {
            ui.painter()
                .rect_filled(row, 0.0, palette.hi.gamma_multiply(0.35));
        }
        ui.painter().text(
            pos2(row.left() + 12.0, row.center().y),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(13.0),
            if chosen {
                palette.current
            } else {
                palette.chrome
            },
        );
        if response.clicked() {
            form.category = category;
            form.in_options = false;
            form.item = None;
        }
    }
}

/// The options of each category, in the order Tab and the arrows take.
fn items(category: Category, view: &View, outputs: usize) -> Vec<Item> {
    match category {
        Category::Account => {
            let signed_in = matches!(view.session, SessionState::Ready { .. });
            signed_in
                .then_some(Item::SignOut)
                .into_iter()
                .chain([Item::ClientId, Item::SearchConnect, Item::Link, Item::Copy])
                .collect()
        }
        Category::Scrobbling => vec![
            Item::LastFmKey,
            Item::LastFmSecret,
            Item::LastFmConnect,
            Item::LastFmLink,
            Item::ListenBrainzToken,
            Item::ListenBrainzConnect,
            Item::ListenBrainzLink,
        ],
        Category::Playback => [Item::Levelling]
            .into_iter()
            .chain(SPOTIFY_TAB.then_some(Item::SpotifyTab))
            .chain((0..outputs).map(Item::Output))
            .chain([Item::ReleaseOutput])
            .collect(),
        Category::Display => [Item::Smaller, Item::Larger, Item::Covers]
            .into_iter()
            .chain((0..skin_rows().len()).map(Item::Skin))
            .chain((0..Phosphor::ALL.len()).map(Item::Phosphor))
            .collect(),
        Category::Window => vec![Item::Tray],
        Category::Storage => vec![
            Item::AudioCache,
            Item::CacheDown,
            Item::CacheUp,
            Item::ClearAudio,
            Item::ClearCovers,
        ],
        Category::About if !update::ENABLED => vec![Item::Source],
        Category::About => [Item::Updates, Item::Notices]
            .into_iter()
            .chain(update_button(view.update).map(|_| Item::UpdateNow))
            .chain(release(view.update).map(|_| Item::ReleaseNotes))
            .chain([Item::Source])
            .collect(),
    }
}

/// Tab and Shift+Tab: from the categories into the options, through them,
/// and back.
fn step_tab(ui: &Ui, form: &mut Form, items: &[Item], tab: isize) {
    form.keyboard = true;
    form.reveal = true;
    // Position 0 is the category list; the options follow.
    let at = match (form.in_options, form.item) {
        (true, Some(item)) => items.iter().position(|&i| i == item).map_or(0, |i| i + 1),
        _ => 0,
    };
    let stops = items.len() as isize + 1;
    let to = (at as isize + tab).rem_euclid(stops) as usize;
    if to == 0 {
        form.in_options = false;
        form.item = None;
        surrender_fields(ui);
    } else {
        enter_option(ui, form, items[to - 1]);
    }
}

fn enter_option(ui: &Ui, form: &mut Form, item: Item) {
    form.in_options = true;
    form.item = Some(item);
    form.reveal = true;
    if matches!(
        item,
        Item::ClientId | Item::LastFmKey | Item::LastFmSecret | Item::ListenBrainzToken
    ) {
        form.focus_field = Some(item);
    } else {
        surrender_fields(ui);
    }
}

/// Takes the keyboard out of the text fields.
fn surrender_fields(ui: &Ui) {
    for id in [FIELD_ID, KEY_FIELD_ID, SECRET_FIELD_ID, TOKEN_FIELD_ID] {
        ui.ctx().memory_mut(|m| m.surrender_focus(Id::new(id)));
    }
}

/// What each category's panel draws with.
struct Controls<'a, 'v> {
    view: &'a View<'v>,
    palette: &'a Palette,
    form: &'a mut Form,
    pressed: &'a dyn Fn(Item) -> bool,
    actions: &'a mut Actions,
    close: &'a mut bool,
}

impl Controls<'_, '_> {
    fn account(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        match self.view.session {
            SessionState::Ready { user } => {
                row(ui, palette, "Spotify account", |ui| {
                    ui.label(RichText::new(user).color(palette.list_fg));
                });
                row(ui, palette, "", |ui| {
                    let button = small_button(ui, palette, "SIGN OUT", false);
                    self.ring(ui, Item::SignOut, &button);
                    if button.clicked() || (self.pressed)(Item::SignOut) {
                        self.actions.push(SettingsAction::SignOut);
                        *self.close = true;
                    }
                    note(ui, palette, "Signing in again asks your browser once.");
                });
            }
            _ => row(ui, palette, "Spotify account", |ui| {
                note(ui, palette, "Not signed in. Sign in from the main screen.");
            }),
        }
    }

    fn search(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let view = self.view;
        let (status, ready) = match view.search {
            SearchState::NoApp => ("NOT SET UP", false),
            SearchState::SignedOut => ("NOT APPROVED YET", false),
            SearchState::SigningIn => ("WAITING FOR YOUR BROWSER", false),
            SearchState::Ready => ("READY", true),
        };
        row(ui, palette, "Search", |ui| {
            let color = if ready {
                palette.accent
            } else {
                palette.current
            };
            ui.label(RichText::new(status).monospace().color(color));
            note(
                ui,
                palette,
                "Besides signing in, Spotify only lets Spotless search through a Spotify \
                 app of your own.",
            );
        });
        let current = view.web_client_id.unwrap_or_default();
        let typed = self.form.client_id.trim().to_string();
        let valid = typed.is_empty() || is_client_id(&typed);
        let changed = typed != current;
        // The saved app, approved or being approved: the button lets it go.
        let connected = !current.is_empty() && !changed && *view.search != SearchState::SignedOut;
        let connectable = !typed.is_empty() && valid && !connected;
        row(ui, palette, "Client ID", |ui| {
            ui.horizontal(|ui| {
                let field = field(
                    ui,
                    TextEdit::singleline(&mut self.form.client_id)
                        .id(Id::new(FIELD_ID))
                        .hint_text("32 letters and digits")
                        .font(egui::TextStyle::Monospace)
                        .desired_width(270.0),
                );
                if self.form.focus_field == Some(Item::ClientId) {
                    self.form.focus_field = None;
                    field.request_focus();
                }
                if field.has_focus() {
                    self.form.in_options = true;
                    self.form.item = Some(Item::ClientId);
                }
                let submitted = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if connected {
                    let button = small_button(ui, palette, "DISCONNECT", false);
                    self.ring(ui, Item::SearchConnect, &button);
                    if button.clicked() || (self.pressed)(Item::SearchConnect) {
                        self.actions
                            .push(SettingsAction::SetSearchApp(String::new()));
                        self.form.client_id.clear();
                    }
                } else {
                    let button = small_action(ui, palette, "CONNECT", connectable);
                    self.ring(ui, Item::SearchConnect, &button);
                    if connectable
                        && (button.clicked() || (self.pressed)(Item::SearchConnect) || submitted)
                    {
                        self.actions
                            .push(SettingsAction::SetSearchApp(typed.clone()));
                    }
                }
            });
            if !valid {
                note(
                    ui,
                    palette,
                    "That isn't a Client ID: it is 32 letters and digits, on the app's page.",
                );
            }
        });
        row(ui, palette, "Setting one up", |ui| {
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "1.");
                label(ui, palette, "Create an app at");
                let link =
                    ui.link(RichText::new("developer.spotify.com/dashboard").color(palette.accent));
                self.ring(ui, Item::Link, &link);
                if link.clicked() || (self.pressed)(Item::Link) {
                    open_in_browser(DASHBOARD);
                }
            });
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "2.");
                label(ui, palette, "Add the Redirect URI");
                ui.label(
                    RichText::new(REDIRECT_URI)
                        .monospace()
                        .color(palette.list_fg),
                );
                let text = if self.form.copied { "COPIED" } else { "COPY" };
                let button = small_button(ui, palette, text, false);
                self.ring(ui, Item::Copy, &button);
                if button.clicked() || (self.pressed)(Item::Copy) {
                    ui.ctx().copy_text(REDIRECT_URI.into());
                    self.form.copied = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "3.");
                label(
                    ui,
                    palette,
                    "Tick Web API, paste the app's Client ID above, then CONNECT and approve in your browser.",
                );
            });
        });
    }

    fn lastfm(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let state = self.view.lastfm;
        let (status, connected) = match &state.status {
            LastFmStatus::Off => ("NOT CONNECTED".to_string(), false),
            LastFmStatus::SigningIn => ("WAITING FOR YOUR BROWSER".to_string(), false),
            LastFmStatus::Connected { user } => (format!("CONNECTED AS {user}"), true),
        };
        row(ui, palette, "Last.fm", |ui| {
            let color = if connected {
                palette.accent
            } else {
                palette.current
            };
            ui.label(RichText::new(status).monospace().color(color));
            note(
                ui,
                palette,
                "Spotless scrobbles the songs you play through a Last.fm API account of your own.",
            );
        });
        let key = self.form.lastfm_key.trim().to_string();
        let secret = self.form.lastfm_secret.trim().to_string();
        let valid = is_key(&key) && is_key(&secret);
        let changed = key != state.api_key || secret != state.secret;
        let ready = valid && state.status != LastFmStatus::SigningIn && (changed || !connected);
        let mut submitted = false;
        row(ui, palette, "API key", |ui| {
            let field = field(
                ui,
                TextEdit::singleline(&mut self.form.lastfm_key)
                    .id(Id::new(KEY_FIELD_ID))
                    .hint_text("32 letters and digits")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(270.0),
            );
            self.field_focus(&field, Item::LastFmKey);
            submitted |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        });
        row(ui, palette, "Shared secret", |ui| {
            ui.horizontal(|ui| {
                let field = field(
                    ui,
                    TextEdit::singleline(&mut self.form.lastfm_secret)
                        .id(Id::new(SECRET_FIELD_ID))
                        .hint_text("32 letters and digits")
                        .password(true)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(270.0),
                );
                self.field_focus(&field, Item::LastFmSecret);
                submitted |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if connected && !changed {
                    let button = small_button(ui, palette, "DISCONNECT", false);
                    self.ring(ui, Item::LastFmConnect, &button);
                    if button.clicked() || (self.pressed)(Item::LastFmConnect) {
                        self.actions.push(LastFmAction::DisconnectLastFm);
                    }
                } else {
                    let button = small_action(ui, palette, "CONNECT", ready);
                    self.ring(ui, Item::LastFmConnect, &button);
                    if ready
                        && (button.clicked() || (self.pressed)(Item::LastFmConnect) || submitted)
                    {
                        self.actions
                            .push(LastFmAction::ConnectLastFm(key.clone(), secret.clone()));
                    }
                }
            });
            let typed = !key.is_empty() || !secret.is_empty();
            if typed && !valid {
                note(
                    ui,
                    palette,
                    "Both are 32 letters and digits, on your API account's page.",
                );
            } else if connected && changed {
                note(
                    ui,
                    palette,
                    "CONNECT to scrobble through this account instead.",
                );
            } else if connected {
                note(
                    ui,
                    palette,
                    "Listens Last.fm can't take at once are kept and sent later.",
                );
            }
        });
        row(ui, palette, "Setting one up", |ui| {
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "1.");
                label(ui, palette, "Create an API account at");
                let link =
                    ui.link(RichText::new("last.fm/api/account/create").color(palette.accent));
                self.ring(ui, Item::LastFmLink, &link);
                if link.clicked() || (self.pressed)(Item::LastFmLink) {
                    open_in_browser(LASTFM_CREATE);
                }
            });
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "2.");
                label(
                    ui,
                    palette,
                    "Any application name will do. Leave the callback URL empty.",
                );
            });
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "3.");
                label(
                    ui,
                    palette,
                    "Paste its API key and shared secret above, then CONNECT and allow Spotless in your browser.",
                );
            });
        });
    }

    fn listenbrainz(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let state = self.view.listenbrainz;
        let (status, connected) = match &state.status {
            ListenBrainzStatus::Off => ("NOT CONNECTED".to_string(), false),
            ListenBrainzStatus::Checking => ("CHECKING THE TOKEN".to_string(), false),
            ListenBrainzStatus::Connected { user } => (format!("CONNECTED AS {user}"), true),
        };
        row(ui, palette, "ListenBrainz", |ui| {
            let color = if connected {
                palette.accent
            } else {
                palette.current
            };
            ui.label(RichText::new(status).monospace().color(color));
            note(
                ui,
                palette,
                "Spotless scrobbles the songs you play to ListenBrainz: free, and run by a non-profit. Hearts are your ListenBrainz loves.",
            );
        });
        let token = self.form.listenbrainz_token.trim().to_string();
        let valid = is_token(&token);
        let changed = token != state.token;
        let ready =
            valid && state.status != ListenBrainzStatus::Checking && (changed || !connected);
        row(ui, palette, "User token", |ui| {
            ui.horizontal(|ui| {
                let field = field(
                    ui,
                    TextEdit::singleline(&mut self.form.listenbrainz_token)
                        .id(Id::new(TOKEN_FIELD_ID))
                        .hint_text("36 letters, digits and dashes")
                        .password(true)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(270.0),
                );
                self.field_focus(&field, Item::ListenBrainzToken);
                let submitted = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if connected && !changed {
                    let button = small_button(ui, palette, "DISCONNECT", false);
                    self.ring(ui, Item::ListenBrainzConnect, &button);
                    if button.clicked() || (self.pressed)(Item::ListenBrainzConnect) {
                        self.actions
                            .push(ListenBrainzAction::DisconnectListenBrainz);
                    }
                } else {
                    let button = small_action(ui, palette, "CONNECT", ready);
                    self.ring(ui, Item::ListenBrainzConnect, &button);
                    if ready
                        && (button.clicked()
                            || (self.pressed)(Item::ListenBrainzConnect)
                            || submitted)
                    {
                        self.actions
                            .push(ListenBrainzAction::ConnectListenBrainz(token.clone()));
                    }
                }
            });
            if !token.is_empty() && !valid {
                note(
                    ui,
                    palette,
                    "A token is 36 letters, digits and dashes, on your ListenBrainz settings page.",
                );
            } else if connected && changed {
                note(
                    ui,
                    palette,
                    "CONNECT to scrobble as this token's user instead.",
                );
            } else if connected {
                note(
                    ui,
                    palette,
                    "Listens ListenBrainz can't take at once are kept and sent later.",
                );
            }
        });
        row(ui, palette, "Setting it up", |ui| {
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "1.");
                label(ui, palette, "Sign in at");
                let link =
                    ui.link(RichText::new("listenbrainz.org/settings").color(palette.accent));
                self.ring(ui, Item::ListenBrainzLink, &link);
                if link.clicked() || (self.pressed)(Item::ListenBrainzLink) {
                    open_in_browser(LISTENBRAINZ_SETTINGS);
                }
                label(
                    ui,
                    palette,
                    "with a MusicBrainz account (free) and copy your user token.",
                );
            });
            ui.horizontal_wrapped(|ui| {
                step(ui, palette, "2.");
                label(ui, palette, "Paste it above, then CONNECT.");
            });
        });
    }

    /// Puts the keyboard in a text field when asked, and keeps the
    /// framed option on it while it has the keyboard.
    fn field_focus(&mut self, field: &Response, item: Item) {
        if self.form.focus_field == Some(item) {
            self.form.focus_field = None;
            field.request_focus();
        }
        if field.has_focus() {
            self.form.in_options = true;
            self.form.item = Some(item);
        }
    }

    fn playback(&mut self, ui: &mut Ui, outputs: &[(Option<String>, String)]) {
        let palette = self.palette;
        let settings = self.view.settings;
        row(ui, palette, "Volume levelling", |ui| {
            let switch = toggle(ui, palette, settings.levelling);
            self.ring(ui, Item::Levelling, &switch);
            if switch.clicked() || (self.pressed)(Item::Levelling) {
                self.actions
                    .push(SettingsAction::SetLevelling(!settings.levelling));
            }
            note(ui, palette, "Evens out loudness between songs and albums.");
        });
        // Hidden while the Spotify tab isn't offered.
        let spotify_tab = |ui: &mut Ui| {
            let on = settings.spotify_tab_enabled;
            let switch = toggle(ui, palette, on);
            self.ring(ui, Item::SpotifyTab, &switch);
            if switch.clicked() || (self.pressed)(Item::SpotifyTab) {
                self.actions
                    .push(SpotifyTabAction::SetSpotifyTabEnabled(!on));
            }
            note(
                ui,
                palette,
                "Shows Spotify's queue, as your other devices play it, and makes Spotless a device they can hand it to.",
            );
        };
        if SPOTIFY_TAB {
            row(ui, palette, "Spotify tab", spotify_tab);
        }
        row(ui, palette, "Output", |ui| match self.view.outputs {
            Loadable::Ready(Some(_)) => {
                for (i, (output, name)) in outputs.iter().enumerate() {
                    let chosen = *output == settings.audio_output;
                    let choice = radio(ui, palette, chosen, name);
                    self.ring(ui, Item::Output(i), &choice);
                    if !chosen && (choice.clicked() || (self.pressed)(Item::Output(i))) {
                        self.actions.push(SettingsAction::SetOutput(output.clone()));
                    }
                }
            }
            Loadable::Ready(None) | Loadable::Failed(_) => note(
                ui,
                palette,
                "The system's default. Change it in your system's sound settings.",
            ),
            Loadable::Loading => note(ui, palette, "Looking for outputs…"),
        });
        row(ui, palette, "When paused", |ui| {
            let switch = toggle(ui, palette, settings.release_output);
            self.ring(ui, Item::ReleaseOutput, &switch);
            if switch.clicked() || (self.pressed)(Item::ReleaseOutput) {
                self.actions
                    .push(SettingsAction::SetReleaseOutput(!settings.release_output));
            }
            note(
                ui,
                palette,
                "Lets other players use the output after 30 seconds paused. Playing again may then take a moment to start.",
            );
        });
    }

    fn display(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        row(ui, palette, "Interface size", |ui| {
            ui.horizontal(|ui| {
                let zoom = ui.ctx().zoom_factor();
                let smaller = ZOOMS.iter().rev().find(|&&z| z < zoom - 0.001).copied();
                let larger = ZOOMS.iter().find(|&&z| z > zoom + 0.001).copied();
                let button = small_action(ui, palette, "−", smaller.is_some());
                self.ring(ui, Item::Smaller, &button);
                if let Some(z) =
                    smaller.filter(|_| button.clicked() || (self.pressed)(Item::Smaller))
                {
                    ui.ctx().set_zoom_factor(z);
                }
                value(ui, palette, &format!("{:.0}%", zoom * 100.0));
                let button = small_action(ui, palette, "+", larger.is_some());
                self.ring(ui, Item::Larger, &button);
                if let Some(z) = larger.filter(|_| button.clicked() || (self.pressed)(Item::Larger))
                {
                    ui.ctx().set_zoom_factor(z);
                }
            });
            note(ui, palette, &keys::shown("Also Ctrl + / − / 0, anywhere."));
        });
        row(ui, palette, "Pics", |ui| {
            let switch = toggle(ui, palette, self.view.browse.show_covers);
            self.ring(ui, Item::Covers, &switch);
            if switch.clicked() || (self.pressed)(Item::Covers) {
                self.actions.push(BrowseAction::ToggleCovers);
            }
            note(ui, palette, "Album covers and artist pictures in Browse.");
        });
        row(ui, palette, "Skin", |ui| {
            let chosen = self.view.desktop.skin.as_deref();
            for (i, (skin, name)) in skin_rows().into_iter().enumerate() {
                let on = skin.as_deref() == chosen;
                let choice = radio(ui, palette, on, &name);
                self.ring(ui, Item::Skin(i), &choice);
                if !on && (choice.clicked() || (self.pressed)(Item::Skin(i))) {
                    self.actions.push(Desktop::SetSkin(skin));
                }
            }
            if let Some(error) = self.view.skin_error {
                ui.label(RichText::new(error).color(palette.current));
            } else if let Some(text) = self.view.skin_note {
                note(ui, palette, text);
            }
        });
        row(ui, palette, "Colour", |ui| {
            let chosen = self.view.settings.phosphor;
            for (i, phosphor) in Phosphor::ALL.into_iter().enumerate() {
                let on = phosphor == chosen;
                let choice = ui
                    .horizontal(|ui| {
                        let choice = radio(ui, palette, on, phosphor.name());
                        // Its own shade: Green keeps the skin's greens, so
                        // the palette in use would show the colour chosen.
                        let [r, g, b] = phosphor.shades().text;
                        let shade = egui::Color32::from_rgb(r, g, b);
                        let (swatch, _) = ui.allocate_exact_size(vec2(18.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(swatch, 0.0, palette.lcd_bg);
                        ui.painter().rect_filled(swatch.shrink(2.0), 0.0, shade);
                        choice
                    })
                    .inner;
                self.ring(ui, Item::Phosphor(i), &choice);
                let choice = match phosphor.origin() {
                    Some(origin) => choice.on_hover_text(origin),
                    None => choice,
                };
                if !on && (choice.clicked() || (self.pressed)(Item::Phosphor(i))) {
                    self.actions.push(Desktop::SetPhosphor(phosphor));
                }
            }
            note(ui, palette, "The songs, the time and the song's name.");
        });
    }

    fn window(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let settings = self.view.desktop;
        row(ui, palette, "System tray", |ui| {
            let switch = toggle(ui, palette, settings.tray);
            self.ring(ui, Item::Tray, &switch);
            if switch.clicked() || (self.pressed)(Item::Tray) {
                self.actions.push(Desktop::SetTray(!settings.tray));
            }
            let text = if !settings.tray {
                "Closing the window quits Spotless."
            } else if self.view.tray_shown {
                "Closing the window keeps Spotless playing in the tray. Ctrl+Q quits."
            } else {
                "No panel shows tray icons here, so closing the window quits."
            };
            note(ui, palette, &keys::shown(text));
        });
    }

    fn about(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        row(ui, palette, "Version", |ui| {
            value(ui, palette, concat!("Spotless ", env!("CARGO_PKG_VERSION")));
        });
        self.updates(ui);
        row(ui, palette, "Source code", |ui| {
            let address = REPOSITORY.trim_start_matches("https://");
            let link = ui.link(RichText::new(address).color(palette.accent));
            self.ring(ui, Item::Source, &link);
            if link.clicked() || (self.pressed)(Item::Source) {
                open_in_browser(REPOSITORY);
            }
            note(ui, palette, "Free software, under the MIT License.");
        });
    }

    fn updates(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        if !update::ENABLED {
            row(ui, palette, "Updates", |ui| {
                note(
                    ui,
                    palette,
                    "This Spotless was built from source: git pull, then \
                     packaging/install.sh, updates it.",
                );
            });
            return;
        }
        let settings = self.view.desktop;
        row(ui, palette, "Look for updates", |ui| {
            let switch = toggle(ui, palette, settings.updates);
            self.ring(ui, Item::Updates, &switch);
            if switch.clicked() || (self.pressed)(Item::Updates) {
                self.actions.push(Desktop::SetUpdates(!settings.updates));
            }
            note(
                ui,
                palette,
                "Once a day, on GitHub. Nothing is installed without asking.",
            );
        });
        row(ui, palette, "Release notices", |ui| {
            let switch = toggle(ui, palette, settings.update_notices);
            self.ring(ui, Item::Notices, &switch);
            if switch.clicked() || (self.pressed)(Item::Notices) {
                self.actions
                    .push(Desktop::SetUpdateNotices(!settings.update_notices));
            }
            note(
                ui,
                palette,
                "A window says when one is out. Off, it shows only here.",
            );
        });
        let status = self.view.update;
        row(ui, palette, "Update", |ui| {
            let current = concat!("Spotless ", env!("CARGO_PKG_VERSION"));
            let (text, more) = match status {
                Status::Unknown => ("Not looked for yet.".to_string(), None),
                Status::Checking => ("Looking…".into(), None),
                Status::Current => (format!("{current} is the newest."), None),
                Status::Available(release) if release.installable() => (
                    format!("Spotless {} is out.", release.version),
                    Some("UPDATE installs it, and it starts the next time Spotless does.".into()),
                ),
                Status::Available(release) => (
                    format!("Spotless {} is out.", release.version),
                    Some(
                        "Its release can't be checked from here, so Spotless doesn't install \
                         it: download it from its page."
                            .into(),
                    ),
                ),
                Status::Installing(release) => {
                    (format!("Downloading Spotless {}…", release.version), None)
                }
                Status::Installed(release) => (
                    format!("Spotless {} is installed.", release.version),
                    Some(
                        "It starts the next time Spotless does. RESTART starts it now, \
                         stopping the song playing."
                            .into(),
                    ),
                ),
                Status::Failed {
                    release: None,
                    error,
                } => ("Couldn't look for updates.".into(), Some(error.clone())),
                Status::Failed { error, .. } => ("Couldn't update.".into(), Some(error.clone())),
            };
            value(ui, palette, &text);
            if let Some(more) = more {
                note(ui, palette, &more);
            }
            ui.horizontal(|ui| {
                if let Some((label, action)) = update_button(status) {
                    let button = small_button(ui, palette, label, false);
                    self.ring(ui, Item::UpdateNow, &button);
                    if button.clicked() || (self.pressed)(Item::UpdateNow) {
                        self.actions.push(action);
                    }
                }
                if let Some(release) = release(status) {
                    let text = if release.installable() {
                        "What's new"
                    } else {
                        "Download"
                    };
                    let link = ui.link(RichText::new(text).color(palette.accent));
                    self.ring(ui, Item::ReleaseNotes, &link);
                    if link.clicked() || (self.pressed)(Item::ReleaseNotes) {
                        open_in_browser(&release.page);
                    }
                }
            });
        });
    }

    fn storage(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let settings = self.view.settings;
        let storage = self.view.storage;
        let used = |bytes: Option<u64>| bytes.map_or("measuring…".into(), size);
        row(ui, palette, "Audio cache", |ui| {
            let switch = toggle(ui, palette, settings.audio_cache);
            self.ring(ui, Item::AudioCache, &switch);
            if switch.clicked() || (self.pressed)(Item::AudioCache) {
                self.actions
                    .push(SettingsAction::SetAudioCache(!settings.audio_cache));
            }
            note(ui, palette, "Songs played start faster the next time.");
        });
        row(ui, palette, "Cache size", |ui| {
            ui.horizontal(|ui| {
                let at = AUDIO_CACHE_SIZES
                    .iter()
                    .position(|&mb| mb == settings.audio_cache_mb)
                    .unwrap_or(2);
                let last = AUDIO_CACHE_SIZES.len() - 1;
                let button = small_action(ui, palette, "−", at > 0);
                self.ring(ui, Item::CacheDown, &button);
                if at > 0 && (button.clicked() || (self.pressed)(Item::CacheDown)) {
                    self.actions
                        .push(SettingsAction::SetAudioCacheSize(AUDIO_CACHE_SIZES[at - 1]));
                }
                value(ui, palette, &size(settings.audio_cache_mb * 1024 * 1024));
                let button = small_action(ui, palette, "+", at < last);
                self.ring(ui, Item::CacheUp, &button);
                if at < last && (button.clicked() || (self.pressed)(Item::CacheUp)) {
                    self.actions
                        .push(SettingsAction::SetAudioCacheSize(AUDIO_CACHE_SIZES[at + 1]));
                }
            });
            note(
                ui,
                palette,
                "The switch and the size take effect the next time Spotless starts.",
            );
        });
        row(ui, palette, "Audio in use", |ui| {
            ui.horizontal(|ui| {
                value(ui, palette, &used(storage.map(|s| s.audio)));
                let button = small_button(ui, palette, "CLEAR", false);
                self.ring(ui, Item::ClearAudio, &button);
                if button.clicked() || (self.pressed)(Item::ClearAudio) {
                    self.actions.push(SettingsAction::ClearCache(Store::Audio));
                }
            });
        });
        row(ui, palette, "Pics in use", |ui| {
            ui.horizontal(|ui| {
                value(ui, palette, &used(storage.map(|s| s.covers)));
                let button = small_button(ui, palette, "CLEAR", false);
                self.ring(ui, Item::ClearCovers, &button);
                if button.clicked() || (self.pressed)(Item::ClearCovers) {
                    self.actions.push(SettingsAction::ClearCache(Store::Covers));
                }
            });
            note(ui, palette, "Both are kept in ~/.cache/spotless.");
        });
    }

    /// Frames the option the keyboard is on, scrolling to it when the
    /// keyboard just moved there.
    fn ring(&self, ui: &Ui, item: Item, response: &Response) {
        if self.form.keyboard && self.form.in_options && self.form.item == Some(item) {
            theme::focus_ring(ui.painter(), response.rect.expand(3.0), self.palette);
            if self.form.reveal {
                ui.scroll_to_rect(response.rect, None);
            }
        }
    }
}

/// A labelled row: the label in its column, the controls beside it.
fn row(ui: &mut Ui, palette: &Palette, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(LABEL_WIDTH, 22.0), Sense::hover());
        ui.painter().text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.5),
            palette.chrome,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            add(ui);
        });
    });
    ui.add_space(ROW_GAP);
}

/// An on/off switch: a bevelled button with a light and ON or OFF.
fn toggle(ui: &mut Ui, palette: &Palette, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(62.0, 22.0), Sense::click());
    let painter = ui.painter();
    let state = skin_paint::state(&response, false, true);
    let skinned = skin_paint::chrome(painter, "small_button", state, rect);
    if !skinned {
        painter.rect_filled(rect, 0.0, palette.button);
        theme::bevel(
            painter,
            rect,
            !response.is_pointer_button_down_on(),
            &palette.for_buttons(),
        );
    }
    let light = Rect::from_center_size(pos2(rect.left() + 13.0, rect.center().y), vec2(9.0, 9.0));
    painter.rect_filled(light, 0.0, if on { palette.accent } else { palette.lcd_bg });
    painter.rect_stroke(
        light,
        0.0,
        Stroke::new(1.0, palette.lo),
        egui::StrokeKind::Outside,
    );
    let color = if skinned {
        palette.button_text
    } else if response.hovered() || on {
        palette.accent
    } else {
        palette.button_text
    };
    painter.text(
        pos2(light.right() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        if on { "ON" } else { "OFF" },
        FontId::monospace(10.0),
        color,
    );
    response
}

/// One of several choices: a round light and its name.
fn radio(ui: &mut Ui, palette: &Palette, chosen: bool, text: &str) -> Response {
    let font = FontId::proportional(12.5);
    let width = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), palette.chrome)
        .size()
        .x;
    let (rect, response) = ui.allocate_exact_size(vec2(22.0 + width, 20.0), Sense::click());
    let painter = ui.painter();
    let center = pos2(rect.left() + 7.0, rect.center().y);
    painter.circle_filled(center, 6.0, palette.lcd_bg);
    painter.circle_stroke(center, 6.0, Stroke::new(1.0, palette.hi));
    if chosen {
        painter.circle_filled(center, 3.0, palette.accent);
    }
    let color = if chosen {
        palette.current
    } else if response.hovered() {
        palette.accent
    } else {
        palette.chrome
    };
    painter.text(
        pos2(rect.left() + 20.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
    response
}

/// The skins to choose from, as (choice, label).
fn skin_rows() -> [(Option<String>, String); 2] {
    let winamp = skin::format::built_in::WINAMP_CLASSIC_KEY;
    [
        (None, "Spotless Classic".to_string()),
        (Some(winamp.to_string()), "Winamp Classic".to_string()),
    ]
}

/// The outputs to choose from, as (choice, label): the system's default
/// first, then the sound server's, then a saved one that isn't connected.
fn output_rows(view: &View) -> Vec<(Option<String>, String)> {
    let Loadable::Ready(Some(listed)) = view.outputs else {
        return Vec::new();
    };
    let mut rows = vec![(None, "System default".to_string())];
    rows.extend(
        listed
            .iter()
            .map(|output| (Some(output.name.clone()), output.description.clone())),
    );
    if let Some(saved) = &view.settings.audio_output
        && !listed.iter().any(|output| output.name == *saved)
    {
        rows.push((Some(saved.clone()), "Chosen output (not connected)".into()));
    }
    rows
}

/// Opens a page in the browser. Not through egui, whose link opening is
/// left out of the build.
pub(super) fn open_in_browser(url: &str) {
    if let Err(error) = open::that_detached(url) {
        log::warn!("unable to open {url}: {error}");
    }
}

/// Spotify's client IDs: 32 hexadecimal digits.
fn is_client_id(text: &str) -> bool {
    text.len() == 32 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// "2.2 MB", "1.4 GB".
fn size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if bytes == 0 {
        "0 MB".into()
    } else if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0).replace(".0 ", " ")
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

fn label(ui: &mut Ui, palette: &Palette, text: &str) {
    ui.label(RichText::new(text).color(palette.chrome));
}

/// A value shown between − and +, or beside CLEAR.
fn value(ui: &mut Ui, palette: &Palette, text: &str) {
    ui.label(RichText::new(text).monospace().color(palette.list_fg));
}

fn step(ui: &mut Ui, palette: &Palette, number: &str) {
    ui.label(RichText::new(number).monospace().color(palette.dim));
}

/// An explanation under a control.
fn note(ui: &mut Ui, palette: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(palette.dim)).wrap());
}

#[cfg(test)]
mod tests {
    use super::{is_client_id, size};

    #[test]
    fn client_ids_are_32_hex_digits() {
        assert!(is_client_id("0123456789abcdef0123456789ABCDEF"));
        assert!(!is_client_id("0123456789abcdef"));
        assert!(!is_client_id("0123456789abcdef0123456789abcdeg"));
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size(0), "0 MB");
        assert_eq!(size(2_306_867), "2.2 MB");
        assert_eq!(size(124_780_544), "119 MB");
        assert_eq!(size(2048 * 1024 * 1024), "2 GB");
        assert_eq!(size(1536 * 1024 * 1024), "1.5 GB");
        assert_eq!(size(512 * 1024 * 1024), "512 MB");
    }
}
