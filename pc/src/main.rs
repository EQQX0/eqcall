// SPDX-License-Identifier: GPL-3.0-or-later
//! EQcall: a PS party from the phone, on this PC.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adb;
mod core;
#[path = "win/mod.rs"]
mod platform;
mod pair;
mod party;
mod remote;
mod screen;
mod session;
mod settings;
mod setup;
mod share_audio;
mod shortcuts;
mod update;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering},
    time::Duration,
};

use eframe::egui::{self, Color32, RichText};

use crate::screen::Screen;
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
/// How often a running EQcall looks for a newer version.
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Quitting for real, past "keep running in the tray".
static QUIT: AtomicBool = AtomicBool::new(false);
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
    /// What the three level bars show now.
    levels: [f32; 3],
    board: SharedBoard,
    /// The serial the party shortcut moves it from.
    target: Arc<Mutex<Option<String>>>,
    pictures: Pictures,
    links: Arc<Mutex<remote::Links>>,
    party: Arc<Mutex<Looked>>,
    settings: Arc<Mutex<Settings>>,
    settings_open: bool,
    settings_problem: Option<String>,
    at_startup: bool,
    updater: Updater,
    setup: Setup,
    pairing: Pairing,
    screen: Screen,
    screen_open: bool,
    screen_texture: Option<egui::TextureHandle>,
    /// Whether there's a tray icon to come back from.
    tray: bool,
    /// Frames still to draw before hiding, when started in the tray.
    hide_in: u8,
}

/// The last look at the party on the phone.
#[derive(Default)]
struct Looked {
    party: Option<party::Party>,
    /// The phone `party` was read from.
    serial: Option<String>,
    /// The parties PS App listed at the last Find parties.
    parties: Option<Vec<party::Listed>>,
    problem: Option<String>,
    /// PS App is being driven right now.
    reading: bool,
}

/// What a press on the party card asks of PS App.
enum PartyJob {
    Read,
    List,
    Join(String),
}

/// Clears the card once the phone has left the party it shows, so old names
/// don't stay up.
fn forget_left_parties(looked: Arc<Mutex<Looked>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        // Seen out of a call twice running, as one look can land mid-change.
        let mut out = 0;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let serial = {
                let looked = looked.lock().unwrap_or_else(|e| e.into_inner());
                looked.serial.clone().filter(|_| looked.party.is_some() && !looked.reading)
            };
            out = if serial.is_some_and(|serial| party::left(&serial)) { out + 1 } else { 0 };
            if out == 2 {
                let mut looked = looked.lock().unwrap_or_else(|e| e.into_inner());
                // The list says which one you're in, so it's out of date too.
                (looked.party, looked.parties, out) = (None, None, 0);
                ctx.request_repaint();
            }
        }
    });
}

/// Does `job` on the phone, on its own thread.
fn party_job(looked: Arc<Mutex<Looked>>, serial: String, job: PartyJob, ctx: egui::Context) {
    std::thread::spawn(move || {
        let lock = || looked.lock().unwrap_or_else(|e| e.into_inner());
        lock().serial = Some(serial.clone());
        match job {
            PartyJob::Read => match party::read(&serial) {
                Ok(found) => (lock().party, lock().problem) = (Some(found), None),
                // Old names would read as current ones.
                Err(why) => (lock().party, lock().problem) = (None, Some(why)),
            },
            PartyJob::List => match party::list(&serial) {
                Ok(found) => (lock().parties, lock().problem) = (Some(found), None),
                Err(why) => (lock().parties, lock().problem) = (None, Some(why)),
            },
            PartyJob::Join(name) => {
                let joined = party::join(&serial, &name);
                // The list says who's where, which has just changed.
                let party = joined.is_ok().then(|| party::read(&serial).ok()).flatten();
                let mut looked = lock();
                (looked.party, looked.parties, looked.problem) = (party, None, joined.err());
            }
        }
        lock().reading = false;
        ctx.request_repaint();
    });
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
    }
    ctx.request_repaint();
}

