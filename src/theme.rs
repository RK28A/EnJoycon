use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::Arc;

pub const BACKDROP: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
pub const SCREEN: Color32 = Color32::from_rgb(0x2D, 0x2D, 0x2D);
pub const WELL: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
pub const RAISED: Color32 = Color32::from_rgb(0x3D, 0x3D, 0x3D);
pub const LINE: Color32 = Color32::from_rgb(0x4B, 0x4B, 0x4B);
pub const PAPER: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF2);
pub const MUTE: Color32 = Color32::from_rgb(0xAC, 0xAC, 0xAC);
pub const INK: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1A);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xB3, 0x00);
pub const BLUE: Color32 = Color32::from_rgb(0x4D, 0x9F, 0xFF);
pub const RED: Color32 = Color32::from_rgb(0xFF, 0x61, 0x59);
pub const GREEN: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
pub const SHELL: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF2);

pub const MARGIN: f32 = 16.0;
pub const SLAB_WIDTH: f32 = 236.0;
pub const SLAB_RADIUS: u8 = 46;
pub const PAD: f32 = 28.0;

pub const CAPTION: f32 = 12.5;
pub const BODY: f32 = 14.5;
pub const LABEL: f32 = 15.5;
pub const STATE: f32 = 25.0;
pub const WORDMARK: f32 = 29.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Medium,
    Heavy,
    Black,
}

pub fn font(weight: Weight, size: f32) -> FontId {
    let family = match weight {
        Weight::Medium => FontFamily::Proportional,
        Weight::Heavy => FontFamily::Name("heavy".into()),
        Weight::Black => FontFamily::Name("black".into()),
    };
    FontId::new(size, family)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    let faces: [(&str, &'static [u8]); 3] = [
        (
            "medium",
            include_bytes!("../assets/fonts/MPLUSRounded1c-Medium.ttf"),
        ),
        (
            "heavy",
            include_bytes!("../assets/fonts/MPLUSRounded1c-ExtraBold.ttf"),
        ),
        (
            "black",
            include_bytes!("../assets/fonts/MPLUSRounded1c-Black.ttf"),
        ),
    ];
    for (name, bytes) in faces {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    fonts
        .families
        .insert(FontFamily::Proportional, vec!["medium".to_owned()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec!["medium".to_owned()]);
    fonts
        .families
        .insert(FontFamily::Name("heavy".into()), vec!["heavy".to_owned()]);
    fonts
        .families
        .insert(FontFamily::Name("black".into()), vec!["black".to_owned()]);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKDROP;
    visuals.window_fill = SCREEN;
    visuals.override_text_color = Some(PAPER);
    ctx.set_visuals(visuals);
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        c.r(),
        c.g(),
        c.b(),
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(v: u8) -> f32 {
        let c = v as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(c: Color32) -> f32 {
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn every_signal_colour_reads_on_the_dark_surfaces() {
        for colour in [BLUE, RED, GREEN, WARN, PAPER] {
            for surface in [WELL, INK, SCREEN] {
                assert!(
                    contrast(colour, surface) >= 4.5,
                    "{colour:?} sur {surface:?} : {}",
                    contrast(colour, surface)
                );
            }
        }
        assert!(contrast(INK, SHELL) >= 12.0);
        assert!(contrast(MUTE, SCREEN) >= 4.5);
    }
}
