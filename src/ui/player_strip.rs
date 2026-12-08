//! The player strip, laid out as Winamp's main window: the LCD with the
//! time, the song's display beside it over the volume row, then seek
//! across the strip and the buttons below. With a skin
//! that has them, it is drawn from the skin's bitmaps (`skinned_strip`).

use crate::ui::keys;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CursorIcon, Event, FontId, Id, Layout, MouseWheelUnit, Rect, Response,
    Sense, Slider, Ui, UiBuilder, pos2, vec2,
};

use super::widgets::{
    Glyph, KeyTag, glyph_button, glyph_toggle, paint_glyph, paint_heart, small_button,
};
use super::{Inputs, View, theme};
use crate::action::{
    Action, Actions, BrowseAction, LovedAction, PlaybackAction, PlaylistsAction, ViewAction,
};
use spotless_core::listenbrainz::{ListenBrainzStatus, Lovable};
use spotless_core::model::{EntryId, PlaylistId};
use spotless_core::playback::{Status, TrackInfo};
use spotless_core::scrobbling::{self, Light};
use spotless_core::settings::Phosphor;

pub const HEIGHT: f32 = 122.0;
/// The LCD and the song's display beside it, with the volume row below.
const TOP: f32 = 68.0;
const LCD_WIDTH: f32 = 170.0;
const TITLE_HEIGHT: f32 = 44.0;
const SEEK_HEIGHT: f32 = 18.0;
/// While paused, the time is shown this long, then hidden as long.
const BLINK: Duration = Duration::from_secs(1);
/// How long Play or Pause stays down for a click the player hasn't
/// answered, in seconds.
const PRESS_HOLD: f64 = 1.0;
/// What the heart takes of the song's display, at its right end.
pub(super) const HEART_ROOM: f32 = 26.0;

/// Where the strip's buttons go, and how big they are together.
pub struct Keys {
    /// The row they sit in, across the strip, centred on its middle.
    pub row: Rect,
    pub width: f32,
    pub height: f32,
    /// Points per image pixel, when the skin draws them.
    unit: Option<f32>,
}

/// Transport, eject, shuffle and repeat of the plain strip, side by side:
/// eight buttons, 4 points apart and 10 between the groups.
const KEYS_WIDTH: f32 = 328.0;

/// Where the buttons go in the strip `rect`.
pub fn keys(ui: &Ui, view: &View, rect: Rect) -> Keys {
    if let Some(paint) = view.art.filter(|paint| paint.has_player()) {
        let (row, unit, width) = super::skinned_strip::keys(ui, paint, rect);
        return Keys {
            row,
            width,
            height: row.height(),
            unit: Some(unit),
        };
    }
    Keys {
        row: Rect::from_min_max(
            pos2(rect.left(), rect.top() + TOP + 8.0 + SEEK_HEIGHT + 8.0),
            rect.max,
        ),
        width: KEYS_WIDTH,
        height: super::widgets::BUTTON_HEIGHT,
        unit: None,
    }
}

/// The buttons, from the left of `rect` and centred on its middle.
pub fn draw_keys(
    ui: &mut Ui,
    rect: Rect,
    keys: &Keys,
    view: &View,
    inputs: &mut Inputs,
    actions: &mut Actions,
) {
    match (keys.unit, view.art) {
        (Some(unit), Some(paint)) => {
            super::skinned_strip::buttons_row(ui, rect, view, paint, unit, inputs, actions);
        }
        _ => row(ui, rect, |ui| buttons_row(ui, view, inputs, actions)),
    }
}

