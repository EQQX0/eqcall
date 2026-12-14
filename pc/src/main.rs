// SPDX-License-Identifier: GPL-3.0-or-later
//! EQcall: a PS party from the phone, on this PC.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adb;
mod core;
#[path = "win/mod.rs"]
mod platform;
mod pair;
mod remote;
mod control;
mod screen;
mod session;
mod settings;
mod setup;
mod share_audio;
mod shortcuts;
mod update;
mod voice;
mod voice_ui;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering},
    time::Duration,
};

use eframe::egui::{self, Color32, RichText};

use crate::{control::Control, screen::Screen};
use crate::pair::Pairing;
use crate::{platform::{startup, tray}, settings::Settings, setup::Setup, update::{State, Updater}};
use crate::{core::AudioOutputDevice, shortcuts::Action, shortcuts::SharedBoard, session::Session, session::Status, share_audio::App, share_audio::Source};

const GROUND: Color32 = Color32::from_rgb(0x0E, 0x11, 0x16);
const PANEL: Color32 = Color32::from_rgb(0x17, 0x1B, 0x22);
const RAISED: Color32 = Color32::from_rgb(0x22, 0x28, 0x33);
const INK: Color32 = Color32::from_rgb(0xF4, 0xF6, 0xF8);
const SOFT: Color32 = Color32::from_rgb(0xA7, 0xB0, 0xBD);
const LIME: Color32 = Color32::from_rgb(0xB7, 0xF3, 0x4A);
const CYAN: Color32 = Color32::from_rgb(0x4A, 0xD8, 0xF3);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB4, 0x43);
const RED: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x8F);
/// The height of a level bar and its slider.
const BAR: f32 = 180.0;
/// How much wider the window is with the phone's screen beside the page: held
/// upright, and on its side.
const SCREEN_WIDTH: f32 = 380.0;
const WIDE_SCREEN_WIDTH: f32 = 760.0;
/// The window can't be made smaller than this, unless the phone fills it.
const SMALLEST: [f32; 2] = [520.0, 600.0];
/// How EQcall opens: with the phone's screen beside the controls.
const DEFAULT_SIZE: [f32; 2] = [882.0, 701.0];
/// What the hint and the buttons under the phone's screen take.
const UNDER_SCREEN: f32 = 84.0;
/// How often a running EQcall looks for a newer version.
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Quitting for real, past "keep running in the tray".
static QUIT: AtomicBool = AtomicBool::new(false);
/// The phone that was turned, and the command that puts it back.
type Turned = Arc<Mutex<Option<(String, String)>>>;

fn put_back(turned: &Turned) {
    let was = turned.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((serial, command)) = was {
        let _ = adb::run(Some(&serial), &["shell", &command]);
    }
}

/// Passed to the copy a restart starts, with the version it was for.
const UPDATED: &str = "--updated";
/// Start again once closed, on the newly installed version.
static RESTART: AtomicBool = AtomicBool::new(false);

const MARK: &[u8] = include_bytes!("../../art/mark.png");

/// The drawings from `art/`, ready to paint.
struct Pictures {
    mark: egui::TextureHandle,
    friends: egui::TextureHandle,
    mic: egui::TextureHandle,
    music: egui::TextureHandle,
    /// Eight frames side by side.
    wave: egui::TextureHandle,
}

