//! The desktop application: the window, the tray, media keys and skins
//! around the shared [`Controller`]. It draws the views, then applies their
//! actions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::action::{
    Action, Actions, AnyAction, BrowseAction, Desktop, PlaybackAction, PlaylistsAction,
    SettingsAction, SpotifyListsAction,
};
use crate::focus::Focus;
use crate::media::{EventHook, MediaControls, MediaEvent, NowPlaying};
use crate::settings::{DesktopSettings, WindowPlace, ZOOM_RANGE};
use crate::skin::format;
use crate::tray::{Tray, TrayState};
use crate::ui::skin_paint::SkinPaint;
use crate::ui::{
    self, Cover, Inputs, View,
    theme::{self, Palette},
};
use crate::update::{self, Updater};
use spotless_core::Controller;
use spotless_core::Paths;
use spotless_core::playback::Status;
use spotless_core::settings::Phosphor;
use spotless_core::spotify::CodeImage;

pub struct App {
    controller: Controller,
    /// The settings only the desktop has, kept in the core's.
    desktop: DesktopSettings,
    palette: Palette,
    ctx: egui::Context,
    /// The skin's pieces, when it has any.
    art: Option<Arc<SkinPaint>>,
    /// What the chosen skin lacks, or got wrong.
    skin_note: Option<String>,
    /// Why the chosen skin couldn't be read.
    skin_error: Option<String>,
    inputs: Inputs,
    /// The album covers fetched or being fetched, by image URL.
    covers: HashMap<String, Cover>,
    media: MediaControls,
    media_events: std::sync::mpsc::Receiver<MediaEvent>,
    /// Where the media keys and the tray send their events.
    media_hook: EventHook,
    tray: Option<Tray>,
    /// The window is hidden in the tray.
    window_hidden: bool,
    /// Brings the window to the front, past the window manager.
    focus: Focus,
    /// Quitting for real: closing the window doesn't hide it.
    quitting: bool,
    updater: Updater,
    /// The updated program to start once this one has quit.
    restart: Option<PathBuf>,
    /// Ctrl+V's text went somewhere since V was last released: it was a
    /// Spotify link, or it was typed into a field.
    pasted_text: bool,
    /// A file Ctrl+V pasted the path of (a picture copied in a file
    /// manager or an image viewer), read when there's no picture.
    pasted_file: Option<PathBuf>,
    /// Ctrl+V was pressed with no Spotify link to paste: a picture, maybe.
    paste_picture: bool,
    /// Files dropped on the window, to read a Spotify Code from.
    dropped: Vec<egui::DroppedFileHandle>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: Paths) -> Self {
        let controller = Controller::new(paths, {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        });
        let desktop = DesktopSettings::read(controller.state().settings.extra());
        let settings = &desktop;
        let palette = Palette::CLASSIC;
        palette.apply(&cc.egui_ctx);
        if let Some(side) = max_texture_side(cc) {
            cc.egui_ctx.input_mut(|input| input.max_texture_side = side);
        }
        ui::deck::install_fonts(&cc.egui_ctx);
        // Set as it is, not as a change: egui scales the screen it had by a
        // change, and before the first frame that's a stand-in 10,000
        // pixels square, so the first frame was laid out on it and a
        // playlist opened at the top instead of at its song.
        cc.egui_ctx
            .options_mut(|options| options.zoom_factor = settings.zoom);
        // Maximised from the start, the window manager would not take it.
        if settings.window.is_some_and(|place| place.maximized) {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }

        let (media_sender, media_events) = std::sync::mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let media_hook: EventHook = Arc::new(move |event| {
            let _ = media_sender.send(event);
            ctx.request_repaint();
        });
        let media = MediaControls::start(cc, Arc::clone(&media_hook));
        let tray = if settings.tray {
            Tray::start(Arc::clone(&media_hook))
        } else {
            None
        };
        let inputs = Inputs {
            volume: controller.state().settings.volume,
            ..Inputs::default()
        };
        let mut app = Self {
            controller,
            desktop,
            palette,
            ctx: cc.egui_ctx.clone(),
            art: None,
            skin_note: None,
            skin_error: None,
            inputs,
            covers: HashMap::new(),
            media,
            media_events,
            media_hook,
            tray,
            window_hidden: false,
            focus: Focus::new(cc),
            quitting: false,
            updater: Updater::new({
                let ctx = cc.egui_ctx.clone();
                move || ctx.request_repaint()
            }),
            restart: None,
            pasted_text: false,
            pasted_file: None,
            paste_picture: false,
            dropped: Vec::new(),
        };
        // A skin from the skins folder of an older Spotless is gone:
        // Spotless Classic takes its place.
        let skin = app.desktop.skin.clone();
        let skin = match skin.as_deref() {
            None | Some(format::built_in::WINAMP_CLASSIC_KEY) => skin,
            Some(_) => {
                app.change_desktop(|desktop| desktop.skin = None);
                None
            }
        };
        if let Err(error) = app.use_skin(skin.as_deref()) {
            app.skin_error = Some(error);
        }
        // Opened from a terminal or a launcher, the window comes to the front.
        app.focus.want(&cc.egui_ctx);
        app
    }

    /// Takes in the backend's news; covers become textures here.
    fn receive(&mut self, ctx: &egui::Context) {
        for read in self.controller.receive() {
            let cover = match read.image {
                Ok(image) => Cover::Ready(ctx.load_texture(
                    &read.url,
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width as usize, image.height as usize],
                        &image.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                )),
                Err(_) => Cover::Failed,
            };
            self.covers.insert(read.url, cover);
        }
    }

    /// Applies an action: the desktop's own here, the rest through the
    /// controller, some with a step of the desktop's around them.
    fn apply(&mut self, action: AnyAction) {
        let action = match action {
            AnyAction::Desktop(action) => return self.apply_desktop(action),
            AnyAction::Core(action) => action,
        };
        match action {
            Action::Playlists(PlaylistsAction::NewPlaylist) => {
                self.controller.apply(action);
                // Its name is ready to be typed over.
                let state = self.controller.state();
                if let Some(list) = state.library.get(state.viewed) {
                    self.inputs.renaming = Some((list.id, list.name.clone()));
                }
            }
            Action::Browse(BrowseAction::Search(ref query)) => {
                // A recent search fills the field, as if typed; a link
                // searched for stays there while its page opens.
                self.inputs.query = query.trim().to_string();
                self.controller.apply(action);
            }
            action => self.controller.apply(action),
        }
    }

    fn apply_desktop(&mut self, action: Desktop) {
        match action {
            Desktop::Quit => self.quitting = true,
            Desktop::SetTray(on) => {
                self.change_desktop(|desktop| desktop.tray = on);
                self.tray = if on {
                    self.tray
                        .take()
                        .or_else(|| Tray::start(Arc::clone(&self.media_hook)))
                } else {
                    None
                };
            }
            Desktop::SetSkin(skin) => match self.use_skin(skin.as_deref()) {
                Ok(()) => {
                    self.skin_error = None;
                    self.change_desktop(|desktop| desktop.skin = skin);
                }
                Err(error) => self.skin_error = Some(error),
            },
            Desktop::SetPhosphor(phosphor) => {
                self.controller.apply(SettingsAction::SetPhosphor(phosphor));
                let skin = self.desktop.skin.clone();
                if let Err(error) = self.use_skin(skin.as_deref()) {
                    self.skin_error = Some(error);
                }
            }
            Desktop::SetUpdates(on) => self.change_desktop(|desktop| desktop.updates = on),
            Desktop::SetUpdateNotices(on) => {
                self.change_desktop(|desktop| desktop.update_notices = on);
            }
            Desktop::SkipUpdate(version) => {
                self.change_desktop(|desktop| desktop.skipped_update = Some(version));
            }
            Desktop::CheckForUpdate => self.updater.check(),
            Desktop::Update => self.updater.install(),
            Desktop::Restart => {
                if let Some(program) = self.updater.restart_into() {
                    self.restart = Some(program.to_path_buf());
                    self.quitting = true;
                }
            }
            Desktop::PickSpotifyPlaylist { tracks, name } => {
                self.controller
                    .apply(SpotifyListsAction::ReadSpotifyPlaylists);
                self.inputs.spotify_pick = Some(crate::ui::Picker::new(tracks, name));
            }
            Desktop::CopyLinks(uris) => {
                let links = spotless_core::spotify::links(uris.iter().map(String::as_str));
                let notice = match links.lines().count() {
                    0 => "Local files have no link to share.".to_string(),
                    1 => "Copied the link.".to_string(),
                    n => format!("Copied {n} links, one a line."),
                };
                if !links.is_empty() {
                    self.ctx.copy_text(links);
                }
                self.controller.tell(notice);
            }
            Desktop::LoadCover(url) => {
                if !self.covers.contains_key(&url) {
                    self.covers.insert(url.clone(), Cover::Loading);
                    self.controller.load_cover(url);
                }
            }
        }
    }

    /// The desktop's media keys and controls, as the buttons would do.
    fn media_actions(&mut self, ctx: &egui::Context) -> Actions {
        let player = self.controller.state().now_playing();
        let status = player.status;
        let position = i64::from(player.position_now());
        let length = i64::from(player.track.as_ref().map_or(0, |t| t.duration_ms));
        let mut actions = Actions::default();
        let events: Vec<MediaEvent> = self.media_events.try_iter().collect();
        for event in events {
            match event {
                MediaEvent::Play => match status {
                    Status::Paused => actions.push(PlaybackAction::TogglePause),
                    Status::Stopped => actions.push(PlaybackAction::Play),
                    _ => {}
                },
                MediaEvent::Pause if status == Status::Playing => {
                    actions.push(PlaybackAction::TogglePause)
                }
                MediaEvent::Pause => {}
                MediaEvent::PlayPause if status == Status::Stopped => {
                    actions.push(PlaybackAction::Play)
                }
                MediaEvent::PlayPause => actions.push(PlaybackAction::TogglePause),
                MediaEvent::Stop => actions.push(PlaybackAction::Stop),
                MediaEvent::Next => actions.push(PlaybackAction::Next),
                MediaEvent::Previous => actions.push(PlaybackAction::Previous),
                MediaEvent::SeekBy(us) => {
                    let to = (position + us / 1000).clamp(0, length.max(0));
                    actions.push(PlaybackAction::Seek(to as u32));
                }
                MediaEvent::SeekTo(us) => actions.push(PlaybackAction::Seek(
                    (us / 1000).clamp(0, length.max(0)) as u32,
                )),
                MediaEvent::Volume(level) => {
                    let percent = (level * 100.0).round() as u8;
                    self.inputs.volume = percent;
                    actions.push(PlaybackAction::Volume(percent));
                }
                MediaEvent::Shuffle(on) => actions.push(PlaybackAction::SetShuffle(on)),
                MediaEvent::Repeat(on) => actions.push(PlaybackAction::SetRepeat(on)),
                MediaEvent::Raise => self.show_window(ctx),
                MediaEvent::Quit => actions.push(Desktop::Quit),
                MediaEvent::ToggleWindow if self.window_hidden => self.show_window(ctx),
                MediaEvent::ToggleWindow => self.hide_window(ctx),
            }
        }
        actions
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.window_hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.focus.want(ctx);
        // Where the desktop refuses focus (Wayland), the window at least
        // asks for attention.
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }

    /// Hides the window in the tray, if a panel shows the tray icon: a
    /// window hidden anywhere else couldn't be found again.
    fn hide_window(&mut self, ctx: &egui::Context) {
        if self.tray.as_ref().is_some_and(Tray::shown) {
            self.window_hidden = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    /// Closing the window hides it in the tray, unless quitting.
    fn keep_in_tray(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing && !self.quitting && self.tray.as_ref().is_some_and(Tray::shown) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }
    }

    /// Saves the zoom when it changes, by the settings or by egui's own
    /// Ctrl+plus and Ctrl+minus, within the range the settings allow.
    fn keep_zoom(&mut self, ctx: &egui::Context) {
        let zoom = ctx.zoom_factor();
        let kept = zoom.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
        if kept != zoom {
            ctx.set_zoom_factor(kept);
        }
        if (kept - self.desktop.zoom).abs() > 0.001 {
            self.change_desktop(|desktop| desktop.zoom = kept);
        }
    }

    /// Changes the settings only the desktop has; they are saved soon
    /// after, with the core's.
    fn change_desktop(&mut self, change: impl FnOnce(&mut DesktopSettings)) {
        change(&mut self.desktop);
        self.desktop.write(self.controller.app_settings_mut());
    }

    /// Keeps where the window is and how big, to open it there next time.
    /// A maximised window keeps the size it had before.
    fn keep_window_place(&mut self, ctx: &egui::Context) {
        let (outer, minimized, maximized) = ctx.input(|i| {
            let viewport = i.viewport();
            (
                viewport.outer_rect,
                viewport.minimized.unwrap_or(false),
                viewport.maximized.unwrap_or(false),
            )
        });
        if minimized {
            return;
        }
        let zoom = ctx.zoom_factor();
        let kept = self.desktop.window;
        let size = ctx.content_rect().size();
        let place = WindowPlace {
            position: match (maximized, kept) {
                (true, Some(kept)) => kept.position,
                _ => outer.map(|outer| (outer.min.to_vec2() * zoom).into()),
            },
            size: match (maximized, kept) {
                (true, Some(kept)) => kept.size,
                _ => [size.x * zoom, self.inputs.fit.with_playlists(size.y) * zoom],
            },
            maximized,
        };
        if kept != Some(place) {
            self.change_desktop(|desktop| desktop.window = Some(place));
        }
    }

    /// Draws with Winamp Classic, or Spotless Classic for anything else.
    /// A skin that can't be read leaves things as they are.
    fn use_skin(&mut self, skin: Option<&str>) -> Result<(), String> {
        let phosphor = self.controller.state().settings.phosphor;
        let look = use_skin(&self.ctx, skin, phosphor)?;
        self.palette = look.palette;
        self.art = look.art;
        self.skin_note = look.note;
        Ok(())
    }
}