/// The strip; without its buttons when the deck has them.
pub fn draw(ui: &mut Ui, view: &View, inputs: &mut Inputs, actions: &mut Actions, buttons: bool) {
    if let Some(paint) = view.art.filter(|paint| paint.has_player()) {
        return super::skinned_strip::draw(ui, view, paint, inputs, actions, buttons);
    }
    let rect = ui.max_rect();
    let lcd = Rect::from_min_size(rect.min, vec2(LCD_WIDTH, TOP));
    draw_lcd(ui, lcd, view);
    time_clicked(ui, lcd, view, actions);
    let title = Rect::from_min_max(
        pos2(lcd.right() + 10.0, rect.top()),
        pos2(rect.right(), rect.top() + TITLE_HEIGHT),
    );
    draw_title(ui, title, view);
    display_clicked(ui, title, view, inputs, actions);
    heart(ui, title, view, view.palette.lcd, actions);
    let info = Rect::from_min_max(
        pos2(title.left(), title.bottom()),
        pos2(rect.right(), lcd.bottom()),
    );
    row(ui, info, |ui| info_row(ui, view, inputs, actions));
    let seek = Rect::from_min_size(
        pos2(rect.left(), lcd.bottom() + 8.0),
        vec2(rect.width(), SEEK_HEIGHT),
    );
    row(ui, seek, |ui| seek_row(ui, view, inputs, actions));
    if buttons {
        let keys = keys(ui, view, rect);
        row(ui, keys.row, |ui| buttons_row(ui, view, inputs, actions));
    }
}

/// Lays `add` out left to right in `rect`, centred on its middle.
fn row(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui)) {
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        add,
    );
}

/// The LCD: the status glyph and the time, as in Winamp.
fn draw_lcd(ui: &Ui, rect: Rect, view: &View) {
    let palette = view.palette;
    let painter = ui.painter().with_clip_rect(rect);
    theme::inset(&painter, rect, palette.lcd_bg, &palette);
    let player = view.player;
    let left = rect.left() + 14.0;

    let glyph = match player.status {
        Status::Playing | Status::Loading => Glyph::Play,
        Status::Paused => Glyph::Pause,
        Status::Stopped => Glyph::Stop,
    };
    paint_glyph(ui, pos2(left + 5.0, rect.center().y), glyph, palette.lcd);

    // Stopped, the time is blank, as in Winamp.
    if player.status == Status::Stopped {
        return;
    }
    let (left_of_song, seconds) = time_seconds(view);
    let time = if time_shown(ui, view) {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    } else {
        "  :  ".to_string()
    };
    if left_of_song {
        let minus = Rect::from_center_size(pos2(left + 16.5, rect.center().y), vec2(7.0, 3.0));
        painter.rect_filled(minus, 0.0, palette.lcd);
    }
    painter.text(
        pos2(left + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        time,
        FontId::monospace(32.0),
        palette.lcd,
    );
}

/// Whether the time is what's left of the song, and the seconds to
/// show: those played, or those left, counted up so that the song
/// starts at its length and ends at 0.
pub(super) fn time_seconds(view: &View) -> (bool, u32) {
    let player = view.player;
    let played = player.position_now();
    match &player.track {
        Some(track) if view.settings.time_left => (
            true,
            track.duration_ms.saturating_sub(played).div_ceil(1000),
        ),
        _ => (false, played / 1000),
    }
}

/// Clicking the time shows what's left of the song, or again what has
/// played (Alt+T), as in Winamp.
pub(super) fn time_clicked(ui: &Ui, rect: Rect, view: &View, actions: &mut Actions) {
    let tip = if view.settings.time_left {
        "Show the time played (Alt+T)"
    } else {
        "Show the time left (Alt+T)"
    };
    let response = ui.interact(rect, Id::new("time-display"), Sense::click());
    if response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(keys::shown(tip))
        .key_tag("Alt+T")
        .clicked()
    {
        actions.push(ViewAction::ToggleTimeLeft);
    }
}

/// The song's display: the artist above, the song below.
fn draw_title(ui: &Ui, rect: Rect, view: &View) {
    let palette = view.palette;
    let painter = ui.painter().with_clip_rect(rect);
    theme::inset(&painter, rect, palette.lcd_bg, &palette);
    let (artist, song) = now_lines(view);
    let left = rect.left() + 10.0;
    let font = FontId::monospace(14.0);
    let mut lines = rect;
    if heart_song(view).is_some() {
        lines.max.x -= HEART_ROOM;
    }
    let painter = painter.with_clip_rect(lines);
    for (y, line) in [(14.0, artist), (31.0, song)] {
        painter.text(
            pos2(left, rect.top() + y),
            Align2::LEFT_CENTER,
            line,
            font.clone(),
            palette.lcd,
        );
    }
}

/// The song the display's heart is for: the player's.
pub(super) fn heart_song<'a>(view: &View<'a>) -> Option<&'a TrackInfo> {
    if view.player.status == Status::Loading {
        return None;
    }
    view.player.track.as_ref()
}