impl Pictures {
    fn load(ctx: &egui::Context) -> Self {
        let load = |name: &str, png: &[u8]| {
            // Built into the program, so it always decodes.
            let icon = eframe::icon_data::from_png_bytes(png).expect("a PNG from art/");
            let size = [icon.width as usize, icon.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
        };
        Self {
            mark: load("mark", MARK),
            friends: load("friends", include_bytes!("../../art/friends.png")),
            mic: load("mic", include_bytes!("../../art/mic.png")),
            music: load("music", include_bytes!("../../art/music.png")),
            wave: load("wave", include_bytes!("../../art/wave.png")),
        }
    }
}

fn picture(ui: &mut egui::Ui, texture: &egui::TextureHandle, side: f32) {
    ui.add(egui::Image::new(egui::load::SizedTexture::new(texture, [side, side])));
}

/// The moving bars shown while the party is on this PC.
fn wave(ui: &mut egui::Ui, texture: &egui::TextureHandle) {
    let frame = (ui.input(|i| i.time) * 8.0) as u32 % 8;
    let left = frame as f32 / 8.0;
    let uv = egui::Rect::from_min_max([left, 0.0].into(), [left + 0.125, 1.0].into());
    ui.add(egui::Image::new(egui::load::SizedTexture::new(texture, [36.0, 24.0])).uv(uv));
}

/// What a background thread keeps looking up.
#[derive(Default)]
struct Found {
    phones: Vec<adb::Phone>,
    problem: Option<String>,
    mics: Vec<AudioOutputDevice>,
    speakers: Vec<AudioOutputDevice>,
    apps: Vec<App>,
}

struct EqCall {
    session: Session,
    found: Arc<Mutex<Found>>,
    /// The phone picked by hand, by its adb serial.
    phone: Option<String>,
    music_problem: Option<String>,
    /// Hearing yourself, and why that didn't start.
    voice_test: Option<session::VoiceTest>,
    test_problem: Option<String>,
    /// The unfolded voice mixer was drawn: without it, the test stops.
    mixer_seen: bool,
    /// What the three level bars show now.
    levels: [f32; 3],
    board: SharedBoard,
    /// The serial the party shortcut moves it from.
    target: Arc<Mutex<Option<String>>>,
    pictures: Pictures,
    links: Arc<Mutex<remote::Links>>,
    settings: Arc<Mutex<Settings>>,
    settings_open: bool,
    settings_problem: Option<String>,
    at_startup: bool,
    updater: Updater,
    setup: Setup,
    pairing: Pairing,
    screen: Screen,
    screen_open: bool,
    /// The screen is to open by itself, as soon as it can.
    screen_wanted: bool,
    /// The phone being watched.
    screen_serial: Option<String>,
    control: Control,
    /// The pen as it was last put on the phone: its buttons and place.
    pen: (u8, [f32; 2]),
    wheel: control::Wheel,
    /// The top and bottom of the cards beside the screen, as last drawn.
    cards: (f32, f32),
    /// The phone that was turned, and how to put it back.
    rotated: Turned,
    /// How much of the window the screen takes.
    side_width: f32,
    /// The screen fills the window, with nothing else in it.
    full: bool,
    full_since: f64,
    /// The phone is to fill the window as soon as its picture is in.
    fill_wanted: bool,
    /// The window shape last asked for while the phone fills it.
    filled: egui::Vec2,
    /// The window's size and place before it did.
    before_full: egui::Vec2,
    place_before_full: Option<egui::Pos2>,
    /// The window isn't resized to suit the phone until then, while both
    /// settle after it filled the window.
    settle_until: f64,
    screen_texture: Option<egui::TextureHandle>,
    /// Whether there's a tray icon to come back from.
    tray: bool,
    /// Frames still to draw before hiding, when started in the tray.
    hide_in: u8,
}

fn look_around(
    found: Arc<Mutex<Found>>,
    ctx: egui::Context,
    session: Session,
    links: Arc<Mutex<remote::Links>>,
    target: Arc<Mutex<Option<String>>>,
) {
    std::thread::spawn(move || {
        // Phones whose app has been brought up to date since this start.
        let mut updated = HashSet::new();
        loop {
            let (phones, problem) = match adb::phones() {
                Ok(phones) => (phones, None),
                Err(why) => (Vec::new(), Some(why)),
            };
            let mics = platform::audio::input_devices();
            let speakers = platform::audio::output_devices();
            let apps = share_audio::apps();
            *found.lock().unwrap_or_else(|e| e.into_inner()) =
                Found { phones: phones.clone(), problem, mics, speakers, apps };
            ctx.request_repaint();
            {
                // A window that's hidden draws nothing, so the party shortcut's phone is set here too.
                let mut target = target.lock().unwrap_or_else(|e| e.into_inner());
                if !phones.iter().any(|p| Some(&p.serial) == target.as_ref()) {
                    *target = phones.first().map(|p| p.serial.clone());
                }
            }
            for phone in &phones {
                if updated.insert(phone.serial.clone()) {
                    update::update_phone(&phone.serial);
                }
            }
            link_phones(&mut links.lock().unwrap_or_else(|e| e.into_inner()), &phones, &session, &ctx);
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

/// What the phone app shows: the party, mic muted, deafened, then the music:
/// 0 none shared, 1 shared, 2 paused.
fn state_line(session: &Session) -> String {
    let (party, why) = match session.status() {
        Status::Off => ("off", String::new()),
        Status::Connecting => ("connecting", String::new()),
        Status::Live => ("live", String::new()),
        Status::Failed(why) => ("failed", why.replace(['\r', '\n'], " ")),
    };
    let [mic, friends] = [share_audio::muted(), share_audio::deafened()].map(u8::from);
    let music = match share_audio::shared() {
        None => 0,
        Some(_) if share_audio::paused() => 2,
        Some(_) => 1,
    };
    format!("{party} {mic} {friends} {music} {why}")
}

fn link_phones(links: &mut remote::Links, phones: &[adb::Phone], session: &Session, ctx: &egui::Context) {
    let (shown, session, ctx) = (session.clone(), session.clone(), ctx.clone());
    links.tend(
        phones,
        move || state_line(&shown),
        move |serial, action| act(action, &session, Some(serial.to_owned()), &ctx),
    );
}

/// Fill window's shortcut has been pressed.
static FILL: AtomicBool = AtomicBool::new(false);

/// What a shortcut or a button on the phone does.
fn act(action: Action, session: &Session, serial: Option<String>, ctx: &egui::Context) {
    match action {
        Action::Mic => share_audio::set_muted(!share_audio::muted()),
        Action::Friends => share_audio::set_deafened(!share_audio::deafened()),
        Action::Music => {
            if share_audio::shared().is_some() {
                share_audio::set_paused(!share_audio::paused());
            }
        }
        Action::Party => {
            let ctx = ctx.clone();
            session.toggle(serial, move || ctx.request_repaint());
        }
        // The window does this one itself, at its next frame.
        Action::Fill => FILL.store(tray::showing(), Ordering::Release),
    }
    ctx.request_repaint();
}

/// A live level bar, as tall as the slider beside it.
fn bar(ui: &mut egui::Ui, name: &str, level: f32) {
    let (rect, response) = ui.allocate_exact_size([12.0, BAR].into(), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4, RAISED);
    for ((from, to), color) in share_audio::bar_parts(level).into_iter().zip([LIME, AMBER, RED]) {
        if to > from {
            let mut part = rect;
            part.max.y = rect.max.y - rect.height() * from;
            part.min.y = rect.max.y - rect.height() * to;
            ui.painter().rect_filled(part, 2, color);
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, format!("{name} level"))
    });
}

/// The level bar and volume slider of one strip. True when the volume changed.
fn fader(ui: &mut egui::Ui, name: &str, level: f32, value: &mut u32, most: u32) -> bool {
    ui.horizontal(|ui| {
        ui.add_space((ui.available_width() - 72.0).max(0.0) / 2.0);
        bar(ui, name, level);
        ui.spacing_mut().slider_width = BAR;
        ui.visuals_mut().selection.bg_fill = CYAN;
        let slider = egui::Slider::new(value, 0..=most).vertical().trailing_fill(true).suffix("%");
        let response = ui.add(slider);
        response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(*value), format!("{name} volume")));
        response.changed()
    })
    .inner
}

/// A choice from a list, as wide as its strip. `None` is the first entry.
fn picker(
    ui: &mut egui::Ui,
    id: &str,
    first: &str,
    chosen: Option<&str>,
    choices: &[(String, String)],
) -> Option<Option<String>> {
    let current = choices.iter().find(|(key, _)| Some(key.as_str()) == chosen).map(|(_, name)| name.as_str());
    let shown = current.unwrap_or(first);
    let mut picked = None;
    let combo = egui::ComboBox::from_id_salt(id)
        .width(ui.available_width())
        .truncate()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), first).clicked() {
                picked = Some(None);
            }
            for (key, name) in choices {
                if ui.selectable_label(Some(key.as_str()) == chosen, name).clicked() {
                    picked = Some(Some(key.clone()));
                }
            }
        });
    combo.response.on_hover_text(shown);
    picked
}

/// The button at the foot of a strip. Red while muted, and it says so.
fn foot(ui: &mut egui::Ui, text: &str, alarm: bool, enabled: bool) -> bool {
    let (fill, ink) = if alarm { (RED, GROUND) } else { (RAISED, INK) };
    let button = egui::Button::new(RichText::new(text).color(ink)).fill(fill).corner_radius(8);
    ui.add_enabled_ui(enabled, |ui| ui.add_sized([ui.available_width(), 44.0], button)).inner.clicked()
}

fn strip(
    ui: &mut egui::Ui,
    icon: &egui::TextureHandle,
    name: &str,
    color: Color32,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            picture(ui, icon, 40.0);
            ui.label(RichText::new(name).size(16.0).strong().color(color));
            add(ui);
        });
    });
}

fn choices(devices: &[AudioOutputDevice]) -> Vec<(String, String)> {
    devices.iter().map(|d| (d.id.clone(), d.name.clone())).collect()
}

impl EqCall {
    /// Saves the volume sliders once they're let go.
    fn keep_volumes(&mut self, ui: &egui::Ui) {
        let volumes = share_audio::volumes();
        let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        if settings.volumes != volumes && !ui.input(|i| i.pointer.any_down()) {
            settings.volumes = volumes;
            self.settings_problem = settings.save().err();
        }
    }

