use crate::theme::{self, Weight};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Key, Painter, Pos2, Rect, Sense,
    Stroke, StrokeKind, Ui,
};

#[derive(Clone, Copy)]
pub struct Tone {
    pub fg: Color32,
    pub bg: Color32,
}

impl Tone {
    pub const SCREEN: Tone = Tone {
        fg: theme::PAPER,
        bg: theme::SCREEN,
    };
}

pub fn text_width(painter: &Painter, text: &str, font: FontId) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

pub fn paragraph(
    painter: &Painter,
    pos: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> f32 {
    let galley = painter.layout(text.to_owned(), font, color, width);
    let height = galley.size().y;
    painter.galley(pos, galley, color);
    height
}

fn focus_ring(ui: &Ui, rect: Rect, radius: f32, color: Color32) {
    ui.painter().rect_stroke(
        rect.expand(3.0),
        radius + 3.0,
        Stroke::new(2.0, color),
        StrokeKind::Outside,
    );
}

pub fn button_width(painter: &Painter, label: &str) -> f32 {
    text_width(painter, label, theme::font(Weight::Heavy, theme::BODY)) + 34.0
}

pub fn button(ui: &Ui, rect: Rect, id: Id, label: &str, tone: Tone, filled: bool) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let hovered = response.hovered();
    let down = response.is_pointer_button_down_on();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let radius = rect.height() / 2.0;
    let painter = ui.painter();
    let ink = if filled {
        let fill = if down {
            theme::mix(tone.fg, tone.bg, 0.25)
        } else if hovered {
            theme::mix(tone.fg, tone.bg, 0.12)
        } else {
            tone.fg
        };
        painter.rect_filled(rect, radius, fill);
        tone.bg
    } else {
        let wash = if down {
            0.22
        } else if hovered {
            0.12
        } else {
            0.0
        };
        if wash > 0.0 {
            painter.rect_filled(rect, radius, theme::alpha(tone.fg, wash));
        }
        painter.rect_stroke(rect, radius, Stroke::new(1.5, tone.fg), StrokeKind::Inside);
        tone.fg
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        theme::font(Weight::Heavy, theme::BODY),
        ink,
    );
    if response.has_focus() {
        focus_ring(ui, rect, radius, tone.fg);
    }
    response.clicked()
}

pub const SWITCH: egui::Vec2 = vec2(42.0, 24.0);

fn paint_switch(ui: &Ui, rect: Rect, id: Id, on: bool, focused: bool) {
    let t = ui.ctx().animate_bool_with_time(id.with("anim"), on, 0.12);
    let painter = ui.painter();
    let radius = rect.height() / 2.0;
    painter.rect_filled(rect, radius, theme::mix(theme::LINE, theme::PAPER, t));
    let x = rect.left() + radius + (rect.width() - 2.0 * radius) * t;
    painter.circle_filled(
        pos2(x, rect.center().y),
        radius - 4.0,
        theme::mix(theme::PAPER, theme::INK, t),
    );
    if focused {
        focus_ring(ui, rect, radius, theme::PAPER);
    }
}

pub fn switch(ui: &Ui, rect: Rect, id: Id, on: bool) -> bool {
    let response = ui.interact(rect.expand(4.0), id, Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    paint_switch(ui, rect, id, on, response.has_focus());
    response.clicked()
}

pub fn toggle_row(
    ui: &Ui,
    rect: Rect,
    id: Id,
    on: bool,
    label: &str,
    hint: &str,
    alert: bool,
) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let track = Rect::from_min_size(pos2(rect.left(), rect.top() + 3.0), SWITCH);
    paint_switch(ui, track, id, on, response.has_focus());
    let painter = ui.painter();
    let x = track.right() + 12.0;
    painter.text(
        pos2(x, rect.top()),
        Align2::LEFT_TOP,
        label,
        theme::font(Weight::Heavy, theme::BODY),
        theme::PAPER,
    );
    painter.text(
        pos2(x, rect.top() + 20.0),
        Align2::LEFT_TOP,
        hint,
        theme::font(Weight::Medium, theme::CAPTION),
        if alert { theme::WARN } else { theme::MUTE },
    );
    response.clicked()
}

pub fn segmented(ui: &Ui, rect: Rect, id: Id, labels: &[&str], selected: usize) -> Option<usize> {
    let radius = rect.height() / 2.0;
    ui.painter().rect_filled(rect, radius, theme::RAISED);
    let width = rect.width() / labels.len() as f32;
    let mut picked = None;
    for (i, label) in labels.iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(rect.left() + width * i as f32, rect.top()),
            vec2(width, rect.height()),
        );
        let response = ui.interact(cell, id.with(i), Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let pill = cell.shrink(3.0);
        let active = i == selected;
        let painter = ui.painter();
        if active {
            painter.rect_filled(pill, pill.height() / 2.0, theme::PAPER);
        } else if response.hovered() {
            painter.rect_filled(pill, pill.height() / 2.0, theme::LINE);
        }
        painter.text(
            cell.center(),
            Align2::CENTER_CENTER,
            *label,
            theme::font(
                if active {
                    Weight::Heavy
                } else {
                    Weight::Medium
                },
                theme::BODY,
            ),
            if active { theme::INK } else { theme::PAPER },
        );
        if response.has_focus() {
            focus_ring(ui, pill, pill.height() / 2.0, theme::PAPER);
        }
        if response.clicked() && !active {
            picked = Some(i);
        }
    }
    picked
}

pub fn slider(
    ui: &Ui,
    rect: Rect,
    id: Id,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
) -> Option<f32> {
    let response = ui.interact(rect, id, Sense::click_and_drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let knob = 9.0;
    let left = rect.left() + knob;
    let right = rect.right() - knob;
    let snap = |v: f32| ((v / step).round() * step).clamp(min, max);
    let mut next = None;
    if response.is_pointer_button_down_on() {
        if let Some(p) = response.interact_pointer_pos() {
            let t = ((p.x - left) / (right - left)).clamp(0.0, 1.0);
            next = Some(snap(min + t * (max - min)));
        }
    }
    if response.has_focus() {
        let (dec, inc) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp),
            )
        });
        if dec {
            next = Some(snap(value - step));
        }
        if inc {
            next = Some(snap(value + step));
        }
    }
    let shown = next.unwrap_or(value);
    let t = ((shown - min) / (max - min)).clamp(0.0, 1.0);
    let x = left + t * (right - left);
    let y = rect.center().y;
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), y - 3.0), pos2(rect.right(), y + 3.0)),
        3.0,
        theme::RAISED,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), y - 3.0), pos2(x, y + 3.0)),
        3.0,
        theme::PAPER,
    );
    painter.circle_filled(
        pos2(x, y),
        if response.dragged() { knob + 1.0 } else { knob },
        theme::PAPER,
    );
    if response.has_focus() {
        painter.circle_stroke(pos2(x, y), knob + 4.0, Stroke::new(2.0, theme::PAPER));
    }
    next.filter(|v| (v - value).abs() > f32::EPSILON)
}