/// The heart at the right end of the song's display `rect`, full while
/// the song is loved on ListenBrainz; a click loves it or unloves it.
/// Dim, saying how, while ListenBrainz isn't connected.
pub(super) fn heart(ui: &Ui, rect: Rect, view: &View, color: Color32, actions: &mut Actions) {
    let Some(track) = heart_song(view) else {
        return;
    };
    let connected = matches!(
        view.listenbrainz.status,
        ListenBrainzStatus::Connected { .. }
    );
    let clickable = connected;
    let spot = Rect::from_center_size(
        pos2(rect.right() - HEART_ROOM / 2.0, rect.center().y),
        vec2(HEART_ROOM - 6.0, HEART_ROOM - 6.0),
    );
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(spot, Id::new("love-song"), sense);
    let loved = connected && view.loved.playing(track);
    let shown = if !connected {
        color.gamma_multiply(0.2)
    } else if loved || (clickable && response.hovered()) {
        color
    } else {
        color.gamma_multiply(0.4)
    };
    let painter = ui.painter().with_clip_rect(rect);
    paint_heart(&painter, spot.center(), 12.0, shown, loved);
    let tip = match (connected, loved) {
        (false, _) => "Connect ListenBrainz in Settings (F10), Scrobbling, to see your loves",
        (true, true) => "Loved on ListenBrainz: click to unlove",
        (true, false) => "Love on ListenBrainz",
    };
    let response = response.on_hover_text(tip);
    if clickable && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        let song = vec![Lovable::from(track)];
        actions.push(match loved {
            true => LovedAction::Unlove(song),
            false => LovedAction::Love(song),
        });
    }
}

/// Which of Play and Pause stay pressed in: Play while a song plays,
/// Pause while it is paused. Stop never does.
///
/// Pressed, Play or Pause shows what it asks for from the moment it goes
/// down until the player gets there, so it doesn't pop up while the
/// player catches up.
pub(super) fn held(ui: &Ui, view: &View, inputs: &mut Inputs) -> [bool; 2] {
    let mut status = view.player.status;
    if let Some(press) = &inputs.pressed {
        let there =
            press.asked == status || (press.asked == Status::Playing && status == Status::Loading);
        let waited = ui.input(|i| i.time) - press.since;
        if press.clicked && (there || waited > PRESS_HOLD) {
            inputs.pressed = None;
        } else {
            status = press.asked;
            if press.clicked {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(PRESS_HOLD - waited));
            }
        }
    }
    [
        matches!(status, Status::Playing | Status::Loading),
        status == Status::Paused,
    ]
}

/// Stop, clicked: stops, or with Ctrl stops once the playing song ends
/// (Winamp's Stop after current).
pub(super) fn stop_clicked(ui: &Ui, response: Response, actions: &mut Actions) {
    let stop = response
        .on_hover_text(keys::shown(
            "Stop (V). Ctrl-click: stop after this song (Shift+V)",
        ))
        .key_tag("V")
        .clicked();
    if stop {
        actions.push(if ui.input(|i| i.modifiers.command) {
            Action::Playback(PlaybackAction::ToggleStopAfter)
        } else {
            Action::Playback(PlaybackAction::Stop)
        });
    }
}

/// A press of Play or Pause not yet answered: what it asks the player
/// for, when, and whether it was let go on the button (a click).
pub struct Pressed {
    asked: Status,
    pause: bool,
    since: f64,
    clicked: bool,
}