    /// The filters on your voice.
    fn voice_mixer(&mut self, ui: &mut egui::Ui) {
        let mut settings = *self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let mut voice = settings.voice;
        let testing = self.voice_test.is_some();
        let shown = voice_ui::show(ui, &mut voice, testing, self.test_problem.as_deref());
        let done = shown.save;
        self.mixer_seen = shown.open;
        if voice != settings.voice || done {
            settings.voice = voice;
            share_audio::set_voice(voice);
            *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
            // Saved once a slider is let go, not all the way along.
            if done {
                self.settings_problem = settings.save().err();
            }
        }

        let (mic, speakers) = (self.session.mic(), self.session.speakers());
        // The mic or speakers were changed while testing: carry on with those.
        let moved = self.voice_test.as_ref().is_some_and(|t| t.mic != mic || t.speakers != speakers);
        if shown.test && testing {
            self.voice_test = None;
        } else if shown.test || moved {
            self.voice_test = None;
            self.test_problem = None;
            match session::VoiceTest::start(mic, speakers) {
                Ok(test) => self.voice_test = Some(test),
                Err(why) => self.test_problem = Some(why),
            }
        }
    }

    fn mixer(&mut self, ui: &mut egui::Ui, found: &Found) {
        let [friends_level, mic_level, music_level] = self.levels;
        let icons = [&self.pictures.friends, &self.pictures.mic, &self.pictures.music].map(Clone::clone);
        ui.columns(3, |columns| {
            strip(&mut columns[0], &icons[0], "Mobile", LIME, |ui| {
                let speakers = self.session.speakers();
                let list = choices(&found.speakers);
                if let Some(id) = picker(ui, "speakers", "Default speakers", speakers.as_deref(), &list) {
                    self.session.set_speakers(id);
                }
                ui.add_space(8.0);
                let mut volume = share_audio::friends_volume();
                if fader(ui, "Mobile", friends_level, &mut volume, share_audio::LOUDEST) {
                    share_audio::set_friends_volume(volume);
                }
                ui.add_space(8.0);
                let deafened = share_audio::deafened();
                if foot(ui, if deafened { "Muted" } else { "Mute" }, deafened, true) {
                    share_audio::set_deafened(!deafened);
                }
            });

            strip(&mut columns[1], &icons[1], "Your mic", CYAN, |ui| {
                let mic = self.session.mic();
                let list = choices(&found.mics);
                if let Some(id) = picker(ui, "mic", "Default mic", mic.as_deref(), &list) {
                    self.session.set_mic(id);
                }
                ui.add_space(8.0);
                let mut volume = share_audio::mic_volume();
                if fader(ui, "Your mic", mic_level, &mut volume, share_audio::LOUDEST) {
                    share_audio::set_mic_volume(volume);
                }
                ui.add_space(8.0);
                let muted = share_audio::muted();
                if foot(ui, if muted { "Muted" } else { "Mute" }, muted, true) {
                    share_audio::set_muted(!muted);
                }
            });

            strip(&mut columns[2], &icons[2], "PC", AMBER, |ui| {
                let shared = share_audio::shared();
                let list: Vec<_> = found.apps.iter().map(|a| (a.name.clone(), a.name.clone())).collect();
                if let Some(name) = picker(ui, "app", "Share an app", shared.as_deref(), &list) {
                    match name.and_then(|n| found.apps.iter().find(|a| a.name == n)) {
                        Some(app) => self.music_problem = share_audio::start(app.clone()).err(),
                        None => self.stop_music(),
                    }
                }
                ui.add_space(8.0);
                let mut volume = share_audio::volume();
                if fader(ui, "PC", music_level, &mut volume, share_audio::LOUDEST) {
                    share_audio::set_volume(volume);
                }
                ui.add_space(8.0);
                let paused = share_audio::paused();
                if foot(ui, if paused { "Muted" } else { "Mute" }, paused, shared.is_some()) {
                    share_audio::set_paused(!paused);
                }
                if let Some(why) = &self.music_problem {
                    ui.label(RichText::new(why).color(RED));
                }
            });
        });
    }

    fn stop_music(&mut self) {
        share_audio::stop();
        self.music_problem = None;
    }

