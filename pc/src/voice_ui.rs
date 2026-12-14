// SPDX-License-Identifier: GPL-3.0-or-later
//! The voice mixer: two columns of filters, each with a tick, a "?" and a slider.

use std::ops::RangeInclusive;

use eframe::egui::{self, Color32, RichText};

use crate::{
    CYAN, GROUND, INK, LIME, PANEL, RAISED, RED, SOFT,
    voice::{self, Knob, Voice},
};

const DIM: Color32 = Color32::from_gray(90);
const KNOB: f32 = 7.0;

/// What happened while the mixer was drawn.
#[derive(Default)]
pub struct Shown {
    /// There's a change to save.
    pub save: bool,
    /// The voice test button was clicked.
    pub test: bool,
    /// The mixer is unfolded.
    pub open: bool,
}

/// Draws the mixer and changes `voice`. `testing` is whether you're hearing
/// yourself now, and `problem` why the last try didn't work.
pub fn show(ui: &mut egui::Ui, voice: &mut Voice, testing: bool, problem: Option<&str>) -> Shown {
    let mut done = false;
    let mut shown = Shown::default();
    egui::Frame::new().fill(PANEL).corner_radius(16).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(RichText::new("Voice mixer").size(16.0).strong().color(CYAN)).show_unindented(
            ui,
            |ui| {
                ui.label(RichText::new("How your friends hear you while the party is on this PC.").color(SOFT));
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                shown.open = true;
                let (label, fill, ink) = if testing { ("Stop test", LIME, GROUND) } else { ("Test voice", RAISED, INK) };
                let test = egui::Button::new(RichText::new(label).strong().color(ink)).fill(fill).corner_radius(10);
                shown.test = ui.add_sized([ui.available_width(), 36.0], test).clicked();
                let hint = "Hear yourself as your friends get it. Use headphones, or you'll get an echo.";
                ui.label(RichText::new(hint).size(12.0).color(SOFT));
                if let Some(why) = problem {
                    ui.label(RichText::new(why).color(RED));
                }
                done |= equaliser(ui, voice);
                ui.columns(2, |columns| {
                    done |= filter(&mut columns[0], "HIGH-PASS", "Cuts rumble below this pitch: desk bumps, fans, traffic.", &mut voice.high_pass, voice::HIGH_PASS_HZ, "Hz");
                    done |= filter(&mut columns[1], "NOISE REDUCTION", "Turns down steady noise such as a fan or hiss, by up to this much.", &mut voice.noise, voice::NOISE_DB, "dB");
                });
                ui.columns(2, |columns| {
                    done |= filter(&mut columns[0], "GATE", "Mutes you while you're quieter than this. Move it left if it cuts your words.", &mut voice.gate, voice::GATE_DB, "dB");
                    done |= filter(&mut columns[1], "COMPRESSOR", "Holds your voice down when it gets louder than this, so shouting doesn't hurt ears.", &mut voice.compressor, voice::COMPRESSOR_DB, "dB");
                });
                ui.columns(2, |columns| {
                    done |= filter(&mut columns[0], "DE-ESSER", "Softens sharp S sounds louder than this.", &mut voice.de_esser, voice::DE_ESSER_DB, "dB");
                    done |= filter(&mut columns[1], "DE-POPPER", "Softens the thump of P and B sounds louder than this.", &mut voice.de_popper, voice::DE_POPPER_DB, "dB");
                });
                done |= filter(ui, "LIMITER", "Turns you up or down by this much, and never lets you distort.", &mut voice.limiter, voice::LIMITER_DB, "dB");
                let reset = egui::Button::new(RichText::new("Reset").color(INK)).fill(RAISED).corner_radius(10);
                if ui.add_sized([ui.available_width(), 32.0], reset).clicked() {
                    *voice = Voice::default();
                    done = true;
                }
            },
        );
    });
    shown.save = done;
    shown
}

/// The box one filter sits in.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(GROUND)
        .corner_radius(10)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The tick and name, and at the right a "?". Pointing at the name or the "?"