/// Follows Play or Pause (`action`) through a press: down, it holds the
/// state it asks for; clicked, it asks for it; let go off the button, it
/// asks for nothing.
pub(super) fn follow_press(
    ui: &Ui,
    response: &Response,
    action: Action,
    view: &View,
    inputs: &mut Inputs,
    actions: &mut Actions,
) {
    let pause = action == Action::Playback(PlaybackAction::TogglePause);
    let asked = match (pause, view.player.status) {
        (false, _) | (true, Status::Paused) => Some(Status::Playing),
        (true, Status::Playing | Status::Loading) => Some(Status::Paused),
        (true, Status::Stopped) => None,
    };
    let since = ui.input(|i| i.time);
    let press = |clicked| {
        asked.map(|asked| Pressed {
            asked,
            pause,
            since,
            clicked,
        })
    };
    let mine = inputs.pressed.as_ref().is_some_and(|p| p.pause == pause);
    if response.is_pointer_button_down_on() {
        inputs.pressed = press(false);
    } else if response.clicked() {
        actions.push(action);
        match &mut inputs.pressed {
            Some(pressed) if mine && !pressed.clicked => {
                pressed.clicked = true;
                pressed.since = since;
            }
            _ => inputs.pressed = press(true),
        }
    } else if mine && inputs.pressed.as_ref().is_some_and(|p| !p.clicked) {
        inputs.pressed = None;
    }
}

/// Whether the time's digits show: while paused they blink, as in
/// Winamp; the colon stays.
pub(super) fn time_shown(ui: &Ui, view: &View) -> bool {
    if view.player.status != Status::Paused {
        return true;
    }
    let blink = BLINK.as_secs_f64();
    let now = ui.input(|i| i.time);
    let into = now % (2.0 * blink);
    ui.ctx()
        .request_repaint_after(Duration::from_secs_f64(blink - into % blink));
    into < blink
}

/// The song's display: the artist and the song while one plays, or the
/// one Play would start while stopped, else blank.
pub(super) fn now_lines(view: &View) -> (String, String) {
    match (&view.player.track, view.player.status) {
        (_, Status::Loading) => ("Loading…".to_string(), String::new()),
        (Some(track), _) => (track.artists.clone(), track.title.clone()),
        _ => (String::new(), String::new()),
    }
}

/// What every song streams at, while one does: stopped, the displays are
/// blank, as the time is, and keep their width.
pub(super) fn rates(view: &View) -> [&'static str; 2] {
    if view.player.status == Status::Stopped {
        ["   ", "  "]
    } else {
        ["320", "44"]
    }
}

/// The SCROBBLED lamp's label.
pub(super) const LAMP: &str = "SCROBBLED";
/// How long each blink of the lamp, on and off, lasts when a service
/// first has the listen: three of them.
const LAMP_BLINK: Duration = Duration::from_millis(200);
const LAMP_BLINKS: u32 = 3;

/// The SCROBBLED lamp's colour and tooltip, while a song is loaded; dim,
/// saying how to set it up, while no scrobbling service is connected.
pub(super) fn scrobble_lamp(ui: &Ui, view: &View) -> Option<(Color32, String)> {
    let lamp = view.scrobble;
    let services = scrobbling::connected(view.lastfm, view.listenbrainz);
    if !lamp.shown() {
        return None;
    }
    let palette = view.palette;
    let now = Instant::now();
    let dim = palette.chrome.gamma_multiply(0.3);
    if services.is_empty() {
        let tip = "Not scrobbling: connect Last.fm or ListenBrainz in Settings, Scrobbling (F10)";
        return Some((dim, keys::shown(tip)));
    }
    let colour = match lamp.light() {
        Light::Dim => dim,
        Light::Lit => palette.lcd,
        Light::Trouble => trouble_colour(view.settings.phosphor),
    };
    // Off every other blink, just after the first service answered.
    let blinking = lamp.answered.and_then(|answered| {
        let blink = LAMP_BLINK.as_secs_f64();
        let into = now.saturating_duration_since(answered).as_secs_f64();
        let phase = (into / blink) as u32;
        (phase < 2 * LAMP_BLINKS).then(|| {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(blink - into % blink));
            phase % 2 == 1
        })
    });
    let colour = if blinking == Some(true) { dim } else { colour };
    Some((colour, lamp.tip(&services, now)))
}