    /// The two keys of each shortcut; clicking one changes it.
    fn shortcut_card(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut board = shortcuts::lock(&self.board);
            ui.label(RichText::new("Shortcuts").size(16.0).strong().color(INK));
            egui::Grid::new("shortcuts").min_col_width(0.0).spacing([10.0, 8.0]).show(ui, |ui| {
                for action in Action::ALL {
                    ui.label(RichText::new(action.label()).color(SOFT));
                    for (part, key) in board.shortcuts.get(action).into_iter().enumerate() {
                        if part == 1 {
                            ui.label(RichText::new("+").color(SOFT));
                        }
                        let changing = board.changing == Some((action, part));
                        let (text, fill, ink) = if changing {
                            ("Press a key".to_owned(), LIME, GROUND)
                        } else {
                            (shortcuts::name(key), RAISED, INK)
                        };
                        let button = egui::Button::new(RichText::new(text.clone()).color(ink))
                            .fill(fill)
                            .corner_radius(8)
                            .min_size([110.0, 32.0].into());
                        let response = ui.add(button);
                        response.widget_info(|| {
                            let which = if part == 0 { "first" } else { "second" };
                            let label = format!("{} {which} key: {text}", action.label());
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label)
                        });
                        if response.clicked() {
                            board.changing = Some((action, part));
                            board.problem = None;
                        }
                    }
                    ui.end_row();
                }
            });
            match &board.problem {
                Some(why) => ui.label(RichText::new(why).color(RED)),
                None => ui.label(RichText::new("Click a key to change it. Esc cancels.").color(SOFT)),
            };
        });
    }

    /// The phone's screen beside the page. The mouse works it like a finger.
    fn screen_panel(&mut self, ui: &mut egui::Ui, phone: Option<&adb::Phone>) {
        // Another phone picked: watch that one.
        if let Some(phone) = phone
            && self.screen_serial.as_ref() != Some(&phone.serial)
        {
            self.show_screen(phone, ui.ctx());
        }
        // Esc brings the controls back, and so does having nothing to show.
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if self.full && (esc || phone.is_none() || self.screen.problem().is_some()) {
            self.leave_full(ui.ctx());
        }
        if let Some((shape, pixels)) = self.screen.take_picture() {
            let picture = egui::ColorImage::from_rgb(shape, &pixels);
            match &mut self.screen_texture {
                Some(texture) => texture.set(picture, egui::TextureOptions::LINEAR),
                None => self.screen_texture = Some(ui.ctx().load_texture("screen", picture, egui::TextureOptions::LINEAR)),
            }
        }
        if let Some(why) = self.screen.problem() {
            ui.label(RichText::new(why).color(RED));
        } else if phone.is_none() {
            ui.label(RichText::new("No phone. Turn on USB or wireless debugging on it.").color(AMBER));
        } else if self.screen_texture.is_none() {
            ui.label(RichText::new("Waiting for the phone's screen. Unlock it if nothing shows.").color(SOFT));
        }
        if !self.screen.running()
            && let Some(phone) = phone
        {
            let again = egui::Button::new(RichText::new("Try again").color(INK)).fill(RAISED).corner_radius(8);
            if ui.add_sized([200.0, 36.0], again).clicked() {
                self.show_screen(phone, ui.ctx());
            }
        }
        let (Some(phone), Some(texture), Some(size)) = (phone, self.screen_texture.clone(), self.screen.size()) else {
            return;
        };
        let wanted = if size.0 > size.1 { WIDE_SCREEN_WIDTH } else { SCREEN_WIDTH };
        let serial = phone.serial.as_str();
        // Asked for by shortcut, perhaps before there was a picture.
        if std::mem::take(&mut self.fill_wanted) && !self.full {
            self.fill_window(ui.ctx(), serial, size);
        }
        if self.full {
            self.shape_window(ui.ctx(), size);
        }
        let time = ui.input(|i| i.time);
        if wanted != self.side_width && !self.full && time >= self.settle_until {
            widen(ui.ctx(), wanted - self.side_width);
            self.side_width = wanted;
        }
        // Filling the window is the picture alone. Otherwise its top lines up
        // with the first card on the left, and the buttons under it with the
        // bottom of the last one, or lower for a phone held upright.
        let shape = texture.size_vec2();
        let column = ui.max_rect();
        let (cards_top, cards_bottom) = self.cards;
        let top = cards_top.max(ui.cursor().top());
        let (shown, bottom) = if self.full {
            let room = ui.available_size();
            (shape * (room.x / shape.x).min(room.y / shape.y), column.bottom())
        } else {
            // Two pixels each side are left for the edge round the picture.
            let width = column.width() - 4.0;
            let full_width = top + 4.0 + shape.y * width / shape.x + UNDER_SCREEN;
            let bottom = full_width.max(cards_bottom).min(column.bottom());
            let height = (bottom - UNDER_SCREEN - top - 4.0).max(100.0);
            (shape * (width / shape.x).min(height / shape.y), bottom)
        };
        let image = egui::Image::new(egui::load::SizedTexture::new(&texture, shown)).sense(egui::Sense::click_and_drag());
        let response = if self.full {
            ui.centered_and_justified(|ui| ui.add(image)).inner
        } else {
            let at = egui::pos2(column.center().x - shown.x / 2.0, top + 2.0);
            ui.put(egui::Rect::from_min_size(at, shown), image)
        };
        // A coloured edge, heavier while the mouse is on the phone.
        let edge = egui::Stroke::new(if response.contains_pointer() { 4.0 } else { 2.0 }, LIME);
        let (drawn, side) = if self.full {
            (egui::Rect::from_center_size(response.rect.center(), shown), egui::StrokeKind::Inside)
        } else {
            (response.rect, egui::StrokeKind::Outside)
        };
        ui.painter().rect_stroke(drawn, 6, edge, side);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, "The phone's screen"));

        self.use_phone(ui, &response, serial, size);
        if self.full {
            // Said for a few seconds: there are no buttons to show the way out.
            let left = self.full_since + 5.0 - ui.input(|i| i.time);
            if left > 0.0 {
                let font = egui::FontId::proportional(20.0);
                let words = format!("{} or Esc brings the controls back. Right-click is Back.", self.fill_keys());
                let painter = ui.painter();
                let words = painter.layout_no_wrap(words.to_owned(), font, INK);
                let at = egui::pos2(drawn.center().x - words.size().x / 2.0, drawn.top() + 24.0);
                let back = egui::Rect::from_min_size(at, words.size()).expand(12.0);
                painter.rect_filled(back, 10, GROUND.gamma_multiply(0.85));
                painter.galley(at, words, INK);
                ui.ctx().request_repaint_after(Duration::from_secs_f64(left));
            }
            return;
        }
        let buttons = egui::Rect::from_min_max(egui::pos2(column.left(), bottom - 32.0), egui::pos2(column.right(), bottom));
        let hint = buttons.translate(egui::vec2(0.0, -40.0));
        ui.put(hint, egui::Label::new(RichText::new("Your mouse works on the picture. Right-click is Back.").color(SOFT)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 4.0 * ui.spacing().item_spacing.x) / 5.0;
                let button = |name| egui::Button::new(RichText::new(name).color(INK)).fill(RAISED).corner_radius(8);
                for (name, key) in [("Back", 4), ("Home", 3), ("Recents", 187)] {
                    if ui.add_sized([width, 32.0], button(name)).clicked() {
                        self.control.send(serial, format!("input keyevent {key}"));
                    }
                }
                if ui.add_sized([width, 32.0], button("Rotate")).clicked() {
                    self.turn(serial, size);
                }
                let keys = format!("Shortcut: {}", self.fill_keys());
                if ui.add_sized([width, 32.0], button("Fill window")).on_hover_text(keys).clicked() {
                    self.fill_window(ui.ctx(), serial, size);
                }
            });
        });
    }

    /// Fill window's shortcut, as it's written.
    fn fill_keys(&self) -> String {
        shortcuts::lock(&self.board).shortcuts.get(Action::Fill).map(shortcuts::name).join(" + ")
    }

    /// Gives the whole window to the phone, turned on its side if what it shows
    /// can turn.
    fn fill_window(&mut self, ctx: &egui::Context, serial: &str, size: control::Size) {
        let (time, inner, outer) =
            ctx.input(|i| (i.time, i.viewport().inner_rect, i.viewport().outer_rect));
        let Some(inner) = inner else { return };
        self.full = true;
        self.full_since = time;
        self.before_full = inner.size();
        self.place_before_full = outer.map(|o| o.min);
        self.filled = egui::Vec2::ZERO;
        // An upright phone makes a narrower window than the controls need.
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(300.0, 300.0)));
        if size.0 < size.1 {
            self.turn(serial, size);
        }
    }

    /// Resizes the filled window when the phone's shape changes, about its
    /// middle so it doesn't run off one side.
    fn shape_window(&mut self, ctx: &egui::Context, size: control::Size) {
        let shape = egui::Vec2::from(control::window_for(size));
        let (inner, outer) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().outer_rect));
        let (Some(inner), Some(outer)) = (inner, outer) else { return };
        if shape == self.filled {
            return;
        }
        self.filled = shape;
        let at = egui::pos2((outer.min.x - (shape.x - inner.width()) / 2.0).max(0.0), outer.min.y);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(shape));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(at));
    }

    /// Turns the phone the other way up, keeping how it was to put back.
    fn turn(&mut self, serial: &str, size: control::Size) {
        let mut rotated = self.rotated.lock().unwrap_or_else(|e| e.into_inner());
        if rotated.is_none() {
            let was = "settings get system accelerometer_rotation; settings get system user_rotation";
            *rotated = adb::run(Some(serial), &["shell", was])
                .ok()
                .map(|was| (serial.to_owned(), control::restore(&was)));
        }
        drop(rotated);
        self.control.send(serial, control::rotate(size));
    }

    /// Back to the controls, with the window and the phone as they were.
    fn leave_full(&mut self, ctx: &egui::Context) {
        self.full = false;
        self.settle_until = ctx.input(|i| i.time) + 3.0;
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::Vec2::from(SMALLEST)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(self.before_full));
        if let Some(at) = self.place_before_full {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(at));
        }
        self.restore_rotation();
    }

    /// The mouse over the picture is a pen on the phone.
    fn use_phone(&mut self, ui: &egui::Ui, response: &egui::Response, serial: &str, size: control::Size) {
        let rect = response.rect;
        let facing = self.screen.facing();
        let place = |at: egui::Pos2| {
            let at = (at - rect.min) / rect.size();
            [at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0)]
        };
        let over = response.contains_pointer();
        let (events, latest, now) = ui.input(|i| (i.events.clone(), i.pointer.latest_pos(), i.time));
        // In order, so a press and its release within one frame both arrive.
        for event in events {
            let (buttons, at) = match event {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } => {
                    if pressed && over && rect.contains(pos) {
                        // The pen has to be seen coming before it can touch.
                        if self.pen.0 == 0 {
                            self.control.pen(serial, control::NEAR, place(pos), facing);
                        }
                        (control::TOUCHING, pos)
                    } else if !pressed && self.pen.0 == control::TOUCHING {
                        (control::NEAR, pos)
                    } else {
                        continue;
                    }
                }
                egui::Event::PointerButton { button: egui::PointerButton::Secondary, pressed: true, .. } if over => {
                    self.control.send(serial, "input keyevent 4".to_owned());
                    continue;
                }
                // A drag goes on past the edge of the picture until let go.
                egui::Event::PointerMoved(pos) if self.pen.0 == control::TOUCHING => (control::TOUCHING, pos),
                egui::Event::PointerMoved(pos) if over && rect.contains(pos) && now >= self.wheel.busy_until => {
                    (control::NEAR, pos)
                }
                egui::Event::MouseWheel { delta, .. } if over && delta.y != 0.0 && self.pen.0 != control::TOUCHING => {
                    self.wheel.turn(delta.y.signum());
                    continue;
                }
                _ => continue,
            };
            self.pen = (buttons, place(at));
            self.control.pen(serial, buttons, self.pen.1, facing);
        }
        if let Some(at) = latest
            && let Some(notches) = self.wheel.due(now)
        {
            // Android ignores a swipe while the pen hovers.
            self.lift(serial);
            self.control.send(serial, control::scroll(size, place(at), notches));
        }
        if self.wheel.waiting() {
            ui.ctx().request_repaint_after(Duration::from_secs_f64((self.wheel.busy_until - now).max(0.0)));
        }
        // Gone from the picture: the pen is taken away.
        if !over && self.pen.0 == control::NEAR {
            self.lift(serial);
        }
        if over && let Some(at) = latest {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            arrow(ui.painter(), at);
        }
    }

    fn lift(&mut self, serial: &str) {
        if self.pen.0 != 0 {
            self.pen.0 = 0;
            self.control.pen(serial, 0, self.pen.1, self.screen.facing());
        }
    }

    fn restore_rotation(&mut self) {
        put_back(&self.rotated);
    }

    fn show_screen(&mut self, phone: &adb::Phone, ctx: &egui::Context) {
        if self.screen_serial.as_ref().is_some_and(|serial| *serial != phone.serial) {
            self.restore_rotation();
        }
        let ctx = ctx.clone();
        self.screen_serial = Some(phone.serial.clone());
        self.screen_texture = None;
        self.screen.start(phone.serial.clone(), move || ctx.request_repaint());
        // Plugged in now, so it's there by the time the mouse reaches it.
        self.pen = (0, [0.0; 2]);
        self.control.pen(&phone.serial, 0, self.pen.1, 0);
    }

    fn close_screen(&mut self) {
        self.fill_wanted = false;
        self.restore_rotation();
        self.screen.stop();
        self.control.stop();
        self.screen_open = false;
        self.screen_serial = None;
        self.screen_texture = None;
    }

    /// Opens or closes the screen, and widens or narrows the window to suit.
    fn toggle_screen(&mut self, ctx: &egui::Context, phone: Option<&adb::Phone>) {
        if self.screen_open && self.full {
            self.leave_full(ctx);
            self.close_screen();
            let size = self.before_full - egui::vec2(self.side_width, 0.0);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        } else if self.screen_open {
            self.close_screen();
            widen(ctx, -self.side_width);
        } else if let Some(phone) = phone {
            self.open_screen(ctx, phone, SCREEN_WIDTH);
        }
        self.screen_wanted = false;
    }

    /// Shows the phone's screen beside the page, widening the window by `by`.
    fn open_screen(&mut self, ctx: &egui::Context, phone: &adb::Phone, by: f32) {
        self.screen_open = true;
        self.side_width = SCREEN_WIDTH;
        self.show_screen(phone, ctx);
        widen(ctx, by);
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, phone: Option<&adb::Phone>) {
        ui.spacing_mut().interact_size.y = 32.0;
        let mut settings = *self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let before = settings;
        let card = |ui: &mut egui::Ui, title: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(title).size(16.0).strong().color(INK));
                add(ui);
            });
            ui.add_space(12.0);
        };

        card(ui, "General", &mut |ui| {
            let mut at_startup = self.at_startup;
            let toggled = ui.checkbox(&mut at_startup, "Run EQcall when Windows starts").changed();
            let hidden = egui::Checkbox::new(&mut settings.start_in_tray, "Start in the tray, without the window");
            let restyled = ui.add_enabled(at_startup && self.tray, hidden).changed();
            if toggled || (restyled && at_startup) {
                self.settings_problem = startup::set(at_startup, settings.start_in_tray).err();
                self.at_startup = startup::enabled();
            }
            let keep = egui::Checkbox::new(&mut settings.close_to_tray, "Keep running in the tray when closed");
            ui.add_enabled(self.tray, keep);
            ui.label(RichText::new("Quit from the tray icon's menu.").color(SOFT));
        });

        let setting_up = self.setup.state();
        card(ui, "Phone", &mut |ui| {
            ui.label(RichText::new("Installs the phone app over USB or wireless debugging, allows its notification and lets it run in the background.").color(SOFT));
            let text = match (&setting_up, phone) {
                (setup::State::Working, _) => "Setting up...".to_owned(),
                (_, Some(phone)) => format!("Set up {}", phone.model.replace('_', " ")),
                (_, None) => "Set up phone".to_owned(),
            };
            let enabled = phone.is_some() && setting_up != setup::State::Working;
            let button = egui::Button::new(RichText::new(text).color(INK)).fill(RAISED).corner_radius(8);
            if ui.add_enabled_ui(enabled, |ui| ui.add_sized([200.0, 36.0], button)).inner.clicked()
                && let Some(phone) = phone
            {
                let ctx = ui.ctx().clone();
                self.setup.start(phone.serial.clone(), move || ctx.request_repaint());
            }
            match &setting_up {
                setup::State::Done => {
                    ui.label(RichText::new("The phone is set up.").color(LIME));
                }
                setup::State::Failed(why) => {
                    ui.label(RichText::new(why).color(RED));
                }
                setup::State::Idle | setup::State::Working => {}
            }
            if phone.is_none() {
                ui.label(RichText::new("No phone. Turn on USB or wireless debugging on it.").color(AMBER));
            }
            ui.add_space(10.0);
            pair_section(ui, &self.pairing);
        });

        let state = self.updater.state();
        card(ui, "Updates", &mut |ui| {
            ui.label(RichText::new(format!("Version {}", update::VERSION)).color(SOFT));
            ui.checkbox(&mut settings.auto_update, "Update automatically");
            let (button, note, ink) = match &state {
                State::Unchecked => ("Check for updates".to_owned(), String::new(), SOFT),
                State::Checking => ("Checking...".to_owned(), String::new(), SOFT),
                State::UpToDate => ("Check for updates".to_owned(), "You have the newest version.".to_owned(), SOFT),
                State::Available(tag) => (format!("Update to {tag}"), format!("{tag} is out."), LIME),
                State::Installing(tag) => ("Downloading...".to_owned(), format!("Getting {tag}."), AMBER),
                State::Ready(tag) => ("Restart EQcall".to_owned(), format!("{tag} is installed. EQcall is restarting by itself."), LIME),
                State::Failed(why) => ("Try again".to_owned(), why.clone(), RED),
            };
            if !note.is_empty() {
                ui.label(RichText::new(note).color(ink));
            }
            let busy = matches!(state, State::Checking | State::Installing(_));
            let pressed = egui::Button::new(RichText::new(button).color(INK)).fill(RAISED).corner_radius(8);
            if ui.add_enabled_ui(!busy, |ui| ui.add_sized([200.0, 36.0], pressed)).inner.clicked() {
                if matches!(state, State::Ready(_)) {
                    RESTART.store(true, Ordering::Release);
                    QUIT.store(true, Ordering::Release);
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    let ctx = ui.ctx().clone();
                    let install = matches!(state, State::Available(_)) || settings.auto_update;
                    self.updater.check(install, move || ctx.request_repaint());
                }
            }
        });

        self.shortcut_card(ui);
        if settings != before {
            *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
            self.settings_problem = settings.save().err();
        }
        if let Some(why) = &self.settings_problem {
            ui.label(RichText::new(why).color(RED));
        }
    }

    /// Takes the newest levels; a bar falls in two thirds of a second.
    fn follow_levels(&mut self, seconds: f32) {
        let sources = [Source::Friends, Source::Mic, Source::Music];
        for (held, source) in self.levels.iter_mut().zip(sources) {
            *held = share_audio::level(source).max(*held - seconds * 1.5);
        }
    }
}