/// explains the filter at once, without waiting for the mouse to hold still.
fn title(ui: &mut egui::Ui, on: &mut bool, name: &str, tip: &str) -> bool {
    ui.horizontal(|ui| {
        let ticked = ui.checkbox(on, RichText::new(name).size(12.0).strong().color(INK));
        let changed = ticked.changed();
        if ticked.hovered() {
            ticked.show_tooltip_text(tip);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (rect, mark) = ui.allocate_exact_size([18.0, 18.0].into(), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 9.0, RAISED);
            let font = egui::FontId::proportional(11.0);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "?", font, INK);
            if mark.hovered() {
                mark.show_tooltip_text(tip);
            }
        });
        changed
    })
    .inner
}

/// The room kept right of a slider for its value, so the sliders end together.
const VALUE: f32 = 62.0;

fn filter(ui: &mut egui::Ui, name: &str, tip: &str, knob: &mut Knob, range: RangeInclusive<i32>, unit: &str) -> bool {
    card(ui, |ui| {
        let mut done = title(ui, &mut knob.on, name, tip);
        ui.add_enabled_ui(knob.on, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
            let width = (ui.available_width() - VALUE).max(60.0);
            ui.horizontal(|ui| {
                done |= slider(ui, name, &mut knob.value, range.clone(), egui::vec2(width, 18.0), None);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(unit).color(SOFT));
                    ui.add_space(3.0);
                    let color = if knob.on { INK } else { DIM };
                    ui.label(RichText::new(knob.value.to_string()).size(14.0).strong().color(color));
                });
            });
            let font = egui::FontId::proportional(10.0);
            let (rect, _) = ui.allocate_exact_size([width, 12.0].into(), egui::Sense::hover());
            let ends = [
                (rect.left_top(), egui::Align2::LEFT_TOP, range.start()),
                (rect.right_top(), egui::Align2::RIGHT_TOP, range.end()),
            ];
            for (at, align, end) in ends {
                ui.painter().text(at, align, format!("{end} {unit}"), font.clone(), DIM);
            }
        });
        done
    })
}

fn equaliser(ui: &mut egui::Ui, voice: &mut Voice) -> bool {
    let tip = "More or less of the low, middle and high parts of your voice.";
    card(ui, |ui| {
        let mut done = title(ui, &mut voice.eq, "VOICE EQ", tip);
        ui.add_enabled_ui(voice.eq, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.columns(3, |columns| {
                let parts = voice.bands.iter_mut().zip(voice::EQ_HZ).zip(["LOW", "MID", "HIGH"]);
                for (column, ((db, hz), name)) in columns.iter_mut().zip(parts) {
                    column.vertical_centered(|ui| {
                        ui.label(RichText::new(name).size(11.0).strong().color(SOFT));
                        done |= slider(ui, name, db, voice::EQ_DB, egui::vec2(24.0, 90.0), Some(0));
                        let color = if voice.eq { INK } else { DIM };
                        ui.label(RichText::new(format!("{db:+} dB")).size(12.0).strong().color(color));
                        ui.label(RichText::new(format!("{hz} Hz")).size(10.0).color(DIM));
                    });
                }
            });
        });
        done
    })
}

