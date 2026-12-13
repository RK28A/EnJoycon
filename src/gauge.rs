use crate::filter::{StickState, V2};
use crate::hub::StickSnapshot;
use crate::theme::{self, Weight};
use eframe::egui::{epaint::Mesh, pos2, vec2, Align2, Color32, Painter, Pos2, Rect, Shape, Stroke};

pub const TIMELINE_SPAN: f64 = 6.0;
const TRAIL_SPAN: f64 = 0.4;
const RIM: f32 = 16.0;

pub fn well_radius(travel: f32) -> f32 {
    travel + RIM
}

fn place(center: Pos2, travel: f32, v: V2) -> Pos2 {
    let v = v.clamp_len(1.08);
    center + vec2(v.x, -v.y) * travel
}

pub fn gauge(
    painter: &Painter,
    center: Pos2,
    travel: f32,
    stick: &StickSnapshot,
    accent: Color32,
    pressed: bool,
    correcting: bool,
    now: f64,
) {
    let view = &stick.view;
    painter.circle_filled(center, well_radius(travel), theme::WELL);
    let rim = if pressed {
        Stroke::new(2.5, accent)
    } else {
        Stroke::new(1.0, theme::LINE)
    };
    painter.circle_stroke(center, travel, rim);
    let axis = Stroke::new(1.0, theme::alpha(theme::LINE, 0.55));
    painter.line_segment(
        [center - vec2(travel, 0.0), center + vec2(travel, 0.0)],
        axis,
    );
    painter.line_segment(
        [center - vec2(0.0, travel), center + vec2(0.0, travel)],
        axis,
    );

    let learned = view.cluster_count > 0 || view.releases > 0;
    if learned {
        for cluster in view.clusters.iter().take(view.cluster_count) {
            if cluster.score >= 1.0 && cluster.c.dist(view.center) > 0.02 {
                painter.circle_filled(
                    place(center, travel, cluster.c),
                    2.5,
                    theme::alpha(theme::PAPER, 0.35),
                );
            }
        }
        let rest = place(center, travel, view.center);
        let mark = Stroke::new(1.5, theme::alpha(theme::PAPER, 0.75));
        painter.line_segment([rest - vec2(6.0, 0.0), rest + vec2(6.0, 0.0)], mark);
        painter.line_segment([rest - vec2(0.0, 6.0), rest + vec2(0.0, 6.0)], mark);
    }

    let trail: Vec<Pos2> = stick
        .trace
        .iter()
        .filter(|s| now - s.t <= TRAIL_SPAN)
        .map(|s| place(center, travel, s.raw))
        .collect();
    if trail.len() >= 2 {
        painter.line(trail, Stroke::new(1.5, theme::alpha(theme::PAPER, 0.28)));
    }

    let out = place(center, travel, view.out);
    if view.out.len() > 0.004 {
        painter.line_segment([center, out], Stroke::new(4.0, accent));
    }
    if correcting && view.state == StickState::Released {
        painter.circle_stroke(center, 17.0, Stroke::new(1.5, accent));
    }
    painter.circle_filled(out, 11.0, accent);
    painter.circle_filled(out, 3.0, theme::WELL);
    painter.circle_stroke(
        place(center, travel, view.raw),
        7.0,
        Stroke::new(1.75, theme::PAPER),
    );
}

pub fn timeline(
    painter: &Painter,
    rect: Rect,
    stick: &StickSnapshot,
    accent: Color32,
    label: &str,
    now: f64,
) {
    painter.rect_filled(rect, 10.0, theme::WELL);
    let caption = theme::font(Weight::Heavy, theme::CAPTION);
    let plain = theme::font(Weight::Medium, theme::CAPTION);
    let top = rect.top() + 7.0;
    painter.text(
        pos2(rect.left() + 14.0, top),
        Align2::LEFT_TOP,
        label,
        caption.clone(),
        theme::PAPER,
    );
    let percent = |v: V2| format!("{:>3.0} %", (v.len().min(1.0) * 100.0).round());
    let sent = painter.text(
        pos2(rect.right() - 14.0, top),
        Align2::RIGHT_TOP,
        format!("corrigé {}", percent(stick.view.out)),
        caption,
        accent,
    );
    painter.text(
        pos2(sent.left() - 14.0, top),
        Align2::RIGHT_TOP,
        format!("brut {}", percent(stick.view.raw)),
        plain,
        theme::MUTE,
    );

    let plot = Rect::from_min_max(
        pos2(rect.left() + 14.0, rect.top() + 30.0),
        pos2(rect.right() - 14.0, rect.bottom() - 9.0),
    );
    if plot.height() < 12.0 {
        return;
    }
    let base = plot.bottom() - 1.0;
    let scale = base - plot.top();
    let x_of = |t: f64| plot.right() - ((now - t) / TIMELINE_SPAN) as f32 * plot.width();
    let y_of = |v: V2| base - (v.len() / 1.05).min(1.0) * scale;
    painter.line_segment(
        [pos2(plot.left(), base), pos2(plot.right(), base)],
        Stroke::new(1.0, theme::alpha(theme::LINE, 0.7)),
    );

    let mut raw = Vec::with_capacity(stick.trace.len());
    let mut out = Vec::with_capacity(stick.trace.len());
    let mut fill = Mesh::default();
    let wash = theme::alpha(accent, 0.24);
    for s in stick.trace.iter().filter(|s| now - s.t <= TIMELINE_SPAN) {
        let x = x_of(s.t).clamp(plot.left(), plot.right());
        raw.push(pos2(x, y_of(s.raw)));
        let y = y_of(s.out);
        out.push(pos2(x, y));
        let n = fill.vertices.len() as u32;
        fill.colored_vertex(pos2(x, y), wash);
        fill.colored_vertex(pos2(x, base), wash);
        if n >= 2 {
            fill.add_triangle(n - 2, n - 1, n);
            fill.add_triangle(n - 1, n, n + 1);
        }
    }

    if !fill.vertices.is_empty() {
        painter.add(Shape::mesh(fill));
    }
    if raw.len() >= 2 {
        painter.line(raw, Stroke::new(1.25, Color32::from_gray(0x8C)));
        painter.line(out, Stroke::new(2.0, accent));
    }
}