/// Amber, unless the display already is.
fn trouble_colour(phosphor: Phosphor) -> Color32 {
    if phosphor == Phosphor::Amber {
        Color32::from_rgb(0xff, 0x5a, 0x3a)
    } else {
        Color32::from_rgb(0xff, 0xb0, 0x00)
    }
}

/// The song's length, or blank, at its width, while stopped.
pub(super) fn length(view: &View) -> String {
    match &view.player.track {
        Some(track) if view.player.status != Status::Stopped => {
            let total = track.duration_ms / 1000;
            format!("{}:{:02}", total / 60, total % 60)
        }
        _ => "    ".into(),
    }
}

/// Eject opens Browse, as it opens files in Winamp, and stays pressed in
/// until it is clicked again for the playlists.
pub fn eject_clicked(
    response: egui::Response,
    view: &View,
    inputs: &mut Inputs,
    actions: &mut Actions,
) {
    let tip = if view.browse.open {
        "Back to the playlists (Ctrl+B)"
    } else {
        "Browse (Ctrl+B)"
    };
    if response
        .on_hover_text(keys::shown(tip))
        .key_tag("Ctrl+B")
        .clicked()
    {
        super::browse_view::opening(view, inputs);
        actions.push(BrowseAction::ToggleBrowse);
    }
}

/// PL shows or hides the playlists below the player; in Browse or the
/// settings it only sets what leaving them comes back to.
pub(super) fn pl_clicked(response: egui::Response, view: &View, actions: &mut Actions) {
    let tip = if view.settings.playlists {
        "Hide the playlists"
    } else {
        "Show the playlists"
    };
    if response.on_hover_text(tip).clicked() {
        actions.push(ViewAction::TogglePlaylists);
    }
}

/// Clicking the song's display jumps to the song in its playlist (J).
pub(super) fn display_clicked(
    ui: &Ui,
    rect: Rect,
    view: &View,
    inputs: &mut Inputs,
    actions: &mut Actions,
) {
    let response = ui.interact(rect, Id::new("song-display"), Sense::click());
    if playing_entry(view).is_none() {
        return;
    }
    if response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Show the song in its playlist (J)")
        .key_tag("J")
        .clicked()
    {
        jump_to_playing(view, inputs, actions);
    }
}

/// The playing song's playlist and row, or while stopped the one Play
/// would start.
pub(super) fn playing_entry(view: &View) -> Option<(PlaylistId, EntryId)> {
    let list = view.playing_list.and_then(|id| view.list(id))?;
    Some((list.id, list.cursor().or(list.first())?))
}

/// Shows the playlist the song plays from, the playlists too if hidden,
/// and selects the song, placed as on opening the playlist.
pub(super) fn jump_to_playing(view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    let Some((list, entry)) = playing_entry(view) else {
        return;
    };
    actions.push(BrowseAction::CloseBrowse);
    if !view.settings.playlists {
        actions.push(ViewAction::TogglePlaylists);
    }
    actions.push(PlaylistsAction::SelectPlaylist(list));
    inputs.jump = Some((list, entry));
}

/// EQ shows or hides the equaliser below the player.
pub(super) fn eq_clicked(response: egui::Response, view: &View, actions: &mut Actions) {
    let tip = if view.settings.equaliser_shown {
        "Hide the equaliser (Alt+G)"
    } else {
        "Show the equaliser (Alt+G)"
    };
    if response
        .on_hover_text(keys::shown(tip))
        .key_tag("Alt+G")
        .clicked()
    {
        actions.push(ViewAction::ToggleEqualiser);
    }
}