/// A live level bar, as tall as the slider beside it.
fn bar(ui: &mut egui::Ui, name: &str, level: f32) {
    let (rect, response) = ui.allocate_exact_size([12.0, BAR].into(), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4, RAISED);
    let mut fill = rect;
    fill.min.y = rect.max.y - rect.height() * level;
    ui.painter().rect_filled(fill, 4, if share_audio::too_loud(level) { AMBER } else { LIME });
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
    fn mixer(&mut self, ui: &mut egui::Ui, found: &Found) {
        let [friends_level, mic_level, music_level] = self.levels;
        let icons = [&self.pictures.friends, &self.pictures.mic, &self.pictures.music].map(Clone::clone);
        ui.columns(3, |columns| {
            strip(&mut columns[0], &icons[0], "Friends", LIME, |ui| {
                let speakers = self.session.speakers();
                let list = choices(&found.speakers);
                if let Some(id) = picker(ui, "speakers", "Default speakers", speakers.as_deref(), &list) {
                    self.session.set_speakers(id);
                }
                ui.add_space(8.0);
                let mut volume = share_audio::friends_volume();
                if fader(ui, "Friends", friends_level, &mut volume, 200) {
                    share_audio::set_friends_volume(volume);
                }
                ui.add_space(8.0);
                let deafened = share_audio::deafened();
                if foot(ui, if deafened { "Deafened" } else { "Deafen" }, deafened, true) {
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
                if fader(ui, "Your mic", mic_level, &mut volume, 200) {
                    share_audio::set_mic_volume(volume);
                }
                ui.add_space(8.0);
                let muted = share_audio::muted();
                if foot(ui, if muted { "Muted" } else { "Mute" }, muted, true) {
                    share_audio::set_muted(!muted);
                }
            });

            strip(&mut columns[2], &icons[2], "Music", AMBER, |ui| {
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
                if fader(ui, "Music", music_level, &mut volume, share_audio::MUSIC_LOUDEST) {
                    share_audio::set_volume(volume);
                }
                ui.add_space(8.0);
                let paused = share_audio::paused();
                if foot(ui, if paused { "Resume" } else { "Pause" }, paused, shared.is_some()) {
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

    /// The party's name and players, as PS App showed them at the last Refresh.
    fn party_card(&self, ui: &mut egui::Ui, serial: Option<&str>) {
        egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut looked = self.party.lock().unwrap_or_else(|e| e.into_inner());
            let name = looked.party.as_ref().map_or("Party", |p| p.name.as_str());
            let mut job = None;
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let button = egui::Button::new(RichText::new("Refresh").color(INK)).fill(RAISED).corner_radius(8);
                    let enabled = serial.is_some() && !looked.reading;
                    if ui.add_enabled(enabled, button.min_size([96.0, 32.0].into())).clicked() {
                        job = Some(PartyJob::Read);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let name = RichText::new(name).size(16.0).strong().color(INK);
                        ui.add(egui::Label::new(name).truncate());
                    });
                });
            });
            match &looked.party {
                Some(party) => {
                    ui.label(RichText::new(format!("In party ({})", party.count)).color(SOFT));
                    ui.horizontal_wrapped(|ui| {
                        for player in &party.players {
                            let (text, ink) = if player.owner {
                                (format!("{} (owner)", player.name), LIME)
                            } else {
                                (player.name.clone(), INK)
                            };
                            egui::Frame::new().fill(RAISED).corner_radius(8).inner_margin(8).show(ui, |ui| {
                                ui.label(RichText::new(text).color(ink));
                            });
                        }
                    });
                }
                None => {
                    ui.label(RichText::new("Refresh opens PS App on your phone for a moment.").color(SOFT));
                }
            }
            ui.add_space(8.0);
            let enabled = serial.is_some() && !looked.reading;
            let find = egui::Button::new(RichText::new("Find parties").color(INK)).fill(RAISED).corner_radius(8);
            let width = ui.available_width();
            if ui.add_enabled_ui(enabled, |ui| ui.add_sized([width, 32.0], find)).inner.clicked() {
                job = Some(PartyJob::List);
            }
            for listed in looked.parties.iter().flatten() {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if listed.members == "You" {
                            ui.label(RichText::new("You're in it").color(LIME));
                        } else {
                            let join = egui::Button::new(RichText::new("Join").color(INK)).fill(RAISED).corner_radius(8);
                            let join = ui.add_enabled(enabled, join.min_size([96.0, 32.0].into()));
                            // Every row says "Join"; a screen reader needs to know which.
                            join.widget_info(|| {
                                let label = format!("Join {}", listed.name);
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label)
                            });
                            if join.clicked() {
                                job = Some(PartyJob::Join(listed.name.clone()));
                            }
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(RichText::new(&listed.name).color(INK)).truncate());
                                ui.add(egui::Label::new(RichText::new(&listed.members).color(SOFT)).truncate());
                            });
                        });
                    });
                });
            }
            if looked.reading {
                ui.label(RichText::new("Working on your phone. Leave it unlocked.").color(AMBER));
            }
            if let Some(why) = &looked.problem {
                ui.label(RichText::new(why).color(RED));
            }
            if let Some(job) = job
                && let Some(serial) = serial.map(str::to_owned)
            {
                looked.reading = true;
                party_job(self.party.clone(), serial, job, ui.ctx().clone());
            }
        });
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

    /// The phone's screen, as it is now.
    fn screen_page(&mut self, ui: &mut egui::Ui, phone: Option<&adb::Phone>) {
        if let Some(pixels) = self.screen.take_picture() {
            let picture = egui::ColorImage::from_rgb([screen::SIDE; 2], &pixels);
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
        if let Some(texture) = &self.screen_texture {
            let side = ui.available_width().min(ui.available_height()).max(200.0);
            ui.vertical_centered(|ui| {
                let image = egui::Image::new(egui::load::SizedTexture::new(texture, [side, side]));
                ui.add(image).widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Image, true, "The phone's screen")
                });
            });
        }
    }

    fn show_screen(&mut self, phone: &adb::Phone, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.screen.start(phone.serial.clone(), move || ctx.request_repaint());
    }

    fn close_screen(&mut self) {
        self.screen.stop();
        self.screen_open = false;
        self.screen_texture = None;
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
                State::Ready(tag) => ("Restart EQcall".to_owned(), format!("{tag} is installed. EQcall restarts by itself once no party or music is on this PC."), LIME),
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

impl eframe::App for EqCall {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let keep = self.tray && self.settings.lock().unwrap_or_else(|e| e.into_inner()).close_to_tray;
        if keep && !QUIT.load(Ordering::Acquire) && ui.input(|i| i.viewport().close_requested()) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::hide();
            // Nobody is watching it.
            self.close_screen();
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

        egui::Frame::new().fill(GROUND).inner_margin(20).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                picture(ui, &self.pictures.mark, 36.0);
                ui.label(RichText::new("EQcall").size(26.0).strong().color(INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let news = matches!(self.updater.state(), State::Available(_) | State::Ready(_));
                    let (text, fill, ink) = match (self.settings_open || self.screen_open, news) {
                        (true, _) => ("Back", RAISED, INK),
                        (false, true) => ("Settings: update", LIME, GROUND),
                        (false, false) => ("Settings", RAISED, INK),
                    };
                    let button = egui::Button::new(RichText::new(text).color(ink))
                        .fill(fill)
                        .corner_radius(8)
                        .min_size([0.0, 32.0].into());
                    if ui.add(button).clicked() {
                        if self.screen_open {
                            self.close_screen();
                        } else {
                            self.settings_open = !self.settings_open;
                            self.at_startup = startup::enabled();
                        }
                    }
                    if !self.settings_open && !self.screen_open {
                        let watch = egui::Button::new(RichText::new("Screen").color(INK))
                            .fill(RAISED)
                            .corner_radius(8)
                            .min_size([0.0, 32.0].into());
                        if ui.add_enabled(picked.is_some(), watch).clicked()
                            && let Some(phone) = &picked
                        {
                            self.screen_open = true;
                            self.show_screen(phone, ui.ctx());
                        }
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
            if self.screen_open {
                self.screen_page(ui, picked.as_ref());
                return;
            }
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
            egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(16).show(ui, |ui| {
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
            self.party_card(ui, picked.as_ref().map(|p| p.serial.as_str()));
            ui.add_space(12.0);
            self.mixer(ui, &found);
            });
        });
        let moving = status == Status::Live
            || share_audio::shared().is_some()
            || self.levels.iter().any(|&l| l > 0.0);
        ui.ctx().request_repaint_after(Duration::from_millis(if moving { 33 } else { 500 }));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        tray::remove();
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

/// Starts the new version once one is in place, as soon as no party, music or
/// job on the phone would be cut off. A hidden window stays hidden.
fn restart_when_free(
    updater: Updater,
    links: Arc<Mutex<remote::Links>>,
    exe: Option<std::path::PathBuf>,
    in_use: impl Fn() -> bool + Send + 'static,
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
            .with_inner_size([580.0, 780.0])
            .with_min_inner_size([520.0, 600.0]),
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
            let updater = Updater::default();
            update_by_itself(updater.clone(), settings.clone(), cc.egui_ctx.clone());
            let (party, setup, pairing, screen) =
                (Arc::<Mutex<Looked>>::default(), Setup::default(), Pairing::default(), Screen::default());
            let in_use = {
                let (session, party, setup, pairing, screen) =
                    (session.clone(), party.clone(), setup.clone(), pairing.clone(), screen.clone());
                move || {
                    matches!(session.status(), Status::Live | Status::Connecting)
                        || share_audio::shared().is_some()
                        || party.lock().unwrap_or_else(|e| e.into_inner()).reading
                        || setup.state() == setup::State::Working
                        || matches!(pairing.state(), pair::State::Waiting(_))
                        || screen.running()
                }
            };
            restart_when_free(updater.clone(), links.clone(), running, in_use);
            forget_left_parties(party.clone(), cc.egui_ctx.clone());
            watch_shortcuts(board.clone(), session.clone(), target.clone(), cc.egui_ctx.clone());
            Ok(Box::new(EqCall {
                session,
                board,
                target,
                found,
                phone: None,
                music_problem: None,
                levels: [0.0; 3],
                pictures: Pictures::load(&cc.egui_ctx),
                links,
                party,
                settings,
                settings_open: false,
                settings_problem: None,
                at_startup: startup::enabled(),
                updater,
                setup,
                pairing,
                screen,
                screen_open: false,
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