/// Windows' arrow, black with a white edge, its tip at `tip`.
fn arrow(painter: &egui::Painter, tip: egui::Pos2) {
    let point = |(x, y): (f32, f32)| tip + egui::vec2(x, y);
    let fill = |corners: &[(f32, f32)]| {
        let corners = corners.iter().copied().map(point).collect();
        painter.add(egui::Shape::convex_polygon(corners, Color32::BLACK, egui::Stroke::NONE));
    };
    // The shape has notches, so it's filled in pieces that don't.
    fill(&[(0.0, 0.0), (4.5, 13.0), (0.0, 17.0)]);
    fill(&[(0.0, 0.0), (12.0, 12.0), (4.5, 13.0)]);
    fill(&[(4.5, 13.0), (7.5, 12.0), (10.5, 18.5), (7.5, 20.0)]);
    let edge = [(0.0, 0.0), (12.0, 12.0), (7.5, 12.0), (10.5, 18.5), (7.5, 20.0), (4.5, 13.0), (0.0, 17.0)];
    let edge = edge.into_iter().map(point).collect();
    painter.add(egui::Shape::closed_line(edge, egui::Stroke::new(1.5, Color32::WHITE)));
}

/// Makes the window wider, or narrower when `by` is negative.
/// How much wider a window this wide gets when the screen opens by itself.
fn room_for_screen(width: f32) -> f32 {
    (DEFAULT_SIZE[0] - width).clamp(0.0, SCREEN_WIDTH)
}