/// VIS shows or hides the deck below the player.
pub(super) fn vis_clicked(response: egui::Response, view: &View, actions: &mut Actions) {
    let tip = if view.settings.deck_shown {
        "Hide the deck (Alt+V)"
    } else {
        "Show the deck: the music on a cassette, reels, a CD or a record, its spectrum and levels (Alt+V)"
    };
    if response
        .on_hover_text(keys::shown(tip))
        .key_tag("Alt+V")
        .clicked()
    {
        actions.push(ViewAction::ToggleDeck);
    }
}

/// The bitrate, then the volume, VIS, EQ and PL at the right end.
fn info_row(ui: &mut Ui, view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    let palette = view.palette;
    let label = |text: String| {
        egui::RichText::new(text)
            .monospace()
            .size(9.0)
            .color(palette.chrome)
    };
    ui.add_space(2.0);
    let [kbps, khz] = rates(view);
    ui.label(label(format!("{kbps} KBPS · {khz} KHZ")));
    if let Some((colour, tip)) = scrobble_lamp(ui, view) {
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(LAMP)
                .monospace()
                .size(9.0)
                .color(colour),
        )
        .on_hover_text(tip);
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let pl = small_button(ui, &palette, "PL", view.settings.playlists);
        pl_clicked(pl, view, actions);
        ui.add_space(4.0);
        let eq = small_button(ui, &palette, "EQ", view.settings.equaliser_shown);
        eq_clicked(eq, view, actions);
        ui.add_space(4.0);
        let vis = small_button(ui, &palette, "VIS", view.settings.deck_shown);
        vis_clicked(vis, view, actions);
        ui.add_space(8.0);
        ui.spacing_mut().slider_width = 90.0;
        let mut volume = inputs.volume;
        let response = ui.add(Slider::new(&mut volume, 0..=100).show_value(false));
        if response.changed() {
            inputs.volume = volume;
            actions.push(PlaybackAction::Volume(volume));
        }
        wheel_volume(ui, &response, inputs, actions);
        ui.label(label("VOL".into()));
    });
}

/// The mouse wheel over the volume turns it up or down, as Winamp's did:
/// a notch is a step of the volume keys, and a touchpad's smooth scroll
/// makes a step every notch's worth of points.
pub(super) fn wheel_volume(
    ui: &Ui,
    response: &Response,
    inputs: &mut Inputs,
    actions: &mut Actions,
) {
    let id = Id::new("volume-wheel");
    if !response.contains_pointer() {
        ui.data_mut(|d| d.remove::<f32>(id));
        return;
    }
    let carried = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let notch = ui.ctx().options(|o| o.input_options.line_scroll_speed);
    let (steps, left) = ui.input(|i| {
        let events = i.events.iter().filter_map(|event| match event {
            Event::MouseWheel { unit, delta, .. } => Some(match unit {
                MouseWheelUnit::Line => delta.y,
                MouseWheelUnit::Point => delta.y / notch,
                MouseWheelUnit::Page => delta.y,
            }),
            _ => None,
        });
        wheel_steps(events, carried)
    });
    ui.data_mut(|d| d.insert_temp(id, left));
    if steps != 0 {
        let step = i32::from(keys::VOLUME_STEP);
        let volume = (i32::from(inputs.volume) + step * steps).clamp(0, 100) as u8;
        if volume != inputs.volume {
            keys::set_volume(inputs, volume, actions);
        }
    }
}

/// Whole steps up (positive) or down in wheel notches, wheel up being
/// up, with what is left of a notch carried to the next frame.
fn wheel_steps(notches: impl Iterator<Item = f32>, carried: f32) -> (i32, f32) {
    let total = carried + notches.sum::<f32>();
    let steps = total.trunc();
    (steps as i32, total - steps)
}