/// The biggest texture the graphics card takes, a side. egui only hears of
/// it with the first frame, and the skin is loaded before that.
fn max_texture_side(cc: &eframe::CreationContext<'_>) -> Option<usize> {
    use eframe::glow::{HasContext, MAX_TEXTURE_SIZE};

    let gl = cc.gl.as_ref()?;
    // SAFETY: eframe makes its OpenGL context current before it creates
    // the app.
    let side = unsafe { gl.get_parameter_i32(MAX_TEXTURE_SIZE) };
    usize::try_from(side).ok().filter(|&side| side > 0)
}

/// A skin in use: its colours, its pieces and what it lacks or got wrong.
pub struct Look {
    pub palette: Palette,
    pub art: Option<Arc<SkinPaint>>,
    pub note: Option<String>,
}

/// Draws `ctx` with Winamp Classic, or Spotless Classic for anything else,
/// in `phosphor`'s colours. A skin that can't be read leaves things as
/// they are.
pub fn use_skin(
    ctx: &egui::Context,
    skin: Option<&str>,
    phosphor: Phosphor,
) -> Result<Look, String> {
    let (name, loaded) = match skin {
        Some(format::built_in::WINAMP_CLASSIC_KEY) => {
            ("Winamp Classic", format::built_in::winamp_classic())
        }
        _ => ("Spotless Classic", format::built_in::spotless_classic()),
    };
    let mut loaded = loaded.map_err(|error| {
        log::warn!("skin {name}: {error}");
        format!("{name}: {error}")
    })?;
    if let Some(color) = theme::display_colour(phosphor) {
        loaded.tint_display(color);
    }
    let mut notes = Vec::new();
    for problem in loaded.problems.iter().take(3) {
        log::warn!("skin: {}: {}", problem.at, problem.message);
        notes.push(format!("{}: {}.", problem.at, problem.message));
    }
    if loaded.problems.len() > 3 {
        notes.push(format!("And {} more.", loaded.problems.len() - 3));
    }
    let palette = loaded.palette.with_phosphor(phosphor);
    palette.apply(ctx);
    let has_pieces = !loaded.images.is_empty();
    let paint = SkinPaint::new(ctx, loaded);
    let missing = paint.missing_player();
    if has_pieces && !missing.is_empty() {
        notes.insert(
            0,
            format!(
                "The player is drawn as Spotless Classic's: the skin has no {}.",
                missing.join(", ")
            ),
        );
    }
    let art = has_pieces.then(|| Arc::new(paint));
    crate::ui::skin_paint::set_current(ctx, art.clone());
    Ok(Look {
        palette,
        art,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
    })
}