fn widen(ctx: &egui::Context, by: f32) {
    if let Some(window) = ctx.input(|i| i.viewport().inner_rect) {
        let size = egui::vec2((window.width() + by).max(520.0), window.height());
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }
}

impl eframe::App for EqCall {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let keep = self.tray && self.settings.lock().unwrap_or_else(|e| e.into_inner()).close_to_tray;
        if keep && !QUIT.load(Ordering::Acquire) && ui.input(|i| i.viewport().close_requested()) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::hide();
            // Nobody is watching it, or there to stop the voice test.
            self.voice_test = None;
            if self.screen_open {
                self.toggle_screen(ui.ctx(), None);
                // Back when the window is.
                self.screen_wanted = true;
            }
        }
        // Not on the first frame: the window is shown after it's drawn.
        if self.hide_in > 0 {
            self.hide_in -= 1;
            if self.hide_in == 0 {
                tray::hide();
            } else {
                ui.ctx().request_repaint();
            }
        }
        // Folded away, or on another page: stop playing your voice.
        if !std::mem::take(&mut self.mixer_seen) {
            self.voice_test = None;
        }
        let found = self.found.clone();
        let found = found.lock().unwrap_or_else(|e| e.into_inner());
        let status = self.session.status();
        self.follow_levels(ui.input(|i| i.stable_dt).min(0.1));
        let picked = found
            .phones
            .iter()
            .find(|p| Some(&p.serial) == self.phone.as_ref())
            .or(found.phones.first())
            .cloned();
        *self.target.lock().unwrap_or_else(|e| e.into_inner()) = picked.as_ref().map(|p| p.serial.clone());

        // Opening EQcall shows the phone's screen, once there's a phone and a
        // window to show it in.
        if self.screen_wanted
            && self.hide_in == 0
            && (!self.tray || tray::showing())
            && let Some(phone) = &picked
        {
            self.screen_wanted = false;
            if !self.screen_open {
                let width = ui.input(|i| i.viewport().inner_rect).map_or(DEFAULT_SIZE[0], |r| r.width());
                self.open_screen(ui.ctx(), phone, room_for_screen(width));
            }
        }

        if FILL.swap(false, Ordering::AcqRel) {
            if self.full {
                self.leave_full(ui.ctx());
            } else if self.screen_open {
                self.fill_wanted = true;
            } else if picked.is_some() {
                self.toggle_screen(ui.ctx(), picked.as_ref());
                self.fill_wanted = true;
            }
        }
        if self.full && self.screen_open {
            egui::Frame::new().fill(Color32::BLACK).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.screen_panel(ui, picked.as_ref());
            });
            return;
        }
        egui::Frame::new().fill(GROUND).inner_margin(20).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let space = ui.available_size();
            let side = self.screen_open;
            let width = if side { space.x - self.side_width } else { space.x };
            let down = egui::Layout::top_down(egui::Align::Min);
            ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(width, space.y), down, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.horizontal(|ui| {
                picture(ui, &self.pictures.mark, 36.0);
                ui.label(RichText::new("EQcall").size(26.0).strong().color(INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let news = matches!(self.updater.state(), State::Available(_) | State::Ready(_));
                    let (text, fill, ink) = match (self.settings_open, news) {
                        (true, _) => ("Back", RAISED, INK),
                        (false, true) => ("Settings: update", LIME, GROUND),
                        (false, false) => ("Settings", RAISED, INK),
                    };
                    let button = egui::Button::new(RichText::new(text).color(ink))
                        .fill(fill)
                        .corner_radius(8)
                        .min_size([0.0, 32.0].into());
                    if ui.add(button).clicked() {
                        self.settings_open = !self.settings_open;
                        self.at_startup = startup::enabled();
                    }
                    let text = if self.screen_open { "Hide screen" } else { "Screen" };
                    let watch = egui::Button::new(RichText::new(text).color(INK))
                        .fill(RAISED)
                        .corner_radius(8)
                        .min_size([0.0, 32.0].into());
                    if ui.add_enabled(self.screen_open || picked.is_some(), watch).clicked() {
                        self.toggle_screen(ui.ctx(), picked.as_ref());
                    }
                    let label = picked.as_ref().map_or_else(|| "No phone".to_owned(), adb::Phone::label);
                    egui::ComboBox::from_id_salt("phone").selected_text(label).show_ui(ui, |ui| {
                        for phone in &found.phones {
                            let on = picked.as_ref() == Some(phone);
                            if ui.selectable_label(on, phone.label()).clicked() {
                                self.phone = Some(phone.serial.clone());
                            }
                        }
                    });
                });
            });
            ui.add_space(8.0);
            if self.settings_open {
                self.settings_page(ui, picked.as_ref());
                return;
            }

            let (text, color) = match &status {
                Status::Off if picked.is_none() => {
                    ("Plug your phone in, or turn on wireless debugging.".to_owned(), AMBER)
                }
                Status::Off => ("Join a PS party on your phone, then move it here.".to_owned(), SOFT),
                Status::Connecting => ("Connecting to your phone...".to_owned(), AMBER),
                Status::Live => ("The party is on this PC.".to_owned(), LIME),
                Status::Failed(why) => (why.clone(), RED),
            };
            let card = egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if status == Status::Live {
                        wave(ui, &self.pictures.wave);
                    }
                    ui.label(RichText::new(text).size(15.0).color(color));
                });
                if let Some(problem) = &found.problem {
                    ui.label(RichText::new(problem).color(RED));
                }
                ui.add_space(10.0);
                let on = matches!(status, Status::Live | Status::Connecting);
                let (label, fill, ink) = if on {
                    ("Send back to phone", RAISED, INK)
                } else {
                    let again = matches!(status, Status::Failed(_));
                    (if again { "Try again" } else { "Move party to PC" }, LIME, GROUND)
                };
                let button = egui::Button::new(RichText::new(label).size(17.0).strong().color(ink))
                    .fill(fill)
                    .corner_radius(12)
                    .min_size([ui.available_width(), 52.0].into());
                if ui
                    .add_enabled_ui(on || picked.is_some(), |ui| ui.add_sized([ui.available_width(), 52.0], button))
                    .inner
                    .clicked() {
                    if on {
                        self.session.stop();
                    } else if let Some(phone) = &picked {
                        let ctx = ui.ctx().clone();
                        self.session.start(phone.serial.clone(), move || ctx.request_repaint());
                    }
                }
            });
            ui.add_space(12.0);
            self.mixer(ui, &found);
            self.keep_volumes(ui);
            self.cards = (card.response.rect.top(), ui.min_rect().bottom());
            ui.add_space(12.0);
            self.voice_mixer(ui);
            });
            });
            if side {
                let rest = egui::vec2(ui.available_width(), space.y);
                ui.allocate_ui_with_layout(rest, down, |ui| self.screen_panel(ui, picked.as_ref()));
            }
            });
        });
        let moving = status == Status::Live
            || share_audio::shared().is_some()
            || self.levels.iter().any(|&l| l > 0.0);
        ui.ctx().request_repaint_after(Duration::from_millis(if moving { 33 } else { 500 }));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        tray::remove();
        self.restore_rotation();
        self.screen.stop();
        self.session.stop();
        share_audio::stop();
        // Busy pairing right now: the reverse dies with the cable anyway.
        if let Ok(mut links) = self.links.try_lock() {
            links.drop_all();
        }
    }
}