/// Seek, across the strip, with the song's length at its end.
fn seek_row(ui: &mut Ui, view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    let palette = view.palette;
    let player = view.player;
    let duration = player.track.as_ref().map_or(0, |t| t.duration_ms) as f32 / 1000.0;
    ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(60.0);
    let mut position = inputs
        .seeking
        .unwrap_or(player.position_now() as f32 / 1000.0);
    let enabled = duration > 0.0 && player.status != Status::Stopped;
    let response = ui.add_enabled(
        enabled,
        Slider::new(&mut position, 0.0..=duration.max(1.0)).show_value(false),
    );
    if response.dragged() || response.changed() {
        inputs.seeking = Some(position);
    }
    if response.drag_stopped() || (response.changed() && !response.dragged()) {
        actions.push(PlaybackAction::Seek((position * 1000.0) as u32));
        inputs.seeking = None;
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(
            egui::RichText::new(length(view))
                .monospace()
                .size(9.0)
                .color(palette.chrome),
        );
    });
}

/// Transport, eject, shuffle and repeat.
/// The tooltips of the transport, shuffle and repeat buttons, with their
/// keys; Stop's is [`stop_clicked`]'s.
pub(super) const PREVIOUS_TIP: &str = "Previous song (Z)";
pub(super) const PLAY_TIP: &str = "Play (Space)";
pub(super) const PAUSE_TIP: &str = "Pause (Space)";
pub(super) const NEXT_TIP: &str = "Next song (B)";
pub(super) const SHUFFLE_TIP: &str = "Shuffle on / off (S)";
pub(super) const REPEAT_TIP: &str = "Repeat on / off (R)";

fn buttons_row(ui: &mut Ui, view: &View, inputs: &mut Inputs, actions: &mut Actions) {
    let palette = view.palette;
    ui.spacing_mut().item_spacing.x = 4.0;
    if glyph_button(ui, &palette, Glyph::Previous, true)
        .on_hover_text(PREVIOUS_TIP)
        .key_tag("Z")
        .clicked()
    {
        actions.push(PlaybackAction::Previous);
    }
    let [playing, paused] = held(ui, view, inputs);
    let play = glyph_toggle(ui, &palette, Glyph::Play, playing, true)
        .on_hover_text(PLAY_TIP)
        .key_tag("Space");
    follow_press(
        ui,
        &play,
        Action::Playback(PlaybackAction::Play),
        view,
        inputs,
        actions,
    );
    let pause = glyph_toggle(ui, &palette, Glyph::Pause, paused, true)
        .on_hover_text(PAUSE_TIP)
        .key_tag("Space");
    follow_press(
        ui,
        &pause,
        Action::Playback(PlaybackAction::TogglePause),
        view,
        inputs,
        actions,
    );
    let stop = glyph_toggle(ui, &palette, Glyph::Stop, view.stop_after, true);
    stop_clicked(ui, stop, actions);
    if glyph_button(ui, &palette, Glyph::Next, true)
        .on_hover_text(NEXT_TIP)
        .key_tag("B")
        .clicked()
    {
        actions.push(PlaybackAction::Next);
    }
    ui.add_space(6.0);
    let eject = glyph_toggle(ui, &palette, Glyph::Eject, view.browse.open, true);
    eject_clicked(eject, view, inputs, actions);
    ui.add_space(6.0);
    if glyph_toggle(ui, &palette, Glyph::Shuffle, view.shuffle, true)
        .on_hover_text(SHUFFLE_TIP)
        .key_tag("S")
        .clicked()
    {
        actions.push(PlaybackAction::SetShuffle(!view.shuffle));
    }
    if glyph_toggle(ui, &palette, Glyph::Repeat, view.repeat, true)
        .on_hover_text(REPEAT_TIP)
        .key_tag("R")
        .clicked()
    {
        actions.push(PlaybackAction::SetRepeat(!view.repeat));
    }
}

#[cfg(test)]
mod tests {
    use super::wheel_steps;

    #[test]
    fn a_wheel_notch_is_a_step_and_part_of_one_carries() {
        assert_eq!(wheel_steps([1.0, 1.0].into_iter(), 0.0), (2, 0.0));
        assert_eq!(wheel_steps([-1.0].into_iter(), 0.0), (-1, 0.0));
        let (steps, left) = wheel_steps([0.6].into_iter(), 0.0);
        assert_eq!(steps, 0);
        assert_eq!(wheel_steps([0.6].into_iter(), left).0, 1);
    }
}