/// A thin line with a round white knob. Upright when taller than wide, filled
/// from `from` (or the low end). Drag, click or use the arrow keys.
fn slider(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut i32,
    range: RangeInclusive<i32>,
    size: egui::Vec2,
    from: Option<i32>,
) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let upright = size.y > size.x;
    let (low, high) = (*range.start(), *range.end());
    let ends = if upright {
        [egui::pos2(rect.center().x, rect.bottom() - KNOB), egui::pos2(rect.center().x, rect.top() + KNOB)]
    } else {
        [egui::pos2(rect.left() + KNOB, rect.center().y), egui::pos2(rect.right() - KNOB, rect.center().y)]
    };
    let at = |v: i32| ends[0].lerp(ends[1], (v - low) as f32 / (high - low) as f32);
    let before = *value;
    if let Some(pointer) = response.interact_pointer_pos() {
        response.request_focus();
        let along = ends[1] - ends[0];
        let t = ((pointer - ends[0]).dot(along) / along.length_sq()).clamp(0.0, 1.0);
        *value = low + (t * (high - low) as f32).round() as i32;
    }
    let mut keyed = false;
    if response.has_focus() {
        let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
        let steps = ui.input(|i| {
            let pressed = |key| i.num_presses(key) as i32;
            pressed(egui::Key::ArrowRight) + pressed(egui::Key::ArrowUp)
                - pressed(egui::Key::ArrowLeft)
                - pressed(egui::Key::ArrowDown)
        });
        keyed = steps != 0;
        *value = (*value + steps).clamp(low, high);
    }
    if *value != before {
        response.mark_changed();
    }
    let on = ui.is_enabled();
    let (line, filled) = if on { (DIM, INK) } else { (RAISED, DIM) };
    let painter = ui.painter();
    painter.line_segment(ends, egui::Stroke::new(2.0, line));
    painter.line_segment([at(from.unwrap_or(low)), at(*value)], egui::Stroke::new(2.0, filled));
    painter.circle_filled(at(*value), KNOB, filled);
    if response.has_focus() {
        painter.circle_stroke(at(*value), KNOB + 2.0, egui::Stroke::new(1.5, LIME));
    }
    response.widget_info(|| egui::WidgetInfo::slider(on, f64::from(*value), name));
    keyed || response.drag_stopped() || response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(shape: &egui::Shape, found: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(t) => found.push((t.galley.job.text.clone(), t.visual_bounding_rect().center())),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, found)),
            _ => {}
        }
    }

    /// Draws one card's title with the pointer at `pointer`, `time` seconds in,
    /// and gives back each piece of text drawn and where.
    fn draw(ctx: &egui::Context, time: f64, pointer: Option<egui::Pos2>) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
            time: Some(time),
            events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            title(ui, &mut false, "GATE", "What the gate does.");
        });
        let mut found = Vec::new();
        output.shapes.iter().for_each(|s| texts(&s.shape, &mut found));
        output.textures_delta.clear();
        found
    }

    #[test]
    fn resting_on_the_question_mark_explains_the_filter() {
        let ctx = egui::Context::default();
        let drawn = draw(&ctx, 0.0, None);
        let mark = drawn.iter().find(|(text, _)| text == "?").expect("a ?").1;
        draw(&ctx, 1.0, Some(mark));
        let shown = (2..8).any(|second| draw(&ctx, f64::from(second), None).iter().any(|(t, _)| t == "What the gate does."));
        assert!(shown);
    }

    /// The whole mixer in a scrolling window, as the app has it: the header is
    /// clicked open, then the pointer rests on each "?".
    #[test]
    fn every_question_mark_in_the_mixer_explains_itself() {
        fn draw(ctx: &egui::Context, time: f64, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(580.0, 1200.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut voice = Voice::default();
            let mut output = ctx.run_ui(input, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show(ui, &mut voice, false, None);
                });
            });
            let mut found = Vec::new();
            output.shapes.iter().for_each(|s| texts(&s.shape, &mut found));
            output.textures_delta.clear();
            found
        }
        let at = |drawn: &[(String, egui::Pos2)], text: &str| drawn.iter().filter(|d| d.0 == text).map(|d| d.1).collect::<Vec<_>>();
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let ctx = egui::Context::default();
        let header = at(&draw(&ctx, 0.0, vec![]), "Voice mixer")[0];
        draw(&ctx, 0.1, vec![egui::Event::PointerMoved(header), click(header, true)]);
        draw(&ctx, 0.2, vec![click(header, false)]);
        let marks = (2..6).map(|i| at(&draw(&ctx, f64::from(i), vec![]), "?")).last().unwrap();
        assert_eq!(marks.len(), 8);
        let mut time = 10.0;
        for mark in marks {
            draw(&ctx, time, vec![egui::Event::PointerMoved(mark)]);
            let explained = (1..6).any(|second| {
                draw(&ctx, time + f64::from(second), vec![]).iter().any(|(t, _)| t.len() > 30 && !t.starts_with("Hear") && !t.starts_with("How"))
            });
            assert!(explained, "nothing by the ? at {mark}");
            time += 10.0;
        }
    }

    #[test]
    fn the_name_and_the_mark_explain_at_once_even_while_the_mouse_moves() {
        for target in ["GATE", "?"] {
            let ctx = egui::Context::default();
            let drawn = draw(&ctx, 0.0, None);
            let at = drawn.iter().find(|(text, _)| text == target).expect(target).1;
            draw(&ctx, 1.0, Some(at));
            draw(&ctx, 1.02, Some(at + egui::vec2(2.0, 0.0)));
            let drawn = draw(&ctx, 1.04, Some(at));
            assert!(drawn.iter().any(|(t, _)| t == "What the gate does."), "{target}");
        }
    }
}

