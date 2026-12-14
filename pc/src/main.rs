// SPDX-License-Identifier: GPL-3.0-or-later
//! EQcall: a PS party from the phone, on this PC.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adb;
mod core;
#[path = "win/mod.rs"]
mod platform;
mod session;
mod settings;
mod share_audio;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use eframe::egui::{self, Color32, RichText};

use crate::{core::AudioOutputDevice, session::Session, session::Status, share_audio::App};

const GROUND: Color32 = Color32::from_rgb(0x0E, 0x11, 0x16);
const PANEL: Color32 = Color32::from_rgb(0x17, 0x1B, 0x22);
const RAISED: Color32 = Color32::from_rgb(0x22, 0x28, 0x33);
const INK: Color32 = Color32::from_rgb(0xF4, 0xF6, 0xF8);
const SOFT: Color32 = Color32::from_rgb(0xA7, 0xB0, 0xBD);
const LIME: Color32 = Color32::from_rgb(0xB7, 0xF3, 0x4A);
const CYAN: Color32 = Color32::from_rgb(0x4A, 0xD8, 0xF3);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB4, 0x43);
const RED: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x8F);

/// What a background thread keeps looking up.
#[derive(Default)]
struct Found {
    phones: Vec<adb::Phone>,
    problem: Option<String>,
    mics: Vec<AudioOutputDevice>,
    apps: Vec<App>,
}

struct EqCall {
    session: Session,
    found: Arc<Mutex<Found>>,
    /// The phone picked by hand, by its adb serial.
    phone: Option<String>,
    music_problem: Option<String>,
}

fn look_around(found: Arc<Mutex<Found>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        loop {
            let (phones, problem) = match adb::phones() {
                Ok(phones) => (phones, None),
                Err(why) => (Vec::new(), Some(why)),
            };
            let mics = platform::audio::input_devices();
            let apps = share_audio::apps();
            *found.lock().unwrap_or_else(|e| e.into_inner()) = Found { phones, problem, mics, apps };
            ctx.request_repaint();
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

/// One channel of the mixer: its name and a tall volume slider.
fn channel(ui: &mut egui::Ui, name: &str, color: Color32, value: &mut u32, most: u32) -> bool {
    let label = ui.label(RichText::new(name).size(16.0).strong().color(color));
    ui.visuals_mut().selection.bg_fill = color;
    let slider = egui::Slider::new(value, 0..=most).vertical().trailing_fill(true).suffix("%");
    ui.spacing_mut().slider_width = 160.0;
    ui.horizontal(|ui| {
        ui.add_space((ui.available_width() - 44.0) / 2.0);
        ui.add(slider).labelled_by(label.id).changed()
    })
    .inner
}

impl EqCall {
    fn mixer(&mut self, ui: &mut egui::Ui, found: &Found) {
        ui.columns(3, |columns| {
            let ui = &mut columns[0];
            ui.vertical_centered(|ui| {
                let mut volume = share_audio::friends_volume();
                if channel(ui, "Friends", CYAN, &mut volume, 200) {
                    share_audio::set_friends_volume(volume);
                }
            });

            let ui = &mut columns[1];
            ui.vertical_centered(|ui| {
                let mut volume = share_audio::mic_volume();
                if channel(ui, "My mic", LIME, &mut volume, 200) {
                    share_audio::set_mic_volume(volume);
                }
                let muted = share_audio::muted();
                let (text, fill) = if muted { ("Muted", RED) } else { ("Mute", RAISED) };
                let text = RichText::new(text).color(if muted { GROUND } else { INK });
                if ui.add(egui::Button::new(text).fill(fill).min_size([110.0, 44.0].into())).clicked() {
                    share_audio::set_muted(!muted);
                }
                let mic = self.session.mic();
                let name = found.mics.iter().find(|m| Some(&m.id) == mic.as_ref()).map(|m| m.name.as_str());
                egui::ComboBox::from_id_salt("mic")
                    .width(150.0)
                    .truncate()
                    .selected_text(name.unwrap_or("Default mic"))
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(mic.is_none(), "Default mic").clicked() {
                            self.session.set_mic(None);
                        }
                        for m in &found.mics {
                            if ui.selectable_label(mic.as_ref() == Some(&m.id), &m.name).clicked() {
                                self.session.set_mic(Some(m.id.clone()));
                            }
                        }
                    });
            });

            let ui = &mut columns[2];
            ui.vertical_centered(|ui| {
                let mut volume = share_audio::volume();
                if channel(ui, "Music", AMBER, &mut volume, 100) {
                    share_audio::set_volume(volume);
                }
                let shared = share_audio::shared();
                egui::ComboBox::from_id_salt("app")
                    .width(150.0)
                    .truncate()
                    .selected_text(shared.as_deref().unwrap_or("Share an app"))
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(shared.is_none(), "Nothing").clicked() {
                            share_audio::stop();
                            self.music_problem = None;
                        }
                        for app in &found.apps {
                            if ui.selectable_label(shared.as_ref() == Some(&app.name), &app.name).clicked() {
                                self.music_problem = share_audio::start(app.clone()).err();
                            }
                        }
                    });
                if let Some(why) = &self.music_problem {
                    ui.label(RichText::new(why).color(RED));
                }
            });
        });
    }
}

impl eframe::App for EqCall {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let found = self.found.clone();
        let found = found.lock().unwrap_or_else(|e| e.into_inner());
        let status = self.session.status();
        let picked = found
            .phones
            .iter()
            .find(|p| Some(&p.serial) == self.phone.as_ref())
            .or(found.phones.first())
            .cloned();

        egui::Frame::new().fill(GROUND).inner_margin(20).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                ui.label(RichText::new("EQcall").size(26.0).strong().color(INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                ui.label(RichText::new(text).size(15.0).color(color));
                if let Some(problem) = &found.problem {
                    ui.label(RichText::new(problem).color(RED));
                }
                ui.add_space(10.0);
                let on = matches!(status, Status::Live | Status::Connecting);
                let (label, fill, ink) = if on {
                    ("Send back to phone", RAISED, INK)
                } else {
                    ("Move party to PC", LIME, GROUND)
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
            ui.add_space(16.0);
            self.mixer(ui, &found);
        });
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.session.stop();
        share_audio::stop();
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([520.0, 620.0])
            .with_min_inner_size([480.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "EQcall",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            let found = Arc::new(Mutex::new(Found::default()));
            look_around(found.clone(), cc.egui_ctx.clone());
            Ok(Box::new(EqCall {
                session: Session::default(),
                found,
                phone: None,
                music_problem: None,
            }))
        }),
    )
}