/// Pairing a phone over Wi-Fi by having it scan a code.
fn pair_section(ui: &mut egui::Ui, pairing: &Pairing) {
    let state = pairing.state();
    let waiting = matches!(state, pair::State::Waiting(_));
    let text = if waiting { "Cancel" } else { "Pair with QR code" };
    let button = egui::Button::new(RichText::new(text).color(INK)).fill(RAISED).corner_radius(8);
    if ui.add_sized([200.0, 36.0], button).clicked() {
        if waiting {
            pairing.cancel();
        } else {
            let ctx = ui.ctx().clone();
            pairing.start(move || ctx.request_repaint());
        }
    }
    match state {
        pair::State::Waiting(code) => {
            ui.label(RichText::new(
                "On the phone: Developer options, Wireless debugging, Pair device with QR code. Use the same Wi-Fi as this PC.",
            ).color(SOFT));
            draw_code(ui, &code);
        }
        pair::State::Done => {
            ui.label(RichText::new("Paired. The phone shows at the top in a moment.").color(LIME));
        }
        pair::State::Failed(why) => {
            ui.label(RichText::new(why).color(RED));
        }
        pair::State::Idle => {}
    }
}

/// The code, dark on white with the white edge scanners need.
fn draw_code(ui: &mut egui::Ui, code: &pair::Code) {
    const EDGE: usize = 4;
    // Whole pixels per square, so the squares meet without seams.
    let scale = ui.ctx().pixels_per_point();
    let square = (240.0 * scale / (code.side + 2 * EDGE) as f32).floor() / scale;
    let side = square * (code.side + 2 * EDGE) as f32;
    let (area, response) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, "Pairing QR code"));
    ui.painter().rect_filled(area, 8.0, egui::Color32::WHITE);
    for (at, _) in code.dark.iter().enumerate().filter(|(_, dark)| **dark) {
        let place = egui::vec2((at % code.side + EDGE) as f32, (at / code.side + EDGE) as f32);
        let cell = egui::Rect::from_min_size(area.min + place * square, egui::Vec2::splat(square));
        ui.painter().rect_filled(cell, 0.0, egui::Color32::BLACK);
    }
}