impl eframe::App for App {
    /// Everything but drawing: it also runs while the window is hidden in
    /// the tray, whenever something asks for a repaint.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        for action in self.media_actions(ctx) {
            self.apply(action);
        }
        if self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.keep_in_tray(ctx);
        self.focus.tick(ctx);
        let state = self.controller.state();
        let player = &state.now_playing();
        self.media.update(NowPlaying::from_player(
            player,
            state.settings.volume,
            state.settings.shuffle,
            state.settings.repeat,
        ));
        if let Some(tray) = &mut self.tray {
            let now_playing = player
                .track
                .as_ref()
                .map(|t| format!("{} - {}", t.artists, t.title))
                .unwrap_or_default();
            tray.update(TrayState {
                playing: player.status == Status::Playing,
                now_playing,
                window_hidden: self.window_hidden,
            });
        }
        // The clock moves on its own while a song plays.
        if player.status == Status::Playing {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if let Some(wait) = self.controller.tick() {
            ctx.request_repaint_after(wait);
        }
        let daily = self.desktop.updates;
        if let Some(wait) = self.updater.tick(daily) {
            ctx.request_repaint_after(wait);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut actions = Actions::default();
        let state = self.controller.state();
        let web_client_id = state.settings.web_client_id();
        let playlist = state
            .list(state.viewed)
            .or_else(|| state.library.playlists().first())
            .expect("there's always a playlist");
        let player = state.now_playing();
        let tabs = state.tabs();
        let view = View {
            palette: self.palette,
            session: &state.session,
            player: &player,
            error: state.error.as_deref(),
            notice: state.notice.as_deref(),
            can_undo_reorder: state.can_undo_reorder(),
            playlist,
            left_ms: state.left_ms(playlist.id),
            shuffle: state.settings.shuffle,
            repeat: state.settings.repeat,
            stop_after: state.stop_after(),
            library: &state.library,
            sync: &state.sync,
            tabs: &tabs,
            playing_list: state
                .playing_list()
                .or(state.waiting().map(|(list, _)| list)),
            spotify: state.spotify.as_ref(),
            spotify_list: &state.spotify_list,
            browse: &state.browse,
            covers: &self.covers,
            search: &state.search,
            lastfm: &state.lastfm,
            listenbrainz: &state.listenbrainz,
            scrobble: &state.scrobble,
            loved: &state.loved,
            web_client_id: web_client_id.as_deref(),
            settings: &state.settings,
            desktop: &self.desktop,
            analyser: &self.controller.audio().analyser,
            storage: state.storage,
            outputs: &state.outputs,
            tray_shown: self.tray.as_ref().is_some_and(Tray::shown),
            skin_error: self.skin_error.as_deref(),
            art: self.art.as_deref(),
            skin_note: self.skin_note.as_deref(),
            update: self.updater.status(),
        };
        ui::draw(ui, &view, &mut self.inputs, &mut actions);
        // A Spotify Code pasted or dropped opens in Browse.
        let file = self.pasted_file.take();
        if std::mem::take(&mut self.paste_picture)
            && let Some(picture) =
                clipboard_picture().or_else(|| Some(CodeImage::File(picture_file(&file?)?)))
        {
            actions.push(BrowseAction::ReadCode(picture));
        }
        if let Some(bytes) = (self.dropped.drain(..)).find_map(|file| picture_file(file.path())) {
            actions.push(BrowseAction::ReadCode(CodeImage::File(bytes)));
        }
        self.keep_zoom(ui.ctx());
        self.keep_window_place(ui.ctx());
        // What the actions change is saved and shown by the next logic pass.
        if !actions.is_empty() {
            ui.ctx().request_repaint();
        }
        for action in actions {
            self.apply(action);
        }
    }

    /// Tab and Shift+Tab never walk egui's focus through the buttons: they
    /// move between Browse's areas (`Inputs::tab`). Ctrl+Tab (switching
    /// playlists) still gets through.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // egui passes Ctrl+V on only when there's text to paste, and keeps
        // its press to itself; its release still comes. Released with no
        // Spotify link pasted, nor text pasted into a field, the clipboard
        // may hold a picture. A picture copied often comes with its file's
        // path as text, too: that text is only for finding the picture, so
        // it's never pasted into a field (but Shift+Insert, ADD ALL, still
        // arrives as a paste on Windows).
        for event in &raw_input.events {
            match event {
                egui::Event::Paste(text) => {
                    if spotless_core::browse::is_link(text) {
                        self.pasted_text = true;
                    } else if let Some(file) = pasted_path(text) {
                        self.pasted_file = Some(file);
                    } else if ctx.egui_wants_keyboard_input() {
                        self.pasted_text = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::V,
                    pressed: false,
                    modifiers,
                    ..
                } if modifiers.command => {
                    self.paste_picture |= !std::mem::take(&mut self.pasted_text);
                }
                _ => {}
            }
        }
        if !ctx.input(|i| i.modifiers.matches_exact(egui::Modifiers::SHIFT)) {
            (raw_input.events).retain(
                |event| !matches!(event, egui::Event::Paste(text) if pasted_path(text).is_some()),
            );
        }
        self.dropped.append(&mut raw_input.dropped_files);
        let tab = &mut self.inputs.tab;
        raw_input.events.retain(|event| match event {
            egui::Event::Key {
                key: egui::Key::Tab,
                modifiers,
                pressed,
                ..
            } if !modifiers.command && !modifiers.ctrl => {
                if *pressed {
                    *tab += if modifiers.shift { -1 } else { 1 };
                }
                false
            }
            _ => true,
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.controller.close();
        // The positions of the playlists on all devices, sent as it closes.
        self.controller
            .wait_for_syncs(std::time::Duration::from_secs(3));
        if let Some(program) = self.restart.take() {
            update::restart(&program);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.palette.desk.to_normalized_gamma_f32()
    }
}

/// The file pasted text names, as a path or a `file://` URI.
fn pasted_path(text: &str) -> Option<PathBuf> {
    let text = text.lines().next()?.trim();
    // file:///home/… on Linux, file:///C:/… on Windows.
    let scheme = if cfg!(windows) { "file:///" } else { "file://" };
    let path = match text.strip_prefix(scheme) {
        Some(uri) => PathBuf::from(percent_decoded(uri)?),
        None => PathBuf::from(text),
    };
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// `%20` and the like turned back into the bytes they stand for.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

/// A Spotify Code's picture is far smaller than this: a file pasted or
/// dropped that's larger isn't read (a video, say), and is said not to be
/// a picture.
const PICTURE_LIMIT: u64 = 30 * 1024 * 1024;

/// The bytes of a picture file pasted or dropped, none if larger than a
/// picture could be, or nothing if it can't be read.
fn picture_file(path: &Path) -> Option<Vec<u8>> {
    if std::fs::metadata(path).ok()?.len() > PICTURE_LIMIT {
        return Some(Vec::new());
    }
    std::fs::read(path).ok()
}

/// The picture on the clipboard, if it holds one.
fn clipboard_picture() -> Option<CodeImage> {
    let image = arboard::Clipboard::new().ok()?.get_image().ok()?;
    Some(CodeImage::Pixels {
        width: image.width as u32,
        height: image.height as u32,
        rgba: image.bytes.into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_file_uri_names_its_file() {
        assert_eq!(
            percent_decoded("/home/me/My%20Codes/a%C3%B1o.png").as_deref(),
            Some("/home/me/My Codes/año.png")
        );
        assert_eq!(percent_decoded("/broken%2"), None);
        let file = std::env::temp_dir().join(format!("spotless code {}.png", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        // file:///tmp/… on Linux, file:///C:/Users/… on Windows.
        let uri = if cfg!(windows) {
            format!("file:///{}", file.display()).replace('\\', "/")
        } else {
            format!("file://{}", file.display())
        }
        .replace(' ', "%20");
        assert_eq!(pasted_path(&uri), Some(file.clone()));
        assert_eq!(pasted_path(&file.display().to_string()), Some(file.clone()));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(pasted_path(&uri), None);
        assert_eq!(pasted_path("just some words"), None);
    }
}