/// Does what a shortcut says, even while the window is minimized.
fn watch_shortcuts(board: SharedBoard, session: Session, target: Arc<Mutex<Option<String>>>, ctx: egui::Context) {
    let repaint = ctx.clone();
    shortcuts::watch(
        board,
        move |action| {
            let serial = target.lock().unwrap_or_else(|e| e.into_inner()).clone();
            act(action, &session, serial, &ctx);
        },
        move || repaint.request_repaint(),
    );
}

/// The icon by the clock and what its menu does.
fn start_tray(session: Session, target: Arc<Mutex<Option<String>>>, ctx: egui::Context) -> bool {
    tray::start(move |pick| {
        let serial = target.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match pick {
            tray::Pick::Open => tray::show(),
            tray::Pick::Mic => act(Action::Mic, &session, serial, &ctx),
            tray::Pick::Deafen => act(Action::Friends, &session, serial, &ctx),
            tray::Pick::Quit => {
                QUIT.store(true, Ordering::Release);
                tray::close();
            }
        }
    })
}

/// Looks for updates now and then, while that's turned on.
fn update_by_itself(updater: Updater, settings: Arc<Mutex<Settings>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        loop {
            if settings.lock().unwrap_or_else(|e| e.into_inner()).auto_update {
                let ctx = ctx.clone();
                updater.check(true, move || ctx.request_repaint());
            }
            std::thread::sleep(UPDATE_EVERY);
        }
    });
}

/// Starts the new version as soon as one is in place, waiting only for a job on
/// the phone, which would be left half done. A hidden window stays hidden.
/// `tidy` does what closing the window would.
fn restart_when_free(
    updater: Updater,
    links: Arc<Mutex<remote::Links>>,
    exe: Option<std::path::PathBuf>,
    in_use: impl Fn() -> bool + Send + 'static,
    tidy: impl Fn() + Send + 'static,
) {
    let Some(exe) = exe else { return };
    let before = std::env::args().skip_while(|a| a != UPDATED).nth(1);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let state = updater.state();
            let Some(tag) = update::restart_for(&state, in_use(), before.as_deref()) else { continue };
            let mut start = std::process::Command::new(&exe);
            start.args([UPDATED, tag]);
            if !tray::showing() {
                start.arg("--tray");
            }
            tray::remove();
            tidy();
            links.lock().unwrap_or_else(|e| e.into_inner()).drop_all();
            tray::release();
            match start.spawn() {
                Ok(_) => std::process::exit(0),
                Err(why) => {
                    tracing::warn!(error = %why, "can't start the new version");
                    return;
                }
            }
        }
    });
}

fn main() -> eframe::Result {
    // Kept now: an update renames the running file.
    let exe = std::env::current_exe().ok();
    if !tray::only_copy() {
        tray::show_other();
        return Ok(());
    }
    update::clean_up();
    let hidden = std::env::args().any(|a| a == "--tray");
    let icon = eframe::icon_data::from_png_bytes(MARK).expect("a PNG from art/");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size(DEFAULT_SIZE)
            .with_min_inner_size(SMALLEST),
        ..Default::default()
    };
    let running = exe.clone();
    let ran = eframe::run_native(
        "EQcall",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            let found = Arc::new(Mutex::new(Found::default()));
            let session = Session::default();
            let links = Arc::new(Mutex::new(remote::Links::default()));
            let target = Arc::new(Mutex::new(None));
            look_around(found.clone(), cc.egui_ctx.clone(), session.clone(), links.clone(), target.clone());
            let board = SharedBoard::default();
            shortcuts::lock(&board).shortcuts = shortcuts::Shortcuts::load();
            let tray = start_tray(session.clone(), target.clone(), cc.egui_ctx.clone());
            let settings = Arc::new(Mutex::new(Settings::load()));
            let saved = *settings.lock().unwrap_or_else(|e| e.into_inner());
            share_audio::set_voice(saved.voice);
            share_audio::set_volumes(saved.volumes);
            let updater = Updater::default();
            update_by_itself(updater.clone(), settings.clone(), cc.egui_ctx.clone());
            let (setup, pairing, screen) = (Setup::default(), Pairing::default(), Screen::default());
            let rotated = Turned::default();
            let in_use = {
                let (setup, pairing) = (setup.clone(), pairing.clone());
                move || setup.state() == setup::State::Working || matches!(pairing.state(), pair::State::Waiting(_))
            };
            let tidy = {
                let (session, screen, rotated) = (session.clone(), screen.clone(), rotated.clone());
                move || {
                    put_back(&rotated);
                    screen.stop();
                    session.stop();
                    share_audio::stop();
                }
            };
            restart_when_free(updater.clone(), links.clone(), running, in_use, tidy);
            watch_shortcuts(board.clone(), session.clone(), target.clone(), cc.egui_ctx.clone());
            Ok(Box::new(EqCall {
                session,
                board,
                target,
                found,
                phone: None,
                music_problem: None,
                voice_test: None,
                test_problem: None,
                mixer_seen: false,
                levels: [0.0; 3],
                pictures: Pictures::load(&cc.egui_ctx),
                links,
                settings,
                settings_open: false,
                settings_problem: None,
                at_startup: startup::enabled(),
                updater,
                setup,
                pairing,
                screen,
                screen_open: false,
                screen_wanted: true,
                screen_serial: None,
                control: Control::default(),
                pen: (0, [0.0; 2]),
                wheel: control::Wheel::default(),
                cards: (0.0, 0.0),
                rotated,
                side_width: SCREEN_WIDTH,
                full: false,
                full_since: 0.0,
                before_full: egui::Vec2::ZERO,
                place_before_full: None,
                filled: egui::Vec2::ZERO,
                fill_wanted: false,
                settle_until: 0.0,
                screen_texture: None,
                tray,
                hide_in: if hidden && tray { 2 } else { 0 },
            }))
        }),
    );
    if RESTART.load(Ordering::Acquire)
        && let Some(exe) = exe
    {
        tray::release();
        if let Err(why) = std::process::Command::new(exe).spawn() {
            tracing::warn!(error = %why, "can't start the new version");
        }
    }
    ran
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn opening_the_screen_by_itself_only_widens_a_narrow_window() {
        assert_eq!(room_for_screen(DEFAULT_SIZE[0]), 0.0, "as EQcall opens");
        assert_eq!(room_for_screen(1400.0), 0.0, "made wider by hand");
        assert_eq!(room_for_screen(520.0), 362.0, "narrowed by closing to the tray");
        assert_eq!(room_for_screen(100.0), SCREEN_WIDTH);
    }
}
